//! Per-instance function checking: name resolution inside bodies, type inference, and the
//! ownership rules (moves, inout validity, mutability, freezing, exclusivity — see borrowck.rs
//! for the helpers). Produces side tables keyed by NodeId for `lower.rs`.
use crate::borrowck::{self, Loan, MoveState};
use crate::compare::comparable;
use crate::resolve::*;
use crate::types::*;
use crate::{HoverInfo, Member, MemberSet};
use dg_ast::*;
use dg_ir::{Align, BinOp as IrBin, Builtin, FmtSpec, IntTy};
use std::collections::{HashMap, HashSet};

pub type VarId = usize;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum VKind {
    Local,
    Param(ParamMode),
    /// match / for binding: Copy types by value, others a read-only Ref into the scrutinee.
    Bind,
}

#[derive(Clone, Debug)]
pub struct VarInfo {
    pub name: String,
    pub ty: Ty,
    pub mutable: bool,
    pub kind: VKind,
    pub span: Span,
}

/// Builtin method calls (closed table in DESIGN.md).
#[derive(Clone, Debug)]
pub enum BM {
    Ir(Builtin),
    RcUpdate,
    ListIsEmpty,
    /// `xs.split_half() -> (list[T], list[T])`: first `len / 2` elements, then the rest
    ListSplitHalf,
    DictIsEmpty,
    ListAt,
    Cast(Ty),
    Wrap(IrBin),
    /// `a.len()` of an `array[T, N]`: the constant N
    ArrayLen(u32),
}

#[derive(Clone, Debug)]
pub enum CallRes {
    /// `order[param] = arg index`. For methods, `order` covers params[1..] and the receiver is
    /// the base of the callee `Field`.
    Fn {
        f: FnId,
        targs: Vec<Ty>,
        order: Vec<usize>,
        method: bool,
    },
    Builtin(BM),
    Struct {
        ty: Ty,
        order: Vec<usize>,
    },
    /// `U(i=1)` of a `@c_union` struct: the member being set
    Union {
        ty: Ty,
        field: usize,
    },
    Variant {
        ty: Ty,
        idx: usize,
    },
    Print,
    Panic,
    /// `null_ptr()`: the result type is the call's type
    NullPtr,
    RcNew,
    /// call of a variable of type `fn(..)` (the callee name)
    CallFn(VarId),
    /// call of an arbitrary expression (the callee) of type `fn(..)`: `fs[0](x)`, `s.cb(x)`
    CallExpr,
    /// call of an expression of type `cfn(..)` (a C function pointer); only inside `unsafe:`
    CallCFn,
    /// `thread.scope(body)`; result type = the call's type
    ThreadScope,
    /// `thread.channel[T]()`; result type = the call's type
    Channel,
    /// `await task.group(body)`: lowered to the awaiting `TaskGroup` builtin (value of type R)
    TaskGroup,
    /// `task.sleep_ms(n)`: a unit future
    Sleep,
    JobStart,
    JobCount,
    /// `assert(cond)` / `assert(cond, msg)`
    Assert,
    Old,
    /// `assert_eq(a, b)`
    AssertEq,
}

/// A lambda expression: its parameters, the outer variables it reads (first use span), and
/// its return type.
#[derive(Clone, Debug)]
pub struct LambdaInfo {
    pub params: Vec<VarId>,
    pub captures: Vec<(VarId, Span)>,
    pub ret: Ty,
    pub inout: bool,
    pub is_async: bool,
}

#[derive(Clone, Debug)]
pub enum Res {
    Var(VarId),
    Field(usize),
    UnitVariant(Ty, usize),
    Call(CallRes),
    /// use of a `const` (inlined by lowering)
    Const(ConstId),
    /// argument naming a user fn passed as a C callback (type `Ty::Fn`)
    CFnPtr(FnId),
    FnValue(FnId, Vec<Ty>),
    VariantFn(Ty, usize),
}

#[derive(Clone, Debug)]
pub enum PatRes {
    Bind(VarId),
    /// variant index
    Variant(usize),
}

#[derive(Default)]
pub struct Tables {
    pub vars: Vec<VarInfo>,
    pub nparams: usize,
    pub expr_ty: HashMap<NodeId, Ty>,
    pub pat_ty: HashMap<NodeId, Ty>,
    pub res: HashMap<NodeId, Res>,
    pub pats: HashMap<NodeId, PatRes>,
    /// Name expressions that are moves (whole owned local into `owned` param / returned).
    pub moves: HashSet<NodeId>,
    /// Expression statements that are implicit returns.
    pub tail_ret: HashSet<NodeId>,
    /// For statements over `range(..)`.
    pub range_for: HashSet<NodeId>,
    pub lambdas: HashMap<NodeId, LambdaInfo>,
    pub result: Option<VarId>,
    pub ret: Ty,
}

enum PendingHoverKind {
    Variable(VarId),
    Field {
        name: String,
        ty: Ty,
    },
    Function {
        f: FnId,
        targs: Vec<Ty>,
    },
    Struct(Ty),
    Variant {
        ty: Ty,
        idx: usize,
    },
    BuiltinMethod {
        receiver: Ty,
        method: String,
        params: Vec<Ty>,
        ret: Ty,
    },
    Text(String),
}

struct PendingMember {
    label: String,
    kind: &'static str,
    text: PendingHoverKind,
}

struct PendingHover {
    span: Span,
    kind: PendingHoverKind,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Need {
    Num,
    NumOrStr,
    Int,
    Ord,
    Eq,
    Signed,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum MutWhy {
    Assign,
    Inout,
    Method,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum PatMode {
    Let(bool),
    Loop,
    Bind,
}

enum P {
    Fn(FnId),
    Adt(AdtId),
    Other(&'static str),
    Variant(AdtId, usize),
    /// `A.m`: a method of ADT `A` named in a path
    Assoc(AdtId),
    Const(ConstId),
    Poisoned,
    Error,
}

fn async_off_thread(span: Span) -> Diag {
    Diag::error(span, "`async fn` không chạy trên thread khác được")
        .help("executor chỉ chạy trên thread của `main`; dùng lambda thường và gửi kết quả qua `thread.channel`")
}

fn ref_in_closure(span: Span) -> Diag {
    Diag::error(span, "closure được lưu lại không bắt được tham chiếu (`ref struct` hoặc kết quả `-> ref`)")
        .help("tham chiếu chỉ sống ngắn hơn chủ của nó; truyền lambda trực tiếp làm đối số, hoặc copy giá trị ra trước khi bắt")
}

/// A lambda body being checked: variables with id < `watermark` are captured from outside.
struct LamCx {
    watermark: VarId,
    params: Vec<VarId>,
    captures: Vec<(VarId, Span)>,
    /// the body of `task.group(..)`: runs on the executor thread, so it may call `async fn`s
    async_ok: bool,
    returns_task: bool,
    is_async: bool,
}

struct LoopCx {
    watermark: usize,
    breaks: Vec<MoveState>,
    conts: Vec<MoveState>,
    has_break: bool,
}

pub struct Cx<'g> {
    pub g: &'g Globals,
    f: FnId,
    module: ModId,
    gen_names: Vec<String>,
    targs: Vec<Ty>,
    pub inf: Infer,
    pub t: Tables,
    scopes: Vec<Vec<(String, VarId)>>,
    loops: Vec<LoopCx>,
    pub moved: MoveState,
    pub reachable: bool,
    pub frozen: Vec<(VarId, Span)>,
    pub diags: Vec<Diag>,
    deferred: Vec<(Ty, Need, Span, &'static str)>,
    lits: Vec<(Ty, u128, bool, Span)>,
    matches: Vec<(Span, Ty, Vec<&'g Pat>)>,
    calls: Vec<(FnId, Vec<Ty>, Span)>,
    spans: HashMap<NodeId, Span>,
    /// explicit type arguments of the call being checked (`f[int](..)`)
    explicit: Option<(Vec<Ty>, Span)>,
    /// f-string specs to validate once types are known
    specs: Vec<(Ty, FmtSpec, Span, String)>,
    /// dict key types to validate (literals / inferred)
    dicts: Vec<(Ty, Span)>,
    main_file: FileId,
    collect_hovers: bool,
    pending_hovers: Vec<PendingHover>,
    /// completion candidates at `recv.name` expressions of the main file
    pending_members: Vec<(Span, Vec<PendingMember>)>,
    /// nesting depth of `unsafe:` blocks around the code being checked (S7/S8)
    unsafe_depth: usize,
    /// the field expression being assigned (`u.i = v`): a union field write needs no `unsafe:`
    write_target: Option<NodeId>,
    /// lambdas being checked, innermost last
    lambdas: Vec<LamCx>,
    stored_captures: Vec<(Ty, Span)>,
    or_vars: Vec<(String, VarId)>,
    /// the next lambda checked is the body of `task.group` (see `LamCx::async_ok`)
    next_lambda_async: bool,
    loop_bodies: HashSet<NodeId>,
    next_lambda_inout: bool,
    rcs: Vec<(Ty, Span)>,
    null_cfns: Vec<(Ty, Span)>,
    /// the one expression allowed to name a `fn` value / `thread.Scope` (call argument / `.spawn`)
    allow: Option<NodeId>,
    /// types that must be `Send` (S5), and `thread.scope` results that must not hold a handle
    sends: Vec<(Ty, Span)>,
    escapes: Vec<(Ty, Span)>,
    /// printed / interpolated values, checked once types are known
    prints: Vec<(Ty, Span)>,
    /// variables bound by `let f = <lambda>`: the lambda expression id
    clo_origin: HashMap<VarId, NodeId>,
    view_ok: HashSet<NodeId>,
    origins: HashMap<VarId, Vec<Origin>>,
    /// variables bound by `let r = f(x)` with `f -> ref T`: a borrow that no closure may keep
    ref_bound: HashSet<VarId>,
    /// the operand of the `await` being checked (`task.group` must be awaited right away)
    await_direct: Option<NodeId>,
    /// `return f(..)` of a plain fn: the call whose `task.Task` result is handed to the caller (allowed for an `async fn` call).
    ret_direct: Option<NodeId>,
    /// types that must be `Send` to enter a task group (`g.spawn(f(args))`)
    task_sends: Vec<(Ty, Span)>,
    loop_captures: Vec<(Ty, Span)>,
    /// argument types computed early to choose between overloaded trait methods
    pre: HashMap<NodeId, Ty>,
    contract: Option<(ContractKind, VarId)>,
}

#[allow(clippy::too_many_arguments)]
pub fn check_fn(
    g: &Globals,
    f: FnId,
    targs: &[Ty],
    diags: &mut Vec<Diag>,
    requests: &mut Vec<(FnId, Vec<Ty>, Span)>,
    main_file: FileId,
    main_src: &str,
    collect_hovers: bool,
) -> (Tables, Vec<HoverInfo>, Vec<MemberSet>) {
    // a default method of a trait names `Self` / the trait's parameters
    *g.alias.borrow_mut() = g.fns[f].aliases.clone();
    let r = check_fn_in(
        g,
        f,
        targs,
        diags,
        requests,
        main_file,
        main_src,
        collect_hovers,
    );
    g.alias.borrow_mut().clear();
    r
}

#[allow(clippy::too_many_arguments)]
fn check_fn_in(
    g: &Globals,
    f: FnId,
    targs: &[Ty],
    diags: &mut Vec<Diag>,
    requests: &mut Vec<(FnId, Vec<Ty>, Span)>,
    main_file: FileId,
    main_src: &str,
    collect_hovers: bool,
) -> (Tables, Vec<HoverInfo>, Vec<MemberSet>) {
    let fd = &g.fns[f];
    let mut cx = Cx {
        g,
        f,
        module: fd.module,
        gen_names: fd.generics.iter().map(|(n, _)| n.clone()).collect(),
        targs: targs.to_vec(),
        inf: Infer::default(),
        t: Tables::default(),
        scopes: vec![vec![]],
        loops: vec![],
        moved: MoveState::default(),
        reachable: true,
        frozen: vec![],
        diags: vec![],
        deferred: vec![],
        lits: vec![],
        matches: vec![],
        calls: vec![],
        spans: HashMap::new(),
        explicit: None,
        specs: vec![],
        dicts: vec![],
        main_file,
        collect_hovers,
        pending_hovers: vec![],
        pending_members: vec![],
        unsafe_depth: 0,
        write_target: None,
        lambdas: vec![],
        stored_captures: vec![],
        or_vars: vec![],
        next_lambda_async: false,
        loop_bodies: HashSet::new(),
        next_lambda_inout: false,
        rcs: vec![],
        null_cfns: vec![],
        allow: None,
        sends: vec![],
        escapes: vec![],
        prints: vec![],
        clo_origin: HashMap::new(),
        view_ok: HashSet::new(),
        origins: HashMap::new(),
        ref_bound: HashSet::new(),
        await_direct: None,
        ret_direct: None,
        task_sends: vec![],
        loop_captures: vec![],
        pre: HashMap::new(),
        contract: None,
    };
    cx.t.ret = match fd.ret.subst(targs) {
        Ty::Task(t) if fd.decl.is_async => *t,
        r => r,
    };
    for p in &fd.params {
        let v = cx.new_var(
            &p.name,
            p.ty.subst(targs),
            p.mode == ParamMode::Owned || p.mode == ParamMode::Inout,
            VKind::Param(p.mode),
            p.span,
        );
        cx.scopes[0].push((p.name.clone(), v));
        cx.record_hover(
            identifier_span(main_src, p.span, &p.name),
            PendingHoverKind::Variable(v),
        );
    }
    cx.t.nparams = fd.params.len();
    if g.has_ref_field(&fd.ret) {
        let why = if fd.decl.is_async {
            Some("task có thể sống lâu hơn nguồn mà view mượn; trả giá trị thường (bản sao)")
        } else if fd.decl.ret_ref {
            Some("trả chính view đó: bỏ chữ `ref` ở kiểu trả về")
        } else if ref_param(g, f).is_none() {
            Some("view trả về gắn với tham số mượn non-Copy duy nhất của hàm; bỏ bớt tham số mượn, hoặc trả giá trị thường (bản sao)")
        } else {
            None
        };
        if let Some(why) = why {
            let m = format!(
                "hàm `{}` không trả được `ref struct` có field `ref`",
                fd.name
            );
            cx.diags.push(Diag::error(fd.decl.span, m).help(why));
        }
    }
    for v in 0..cx.t.nparams {
        if g.has_ref_field(&cx.t.vars[v].ty) {
            cx.origins.insert(v, vec![Origin::through(v)]);
        }
    }
    for p in &fd.params {
        // the task frame outlives the caller's `View(item=first(x))` borrow
        if fd.decl.is_async && g.has_ref_field(&p.ty) {
            cx.diags.push(
                Diag::error(
                    p.span,
                    format!(
                        "tham số `{}` của `async fn` không được là `ref struct` có field `ref`",
                        p.name
                    ),
                )
                .help(
                    "task có thể sống lâu hơn nguồn mà view mượn; truyền giá trị thường (bản sao)",
                ),
            );
        }
        if p.mode == ParamMode::Inout && g.has_ref_field(&p.ty) {
            cx.diags.push(
                Diag::error(
                    p.span,
                    format!(
                        "tham số `{}` là `ref struct` có field `ref`, không dùng `inout` được",
                        p.name
                    ),
                )
                .help("truyền view dạng mượn đọc (bỏ `inout`)"),
            );
        }
    }
    if fd.decl.ret_ref && ref_param(g, f).is_none() {
        cx.diags.push(
            Diag::error(
                fd.decl.span,
                format!("hàm `{}` trả `ref` phải có đúng một tham số mượn non-Copy", fd.name),
            )
            .help("kết quả `ref` gắn với tham số đó; hàm không có đúng một tham số như vậy thì trả giá trị thường"),
        );
    }
    if let Some(body) = &fd.decl.body {
        cx.function_contracts(body);
        cx.block(body, true);
        let ret = cx.t.ret.clone();
        if cx.reachable && ret != Ty::Unit && !ret.is_err() {
            cx.diags.push(
                Diag::error(fd.decl.span, format!("hàm `{}` thiếu đường trả về: có thể kết thúc mà không trả về `{}`", fd.name, g.ty_name(&ret)))
                    .help("thêm `return ...` ở cuối hàm, hoặc thêm nhánh `else` để mọi đường đi đều trả về"),
            );
        }
    }
    cx.finalize(requests);
    let hovers = cx.finish_hovers();
    let members = cx.finish_members();
    diags.append(&mut cx.diags);
    (cx.t, hovers, members)
}

fn contracts(body: &Block) -> impl Iterator<Item = (ContractKind, &Expr)> {
    body.stmts.iter().map_while(|s| match &s.kind {
        StmtKind::Contract(kind, cond) => Some((*kind, cond)),
        _ => None,
    })
}

impl<'g> Cx<'g> {
    fn record_hover(&mut self, span: Span, kind: PendingHoverKind) {
        if self.collect_hovers && span.file == self.main_file {
            self.pending_hovers.push(PendingHover { span, kind });
        }
    }

    fn finish_hovers(&self) -> Vec<HoverInfo> {
        self.pending_hovers
            .iter()
            .map(|hover| HoverInfo {
                span: hover.span,
                text: self.hover_text(&hover.kind),
            })
            .collect()
    }

    fn hover_text(&self, kind: &PendingHoverKind) -> String {
        match kind {
            PendingHoverKind::Variable(v) => {
                let var = &self.t.vars[*v];
                let ty = self.name(&var.ty);
                match var.kind {
                    VKind::Param(mode) => {
                        format!("{}: {}{}", var.name, param_mode_text(mode), ty)
                    }
                    _ => format!(
                        "{} {}: {ty}",
                        if var.mutable { "var" } else { "let" },
                        var.name
                    ),
                }
            }
            PendingHoverKind::Field { name, ty } => {
                format!("field {name}: {}", self.name(ty))
            }
            PendingHoverKind::Function { f, targs } => {
                let targs: Vec<Ty> = targs.iter().map(|t| self.inf.zonk(t)).collect();
                function_signature(self.g, &self.g.fns[*f], Some((&targs, &self.gen_names)))
            }
            PendingHoverKind::Struct(ty) => {
                format!("struct {}", self.name(ty))
            }
            PendingHoverKind::Variant { ty, idx } => {
                let ty = self.inf.zonk(ty);
                match ty {
                    Ty::Adt(a, args) => {
                        let adt = &self.g.adts[a];
                        let variant = &adt.variants[*idx];
                        let prefix = self.g.ty_name(&Ty::Adt(a, args.clone()));
                        if variant.1.is_empty() {
                            format!("{prefix}.{}", variant.0)
                        } else {
                            let fields = self
                                .g
                                .variant_tys(a, *idx, &args)
                                .iter()
                                .map(|t| self.name(t))
                                .collect::<Vec<_>>()
                                .join(", ");
                            format!("{prefix}.{}({fields})", variant.0)
                        }
                    }
                    t => self.g.ty_name(&t),
                }
            }
            PendingHoverKind::BuiltinMethod {
                receiver,
                method,
                params,
                ret,
            } => {
                let receiver = self.name(receiver);
                let names = builtin_param_names(method, params.len());
                let params = params
                    .iter()
                    .zip(names)
                    .map(|(ty, name)| format!("{name}: {}", self.name(ty)))
                    .collect::<Vec<_>>()
                    .join(", ");
                let suffix = if self.inf.zonk(ret) == Ty::Unit {
                    String::new()
                } else {
                    format!(" -> {}", self.name(ret))
                };
                format!("{receiver}.{method}({params}){suffix}")
            }
            PendingHoverKind::Text(text) => text.clone(),
        }
    }

    fn finish_members(&self) -> Vec<MemberSet> {
        self.pending_members
            .iter()
            .map(|(span, items)| MemberSet {
                span: *span,
                items: items
                    .iter()
                    .map(|m| Member {
                        label: m.label.clone(),
                        kind: m.kind,
                        detail: self.hover_text(&m.text),
                    })
                    .collect(),
            })
            .collect()
    }

    fn note_var(&self, span: Span, v: VarId) {
        let var = &self.t.vars[v];
        self.g.note_ref(span, &var.name, var.span, false, None);
    }

    fn note_variant(&self, span: Span, a: AdtId, k: usize) {
        let ad = &self.g.adts[a];
        if let Some(&def) = ad.item_spans.get(k) {
            let parent = Some((ad.name.clone(), ad.span));
            self.g.note_ref(span, &ad.variants[k].0, def, false, parent);
        }
    }

    fn pending_text(label: &str, kind: &'static str, text: String) -> PendingMember {
        PendingMember {
            label: label.to_string(),
            kind,
            text: PendingHoverKind::Text(text),
        }
    }

    /// `module.` : its functions, types and constants.
    fn module_members(&self, m: ModId) -> Vec<PendingMember> {
        let g = self.g;
        let mut names: Vec<&String> = g.modules[m].scope.keys().collect();
        names.sort();
        let mut out = vec![];
        let hidden = |n: &String| {
            n.starts_with("__")
                || matches!(g.modules[m].scope[n].0, ItemRef::Fn(f) if g.fns[f].is_std_private())
        };
        for n in names.into_iter().filter(|n| !hidden(n)) {
            let (kind, text) = match g.modules[m].scope[n].0 {
                ItemRef::Fn(f) => ("function", function_signature(g, &g.fns[f], None)),
                ItemRef::Adt(a) if g.adts[a].is_enum => {
                    ("enum", format!("enum {}", g.adts[a].display))
                }
                ItemRef::Adt(a) => ("struct", format!("struct {}", g.adts[a].display)),
                ItemRef::Const(c) => (
                    "const",
                    format!("const {}: {}", g.consts[c].name, g.ty_name(&g.consts[c].ty)),
                ),
                ItemRef::Trait(t) => ("trait", format!("trait {}", g.traits[t].name)),
                ItemRef::Module(_) | ItemRef::Poisoned => continue,
            };
            out.push(Self::pending_text(n, kind, text));
        }
        out
    }

    /// `Enum.` : variants and functions without `self`.
    fn enum_members(&self, a: AdtId) -> Vec<PendingMember> {
        let g = self.g;
        let ad = &g.adts[a];
        let mut out = vec![];
        for (n, fields) in &ad.variants {
            let tys: Vec<String> = fields
                .iter()
                .map(|t| g.ty_name_g(t, &ad.generics))
                .collect();
            let text = if tys.is_empty() {
                format!("{}.{n}", ad.display)
            } else {
                format!("{}.{n}({})", ad.display, tys.join(", "))
            };
            out.push(Self::pending_text(n, "variant", text));
        }
        let mut names: Vec<&String> = ad.methods.keys().collect();
        names.sort();
        for n in names {
            let fd = &g.fns[ad.methods[n]];
            if fd.params.first().is_none_or(|p| p.name != "self") {
                out.push(Self::pending_text(
                    n,
                    "function",
                    function_signature(g, fd, None),
                ));
            }
        }
        out
    }

    /// `value.` : fields and methods (own, trait, builtin) of the value's type.
    fn type_members(&mut self, t: &Ty) -> Vec<PendingMember> {
        let g = self.g;
        let mut out = vec![];
        let has_self = |f: FnId| g.fns[f].params.first().is_some_and(|p| p.name == "self");
        match t {
            Ty::Adt(a, targs) => {
                let ad = &g.adts[*a];
                if !ad.is_enum {
                    for (n, ty) in &ad.fields {
                        out.push(PendingMember {
                            label: n.clone(),
                            kind: "field",
                            text: PendingHoverKind::Field {
                                name: n.clone(),
                                ty: ty.subst(targs),
                            },
                        });
                    }
                }
                let mut named: Vec<(&String, FnId)> =
                    ad.methods.iter().map(|(n, f)| (n, *f)).collect();
                for (n, cands) in &ad.gmethods {
                    named.extend(cands.iter().map(|c| (n, c.2)));
                }
                named.sort();
                for (n, f) in named.into_iter().filter(|(_, f)| has_self(*f)) {
                    out.push(Self::pending_text(
                        n,
                        "method",
                        function_signature(g, &g.fns[f], None),
                    ));
                }
            }
            Ty::Tuple(ts) => {
                for (i, ty) in ts.iter().enumerate() {
                    out.push(PendingMember {
                        label: i.to_string(),
                        kind: "field",
                        text: PendingHoverKind::Field {
                            name: i.to_string(),
                            ty: ty.clone(),
                        },
                    });
                }
            }
            Ty::Param(i) => out = self.bound_members(*i),
            _ => {}
        }
        if !matches!(t, Ty::Var(_) | Ty::Err | Ty::Param(_)) {
            let prefix = match t {
                Ty::Str => "__str_",
                Ty::List(_) => "__list_",
                _ => "",
            };
            for m in builtin_methods(t) {
                if let Some((_, params, ret, _)) = self.builtin_sig(t, m) {
                    out.push(PendingMember {
                        label: m.to_string(),
                        kind: "method",
                        text: PendingHoverKind::BuiltinMethod {
                            receiver: t.clone(),
                            method: m.to_string(),
                            params,
                            ret,
                        },
                    });
                } else if let Some((ItemRef::Fn(f), _)) = g.modules[PRELUDE]
                    .scope
                    .get(&format!("{prefix}{m}"))
                    .filter(|_| !prefix.is_empty())
                {
                    // written in Dungeon (std/prelude.dg): `__str_m(s, ..)` is shown as `str.m(..)`
                    let fd = &g.fns[*f];
                    let params: Vec<String> = fd.params[1..]
                        .iter()
                        .map(|p| format!("{}: {}", p.name, g.ty_name(&p.ty)))
                        .collect();
                    let ret = if fd.ret == Ty::Unit {
                        String::new()
                    } else {
                        format!(" -> {}", g.ty_name(&fd.ret))
                    };
                    let text = format!("{}.{m}({}){ret}", g.ty_name(t), params.join(", "));
                    out.push(Self::pending_text(m, "method", text));
                }
            }
        }
        out
    }

    fn record_members(&mut self, at: Span, items: Vec<PendingMember>) {
        if !items.is_empty() {
            self.pending_members.push((at, items));
        }
    }

    fn is_copy(&self, t: &Ty) -> bool {
        match self.inf.shallow(t) {
            Ty::Var(v) => self.inf.kind(v) != VarKind::Any,
            t => self.g.is_copy(&t),
        }
    }
    /// S7/S8: `what` (an unsafe operation) outside `unsafe:` is an error.
    fn need_unsafe(&mut self, span: Span, msg: String, help: String) {
        if self.unsafe_depth == 0 {
            self.err(Diag::error(span, msg).help(help));
        }
    }
    fn name(&self, t: &Ty) -> String {
        self.g.ty_name_g(&self.inf.zonk(t), &self.gen_names)
    }
    /// `d[k]` where `d` is a dict.
    fn is_dict_index(&self, e: &Expr) -> bool {
        match &e.kind {
            ExprKind::Index(b, _) => matches!(
                self.t.expr_ty.get(&b.id).map(|t| self.inf.shallow(t)),
                Some(Ty::Dict(..))
            ),
            _ => false,
        }
    }
    fn err(&mut self, d: Diag) {
        self.diags.push(d);
    }
    fn new_var(&mut self, name: &str, ty: Ty, mutable: bool, kind: VKind, span: Span) -> VarId {
        self.g.note_ref(span, name, span, true, None);
        self.t.vars.push(VarInfo {
            name: name.to_string(),
            ty,
            mutable,
            kind,
            span,
        });
        self.t.vars.len() - 1
    }
    fn lookup_var(&self, n: &str) -> Option<VarId> {
        self.scopes
            .iter()
            .rev()
            .find_map(|s| s.iter().rev().find(|(m, _)| m == n).map(|(_, v)| *v))
    }
    pub fn var_of(&self, e: &Expr) -> Option<VarId> {
        match (&e.kind, self.t.res.get(&e.id)) {
            (ExprKind::Name(_), Some(Res::Var(v))) => Some(*v),
            _ => None,
        }
    }
    /// Root variable of a place expression (`x`, `x.f`, `x[i].g`), None for temporaries.
    pub fn place_root(&self, e: &Expr) -> Option<VarId> {
        match &e.kind {
            ExprKind::Name(_) => self.var_of(e),
            ExprKind::Field(b, _) if matches!(self.t.res.get(&e.id), Some(Res::Field(_))) => {
                self.place_root(b)
            }
            // dict elements are read as copies: never a place
            ExprKind::Index(b, _) if !self.is_dict_index(e) => self.place_root(b),
            _ => None,
        }
    }
    fn unify_at(&mut self, span: Span, want: &Ty, got: &Ty) -> bool {
        if self.inf.unify(want, got) {
            return true;
        }
        let (w, gt) = (self.name(want), self.name(got));
        let mut d = Diag::error(span, format!("kiểu không khớp: cần `{w}`, nhận `{gt}`"));
        let num = |s: &str| {
            [
                "int", "float", "f32", "i8", "i16", "i32", "u8", "u16", "u32", "u64",
            ]
            .contains(&s)
        };
        if num(&w) && num(&gt) {
            d = d.help(format!(
                "không có chuyển kiểu ngầm giữa các kiểu số; dùng `.to_{}()`",
                if w == "int" { "int".into() } else { w.clone() }
            ));
        } else if w == "str" {
            d = d.help("tạo chuỗi bằng f-string: `f\"{x}\"`");
        }
        self.err(d);
        false
    }
    /// A list / array index: any integer type (converted to `int` when lowered).
    fn index_arg(&mut self, i: &'g Expr) {
        let t = self.expr(i);
        if !matches!(self.inf.shallow(&t), Ty::Int(_)) {
            self.unify_at(i.span, &INT, &t);
        }
    }
    fn index_in_array(&mut self, i: &Expr, element: &Ty, len: u32) {
        let Some(at) = self.constant_int(i) else {
            return;
        };
        if (0..i128::from(len)).contains(&at) {
            return;
        }
        let array = self.name(&Ty::Array(Box::new(element.clone()), len));
        self.err(
            Diag::error(i.span, format!("chỉ số {at} ngoài phạm vi của `{array}`"))
                .help(format!("chỉ số hợp lệ là 0 đến {}", len.saturating_sub(1))),
        );
    }
    fn constant_int(&self, e: &Expr) -> Option<i128> {
        let value = match self.t.res.get(&e.id) {
            Some(Res::Const(c)) => &self.g.consts[*c].value,
            _ => e,
        };
        match &value.kind {
            ExprKind::Lit(Lit::Int(v)) => i128::try_from(*v).ok(),
            ExprKind::Unary(UnOp::Neg, x) => match &x.kind {
                ExprKind::Lit(Lit::Int(v)) => i128::try_from(*v).ok().map(|v| -v),
                _ => None,
            },
            _ => None,
        }
    }
    fn expect(&mut self, e: &'g Expr, want: &Ty) -> Ty {
        let t = self.expr_want(e, want);
        self.unify_at(e.span, want, &t);
        t
    }
    /// Like `expr`, but a list literal is an `array[T, N]` when that is the expected type.
    fn expr_want(&mut self, e: &'g Expr, want: &Ty) -> Ty {
        if let (ExprKind::Lambda { params, body, .. }, Ty::Clo(.., send)) =
            (&e.kind, self.inf.shallow(want))
        {
            self.spans.insert(e.id, e.span);
            let t = self.lambda(e, params, body, want, true);
            if send {
                // `+ Send` closure type: the new closure may capture only `Send` values
                for (v, span) in self.t.lambdas[&e.id].captures.clone() {
                    self.send_var(v, span);
                }
            }
            self.t.expr_ty.insert(e.id, t.clone());
            return t;
        }
        // a list literal for `list[fn(..) + Send]`: each element meets the element type
        if let (ExprKind::List(es), Ty::List(el)) = (&e.kind, self.inf.shallow(want)) {
            if matches!(self.inf.shallow(&el), Ty::Clo(.., true)) {
                for x in es {
                    self.expect(x, &el);
                }
                let ty = Ty::List(el);
                self.spans.insert(e.id, e.span);
                self.t.expr_ty.insert(e.id, ty.clone());
                return ty;
            }
        }
        if let (ExprKind::List(es), Ty::Array(el, n)) = (&e.kind, self.inf.shallow(want)) {
            let ty = Ty::Array(el.clone(), n);
            for x in es {
                self.expect(x, &el);
            }
            if es.len() != n as usize {
                let m = format!(
                    "mảng `{}` cần đúng {n} phần tử, có {}",
                    self.name(&ty),
                    es.len()
                );
                self.err(Diag::error(e.span, m));
            }
            self.spans.insert(e.id, e.span);
            self.t.expr_ty.insert(e.id, ty.clone());
            return ty;
        }
        if let ExprKind::If { cond, then, else_ } = &e.kind {
            self.spans.insert(e.id, e.span);
            let t = self.if_expr(cond, then, else_, Some(want));
            self.t.expr_ty.insert(e.id, t.clone());
            return t;
        }
        // a top-level fn name where a `cfn(..)` is expected becomes its C function pointer
        if matches!(self.inf.shallow(want), Ty::CFn(..))
            && matches!(&e.kind, ExprKind::Name(_))
            && matches!(self.resolve_path(e), Some(P::Fn(_)))
        {
            return self.c_callback(e, want);
        }
        if let Ty::Clo(.., send) = self.inf.shallow(want) {
            if let Some((ps, r)) = self.named_fn(e, send) {
                let t = Ty::Clo(ps, r, send);
                self.spans.insert(e.id, e.span);
                self.t.expr_ty.insert(e.id, t.clone());
                return t;
            }
        }
        let t = self.expr(e);
        if let (Ty::Clo(_, _, ws), Ty::Clo(ps, r, gs)) =
            (self.inf.shallow(want), self.inf.shallow(&t))
        {
            if ws && !gs {
                // plain closure -> `+ Send`: provable only for `let f = fn...` (captures checked)
                if let Some(v) = self.var_of(e).filter(|v| self.clo_origin.contains_key(v)) {
                    self.send_var(v, e.span);
                    return Ty::Clo(ps, r, true);
                }
            } else if gs && !ws {
                return Ty::Clo(ps, r, false); // `Send` closure used as a plain one
            }
        }
        t
    }

    // ------------------------------------------------------------ statements

    fn block(&mut self, b: &'g Block, tail: bool) {
        self.scopes.push(vec![]);
        let frozen = self.frozen.len();
        let mut loans: Vec<Loan> = vec![];
        let n = b.stmts.len();
        for (i, s) in b.stmts.iter().enumerate() {
            let old = self.frozen.len();
            self.stmt(s, tail && i + 1 == n);
            self.follow_loans(&mut loans, s);
            if let StmtKind::Let { pat, .. } = &s.kind {
                let new = self.frozen[old..].iter();
                loans.extend(new.map(|(root, span)| Loan::new(*root, *span, pat)));
            }
            loans.retain(|l| l.used_by(&b.stmts[i + 1..]));
            self.frozen.truncate(frozen);
            self.frozen.extend(loans.iter().map(|l| (l.root, l.span)));
        }
        self.frozen.truncate(frozen);
        self.scopes.pop();
    }

    fn follow_loans(&self, loans: &mut [Loan], s: &Stmt) {
        if loans.is_empty() {
            return;
        }
        let mut bound = vec![];
        if let StmtKind::Let { pat, .. } = &s.kind {
            borrowck::pat_names(pat, &mut bound);
            bound.retain(|n| {
                self.lookup_var(n).is_none_or(|v| {
                    self.ref_bound.contains(&v) || self.holds_ref(&self.t.vars[v].ty)
                })
            });
        }
        let target = |e: &Expr| self.t.expr_ty.get(&e.id).is_none_or(|t| self.holds_ref(t));
        for l in loans {
            l.follow(s, &target, &bound);
        }
    }

    fn holds_ref(&self, t: &Ty) -> bool {
        match self.inf.shallow(t) {
            Ty::Unit | Ty::Never | Ty::Bool | Ty::Char | Ty::Str | Ty::Int(_) | Ty::Float(_) => {
                false
            }
            Ty::List(t) | Ty::Array(t, _) | Ty::Rc(t, _) | Ty::Weak(t) => self.holds_ref(&t),
            Ty::Dict(k, v) => self.holds_ref(&k) || self.holds_ref(&v),
            Ty::Tuple(ts) => ts.iter().any(|t| self.holds_ref(t)),
            Ty::Adt(a, ts) => self.g.adts[a].is_ref || ts.iter().any(|t| self.holds_ref(t)),
            _ => true,
        }
    }

    fn state(&self) -> (MoveState, bool) {
        (self.moved.clone(), self.reachable)
    }
    fn set_state(&mut self, s: (MoveState, bool)) {
        self.moved = s.0;
        self.reachable = s.1;
    }
    fn merge(&mut self, outs: Vec<(MoveState, bool)>) {
        let mut m = MoveState::default();
        let mut r = false;
        for (s, reach) in outs {
            if reach {
                m.union(&s);
                r = true;
            }
        }
        self.moved = m;
        self.reachable = r;
    }

    fn stmt(&mut self, s: &'g Stmt, tail: bool) {
        let ret = self.t.ret.clone();
        match &s.kind {
            StmtKind::Let {
                mutable,
                pat,
                ty,
                value,
            } => {
                let at = ty.as_ref().map(|te| {
                    self.g
                        .resolve_ty(te, self.module, &self.gen_names, &mut self.diags)
                        .subst(&self.targs)
                });
                let t = match at {
                    Some(at) => {
                        let vt = self.expr_want(value, &at);
                        self.unify_at(value.span, &at, &vt);
                        at
                    }
                    None => self.expr(value),
                };
                if matches!(self.inf.shallow(&t), Ty::Unit) {
                    self.err(
                        Diag::error(value.span, "biểu thức này không có giá trị (kiểu `()`)")
                            .help("gọi nó như một câu lệnh riêng"),
                    );
                }
                // `let r = f(x)` with `f -> ref T` is a read-only borrow of `x`'s root (frozen)
                let src = (!*mutable && matches!(pat.kind, PatKind::Ident(_)))
                    .then(|| self.ref_call_src(value))
                    .flatten()
                    .and_then(|s| self.ref_root(s));
                let is_view = self.is_view(&t);
                let view_roots = self.view_value(value);
                self.frozen
                    .extend(view_roots.into_iter().map(|r| (r, value.span)));
                let origins = if is_view {
                    self.value_origins(value)
                } else {
                    src.and_then(|_| self.ref_call_src(value))
                        .and_then(|s| self.place_origins(s))
                };
                match src {
                    Some(root) => {
                        self.bind_pat(pat, &t, PatMode::Bind);
                        if let PatKind::Ident(n) = &pat.kind {
                            if let Some(v) = self.lookup_var(n) {
                                self.ref_bound.insert(v);
                            }
                        }
                        self.frozen.push((root, value.span));
                    }
                    None => {
                        self.bind_pat(pat, &t, PatMode::Let(*mutable));
                    }
                }
                if let Some(origins) = origins {
                    let mut names = vec![];
                    borrowck::pat_names(pat, &mut names);
                    let vars: Vec<VarId> =
                        names.iter().filter_map(|n| self.lookup_var(n)).collect();
                    self.origins
                        .extend(vars.into_iter().map(|v| (v, origins.clone())));
                }
                // `let f = fn...`: remember the lambda, so S5 can look at what `f` captures
                // (only an immutable `let`: a `var` could be reassigned to another closure)
                if let (ExprKind::Lambda { .. }, PatKind::Ident(n), false) =
                    (&value.kind, &pat.kind, *mutable)
                {
                    if let Some(v) = self.lookup_var(n) {
                        self.clo_origin.insert(v, value.id);
                    }
                }
            }
            StmtKind::Assign { target, op, value } => self.assign(s, target, *op, value),
            StmtKind::Return(v) => {
                match v {
                    Some(x) => {
                        self.ret_direct = Some(x.id);
                        let t = self.expr_want(x, &ret);
                        self.ret_direct = None;
                        if !self.inf.unify(&ret, &t) {
                            let m = format!(
                                "sai kiểu trả về: hàm trả `{}`, nhận `{}`",
                                self.name(&ret),
                                self.name(&t)
                            );
                            self.err(
                                Diag::error(x.span, m).note(
                                    self.g.fns[self.f].decl.span,
                                    "kiểu trả về khai báo ở đây",
                                ),
                            );
                        }
                        self.return_move(x);
                    }
                    None => {
                        let bad = match self.inf.shallow(&ret) {
                            Ty::Var(_) => !self.inf.unify(&ret, &Ty::Unit), // lambda
                            r => r != Ty::Unit && !r.is_err(),
                        };
                        if bad {
                            let m = format!("hàm phải trả về giá trị kiểu `{}`", self.name(&ret));
                            self.err(Diag::error(s.span, m));
                        }
                    }
                }
                self.reachable = false;
            }
            StmtKind::Break | StmtKind::Continue => {
                let is_break = matches!(s.kind, StmtKind::Break);
                let st = self.moved.clone();
                match self.loops.last_mut() {
                    None => {
                        let w = if is_break { "break" } else { "continue" };
                        self.err(Diag::error(s.span, format!("`{w}` nằm ngoài vòng lặp")));
                    }
                    Some(l) => {
                        if self.reachable {
                            if is_break {
                                l.breaks.push(st);
                            } else {
                                l.conts.push(st);
                            }
                        }
                        if is_break {
                            l.has_break = true;
                        }
                    }
                }
                self.reachable = false;
            }
            StmtKind::Pass | StmtKind::Contract(..) => {}
            StmtKind::If { branches, else_ } => {
                let mut outs = vec![];
                for (c, b) in branches {
                    self.expect(c, &Ty::Bool);
                    let entry = self.state();
                    self.block(b, tail && else_.is_some());
                    outs.push(self.state());
                    self.set_state(entry);
                }
                match else_ {
                    Some(b) => {
                        self.block(b, tail);
                        outs.push(self.state());
                    }
                    None => outs.push(self.state()),
                }
                self.merge(outs);
            }
            StmtKind::While { cond, body } => {
                let infinite = matches!(cond.kind, ExprKind::Lit(Lit::Bool(true)));
                self.expect(cond, &Ty::Bool);
                self.invariants(body);
                let has_break = self.loop_body(body, None);
                if infinite && !has_break {
                    self.reachable = false;
                }
            }
            StmtKind::For { pat, iter, body } => {
                let mut root = None;
                let elem = match &iter.kind {
                    ExprKind::Call { callee, args } if matches!(&callee.kind, ExprKind::Name(n) if n == "range" && self.lookup_var(n).is_none()) =>
                    {
                        self.t.range_for.insert(s.id);
                        let t = self.inf.fresh(VarKind::Int);
                        if args.is_empty() || args.len() > 2 {
                            self.err(Diag::error(
                                iter.span,
                                "`range` nhận 1 hoặc 2 đối số: `range(n)` / `range(a, b)`",
                            ));
                        }
                        for a in args {
                            self.expect(&a.value, &t);
                        }
                        self.record_hover(
                            callee.span,
                            PendingHoverKind::Text("fn range(...)".to_string()),
                        );
                        self.t.expr_ty.insert(iter.id, Ty::Unit);
                        t
                    }
                    _ => {
                        let it = self.expr(iter);
                        root = self.ref_root(iter);
                        match self.inf.shallow(&it) {
                            Ty::List(e) | Ty::Array(e, _) => *e,
                            Ty::Dict(k, _) => *k,
                            Ty::Err => Ty::Err,
                            Ty::Str => {
                                self.err(
                                    Diag::error(
                                        iter.span,
                                        "không duyệt trực tiếp `str` bằng `for`",
                                    )
                                    .help("dùng `s.chars()` hoặc `s.lines()`"),
                                );
                                Ty::Err
                            }
                            Ty::Var(_) => {
                                self.err(Diag::error(iter.span, "chưa biết kiểu của biểu thức được duyệt").help("ghi kiểu khi khai báo biến, ví dụ `let xs: list[int] = []`"));
                                Ty::Err
                            }
                            t => {
                                let m =
                                    format!("kiểu `{}` không duyệt được bằng `for`", self.name(&t));
                                self.err(
                                    Diag::error(iter.span, m)
                                        .help("duyệt `list[T]` hoặc `range(a, b)`"),
                                );
                                Ty::Err
                            }
                        }
                    }
                };
                let over_range = self.t.range_for.contains(&s.id);
                if !over_range {
                    self.invariants(body);
                }
                self.scopes.push(vec![]);
                self.bind_pat(pat, &elem, PatMode::Loop);
                if over_range {
                    self.invariants(body);
                }
                self.loop_body(body, root.map(|r| (r, iter.span)));
                self.scopes.pop();
            }
            StmtKind::Match { scrut, arms } => {
                let st = self.expr(scrut);
                let root = self.ref_root(scrut);
                let entry = self.state();
                let mut outs = vec![];
                for arm in arms {
                    self.scopes.push(vec![]);
                    let noncopy = self.bind_pat(&arm.pat, &st, PatMode::Bind);
                    let fr = noncopy && root.is_some();
                    if fr {
                        self.frozen.push((root.unwrap(), arm.pat.span));
                    }
                    self.block(&arm.body, tail);
                    if fr {
                        self.frozen.pop();
                    }
                    self.scopes.pop();
                    outs.push(self.state());
                    self.set_state(entry.clone());
                }
                if arms.is_empty() {
                    outs.push(entry);
                }
                self.merge(outs);
                self.matches
                    .push((s.span, st, arms.iter().map(|a| &a.pat).collect()));
            }
            StmtKind::Unsafe(b) => {
                self.unsafe_depth += 1;
                self.block(b, tail);
                self.unsafe_depth -= 1;
            }
            StmtKind::When { cond, body } => match eval_when(cond, &self.g.target) {
                Ok(true) => self.block(body, tail),
                Ok(false) => {}
                Err(d) => self.err(d),
            },
            StmtKind::Expr(x) => {
                if tail && ret != Ty::Unit {
                    self.ret_direct = Some(x.id);
                    let t = self.expr_want(x, &ret);
                    self.ret_direct = None;
                    if !self.inf.unify(&ret, &t) {
                        let m = format!(
                            "sai kiểu trả về: hàm trả `{}`, câu lệnh cuối có kiểu `{}`",
                            self.name(&ret),
                            self.name(&t)
                        );
                        self.err(
                            Diag::error(x.span, m)
                                .note(self.g.fns[self.f].decl.span, "kiểu trả về khai báo ở đây"),
                        );
                    }
                    self.return_move(x);
                    self.t.tail_ret.insert(s.id);
                    self.reachable = false;
                } else {
                    let t = self.expr(x);
                    match self.inf.shallow(&t) {
                        Ty::Never => self.reachable = false,
                        Ty::Task(_)
                            if match self.t.res.get(&x.id) {
                                // an `async fn` or a plain fn returning `task.Task` (`s.read(n)`)
                                Some(Res::Call(CallRes::Fn { .. } | CallRes::Sleep)) => true,
                                _ => false,
                            } =>
                        {
                            self.err(
                                Diag::error(x.span, "kết quả `task.Task` của lời gọi `async fn` bị bỏ đi")
                                    .help("viết `await f(...)` để đợi kết quả, hoặc `g.spawn(f(...))` trong `task.group`"),
                            );
                        }
                        Ty::Adt(a, _) if a == self.g.result && self.g.modules[self.module].user => {
                            self.err(
                                Diag::warning(x.span, "`Result` bị bỏ qua: nếu thao tác lỗi thì chương trình không biết")
                                    .help("thêm `?`, xử lý bằng `match`, hoặc viết `let _ = ...` khi cố ý bỏ qua"),
                            );
                        }
                        _ => {}
                    }
                }
            }
        }
    }

    /// In a `-> ref T` function the returned value must be a place of the borrowed parameter.
    fn ref_return(&mut self, x: &Expr) {
        let fd = &self.g.fns[self.f];
        if !fd.decl.ret_ref || !self.lambdas.is_empty() {
            return;
        }
        let Some(pv) = ref_param(self.g, self.f) else {
            return; // reported in check_fn
        };
        // parameters are the first variables
        if !self.derived_from(x, pv) {
            let m = format!(
                "giá trị trả về kiểu `ref` phải lấy từ tham số `{}`",
                self.t.vars[pv].name
            );
            self.err(Diag::error(x.span, m).help(
                "trả về một place của tham số đó (`xs[0]`, `self.field`) hoặc kết quả `ref` của hàm khác trên nó",
            ));
        }
    }

    fn derived_from(&self, e: &Expr, pv: VarId) -> bool {
        match &e.kind {
            ExprKind::Name(_) => self.var_of(e) == Some(pv),
            ExprKind::Field(b, _) if matches!(self.t.res.get(&e.id), Some(Res::Field(_))) => {
                self.derived_from(b, pv)
            }
            ExprKind::Index(b, _) if !self.is_dict_index(e) => self.derived_from(b, pv),
            ExprKind::Call { .. } => self
                .ref_call_src(e)
                .is_some_and(|s| self.derived_from(s, pv)),
            _ => false,
        }
    }

    fn is_view(&self, t: &Ty) -> bool {
        self.g.has_ref_field(&self.inf.zonk(t))
    }

    fn is_view_expr(&self, e: &Expr) -> bool {
        self.t.expr_ty.get(&e.id).is_some_and(|t| self.is_view(t))
    }

    fn view_value(&mut self, e: &Expr) -> Vec<VarId> {
        if !self.is_view_expr(e) {
            return vec![];
        }
        let mut roots = vec![];
        self.view_sites(e, &mut roots);
        let changed = borrowck::nested_changes(self, e);
        if let Some(root) = roots.iter().find(|r| changed.contains(r)) {
            let n = self.t.vars[*root].name.clone();
            self.err(
                Diag::error(
                    e.span,
                    format!("`{n}` đang được mượn sửa (`inout`) hoặc bị move trong khi biểu thức còn giữ tham chiếu vào nó"),
                )
                .help("tách thành hai câu lệnh"),
            );
        }
        roots
    }

    fn view_sites(&mut self, e: &Expr, roots: &mut Vec<VarId>) {
        match &e.kind {
            ExprKind::Tuple(es) => es.iter().for_each(|x| self.view_sites(x, roots)),
            ExprKind::If { then, else_, .. } => {
                self.view_sites(then, roots);
                self.view_sites(else_, roots);
            }
            ExprKind::Call { .. } if self.is_view_expr(e) => {
                self.view_ok.insert(e.id);
                for source in self.view_sources(e).unwrap_or_default() {
                    match source {
                        ViewSource::Value(x) => self.view_sites(x, roots),
                        ViewSource::Place(x) => match self.ref_root(x) {
                            Some(root) => roots.push(root),
                            None => self.err(
                                Diag::error(
                                    x.span,
                                    "view phải mượn từ một biến, không phải giá trị tạm",
                                )
                                .help("lưu giá trị vào biến trước: `let nguon = ...`"),
                            ),
                        },
                    }
                }
            }
            _ => {}
        }
    }

    fn view_sources<'e>(&self, e: &'e Expr) -> Option<Vec<ViewSource<'e>>> {
        if let Some(src) = self.call_src(e, |cx, fd| cx.g.has_ref_field(&fd.ret)) {
            return Some(vec![if self.is_view_expr(src) {
                ViewSource::Value(src)
            } else {
                ViewSource::Place(src)
            }]);
        }
        let (ExprKind::Call { args, .. }, Some(Res::Call(CallRes::Struct { ty, order }))) =
            (&e.kind, self.t.res.get(&e.id))
        else {
            return None;
        };
        let Ty::Adt(a, _) = self.inf.shallow(ty) else {
            return None;
        };
        let mut out = vec![];
        for (k, i) in order.iter().enumerate() {
            let Some(arg) = args.get(*i).map(|a| &a.value) else {
                continue;
            };
            if self.g.adts[a].ref_fields[k] {
                out.push(match (self.ref_call_src(arg), &arg.kind) {
                    (Some(src), _) => ViewSource::Place(src),
                    (None, ExprKind::Field(view, _)) if self.is_ref_field(arg) => {
                        ViewSource::Value(view)
                    }
                    _ => return None,
                });
            } else if self.is_view_expr(arg) {
                out.push(ViewSource::Value(arg));
            }
        }
        Some(out)
    }

    fn is_ref_field(&self, e: &Expr) -> bool {
        let (ExprKind::Field(b, _), Some(Res::Field(i))) = (&e.kind, self.t.res.get(&e.id)) else {
            return false;
        };
        matches!(
            self.t.expr_ty.get(&b.id).map(|t| self.inf.shallow(t)),
            Some(Ty::Adt(a, _)) if self.g.adts[a].ref_fields.get(*i) == Some(&true)
        )
    }

    fn value_origins(&self, e: &Expr) -> Option<Vec<Origin>> {
        let join = |es: Vec<&Expr>| {
            let mut out = vec![];
            for x in es.into_iter().filter(|x| self.is_view_expr(x)) {
                out.extend(self.value_origins(x)?);
            }
            Some(out)
        };
        match &e.kind {
            ExprKind::Name(_) => self.origins.get(&self.var_of(e)?).cloned(),
            ExprKind::Field(b, _) => self.value_origins(b),
            ExprKind::Tuple(es) => join(es.iter().collect()),
            ExprKind::If { then, else_, .. } => join(vec![then, else_]),
            ExprKind::Call { .. } => {
                let mut out = vec![];
                for source in self.view_sources(e)? {
                    out.extend(match source {
                        ViewSource::Value(x) => self.value_origins(x)?,
                        ViewSource::Place(x) => self.place_origins(x)?,
                    });
                }
                Some(out)
            }
            _ => None,
        }
    }

    fn place_origins(&self, e: &Expr) -> Option<Vec<Origin>> {
        match &e.kind {
            ExprKind::Name(_) => {
                let v = self.var_of(e)?;
                if self.ref_bound.contains(&v) {
                    return self.origins.get(&v).cloned();
                }
                Some(vec![Origin::slot(v)])
            }
            ExprKind::Field(b, _) if self.is_ref_field(e) => self.value_origins(b),
            ExprKind::Field(b, _) if matches!(self.t.res.get(&e.id), Some(Res::Field(_))) => {
                self.place_origins(b)
            }
            ExprKind::Index(b, _) if !self.is_dict_index(e) => self.place_origins(b),
            ExprKind::Call { .. } => self.place_origins(self.ref_call_src(e)?),
            _ => None,
        }
    }

    fn view_return(&mut self, x: &Expr) {
        if !self.lambdas.is_empty() || !self.is_view_expr(x) {
            return;
        }
        let Some(pv) = ref_param(self.g, self.f) else {
            return;
        };
        self.view_value(x);
        let want = Origin {
            var: pv,
            through: self.is_view(&self.t.vars[pv].ty),
        };
        if !self
            .value_origins(x)
            .is_some_and(|o| o.iter().all(|o| *o == want))
        {
            let m = format!(
                "view trả về phải mượn từ tham số `{}`, không phải từ biến của hàm này",
                self.t.vars[pv].name
            );
            self.err(Diag::error(x.span, m).help(
                "biến của hàm bị hủy khi hàm kết thúc; tạo view từ chính tham số đó, hoặc trả giá trị thường (bản sao)",
            ));
        }
    }

    fn view_assign(&mut self, target: &Expr, value: &Expr) {
        self.view_value(value);
        let held = self.var_of(target).and_then(|v| self.origins.get(&v));
        let fits = match (held, self.value_origins(value)) {
            (Some(held), Some(new)) => new.iter().all(|o| held.contains(o)),
            _ => false,
        };
        if !fits {
            self.err(
                Diag::error(
                    value.span,
                    format!("không gán được view này vào `{}`: nó mượn từ một nguồn khác", borrowck::expr_text(target)),
                )
                .help("biến giữ view chỉ nhận view cùng nguồn với lúc khai báo; dùng `let` mới cho nguồn khác"),
            );
        }
    }

    fn ref_root(&self, e: &Expr) -> Option<VarId> {
        self.ref_result_root(e).or_else(|| self.place_root(e))
    }

    fn ref_result_root(&self, e: &Expr) -> Option<VarId> {
        match &e.kind {
            ExprKind::Field(b, _) if matches!(self.t.res.get(&e.id), Some(Res::Field(_))) => {
                self.ref_result_root(b)
            }
            ExprKind::Index(b, _) if !self.is_dict_index(e) => self.ref_result_root(b),
            _ => self.ref_call_src(e).and_then(|s| self.ref_root(s)),
        }
    }

    fn ref_result_outlives(&mut self, held: &Expr, later: &Expr) {
        let Some(root) = self.ref_result_root(held) else {
            return;
        };
        if borrowck::nested_changes(self, later).contains(&root) {
            let n = self.t.vars[root].name.clone();
            self.err(
                Diag::error(
                    later.span,
                    format!("`{n}` đang được mượn sửa (`inout`) hoặc bị move trong khi biểu thức còn giữ tham chiếu vào nó"),
                )
                .note(held.span, "tham chiếu lấy ở đây")
                .help("tách thành hai câu lệnh"),
            );
        }
    }

    /// For a call of a `-> ref T` function: the argument the result borrows from.
    fn ref_call_src<'e>(&self, e: &'e Expr) -> Option<&'e Expr> {
        self.call_src(e, |_, fd| fd.decl.ret_ref)
    }

    fn call_src<'e>(&self, e: &'e Expr, borrows: fn(&Self, &FnDef) -> bool) -> Option<&'e Expr> {
        let ExprKind::Call { callee, args } = &e.kind else {
            return None;
        };
        let Some(Res::Call(CallRes::Fn {
            f, order, method, ..
        })) = self.t.res.get(&e.id)
        else {
            return None;
        };
        if !borrows(self, &self.g.fns[*f]) {
            return None;
        }
        let k = ref_param(self.g, *f)?;
        if *method && k == 0 {
            return match &callee.kind {
                ExprKind::Field(b, _) => Some(b),
                _ => None,
            };
        }
        let i = *order.get(k - *method as usize)?;
        args.get(i).map(|a| &a.value)
    }

    fn return_move(&mut self, x: &Expr) {
        self.ref_return(x);
        self.view_return(x);
        if let Some(v) = self.var_of(x) {
            let k = self.t.vars[v].kind;
            if matches!(k, VKind::Local | VKind::Param(ParamMode::Owned))
                && !self.is_copy(&self.t.vars[v].ty)
                && !self.captured(v)
            {
                self.t.moves.insert(x.id);
            }
        }
    }

    fn function_contracts(&mut self, body: &'g Block) {
        for (kind, cond) in contracts(body) {
            if kind == ContractKind::Requires {
                self.clause(kind, cond);
            }
        }
        if !contracts(body).any(|(kind, _)| kind == ContractKind::Ensures) {
            return;
        }
        let decl = &self.g.fns[self.f].decl;
        if let Some(p) = decl.params.iter().find(|p| p.name == "result") {
            self.err(
                Diag::error(
                    p.span,
                    "hàm có `ensures` không được có tham số tên `result`",
                )
                .help("trong `ensures`, `result` là giá trị trả về; đổi tên tham số này"),
            );
            return;
        }
        let mut scope = vec![];
        if self.t.ret != Ty::Unit {
            let ret = self.t.ret.clone();
            let v = self.new_var("result", ret, false, VKind::Bind, decl.span);
            self.t.result = Some(v);
            scope.push(("result".to_string(), v));
        }
        self.scopes.push(scope);
        for (kind, cond) in contracts(body) {
            if kind == ContractKind::Ensures {
                self.clause(kind, cond);
            }
        }
        self.scopes.pop();
    }

    fn invariants(&mut self, body: &'g Block) {
        for (kind, cond) in contracts(body) {
            self.clause(kind, cond);
        }
    }

    fn clause(&mut self, kind: ContractKind, cond: &'g Expr) {
        self.contract = Some((kind, self.t.vars.len()));
        self.expect(cond, &Ty::Bool);
        self.contract = None;
    }

    fn not_in_contract(&mut self, span: Span, what: &str) {
        if let Some((kind, _)) = self.contract {
            let m = format!("không dùng `{what}` trong `{}` được", kind.word());
            self.err(
                Diag::error(span, m)
                    .help("điều kiện của hợp đồng phải là một biểu thức `bool` tính xong ngay"),
            );
        }
    }

    fn only_reads(&mut self, v: VarId, span: Span) -> bool {
        let Some((kind, watermark)) = self.contract else {
            return true;
        };
        if v >= watermark {
            return true;
        }
        let (n, word) = (self.t.vars[v].name.clone(), kind.word());
        self.err(
            Diag::error(span, format!("`{word}` chỉ được đọc, không được sửa hay move `{n}`"))
                .help("điều kiện của hợp đồng không được làm thay đổi chương trình; gọi hàm nhận tham số mượn, hoặc truyền bản sao"),
        );
        false
    }

    fn not_owned_at_exit(&mut self, v: VarId, span: Span) {
        let ensures = matches!(self.contract, Some((ContractKind::Ensures, _)));
        if ensures && matches!(self.t.vars[v].kind, VKind::Param(ParamMode::Owned)) {
            let n = self.t.vars[v].name.clone();
            self.err(
                Diag::error(span, format!("`ensures` không đọc được tham số `owned {n}`"))
                    .help(format!("lúc hàm trả về, `{n}` có thể đã bị move hay gán lại; dùng giá trị lúc vào hàm: `old({n})`, `old({n}.len())`...")),
            );
        }
    }

    fn old_value(&mut self, e: &Expr, args: &'g [Arg]) -> Ty {
        let in_ensures = matches!(self.contract, Some((ContractKind::Ensures, _)));
        if !in_ensures || !self.lambdas.is_empty() || args.len() != 1 {
            self.err(
                Diag::error(
                    e.span,
                    "`old(x)` chỉ dùng trong `ensures`, với đúng 1 đối số",
                )
                .help("`old(x)` là giá trị của `x` lúc vào hàm; không dùng được trong lambda"),
            );
            return Ty::Err;
        }
        let at_exit = self.scopes.split_off(1);
        let contract = self.contract;
        self.contract = contract.map(|(_, watermark)| (ContractKind::Requires, watermark));
        let t = self.expr(&args[0].value);
        self.contract = contract;
        self.scopes.extend(at_exit);
        let known = self.inf.shallow(&t);
        if !self.is_copy(&known) && !known.is_err() {
            let m = format!("`old` cần kiểu Copy, nhận `{}`", self.name(&known));
            self.err(
                Diag::error(args[0].value.span, m)
                    .help("giữ lại phần cần so sánh, ví dụ `old(xs.len())` hoặc `old(p.x)`"),
            );
        }
        self.t.res.insert(e.id, Res::Call(CallRes::Old));
        t
    }

    /// Returns whether the loop has a `break`.
    fn loop_body(&mut self, body: &'g Block, frozen: Option<(VarId, Span)>) -> bool {
        let entry = self.state();
        self.loops.push(LoopCx {
            watermark: self.t.vars.len(),
            breaks: vec![],
            conts: vec![],
            has_break: false,
        });
        if let Some(f) = frozen {
            self.frozen.push(f);
        }
        self.block(body, false);
        if frozen.is_some() {
            self.frozen.pop();
        }
        let lp = self.loops.pop().unwrap();
        let mut end = MoveState::default();
        if self.reachable {
            end.union(&self.moved);
        }
        for c in &lp.conts {
            end.union(c);
        }
        for (v, sp) in end.iter() {
            if v < lp.watermark && !entry.0.contains(v) {
                let n = self.t.vars[v].name.clone();
                self.err(
                    Diag::error(sp, format!("biến `{n}` bị move trong vòng lặp, lần lặp sau sẽ dùng giá trị đã move"))
                        .note(self.t.vars[v].span, "biến khai báo ngoài vòng lặp ở đây")
                        .help(format!("tạo bản sao trong vòng lặp (`let {n}2 = {n}`) rồi truyền bản sao, hoặc gán lại `{n}` trước lần lặp sau")),
                );
            }
        }
        let mut after = entry.0.clone();
        after.union(&end);
        for b in &lp.breaks {
            after.union(b);
        }
        self.moved = after;
        self.reachable = entry.1;
        lp.has_break
    }

    fn assign(&mut self, s: &'g Stmt, target: &'g Expr, op: AssignOp, value: &'g Expr) {
        // a list literal needs the target's type first (it may be an array); so does a function name
        // (it becomes a C function pointer when the target is a `cfn(..)`)
        let mut pre = None;
        let fn_name = matches!(&value.kind, ExprKind::Name(n) if self.lookup_var(n).is_none())
            && matches!(self.resolve_path(value), Some(P::Fn(_)));
        if matches!(value.kind, ExprKind::List(_)) || fn_name {
            pre = match &target.kind {
                ExprKind::Field(..) | ExprKind::Index(..) => {
                    self.write_target = (op == AssignOp::Set).then(|| write_root(target));
                    Some(self.expr(target))
                }
                ExprKind::Name(n) => self.lookup_var(n).map(|v| self.t.vars[v].ty.clone()),
                _ => None,
            };
        }
        let vt = match &pre {
            Some(t) => self.expr_want(value, t),
            None => self.expr(value),
        };
        let tt = match &target.kind {
            ExprKind::Name(n) => match self.lookup_var(n) {
                Some(v) => {
                    self.t.res.insert(target.id, Res::Var(v));
                    self.record_hover(target.span, PendingHoverKind::Variable(v));
                    self.note_var(target.span, v);
                    if op != AssignOp::Set {
                        self.use_var(v, target.span);
                    }
                    self.t.vars[v].ty.clone()
                }
                None => self.expr(target),
            },
            ExprKind::Field(..) | ExprKind::Index(..) => match pre {
                Some(t) => t,
                None => {
                    self.write_target = (op == AssignOp::Set).then(|| write_root(target));
                    self.expr(target)
                }
            },
            _ => {
                self.err(Diag::error(
                    target.span,
                    "vế trái của phép gán phải là biến, field, phần tử list hoặc `d[k]`",
                ));
                Ty::Err
            }
        };
        self.t.expr_ty.insert(target.id, tt.clone());
        if !self.inf.unify(&tt, &vt) {
            let m = format!(
                "sai kiểu khi gán: `{}` có kiểu `{}`, giá trị có kiểu `{}`",
                borrowck::expr_text(target),
                self.name(&tt),
                self.name(&vt)
            );
            self.err(Diag::error(value.span, m));
        }
        match op {
            AssignOp::Set => {}
            AssignOp::Add => self
                .deferred
                .push((tt.clone(), Need::NumOrStr, s.span, "+=")),
            _ => self
                .deferred
                .push((tt.clone(), Need::Num, s.span, "phép gán kết hợp")),
        }
        if !tt.is_err() {
            match &target.kind {
                // `d[k] = v` inserts: the dict itself is written
                ExprKind::Index(b, _) if self.is_dict_index(target) => {
                    self.check_mut_place(b, MutWhy::Assign)
                }
                _ => self.check_mut_place(target, MutWhy::Assign),
            }
        }
        if op == AssignOp::Set {
            if let Some(v) = self.var_of(target) {
                self.moved.remove(v);
            }
            if self.is_view(&tt) {
                self.view_assign(target, value);
            }
        }
    }

    /// Mutability + freezing check for a place being written (assignment, inout argument,
    /// mutating method receiver).
    pub fn check_mut_place(&mut self, e: &Expr, why: MutWhy) {
        fn through_dict(cx: &Cx, e: &Expr) -> bool {
            match &e.kind {
                ExprKind::Index(b, _) => cx.is_dict_index(e) || through_dict(cx, b),
                ExprKind::Field(b, _) => through_dict(cx, b),
                _ => false,
            }
        }
        let mut cur = e;
        while let ExprKind::Field(b, _) | ExprKind::Index(b, _) = &cur.kind {
            if let (ExprKind::Field(..), Some(Res::Field(i))) = (&cur.kind, self.t.res.get(&cur.id))
            {
                let bt = self.t.expr_ty.get(&b.id).map(|t| self.inf.shallow(t));
                if matches!(bt, Some(Ty::Adt(a, _)) if self.g.adts[a].ref_fields.get(*i) == Some(&true))
                {
                    self.err(
                        Diag::error(e.span, "field `ref` chỉ đọc, không sửa được")
                            .help("tạo lại view bằng `let v = View(...)`"),
                    );
                    return;
                }
            }
            cur = b;
        }
        if self.place_root(e).is_none() && through_dict(self, e) {
            self.err(
                Diag::error(
                    e.span,
                    "không sửa trực tiếp được bên trong phần tử dict (`d[k]` là bản sao)",
                )
                .help("đọc ra biến `var x = d[k]`, sửa `x`, rồi gán lại `d[k] = x`"),
            );
            return;
        }
        let Some(v) = self.place_root(e) else {
            match why {
                MutWhy::Assign => self.err(Diag::error(e.span, "không gán được vào giá trị tạm")),
                MutWhy::Inout => self.err(
                    Diag::error(
                        e.span,
                        "đối số `inout` phải là biến khai báo bằng `var`, không phải giá trị tạm",
                    )
                    .help("lưu vào biến trước: `var tmp = ...` rồi truyền `tmp`"),
                ),
                MutWhy::Method => self.err(
                    Diag::error(e.span, "method này sửa giá trị, cần gọi trên biến `var`")
                        .help("lưu vào biến trước: `var tmp = ...`"),
                ),
            }
            return;
        };
        if !self.only_reads(v, e.span) {
            return;
        }
        let vi = self.t.vars[v].clone();
        let n = &vi.name;
        let tyn = self.name(&vi.ty);
        if self.captured(v) {
            self.err(
                Diag::error(
                    e.span,
                    format!("closure chỉ được đọc biến `{n}` bắt từ bên ngoài"),
                )
                .note(vi.span, "khai báo ở đây")
                .help("trả giá trị mới ra bằng `return`, hoặc gửi qua channel"),
            );
            return;
        }
        let d = match vi.kind {
            VKind::Local if !vi.mutable => Some(
                match why {
                    MutWhy::Assign => Diag::error(
                        e.span,
                        format!("không gán được: `{n}` khai báo bằng `let` (bất biến)"),
                    ),
                    MutWhy::Inout => Diag::error(
                        e.span,
                        format!("`{n}` khai báo bằng `let`, không truyền vào `inout` được"),
                    ),
                    MutWhy::Method => {
                        Diag::error(e.span, format!("`{n}` khai báo bằng `let`, không sửa được"))
                    }
                }
                .note(vi.span, "khai báo ở đây")
                .help(format!("đổi thành `var {n}`")),
            ),
            VKind::Param(ParamMode::Borrow) if n == "self" => Some(
                Diag::error(e.span, "không sửa được `self` trong method mượn đọc")
                    .note(vi.span, "`self` mượn chỉ đọc")
                    .help("dùng `inout self`"),
            ),
            VKind::Param(ParamMode::Borrow) => Some(
                Diag::error(
                    e.span,
                    format!("không sửa được `{n}`: tham số mượn chỉ đọc"),
                )
                .note(vi.span, "tham số khai báo ở đây")
                .help(format!("khai báo `{n}: inout {tyn}`")),
            ),
            VKind::Bind => Some(
                Diag::error(
                    e.span,
                    format!("không sửa được `{n}`: biến của `match`/`for` chỉ đọc"),
                )
                .note(vi.span, "khai báo ở đây")
                .help("sửa qua biến gốc, hoặc chép ra `var` mới"),
            ),
            _ => None,
        };
        if let Some(d) = d {
            self.err(d);
            return;
        }
        if let Some((_, sp)) = self.frozen.iter().rev().find(|(r, _)| *r == v).copied() {
            self.err(
                Diag::error(e.span, format!("không sửa được `{n}` khi đang duyệt hoặc match nó (`{n}` bị đóng băng)"))
                    .note(sp, "đang duyệt/match ở đây")
                    .help("duyệt theo chỉ số (`for i in range(0, xs.len())`), hoặc sửa sau khi vòng lặp/match kết thúc; với `let r = f(x)` thì sửa sau lần dùng `r` cuối cùng"),
            );
        }
    }

    /// Is `v` declared outside the lambda being checked (so read through a capture)?
    fn captured(&self, v: VarId) -> bool {
        self.lambdas.last().is_some_and(|l| v < l.watermark)
    }

    /// Record a use of `v`: every enclosing lambda declared after it captures it.
    fn touch(&mut self, v: VarId, span: Span) {
        for l in &mut self.lambdas {
            if v < l.watermark && !l.captures.iter().any(|(c, _)| *c == v) {
                l.captures.push((v, span));
            }
        }
    }

    fn use_var(&mut self, v: VarId, span: Span) {
        if !self.reachable {
            return;
        }
        if let Some(ms) = self.moved.get(v) {
            let n = self.t.vars[v].name.clone();
            self.err(
                Diag::error(span, format!("biến `{n}` đã bị move"))
                    .note(ms, "move tại đây")
                    .help(format!("tạo bản sao trước khi truyền (`let {n}2 = {n}`), hoặc đổi tham số thành mượn (bỏ `owned`)")),
            );
            self.moved.remove(v); // report once
        }
    }

    fn do_move(&mut self, v: VarId, span: Span) {
        if !self.only_reads(v, span) {
            return;
        }
        if let Some((_, sp)) = self.frozen.iter().rev().find(|(r, _)| *r == v).copied() {
            let n = self.t.vars[v].name.clone();
            self.err(
                Diag::error(
                    span,
                    format!("không move được `{n}` khi đang duyệt hoặc match nó"),
                )
                .note(sp, "đang duyệt/match ở đây"),
            );
        }
        if self.reachable {
            self.moved.insert(v, span);
        }
    }

    // ------------------------------------------------------------ patterns

    fn variant_of_type(&self, name: &str, ty: &Ty) -> Option<(AdtId, usize)> {
        let Ty::Adt(a, _) = self.inf.shallow(ty) else {
            return None;
        };
        let k = self.g.adts[a]
            .variants
            .iter()
            .position(|(n, _)| n == name)?;
        self.g.adts[a].is_enum.then_some((a, k))
    }

    fn looks_like_variant(&mut self, name: &str, ty: &Ty, span: Span) -> bool {
        let Ty::Adt(a, _) = self.inf.shallow(ty) else {
            return false;
        };
        let g = self.g;
        let adt = &g.adts[a];
        if !adt.is_enum || !name.starts_with(char::is_uppercase) {
            return false;
        }
        let diag = match self.variant_of_type(name, ty) {
            Some((_, k)) => {
                let holes = vec!["_"; adt.variants[k].1.len()].join(", ");
                Diag::error(span, format!("variant `{name}` có giá trị kèm theo"))
                    .help(format!("viết `{name}({holes})`"))
            }
            None => {
                let d = Diag::error(
                    span,
                    format!("enum `{}` không có variant `{name}`", adt.display),
                );
                match suggest(name, adt.variants.iter().map(|(v, _)| v.as_str())) {
                    Some(s) => d.help(format!("có phải ý bạn là `{s}`?")),
                    None => d.help("tên biến trong mẫu phải bắt đầu bằng chữ thường"),
                }
            }
        };
        self.err(diag);
        true
    }

    fn resolve_variant(&mut self, path: &[String], ty: &Ty, span: Span) -> Option<(AdtId, usize)> {
        let g = self.g;
        if let [name] = path {
            if let Some(v) = self.variant_of_type(name, ty) {
                return Some(v);
            }
        }
        if path.len() == 1 {
            let vs = g.bare_variants(self.module, &path[0]);
            return match vs.len() {
                1 => Some(vs[0]),
                0 => {
                    let mut d = Diag::error(span, format!("không tìm thấy variant `{}`", path[0]));
                    if let Some(s) = suggest(
                        &path[0],
                        g.visible_names(self.module).iter().map(|s| s.as_str()),
                    ) {
                        d = d.help(format!("có phải ý bạn là `{s}`?"));
                    }
                    self.err(d);
                    None
                }
                _ => {
                    self.ambiguous(&path[0], &vs, span);
                    None
                }
            };
        }
        let (enum_ref, vname) = match path.len() {
            2 => (g.lookup(self.module, &path[0]), &path[1]),
            3 => match g.lookup(self.module, &path[0]) {
                Some(ItemRef::Module(m)) => {
                    (g.modules[m].scope.get(&path[1]).map(|(r, _)| *r), &path[2])
                }
                r => (r.filter(|r| *r == ItemRef::Poisoned), &path[2]),
            },
            _ => (None, &path[0]),
        };
        if path.len() == 3 {
            g.note_module(self.module, &path[0], span);
        }
        match enum_ref {
            Some(ItemRef::Adt(a)) if g.adts[a].is_enum => {
                match g.adts[a].variants.iter().position(|(n, _)| n == vname) {
                    Some(k) => Some((a, k)),
                    None => {
                        self.err(Diag::error(
                            span,
                            format!("enum `{}` không có variant `{vname}`", g.adts[a].display),
                        ));
                        None
                    }
                }
            }
            Some(ItemRef::Poisoned) => None,
            _ => {
                self.err(Diag::error(
                    span,
                    format!("không tìm thấy enum `{}`", path[..path.len() - 1].join(".")),
                ));
                None
            }
        }
    }

    fn ambiguous(&mut self, n: &str, vs: &[(AdtId, usize)], span: Span) {
        let names: Vec<String> = vs
            .iter()
            .map(|(a, _)| format!("`{}.{n}`", self.g.adts[*a].display))
            .collect();
        let mut d = Diag::error(
            span,
            format!("tên variant `{n}` không rõ ràng: có trong nhiều enum"),
        )
        .help(format!("ghi rõ `Enum.Variant`: {}", names.join(" hoặc ")));
        for (a, _) in vs {
            d = d.note(self.g.adts[*a].span, "enum có variant này");
        }
        self.err(d);
    }

    /// Returns true if the pattern introduces a non-Copy binding.
    fn bind_pat(&mut self, p: &'g Pat, ty: &Ty, mode: PatMode) -> bool {
        self.t.pat_ty.insert(p.id, ty.clone());
        let refutable = |s: &mut Self| {
            let place = match mode {
                PatMode::Let(_) => "let",
                PatMode::Loop => "for",
                PatMode::Bind => return,
            };
            s.err(
                Diag::error(p.span, format!("mẫu trong `{place}` phải luôn khớp"))
                    .help("dùng `match` để xử lý từng trường hợp"),
            );
        };
        match &p.kind {
            PatKind::Wild => false,
            PatKind::Ident(n) => {
                let known = self.variant_of_type(n, ty);
                if let Some(v) = known.filter(|(a, k)| self.g.adts[*a].variants[*k].1.is_empty()) {
                    refutable(self);
                    self.variant_pat(p, v, &[], ty);
                    return false;
                }
                let vs = self.g.bare_variants(self.module, n);
                if vs.len() == 1 && (self.g.adts[vs[0].0].variants[vs[0].1].1.is_empty()) {
                    refutable(self);
                    self.variant_pat(p, vs[0], &[], ty);
                    return false;
                }
                if vs.len() > 1
                    && vs
                        .iter()
                        .all(|(a, k)| self.g.adts[*a].variants[*k].1.is_empty())
                {
                    self.ambiguous(n, &vs, p.span);
                    return false;
                }
                if matches!(mode, PatMode::Bind) && self.looks_like_variant(n, ty, p.span) {
                    return false;
                }
                if let Some(&(_, v)) = self.or_vars.iter().rev().find(|(m, _)| m == n) {
                    let want = self.t.vars[v].ty.clone();
                    self.pat_unify(p, ty, &want);
                    self.t.pats.insert(p.id, PatRes::Bind(v));
                    self.note_var(p.span, v);
                    self.record_hover(p.span, PendingHoverKind::Variable(v));
                    return !matches!(mode, PatMode::Let(_)) && !self.is_copy(ty);
                }
                let (mutable, kind) = match mode {
                    PatMode::Let(m) => (m, VKind::Local),
                    PatMode::Loop | PatMode::Bind => (false, VKind::Bind),
                };
                let v = self.new_var(n, ty.clone(), mutable, kind, p.span);
                self.scopes.last_mut().unwrap().push((n.clone(), v));
                self.t.pats.insert(p.id, PatRes::Bind(v));
                self.record_hover(p.span, PendingHoverKind::Variable(v));
                !matches!(mode, PatMode::Let(_)) && !self.is_copy(ty)
            }
            PatKind::Variant { path, args } => {
                refutable(self);
                match self.resolve_variant(path, ty, p.span) {
                    Some(v) => self.variant_pat(p, v, args, ty),
                    None => {
                        for a in args {
                            self.bind_pat(a, &Ty::Err, mode);
                        }
                        false
                    }
                }
            }
            PatKind::Path(path) => {
                refutable(self);
                if let Some(v) = self.resolve_variant(path, ty, p.span) {
                    self.variant_pat(p, v, &[], ty);
                }
                false
            }
            PatKind::Lit(l) => {
                refutable(self);
                let lt = match l {
                    Lit::Int(v) | Lit::NegInt(v) => {
                        let t = self.inf.fresh(VarKind::Int);
                        self.lits
                            .push((t.clone(), *v, matches!(l, Lit::NegInt(_)), p.span));
                        t
                    }
                    Lit::Float(_) => self.inf.fresh(VarKind::Float),
                    Lit::Str(_) => Ty::Str,
                    Lit::Char(_) => Ty::Char,
                    Lit::Bool(_) => Ty::Bool,
                };
                self.pat_unify(p, ty, &lt);
                false
            }
            PatKind::Tuple(ps) => {
                let err = self.inf.shallow(ty) == Ty::Err;
                let ts: Vec<Ty> = ps
                    .iter()
                    .map(|_| {
                        if err {
                            Ty::Err
                        } else {
                            self.inf.fresh(VarKind::Any)
                        }
                    })
                    .collect();
                self.pat_unify(p, ty, &Ty::Tuple(ts.clone()));
                let mut nc = false;
                for (sp, t) in ps.iter().zip(&ts) {
                    nc |= self.bind_pat(sp, t, mode);
                }
                nc
            }
            PatKind::Or(alts) => {
                refutable(self);
                self.or_pat(alts, ty, mode)
            }
        }
    }

    fn pat_vars(&self, p: &Pat, out: &mut Vec<(String, VarId)>) {
        match &p.kind {
            PatKind::Ident(n) => {
                if let Some(PatRes::Bind(v)) = self.t.pats.get(&p.id) {
                    out.push((n.clone(), *v));
                }
            }
            PatKind::Variant { args: ps, .. } | PatKind::Tuple(ps) => {
                ps.iter().for_each(|a| self.pat_vars(a, out))
            }
            PatKind::Or(ps) => self.pat_vars(&ps[0], out),
            PatKind::Wild | PatKind::Path(_) | PatKind::Lit(_) => {}
        }
    }

    fn or_pat(&mut self, alts: &'g [Pat], ty: &Ty, mode: PatMode) -> bool {
        let mut noncopy = self.bind_pat(&alts[0], ty, mode);
        let mut first = vec![];
        self.pat_vars(&alts[0], &mut first);
        let outer = std::mem::replace(&mut self.or_vars, first.clone());
        for alt in &alts[1..] {
            noncopy |= self.bind_pat(alt, ty, mode);
            let mut here = vec![];
            self.pat_vars(alt, &mut here);
            let missing = |a: &[(String, VarId)], b: &[(String, VarId)]| {
                a.iter()
                    .find(|(n, _)| !b.iter().any(|(m, _)| m == n))
                    .map(|(n, _)| n.clone())
            };
            if let Some(n) = missing(&first, &here).or_else(|| missing(&here, &first)) {
                self.err(
                    Diag::error(
                        alt.span,
                        format!("biến `{n}` không có trong mọi vế của mẫu `|`"),
                    )
                    .help("mỗi vế phải đặt cùng các tên biến; dùng `_` cho phần không cần"),
                );
            }
        }
        self.or_vars = outer;
        noncopy
    }

    fn pat_unify(&mut self, p: &Pat, scrut: &Ty, pat: &Ty) {
        if !self.inf.unify(scrut, pat) {
            let m = format!(
                "mẫu có kiểu `{}` nhưng giá trị có kiểu `{}`",
                self.name(pat),
                self.name(scrut)
            );
            self.err(Diag::error(p.span, m));
        }
    }

    fn variant_pat(
        &mut self,
        p: &'g Pat,
        (a, k): (AdtId, usize),
        args: &'g [Pat],
        ty: &Ty,
    ) -> bool {
        let targs: Vec<Ty> = self.g.adts[a]
            .generics
            .iter()
            .map(|_| self.inf.fresh(VarKind::Any))
            .collect();
        self.pat_unify(p, ty, &Ty::Adt(a, targs.clone()));
        self.t.pats.insert(p.id, PatRes::Variant(k));
        // hover on the variant name (`Heal` in `Heal(n) =>`), written at the start of the pattern
        let head = match &p.kind {
            PatKind::Variant { path, .. } | PatKind::Path(path) => path.join(".").len(),
            PatKind::Ident(n) => n.len(),
            _ => 0,
        } as u32;
        let hs = Span {
            hi: (p.span.lo + head).min(p.span.hi),
            ..p.span
        };
        self.note_variant(hs, a, k);
        self.record_hover(
            hs,
            PendingHoverKind::Variant {
                ty: Ty::Adt(a, targs.clone()),
                idx: k,
            },
        );
        let ftys = self.g.variant_tys(a, k, &targs);
        if ftys.len() != args.len() {
            let vn = &self.g.adts[a].variants[k].0;
            let m = format!(
                "variant `{vn}` có {} trường, mẫu có {}",
                ftys.len(),
                args.len()
            );
            self.err(Diag::error(p.span, m).help(if ftys.is_empty() {
                format!("viết `{vn}`")
            } else {
                format!("viết `{vn}({})`", vec!["_"; ftys.len()].join(", "))
            }));
        }
        let mut nc = false;
        for (i, sp) in args.iter().enumerate() {
            let t = ftys.get(i).cloned().unwrap_or(Ty::Err);
            nc |= self.bind_pat(sp, &t, PatMode::Bind);
        }
        nc
    }

    // ------------------------------------------------------------ expressions

    pub fn expr(&mut self, e: &'g Expr) -> Ty {
        if let Some(t) = self.pre.get(&e.id) {
            return t.clone();
        }
        self.spans.insert(e.id, e.span);
        let t = self.expr_inner(e);
        self.t.expr_ty.insert(e.id, t.clone());
        t
    }

    fn expr_inner(&mut self, e: &'g Expr) -> Ty {
        match &e.kind {
            ExprKind::Lit(l) => match l {
                Lit::Int(v) | Lit::NegInt(v) => {
                    let t = self.inf.fresh(VarKind::Int);
                    self.lits
                        .push((t.clone(), *v, matches!(l, Lit::NegInt(_)), e.span));
                    t
                }
                Lit::Float(_) => self.inf.fresh(VarKind::Float),
                Lit::Str(_) => Ty::Str,
                Lit::Char(_) => Ty::Char,
                Lit::Bool(_) => Ty::Bool,
            },
            ExprKind::FStr(parts) => {
                let mut excl = vec![];
                for p in parts {
                    let x = match p {
                        FPart::Lit(_) => continue,
                        FPart::Expr(x) => x,
                        FPart::Fmt {
                            expr,
                            spec,
                            spec_span,
                        } => {
                            match parse_spec(spec) {
                                Ok(fs) => {
                                    let t = self.expr(expr);
                                    self.check_thread_print(expr.span, &t);
                                    self.specs.push((t, fs, *spec_span, spec.clone()));
                                }
                                Err(m) => {
                                    self.expr(expr);
                                    self.err(
                                        Diag::error(*spec_span, format!("định dạng `{spec}` không hợp lệ: {m}"))
                                            .help("dạng `[[fill]align][0][width][.precision][type]`, ví dụ `{x:>8}`, `{f:.2}`, `{n:05}`, `{n:x}`"),
                                    );
                                }
                            }
                            excl.push((expr, ParamMode::Borrow, self.t.expr_ty[&expr.id].clone()));
                            continue;
                        }
                        FPart::FmtDyn {
                            expr,
                            spec,
                            spec_span,
                            args,
                        } => {
                            let t = self.expr(expr);
                            self.check_thread_print(expr.span, &t);
                            match parse_spec_dyn(spec) {
                                Ok((fs, _, _)) => {
                                    self.specs.push((t, fs, *spec_span, spec.clone()))
                                }
                                Err(m) => self.err(
                                    Diag::error(*spec_span, format!("định dạng `{spec}` không hợp lệ: {m}"))
                                        .help("độ rộng/precision lồng viết `{expr}`: `{x:>{w}}`, `{f:.{p}}`"),
                                ),
                            }
                            excl.push((expr, ParamMode::Borrow, self.t.expr_ty[&expr.id].clone()));
                            for a in args {
                                let at = self.expr(a);
                                self.deferred.push((
                                    at.clone(),
                                    Need::Int,
                                    a.span,
                                    "định dạng lồng",
                                ));
                                excl.push((a, ParamMode::Borrow, at));
                            }
                            continue;
                        }
                    };
                    let t = self.expr(x);
                    if self.inf.shallow(&t) == Ty::Unit {
                        self.err(Diag::error(x.span, "không hiển thị được giá trị kiểu `()`"));
                    }
                    self.check_thread_print(x.span, &t);
                    excl.push((x, ParamMode::Borrow, t));
                }
                self.exclusivity(&excl);
                Ty::Str
            }
            ExprKind::Name(n) => self.name_expr(e, n),
            ExprKind::Field(base, name) => self.field_expr(e, base, name),
            ExprKind::Call { callee, args } => self.call(e, callee, args),
            ExprKind::Index(a, i) => {
                let ta = self.expr(a);
                let t = match self.inf.shallow(&ta) {
                    Ty::List(el) => {
                        self.index_arg(i);
                        *el
                    }
                    Ty::Array(el, n) => {
                        self.index_arg(i);
                        self.index_in_array(i, &el, n);
                        *el
                    }
                    Ty::Dict(k, v) => {
                        self.expect(i, &k);
                        *v
                    }
                    Ty::Err => Ty::Err,
                    Ty::Str => {
                        self.expr(i);
                        self.err(
                            Diag::error(e.span, "không lấy ký tự bằng `s[i]`")
                                .help("dùng `s.at(i)` (chỉ số byte)"),
                        );
                        Ty::Err
                    }
                    t => {
                        self.expr(i);
                        let m = format!("kiểu `{}` không đánh chỉ số `[]` được", self.name(&t));
                        self.err(Diag::error(e.span, m));
                        Ty::Err
                    }
                };
                self.ref_result_outlives(a, i);
                t
            }
            ExprKind::Try(x) => self.try_expr(e, x),
            ExprKind::Unary(UnOp::Neg, x) => {
                if let ExprKind::Lit(Lit::Int(v)) = &x.kind {
                    let t = self.inf.fresh(VarKind::Int);
                    self.lits.push((t.clone(), *v, true, e.span));
                    self.t.expr_ty.insert(x.id, t.clone());
                    self.deferred.push((t.clone(), Need::Signed, e.span, "-"));
                    return t;
                }
                let t = self.expr(x);
                self.deferred.push((t.clone(), Need::Signed, e.span, "-"));
                t
            }
            ExprKind::Unary(UnOp::Not, x) => {
                let t = self.expr(x);
                if !self.inf.unify(&Ty::Bool, &t) {
                    let m = format!("`not` chỉ dùng cho `bool`, nhận `{}`", self.name(&t));
                    self.err(Diag::error(x.span, m).help("so sánh tường minh, ví dụ `x == 0`"));
                }
                Ty::Bool
            }
            ExprKind::Binary(op, a, b) => self.binary(e, *op, a, b),
            ExprKind::If { cond, then, else_ } => self.if_expr(cond, then, else_, None),
            ExprKind::Tuple(es) => {
                if es.is_empty() {
                    Ty::Unit
                } else {
                    Ty::Tuple(es.iter().map(|x| self.expr(x)).collect())
                }
            }
            ExprKind::List(es) => {
                let el = self.inf.fresh(VarKind::Any);
                for x in es {
                    self.expect(x, &el);
                }
                Ty::List(Box::new(el))
            }
            ExprKind::Dict(kvs) => {
                let k = self.inf.fresh(VarKind::Any);
                let v = self.inf.fresh(VarKind::Any);
                for (kx, vx) in kvs {
                    self.expect(kx, &k);
                    self.expect(vx, &v);
                }
                self.dicts.push((k.clone(), e.span));
                Ty::Dict(Box::new(k), Box::new(v))
            }
            ExprKind::Lambda { params, body, .. } => {
                let want = self.inf.fresh(VarKind::Any);
                self.lambda(e, params, body, &want, true)
            }
            ExprKind::Types(_) => {
                self.err(
                    Diag::error(
                        e.span,
                        "trong `[...]` cần một giá trị, không phải danh sách kiểu",
                    )
                    .help("khóa nhiều phần tử viết trong ngoặc tròn: `d[(a, b)]`"),
                );
                Ty::Err
            }
            ExprKind::Await(inner) => {
                self.not_in_contract(e.span, "await");
                if !self.in_async() {
                    self.err(
                        Diag::error(e.span, "`await` chỉ dùng được trong thân `async fn`")
                            .help("khai báo hàm chứa nó là `async fn`, hoặc viết lambda là `async fn(..): ...`; lambda truyền cho `task.group` là hàm thường, không `await` được"),
                    );
                }
                self.await_direct = Some(inner.id);
                let t = self.expr(inner);
                self.await_direct = None;
                if matches!(
                    self.t.res.get(&inner.id),
                    Some(Res::Call(CallRes::Builtin(BM::Ir(Builtin::ChannelRecv))))
                ) {
                    // `await rx.recv()`: suspends the task until a value arrives (a `std.thread` thread may send it)
                    return t;
                }
                let r = self.inf.fresh(VarKind::Any);
                if !self.inf.unify(&t, &Ty::Task(Box::new(r.clone()))) {
                    let m = format!(
                        "`await` cần giá trị `task.Task[T]` (kết quả của `async fn`), nhận `{}`",
                        self.name(&t)
                    );
                    self.err(Diag::error(inner.span, m));
                    return Ty::Err;
                }
                self.arg_mode(inner, ParamMode::Owned, &t); // `await h` consumes the handle `h`
                r
            }
        }
    }

    fn if_expr(
        &mut self,
        cond: &'g Expr,
        then: &'g Expr,
        else_: &'g Expr,
        want: Option<&Ty>,
    ) -> Ty {
        self.expect(cond, &Ty::Bool);
        let entry = self.state();
        let t1 = match want {
            Some(w) => self.expect(then, w),
            None => self.expr(then),
        };
        let s1 = self.state();
        self.set_state(entry);
        let t2 = match want {
            Some(w) => self.expect(else_, w),
            None => self.expr(else_),
        };
        let s2 = self.state();
        self.merge(vec![s1, s2]);
        if want.is_none() && !self.inf.unify(&t1, &t2) {
            // An unresolved numeric literal prints as `_`; say what it will default to.
            let nm = |this: &Self, t: &Ty, e: &Expr| match (this.name(t).as_str(), &e.kind) {
                ("_", ExprKind::Lit(Lit::Int(_))) => "int".to_string(),
                ("_", ExprKind::Lit(Lit::Float(_))) => "float".to_string(),
                (n, _) => n.to_string(),
            };
            let (a, b) = (nm(self, &t1, then), nm(self, &t2, else_));
            self.err(
                Diag::error(
                    else_.span,
                    format!("kiểu không khớp: hai nhánh của `if` biểu thức có kiểu `{a}` và `{b}`"),
                )
                .help("cả hai nhánh phải cùng kiểu"),
            );
        }
        if matches!(self.inf.shallow(&t1), Ty::Never) {
            t2
        } else {
            t1
        }
    }

    fn binary(&mut self, e: &'g Expr, op: BinOp, a: &'g Expr, b: &'g Expr) -> Ty {
        let sym = match op {
            BinOp::Add => "+",
            BinOp::Sub => "-",
            BinOp::Mul => "*",
            BinOp::Div => "/",
            BinOp::Mod => "%",
            BinOp::Eq => "==",
            BinOp::Ne => "!=",
            BinOp::Lt => "<",
            BinOp::Le => "<=",
            BinOp::Gt => ">",
            BinOp::Ge => ">=",
            BinOp::And => "and",
            BinOp::Or => "or",
            BinOp::BitAnd => "&",
            BinOp::BitOr => "|",
            BinOp::BitXor => "^",
            BinOp::Shl => "<<",
            BinOp::Shr => ">>",
        };
        if matches!(op, BinOp::And | BinOp::Or) {
            for x in [a, b] {
                let t = self.expr(x);
                if !self.inf.unify(&Ty::Bool, &t) {
                    let m = format!("`{sym}` chỉ dùng cho `bool`, nhận `{}`", self.name(&t));
                    self.err(Diag::error(x.span, m));
                }
            }
            return Ty::Bool;
        }
        let ta = self.expr(a);
        let tb = self.expr(b);
        if !crate::compare::is_primitive(&self.inf.shallow(&ta)) || self.inf.shallow(&ta) == Ty::Str
        {
            self.ref_result_outlives(a, b);
        }
        if !self.inf.unify(&ta, &tb) {
            let m = format!(
                "phép `{sym}` cần hai vế cùng kiểu, nhận `{}` và `{}`",
                self.name(&ta),
                self.name(&tb)
            );
            self.err(Diag::error(e.span, m).help("không có chuyển kiểu ngầm; dùng `.to_float()`, `.to_int()`, ... hoặc f-string để nối chuỗi"));
            return if matches!(
                op,
                BinOp::Eq | BinOp::Ne | BinOp::Lt | BinOp::Le | BinOp::Gt | BinOp::Ge
            ) {
                Ty::Bool
            } else {
                Ty::Err
            };
        }
        let need = match op {
            BinOp::Add => Need::NumOrStr,
            BinOp::Sub | BinOp::Mul | BinOp::Div | BinOp::Mod => Need::Num,
            BinOp::Eq | BinOp::Ne => Need::Eq,
            BinOp::Lt | BinOp::Le | BinOp::Gt | BinOp::Ge => Need::Ord,
            _ => Need::Int,
        };
        self.deferred.push((ta.clone(), need, e.span, sym));
        match need {
            Need::Eq | Need::Ord => Ty::Bool,
            _ => ta,
        }
    }

    fn resolve_path(&mut self, e: &Expr) -> Option<P> {
        let g = self.g;
        match &e.kind {
            ExprKind::Name(n) => {
                if self.lookup_var(n).is_some() {
                    return None;
                }
                match g.lookup(self.module, n) {
                    Some(ItemRef::Fn(f)) => Some(P::Fn(f)),
                    Some(ItemRef::Adt(a)) => {
                        g.note_ref(e.span, n, g.adts[a].span, false, None);
                        Some(P::Adt(a))
                    }
                    Some(ItemRef::Trait(_)) => Some(P::Other("trait")),
                    Some(ItemRef::Module(_)) => Some(P::Other("module")),
                    Some(ItemRef::Const(c)) => Some(P::Const(c)),
                    Some(ItemRef::Poisoned) => Some(P::Poisoned),
                    None => {
                        let vs = g.bare_variants(self.module, n);
                        match vs.len() {
                            0 => None,
                            1 => Some(P::Variant(vs[0].0, vs[0].1)),
                            _ => {
                                self.ambiguous(n, &vs, e.span);
                                Some(P::Error)
                            }
                        }
                    }
                }
            }
            ExprKind::Field(base, n) => {
                let base_item = match &base.kind {
                    ExprKind::Name(bn) if self.lookup_var(bn).is_none() => {
                        g.note_module(self.module, bn, base.span);
                        g.lookup(self.module, bn)
                    }
                    ExprKind::Field(..) => match self.resolve_path(base)? {
                        P::Adt(a) => Some(ItemRef::Adt(a)),
                        P::Poisoned => Some(ItemRef::Poisoned),
                        P::Error => return Some(P::Error),
                        _ => None,
                    },
                    _ => None,
                };
                match base_item? {
                    ItemRef::Module(m) => match g.modules[m].scope.get(n).map(|(r, _)| *r) {
                        Some(ItemRef::Fn(f)) => Some(P::Fn(f)),
                        Some(ItemRef::Adt(a)) => Some(P::Adt(a)),
                        Some(ItemRef::Const(c)) => Some(P::Const(c)),
                        Some(_) => Some(P::Other("tên")),
                        None => {
                            if let Some(d) = g.unusable_c_name(m, n, e.span) {
                                self.err(d);
                                return Some(P::Error);
                            }
                            let mut d = Diag::error(
                                e.span,
                                format!("{} không có `{n}`", module_shown(&g.modules[m])),
                            );
                            if let Some(s) =
                                suggest(n, g.modules[m].scope.keys().map(|s| s.as_str()))
                            {
                                let typed = match &base.kind {
                                    ExprKind::Name(alias) => alias,
                                    _ => &g.modules[m].name,
                                };
                                d = d.help(format!("có phải ý bạn là `{typed}.{s}`?"));
                            }
                            self.err(d);
                            Some(P::Error)
                        }
                    },
                    ItemRef::Adt(a) => {
                        let ad = &g.adts[a];
                        match ad.variants.iter().position(|(v, _)| v == n) {
                            Some(k) if ad.is_enum => Some(P::Variant(a, k)),
                            _ => {
                                let m = if ad.is_enum {
                                    format!("enum `{}` không có variant `{n}`", ad.display)
                                } else {
                                    format!("`{}` là struct, không có variant `{n}`", ad.display)
                                };
                                let mut d = Diag::error(e.span, m);
                                if let Some(s) =
                                    suggest(n, ad.variants.iter().map(|(v, _)| v.as_str()))
                                {
                                    d = d.help(format!("có phải ý bạn là `{}.{s}`?", ad.display));
                                }
                                if ad.methods.contains_key(n) || ad.gmethods.contains_key(n) {
                                    return Some(P::Assoc(a));
                                }
                                let d = d;
                                self.err(g.unusable_member(a, n, e.span).unwrap_or(d));
                                Some(P::Error)
                            }
                        }
                    }
                    ItemRef::Poisoned => Some(P::Poisoned),
                    ItemRef::Const(_) => None, // `KEY.field`: a value
                    ItemRef::Fn(_) | ItemRef::Trait(_) => Some(P::Other("tên")),
                }
            }
            _ => None,
        }
    }

    fn names_in_scope(&self) -> Vec<PendingMember> {
        let mut out: Vec<PendingMember> = vec![];
        for (name, v) in self.scopes.iter().rev().flat_map(|s| s.iter().rev()) {
            if !out.iter().any(|m| m.label == *name) {
                out.push(PendingMember {
                    label: name.clone(),
                    kind: "variable",
                    text: PendingHoverKind::Variable(*v),
                });
            }
        }
        out.extend(self.module_members(self.module));
        for (name, (item, _)) in &self.g.modules[self.module].scope {
            if matches!(item, ItemRef::Module(_)) {
                out.push(Self::pending_text(name, "module", format!("import {name}")));
            }
        }
        out
    }

    fn unknown_name(&mut self, span: Span, n: &str, what: &str) {
        if n == UNFINISHED_NAME {
            let items = self.names_in_scope();
            self.record_members(span, items);
        }
        if let Some(d) = self.g.unusable_c_name(self.module, n, span) {
            self.err(d);
            return;
        }
        let mut cands: Vec<String> = self
            .scopes
            .iter()
            .flatten()
            .map(|(n, _)| n.clone())
            .collect();
        cands.extend(self.g.visible_names(self.module));
        cands.extend(BUILTIN_FNS.map(String::from));
        let mut d = Diag::error(span, format!("{what} `{n}` chưa xác định"));
        if let Some(s) = suggest(n, cands.iter().map(|s| s.as_str())) {
            d = d.help(format!("có phải ý bạn là `{s}`?"));
        } else if ["null", "nil"].contains(&n) {
            d = d.help("Dungeon không có null; dùng `None` của `Option`");
        } else if ["self"].contains(&n) {
            d = d.help("`self` chỉ có trong method của `impl`");
        }
        self.err(d);
    }

    fn unit_variant(&mut self, e: &Expr, a: AdtId, k: usize) -> Ty {
        let ad = &self.g.adts[a];
        if !ad.variants[k].1.is_empty() {
            let vn = ad.variants[k].0.clone();
            let n = ad.variants[k].1.len();
            self.err(
                Diag::error(e.span, format!("variant `{vn}` cần {n} đối số"))
                    .help(format!("viết `{vn}({})`", vec!["..."; n].join(", "))),
            );
            return Ty::Err;
        }
        let targs: Vec<Ty> = ad
            .generics
            .iter()
            .map(|_| self.inf.fresh(VarKind::Any))
            .collect();
        let t = Ty::Adt(a, targs);
        self.note_variant(e.span, a, k);
        self.record_hover(
            e.span,
            PendingHoverKind::Variant {
                ty: t.clone(),
                idx: k,
            },
        );
        self.t.res.insert(e.id, Res::UnitVariant(t.clone(), k));
        t
    }

    fn named_fn(&mut self, e: &Expr, send: bool) -> Option<(Vec<Ty>, Box<Ty>)> {
        let name = match &e.kind {
            ExprKind::Name(n) => n.clone(),
            ExprKind::Field(b, _) if matches!(b.kind, ExprKind::Name(_)) => borrowck::expr_text(e),
            _ => return None,
        };
        let errors = self.diags.len();
        let found = self.resolve_path(e);
        self.diags.truncate(errors);
        match found {
            Some(P::Fn(f)) => Some(self.fn_value(e, f, &name, send)),
            Some(P::Variant(a, k)) if !self.g.adts[a].variants[k].1.is_empty() => {
                let targs: Vec<Ty> = self.g.adts[a]
                    .generics
                    .iter()
                    .map(|_| self.inf.fresh(VarKind::Any))
                    .collect();
                let t = Ty::Adt(a, targs.clone());
                self.note_variant(e.span, a, k);
                self.record_hover(
                    e.span,
                    PendingHoverKind::Variant {
                        ty: t.clone(),
                        idx: k,
                    },
                );
                self.t.res.insert(e.id, Res::VariantFn(t.clone(), k));
                Some((self.g.variant_tys(a, k, &targs), Box::new(t)))
            }
            _ => None,
        }
    }

    fn fn_value(&mut self, e: &Expr, f: FnId, name: &str, send: bool) -> (Vec<Ty>, Box<Ty>) {
        let fd = &self.g.fns[f];
        let targs: Vec<Ty> = fd
            .generics
            .iter()
            .map(|_| self.inf.fresh(VarKind::Any))
            .collect();
        let why = if fd.c_abi {
            Some("đây là hàm C")
        } else if fd.is_unsafe {
            Some("hàm này chỉ gọi được trong `unsafe:`")
        } else if fd.is_std_private() && self.g.modules[self.module].user {
            Some("đây là hàm nội bộ của std")
        } else if fd.decl.ret_ref {
            Some("hàm này trả về tham chiếu (`-> ref`)")
        } else if self.g.has_ref_field(&fd.ret) {
            Some("hàm này trả về `ref struct` có field `ref`")
        } else if fd.params.iter().any(|p| p.mode == ParamMode::Inout) {
            Some("hàm này có tham số `inout`")
        } else if send && fd.decl.is_async && !self.loop_bodies.contains(&e.id) {
            Some("`async fn` không chạy trên thread khác được")
        } else {
            None
        };
        if let Some(why) = why {
            let ps: Vec<&str> = fd.params.iter().map(|p| p.name.as_str()).collect();
            let ps = ps.join(", ");
            self.err(
                Diag::error(
                    e.span,
                    format!("không dùng `{name}` như giá trị được: {why}"),
                )
                .help(format!(
                    "bọc trong lambda nếu phù hợp: `fn({ps}): {name}({ps})`"
                )),
            );
        } else if !fd.generics.is_empty() {
            self.calls.push((f, targs.clone(), e.span));
        }
        self.t.res.insert(e.id, Res::FnValue(f, targs.clone()));
        self.record_hover(
            e.span,
            PendingHoverKind::Function {
                f,
                targs: targs.clone(),
            },
        );
        self.g.note_ref(e.span, &fd.name, fd.decl.span, false, None);
        let ps = fd.params.iter().map(|p| p.ty.subst(&targs)).collect();
        (ps, Box::new(fd.ret.subst(&targs)))
    }

    fn path_value(&mut self, e: &Expr, p: P, n: &str) -> Ty {
        match p {
            P::Variant(a, k) => self.unit_variant(e, a, k),
            P::Const(c) => {
                let cd = &self.g.consts[c];
                self.t.res.insert(e.id, Res::Const(c));
                let text = format!("const {}: {}", cd.name, self.g.ty_name(&cd.ty));
                self.record_hover(e.span, PendingHoverKind::Text(text));
                cd.ty.clone()
            }
            P::Fn(f) if self.g.fns[f].is_c_global() => {
                self.err(
                    Diag::error(
                        e.span,
                        format!("`{n}` là biến toàn cục C, chỉ dùng được qua con trỏ tới nó"),
                    )
                    .help(format!(
                        "trong `unsafe:`: đọc bằng `{n}().read()`, ghi bằng `{n}().write(v)`, phần tử thứ `i` của mảng bằng `{n}().offset(i).read()`"
                    )),
                );
                Ty::Err
            }
            P::Fn(f) => {
                let (ps, r) = self.fn_value(e, f, n, false);
                Ty::Clo(ps, r, false)
            }
            P::Adt(a) => {
                let ad = &self.g.adts[a];
                let help = if ad.is_enum {
                    format!("tạo giá trị bằng variant: `{}.<Variant>`", ad.display)
                } else {
                    format!("tạo giá trị: `{}(...)`", ad.display)
                };
                self.err(
                    Diag::error(e.span, format!("`{n}` là kiểu, không phải giá trị")).help(help),
                );
                Ty::Err
            }
            P::Other(w) => {
                self.err(Diag::error(
                    e.span,
                    format!("`{n}` là {w}, không phải giá trị"),
                ));
                Ty::Err
            }
            P::Assoc(a) => {
                let d = self.g.adts[a].display.clone();
                self.err(
                    Diag::error(e.span, format!("`{d}.{n}` là method, không phải giá trị")).help(
                        format!("gọi hàm: `{d}.{n}(...)` hoặc trên giá trị: `x.{n}()`"),
                    ),
                );
                Ty::Err
            }
            P::Poisoned | P::Error => Ty::Err,
        }
    }

    fn name_expr(&mut self, e: &Expr, n: &str) -> Ty {
        if let Some(v) = self.lookup_var(n) {
            self.t.res.insert(e.id, Res::Var(v));
            self.use_var(v, e.span);
            self.not_owned_at_exit(v, e.span);
            self.touch(v, e.span);
            self.record_hover(e.span, PendingHoverKind::Variable(v));
            self.note_var(e.span, v);
            let allowed = self.allow == Some(e.id);
            match self.inf.shallow(&self.t.vars[v].ty) {
                Ty::Fn(..) if !allowed => self.err(not_passed(e.span)),
                Ty::Group if !allowed || self.captured(v) => self.err(
                    Diag::error(
                        e.span,
                        "`task.Group` chỉ dùng để gọi `.spawn` trong thân `task.group`",
                    )
                    .help("gọi `g.spawn(f(..))` trực tiếp trong thân lambda của `task.group`; không lưu, trả ra hay bắt `g` vào closure khác"),
                ),
                Ty::Scope if !allowed || self.captured(v) => self.err(
                    Diag::error(
                        e.span,
                        "`thread.Scope` chỉ dùng để gọi `.spawn` trong thân `thread.scope`",
                    )
                    .help(
                        "gọi `s.spawn(fn(): ...)` trực tiếp trong thân lambda của `thread.scope`",
                    ),
                ),
                _ => {}
            }
            return self.t.vars[v].ty.clone();
        }
        match self.resolve_path(e) {
            Some(p) => self.path_value(e, p, n),
            None => {
                if BUILTIN_FNS.contains(&n) {
                    self.err(Diag::error(
                        e.span,
                        format!("`{n}` là hàm có sẵn, cần gọi: `{n}(...)`"),
                    ));
                } else {
                    self.unknown_name(e.span, n, "tên");
                }
                Ty::Err
            }
        }
    }

    fn field_expr(&mut self, e: &'g Expr, base: &'g Expr, name: &str) -> Ty {
        let complete = self.collect_hovers && e.span.file == self.main_file;
        if let (true, ExprKind::Name(bn)) = (complete, &base.kind) {
            if self.lookup_var(bn).is_none() {
                match self.g.lookup(self.module, bn) {
                    Some(ItemRef::Module(m)) => {
                        let items = self.module_members(m);
                        self.record_members(e.span, items);
                    }
                    Some(ItemRef::Adt(a)) => {
                        let items = self.enum_members(a);
                        self.record_members(e.span, items);
                    }
                    _ => {}
                }
            }
        }
        if let Some(p) = self.resolve_path(e) {
            return self.path_value(e, p, &borrowck::expr_text(e));
        }
        if let ExprKind::Name(bn) = &base.kind {
            if self.lookup_var(bn).is_none()
                && !matches!(
                    self.g.lookup(self.module, bn),
                    None | Some(ItemRef::Const(_))
                )
            {
                // `Type.x` / `module.x` that did not resolve: already reported, or not a value
                return Ty::Err;
            }
        }
        let bt = self.expr(base);
        if complete {
            let t = self.inf.shallow(&bt);
            let items = self.type_members(&t);
            self.record_members(e.span, items);
        }
        match self.inf.shallow(&bt) {
            Ty::Adt(a, targs) if !self.g.adts[a].is_enum => {
                let ad = &self.g.adts[a];
                match ad.fields.iter().position(|(f, _)| f == name) {
                    Some(i) => {
                        self.g.note_ref(e.span, name, ad.item_spans[i], false, None);
                        self.t.res.insert(e.id, Res::Field(i));
                        if ad.c_union && self.write_target != Some(e.id) {
                            self.need_unsafe(
                                e.span,
                                format!(
                                    "đọc field `{name}` của union C phải nằm trong khối `unsafe:`"
                                ),
                                "bọc thao tác trong `unsafe:` bên trong một hàm `@safe`".into(),
                            );
                        }
                        let ty = ad.fields[i].1.subst(&targs);
                        self.record_hover(
                            e.span,
                            PendingHoverKind::Field {
                                name: name.to_string(),
                                ty: ty.clone(),
                            },
                        );
                        ty
                    }
                    None => {
                        if let Some(d) = self.g.unusable_c_field(a, name, e.span) {
                            self.err(d);
                            return Ty::Err;
                        }
                        let mut d = Diag::error(
                            e.span,
                            format!("struct `{}` không có field `{name}`", ad.display),
                        );
                        if ad.methods.contains_key(name) {
                            d = d.help(format!("`{name}` là method, gọi: `.{name}()`"));
                        } else if let Some(s) =
                            suggest(name, ad.fields.iter().map(|(f, _)| f.as_str()))
                        {
                            d = d.help(format!("có phải ý bạn là `{s}`?"));
                        }
                        let dropped = self.g.dropped_c_fields(a);
                        if d.help.is_none() && !dropped.is_empty() {
                            d = d.help(format!(
                                "binding bỏ bớt field C: {dropped}; đọc chúng bằng hàm bọc C"
                            ));
                        }
                        self.err(d);
                        Ty::Err
                    }
                }
            }
            Ty::Tuple(ts) => match name.parse::<usize>() {
                Ok(i) if i < ts.len() => {
                    self.t.res.insert(e.id, Res::Field(i));
                    let ty = ts[i].clone();
                    self.record_hover(
                        e.span,
                        PendingHoverKind::Field {
                            name: name.to_string(),
                            ty: ty.clone(),
                        },
                    );
                    ty
                }
                _ => {
                    let m = format!(
                        "tuple `{}` không có field `{name}`",
                        self.name(&Ty::Tuple(ts.clone()))
                    );
                    self.err(Diag::error(e.span, m));
                    Ty::Err
                }
            },
            Ty::Err => Ty::Err,
            Ty::Var(_) => {
                self.err(
                    Diag::error(base.span, "chưa biết kiểu của biểu thức này")
                        .help("ghi kiểu khi khai báo biến"),
                );
                Ty::Err
            }
            t => {
                let mut d = Diag::error(
                    e.span,
                    format!("kiểu `{}` không có field `{name}`", self.name(&t)),
                );
                if builtin_methods(&t).contains(&name) {
                    d = d.help(format!("`{name}` là method, gọi: `.{name}()`"));
                }
                self.err(d);
                Ty::Err
            }
        }
    }

    fn try_expr(&mut self, e: &'g Expr, x: &'g Expr) -> Ty {
        self.not_in_contract(e.span, "?");
        let t = self.expr(x);
        let ret = self.inf.shallow(&self.t.ret);
        let g = self.g;
        let bad_ret = |s: &mut Self| {
            let m = format!("hàm này trả `{}`", s.name(&ret));
            s.err(
                Diag::error(e.span, "toán tử `?` chỉ dùng trong hàm trả `Option` hoặc `Result`")
                    .note(g.fns[s.f].decl.span, m)
                    .help("đổi kiểu trả về thành `Option[...]` / `Result[..., E]`, hoặc xử lý bằng `match`"),
            );
        };
        match self.inf.shallow(&t) {
            Ty::Adt(a, targs) if a == g.option => {
                match ret {
                    Ty::Adt(r, _) if r == g.option => {}
                    Ty::Err => {}
                    Ty::Adt(r, _) if r == g.result => {
                        self.err(
                            Diag::error(e.span, "`?` trên `Option` trong hàm trả `Result`")
                                .note(g.fns[self.f].decl.span, "hàm trả `Result` ở đây")
                                .help("chuyển thành lỗi bằng `match`"),
                        );
                    }
                    _ => bad_ret(self),
                }
                targs[0].clone()
            }
            Ty::Adt(a, targs) if a == g.result => {
                match ret {
                    Ty::Adt(r, rargs) if r == g.result => {
                        if !self.inf.unify(&rargs[1], &targs[1]) {
                            let m = format!("kiểu lỗi không khớp: `?` trên `Result[_, {}]` trong hàm trả `Result[_, {}]`", self.name(&targs[1]), self.name(&rargs[1]));
                            self.err(
                                Diag::error(e.span, m)
                                    .note(g.fns[self.f].decl.span, "kiểu trả về ở đây")
                                    .help("`?` không tự chuyển kiểu lỗi; xử lý bằng `match`"),
                            );
                        }
                    }
                    Ty::Err => {}
                    Ty::Adt(r, _) if r == g.option => {
                        self.err(
                            Diag::error(e.span, "`?` trên `Result` trong hàm trả `Option`")
                                .note(g.fns[self.f].decl.span, "hàm trả `Option` ở đây")
                                .help("xử lý lỗi bằng `match`"),
                        );
                    }
                    _ => bad_ret(self),
                }
                targs[0].clone()
            }
            Ty::Err => Ty::Err,
            t => {
                let m = format!(
                    "toán tử `?` chỉ dùng cho `Option` hoặc `Result`, nhận `{}`",
                    self.name(&t)
                );
                self.err(Diag::error(e.span, m));
                Ty::Err
            }
        }
    }

    // ------------------------------------------------------------ calls

    fn map_args(
        &mut self,
        span: Span,
        what: &str,
        kind: &str,
        names: &[String],
        defs: &[Span],
        args: &[Arg],
    ) -> Vec<Option<usize>> {
        let mut order: Vec<Option<usize>> = vec![None; names.len()];
        let mut pos = 0;
        let mut named = false;
        let mut ok = true;
        for (i, a) in args.iter().enumerate() {
            match &a.name {
                Some(n) => {
                    named = true;
                    if let Some(k) = names.iter().position(|p| p == n) {
                        if let Some(&d) = defs.get(k) {
                            self.g.note_ref(a.span, n, d, true, None);
                        }
                    }
                    match names.iter().position(|p| p == n) {
                        Some(k) if order[k].is_some() => {
                            self.err(Diag::error(a.span, format!("`{n}` được truyền hai lần")));
                            ok = false;
                        }
                        Some(k) => order[k] = Some(i),
                        None => {
                            let mut d = Diag::error(
                                a.span,
                                format!("`{what}` không có tham số/field `{n}`"),
                            );
                            if let Some(s) = suggest(n, names.iter().map(|s| s.as_str())) {
                                d = d.help(format!("có phải ý bạn là `{s}`?"));
                            }
                            self.err(d);
                            ok = false;
                        }
                    }
                }
                None => {
                    if named {
                        self.err(Diag::error(
                            a.span,
                            "đối số theo vị trí phải đứng trước đối số có tên",
                        ));
                        ok = false;
                    } else if pos >= names.len() {
                        self.err(Diag::error(
                            a.span,
                            format!("thừa đối số: `{what}` nhận {} {kind}", names.len()),
                        ));
                        ok = false;
                    } else {
                        order[pos] = Some(i);
                        pos += 1;
                    }
                }
            }
        }
        let missing: Vec<String> = names
            .iter()
            .zip(&order)
            .filter(|(_, o)| o.is_none())
            .map(|(n, _)| format!("`{n}`"))
            .collect();
        if ok && !missing.is_empty() {
            self.err(
                Diag::error(
                    span,
                    format!("thiếu {kind} {} khi gọi `{what}`", missing.join(", ")),
                )
                .help(format!("`{what}` cần: {}", names.join(", "))),
            );
        }
        order
    }

    fn call(&mut self, e: &'g Expr, callee: &'g Expr, args: &'g [Arg]) -> Ty {
        if let Some((name, targ)) = self.task_item(callee) {
            match name {
                "group" => return self.task_group(e, targ, args, callee.span),
                "sleep_ms" => return self.task_sleep(e, targ, args, callee.span),
                "on_threads" => {
                    self.loop_bodies.extend(args.iter().map(|a| a.value.id));
                    if self.await_direct != Some(e.id) {
                        self.err(
                            Diag::error(e.span, "`task.on_threads` phải được `await` ngay tại chỗ gọi")
                                .help("viết `await task.on_threads(n, body)`; muốn làm việc khác trong lúc đợi thì đặt lời gọi này trong một `async fn` rồi `g.spawn` hàm đó"),
                        );
                    }
                }
                _ => {} // reported as a missing module member below
            }
        }
        if let Some((name, targ)) = self.thread_item(callee) {
            match name {
                "scope" => return self.thread_scope(e, targ, args, callee.span),
                "channel" => return self.thread_channel(e, targ, args, callee.span),
                _ => {} // reported as a missing module member below
            }
        }
        if let ExprKind::Name(n) = &callee.kind {
            if self.lookup_var(n).is_none() && self.g.lookup(self.module, n).is_none() {
                match n.as_str() {
                    "start_job" if self.g.runs_jobs(self.module) => {
                        let job = Ty::Clo(vec![], Box::new(Ty::Unit), true);
                        self.expect(&args[0].value, &job);
                        self.t.res.insert(e.id, Res::Call(CallRes::JobStart));
                        return Ty::Unit;
                    }
                    "start_loop" if self.g.is_task(self.module) => {
                        let unit = Ty::Task(Box::new(Ty::Unit));
                        self.loop_bodies.insert(args[0].value.id);
                        self.expect(&args[0].value, &Ty::Clo(vec![], Box::new(unit), true));
                        self.t.res.insert(e.id, Res::Call(CallRes::JobStart));
                        return Ty::Unit;
                    }
                    "count_jobs" if self.g.runs_jobs(self.module) => {
                        for a in args {
                            self.expect(&a.value, &INT);
                        }
                        self.t.res.insert(e.id, Res::Call(CallRes::JobCount));
                        return Ty::Unit;
                    }
                    "old" if self.contract.is_some() => return self.old_value(e, args),
                    "assert" => {
                        self.record_hover(
                            callee.span,
                            PendingHoverKind::Text("fn assert(cond: bool, msg: str)".into()),
                        );
                        if args.is_empty() || args.len() > 2 {
                            self.err(Diag::error(
                                e.span,
                                "`assert` nhận 1 hoặc 2 đối số: `assert(cond)` / `assert(cond, msg)`",
                            ));
                        }
                        for (i, a) in args.iter().enumerate() {
                            self.expect(&a.value, if i == 0 { &Ty::Bool } else { &Ty::Str });
                        }
                        self.t.res.insert(e.id, Res::Call(CallRes::Assert));
                        return Ty::Unit;
                    }
                    "assert_eq" => {
                        self.record_hover(
                            callee.span,
                            PendingHoverKind::Text("fn assert_eq[T: Eq](a: T, b: T)".into()),
                        );
                        let ts: Vec<Ty> = args.iter().map(|a| self.expr(&a.value)).collect();
                        if ts.len() != 2 {
                            self.err(Diag::error(
                                e.span,
                                "`assert_eq` nhận đúng 2 đối số: `assert_eq(a, b)`",
                            ));
                        } else if !self.inf.unify(&ts[0], &ts[1]) {
                            let m = format!(
                                "`assert_eq` cần hai đối số cùng kiểu, nhận `{}` và `{}`",
                                self.name(&ts[0]),
                                self.name(&ts[1])
                            );
                            self.err(Diag::error(e.span, m));
                        } else {
                            self.deferred
                                .push((ts[0].clone(), Need::Eq, e.span, "assert_eq"));
                        }
                        let excl: Vec<_> = args
                            .iter()
                            .zip(ts)
                            .map(|(a, t)| (&a.value, ParamMode::Borrow, t))
                            .collect();
                        self.exclusivity(&excl);
                        self.t.res.insert(e.id, Res::Call(CallRes::AssertEq));
                        return Ty::Unit;
                    }
                    "print" => {
                        self.record_hover(
                            callee.span,
                            PendingHoverKind::Text("fn print(...)".to_string()),
                        );
                        let mut excl = vec![];
                        for a in args {
                            if a.name.is_some() {
                                self.err(Diag::error(a.span, "`print` không nhận đối số có tên"));
                            }
                            let t = self.expr(&a.value);
                            self.check_printable(a.value.span, &t);
                            excl.push((&a.value, ParamMode::Borrow, t));
                        }
                        self.exclusivity(&excl);
                        self.t.res.insert(e.id, Res::Call(CallRes::Print));
                        return Ty::Unit;
                    }
                    "panic" => {
                        self.record_hover(
                            callee.span,
                            PendingHoverKind::Text("fn panic(message: str) -> never".to_string()),
                        );
                        if args.len() != 1 {
                            self.err(Diag::error(e.span, "`panic` nhận đúng 1 đối số kiểu `str`"));
                        }
                        for a in args {
                            self.expect(&a.value, &Ty::Str);
                        }
                        self.t.res.insert(e.id, Res::Call(CallRes::Panic));
                        return Ty::Never;
                    }
                    "null_ptr" => return self.null_ptr(e, None, args, callee.span),
                    "null_cfn" => return self.null_cfn(e, args, callee.span),
                    "rc" | "arc" => return self.rc_new(e, n == "arc", args, callee.span),
                    "range" => {
                        self.err(
                            Diag::error(e.span, "`range` chỉ dùng trong `for`")
                                .help("ví dụ: `for i in range(0, n):`"),
                        );
                        return Ty::Err;
                    }
                    _ => {}
                }
            }
        }
        // `U.m(..)` with `U` a generic parameter of this fn
        if let ExprKind::Field(base, m) = &callee.kind {
            if let ExprKind::Name(n) = &base.kind {
                if self.lookup_var(n).is_none() && self.g.lookup(self.module, n).is_none() {
                    if let Some(j) = self.gen_names.iter().position(|g| g == n) {
                        self.t.expr_ty.insert(callee.id, Ty::Err);
                        return self.generic_static_call(e, j, m, args, callee.span);
                    }
                    // `T.zero()` / `Self.zero()` in a default method: `T`/`Self` are fixed by the impl
                    let al = self
                        .g
                        .alias
                        .borrow()
                        .iter()
                        .find(|a| a.0 == *n)
                        .map(|a| a.1.clone());
                    if let Some(t @ Ty::Adt(a, _)) = al {
                        self.t.expr_ty.insert(callee.id, Ty::Err);
                        return self.assoc_call(e, a, &t, m, args, callee.span);
                    }
                }
            }
        }
        if let Some(p) = self.resolve_path(callee) {
            self.t.expr_ty.insert(callee.id, Ty::Err);
            match p {
                P::Fn(f) => return self.call_fn(e, f, None, args, callee.span),
                P::Adt(a) if !self.g.adts[a].is_enum => {
                    return self.struct_ctor(e, a, args, callee.span)
                }
                P::Variant(a, k) => return self.variant_ctor(e, a, k, args, callee.span),
                P::Assoc(a) => {
                    let ExprKind::Field(_, m) = &callee.kind else {
                        unreachable!()
                    };
                    let rty = Ty::Adt(a, vec![]);
                    return self.assoc_call(e, a, &rty, m, args, callee.span);
                }
                P::Adt(a) => {
                    let d = self.g.adts[a].display.clone();
                    self.err(
                        Diag::error(
                            callee.span,
                            format!("`{d}` là enum, không gọi trực tiếp được"),
                        )
                        .help(format!("gọi variant: `{d}.<Variant>(...)`")),
                    );
                }
                P::Other(w) => self.err(Diag::error(
                    callee.span,
                    format!("`{}` là {w}, không gọi được", borrowck::expr_text(callee)),
                )),
                P::Const(_) => self.err(Diag::error(
                    callee.span,
                    format!("`{}` là hằng, không gọi được", borrowck::expr_text(callee)),
                )),
                P::Poisoned | P::Error => {}
            }
            for a in args {
                self.expr(&a.value);
            }
            return Ty::Err;
        }
        match &callee.kind {
            ExprKind::Field(recv, m) => return self.method_call(e, recv, m, args, callee.span),
            ExprKind::Index(base, idx)
                if matches!(&base.kind, ExprKind::Field(r, m) if m == "cast"
                && match &r.kind {
                    ExprKind::Name(n) => self.lookup_var(n).is_some(),
                    _ => true,
                }) =>
            {
                let ExprKind::Field(recv, _) = &base.kind else {
                    unreachable!()
                };
                self.t.expr_ty.insert(callee.id, Ty::Err);
                return self.ptr_cast(e, recv, idx, args);
            }
            ExprKind::Index(base, idx)
                if matches!(&base.kind, ExprKind::Name(n) if n == "null_ptr"
                    && self.lookup_var(n).is_none() && self.g.lookup(self.module, n).is_none()) =>
            {
                self.t.expr_ty.insert(callee.id, Ty::Err);
                return self.null_ptr(e, Some(idx), args, base.span);
            }
            ExprKind::Index(base, idx) => match self.resolve_path(base) {
                Some(p @ (P::Fn(_) | P::Adt(_))) => {
                    // explicit type arguments: `f[int](...)`, `Stack[int](...)`
                    let written = type_args(idx).unwrap_or_else(|| {
                        self.err(
                            Diag::error(idx.span, "cần tên kiểu trong `[...]`")
                                .help("ví dụ: `max[int](a, b)`"),
                        );
                        vec![]
                    });
                    if written.is_empty() {
                        for a in args {
                            self.expr(&a.value);
                        }
                        return Ty::Err;
                    }
                    let tys = written
                        .iter()
                        .map(|te| {
                            self.g
                                .resolve_ty(te, self.module, &self.gen_names, &mut self.diags)
                                .subst(&self.targs)
                        })
                        .collect();
                    self.explicit = Some((tys, idx.span));
                    self.t.expr_ty.insert(callee.id, Ty::Err);
                    match p {
                        P::Fn(f) => return self.call_fn(e, f, None, args, base.span),
                        P::Adt(a) if !self.g.adts[a].is_enum => {
                            return self.struct_ctor(e, a, args, base.span)
                        }
                        _ => {
                            self.explicit = None;
                            self.err(Diag::error(
                                callee.span,
                                "enum không gọi trực tiếp được; gọi variant `Enum.Variant(...)`",
                            ));
                        }
                    }
                }
                Some(P::Poisoned) | Some(P::Error) => {}
                _ => return self.call_clo_expr(e, callee, args),
            },
            ExprKind::Name(n) => {
                if let Some(v) = self.lookup_var(n) {
                    if let Ty::Fn(ps, r) | Ty::Clo(ps, r, _) = self.inf.shallow(&self.t.vars[v].ty)
                    {
                        return self.call_fn_value(e, callee, v, &ps, *r, args);
                    }
                    if matches!(self.inf.shallow(&self.t.vars[v].ty), Ty::CFn(..)) {
                        return self.call_clo_expr(e, callee, args);
                    }
                    self.record_hover(callee.span, PendingHoverKind::Variable(v));
                    let tn = self.name(&self.t.vars[v].ty.clone());
                    self.err(Diag::error(
                        callee.span,
                        format!("`{n}` là biến kiểu `{tn}`, không phải hàm"),
                    ));
                } else {
                    self.unknown_name(callee.span, n, "hàm");
                }
            }
            ExprKind::Lambda { .. } => self.err(not_passed(callee.span)),

            _ => return self.call_clo_expr(e, callee, args),
        }
        for a in args {
            self.expr(&a.value);
        }
        Ty::Err
    }

    // ------------------------------------------------------------ lambdas, std.thread

    /// Argument for a parameter of type `fn(..)` (`want`): a lambda, or a `fn` value passed on.
    fn fn_arg(&mut self, a: &'g Expr, want: &Ty) -> Ty {
        if let ExprKind::Lambda { params, body, .. } = &a.kind {
            self.spans.insert(a.id, a.span);
            let t = self.lambda(a, params, body, want, false);
            self.t.expr_ty.insert(a.id, t.clone());
            return t;
        }
        if let Some((ps, r)) = self.named_fn(a, false) {
            let t = Ty::Fn(ps, r);
            self.unify_at(a.span, want, &t);
            self.spans.insert(a.id, a.span);
            self.t.expr_ty.insert(a.id, t.clone());
            return t;
        }
        self.allow = Some(a.id);
        let t = self.expr(a);
        self.allow = None;
        self.unify_at(a.span, want, &t);
        t
    }

    /// Check a lambda against the expected `fn` type: untyped params take their types from
    /// it. The body shares this function's variables; outer ones it uses are captured.
    /// `heap`: an escaping closure (`Ty::Clo`, captures by value) instead of a direct argument to
    /// a `fn` parameter (`Ty::Fn`, captures by borrow).
    fn lambda(
        &mut self,
        e: &Expr,
        params: &'g [Param],
        body: &'g Block,
        want: &Ty,
        heap: bool,
    ) -> Ty {
        let send = matches!(self.inf.shallow(want), Ty::Clo(.., true));
        let (ps, ret) = match self.inf.shallow(want) {
            Ty::Fn(ps, r) | Ty::Clo(ps, r, _) => (ps, r),
            _ => {
                // no expected `fn` type: parameter and result types are inferred
                let ps: Vec<Ty> = params
                    .iter()
                    .map(|_| self.inf.fresh(VarKind::Any))
                    .collect();
                let r = Box::new(self.inf.fresh(VarKind::Any));
                (ps, r)
            }
        };
        let inout_lam = std::mem::take(&mut self.next_lambda_inout);
        if params.len() != ps.len() {
            let m = format!(
                "lambda có {} tham số, nhưng kiểu cần là `{}`",
                params.len(),
                self.name(want)
            );
            self.err(Diag::error(e.span, m));
        }
        let watermark = self.t.vars.len();
        self.scopes.push(vec![]);
        let mut pvars = vec![];
        for (i, p) in params.iter().enumerate() {
            let mut ty = ps.get(i).cloned().unwrap_or(Ty::Err);
            if let Some(te) = &p.ty {
                let at = self
                    .g
                    .resolve_ty(te, self.module, &self.gen_names, &mut self.diags)
                    .subst(&self.targs);
                self.unify_at(p.span, &ty, &at);
                ty = at;
            }
            let mode = if inout_lam {
                if p.mode != ParamMode::Inout {
                    self.err(
                        Diag::error(p.span, "lambda của `update` cần tham số `inout`")
                            .help("viết `rc.update(fn(v: inout T): ...)`: `v` là giá trị trong ô, sửa tại chỗ"),
                    );
                }
                ParamMode::Inout
            } else {
                if p.mode != ParamMode::Borrow {
                    self.err(
                        Diag::error(p.span, "tham số lambda không dùng `inout`/`owned`")
                            .help("tham số lambda luôn là mượn đọc"),
                    );
                }
                ParamMode::Borrow
            };
            let v = self.new_var(&p.name, ty, inout_lam, VKind::Param(mode), p.span);
            let name_span = Span {
                hi: p.span.lo + p.name.len() as u32,
                ..p.span
            };
            self.record_hover(name_span, PendingHoverKind::Variable(v));
            self.scopes.last_mut().unwrap().push((p.name.clone(), v));
            pvars.push(v);
        }
        let ret = *ret;
        let ExprKind::Lambda {
            is_async,
            ret: declared,
            ..
        } = &e.kind
        else {
            unreachable!("only a lambda gets here")
        };
        let is_async = *is_async;
        let body_ret = if is_async {
            self.async_lambda_result(e, &ret, &pvars, send)
        } else {
            ret.clone()
        };
        if let Some(te) = declared {
            let at = self
                .g
                .resolve_ty(te, self.module, &self.gen_names, &mut self.diags)
                .subst(&self.targs);
            self.unify_at(te.span(), &body_ret, &at);
        }
        let saved_ret = std::mem::replace(&mut self.t.ret, body_ret.clone());
        let saved_loops = std::mem::take(&mut self.loops);
        let saved = self.state();
        let async_ok = std::mem::take(&mut self.next_lambda_async);
        let saved_direct = self.ret_direct.take();
        let returns_task = (!send || self.loop_bodies.contains(&e.id))
            && matches!(self.inf.shallow(&ret), Ty::Task(_));
        self.lambdas.push(LamCx {
            watermark,
            params: pvars.clone(),
            captures: vec![],
            async_ok,
            returns_task,
            is_async,
        });
        // `fn(x): expr` returns expr; the block form returns only with `return`
        let expr_form = body.stmts.len() == 1 && body.stmts[0].span == body.span;
        self.block(body, expr_form);
        if self.reachable && !expr_form && !self.inf.unify(&body_ret, &Ty::Unit) {
            let m = format!(
                "lambda có thể kết thúc mà không trả về `{}`",
                self.name(&body_ret)
            );
            self.err(Diag::error(e.span, m).help("thêm `return ...` ở cuối thân lambda"));
        }
        let lc = self.lambdas.pop().unwrap();
        self.ret_direct = saved_direct;
        if heap || is_async {
            for (v, span) in &lc.captures {
                self.stored_captures
                    .push((self.t.vars[*v].ty.clone(), *span));
                // S1: a `ref struct` or a `-> ref` result is a borrow; the closure may outlive its owner
                if self.ref_bound.contains(v) {
                    self.err(ref_in_closure(*span));
                }
                if matches!(self.inf.shallow(&self.t.vars[*v].ty), Ty::Fn(..)) {
                    self.err(
                        Diag::error(
                            *span,
                            "closure được lưu lại không bắt được tham số kiểu `fn`",
                        )
                        .help("khai báo tham số là `f: owned fn(..)` để giữ được closure"),
                    );
                }
            }
        }
        self.scopes.pop();
        self.loops = saved_loops;
        self.t.ret = saved_ret;
        self.set_state(saved);
        if self.loop_bodies.contains(&e.id) {
            let caps = lc
                .captures
                .iter()
                .map(|&(v, span)| (self.t.vars[v].ty.clone(), span));
            self.loop_captures.extend(caps);
        }
        self.t.lambdas.insert(
            e.id,
            LambdaInfo {
                params: pvars,
                captures: lc.captures,
                ret: ret.clone(),
                inout: inout_lam,
                is_async,
            },
        );
        if heap {
            Ty::Clo(ps, Box::new(ret), send)
        } else {
            Ty::Fn(ps, Box::new(ret))
        }
    }

    fn async_lambda_result(&mut self, e: &Expr, ret: &Ty, params: &[VarId], send: bool) -> Ty {
        if send && !self.loop_bodies.contains(&e.id) {
            self.err(async_off_thread(e.span));
        }
        for &v in params {
            let (ty, span) = (self.t.vars[v].ty.clone(), self.t.vars[v].span);
            if matches!(self.inf.shallow(&ty), Ty::Fn(..)) {
                self.err(
                    Diag::error(span, "tham số của lambda `async fn` không nhận được `fn` mượn")
                        .help("closure mượn không sống qua điểm `await`; bắt một closure được giữ lại (`owned fn(..)`)"),
                );
            }
            self.stored_captures.push((ty, span));
        }
        let value = self.inf.fresh(VarKind::Any);
        if !self.inf.unify(ret, &Ty::Task(Box::new(value.clone()))) {
            let m = format!(
                "`async fn` trả về `task.Task[..]`, nhưng chỗ này cần hàm trả về `{}`",
                self.name(ret)
            );
            self.err(
                Diag::error(e.span, m)
                    .help("bỏ `async`, hoặc truyền cho tham số có kiểu `fn(..) -> task.Task[T]`"),
            );
            return Ty::Err;
        }
        value
    }

    /// `f(a, b)` where `f` is a variable of type `fn(A, B) -> R`.
    fn call_fn_value(
        &mut self,
        e: &'g Expr,
        callee: &'g Expr,
        v: VarId,
        ps: &[Ty],
        ret: Ty,
        args: &'g [Arg],
    ) -> Ty {
        self.t.res.insert(callee.id, Res::Var(v));
        self.t.expr_ty.insert(callee.id, self.t.vars[v].ty.clone());
        self.use_var(v, callee.span);
        self.touch(v, callee.span);
        self.record_hover(callee.span, PendingHoverKind::Variable(v));
        self.note_var(callee.span, v);
        if args.len() != ps.len() {
            let n = self.t.vars[v].name.clone();
            self.err(Diag::error(
                e.span,
                format!("`{n}` nhận {} đối số, nhận {}", ps.len(), args.len()),
            ));
        }
        let mut excl = vec![];
        for (i, a) in args.iter().enumerate() {
            if a.name.is_some() {
                self.err(Diag::error(a.span, "giá trị hàm không nhận đối số có tên"));
            }
            let t = match ps.get(i) {
                Some(p) => self.expect(&a.value, p),
                None => self.expr(&a.value),
            };
            excl.push((&a.value, ParamMode::Borrow, t));
        }
        self.exclusivity(&excl);
        self.t.res.insert(e.id, Res::Call(CallRes::CallFn(v)));
        ret
    }

    /// `xs[i](a)`, `make()(a)`: call of an arbitrary expression of type `fn(..)`.
    fn call_clo_expr(&mut self, e: &'g Expr, callee: &'g Expr, args: &'g [Arg]) -> Ty {
        let ct = self.expr(callee);
        match self.inf.shallow(&ct) {
            Ty::Clo(ps, r, _) => self.call_clo_typed(e, &ps, *r, callee, args),
            Ty::CFn(ps, r) => self.call_cfn(e, &ps, *r, args),
            Ty::Err => {
                for a in args {
                    self.expr(&a.value);
                }
                Ty::Err
            }
            _ => {
                self.err(Diag::error(callee.span, "không gọi được biểu thức này"));
                for a in args {
                    self.expr(&a.value);
                }
                Ty::Err
            }
        }
    }

    /// `f(a, b)` where `f` has type `cfn(A, B) -> R`: a call through a C function pointer. The pointer may be null
    /// or dangle (it can come from C), so, like `ptr[T]` operations, it is only allowed inside `unsafe:`.
    fn call_cfn(&mut self, e: &'g Expr, ps: &[Ty], ret: Ty, args: &'g [Arg]) -> Ty {
        self.need_unsafe(
            e.span,
            "gọi con trỏ hàm C (`cfn`) phải nằm trong khối `unsafe:`".into(),
            "bọc lời gọi trong `unsafe:` bên trong một hàm `@safe`".into(),
        );
        if args.len() != ps.len() {
            self.err(Diag::error(
                e.span,
                format!(
                    "con trỏ hàm C nhận {} đối số, nhận {}",
                    ps.len(),
                    args.len()
                ),
            ));
        }
        let mut excl = vec![];
        for (i, a) in args.iter().enumerate() {
            if a.name.is_some() {
                self.err(Diag::error(
                    a.span,
                    "con trỏ hàm C không nhận đối số có tên",
                ));
            }
            let t = match ps.get(i) {
                Some(p) => self.expect(&a.value, p),
                None => self.expr(&a.value),
            };
            excl.push((&a.value, ParamMode::Borrow, t));
        }
        self.exclusivity(&excl);
        self.t.res.insert(e.id, Res::Call(CallRes::CallCFn));
        ret
    }

    /// Arguments of a call through an already checked callee expression (`CallRes::CallExpr`).
    fn call_clo_typed(
        &mut self,
        e: &'g Expr,
        ps: &[Ty],
        ret: Ty,
        callee: &'g Expr,
        args: &'g [Arg],
    ) -> Ty {
        if args.len() != ps.len() {
            self.err(Diag::error(
                e.span,
                format!("giá trị hàm nhận {} đối số, nhận {}", ps.len(), args.len()),
            ));
        }
        let mut excl = vec![];
        for (i, a) in args.iter().enumerate() {
            if a.name.is_some() {
                self.err(Diag::error(a.span, "giá trị hàm không nhận đối số có tên"));
            }
            let t = match ps.get(i) {
                Some(p) => self.expect(&a.value, p),
                None => self.expr(&a.value),
            };
            excl.push((&a.value, ParamMode::Borrow, t));
        }
        for a in args {
            self.ref_result_outlives(callee, &a.value);
        }
        self.exclusivity(&excl);
        self.t.res.insert(e.id, Res::Call(CallRes::CallExpr));
        ret
    }

    /// May the code being checked start executor work (call an `async fn`, `task.sleep_ms`)? Only an `async fn`
    /// body and the `task.group` lambdas inside it run on the executor thread; any other lambda could be handed
    /// to `thread.scope`, and the executor is not thread-safe (DESIGN.md "async/await", thread safety).
    fn exec_ok(&self) -> bool {
        let inner = self.lambdas.iter().rposition(|l| l.is_async).map(|i| i + 1);
        (inner.is_some() || self.g.fns[self.f].decl.is_async)
            && self.lambdas[inner.unwrap_or(0)..]
                .iter()
                .all(|l| l.async_ok)
    }

    fn starts_task(&mut self, e: &Expr, f: &FnDecl) {
        if f.is_async
            && self.await_direct != Some(e.id) // `await f()` outside async: reported by the await
            && !(self.ret_direct == Some(e.id) && self.lambdas.last().is_none_or(|l| l.returns_task))
            && !self.exec_ok()
        {
            if self.lambdas.is_empty() {
                self.err(
                    Diag::error(e.span, format!("không gọi `async fn {}` ngoài `async fn` được", f.name))
                        .help("đặt lời gọi trong một `async fn` (rồi `await` nó) hoặc dùng `async fn main()` làm điểm vào"),
                );
            } else {
                self.err(
                    Diag::error(e.span, format!("không gọi `async fn {}` trong lambda này được: lambda có thể chạy trên thread khác, mà executor chỉ chạy trên thread của `main`", f.name))
                        .help("chỉ gọi `async fn` trong thân `async fn` hoặc trong lambda của `task.group`; thread gửi kết quả qua `thread.channel` rồi `await rx.recv()`"),
                );
            }
        }
    }

    /// Is the code being checked inside an `async fn` body (not in a lambda inside it)?
    fn in_async(&self) -> bool {
        self.lambdas
            .last()
            .map_or(self.g.fns[self.f].decl.is_async, |l| l.is_async)
    }

    /// `task.x` with `task` the std module (or its alias).
    fn task_item(&self, callee: &'g Expr) -> Option<(&'g str, Option<&'g Expr>)> {
        let (f, targ) = match &callee.kind {
            ExprKind::Index(b, i) => (&**b, Some(&**i)),
            _ => (callee, None),
        };
        let ExprKind::Field(base, n) = &f.kind else {
            return None;
        };
        let ExprKind::Name(bn) = &base.kind else {
            return None;
        };
        if self.lookup_var(bn).is_some() {
            return None;
        }
        match self.g.lookup(self.module, bn) {
            Some(ItemRef::Module(m)) if self.g.is_task(m) => {
                self.g.note_module(self.module, bn, base.span);
                Some((n.as_str(), targ))
            }
            _ => None,
        }
    }

    /// `task.group(body: fn(task.Group) -> R) -> task.Task[R]`; only as `await task.group(..)`.
    fn task_group(
        &mut self,
        e: &'g Expr,
        targ: Option<&'g Expr>,
        args: &'g [Arg],
        callee_span: Span,
    ) -> Ty {
        self.record_hover(
            callee_span,
            PendingHoverKind::Text("async fn task.group[R](body: fn(task.Group) -> R) -> R".into()),
        );
        let awaited = self.await_direct == Some(e.id);
        self.await_direct = None;
        if let Some(t) = targ {
            self.err(Diag::error(t.span, "`task.group` không nhận tham số kiểu"));
        }
        if !awaited {
            self.err(
                Diag::error(e.span, "`task.group` phải được `await` ngay tại chỗ gọi")
                    .help("viết `await task.group(fn(g): ...)`; nhóm task đợi mọi task con xong rồi mới trả kết quả"),
            );
        }
        let r = self.inf.fresh(VarKind::Any);
        let want = Ty::Fn(vec![Ty::Group], Box::new(r.clone()));
        match args {
            [a] if a.name.is_none() => {
                self.next_lambda_async = true;
                self.fn_arg(&a.value, &want);
                self.next_lambda_async = false;
            }
            _ => {
                self.err(
                    Diag::error(e.span, "`task.group` nhận đúng 1 đối số")
                        .help("viết `await task.group(fn(g): ...)`"),
                );
                for a in args {
                    self.expr(&a.value);
                }
                return Ty::Err;
            }
        }
        self.escapes.push((r.clone(), e.span));
        self.t.res.insert(e.id, Res::Call(CallRes::TaskGroup));
        Ty::Task(Box::new(r))
    }

    /// `task.sleep_ms(ms: int) -> task.Task[()]`
    fn task_sleep(
        &mut self,
        e: &'g Expr,
        targ: Option<&'g Expr>,
        args: &'g [Arg],
        callee_span: Span,
    ) -> Ty {
        self.record_hover(
            callee_span,
            PendingHoverKind::Text("fn task.sleep_ms(ms: int) -> task.Task[()]".into()),
        );
        if let Some(t) = targ {
            self.err(Diag::error(
                t.span,
                "`task.sleep_ms` không nhận tham số kiểu",
            ));
        }
        match args {
            [a] if a.name.is_none() => {
                self.expect(&a.value, &INT);
            }
            _ => {
                self.err(
                    Diag::error(e.span, "`task.sleep_ms` nhận đúng 1 đối số kiểu `int`")
                        .help("viết `await task.sleep_ms(100)`"),
                );
                for a in args {
                    self.expr(&a.value);
                }
                return Ty::Err;
            }
        }
        if !self.exec_ok() {
            self.err(
                Diag::error(e.span, "không gọi `task.sleep_ms` ngoài thân `async fn` được")
                    .help("`task.sleep_ms` chỉ dùng trong `async fn` (hoặc lambda của `task.group`); lambda khác có thể chạy trên thread"),
            );
        }
        self.t.res.insert(e.id, Res::Call(CallRes::Sleep));
        Ty::Task(Box::new(Ty::Unit))
    }

    /// `g.spawn(t)`: what enters the group must be `Send` — the result, and (for a direct
    /// `g.spawn(f(args))`) every argument the new task keeps.
    fn group_spawn_checks(&mut self, a: &Expr, ret: &Ty) {
        if let Ty::Task(r) = ret {
            self.task_sends.push(((**r).clone(), a.span));
        }
        if let Some(Res::Call(CallRes::Fn {
            f,
            targs,
            order,
            method,
        })) = self.t.res.get(&a.id).cloned()
        {
            let fd = &self.g.fns[f];
            let ExprKind::Call { args, .. } = &a.kind else {
                return;
            };
            if method {
                self.task_sends
                    .push((fd.params[0].ty.subst(&targs), a.span));
            }
            for (k, o) in order.iter().enumerate() {
                let sp = args.get(*o).map_or(a.span, |x| x.value.span);
                if let Some(p) = fd.params.get(k + method as usize) {
                    self.task_sends.push((p.ty.subst(&targs), sp));
                }
            }
        }
    }

    /// `thread.x` / `thread.x[T]` with `thread` the std module (or its alias).
    fn thread_item(&self, callee: &'g Expr) -> Option<(&'g str, Option<&'g Expr>)> {
        let (f, targ) = match &callee.kind {
            ExprKind::Index(b, i) => (&**b, Some(&**i)),
            _ => (callee, None),
        };
        let ExprKind::Field(base, n) = &f.kind else {
            return None;
        };
        let ExprKind::Name(bn) = &base.kind else {
            return None;
        };
        if self.lookup_var(bn).is_some() {
            return None;
        }
        match self.g.lookup(self.module, bn) {
            Some(ItemRef::Module(m)) if self.g.is_thread(m) => {
                self.g.note_module(self.module, bn, base.span);
                Some((n.as_str(), targ))
            }
            _ => None,
        }
    }

    /// `thread.scope(body: fn(thread.Scope) -> R) -> R`
    fn thread_scope(
        &mut self,
        e: &'g Expr,
        targ: Option<&'g Expr>,
        args: &'g [Arg],
        callee_span: Span,
    ) -> Ty {
        self.record_hover(
            callee_span,
            PendingHoverKind::Text("fn thread.scope[R](body: fn(thread.Scope) -> R) -> R".into()),
        );
        if let Some(t) = targ {
            self.err(Diag::error(
                t.span,
                "`thread.scope` không nhận tham số kiểu",
            ));
        }
        let r = self.inf.fresh(VarKind::Any);
        let want = Ty::Fn(vec![Ty::Scope], Box::new(r.clone()));
        match args {
            [a] if a.name.is_none() => {
                self.fn_arg(&a.value, &want);
            }
            _ => {
                self.err(
                    Diag::error(e.span, "`thread.scope` nhận đúng 1 đối số")
                        .help("viết `thread.scope(fn(s): ...)`"),
                );
                for a in args {
                    self.expr(&a.value);
                }
                return Ty::Err;
            }
        }
        self.escapes.push((r.clone(), e.span));
        self.t.res.insert(e.id, Res::Call(CallRes::ThreadScope));
        r
    }

    /// `thread.channel[T]() -> (thread.Sender[T], thread.Receiver[T])`
    fn thread_channel(
        &mut self,
        e: &'g Expr,
        targ: Option<&'g Expr>,
        args: &'g [Arg],
        callee_span: Span,
    ) -> Ty {
        self.record_hover(
            callee_span,
            PendingHoverKind::Text(
                "fn thread.channel[T]() -> (thread.Sender[T], thread.Receiver[T])".into(),
            ),
        );
        let el = match targ.map(|x| (x, expr_to_type(x))) {
            None => self.inf.fresh(VarKind::Any),
            Some((_, Some(te))) => self
                .g
                .resolve_ty(&te, self.module, &self.gen_names, &mut self.diags)
                .subst(&self.targs),
            Some((x, None)) => {
                self.err(
                    Diag::error(x.span, "cần tên kiểu trong `[...]`")
                        .help("ví dụ: `thread.channel[str]()`"),
                );
                Ty::Err
            }
        };
        if !args.is_empty() {
            self.err(Diag::error(e.span, "`thread.channel` không nhận đối số"));
            for a in args {
                self.expr(&a.value);
            }
        }
        self.sends.push((el.clone(), e.span));
        self.t.res.insert(e.id, Res::Call(CallRes::Channel));
        Ty::Tuple(vec![
            Ty::Sender(Box::new(el.clone())),
            Ty::Receiver(Box::new(el)),
        ])
    }

    /// S5 for a value of variable `v` crossing to another thread: a closure bound by
    /// `let f = fn...` is Send iff everything it captures is; any other `fn` value is not Send.
    fn send_var(&mut self, v: VarId, span: Span) {
        if let (Ty::Clo(..), Some(&lid)) = (
            self.inf.shallow(&self.t.vars[v].ty),
            self.clo_origin.get(&v),
        ) {
            let caps = self.t.lambdas[&lid].captures.clone();
            for (c, _) in caps {
                self.send_var(c, span);
            }
            return;
        }
        self.sends.push((self.t.vars[v].ty.clone(), span));
    }

    /// `s.spawn(f)`: S5 (`Send`) and "borrowed variables outlive the scope" checks.
    fn spawn_checks(&mut self, e: &Expr, recv: &Expr, f: &Expr, ret: &Ty) {
        if matches!(f.kind, ExprKind::Lambda { is_async: true, .. }) {
            self.err(async_off_thread(f.span));
        }
        // variables declared in the body that received `s` die before the scope joins
        let mark = self
            .var_of(recv)
            .and_then(|s| self.lambdas.iter().rev().find(|l| l.params.contains(&s)))
            .map_or(0, |l| l.watermark);
        match self.t.lambdas.get(&f.id).map(|l| l.captures.clone()) {
            Some(caps) => {
                for (v, span) in caps {
                    let n = self.t.vars[v].name.clone();
                    if v >= mark {
                        self.err(
                            Diag::error(
                                span,
                                format!("thread không được mượn biến `{n}` khai báo bên trong thân `thread.scope`"),
                            )
                            .note(self.t.vars[v].span, "khai báo ở đây")
                            .help(format!("khai báo `{n}` trước `thread.scope`, hoặc gửi giá trị qua channel")),
                        );
                    }
                    self.send_var(v, span);
                }
            }
            None => match self.var_of(f) {
                Some(v) => self.send_var(v, f.span),
                None => self.sends.push((self.t.expr_ty[&f.id].clone(), f.span)),
            },
        }
        if let Ty::JoinHandle(r) = ret {
            self.sends.push(((**r).clone(), e.span));
        }
    }

    /// `null_ptr()` / `null_ptr[T]()`: a null `ptr[T]`, T inferred or explicit.
    fn null_ptr(
        &mut self,
        e: &'g Expr,
        targ: Option<&'g Expr>,
        args: &'g [Arg],
        callee_span: Span,
    ) -> Ty {
        self.record_hover(
            callee_span,
            PendingHoverKind::Text("fn null_ptr[T]() -> ptr[T]".to_string()),
        );
        if !args.is_empty() {
            self.err(Diag::error(e.span, "`null_ptr` không nhận đối số"));
            for a in args {
                self.expr(&a.value);
            }
        }
        let el = match targ {
            None => self.inf.fresh(VarKind::Any),
            Some(x) => self.ptr_targ(x, "null_ptr[i32]()"),
        };
        self.t.res.insert(e.id, Res::Call(CallRes::NullPtr));
        Ty::Ptr(Box::new(el))
    }

    fn null_cfn(&mut self, e: &'g Expr, args: &'g [Arg], callee_span: Span) -> Ty {
        self.record_hover(
            callee_span,
            PendingHoverKind::Text("fn null_cfn() -> cfn(..)".to_string()),
        );
        if !args.is_empty() {
            self.err(Diag::error(e.span, "`null_cfn` không nhận đối số"));
            for a in args {
                self.expr(&a.value);
            }
        }
        let t = self.inf.fresh(VarKind::Any);
        self.null_cfns.push((t.clone(), e.span));
        self.t.res.insert(e.id, Res::Call(CallRes::NullPtr));
        t
    }

    fn rc_new(&mut self, e: &'g Expr, atomic: bool, args: &'g [Arg], callee_span: Span) -> Ty {
        let n = if atomic { "arc" } else { "rc" };
        let tn = if atomic { "Arc" } else { "Rc" };
        self.record_hover(
            callee_span,
            PendingHoverKind::Text(format!("fn {n}[T](v: T) -> {tn}[T]")),
        );
        if args.len() != 1 || args[0].name.is_some() {
            self.err(Diag::error(
                e.span,
                format!("`{n}` nhận đúng một đối số: `{n}(giá_trị)`"),
            ));
            for a in args {
                self.expr(&a.value);
            }
            return Ty::Err;
        }
        let a = &args[0].value;
        let t = self.expr(a);
        self.arg_mode(a, ParamMode::Owned, &t);
        self.exclusivity(&[(a, ParamMode::Owned, t.clone())]);
        if self.var_of(a).is_some_and(|v| self.ref_bound.contains(&v)) {
            self.err(
                Diag::error(
                    a.span,
                    format!("`{tn}` không chứa được tham chiếu (kết quả `-> ref`)"),
                )
                .help("copy giá trị ra trước khi bỏ vào ô chia sẻ"),
            );
        }
        self.rcs.push((t.clone(), a.span));
        self.t.res.insert(e.id, Res::Call(CallRes::RcNew));
        Ty::Rc(Box::new(t), atomic)
    }

    /// The pointee `U` written as `[U]` in `null_ptr[U]()` / `p.cast[U]()`.
    fn ptr_targ(&mut self, x: &Expr, example: &str) -> Ty {
        match expr_to_type(x) {
            // resolve as `ptr[X]` so an opaque C struct is accepted
            Some(te) => {
                let pt = TypeExpr::Named {
                    path: vec!["ptr".into()],
                    args: vec![te],
                    span: x.span,
                };
                match self
                    .g
                    .resolve_ty(&pt, self.module, &self.gen_names, &mut self.diags)
                    .subst(&self.targs)
                {
                    Ty::Ptr(t) => *t,
                    _ => Ty::Err,
                }
            }
            None => {
                self.err(
                    Diag::error(x.span, "cần tên kiểu trong `[...]`")
                        .help(format!("ví dụ: `{example}`")),
                );
                Ty::Err
            }
        }
    }

    /// `p.cast[U]()`: reinterpret a `ptr[T]` as `ptr[U]` (unsafe).
    fn ptr_cast(&mut self, e: &'g Expr, recv: &'g Expr, targ: &'g Expr, args: &'g [Arg]) -> Ty {
        let rt = self.expr(recv);
        let u = self.ptr_targ(targ, "p.cast[u8]()");
        for a in args {
            self.expr(&a.value);
        }
        if !args.is_empty() {
            self.err(Diag::error(e.span, "`.cast[U]()` không nhận đối số"));
        }
        let rs = self.inf.shallow(&rt);
        if !matches!(rs, Ty::Ptr(_) | Ty::Err) {
            let m = format!(
                "`.cast[U]()` chỉ dùng cho con trỏ, nhận `{}`",
                self.name(&rs)
            );
            self.err(Diag::error(e.span, m));
            return Ty::Err;
        }
        self.need_unsafe(
            e.span,
            "thao tác `cast` trên con trỏ phải nằm trong khối `unsafe:`".into(),
            "bọc thao tác trong `unsafe:` bên trong một hàm `@safe`".into(),
        );
        let t = Ty::Ptr(Box::new(u));
        self.t
            .res
            .insert(e.id, Res::Call(CallRes::Builtin(BM::Cast(t.clone()))));
        t
    }

    /// Ownership effects of passing `a` (already type-checked, type `t`) to a parameter.
    fn arg_mode(&mut self, a: &Expr, mode: ParamMode, t: &Ty) {
        match mode {
            ParamMode::Borrow => {}
            ParamMode::Inout => self.check_mut_place(a, MutWhy::Inout),
            ParamMode::Owned => {
                if let Some(v) = self.var_of(a) {
                    let k = self.t.vars[v].kind;
                    if matches!(k, VKind::Local | VKind::Param(ParamMode::Owned))
                        && !self.is_copy(t)
                        && !self.captured(v)
                    // a capture is cloned, never moved out
                    {
                        self.t.moves.insert(a.id);
                        self.do_move(v, a.span);
                    }
                }
            }
        }
    }

    fn call_fn(
        &mut self,
        e: &'g Expr,
        f: FnId,
        recv: Option<&'g Expr>,
        args: &'g [Arg],
        callee_span: Span,
    ) -> Ty {
        let fd = &self.g.fns[f];
        let targs: Vec<Ty> = fd
            .generics
            .iter()
            .map(|_| self.inf.fresh(VarKind::Any))
            .collect();
        self.apply_explicit(&targs, &fd.name.clone());
        let skip = recv.is_some() as usize;
        let names: Vec<String> = fd.params[skip..].iter().map(|p| p.name.clone()).collect();
        let what = if recv.is_some() {
            fd.ir_name.clone()
        } else {
            fd.name.clone()
        };
        // `@c_varargs`: positional arguments past the fixed parameters
        let varargs = fd.c_varargs && args.iter().all(|a| a.name.is_none());
        let fixed = if varargs {
            args.len().min(names.len())
        } else {
            args.len()
        };
        let defs: Vec<Span> = fd.params[skip..].iter().map(|p| p.span).collect();
        let order = self.map_args(e.span, &what, "tham số", &names, &defs, &args[..fixed]);
        let mut excl: Vec<(&'g Expr, ParamMode, Ty)> = vec![];
        if let Some(r) = recv {
            let p = &fd.params[0];
            let rt = self.t.expr_ty[&r.id].clone();
            // binds the implicit generics of `impl Stack[T]:`
            self.unify_at(r.span, &p.ty.subst(&targs), &rt);
            self.arg_mode(r, p.mode, &rt);
            excl.push((r, p.mode, rt));
        }
        // lambdas last, so their parameter types can come from the other arguments
        let is_lam = |i: &usize| matches!(args[*i].value.kind, ExprKind::Lambda { .. });
        let seq = (0..args.len())
            .filter(|i| !is_lam(i))
            .chain((0..args.len()).filter(is_lam));
        for i in seq {
            let a = &args[i];
            match order.iter().position(|o| *o == Some(i)) {
                Some(k) => {
                    let p = &fd.params[k + skip];
                    let pt = p.ty.subst(&targs);
                    let t = if matches!(pt, Ty::Fn(..)) && fd.c_abi {
                        self.c_callback(&a.value, &pt)
                    } else if matches!(pt, Ty::Fn(..)) {
                        self.fn_arg(&a.value, &pt)
                    } else {
                        // a `task.Group` may flow down into a child task (the group awaits it)
                        self.allow = matches!(pt, Ty::Group).then_some(a.value.id);
                        let t = self.expr_want(&a.value, &pt);
                        self.allow = None;
                        t
                    };
                    // a C callback parameter `fn(..)` also takes a ready `cfn(..)` value of the same signature
                    let want = match (&pt, self.inf.shallow(&t)) {
                        (Ty::Fn(ps, r), Ty::CFn(..)) => Ty::CFn(ps.clone(), r.clone()),
                        (_, given) if fd.takes_pointer_for(p, &given) => given,
                        _ => pt.clone(),
                    };
                    let mode = if want == pt {
                        p.mode
                    } else {
                        ParamMode::Borrow
                    };
                    self.unify_at(a.value.span, &want, &t);
                    self.arg_mode(&a.value, mode, &t);
                    excl.push((&a.value, mode, t));
                }
                None if varargs => {
                    let t = self.expr(&a.value);
                    let ok = match self.inf.shallow(&t) {
                        Ty::Var(v) => self.inf.kind(v) != VarKind::Any,
                        t => matches!(
                            t,
                            Ty::Int(_) | Ty::Float(_) | Ty::Bool | Ty::Ptr(_) | Ty::Str | Ty::Err
                        ),
                    };
                    if !ok {
                        self.err(Diag::error(
                            a.value.span,
                            "đối số varargs của hàm C phải là số, bool, ptr hoặc str",
                        ));
                    }
                    excl.push((&a.value, ParamMode::Borrow, t));
                }
                None => {
                    self.expr(&a.value);
                }
            }
        }
        self.exclusivity(&excl);
        if fd.is_std_private() && self.g.modules[self.module].user {
            self.err(
                Diag::error(
                    e.span,
                    format!(
                        "`{}` là hàm nội bộ của module std `{}`, không gọi trực tiếp từ mã người dùng được",
                        fd.name, self.g.modules[fd.module].name
                    ),
                )
                .help("dùng API công khai của module (xem `dg doc`): hàm nội bộ không kiểm tra đối số như hàm bọc an toàn"),
            );
        }
        if fd.c_abi {
            self.need_unsafe(
                e.span,
                format!("gọi hàm C `{}` phải nằm trong khối `unsafe:`", fd.name),
                "bọc lời gọi trong `unsafe:` bên trong một hàm `@safe`".into(),
            );
        } else if fd.is_unsafe
            && self.g.modules[fd.module]
                .c_header
                .as_deref()
                .is_some_and(|h| h.ends_with(crate::CPP_BINDING))
        {
            self.need_unsafe(
                e.span,
                format!("gọi hàm C++ `{}` phải nằm trong khối `unsafe:`", fd.name),
                "bọc lời gọi trong `unsafe:` bên trong một hàm `@safe`".into(),
            );
        } else if fd.is_unsafe {
            let n = &fd.name;
            self.need_unsafe(
                e.span,
                format!(
                    "hàm `{n}` dùng `unsafe:` mà không có `@safe` nên chỉ gọi được trong `unsafe:`"
                ),
                format!("thêm `@safe` trước `fn {n}` nếu hàm đã tự kiểm tra mọi điều kiện an toàn"),
            );
        }
        self.starts_task(e, &fd.decl);
        // generic instances and C functions are lowered only when called
        if !fd.generics.is_empty() || fd.c_abi {
            self.calls.push((f, targs.clone(), e.span));
        }
        let order = order.into_iter().map(|o| o.unwrap_or(usize::MAX)).collect();
        self.t.res.insert(
            e.id,
            Res::Call(CallRes::Fn {
                f,
                targs: targs.clone(),
                order,
                method: recv.is_some(),
            }),
        );
        self.record_hover(
            callee_span,
            PendingHoverKind::Function {
                f,
                targs: targs.clone(),
            },
        );
        // str/list methods written in Dungeon are named `__str_m` in the prelude, written `.m` at the call
        let written = fd
            .name
            .strip_prefix("__str_")
            .or_else(|| fd.name.strip_prefix("__list_"));
        self.g.note_ref(
            callee_span,
            written.filter(|_| recv.is_some()).unwrap_or(&fd.name),
            fd.decl.span,
            false,
            None,
        );
        fd.ret.subst(&targs)
    }

    /// Argument for a `fn(..)` parameter of a C function: the name of a top-level user fn with
    /// exactly that signature, borrow-mode params and C-ABI types (lowered to `CFnPtr`).
    fn c_callback(&mut self, a: &'g Expr, want: &Ty) -> Ty {
        let want = self.inf.zonk(want);
        let (Ty::Fn(ps, r) | Ty::CFn(ps, r)) = &want else {
            unreachable!()
        };
        let c_ok = |t: &Ty| match t {
            Ty::Adt(a, _) => self.g.adts[*a].c_name.is_some() && !self.g.adts[*a].opaque,
            t => matches!(
                t,
                Ty::Int(_) | Ty::Float(_) | Ty::Bool | Ty::Ptr(_) | Ty::CFn(..)
            ),
        };
        let f = match &a.kind {
            ExprKind::Name(_) => match self.resolve_path(a) {
                Some(P::Fn(f)) => Some(f),
                _ => None,
            },
            _ => None,
        };
        let good = f.filter(|&f| {
            let fd = &self.g.fns[f];
            self.g.modules[fd.module].user
                && fd.generics.is_empty()
                && fd.decl.body.is_some()
                && fd.params.len() == ps.len()
                && fd
                    .params
                    .iter()
                    .zip(ps)
                    .all(|(p, w)| p.mode == ParamMode::Borrow && p.ty == *w && c_ok(w))
                && fd.ret == **r
                && (c_ok(r) || **r == Ty::Unit)
        });
        self.spans.insert(a.id, a.span);
        match good {
            Some(f) => {
                self.t.res.insert(a.id, Res::CFnPtr(f));
                self.t.expr_ty.insert(a.id, want.clone());
                want
            }
            // not a function name: a value that already is a C function pointer (a local, a field read from a C
            // struct, a call result) of the same type is a valid callback too
            None if !matches!(&a.kind, ExprKind::Lambda { .. })
                && !matches!(&a.kind, ExprKind::Name(n) if self.lookup_var(n).is_none()) =>
            {
                let cty = Ty::CFn(ps.clone(), r.clone());
                let t = self.expr(a);
                if self.inf.unify(&cty, &t) {
                    // the argument keeps its own `cfn` type; the call site compares it with the parameter
                    return cty;
                }
                let m = format!(
                    "callback C phải là tên một hàm top-level có kiểu `{}`",
                    self.name(&want)
                );
                self.err(Diag::error(a.span, m).help(format!(
                    "hoặc một giá trị kiểu `{}` (con trỏ hàm C lấy từ C)",
                    self.name(&cty)
                )));
                Ty::Err
            }
            None => {
                let m = format!(
                    "callback C phải là tên một hàm top-level có kiểu `{}`",
                    self.name(&want)
                );
                self.err(Diag::error(a.span, m));
                self.t.expr_ty.insert(a.id, Ty::Err);
                Ty::Err
            }
        }
    }

    /// Unify fresh type arguments with explicit `[T, ...]` ones, if the call had them.
    fn apply_explicit(&mut self, targs: &[Ty], what: &str) {
        let Some((tys, sp)) = self.explicit.take() else {
            return;
        };
        if tys.len() != targs.len() {
            self.err(Diag::error(
                sp,
                format!(
                    "`{what}` có {} tham số kiểu, nhận {}",
                    targs.len(),
                    tys.len()
                ),
            ));
            return;
        }
        for (a, b) in targs.iter().zip(&tys) {
            self.inf.unify(a, b);
        }
    }

    fn check_printable(&mut self, span: Span, t: &Ty) {
        if self.inf.shallow(t) == Ty::Unit {
            self.err(Diag::error(span, "không in được giá trị kiểu `()`"));
        }
        self.check_thread_print(span, t);
    }

    /// `thread.Sender/Receiver/JoinHandle/Scope` have no printable value (checked in `finalize`).
    fn check_thread_print(&mut self, span: Span, t: &Ty) {
        self.prints.push((t.clone(), span));
    }

    /// Bounds `(trait, args)` that `ty` has because it instantiates a generic of the fn being
    /// checked whose bounds declare method `m` (the instance forgot which generic it came from).
    fn bound_hint(&self, ty: &Ty, m: &str) -> Vec<(TraitId, Vec<Ty>)> {
        let mut v = vec![];
        for (j, (_, bs)) in self.g.fns[self.f].generics.iter().enumerate() {
            if self.targs.get(j) != Some(ty) {
                continue;
            }
            for b in bs {
                if let Bound::Trait(t, ta) = b {
                    if self.g.traits[*t].methods.iter().any(|md| md.name == m) {
                        v.push((*t, ta.iter().map(|x| x.subst(&self.targs)).collect()));
                    }
                }
            }
        }
        v
    }

    /// Could `args` (types already inferred, `None` = a lambda) be passed to parameters `ps`?
    /// Tried on a copy of the inference state, so nothing is bound.
    fn args_fit(&self, ps: &[Ty], n_gen: usize, args: &[Arg], tys: &[Option<Ty>]) -> bool {
        if ps.len() != args.len() {
            return false;
        }
        let mut trial = self.inf.clone();
        let fresh: Vec<Ty> = (0..n_gen).map(|_| trial.fresh(VarKind::Any)).collect();
        for (k, (p, t)) in ps.iter().zip(tys).enumerate() {
            let Some(t) = t else { continue };
            if args[k].name.is_none() && !trial.unify(&p.subst(&fresh), t) {
                return false;
            }
        }
        true
    }

    /// Evaluate the arguments once, without an expected type (to choose between overloads);
    /// `expr` returns these types again when the chosen call is checked.
    fn pre_eval(&mut self, args: &'g [Arg]) -> Vec<Option<Ty>> {
        let mut tys = vec![];
        for a in args {
            if matches!(a.value.kind, ExprKind::Lambda { .. }) {
                tys.push(None);
                continue;
            }
            let t = match self.pre.get(&a.value.id) {
                Some(t) => t.clone(),
                None => {
                    let t = self.expr(&a.value);
                    self.pre.insert(a.value.id, t.clone());
                    t
                }
            };
            tys.push(Some(t));
        }
        tys
    }

    fn trait_shown(&self, tr: TraitId, targs: &[Ty]) -> String {
        let n = self.g.traits[tr].name.clone();
        if targs.is_empty() {
            return n;
        }
        let a: Vec<String> = targs.iter().map(|t| self.name(t)).collect();
        format!("{n}[{}]", a.join(", "))
    }

    /// The fn behind `x.m(..)` / `A.m(..)` on ADT `a`: a plain method, or one of the overloads
    /// from `impl Trait[Args] for A` chosen by the bounds of the generics `rty` instantiates,
    /// then by the argument types. `Err(())`: already reported.
    fn find_method(
        &mut self,
        e: &'g Expr,
        a: AdtId,
        rty: &Ty,
        m: &str,
        has_recv: bool,
        args: &'g [Arg],
    ) -> Result<Option<FnId>, ()> {
        let g = self.g;
        if let Some(&f) = g.adts[a].methods.get(m) {
            return Ok(Some(f));
        }
        let Some(cands) = g.adts[a].gmethods.get(m) else {
            return Ok(None);
        };
        let aargs: &[Ty] = match rty {
            Ty::Adt(_, x) => x,
            _ => &[],
        };
        // `impl Tr for W[int]` applies only to receivers whose arguments fit its pattern
        let mut keep: Vec<usize> = (0..cands.len())
            .filter(|&i| {
                let p = &cands[i].3;
                p.is_empty() || aargs.is_empty() || {
                    let mut trial = self.inf.clone();
                    p.len() == aargs.len() && p.iter().zip(aargs).all(|(x, y)| trial.unify(x, y))
                }
            })
            .collect();
        let hint = self.bound_hint(rty, m);
        if !hint.is_empty() {
            let k: Vec<usize> = keep
                .iter()
                .copied()
                .filter(|&i| {
                    hint.iter().any(|(t, ta)| {
                        *t == cands[i].0
                            && *ta
                                == cands[i]
                                    .1
                                    .iter()
                                    .map(|x| x.subst(aargs))
                                    .collect::<Vec<_>>()
                    })
                })
                .collect();
            if !k.is_empty() {
                keep = k;
            }
        }
        let skip = has_recv as usize;
        if keep.len() > 1 {
            let tys = self.pre_eval(args);
            let k: Vec<usize> = keep
                .iter()
                .copied()
                .filter(|&i| {
                    let fd = &g.fns[cands[i].2];
                    let ps: Vec<Ty> = fd.params[skip..].iter().map(|p| p.ty.clone()).collect();
                    self.args_fit(&ps, fd.generics.len(), args, &tys)
                })
                .collect();
            keep = k;
        }
        let shown = |s: &Self, i: usize| s.trait_shown(cands[i].0, &cands[i].1);
        match keep.len() {
            1 => Ok(Some(cands[keep[0]].2)),
            0 => {
                let d = g.adts[a].display.clone();
                let all: Vec<String> = (0..cands.len()).map(|i| shown(self, i)).collect();
                self.err(
                    Diag::error(
                        e.span,
                        format!("không có `impl` nào của `{d}` cho `{m}` nhận các đối số này"),
                    )
                    .help(format!("`{d}` có: {}", all.join(", "))),
                );
                Err(())
            }
            _ => {
                let d = g.adts[a].display.clone();
                let all: Vec<String> = keep.iter().map(|&i| shown(self, i)).collect();
                self.err(
                    Diag::error(
                        e.span,
                        format!("lời gọi `{m}` trên `{d}` mơ hồ giữa {}", all.join(", ")),
                    )
                    .help("ghi kiểu đối số rõ hơn, hoặc gọi qua hàm generic có bound cụ thể"),
                );
                Err(())
            }
        }
    }

    /// `A.m(..)`: a method of `A` without `self`.
    fn assoc_call(
        &mut self,
        e: &'g Expr,
        a: AdtId,
        rty: &Ty,
        m: &str,
        args: &'g [Arg],
        span: Span,
    ) -> Ty {
        let d = self.g.adts[a].display.clone();
        match self.find_method(e, a, rty, m, false, args) {
            Ok(Some(f))
                if self.g.fns[f]
                    .params
                    .first()
                    .is_some_and(|p| p.name == "self") =>
            {
                self.err(
                    Diag::error(
                        span,
                        format!("`{d}.{m}` có `self`, không gọi như hàm của kiểu được"),
                    )
                    .help(format!("gọi trên giá trị: `x.{m}(...)`")),
                );
            }
            Ok(Some(f)) => return self.call_fn(e, f, None, args, span),
            Ok(None) => self.err(Diag::error(span, format!("kiểu `{d}` không có hàm `{m}`"))),
            Err(()) => {}
        }
        for a in args {
            self.expr(&a.value);
        }
        Ty::Err
    }

    /// `U.m(..)` where `U` is a generic parameter of the fn being checked.
    fn generic_static_call(
        &mut self,
        e: &'g Expr,
        j: usize,
        m: &str,
        args: &'g [Arg],
        span: Span,
    ) -> Ty {
        let t = self.targs.get(j).cloned().unwrap_or(Ty::Err);
        match &t {
            Ty::Param(i) => self.bound_method_call(e, None, *i, m, args),
            Ty::Adt(a, _) => self.assoc_call(e, *a, &t, m, args, span),
            Ty::Err => {
                for a in args {
                    self.expr(&a.value);
                }
                Ty::Err
            }
            _ => {
                let tn = self.name(&t);
                self.err(Diag::error(span, format!("kiểu `{tn}` không có hàm `{m}`")));
                for a in args {
                    self.expr(&a.value);
                }
                Ty::Err
            }
        }
    }

    /// Call `m` on a value (`recv`) or through the type (`U.m(..)`) of generic type `T`: only
    /// methods of the traits in T's bounds, typed from the trait's signature.
    fn bound_method_call(
        &mut self,
        e: &'g Expr,
        recv: Option<&'g Expr>,
        i: u32,
        m: &str,
        args: &'g [Arg],
    ) -> Ty {
        let g = self.g;
        let gn = self.gen_names.get(i as usize).cloned().unwrap_or_default();
        let bounds = g.fns[self.f]
            .generics
            .get(i as usize)
            .map(|(_, b)| b.clone())
            .unwrap_or_default();
        let mut cands: Vec<(TraitId, Vec<Ty>, usize)> = vec![];
        for b in &bounds {
            let Bound::Trait(tr, ta) = b else { continue };
            if let Some(k) = g.traits[*tr].methods.iter().position(|md| md.name == m) {
                cands.push((*tr, ta.clone(), k));
            }
        }
        if cands.is_empty() {
            let what = if recv.is_some() { "method" } else { "hàm" };
            let mut d = Diag::error(
                e.span,
                format!(
                    "kiểu `{gn}` không có {what} `{m}`: không bound nào của `{gn}` khai báo nó"
                ),
            );
            match g
                .traits
                .iter()
                .find(|t| t.methods.iter().any(|md| md.name == m))
            {
                Some(t) => d = d.help(format!("thêm bound `{gn}: {}`", t.name)),
                None => {
                    d = d.help(format!(
                        "khai báo trait có method `{m}` rồi thêm bound cho `{gn}`"
                    ))
                }
            }
            self.err(d);
            for a in args {
                self.expr(&a.value);
            }
            return Ty::Err;
        }
        let has_self = |md: &FnDecl| md.params.first().is_some_and(|p| p.name == "self");
        let want_self = recv.is_some();
        cands.retain(|(tr, _, k)| has_self(&g.traits[*tr].methods[*k]) == want_self);
        if cands.is_empty() {
            let msg = if want_self {
                format!("`{m}` là hàm không có `self`, gọi như `{gn}.{m}(...)`")
            } else {
                format!("`{m}` có `self`, gọi trên giá trị: `x.{m}(...)`")
            };
            self.err(Diag::error(e.span, msg));
            for a in args {
                self.expr(&a.value);
            }
            return Ty::Err;
        }
        let skip = want_self as usize;
        // parameter types and result of each candidate, `Self` = this generic parameter
        let mut sigs: Vec<(Vec<(ParamMode, Ty)>, Ty)> = vec![];
        for (tr, ta, k) in &cands {
            sigs.push(self.bound_sig(i, *tr, ta, *k, skip));
        }
        let mut pick = 0;
        if cands.len() > 1 {
            let tys = self.pre_eval(args);
            let fit: Vec<usize> = (0..cands.len())
                .filter(|&c| {
                    let ps: Vec<Ty> = sigs[c].0.iter().map(|p| p.1.clone()).collect();
                    self.args_fit(&ps, 0, args, &tys)
                })
                .collect();
            if fit.len() != 1 {
                let all: Vec<String> = (if fit.is_empty() {
                    (0..cands.len()).collect()
                } else {
                    fit
                })
                .iter()
                .map(|&c| self.trait_shown(cands[c].0, &cands[c].1))
                .collect();
                self.err(
                    Diag::error(
                        e.span,
                        format!(
                            "lời gọi `{m}` trên `{gn}` mơ hồ hoặc không khớp giữa {}",
                            all.join(", ")
                        ),
                    )
                    .help(
                        "các bound của cùng một generic có cùng tên method phải khác kiểu đối số",
                    ),
                );
                return Ty::Err;
            }
            pick = fit[0];
        }
        let (ps, ret) = sigs.swap_remove(pick);
        let (tr, _, k) = cands.swap_remove(pick);
        let md = &g.traits[tr].methods[k];
        self.starts_task(e, md);
        if let ExprKind::Call { callee, .. } = &e.kind {
            let at = match &callee.kind {
                ExprKind::Index(f, _) => f.span,
                _ => callee.span,
            };
            g.note_ref(at, m, md.span, false, None);
        }
        if let Some(recv) = recv {
            let mode = md
                .params
                .first()
                .map(|p| passing_mode(md, p))
                .unwrap_or(ParamMode::Borrow);
            let rt = self.t.expr_ty[&recv.id].clone();
            match mode {
                ParamMode::Inout => self.check_mut_place(recv, MutWhy::Method),
                _ => self.arg_mode(recv, mode, &rt),
            }
        }
        if ps.len() != args.len() {
            self.err(Diag::error(
                e.span,
                format!("`.{m}()` cần {} đối số, nhận {}", ps.len(), args.len()),
            ));
        }
        for (k, a) in args.iter().enumerate() {
            match ps.get(k) {
                Some((pm, pt)) => {
                    let t = if matches!(pt, Ty::Fn(..)) {
                        self.fn_arg(&a.value, pt)
                    } else {
                        self.expr_want(&a.value, pt)
                    };
                    self.unify_at(a.value.span, pt, &t);
                    self.arg_mode(&a.value, *pm, &t);
                }
                None => {
                    self.expr(&a.value);
                }
            }
        }
        ret
    }

    fn bound_sig(
        &mut self,
        i: u32,
        tr: TraitId,
        ta: &[Ty],
        k: usize,
        skip: usize,
    ) -> (Vec<(ParamMode, Ty)>, Ty) {
        let g = self.g;
        let md = &g.traits[tr].methods[k];
        let tmod = g.traits[tr].module;
        let tg = &g.traits[tr].generics;
        let mut sub = ta.to_vec();
        sub.push(Ty::Param(i));
        *g.self_ty.borrow_mut() = Some(Ty::Param(tg.len() as u32));
        let mut ps = vec![];
        for p in md.params.iter().skip(skip) {
            let ty = match &p.ty {
                Some(t) => g
                    .resolve_param_ty(t, tmod, tg, &mut self.diags, p.mode)
                    .subst(&sub),
                None => Ty::Err,
            };
            ps.push((passing_mode(md, p), ty));
        }
        let ret = match &md.ret {
            Some(t) => g.resolve_ty(t, tmod, tg, &mut self.diags).subst(&sub),
            None => Ty::Unit,
        };
        *g.self_ty.borrow_mut() = None;
        let ret = call_result(md, ret);
        (ps, ret)
    }

    fn bound_members(&mut self, i: u32) -> Vec<PendingMember> {
        let g = self.g;
        let Some((_, bounds)) = g.fns[self.f].generics.get(i as usize) else {
            return vec![];
        };
        let mut out = vec![];
        for b in bounds {
            let Bound::Trait(tr, ta) = b else { continue };
            for (k, md) in g.traits[*tr].methods.iter().enumerate() {
                if md.params.first().is_none_or(|p| p.name != "self") {
                    continue;
                }
                let (ps, ret) = self.bound_sig(i, *tr, ta, k, 1);
                let ps = md.params[1..]
                    .iter()
                    .zip(&ps)
                    .map(|(p, (mode, t))| {
                        format!("{}: {}{}", p.name, param_mode_text(*mode), self.name(t))
                    })
                    .collect::<Vec<_>>()
                    .join(", ");
                let ret = match ret {
                    Ty::Unit => String::new(),
                    t => format!(" -> {}", self.name(&t)),
                };
                let text = format!("{}.{}({ps}){ret}", g.traits[*tr].name, md.name);
                out.push(Self::pending_text(&md.name, "method", text));
            }
        }
        out
    }

    fn exclusivity(&mut self, args: &[(&'g Expr, ParamMode, Ty)]) {
        let info: Vec<(Vec<VarId>, Vec<VarId>)> = args
            .iter()
            .map(|(a, mode, t)| {
                let mut inout = borrowck::nested_changes(self, a);
                if *mode == ParamMode::Inout {
                    inout.extend(self.place_root(a));
                }
                // a lambda argument borrows (reads) every variable it captures
                let borrowed: Vec<VarId> = match self.t.lambdas.get(&a.id) {
                    Some(l) => l.captures.iter().map(|c| c.0).collect(),
                    None if *mode == ParamMode::Borrow && !self.is_copy(t) => {
                        self.ref_root(a).into_iter().collect()
                    }
                    None => vec![],
                };
                (inout, borrowed)
            })
            .collect();
        for i in 0..args.len() {
            for j in 0..args.len() {
                if i == j {
                    continue;
                }
                for r in &info[i].0 {
                    let clash = info[j].0.contains(r) && j > i || info[j].1.contains(r);
                    if clash {
                        let n = self.t.vars[*r].name.clone();
                        self.err(
                            Diag::error(args[j].0.span, format!("`{n}` đang được mượn sửa (`inout`) hoặc bị move ở một đối số khác của cùng lời gọi"))
                                .note(args[i].0.span, "sửa hoặc move ở đây")
                                .help(format!("tách thành hai câu lệnh, hoặc truyền bản sao (`let {n}2 = {n}`)")),
                        );
                    }
                }
            }
        }
    }

    fn struct_ctor(&mut self, e: &'g Expr, a: AdtId, args: &'g [Arg], callee_span: Span) -> Ty {
        let ad = &self.g.adts[a];
        if ad.c_partial || ad.opaque {
            let zero = format!("{}_zero", ad.name);
            let dropped = self.g.dropped_c_fields(a);
            let why = match self.g.c_limit(a) {
                Some((why, _)) => why.clone(),
                None if ad.opaque => "kiểu opaque, chỉ dùng qua `ptr[...]`".to_string(),
                None if dropped.is_empty() => {
                    "binding bỏ bớt field C không ánh xạ được (`@c_partial`)".to_string()
                }
                None => format!("binding bỏ bớt field C: {dropped}"),
            };
            self.err(
                Diag::error(
                    e.span,
                    format!("struct C `{}` không tạo được từ Dungeon", ad.display),
                )
                .note(ad.span, why)
                .help(match self.g.modules[ad.module].scope.contains_key(&zero) {
                    true => format!("bắt đầu từ `{zero}()` rồi ghi từng field qua hàm, hoặc lấy giá trị từ hàm C trả về nó"),
                    false => "lấy giá trị từ hàm C trả về nó".to_string(),
                }),
            );
            for a2 in args {
                self.expr(&a2.value);
            }
            return Ty::Err;
        }
        if ad.c_union {
            let ty = Ty::Adt(a, vec![]);
            let field = match args {
                [Arg { name: Some(n), .. }] => ad.fields.iter().position(|(f, _)| f == n),
                _ => None,
            };
            let Some(k) = field else {
                let m = match args {
                    [Arg { name: Some(n), .. }] => {
                        format!("union C `{}` không có field `{n}`", ad.display)
                    }
                    _ => format!("union C `{}` được tạo bằng đúng một field", ad.display),
                };
                self.err(Diag::error(e.span, m));
                for a2 in args {
                    self.expr(&a2.value);
                }
                return Ty::Err;
            };
            let ft = ad.fields[k].1.clone();
            self.expect(&args[0].value, &ft);
            let res = CallRes::Union {
                ty: ty.clone(),
                field: k,
            };
            self.t.res.insert(e.id, Res::Call(res));
            self.record_hover(callee_span, PendingHoverKind::Struct(ty.clone()));
            return ty;
        }
        let targs: Vec<Ty> = ad
            .generics
            .iter()
            .map(|_| self.inf.fresh(VarKind::Any))
            .collect();
        self.apply_explicit(&targs, &ad.display.clone());
        let names: Vec<String> = ad.fields.iter().map(|(n, _)| n.clone()).collect();
        let order = self.map_args(e.span, &ad.display, "field", &names, &ad.item_spans, args);
        for (i, a2) in args.iter().enumerate() {
            match order.iter().position(|o| *o == Some(i)) {
                Some(k) => {
                    let ft = ad.fields[k].1.subst(&targs);
                    self.expect(&a2.value, &ft);
                }
                None => {
                    self.expr(&a2.value);
                }
            }
        }
        for (k, o) in order.iter().enumerate() {
            let (true, Some(i)) = (ad.ref_fields.get(k) == Some(&true), o) else {
                continue;
            };
            let arg = &args[*i].value;
            let from_call = self.ref_call_src(arg).and_then(|s| self.ref_root(s));
            if from_call.is_none() && !(self.is_ref_field(arg) && self.place_root(arg).is_some()) {
                self.err(
                    Diag::error(
                        arg.span,
                        format!("field `{}` kiểu `ref` chỉ nhận kết quả của hàm `-> ref T` gọi trên một biến", ad.fields[k].0),
                    )
                    .help("ví dụ `View(item=first(xs))` với `fn first(xs: list[int]) -> ref int`, hoặc field `ref` của view khác (`View(item=v.item)`)"),
                );
            }
        }
        let ty = Ty::Adt(a, targs);
        self.g.note_ref(callee_span, &ad.name, ad.span, false, None);
        self.record_hover(callee_span, PendingHoverKind::Struct(ty.clone()));
        let order = order.into_iter().map(|o| o.unwrap_or(usize::MAX)).collect();
        self.t.res.insert(
            e.id,
            Res::Call(CallRes::Struct {
                ty: ty.clone(),
                order,
            }),
        );
        ty
    }

    fn variant_ctor(
        &mut self,
        e: &'g Expr,
        a: AdtId,
        k: usize,
        args: &'g [Arg],
        callee_span: Span,
    ) -> Ty {
        let ad = &self.g.adts[a];
        let targs: Vec<Ty> = ad
            .generics
            .iter()
            .map(|_| self.inf.fresh(VarKind::Any))
            .collect();
        let ftys = self.g.variant_tys(a, k, &targs);
        let vn = &ad.variants[k].0;
        if ftys.len() != args.len() {
            let m = if ftys.is_empty() {
                format!("variant `{vn}` không có dữ liệu")
            } else {
                format!(
                    "variant `{vn}` cần {} đối số, nhận {}",
                    ftys.len(),
                    args.len()
                )
            };
            self.err(Diag::error(e.span, m).help(if ftys.is_empty() {
                format!("viết `{vn}` (không có ngoặc)")
            } else {
                format!("viết `{vn}({})`", vec!["..."; ftys.len()].join(", "))
            }));
        }
        for (i, a2) in args.iter().enumerate() {
            if a2.name.is_some() {
                self.err(Diag::error(a2.span, "variant không nhận đối số có tên"));
            }
            match ftys.get(i) {
                Some(t) => {
                    self.expect(&a2.value, t);
                }
                None => {
                    self.expr(&a2.value);
                }
            }
        }
        let ty = Ty::Adt(a, targs);
        self.note_variant(callee_span, a, k);
        self.record_hover(
            callee_span,
            PendingHoverKind::Variant {
                ty: ty.clone(),
                idx: k,
            },
        );
        self.t.res.insert(
            e.id,
            Res::Call(CallRes::Variant {
                ty: ty.clone(),
                idx: k,
            }),
        );
        ty
    }

    fn method_call(
        &mut self,
        e: &'g Expr,
        recv: &'g Expr,
        m: &str,
        args: &'g [Arg],
        callee_span: Span,
    ) -> Ty {
        use Builtin as B;
        if m == "spawn" {
            self.allow = Some(recv.id); // `s.spawn(..)`: the one use of a `thread.Scope`
        }
        let rt = self.expr(recv);
        self.allow = None;
        self.t.expr_ty.insert(e.id, Ty::Err); // overwritten by caller
        let rs = self.inf.shallow(&rt);
        if let Ty::Param(i) = rs {
            return self.bound_method_call(e, Some(recv), i, m, args);
        }
        if let Ty::Adt(a, _) = &rs {
            let found = self.find_method(e, *a, &rs, m, true, args);
            if found.is_err() {
                for a in args {
                    self.expr(&a.value);
                }
                return Ty::Err;
            }
            if let Ok(Some(f)) = found {
                let mode = self.g.fns[f]
                    .params
                    .first()
                    .filter(|p| p.name == "self")
                    .map(|p| p.mode);
                if mode.is_none() {
                    let d = self.g.adts[*a].display.clone();
                    self.err(Diag::error(
                        e.span,
                        format!("`{d}.{m}` không có `self`, không gọi như method được"),
                    ));
                    for a in args {
                        self.expr(&a.value);
                    }
                    return Ty::Err;
                }
                return self.call_fn(e, f, Some(recv), args, callee_span);
            }
        }
        // `s.cb(x)` where `cb` is a field of type `fn(..)`
        if let (Ty::Adt(a, targs), ExprKind::Call { callee, .. }) = (&rs, &e.kind) {
            let ad = &self.g.adts[*a];
            if let Some(i) = ad.fields.iter().position(|(f, _)| f == m) {
                if let Ty::Clo(ps, r, s) = ad.fields[i].1.subst(targs) {
                    self.t.res.insert(callee.id, Res::Field(i));
                    self.t
                        .expr_ty
                        .insert(callee.id, Ty::Clo(ps.clone(), r.clone(), s));
                    return self.call_clo_typed(e, &ps, *r, callee, args);
                }
                if let Ty::CFn(ps, r) = ad.fields[i].1.subst(targs) {
                    self.t.res.insert(callee.id, Res::Field(i));
                    self.t
                        .expr_ty
                        .insert(callee.id, Ty::CFn(ps.clone(), r.clone()));
                    return self.call_cfn(e, &ps, *r, args);
                }
            }
        }
        if rs == Ty::Err {
            for a in args {
                self.expr(&a.value);
            }
            return Ty::Err;
        }
        if let Ty::Var(v) = rs {
            if self.inf.kind(v) == VarKind::Any {
                self.err(
                    Diag::error(
                        recv.span,
                        format!("chưa biết kiểu của biểu thức để gọi `.{m}()`"),
                    )
                    .help("ghi kiểu khi khai báo biến"),
                );
                for a in args {
                    self.expr(&a.value);
                }
                return Ty::Err;
            }
        }
        // str/list methods written in Dungeon (std/prelude.dg: `__str_<m>`, `__list_<m>`)
        if self.builtin_sig(&rs, m).is_none() {
            let pre = match &rs {
                Ty::Str => "__str_",
                Ty::List(_) => "__list_",
                _ => "",
            };
            if let Some((ItemRef::Fn(f), _)) = self.g.modules[PRELUDE]
                .scope
                .get(&format!("{pre}{m}"))
                .filter(|_| !pre.is_empty())
            {
                return self.call_fn(e, *f, Some(recv), args, callee_span);
            }
        }
        let Some((bm, params, ret, mutates)) = self.builtin_sig(&rs, m) else {
            let tn = self.name(&rs);
            let reason = match &rs {
                Ty::Adt(a, _) => self.g.unusable_member(*a, m, e.span),
                _ => None,
            };
            if let Some(d) = reason {
                self.err(d);
                for a in args {
                    self.expr(&a.value);
                }
                return Ty::Err;
            }
            let mut d = Diag::error(e.span, format!("kiểu `{tn}` không có method `{m}`"));
            let mut cands: Vec<&str> = builtin_methods(&rs);
            let names: Vec<String> = match &rs {
                Ty::Adt(a, _) => self.g.adts[*a].methods.keys().cloned().collect(),
                _ => vec![],
            };
            cands.extend(names.iter().map(|s| s.as_str()));
            cands.sort_unstable();
            if let Some(s) = suggest(m, cands.iter().copied()) {
                d = d.help(format!("có phải ý bạn là `.{s}()`?"));
            } else if !cands.is_empty() {
                d = d.help(format!(
                    "các method có: {}",
                    cands
                        .iter()
                        .map(|c| format!("`{c}`"))
                        .collect::<Vec<_>>()
                        .join(", ")
                ));
            }
            self.err(d);
            for a in args {
                self.expr(&a.value);
            }
            return Ty::Err;
        };
        if let BM::Ir(B::PtrRead | B::PtrWrite | B::PtrOffset | B::PtrToStr | B::ListAsPtr) = bm {
            self.need_unsafe(
                e.span,
                format!("thao tác `{m}` trên con trỏ phải nằm trong khối `unsafe:`"),
                "bọc thao tác trong `unsafe:` bên trong một hàm `@safe`".into(),
            );
        }
        if let (Ty::Ptr(el), BM::Ir(B::PtrRead | B::PtrWrite | B::PtrOffset)) = (&rs, &bm) {
            if let Ty::Adt(a, _) = self.inf.shallow(el) {
                if self.g.adts[a].opaque {
                    let n = self.g.adts[a].display.clone();
                    self.err(
                        Diag::error(
                            e.span,
                            format!(
                                "không dùng được `.{m}()` trên `ptr[{n}]`: `{n}` là kiểu opaque"
                            ),
                        )
                        .help("chỉ truyền con trỏ này cho các hàm C"),
                    );
                }
            }
        }
        if let (Ty::List(el), BM::Ir(B::ListAsPtr)) = (&rs, &bm) {
            let el = self.inf.shallow(el);
            let ok = match &el {
                Ty::Adt(a, _) => self.g.adts[*a].c_name.is_some(),
                t => matches!(
                    t,
                    Ty::Int(_) | Ty::Float(_) | Ty::Bool | Ty::Ptr(_) | Ty::Var(_) | Ty::Err
                ),
            };
            if !ok {
                let n = self.name(&el);
                self.err(
                    Diag::error(
                        e.span,
                        format!(
                            "`.as_ptr()` cần list số, bool, `ptr` hoặc struct C, nhận `list[{n}]`"
                        ),
                    )
                    .help(
                        "dữ liệu Dungeon (str, list, struct thường) không đưa qua con trỏ C được",
                    ),
                );
            }
        }
        self.record_hover(
            callee_span,
            PendingHoverKind::BuiltinMethod {
                receiver: rs.clone(),
                method: m.to_string(),
                params: params.clone(),
                ret: ret.clone(),
            },
        );
        if args.len() != params.len() {
            self.err(Diag::error(
                e.span,
                format!("`.{m}()` cần {} đối số, nhận {}", params.len(), args.len()),
            ));
        }
        let mut excl: Vec<(&'g Expr, ParamMode, Ty)> = vec![(
            recv,
            if mutates {
                ParamMode::Inout
            } else {
                ParamMode::Borrow
            },
            rt.clone(),
        )];
        if mutates {
            self.check_mut_place(recv, MutWhy::Method);
        }
        for (i, a) in args.iter().enumerate() {
            if a.name.is_some() {
                self.err(Diag::error(
                    a.span,
                    "method có sẵn không nhận đối số có tên",
                ));
            }
            let t = match params.get(i) {
                Some(p) if matches!(bm, BM::RcUpdate) => {
                    if matches!(a.value.kind, ExprKind::Lambda { .. }) {
                        self.next_lambda_inout = true;
                        self.fn_arg(&a.value, p)
                    } else {
                        self.err(
                            Diag::error(a.span, "`update` nhận một lambda viết thẳng tại chỗ")
                                .help("viết `rc.update(fn(v: inout T): ...)`"),
                        );
                        self.expr(&a.value)
                    }
                }
                Some(p) if matches!(p, Ty::Fn(..)) => self.fn_arg(&a.value, p),
                Some(p) => self.expect(&a.value, p),
                None => self.expr(&a.value),
            };
            if let BM::Ir(B::ChannelSend | B::GroupSpawn | B::RcSet | B::RcReplace) = bm {
                self.arg_mode(&a.value, ParamMode::Owned, &t); // `tx.send(v)` moves a local `v`
            }
            let mode = if matches!(bm, BM::Ir(B::ListExtend)) {
                ParamMode::Borrow
            } else {
                ParamMode::Owned
            };
            excl.push((&a.value, mode, t));
        }
        self.exclusivity(&excl);
        if let (BM::Ir(B::ScopeSpawn), Some(a)) = (&bm, args.first()) {
            self.spawn_checks(e, recv, &a.value, &ret);
        }
        if let (BM::Ir(B::GroupSpawn), Some(a)) = (&bm, args.first()) {
            self.group_spawn_checks(&a.value, &ret);
        }
        self.t.res.insert(e.id, Res::Call(CallRes::Builtin(bm)));
        ret
    }

    /// (op, param types, result, mutates receiver)
    fn builtin_sig(&mut self, t: &Ty, m: &str) -> Option<(BM, Vec<Ty>, Ty, bool)> {
        use Builtin as B;
        let g = self.g;
        let opt = |t: Ty| Ty::Adt(g.option, vec![t]);
        let is_int = match t {
            Ty::Int(_) => true,
            Ty::Var(v) => self.inf.kind(*v) == VarKind::Int,
            _ => false,
        };
        let is_float = match t {
            Ty::Float(_) => true,
            Ty::Var(v) => self.inf.kind(*v) == VarKind::Float,
            _ => false,
        };
        let cast = |m: &str| -> Option<Ty> {
            Some(match m {
                "to_int" | "to_i64" => INT,
                "to_i8" => Ty::Int(IntTy::I8),
                "to_i16" => Ty::Int(IntTy::I16),
                "to_i32" => Ty::Int(IntTy::I32),
                "to_u8" => Ty::Int(IntTy::U8),
                "to_u16" => Ty::Int(IntTy::U16),
                "to_u32" => Ty::Int(IntTy::U32),
                "to_u64" => Ty::Int(IntTy::U64),
                "to_float" => FLOAT,
                "to_f32" => Ty::Float(dg_ir::FloatTy::F32),
                _ => return None,
            })
        };
        Some(match t {
            Ty::Str => match m {
                "len" => (BM::Ir(B::StrLen), vec![], INT, false),
                "at" => (BM::Ir(B::StrAt), vec![INT], Ty::Char, false),
                "slice" => (BM::Ir(B::StrSlice), vec![INT, INT], Ty::Str, false),
                "lines" => (
                    BM::Ir(B::StrLines),
                    vec![],
                    Ty::List(Box::new(Ty::Str)),
                    false,
                ),
                "split" => (
                    BM::Ir(B::StrSplit),
                    vec![Ty::Str],
                    Ty::List(Box::new(Ty::Str)),
                    false,
                ),
                "trim" => (BM::Ir(B::StrTrim), vec![], Ty::Str, false),
                "parse_int" => (BM::Ir(B::StrParseInt), vec![], opt(INT), false),
                "contains" => (BM::Ir(B::StrContains), vec![Ty::Str], Ty::Bool, false),
                "starts_with" => (BM::Ir(B::StrStartsWith), vec![Ty::Str], Ty::Bool, false),
                "ends_with" => (BM::Ir(B::StrEndsWith), vec![Ty::Str], Ty::Bool, false),
                "chars" => (
                    BM::Ir(B::StrChars),
                    vec![],
                    Ty::List(Box::new(Ty::Char)),
                    false,
                ),
                _ => return None,
            },
            Ty::Dict(k, v) => {
                let (k, v) = ((**k).clone(), (**v).clone());
                match m {
                    "len" => (BM::Ir(B::DictLen), vec![], INT, false),
                    "is_empty" => (BM::DictIsEmpty, vec![], Ty::Bool, false),
                    "get" => (BM::Ir(B::DictGet), vec![k], opt(v), false),
                    "contains" => (BM::Ir(B::DictContains), vec![k], Ty::Bool, false),
                    "insert" => (BM::Ir(B::DictInsert), vec![k, v], Ty::Unit, true),
                    "remove" => (BM::Ir(B::DictRemove), vec![k], opt(v), true),
                    "keys" => (BM::Ir(B::DictKeys), vec![], Ty::List(Box::new(k)), false),
                    "values" => (BM::Ir(B::DictValues), vec![], Ty::List(Box::new(v)), false),
                    "clear" => (BM::Ir(B::DictClear), vec![], Ty::Unit, true),
                    _ => return None,
                }
            }
            Ty::List(el) => {
                let el = (**el).clone();
                match m {
                    "len" => (BM::Ir(B::ListLen), vec![], INT, false),
                    "is_empty" => (BM::ListIsEmpty, vec![], Ty::Bool, false),
                    "at" => (BM::ListAt, vec![INT], el, false),
                    "push" => (BM::Ir(B::ListPush), vec![el], Ty::Unit, true),
                    "pop" => (BM::Ir(B::ListPop), vec![], opt(el), true),
                    "remove" => (BM::Ir(B::ListRemove), vec![INT], el, true),
                    "insert" => (BM::Ir(B::ListInsert), vec![INT, el], Ty::Unit, true),
                    "extend" => (
                        BM::Ir(B::ListExtend),
                        vec![Ty::List(Box::new(el))],
                        Ty::Unit,
                        true,
                    ),
                    "clear" => (BM::Ir(B::ListClear), vec![], Ty::Unit, true),
                    "as_ptr" => (BM::Ir(B::ListAsPtr), vec![], Ty::Ptr(Box::new(el)), false),
                    "split_half" => (
                        BM::ListSplitHalf,
                        vec![],
                        Ty::Tuple(vec![Ty::List(Box::new(el.clone())), Ty::List(Box::new(el))]),
                        false,
                    ),
                    "slice" => (
                        BM::Ir(B::ListSlice),
                        vec![INT, INT],
                        Ty::List(Box::new(el)),
                        false,
                    ),
                    _ => return None,
                }
            }
            Ty::Array(el, n) => match m {
                "len" => (BM::ArrayLen(*n), vec![], INT, false),
                "to_str" if self.inf.shallow(el) == Ty::Int(IntTy::U8) => {
                    (BM::Ir(B::ArrayToStr), vec![], Ty::Str, false)
                }
                _ => return None,
            },
            Ty::Scope if m == "spawn" => {
                let r = self.inf.fresh(VarKind::Any);
                (
                    BM::Ir(B::ScopeSpawn),
                    vec![Ty::Fn(vec![], Box::new(r.clone()))],
                    Ty::JoinHandle(Box::new(r)),
                    false,
                )
            }
            Ty::Group if m == "spawn" => {
                let r = self.inf.fresh(VarKind::Any);
                (
                    BM::Ir(B::GroupSpawn),
                    vec![Ty::Task(Box::new(r.clone()))],
                    Ty::Task(Box::new(r)),
                    false,
                )
            }
            Ty::JoinHandle(r) if m == "join" => (BM::Ir(B::JoinWait), vec![], (**r).clone(), false),
            Ty::Sender(t) if m == "send" => {
                (BM::Ir(B::ChannelSend), vec![(**t).clone()], Ty::Unit, false)
            }
            Ty::Rc(el, _) => {
                let el = (**el).clone();
                match m {
                    "get" => (BM::Ir(B::RcGet), vec![], el, false),
                    "set" => (BM::Ir(B::RcSet), vec![el], Ty::Unit, false),
                    "replace" => (BM::Ir(B::RcReplace), vec![el.clone()], el, false),
                    "update" => (
                        BM::RcUpdate,
                        vec![Ty::Fn(vec![el], Box::new(Ty::Unit))],
                        Ty::Unit,
                        false,
                    ),
                    "ptr_eq" => (BM::Ir(B::RcPtrEq), vec![t.clone()], Ty::Bool, false),
                    "downgrade" => (
                        BM::Ir(B::RcDowngrade),
                        vec![],
                        Ty::Weak(Box::new(t.clone())),
                        false,
                    ),
                    _ => return None,
                }
            }
            Ty::Weak(r) if m == "upgrade" => {
                (BM::Ir(B::RcUpgrade), vec![], opt((**r).clone()), false)
            }
            Ty::Receiver(t) => match m {
                "recv" => (BM::Ir(B::ChannelRecv), vec![], (**t).clone(), false),
                "next" => (BM::Ir(B::ChannelNext), vec![], opt((**t).clone()), false),
                "try_recv" => (BM::Ir(B::ChannelTryRecv), vec![], opt((**t).clone()), false),
                _ => return None,
            },
            Ty::CFn(..) if m == "is_null" => (BM::Ir(B::PtrIsNull), vec![], Ty::Bool, false),
            Ty::Ptr(el) => {
                let el = (**el).clone();
                let u8_el = self.inf.shallow(&el) == Ty::Int(IntTy::U8);
                match m {
                    "is_null" => (BM::Ir(B::PtrIsNull), vec![], Ty::Bool, false),
                    "read" => (BM::Ir(B::PtrRead), vec![], el, false),
                    "write" => (BM::Ir(B::PtrWrite), vec![el], Ty::Unit, false),
                    "offset" => (BM::Ir(B::PtrOffset), vec![INT], t.clone(), false),
                    "to_str" if u8_el => (BM::Ir(B::PtrToStr), vec![], Ty::Str, false),
                    _ => return None,
                }
            }
            _ if is_int => match m {
                "abs" => (BM::Ir(B::IntAbs), vec![], t.clone(), false),
                "wrapping_add" => (BM::Wrap(IrBin::WrapAdd), vec![t.clone()], t.clone(), false),
                "wrapping_sub" => (BM::Wrap(IrBin::WrapSub), vec![t.clone()], t.clone(), false),
                "wrapping_mul" => (BM::Wrap(IrBin::WrapMul), vec![t.clone()], t.clone(), false),
                "to_char" => (BM::Cast(Ty::Char), vec![], Ty::Char, false),
                _ => {
                    let c = cast(m)?;
                    (BM::Cast(c.clone()), vec![], c, false)
                }
            },
            _ if is_float => match m {
                "abs" => (BM::Ir(B::FloatAbs), vec![], t.clone(), false),
                "sqrt" => (BM::Ir(B::FloatSqrt), vec![], t.clone(), false),
                _ => {
                    let c = cast(m)?;
                    (BM::Cast(c.clone()), vec![], c, false)
                }
            },
            Ty::Char => match m {
                "is_digit" => (BM::Ir(B::CharIsDigit), vec![], Ty::Bool, false),
                "is_alpha" => (BM::Ir(B::CharIsAlpha), vec![], Ty::Bool, false),
                "is_space" => (BM::Ir(B::CharIsSpace), vec![], Ty::Bool, false),
                "to_int" => (BM::Cast(INT), vec![], INT, false),
                "to_u32" => (
                    BM::Cast(Ty::Int(IntTy::U32)),
                    vec![],
                    Ty::Int(IntTy::U32),
                    false,
                ),
                _ => return None,
            },
            _ => return None,
        })
    }

    // ------------------------------------------------------------ finalize

    fn finalize(&mut self, requests: &mut Vec<(FnId, Vec<Ty>, Span)>) {
        // an escaping lambda has no `fn` parameter to take its types from
        let unknown: Vec<(VarId, Span)> = self
            .t
            .lambdas
            .values()
            .flat_map(|l| l.params.iter().copied())
            .filter(|&p| matches!(self.inf.shallow(&self.t.vars[p].ty), Ty::Var(v) if self.inf.kind(v) == VarKind::Any))
            .map(|p| (p, self.t.vars[p].span))
            .collect();
        for (p, span) in unknown {
            let n = self.t.vars[p].name.clone();
            self.err(
                Diag::error(
                    span,
                    format!("không suy ra được kiểu tham số `{n}` của lambda"),
                )
                .help(format!("ghi kiểu: `fn({n}: int): ...`")),
            );
        }
        // a lambda that never returns (`fn(): panic(..)`) leaves its result unconstrained
        for l in self.t.lambdas.values() {
            if let Ty::Var(v) = self.inf.shallow(&l.ret) {
                if self.inf.kind(v) == VarKind::Any {
                    self.inf.unify(&l.ret, &Ty::Unit);
                }
            }
        }
        self.inf.apply_defaults();
        let g = self.g;
        for (t, need, span, op) in std::mem::take(&mut self.deferred) {
            let t = self.inf.zonk(&t);
            let ok = match (&t, need) {
                (Ty::Err | Ty::Never, _) => true,
                (Ty::Int(_) | Ty::Float(_), Need::Num | Need::NumOrStr | Need::Ord | Need::Eq) => {
                    true
                }
                (Ty::Int(i), Need::Signed) => i.signed(),
                (Ty::Float(_), Need::Signed) => true,
                (Ty::Int(_), Need::Int) => true,
                (Ty::Str, Need::NumOrStr | Need::Ord | Need::Eq) => true,
                (t, Need::Ord) => {
                    comparable(g, t, true, &|i| self.has_bound(i, &Bound::Ord), &mut vec![])
                }
                (t, Need::Eq) => {
                    comparable(g, t, false, &|i| self.has_bound(i, &Bound::Eq), &mut vec![])
                }
                _ => false,
            };
            if let (false, Ty::Param(i)) = (ok, &t) {
                let gn = self.gen_names[*i as usize].clone();
                let d = match need {
                    Need::Ord | Need::Eq => {
                        let b = if need == Need::Ord { "Ord" } else { "Eq" };
                        Diag::error(
                            span,
                            format!("phép `{op}` trên kiểu generic `{gn}` cần bound `{gn}: {b}`"),
                        )
                        .help(format!(
                            "thêm bound `{gn}: {b}` vào khai báo hàm, ví dụ `fn f[{gn}: {b}](...)`"
                        ))
                    }
                    _ => Diag::error(
                        span,
                        format!("phép `{op}` không dùng được cho kiểu generic `{gn}`"),
                    )
                    .help(
                        "generic chỉ có bound `Ord`, `Eq` và trait; tính toán số cần kiểu cụ thể",
                    ),
                };
                self.err(d);
                continue;
            }
            if !ok {
                let tn = g.ty_name(&t);
                let mut d =
                    Diag::error(span, format!("phép `{op}` không dùng được cho kiểu `{tn}`"));
                if matches!(t, Ty::Var(_)) {
                    d = Diag::error(span, format!("không suy luận được kiểu cho phép `{op}`"))
                        .help("ghi kiểu cho biến");
                } else if need == Need::Eq || need == Need::Ord {
                    d = d.help(if need == Need::Eq {
                        "`==`/`!=` cần mọi phần của kiểu so sánh được: không có `fn`, `Rc`, `Task`, `ref struct`, union C hay struct C có field không nhập được"
                    } else {
                        "`<`, `<=`, `>`, `>=` chỉ cho số, char, str, và list/tuple/array của chúng"
                    });
                } else if need == Need::Signed {
                    d = d.help("số không dấu không đổi dấu được");
                }
                self.err(d);
            }
        }
        for (t, v, neg, span) in std::mem::take(&mut self.lits) {
            if let Ty::Int(i) = self.inf.zonk(&t) {
                let (lo, hi) = int_range(i);
                let val = if neg { -(v as i128) } else { v as i128 };
                if v > u64::MAX as u128 || val < lo || val > hi {
                    let m = format!(
                        "số `{}{v}` không vừa kiểu `{}` (phạm vi {lo}..={hi})",
                        if neg { "-" } else { "" },
                        int_name(i)
                    );
                    self.err(Diag::error(span, m));
                }
            }
        }
        // zonk tables
        for v in &mut self.t.vars {
            v.ty = self.inf.zonk(&v.ty);
        }
        let mut unresolved: Option<(Span, String)> = None;
        for v in &self.t.vars {
            if v.ty.any(&|t| matches!(t, Ty::Var(_))) && unresolved.is_none() {
                unresolved = Some((v.span, format!("không suy luận được kiểu của `{}`", v.name)));
            }
        }
        let mut ids: Vec<NodeId> = self.t.expr_ty.keys().copied().collect();
        ids.sort();
        for id in &ids {
            let t = self.inf.zonk(&self.t.expr_ty[id]);
            self.t.expr_ty.insert(*id, t);
        }
        for t in self.t.pat_ty.values_mut() {
            *t = self.inf.zonk(t);
        }
        for r in self.t.res.values_mut() {
            match r {
                Res::UnitVariant(t, _) => *t = self.inf.zonk(t),
                Res::Call(CallRes::Fn { targs, .. }) | Res::FnValue(_, targs) => {
                    *targs = targs.iter().map(|t| self.inf.zonk(t)).collect()
                }
                Res::VariantFn(ty, _)
                | Res::Call(CallRes::Struct { ty, .. } | CallRes::Variant { ty, .. }) => {
                    *ty = self.inf.zonk(ty)
                }
                Res::Call(CallRes::Builtin(BM::Cast(t))) => *t = self.inf.zonk(t),
                _ => {}
            }
        }
        self.t.ret = self.inf.zonk(&self.t.ret);
        for l in self.t.lambdas.values_mut() {
            l.ret = self.inf.zonk(&l.ret);
        }
        // S5
        for (t, span) in std::mem::take(&mut self.sends) {
            let t = self.inf.zonk(&t);
            if !t.is_err() && not_send(g, &t, false, &mut vec![]) {
                let m = format!(
                    "kiểu `{}` không thỏa `Send` nên không chuyển sang thread khác được",
                    self.name(&t)
                );
                self.err(Diag::error(span, m).help(
                    "chỉ chia sẻ dữ liệu thường giữa các thread (không `ptr`, `ref struct`, `thread.Scope`, `thread.JoinHandle`, kiểu `fn`); closure chuyển được qua thread thì khai báo kiểu `fn(..) -> R + Send`",
                ));
            }
        }
        for (t, span) in std::mem::take(&mut self.loop_captures) {
            let t = self.inf.zonk(&t);
            if holds_task(g, &t, &mut vec![]) {
                let m = format!(
                    "thân của `task.on_threads` không bắt được `{}`: task chỉ `await` được trên thread đã gọi nó",
                    self.name(&t)
                );
                self.err(Diag::error(span, m).help(
                    "`await` task trước rồi bắt kết quả, hoặc gọi `async fn` ngay trong thân",
                ));
            }
        }
        for (t, span) in std::mem::take(&mut self.task_sends) {
            let t = self.inf.zonk(&t);
            if !t.is_err() && not_send(g, &t, false, &mut vec![]) {
                let m = format!(
                    "kiểu `{}` không thỏa `Send` nên không đưa vào task của `g.spawn` được",
                    self.name(&t)
                );
                self.err(Diag::error(span, m).help(
                    "task nhận dữ liệu thường (không `ptr`, `ref struct`, `thread.Scope`, `thread.JoinHandle`, kiểu `fn` mượn); closure thì khai báo `f: owned fn(..) -> R + Send`",
                ));
            }
        }
        for (t, span) in std::mem::take(&mut self.escapes) {
            let t = self.inf.zonk(&t);
            if holds_group(&t) {
                self.err(
                    Diag::error(span, "`task.Group` không được trả ra khỏi thân `task.group`")
                        .help("nhóm task kết thúc cùng `task.group`; trả kết quả của các task (`await t`) thay vì `g`"),
                );
                continue;
            }
            if !t.is_err() && not_send(g, &t, true, &mut vec![]) {
                self.err(
                    Diag::error(
                        span,
                        "`thread.JoinHandle` không được trả ra khỏi thân `thread.scope`",
                    )
                    .help("gọi `.join()` trong thân `thread.scope` rồi trả kết quả"),
                );
            }
        }
        let had_err = self.diags.iter().any(|d| d.severity == Severity::Error);
        if let Some((sp, m)) = unresolved.filter(|_| !had_err) {
            self.err(
                Diag::error(sp, m).help("ghi kiểu khi khai báo, ví dụ `let xs: list[int] = []`"),
            );
        } else if self.diags.iter().all(|d| d.severity != Severity::Error) {
            // only meaningful when the body is otherwise fine
            for id in &ids {
                if self.t.expr_ty[id].any(&|t| matches!(t, Ty::Var(_))) {
                    if let Some(
                        Res::UnitVariant(..)
                        | Res::Call(
                            CallRes::Variant { .. } | CallRes::Struct { .. } | CallRes::NullPtr,
                        ),
                    ) = self.t.res.get(id)
                    {
                        self.err(
                            Diag::error(
                                self.span_of(*id),
                                "không suy luận được kiểu đầy đủ của giá trị này",
                            )
                            .help("ghi kiểu cho biến, ví dụ `let x: Option[int] = None`"),
                        );
                        break;
                    }
                }
            }
        }
        for id in &ids {
            let direct = match self.t.res.get(id) {
                Some(Res::Call(CallRes::Struct {
                    ty: Ty::Adt(a, _), ..
                })) => g.adts[*a].ref_fields.contains(&true),
                Some(Res::Call(_)) => g.has_ref_field(&self.t.expr_ty[id]),
                _ => false,
            };
            if direct && !self.view_ok.contains(id) {
                let m = format!("`{}` có field `ref`, chỉ dùng được trong `let v = ...`, `return ...` hoặc khi gán cho biến giữ view", self.name(&self.t.expr_ty[id]));
                self.err(
                    Diag::error(self.span_of(*id), m)
                        .help("view mượn từ biến nguồn và đóng băng nó; đặt nó vào biến bằng `let` rồi dùng biến đó"),
                );
                break;
            }
        }
        let view_lambda = self.t.lambdas.iter().find(|(_, l)| g.has_ref_field(&l.ret));
        if let Some(id) = view_lambda.map(|(id, _)| *id) {
            self.err(
                Diag::error(
                    self.span_of(id),
                    "lambda không trả được `ref struct` có field `ref`",
                )
                .help("trả giá trị thường (bản sao) thay vì view, hoặc viết thành hàm có tên"),
            );
        }
        // ref structs in lists / generic arguments
        fn first_ref(g: &Globals, t: &Ty) -> Option<AdtId> {
            match t {
                Ty::List(e) => g.find_ref(e).or_else(|| first_ref(g, e)),
                Ty::Adt(_, args) => args
                    .iter()
                    .find_map(|x| g.find_ref(x).or_else(|| first_ref(g, x))),
                Ty::Tuple(ts) => ts.iter().find_map(|x| first_ref(g, x)),
                _ => None,
            }
        }
        for id in &ids {
            if let Some(a) = first_ref(g, &self.t.expr_ty[id]) {
                let sp = self.span_of(*id);
                self.err(
                    Diag::error(sp, format!("`ref struct {}` (kiểu tham chiếu) không làm phần tử `list` hay đối số generic được", g.adts[a].name))
                        .note(g.adts[a].span, "ref struct khai báo ở đây")
                        .help("ref struct chỉ sống trên stack; dùng struct thường nếu cần lưu trữ"),
                );
                break;
            }
        }
        // generic instances
        for (f, targs, span) in std::mem::take(&mut self.calls) {
            let targs: Vec<Ty> = targs.iter().map(|t| self.inf.zonk(t)).collect();
            if targs.iter().any(|t| t.is_err()) {
                continue;
            }
            let fd = &g.fns[f];
            let mut ok = true;
            for (t, (gn, bounds)) in targs.iter().zip(&fd.generics) {
                if t.any(&|x| matches!(x, Ty::Var(_))) {
                    self.err(
                        Diag::error(
                            span,
                            format!("không suy luận được tham số kiểu `{gn}` của `{}`", fd.name),
                        )
                        .help("ghi kiểu cho đối số"),
                    );
                    ok = false;
                    continue;
                }
                if let Some(a) = g.find_ref(t) {
                    self.err(Diag::error(
                        span,
                        format!(
                            "`ref struct {}` không làm đối số generic được",
                            g.adts[a].name
                        ),
                    ));
                    ok = false;
                }
                for b in bounds {
                    // the bound's own type arguments, in this call's instantiation
                    let b = &match b {
                        Bound::Trait(tr, ta) => {
                            Bound::Trait(*tr, ta.iter().map(|x| x.subst(&targs)).collect())
                        }
                        o => o.clone(),
                    };
                    let sat = match (b, t) {
                        (b, Ty::Param(j)) => self.has_bound(*j, b),
                        (Bound::Ord | Bound::Eq, t) => comparable(
                            g,
                            t,
                            *b == Bound::Ord,
                            &|i| self.has_bound(i, b),
                            &mut vec![],
                        ),
                        (Bound::Trait(..), Ty::Adt(..)) => g.bound_ok(b, t, &[]),
                        (Bound::Trait(..), _) => false,
                    };
                    if !sat {
                        let bn = match b {
                            Bound::Ord => "Ord".to_string(),
                            Bound::Eq => "Eq".to_string(),
                            Bound::Trait(tr, ta) => self.trait_shown(*tr, ta),
                        };
                        let tn = self.name(t);
                        // prelude helpers are methods to the user: never show `__list_sort`
                        let method = ["list", "str"].iter().find_map(|ty| {
                            fd.name.strip_prefix(&format!("__{ty}_")).map(|m| (*ty, m))
                        });
                        let mut d = match method {
                            Some((ty, m)) => Diag::error(
                                span,
                                format!(
                                    "`{m}()` trên `{ty}` cần kiểu phần tử so sánh được (`{bn}`); `{tn}` không phải `{bn}`"
                                ),
                            ),
                            None => Diag::error(
                                span,
                                format!(
                                    "kiểu `{tn}` không thỏa ràng buộc `{gn}: {bn}` của `{}`",
                                    fd.name
                                ),
                            )
                            .note(fd.decl.span, "ràng buộc khai báo ở đây"),
                        };
                        if method.map(|m| m.1) == Some("sort") {
                            d = d.help("dùng `sort_by(...)` với hàm so sánh tự viết");
                        }
                        if let Bound::Trait(..) = b {
                            d = d.help(format!("thêm `impl {bn} for {tn}:`"));
                        }
                        self.err(d);
                        ok = false;
                    }
                }
            }
            if ok && !targs.iter().any(|t| t.any(&|x| matches!(x, Ty::Param(_)))) {
                requests.push((f, targs, span));
            }
        }
        // dict keys
        for (k, span) in std::mem::take(&mut self.dicts) {
            let k = self.inf.zonk(&k);
            if !valid_key(&k) && !matches!(k, Ty::Err | Ty::Param(_) | Ty::Var(_) | Ty::Never) {
                let kn = self.name(&k);
                self.err(key_error(span, &kn));
            }
        }
        for (t, span) in std::mem::take(&mut self.stored_captures) {
            let t = self.inf.zonk(&t);
            if not_send(g, &t, true, &mut vec![]) || holds_group(&t) {
                let tn = self.name(&t);
                self.err(
                    Diag::error(span, format!("closure được lưu lại không bắt được `{tn}`: handle này chỉ sống trong thân `thread.scope`/`task.group`"))
                        .help("bắt kết quả của `.join()` thay cho handle, hoặc truyền lambda trực tiếp làm đối số"),
                );
            } else if holds_ref(g, &t, &mut vec![]) {
                self.err(ref_in_closure(span));
            }
        }
        for (t, span) in std::mem::take(&mut self.null_cfns) {
            let t = self.inf.zonk(&t);
            if !matches!(t, Ty::CFn(..) | Ty::Var(_) | Ty::Err) {
                let tn = self.name(&t);
                self.err(
                    Diag::error(
                        span,
                        format!("`null_cfn()` là con trỏ hàm C, ở đây cần `{tn}`"),
                    )
                    .help("con trỏ dữ liệu null viết là `null_ptr()`"),
                );
            }
        }
        for (t, span) in std::mem::take(&mut self.rcs) {
            let t = self.inf.zonk(&t);
            if not_send(g, &t, true, &mut vec![]) {
                let tn = self.name(&t);
                self.err(
                    Diag::error(span, format!("`Rc`/`Arc` không chứa được `{tn}`: giá trị này giữ `thread.Scope`/`thread.JoinHandle`"))
                        .help("handle của thread chỉ sống trong thân `thread.scope`; bỏ kết quả của `.join()` vào ô chia sẻ"),
                );
            }
            if holds_ref(g, &t, &mut vec![]) {
                let tn = self.name(&t);
                self.err(
                    Diag::error(span, format!("`Rc`/`Arc` không chứa được `{tn}`: giá trị này giữ tham chiếu (`ref struct`)"))
                        .help("tham chiếu chỉ sống ngắn hơn chủ của nó; bỏ giá trị thường (copy) vào ô chia sẻ"),
                );
            }
        }
        for (t, span) in std::mem::take(&mut self.prints) {
            let t = self.inf.zonk(&t);
            if matches!(
                t,
                Ty::Sender(_)
                    | Ty::Receiver(_)
                    | Ty::Rc(..)
                    | Ty::Weak(_)
                    | Ty::JoinHandle(_)
                    | Ty::Scope
                    | Ty::Task(_)
                    | Ty::Group
            ) || holds_fn(g, &t, &mut vec![])
            {
                let tn = self.name(&t);
                self.err(Diag::error(
                    span,
                    format!("không in được giá trị kiểu `{tn}`"),
                ).help("kiểu này chứa giá trị `fn` (closure) ở đâu đó (field, phần tử, payload), không có dạng chữ; in từng field khác"));
            }
        }
        // f-string specs
        for (t, fs, span, raw) in std::mem::take(&mut self.specs) {
            let t = self.inf.zonk(&t);
            if t.is_err() {
                continue;
            }
            let tn = self.name(&t);
            let is_int = matches!(t, Ty::Int(_));
            let is_float = matches!(t, Ty::Float(_));
            let bad = if fs.precision.is_some() && !is_float {
                Some(format!(
                    "precision (`.N`) chỉ dùng cho số thực, nhận `{tn}`"
                ))
            } else if fs.kind.is_some() && !is_int {
                Some(format!(
                    "kiểu `{}` chỉ dùng cho số nguyên, nhận `{tn}`",
                    fs.kind.unwrap()
                ))
            } else if fs.zero && !(is_int || is_float) {
                Some(format!("cờ `0` (đệm số 0) chỉ dùng cho số, nhận `{tn}`"))
            } else {
                None
            };
            if let Some(m) = bad {
                let help = if is_int && fs.precision.is_some() {
                    "đổi sang số thực trước: `{x.to_float():.2}`".to_string()
                } else {
                    format!("bỏ phần không hợp lệ khỏi `{raw}`")
                };
                self.err(Diag::error(span, format!("định dạng `{raw}` sai kiểu: {m}")).help(help));
            }
        }
        // exhaustiveness
        for (span, st, pats) in std::mem::take(&mut self.matches) {
            let st = self.inf.zonk(&st);
            if st.is_err() {
                continue;
            }
            let mut ds = crate::exhaust::check_match(g, &self.t, span, &st, &pats);
            self.diags.append(&mut ds);
        }
    }

    /// Does generic parameter `i` of the function being checked have bound `b`? (Ord ⊇ Eq)
    fn has_bound(&self, i: u32, b: &Bound) -> bool {
        let Some((_, bs)) = self.g.fns[self.f].generics.get(i as usize) else {
            return false;
        };
        bs.iter().any(|x| match (x, b) {
            (Bound::Ord, Bound::Ord | Bound::Eq) | (Bound::Eq, Bound::Eq) => true,
            (Bound::Trait(a, x), Bound::Trait(c, y)) => a == c && x == y,
            _ => false,
        })
    }

    fn span_of(&self, id: NodeId) -> Span {
        self.spans
            .get(&id)
            .copied()
            .unwrap_or(self.g.fns[self.f].decl.span)
    }
}

/// The field written by an assignment target: `u.f = v` and `u.arr[i] = v` both write `u.f`.
fn write_root(mut e: &Expr) -> NodeId {
    while let ExprKind::Index(b, _) = &e.kind {
        if !matches!(b.kind, ExprKind::Field(..) | ExprKind::Index(..)) {
            break;
        }
        e = b;
    }
    e.id
}

/// The one borrowed non-Copy parameter of a `-> ref T` function, if there is exactly one.
#[derive(Clone, Copy, PartialEq)]
struct Origin {
    var: VarId,
    through: bool,
}

impl Origin {
    fn slot(var: VarId) -> Origin {
        Origin {
            var,
            through: false,
        }
    }
    fn through(var: VarId) -> Origin {
        Origin { var, through: true }
    }
}

enum ViewSource<'e> {
    Place(&'e Expr),
    Value(&'e Expr),
}

fn ref_param(g: &Globals, f: FnId) -> Option<usize> {
    let mut it = g.fns[f]
        .params
        .iter()
        .enumerate()
        .filter(|(_, p)| p.mode == ParamMode::Borrow && !g.is_copy(&p.ty));
    let k = it.next()?.0;
    it.next().is_none().then_some(k)
}

fn identifier_span(src: &str, span: Span, name: &str) -> Span {
    let lo = span.lo as usize;
    let hi = span.hi as usize;
    src.get(lo..hi)
        .and_then(|text| text.find(name))
        .map(|offset| Span::new(span.file, lo + offset, lo + offset + name.len()))
        .unwrap_or(span)
}

pub(super) fn function_signature(
    g: &Globals,
    fd: &FnDef,
    instance: Option<(&[Ty], &[String])>,
) -> String {
    let own: Vec<String> = fd.generics.iter().map(|(name, _)| name.clone()).collect();
    let scope = instance.map_or(&own[..], |(_, names)| names);
    let generic_names: Vec<String> = match instance {
        Some((args, names)) => args.iter().map(|t| g.ty_name_g(t, names)).collect(),
        None => own.clone(),
    };
    let generic_part = if generic_names.is_empty() {
        String::new()
    } else {
        format!("[{}]", generic_names.join(", "))
    };
    let params = fd
        .params
        .iter()
        .enumerate()
        .map(|(i, param)| {
            let decl_param = fd.decl.params.get(i);
            if decl_param.is_some_and(|p| p.ty.is_none()) {
                return match param.mode {
                    ParamMode::Borrow => param.name.clone(),
                    ParamMode::Inout => format!("inout {}", param.name),
                    ParamMode::Owned => format!("owned {}", param.name),
                };
            }
            let ty = instance
                .map(|(args, _)| param.ty.subst(args))
                .unwrap_or_else(|| param.ty.clone());
            format!(
                "{}: {}{}",
                param.name,
                param_mode_text(param.mode),
                display_ty(g, &ty, scope)
            )
        })
        .collect::<Vec<_>>()
        .join(", ");
    let ret = instance
        .map(|(args, _)| fd.ret.subst(args))
        .unwrap_or_else(|| fd.ret.clone());
    // an async fn is shown as written: `async fn f() -> T`, not `-> task.Task[T]`
    let ret = match ret {
        Ty::Task(t) if fd.decl.is_async => *t,
        r => r,
    };
    let ret = if ret == Ty::Unit {
        String::new()
    } else {
        format!(" -> {}", display_ty(g, &ret, scope))
    };
    let asy = if fd.decl.is_async { "async " } else { "" };
    format!("{asy}fn {}{}({params}){ret}", fd.name, generic_part)
}

fn display_ty(g: &Globals, ty: &Ty, generic_names: &[String]) -> String {
    match ty {
        Ty::Param(i) => generic_names
            .get(*i as usize)
            .cloned()
            .unwrap_or_else(|| "_".to_string()),
        Ty::List(element) => format!("list[{}]", display_ty(g, element, generic_names)),
        Ty::Tuple(elements) => {
            let elements = elements
                .iter()
                .map(|ty| display_ty(g, ty, generic_names))
                .collect::<Vec<_>>();
            if elements.len() == 1 {
                format!("({},)", elements[0])
            } else {
                format!("({})", elements.join(", "))
            }
        }
        Ty::Adt(a, args) => {
            let display = &g.adts[*a].display;
            if args.is_empty() {
                display.clone()
            } else {
                format!(
                    "{display}[{}]",
                    args.iter()
                        .map(|ty| display_ty(g, ty, generic_names))
                        .collect::<Vec<_>>()
                        .join(", ")
                )
            }
        }
        _ => g.ty_name_g(ty, generic_names),
    }
}

/// Builtin functions (closed table in DESIGN.md), callable when not shadowed.
pub const UNFINISHED_NAME: &str = "__dg__";

pub const BUILTIN_FNS: [&str; 9] = [
    "print",
    "panic",
    "range",
    "null_ptr",
    "null_cfn",
    "assert",
    "assert_eq",
    "rc",
    "arc",
];

/// Error for a lambda / `fn` value used other than called or passed to a `fn` parameter.
fn not_passed(span: Span) -> Diag {
    Diag::error(
        span,
        "giá trị hàm chỉ được gọi hoặc truyền thẳng vào tham số kiểu `fn`",
    )
    .help("closure không được lưu lại; truyền nó trực tiếp làm đối số")
}

/// S5: does `t` contain a `ptr`, `ref struct`, `thread.Scope`, `thread.JoinHandle` or `fn`?
/// `handles_only`: only `thread.Scope` / `thread.JoinHandle` count (values leaving a scope).
/// Does a value of type `t` hold a `fn`/closure anywhere, through fields, variants, lists, tuples?
fn holds_fn(g: &Globals, t: &Ty, seen: &mut Vec<Ty>) -> bool {
    match t {
        Ty::Clo(..) | Ty::Fn(..) => true,
        Ty::List(e) | Ty::Array(e, _) => holds_fn(g, e, seen),
        Ty::Dict(k, v) => holds_fn(g, k, seen) || holds_fn(g, v, seen),
        Ty::Tuple(ts) => ts.iter().any(|t| holds_fn(g, t, seen)),
        Ty::Adt(a, args) => {
            if seen.contains(t) {
                return false;
            }
            seen.push(t.clone());
            g.members(*a, args)
                .iter()
                .flatten()
                .any(|m| holds_fn(g, m, seen))
        }
        _ => false,
    }
}

fn holds_group(t: &Ty) -> bool {
    match t {
        Ty::Group => true,
        Ty::List(e) | Ty::Array(e, _) | Ty::Rc(e, _) | Ty::Weak(e) => holds_group(e),
        Ty::Tuple(ts) => ts.iter().any(holds_group),
        _ => false,
    }
}

fn holds_task(g: &Globals, t: &Ty, seen: &mut Vec<Ty>) -> bool {
    match t {
        Ty::Task(_) => true,
        Ty::List(e)
        | Ty::Array(e, _)
        | Ty::Sender(e)
        | Ty::Receiver(e)
        | Ty::Rc(e, _)
        | Ty::Weak(e) => holds_task(g, e, seen),
        Ty::Dict(k, v) => holds_task(g, k, seen) || holds_task(g, v, seen),
        Ty::Tuple(ts) => ts.iter().any(|t| holds_task(g, t, seen)),
        Ty::Adt(a, args) => {
            if seen.contains(t) {
                return false;
            }
            seen.push(t.clone());
            g.members(*a, args)
                .iter()
                .flatten()
                .any(|m| holds_task(g, m, seen))
        }
        _ => false,
    }
}

/// Does a value of type `t` hold a `ref struct` anywhere?
fn holds_ref(g: &Globals, t: &Ty, seen: &mut Vec<Ty>) -> bool {
    match t {
        Ty::List(e)
        | Ty::Array(e, _)
        | Ty::Sender(e)
        | Ty::Receiver(e)
        | Ty::Rc(e, _)
        | Ty::Weak(e) => holds_ref(g, e, seen),
        Ty::Dict(k, v) => holds_ref(g, k, seen) || holds_ref(g, v, seen),
        Ty::Tuple(ts) => ts.iter().any(|t| holds_ref(g, t, seen)),
        Ty::Adt(a, args) => {
            if g.adts[*a].is_ref {
                return true;
            }
            if seen.contains(t) {
                return false;
            }
            seen.push(t.clone());
            g.members(*a, args)
                .iter()
                .flatten()
                .any(|m| holds_ref(g, m, seen))
        }
        _ => false,
    }
}

fn not_send(g: &Globals, t: &Ty, handles_only: bool, seen: &mut Vec<Ty>) -> bool {
    match t {
        Ty::Scope | Ty::JoinHandle(_) => true,
        Ty::Clo(.., true) => false,
        Ty::Ptr(_) | Ty::CFn(..) | Ty::Fn(..) | Ty::Clo(..) => !handles_only,
        Ty::List(e)
        | Ty::Array(e, _)
        | Ty::Sender(e)
        | Ty::Receiver(e)
        | Ty::Task(e)
        | Ty::Rc(e, true)
        | Ty::Weak(e) => not_send(g, e, handles_only, seen),
        Ty::Rc(e, false) => !handles_only || not_send(g, e, handles_only, seen),
        Ty::Dict(k, v) => not_send(g, k, handles_only, seen) || not_send(g, v, handles_only, seen),
        Ty::Tuple(ts) => ts.iter().any(|t| not_send(g, t, handles_only, seen)),
        Ty::Adt(a, args) => {
            if g.adts[*a].is_ref && !handles_only {
                return true;
            }
            if seen.contains(t) {
                return false;
            }
            seen.push(t.clone());
            g.members(*a, args)
                .iter()
                .flatten()
                .any(|m| not_send(g, m, handles_only, seen))
        }
        _ => false,
    }
}

fn param_mode_text(mode: ParamMode) -> &'static str {
    match mode {
        ParamMode::Borrow => "",
        ParamMode::Inout => "inout ",
        ParamMode::Owned => "owned ",
    }
}

fn builtin_param_names(method: &str, count: usize) -> Vec<&'static str> {
    let names: &[&str] = match method {
        "at" | "remove" => &["i"],
        "slice" => &["start", "end"],
        "split" => &["sep"],
        "write" => &["value"],
        "offset" => &["n"],
        "contains" => &["value"],
        "starts_with" => &["prefix"],
        "ends_with" => &["suffix"],
        "push" | "insert" => &["i", "x"],
        "wrapping_add" | "wrapping_sub" | "wrapping_mul" => &["other"],
        _ => &[],
    };
    (0..count)
        .map(|i| {
            if method == "push" && i == 0 {
                "x"
            } else {
                names.get(i).copied().unwrap_or("x")
            }
        })
        .collect()
}

pub fn builtin_methods(t: &Ty) -> Vec<&'static str> {
    match t {
        Ty::Str => vec![
            "len",
            "at",
            "slice",
            "lines",
            "split",
            "trim",
            "parse_int",
            "contains",
            "starts_with",
            "ends_with",
            "chars",
            "replace",
            "to_upper",
            "to_lower",
            "find",
            "repeat",
            "split_whitespace",
            "parse_float",
            "pad_left",
            "pad_right",
            "strip_prefix",
            "strip_suffix",
            "count",
        ],
        Ty::List(_) => vec![
            "len",
            "is_empty",
            "at",
            "push",
            "pop",
            "remove",
            "insert",
            "clear",
            "slice",
            "split_half",
            "as_ptr",
            "sort",
            "contains",
            "sort_by",
            "reverse",
            "index_of",
            "extend",
            "map",
            "filter",
            "reduce",
            "any",
            "all",
            "join",
        ],
        Ty::Array(el, _) if **el == Ty::Int(IntTy::U8) => vec!["len", "to_str"],
        Ty::Array(..) => vec!["len"],
        Ty::Scope => vec!["spawn"],
        Ty::Group => vec!["spawn"],
        Ty::JoinHandle(_) => vec!["join"],
        Ty::Sender(_) => vec!["send"],
        Ty::Receiver(_) => vec!["recv", "next", "try_recv"],
        Ty::Rc(..) => vec!["get", "set", "replace", "update", "ptr_eq", "downgrade"],
        Ty::Weak(_) => vec!["upgrade"],
        Ty::Ptr(el) if **el == Ty::Int(IntTy::U8) => {
            vec!["is_null", "read", "write", "offset", "to_str"]
        }
        Ty::Ptr(_) => vec!["is_null", "read", "write", "offset"],
        Ty::CFn(..) => vec!["is_null"],
        Ty::Dict(..) => vec![
            "len", "is_empty", "get", "contains", "insert", "remove", "keys", "values", "clear",
        ],
        Ty::Int(_) => vec![
            "abs",
            "wrapping_add",
            "wrapping_sub",
            "wrapping_mul",
            "to_int",
            "to_float",
            "to_char",
            "to_u8",
            "to_u32",
            "to_i32",
            "to_u64",
        ],
        Ty::Float(_) => vec!["abs", "sqrt", "to_int", "to_float", "to_f32"],
        Ty::Char => vec!["is_digit", "is_alpha", "is_space", "to_int", "to_u32"],
        _ => vec![],
    }
}

/// Parse an f-string spec `[[fill]align][0][width][.precision][type]`.
pub fn parse_spec(s: &str) -> Result<FmtSpec, String> {
    match parse_spec_dyn(s)? {
        (fs, false, false) => Ok(fs),
        _ => Err("định dạng lồng `{}` chỉ có trong f-string có `{...}` lồng".into()),
    }
}

/// Like `parse_spec`, but the width and/or precision may be the placeholder `{}` (a nested
/// `{expr}` of the f-string): returns the spec (a placeholder width is 0, a placeholder
/// precision is `Some(0)`) and whether the width / precision is a placeholder.
pub fn parse_spec_dyn(s: &str) -> Result<(FmtSpec, bool, bool), String> {
    let cs: Vec<char> = s.chars().collect();
    let (mut wdyn, mut pdyn) = (false, false);
    let mut i = 0;
    let mut fs = FmtSpec {
        fill: ' ',
        align: None,
        zero: false,
        width: 0,
        precision: None,
        kind: None,
    };
    let align = |c: char| match c {
        '<' => Some(Align::Left),
        '>' => Some(Align::Right),
        '^' => Some(Align::Center),
        _ => None,
    };
    if cs.len() >= 2 && align(cs[1]).is_some() {
        fs.fill = cs[0];
        fs.align = align(cs[1]);
        i = 2;
    } else if let Some(a) = cs.first().and_then(|c| align(*c)) {
        fs.align = Some(a);
        i = 1;
    }
    if cs.get(i) == Some(&'0') {
        fs.zero = true;
        i += 1;
    }
    let digits = |i: &mut usize| -> Option<u32> {
        let st = *i;
        while *i < cs.len() && cs[*i].is_ascii_digit() {
            *i += 1;
        }
        (*i > st).then(|| {
            cs[st..*i]
                .iter()
                .collect::<String>()
                .parse()
                .unwrap_or(u32::MAX)
        })
    };
    let ph = |i: &mut usize| -> bool {
        let is = cs.get(*i) == Some(&'{') && cs.get(*i + 1) == Some(&'}');
        if is {
            *i += 2;
        }
        is
    };
    if ph(&mut i) {
        wdyn = true;
    } else if let Some(w) = digits(&mut i) {
        fs.width = w;
    }
    if cs.get(i) == Some(&'.') {
        i += 1;
        if ph(&mut i) {
            pdyn = true;
            fs.precision = Some(0);
        } else {
            fs.precision = Some(digits(&mut i).ok_or("thiếu số chữ số sau `.`")?);
        }
    }
    if let Some(&c) = cs.get(i) {
        if !matches!(c, 'x' | 'X' | 'b') {
            return Err(format!(
                "ký tự `{c}` không hợp lệ (kiểu chỉ có `x`, `X`, `b`)"
            ));
        }
        fs.kind = Some(c);
        i += 1;
    }
    if i < cs.len() {
        return Err(format!("thừa `{}`", cs[i..].iter().collect::<String>()));
    }
    if fs.width > 1000 || fs.precision.is_some_and(|p| p > 100) {
        return Err("độ rộng/precision quá lớn".into());
    }
    Ok((fs, wdyn, pdyn))
}

fn type_args(e: &Expr) -> Option<Vec<TypeExpr>> {
    match &e.kind {
        ExprKind::Types(types) => Some(types.clone()),
        _ => Some(vec![expr_to_type(e)?]),
    }
}

/// `int`, `list[int]`, `fs.Error`, `(int, str)` written in expression position (`f[int](..)`).
fn expr_to_type(e: &Expr) -> Option<TypeExpr> {
    fn path(e: &Expr) -> Option<Vec<String>> {
        match &e.kind {
            ExprKind::Name(n) => Some(vec![n.clone()]),
            ExprKind::Field(b, n) => {
                let mut p = path(b)?;
                p.push(n.clone());
                Some(p)
            }
            _ => None,
        }
    }
    match &e.kind {
        ExprKind::Name(_) | ExprKind::Field(..) => Some(TypeExpr::Named {
            path: path(e)?,
            args: vec![],
            span: e.span,
        }),
        ExprKind::Index(b, i) => Some(TypeExpr::Named {
            path: path(b)?,
            args: type_args(i)?,
            span: e.span,
        }),
        ExprKind::Types(types) => match types.as_slice() {
            [one] => Some(one.clone()),
            _ => None,
        },
        ExprKind::Tuple(es) => Some(TypeExpr::Tuple {
            elems: es.iter().map(expr_to_type).collect::<Option<Vec<_>>>()?,
            span: e.span,
        }),
        _ => None,
    }
}

/// `dg build --python`: signature rules of an `@export_python` fn (spec F10).
pub fn check_export(g: &Globals, f: FnId, diags: &mut Vec<Diag>) {
    use dg_ir::FloatTy;
    let fd = &g.fns[f];
    let help = "kiểu cho phép: int, float, bool, str, list[T], dict[int|str, T], tuple, Option[T] (T không phải Option), struct thường (đủ field có kiểu cho phép, không đệ quy); tham số chỉ ở chế độ mượn; trả về một trong các kiểu đó hoặc không trả về gì";
    // `stack`: structs being expanded, so a recursive struct is refused instead of looping.
    fn ok(g: &Globals, t: &Ty, stack: &mut Vec<AdtId>) -> bool {
        match t {
            Ty::Int(IntTy::I64) | Ty::Float(FloatTy::F64) | Ty::Bool | Ty::Str => true,
            Ty::List(e) => ok(g, e, stack),
            Ty::Dict(k, v) => matches!(**k, Ty::Int(IntTy::I64) | Ty::Str) && ok(g, v, stack),
            Ty::Tuple(ts) => !ts.is_empty() && ts.iter().all(|t| ok(g, t, stack)),
            Ty::Adt(id, args) if *id == g.option => {
                !matches!(&args[0], Ty::Adt(o, _) if *o == g.option) && ok(g, &args[0], stack)
            }
            Ty::Adt(id, args) => {
                let a = &g.adts[*id];
                if a.is_enum || a.is_ref || a.c_name.is_some() || stack.contains(id) {
                    return false;
                }
                stack.push(*id);
                let r = a.fields.iter().all(|(_, t)| ok(g, &t.subst(args), stack));
                stack.pop();
                r
            }
            _ => false,
        }
    }
    let ok = |t: &Ty| ok(g, t, &mut vec![]);
    let mut err = |span: Span, msg: String| diags.push(Diag::error(span, msg).help(help));
    if !fd.generics.is_empty() || fd.ir_name != fd.name {
        err(
            fd.decl.span,
            format!(
                "hàm `@export_python` `{}` phải là hàm tự do, không generic",
                fd.name
            ),
        );
    }
    for p in &fd.params {
        if p.mode != ParamMode::Borrow {
            err(
                p.span,
                format!(
                    "tham số `{}` của hàm `@export_python` không được là `inout`/`owned`",
                    p.name
                ),
            );
        } else if !ok(&p.ty) {
            err(
                p.span,
                format!(
                    "tham số `{}`: kiểu `{}` không dùng được với `@export_python`",
                    p.name,
                    g.ty_name(&p.ty)
                ),
            );
        }
    }
    if fd.ret != Ty::Unit && !ok(&fd.ret) {
        err(
            fd.decl.span,
            format!(
                "kiểu trả về `{}` không dùng được với `@export_python`",
                g.ty_name(&fd.ret)
            ),
        );
    }
}

fn module_shown(m: &ModuleInfo) -> String {
    match &m.c_header {
        Some(h) => crate::header_shown(h),
        None => format!("module `{}`", m.name),
    }
}

#[cfg(test)]
mod spec_tests {
    use super::*;
    #[test]
    fn specs() {
        let s = parse_spec("*^9").unwrap();
        assert_eq!((s.fill, s.align, s.width), ('*', Some(Align::Center), 9));
        let s = parse_spec("05").unwrap();
        assert!(s.zero && s.width == 5);
        assert_eq!(parse_spec(".2").unwrap().precision, Some(2));
        assert_eq!(parse_spec(">10").unwrap().align, Some(Align::Right));
        assert_eq!(parse_spec("x").unwrap().kind, Some('x'));
        assert!(parse_spec("q").is_err());
        assert!(parse_spec(".").is_err());
    }
}
