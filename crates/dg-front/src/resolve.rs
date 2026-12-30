//! Item tables: modules, ADTs, traits, function signatures, impls; `when` evaluation;
//! resolution of written types.
use crate::types::*;
use crate::TargetInfo;
use dg_ast::*;
use std::collections::HashMap;

pub type FnId = usize;
pub type TraitId = usize;
pub type ModId = usize;
pub type ConstId = usize;

pub const PRELUDE: ModId = 0;
pub const MAIN: ModId = 1;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ItemRef {
    Fn(FnId),
    Adt(AdtId),
    Trait(TraitId),
    Module(ModId),
    Const(ConstId),
    /// Name brought in by an unsupported import: every use is silently `Err`.
    Poisoned,
}

pub const FN_ATTRIBUTES: [&str; 5] = ["safe", "test", "unchecked", "no_panic", "export_python"];

pub struct ModuleInfo {
    pub name: String,
    pub scope: HashMap<String, (ItemRef, Span)>,
    /// `Some(header)`: binding module of `import c "header"`.
    pub c_header: Option<String>,
    pub c_skipped: crate::CSkipped,
    /// C binding modules imported without alias: their names are usable bare here.
    pub bare: Vec<ModId>,
    /// Module written by the user (`import util` -> `util.dg`); named by its dotted path.
    pub user: bool,
}

/// What a loaded module is: embedded std, C binding (named by header) or user file.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum ModKind {
    Std,
    C,
    User,
}

/// `(trait, trait args, fn, ADT-argument pattern)`
pub type GMethod = (TraitId, Vec<Ty>, FnId, Vec<Ty>);

pub struct AdtDef {
    pub name: String,
    pub display: String,
    pub module: ModId,
    pub generics: Vec<String>,
    pub is_ref: bool,
    pub is_enum: bool,
    pub fields: Vec<(String, Ty)>,
    /// `ref struct` fields written `x: ref T`: the IR field is `Ref(T)`, read through a deref.
    pub ref_fields: Vec<bool>,
    pub variants: Vec<(String, Vec<Ty>)>,
    pub methods: HashMap<String, FnId>,
    /// methods from `impl Trait[Args] for T`, overloaded by the trait arguments:
    /// `name -> [(trait, trait args, fn)]` (never also in `methods`)
    /// (the 4th field is the ADT-argument pattern of `impl Tr for W[int]`, empty for `impl Tr for W[T]`)
    pub gmethods: HashMap<String, Vec<GMethod>>,
    /// implemented traits with their type arguments (in the impl's own generics)
    /// (3rd field: ADT-argument pattern of a concrete `impl Tr for W[int]`, empty = any)
    pub traits: Vec<(TraitId, Vec<Ty>, Vec<Ty>)>,
    pub span: Span,
    /// span of each field (struct) / variant (enum)
    pub item_spans: Vec<Span>,
    /// `@c_type("Color")`: struct of an imported C header (Copy, POD).
    pub c_name: Option<String>,
    /// `@c_partial`: some C fields were dropped, so it cannot be built from Dungeon.
    pub c_partial: bool,
    /// C struct with no body: only usable as `ptr[X]`.
    pub opaque: bool,
    /// `@c_union`: a C union (built with exactly one field; fields are read in `unsafe:`).
    pub c_union: bool,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Bound {
    Ord,
    Eq,
    /// trait with its type arguments (in the declaring fn's generics): `U: From[int]`
    Trait(TraitId, Vec<Ty>),
}

pub struct ParamSig {
    pub name: String,
    pub mode: ParamMode,
    pub ty: Ty,
    pub span: Span,
}

pub struct FnDef {
    pub name: String,
    pub ir_name: String,
    pub module: ModId,
    pub decl: FnDecl,
    pub generics: Vec<(String, Vec<Bound>)>,
    pub params: Vec<ParamSig>,
    pub ret: Ty,
    pub extern_c: Option<String>,
    /// function of a C binding module (called with the C ABI; unsafe to call)
    pub c_abi: bool,
    /// `@c_varargs`: a C-ABI function that takes extra arguments after `params`
    pub c_varargs: bool,
    /// user function with an `unsafe:` block and no `@safe`: callable only inside `unsafe:`
    pub is_unsafe: bool,
    /// `@test fn name():` (run by `dg test`)
    pub is_test: bool,
    /// `@export_python` (an ordinary function unless built with `dg build --python`)
    pub export_python: bool,
    /// `@unchecked`: integer `+ - *` wrap instead of panicking (S3)
    pub unchecked: bool,
    pub no_panic: bool,
    /// names usable in the body that stand for types (`Self`, the trait's own parameters) in a
    /// default method instantiated for an impl
    pub aliases: Vec<(String, Ty)>,
}

/// `const NAME: T = <const expr>` of a binding/std module; inlined at each use.
pub struct ConstDef {
    pub name: String,
    pub ty: Ty,
    pub value: Expr,
}

pub struct TraitDef {
    pub name: String,
    pub module: ModId,
    pub generics: Vec<String>,
    pub methods: Vec<FnDecl>,
    /// bounds on each own type parameter: `trait Sum[T: Add]`
    pub bounds: Vec<Vec<Bound>>,
}

impl FnDef {
    pub fn is_c_global(&self) -> bool {
        self.extern_c.as_deref().is_some_and(|s| s.starts_with('&'))
    }

    pub fn takes_pointer_for(&self, param: &ParamSig, given: &Ty) -> bool {
        let access = self.extern_c.as_deref().and_then(dg_ir::c_access);
        let reads = access.is_some_and(|(verb, _)| verb == "get");
        let bytes = param.ty == Ty::Str && *given == Ty::Ptr(Box::new(Ty::Int(dg_ir::IntTy::U8)));
        self.c_abi && bytes
            || self.c_abi
                && (reads || param.mode == ParamMode::Inout)
                && matches!((&param.ty, given), (Ty::Adt(wanted, _), Ty::Ptr(g)) if matches!(**g, Ty::Adt(ref got, _) if got == wanted))
    }

    /// S7/S1: a std `@extern` shim (`*_raw`, `__*`) trusts its caller (bounds, NUL ends), so only std may call it.
    pub fn is_std_private(&self) -> bool {
        self.extern_c.is_some()
            && !self.c_abi
            && (self.name.ends_with("_raw") || self.name.starts_with("__"))
    }
}

pub struct Globals {
    pub modules: Vec<ModuleInfo>,
    pub adts: Vec<AdtDef>,
    pub fns: Vec<FnDef>,
    pub traits: Vec<TraitDef>,
    pub consts: Vec<ConstDef>,
    pub option: AdtId,
    pub result: AdtId,
    pub target: TargetInfo,
    /// what `Self` means while a signature is resolved (impl methods, trait method signatures)
    pub self_ty: std::cell::RefCell<Option<Ty>>,
    /// type names in scope while a default method is resolved/checked (see `FnDef.aliases`)
    pub alias: std::cell::RefCell<Vec<(String, Ty)>>,
    /// `Some` only for editor analysis (`analyze_with`): name uses resolved while collecting/checking.
    pub refs: std::cell::RefCell<Option<Vec<crate::RefInfo>>>,
}

pub fn passing_mode(f: &FnDecl, p: &Param) -> ParamMode {
    if f.is_async && p.mode == ParamMode::Borrow {
        ParamMode::Owned
    } else {
        p.mode
    }
}

pub fn call_result(f: &FnDecl, ret: Ty) -> Ty {
    if f.is_async {
        Ty::Task(Box::new(ret))
    } else {
        ret
    }
}

/// Dict keys: integers, bool, char, str.
pub fn valid_key(t: &Ty) -> bool {
    matches!(t, Ty::Int(_) | Ty::Bool | Ty::Char | Ty::Str)
}

pub fn key_error(span: Span, got: &str) -> Diag {
    Diag::error(
        span,
        format!("kiểu khóa của dict phải là số nguyên, bool, char hoặc str, nhận `{got}`"),
    )
    .help("dùng khóa kiểu `str` hoặc `int` (ví dụ ghép các phần thành chuỗi)")
}

pub fn unsupported(span: Span, what: &str, phase: u32) -> Diag {
    Diag::error(span, format!("{what} chưa hỗ trợ (giai đoạn {phase})"))
}

// ---------------------------------------------------------------- when

enum WVal {
    Str(String),
    Bool(bool),
}

pub fn eval_when(e: &Expr, t: &TargetInfo) -> Result<bool, Diag> {
    match eval_w(e, t)? {
        WVal::Bool(b) => Ok(b),
        WVal::Str(_) => Err(Diag::error(e.span, "điều kiện `when` phải là bool")
            .help("ví dụ: `when os == \"linux\":`")),
    }
}

fn eval_w(e: &Expr, t: &TargetInfo) -> Result<WVal, Diag> {
    let bad = || {
        Diag::error(
            e.span,
            "biểu thức `when` chỉ được dùng `os`, `arch`, chuỗi, `== != and or not`",
        )
        .help("ví dụ: `when os == \"windows\" and arch == \"x86_64\":`")
    };
    Ok(match &e.kind {
        ExprKind::Name(n) if n == "os" => WVal::Str(t.os.clone()),
        ExprKind::Name(n) if n == "arch" => WVal::Str(t.arch.clone()),
        ExprKind::Lit(Lit::Str(s)) => WVal::Str(s.clone()),
        ExprKind::Lit(Lit::Bool(b)) => WVal::Bool(*b),
        ExprKind::Unary(UnOp::Not, x) => match eval_w(x, t)? {
            WVal::Bool(b) => WVal::Bool(!b),
            _ => return Err(bad()),
        },
        ExprKind::Binary(op @ (BinOp::Eq | BinOp::Ne), a, b) => {
            for (n, l) in [(a, b), (b, a)] {
                if let (ExprKind::Name(n), ExprKind::Lit(Lit::Str(s))) = (&n.kind, &l.kind) {
                    let known: &[&str] = match n.as_str() {
                        "os" => &["linux", "windows", "macos", "wasi", "none"],
                        "arch" => &["x86_64", "aarch64", "riscv64", "wasm32"],
                        _ => &[],
                    };
                    if !known.is_empty() && !known.contains(&s.as_str()) {
                        return Err(Diag::error(
                            l.span,
                            format!("`{n}` không bao giờ bằng \"{s}\""),
                        )
                        .help(format!("giá trị hợp lệ: {}", known.join(", "))));
                    }
                }
            }
            match (eval_w(a, t)?, eval_w(b, t)?) {
                (WVal::Str(x), WVal::Str(y)) => WVal::Bool((x == y) == (*op == BinOp::Eq)),
                (WVal::Bool(x), WVal::Bool(y)) => WVal::Bool((x == y) == (*op == BinOp::Eq)),
                _ => return Err(bad()),
            }
        }
        ExprKind::Binary(op @ (BinOp::And | BinOp::Or), a, b) => {
            match (eval_w(a, t)?, eval_w(b, t)?) {
                (WVal::Bool(x), WVal::Bool(y)) => {
                    WVal::Bool(if *op == BinOp::And { x && y } else { x || y })
                }
                _ => return Err(bad()),
            }
        }
        _ => return Err(bad()),
    })
}

/// Flatten top-level `when` blocks whose condition holds for the target.
fn flatten<'a>(items: &'a [Item], t: &TargetInfo, out: &mut Vec<&'a Item>, diags: &mut Vec<Diag>) {
    for it in items {
        match &it.kind {
            ItemKind::When { cond, items } => match eval_when(cond, t) {
                Ok(true) => flatten(items, t, out, diags),
                Ok(false) => {}
                Err(d) => diags.push(d),
            },
            _ => out.push(it),
        }
    }
}

fn rust_name(i: &Import) -> &str {
    i.path.first().map_or("", |s| s.as_str())
}

pub const RUST_BINDING: &str = ".rs.h";

pub const CPP_BINDING: &str = ".dg.h";

fn cpp_header(i: &Import) -> String {
    format!("{}{CPP_BINDING}", i.path.first().map_or("", |s| s.as_str()))
}

pub fn c_imports(m: &Module, t: &TargetInfo) -> Vec<(String, Span)> {
    let mut flat = vec![];
    flatten(&m.items, t, &mut flat, &mut vec![]); // `when` errors are reported by `collect`
    flat.iter()
        .filter_map(|it| match &it.kind {
            ItemKind::Import(i) if i.kind == ImportKind::C => {
                Some((i.path.first().cloned().unwrap_or_default(), i.span))
            }
            ItemKind::Import(i) if i.kind == ImportKind::Rust => {
                Some((format!("{}{RUST_BINDING}", rust_name(i)), i.span))
            }
            ItemKind::Import(i) if i.kind == ImportKind::Cpp => Some((cpp_header(i), i.span)),
            _ => None,
        })
        .collect()
}

/// Spans of every `unsafe:` block in `b` (at any depth, including lambda bodies).
pub fn unsafe_spans(b: &Block, out: &mut Vec<Span>) {
    fn expr(e: &Expr, out: &mut Vec<Span>) {
        if let ExprKind::Lambda { body, .. } = &e.kind {
            unsafe_spans(body, out);
        }
        for c in crate::borrowck::children(e) {
            expr(c, out);
        }
    }
    for s in &b.stmts {
        match &s.kind {
            StmtKind::Unsafe(u) => {
                out.push(s.span);
                unsafe_spans(u, out);
            }
            StmtKind::Let { value: e, .. }
            | StmtKind::Expr(e)
            | StmtKind::Return(Some(e))
            | StmtKind::Contract(_, e) => expr(e, out),
            StmtKind::Assign { target, value, .. } => {
                expr(target, out);
                expr(value, out);
            }
            StmtKind::If { branches, else_ } => {
                for (c, b) in branches {
                    expr(c, out);
                    unsafe_spans(b, out);
                }
                if let Some(b) = else_ {
                    unsafe_spans(b, out);
                }
            }
            StmtKind::While { cond: e, body } | StmtKind::For { iter: e, body, .. } => {
                expr(e, out);
                unsafe_spans(body, out);
            }
            StmtKind::When { body, .. } => unsafe_spans(body, out),
            StmtKind::Match { scrut, arms } => {
                expr(scrut, out);
                for a in arms {
                    unsafe_spans(&a.body, out);
                }
            }
            StmtKind::Return(None) | StmtKind::Break | StmtKind::Continue | StmtKind::Pass => {}
        }
    }
}

/// `unsafe:` blocks in the functions and methods of a module, in source order (S6).
pub fn module_unsafe_spans(m: &Module) -> Vec<Span> {
    fn items(its: &[Item], out: &mut Vec<Span>) {
        for it in its {
            match &it.kind {
                ItemKind::Fn(f) => f.body.iter().for_each(|b| unsafe_spans(b, out)),
                ItemKind::Impl(i) => items(&i.methods, out),
                ItemKind::Trait(t) => t
                    .methods
                    .iter()
                    .flat_map(|f| &f.body)
                    .for_each(|b| unsafe_spans(b, out)),
                ItemKind::When { items: its, .. } => items(its, out),
                _ => {}
            }
        }
    }
    let mut out = vec![];
    items(&m.items, &mut out);
    out.sort_by_key(|s| s.lo);
    out
}

fn has_unsafe(b: &Block) -> bool {
    let mut v = vec![];
    unsafe_spans(b, &mut v);
    !v.is_empty()
}

/// Non-std `import a.b` of the module whose `when` conditions hold: (path, import span).
pub fn user_imports(m: &Module, t: &TargetInfo) -> Vec<(Vec<String>, Span)> {
    let mut flat = vec![];
    flatten(&m.items, t, &mut flat, &mut vec![]);
    flat.iter()
        .filter_map(|it| match &it.kind {
            ItemKind::Import(i) if i.kind == ImportKind::Module && i.path[0] != "std" => {
                Some((i.path.clone(), i.span))
            }
            _ => None,
        })
        .collect()
}

pub fn py_imports(m: &Module, t: &TargetInfo) -> Vec<(Option<String>, Span)> {
    let mut flat = vec![];
    flatten(&m.items, t, &mut flat, &mut vec![]);
    flat.iter()
        .filter_map(|it| match &it.kind {
            ItemKind::Import(i) if i.kind == ImportKind::Py => {
                Some((i.path.first().cloned(), i.span))
            }
            ItemKind::Import(i) if i.path == ["std", "python"] => Some((None, i.span)),
            _ => None,
        })
        .collect()
}

/// `import std.x` targets mentioned anywhere in the module (std modules to load).
pub fn std_imports(m: &Module) -> Vec<String> {
    fn go(items: &[Item], out: &mut Vec<String>) {
        for it in items {
            match &it.kind {
                ItemKind::Import(i)
                    if i.kind == ImportKind::Module && i.path.len() == 2 && i.path[0] == "std" =>
                {
                    out.push(i.path[1].clone())
                }
                ItemKind::When { items, .. } => go(items, out),
                _ => {}
            }
        }
    }
    let mut v = vec![];
    go(&m.items, &mut v);
    v
}

// ---------------------------------------------------------------- collection

/// Embedded std modules that exist.
pub const STD_MODULES: &[&str] = &["fs", "thread", "task"];

/// `mods`: (name, module, is a C binding); C binding modules are named by their header.
pub fn collect(
    mods: &[(String, &Module, ModKind)],
    mut c_skipped: HashMap<String, crate::CSkipped>,
    target: &TargetInfo,
    diags: &mut Vec<Diag>,
    collect_refs: bool,
) -> Globals {
    let mut g = Globals {
        refs: std::cell::RefCell::new(collect_refs.then(Vec::new)),
        modules: vec![],
        adts: vec![],
        fns: vec![],
        traits: vec![],
        consts: vec![],
        option: 0,
        result: 0,
        target: target.clone(),
        self_ty: Default::default(),
        alias: Default::default(),
    };
    let flat: Vec<Vec<&Item>> = mods
        .iter()
        .map(|(_, m, _)| {
            let mut v = vec![];
            flatten(&m.items, target, &mut v, diags);
            v
        })
        .collect();
    for (name, _, kind) in mods {
        g.modules.push(ModuleInfo {
            name: name.clone(),
            scope: HashMap::new(),
            c_header: (*kind == ModKind::C).then(|| name.clone()),
            c_skipped: c_skipped.remove(name).unwrap_or_default(),
            bare: vec![],
            user: *kind == ModKind::User,
        });
    }
    // std and C bindings may use `@extern`, `@c_type`, `@c_partial`, `const`, bodiless structs
    let std_flags: Vec<bool> = (0..mods.len())
        .map(|m| m != MAIN && mods[m].2 != ModKind::User)
        .collect();
    let is_std = |m: ModId| std_flags[m];
    let mut const_items: Vec<(ConstId, ModId, &TypeExpr)> = vec![];
    // pass A: names
    let mut adt_decls: Vec<(AdtId, &Item)> = vec![];
    let mut fn_items: Vec<(ModId, &Item)> = vec![];
    let mut impls: Vec<(ModId, &ImplDecl)> = vec![];
    let mut trait_decls: Vec<(TraitId, ModId, &TraitDecl)> = vec![];
    for (mid, items) in flat.iter().enumerate() {
        for it in items {
            match &it.kind {
                ItemKind::Import(imp) => import(&mut g, mid, imp, diags),
                ItemKind::Const { .. } if !is_std(mid) => diags.push(
                    Diag::error(
                        it.span,
                        "`const` chưa hỗ trợ trong mã Dungeon (chỉ có trong binding C)",
                    )
                    .help("dùng một hàm trả về giá trị, hoặc `let` bên trong hàm"),
                ),
                ItemKind::Const { name, ty, value } => {
                    let id = g.consts.len();
                    g.consts.push(ConstDef {
                        name: name.clone(),
                        ty: Ty::Err,
                        value: value.clone(),
                    });
                    declare(&mut g, mid, name, ItemRef::Const(id), it.span, diags);
                    const_items.push((id, mid, ty));
                }
                ItemKind::Fn(_) => fn_items.push((mid, it)),
                ItemKind::Struct(s) => {
                    let mut c_name = None;
                    let mut c_partial = false;
                    let mut c_union = false;
                    for a in &it.attrs {
                        if !matches!(a.name.as_str(), "c_type" | "c_partial" | "c_union") {
                            continue;
                        }
                        if !is_std(mid) {
                            diags.push(
                                Diag::error(
                                    a.span,
                                    format!("`@{}` chỉ dùng trong binding C sinh tự động", a.name),
                                )
                                .help("nhập kiểu C bằng `import c \"x.h\"`"),
                            );
                        } else if a.name == "c_partial" {
                            c_partial = true;
                        } else if a.name == "c_union" {
                            c_union = true;
                        } else if let Some(ExprKind::Lit(Lit::Str(n))) =
                            a.args.first().map(|e| &e.kind)
                        {
                            c_name = Some(n.clone());
                        } else {
                            diags.push(Diag::error(a.span, "cần tên kiểu C: `@c_type(\"X\")`"));
                        }
                    }
                    if s.fields.is_empty() && c_name.is_none() {
                        diags.push(
                            Diag::error(s.span, format!("struct `{}` thiếu thân", s.name))
                                .help("thêm `:` và các field thụt lề 4 dấu cách, ví dụ `x: int`"),
                        );
                    }
                    let id = g.adts.len();
                    g.adts.push(AdtDef {
                        name: s.name.clone(),
                        display: qual(&g, mid, &s.name),
                        module: mid,
                        generics: s.generics.iter().map(|g| g.name.clone()).collect(),
                        is_ref: s.is_ref,
                        is_enum: false,
                        fields: vec![],
                        ref_fields: s.fields.iter().map(|f| f.is_ref).collect(),
                        variants: vec![],
                        methods: HashMap::new(),
                        gmethods: HashMap::new(),
                        traits: vec![],
                        span: s.span,
                        item_spans: s.fields.iter().map(|f| f.span).collect(),
                        opaque: c_name.is_some() && s.fields.is_empty() && !c_partial,
                        c_name,
                        c_partial,
                        c_union,
                    });
                    declare(&mut g, mid, &s.name, ItemRef::Adt(id), s.span, diags);
                    adt_decls.push((id, it));
                }
                ItemKind::Enum(e) => {
                    let id = g.adts.len();
                    g.adts.push(AdtDef {
                        name: e.name.clone(),
                        display: qual(&g, mid, &e.name),
                        module: mid,
                        generics: e.generics.iter().map(|g| g.name.clone()).collect(),
                        is_ref: false,
                        is_enum: true,
                        fields: vec![],
                        ref_fields: vec![],
                        variants: vec![],
                        methods: HashMap::new(),
                        gmethods: HashMap::new(),
                        traits: vec![],
                        span: e.span,
                        item_spans: e.variants.iter().map(|v| v.span).collect(),
                        c_name: None,
                        c_partial: false,
                        opaque: false,
                        c_union: false,
                    });
                    if mid == PRELUDE && e.name == "Option" {
                        g.option = id;
                    }
                    if mid == PRELUDE && e.name == "Result" {
                        g.result = id;
                    }
                    declare(&mut g, mid, &e.name, ItemRef::Adt(id), e.span, diags);
                    adt_decls.push((id, it));
                }
                ItemKind::Trait(t) => {
                    let marked = t.methods.iter().flat_map(|m| &m.attrs);
                    for a in marked.filter(|a| a.name == "no_panic") {
                        diags.push(
                            Diag::error(a.span, "`@no_panic` không dùng được cho method của trait")
                                .help("đặt `@no_panic` trước method trong từng `impl`"),
                        );
                    }
                    let id = g.traits.len();
                    g.traits.push(TraitDef {
                        name: t.name.clone(),
                        module: mid,
                        generics: t.generics.iter().map(|g| g.name.clone()).collect(),
                        methods: t.methods.clone(),
                        bounds: vec![],
                    });
                    declare(&mut g, mid, &t.name, ItemRef::Trait(id), t.span, diags);
                    trait_decls.push((id, mid, t));
                }
                ItemKind::Impl(i) => impls.push((mid, i)),
                ItemKind::When { .. } => unreachable!(),
            }
        }
    }
    // pass B: ADT bodies
    for (id, it) in &adt_decls {
        let mid = g.adts[*id].module;
        let gens = g.adts[*id].generics.clone();
        match &it.kind {
            ItemKind::Struct(s) => {
                let mut fields: Vec<(String, Ty)> = vec![];
                for f in &s.fields {
                    if fields.iter().any(|(n, _)| *n == f.name) {
                        diags.push(Diag::error(
                            f.span,
                            format!("field `{}` bị khai báo hai lần", f.name),
                        ));
                    }
                    let t = g.resolve_ty(&f.ty, mid, &gens, diags);
                    if f.is_ref && !s.is_ref {
                        diags.push(
                            Diag::error(f.span, "field `ref` chỉ dùng được trong `ref struct`")
                                .help(format!("đổi thành `ref struct {}`", s.name)),
                        );
                    }
                    if !s.is_ref {
                        g.check_no_ref(&t, f.ty.span(), &s.name, diags);
                    }
                    fields.push((f.name.clone(), t));
                }
                g.adts[*id].fields = fields;
            }
            ItemKind::Enum(e) => {
                let mut vs: Vec<(String, Vec<Ty>)> = vec![];
                for v in &e.variants {
                    if vs.iter().any(|(n, _)| *n == v.name) {
                        diags.push(Diag::error(
                            v.span,
                            format!("variant `{}` bị khai báo hai lần", v.name),
                        ));
                    }
                    let tys: Vec<Ty> = v
                        .fields
                        .iter()
                        .map(|t| g.resolve_ty(t, mid, &gens, diags))
                        .collect();
                    for (t, te) in tys.iter().zip(&v.fields) {
                        g.check_no_ref(t, te.span(), &e.name, diags);
                    }
                    vs.push((v.name.clone(), tys));
                }
                g.adts[*id].variants = vs;
            }
            _ => unreachable!(),
        }
    }
    for a in 0..g.adts.len() {
        g.check_recursive(a, diags);
    }
    for (id, mid, te) in const_items {
        let t = g.resolve_ty(te, mid, &[], diags);
        if !t.is_err() {
            if let Err(d) = g.check_const(&g.consts[id].value, &t, mid) {
                diags.push(d);
            }
        }
        g.consts[id].ty = t;
    }
    // pass C: functions
    for (mid, it) in fn_items {
        let ItemKind::Fn(f) = &it.kind else {
            unreachable!()
        };
        let id = g.add_fn(mid, f, &it.attrs, None, &[], vec![], is_std(mid), diags);
        declare(&mut g, mid, &f.name, ItemRef::Fn(id), f.span, diags);
    }
    // trait method signatures are checked once here (impls and bound calls resolve them again)
    for (id, tmod, t) in &trait_decls {
        let n = g.traits[*id].generics.len() as u32;
        let tgens = g.traits[*id].generics.clone();
        let bs: Vec<Vec<Bound>> = t
            .generics
            .iter()
            .map(|gp| {
                gp.bounds
                    .iter()
                    .filter_map(|b| g.resolve_bound(b, *tmod, &tgens, diags))
                    .collect()
            })
            .collect();
        g.traits[*id].bounds = bs;
        *g.self_ty.borrow_mut() = Some(Ty::Param(n));
        for m in &t.methods {
            for p in &m.params {
                if let Some(te) = &p.ty {
                    g.resolve_param_ty(te, *tmod, &tgens, diags, p.mode);
                }
            }
            if let Some(te) = &m.ret {
                g.resolve_ty(te, *tmod, &tgens, diags);
            }
        }
        *g.self_ty.borrow_mut() = None;
    }
    // (span, trait, trait args, written impl target) of every impl: bounds of the trait's own
    // parameters are checked once all impls are known
    let mut impl_bounds: Vec<(Span, TraitId, Vec<Ty>)> = vec![];
    for (mid, imp) in impls {
        let Some((adt, impl_gens, pat)) = g.impl_target(mid, imp, diags) else {
            continue;
        };
        let own = Ty::Adt(
            adt,
            if pat.is_empty() {
                (0..impl_gens.len() as u32).map(Ty::Param).collect()
            } else {
                pat.clone()
            },
        );
        let own_name = if pat.is_empty() {
            g.adts[adt].display.clone()
        } else {
            g.ty_name(&own)
        };
        let tr: Option<(TraitId, Vec<Ty>)> = match &imp.trait_ {
            None => None,
            Some(TypeExpr::Named { path, args, span }) => match g.lookup_item(mid, path, *span) {
                Some(ItemRef::Trait(t)) => {
                    let want = g.traits[t].generics.len();
                    if args.len() != want {
                        diags.push(Diag::error(
                            *span,
                            format!(
                                "trait `{}` cần {want} tham số kiểu, nhận {}",
                                g.traits[t].name,
                                args.len()
                            ),
                        ));
                        continue;
                    }
                    let targs = args
                        .iter()
                        .map(|a| g.resolve_ty(a, mid, &impl_gens, diags))
                        .collect();
                    Some((t, targs))
                }
                _ => {
                    diags.push(Diag::error(
                        *span,
                        format!("không tìm thấy trait `{}`", path.join(".")),
                    ));
                    continue;
                }
            },
            Some(t) => {
                diags.push(Diag::error(t.span(), "cần tên trait"));
                continue;
            }
        };
        let generic = tr
            .as_ref()
            .is_some_and(|(t, _)| !g.traits[*t].generics.is_empty());
        // methods kept apart from `methods`, chosen by trait arguments / the receiver's arguments
        let routed = generic || !pat.is_empty();
        let shown = tr.as_ref().map(|(t, targs)| g.trait_shown(*t, targs));
        if let (Some((t, targs)), Some(shown)) = (&tr, &shown) {
            // coherence: no other impl of this trait may apply to a type this one applies to
            let clash = g.adts[adt]
                .traits
                .iter()
                .find(|(tt, ta, pp)| tt == t && args_overlap(ta, targs) && args_overlap(pp, &pat))
                .cloned();
            if let Some((_, ta, pp)) = clash {
                let same = ta == *targs && pp == pat;
                let msg = if same {
                    format!("`{shown}` đã được impl cho `{own_name}`")
                } else {
                    let prev_own = if pp.is_empty() {
                        g.adts[adt].display.clone()
                    } else {
                        g.ty_name(&Ty::Adt(adt, pp.clone()))
                    };
                    format!(
                        "`impl {shown} for {own_name}` chồng lấn với impl `{}` cho `{prev_own}` đã có",
                        g.trait_shown(*t, &ta)
                    )
                };
                let mut d = Diag::error(imp.span, msg);
                if !same {
                    d = d.help("hai impl của cùng trait không được áp dụng cho cùng một kiểu; bỏ một trong hai, hoặc đổi đối số kiểu của trait");
                }
                diags.push(d);
                continue;
            }
            impl_bounds.push((imp.span, *t, targs.clone()));
        }
        let mut names: Vec<(String, Span, FnId)> = vec![];
        for m in &imp.methods {
            let ItemKind::Fn(f) = &m.kind else {
                diags.push(Diag::error(m.span, "trong `impl` chỉ khai báo được `fn`"));
                continue;
            };
            let id = g.add_fn(
                mid,
                f,
                &m.attrs,
                Some((adt, own.clone())),
                &impl_gens,
                vec![],
                is_std(mid),
                diags,
            );
            let prev = if routed {
                // overloaded by trait arguments: kept apart from `methods`
                let dup = names.iter().find(|(n, ..)| *n == f.name).map(|x| x.2);
                let prev = dup.or_else(|| g.adts[adt].methods.get(&f.name).copied());
                if prev.is_none() {
                    let (t, targs) = tr.clone().unwrap();
                    g.adts[adt]
                        .gmethods
                        .entry(f.name.clone())
                        .or_default()
                        .push((t, targs, id, pat.clone()));
                }
                prev
            } else {
                let other = g.adts[adt]
                    .gmethods
                    .get(&f.name)
                    .and_then(|v| v.first())
                    .map(|x| x.2);
                g.adts[adt].methods.insert(f.name.clone(), id).or(other)
            };
            names.push((f.name.clone(), f.span, id));
            if let Some(prev) = prev {
                diags.push(
                    Diag::error(
                        f.span,
                        format!("kiểu `{}` đã có method `{}`", g.adts[adt].display, f.name),
                    )
                    .note(g.fns[prev].decl.span, "khai báo trước ở đây"),
                );
            }
            if let Some((t, _)) = &tr {
                if !g.traits[*t].methods.iter().any(|tm| tm.name == f.name) {
                    diags.push(Diag::error(
                        f.span,
                        format!(
                            "method `{}` không có trong trait `{}`",
                            f.name, g.traits[*t].name
                        ),
                    ));
                }
            }
        }
        if let Some((t, targs)) = tr {
            let tmod = g.traits[t].module;
            let shown = shown.unwrap();
            for tm in g.traits[t].methods.clone() {
                match names.iter().find(|(n, ..)| *n == tm.name) {
                    // default method: instantiated for this impl; `Self` and the trait's own
                    // parameters are fixed by the impl, the impl's own generics are hidden
                    None if tm.body.is_some() => {
                        let mut al: Vec<(String, Ty)> = g.traits[t]
                            .generics
                            .iter()
                            .cloned()
                            .zip(targs.iter().cloned())
                            .collect();
                        al.push(("Self".to_string(), own.clone()));
                        let hidden: Vec<String> =
                            impl_gens.iter().map(|n| format!("'{n}")).collect();
                        let id = g.add_fn(
                            tmod,
                            &tm,
                            &tm.attrs,
                            Some((adt, own.clone())),
                            &hidden,
                            al,
                            is_std(tmod),
                            diags,
                        );
                        if routed {
                            if let Some(prev) = g.adts[adt].methods.get(&tm.name).copied() {
                                diags.push(
                                    Diag::error(
                                        imp.span,
                                        format!(
                                            "kiểu `{}` đã có method `{}` (method mặc định của `{shown}`)",
                                            g.adts[adt].display, tm.name
                                        ),
                                    )
                                    .note(g.fns[prev].decl.span, "khai báo trước ở đây"),
                                );
                            }
                            g.adts[adt]
                                .gmethods
                                .entry(tm.name.clone())
                                .or_default()
                                .push((t, targs.clone(), id, pat.clone()));
                        } else {
                            g.adts[adt].methods.insert(tm.name.clone(), id);
                        }
                    }
                    None => diags.push(
                        Diag::error(
                            imp.span,
                            format!("`impl {shown} for {own_name}` thiếu method `{}`", tm.name),
                        )
                        .note(tm.span, "khai báo trong trait ở đây"),
                    ),
                    Some((_, sp, fid)) => {
                        let fid = *fid;
                        if g.fns[fid].decl.params.len() != tm.params.len() {
                            diags.push(
                                Diag::error(
                                    *sp,
                                    format!(
                                        "method `{}` phải có {} tham số như trong trait",
                                        tm.name,
                                        tm.params.len()
                                    ),
                                )
                                .note(tm.span, "khai báo trong trait ở đây"),
                            );
                        } else if tm.is_async && !g.fns[fid].decl.is_async {
                            diags.push(
                                Diag::error(
                                    *sp,
                                    format!(
                                        "method `{}` phải là `async fn` như trong trait",
                                        tm.name
                                    ),
                                )
                                .note(tm.span, "khai báo trong trait ở đây"),
                            );
                        } else if generic {
                            g.check_impl_sig(t, &targs, &own, &tm, fid, &shown, *sp, diags);
                        }
                    }
                }
            }
            g.adts[adt].traits.push((t, targs, pat));
        }
    }
    // bounds on the trait's own parameters: `trait Sum[T: Num]` -> `impl Sum[X] for ..` needs `X: Num`
    for (span, t, targs) in impl_bounds {
        g.check_trait_arg_bounds(span, t, &targs, &[], diags);
    }
    for f in 0..g.fns.len() {
        let gens = g.fns[f].generics.clone();
        let span = g.fns[f].decl.span;
        for (_, bs) in &gens {
            for b in bs {
                if let Bound::Trait(t, ta) = b {
                    g.check_trait_arg_bounds(span, *t, ta, &gens, diags);
                }
            }
        }
    }
    g
}

fn qual(g: &Globals, mid: ModId, name: &str) -> String {
    // C names are global in C: `Color`, `InitWindow`
    if mid == MAIN || mid == PRELUDE || g.modules[mid].c_header.is_some() {
        name.to_string()
    } else {
        format!("{}.{}", g.modules[mid].name, name)
    }
}

fn declare(g: &mut Globals, mid: ModId, name: &str, r: ItemRef, span: Span, diags: &mut Vec<Diag>) {
    if let Some((_, prev)) = g.modules[mid].scope.get(name) {
        diags.push(
            Diag::error(span, format!("tên `{name}` đã được khai báo"))
                .note(*prev, "khai báo trước ở đây"),
        );
        return;
    }
    if mid != PRELUDE && g.modules[PRELUDE].scope.contains_key(name) {
        diags.push(Diag::error(
            span,
            format!("tên `{name}` trùng với kiểu có sẵn"),
        ));
        return;
    }
    g.modules[mid].scope.insert(name.to_string(), (r, span));
}

fn import(g: &mut Globals, mid: ModId, imp: &Import, diags: &mut Vec<Diag>) {
    let poison = |g: &mut Globals, name: &str| {
        g.modules[mid]
            .scope
            .entry(name.to_string())
            .or_insert((ItemRef::Poisoned, imp.span));
    };
    let stem = |s: &str| {
        s.rsplit('/')
            .next()
            .unwrap_or(s)
            .split('.')
            .next()
            .unwrap_or(s)
            .to_string()
    };
    match imp.kind {
        ImportKind::Module => {
            let local = imp
                .alias
                .clone()
                .unwrap_or_else(|| imp.path.last().cloned().unwrap_or_default());
            let full = imp.path.join(".");
            if imp.path.len() == 2 && imp.path[0] == "std" {
                if imp.path[1] == "thread" && g.target.arch == "wasm32" && g.modules[mid].user {
                    let place = if g.target.os == "none" {
                        "js"
                    } else {
                        "wasm32"
                    };
                    diags.push(Diag::error(
                        imp.span,
                        format!("`std.thread` không có trên {place}"),
                    ));
                    poison(g, &local);
                    return;
                }
                if let Some(m) = g
                    .modules
                    .iter()
                    .position(|m| m.name == imp.path[1] && !m.user && m.c_header.is_none())
                {
                    if m != MAIN && m != PRELUDE && !g.modules[m].user {
                        g.modules[mid]
                            .scope
                            .insert(local, (ItemRef::Module(m), imp.span));
                        return;
                    }
                }
                diags.push(
                    Diag::error(imp.span, format!("thư viện chuẩn không có module `{full}`")).help(
                        format!(
                            "các module có sẵn: {}",
                            STD_MODULES
                                .iter()
                                .map(|m| format!("std.{m}"))
                                .collect::<Vec<_>>()
                                .join(", ")
                        ),
                    ),
                );
            } else if imp.path[0] == "std" {
                diags.push(Diag::error(
                    imp.span,
                    format!("thư viện chuẩn không có module `{full}`"),
                ));
            } else if let Some(m) = g.modules.iter().position(|m| m.user && m.name == full) {
                g.modules[mid]
                    .scope
                    .insert(local, (ItemRef::Module(m), imp.span));
                return;
            }
            // a user module that failed to load was reported where it is loaded (lib.rs)
            poison(g, &local);
        }
        ImportKind::C | ImportKind::Cpp | ImportKind::Rust => {
            let (header, alias) = match imp.kind {
                ImportKind::Rust => {
                    let direct = format!("{}{RUST_BINDING}", rust_name(imp));
                    let is_direct = |m: &ModuleInfo| m.c_header.as_ref() == Some(&direct);
                    let header = match g.modules.iter().any(is_direct) {
                        true => direct,
                        false => format!("{}.h", rust_name(imp)),
                    };
                    let own = rust_name(imp).rsplit('/').next().unwrap_or("");
                    let alias = imp.alias.clone().unwrap_or(own.replace('-', "_"));
                    (header, Some(alias))
                }
                ImportKind::Cpp => (cpp_header(imp), imp.alias.clone()),
                _ => (
                    imp.path.first().cloned().unwrap_or_default(),
                    imp.alias.clone(),
                ),
            };
            let found = g
                .modules
                .iter()
                .position(|m| m.c_header.as_deref() == Some(header.as_str()));
            match (found, &alias) {
                (Some(m), Some(a)) => {
                    g.modules[mid]
                        .scope
                        .insert(a.clone(), (ItemRef::Module(m), imp.span));
                }
                (Some(m), None) => g.modules[mid].bare.push(m),
                // the failed import was reported where the header was read (lib.rs)
                (None, a) => poison(g, &a.clone().unwrap_or_else(|| stem(&header))),
            }
        }
        ImportKind::Py => {
            let path = imp.path.first().cloned().unwrap_or_default();
            let module = format!("py:{path}");
            let local = imp.alias.clone().unwrap_or(path);
            if local.contains('.') {
                diags.push(Diag::error(
                    imp.span,
                    format!(
                        "module Python có dấu chấm cần tên ngắn: `import py \"{local}\" as ten`"
                    ),
                ));
                return;
            }
            match g.modules.iter().position(|m| m.name == module) {
                Some(m) => {
                    let item = (ItemRef::Module(m), imp.span);
                    g.modules[mid].scope.insert(local, item);
                }
                None => poison(g, &local),
            }
        }
    }
}

/// Field index of argument `i` of a const C struct literal (named or positional).
pub fn const_field(ad: &AdtDef, i: usize, arg: &Arg) -> Option<usize> {
    match &arg.name {
        Some(n) => ad.fields.iter().position(|(f, _)| f == n),
        None => (i < ad.fields.len()).then_some(i),
    }
}

impl Globals {
    /// Records that `span` names `name`, declared at `def` (editor features; no-op in builds).
    /// `first`: the name is the first occurrence inside `span`; else the last (`a.b` -> `b`).
    pub fn note_ref(
        &self,
        span: Span,
        name: &str,
        def: Span,
        first: bool,
        parent: Option<(String, Span)>,
    ) {
        if let Some(v) = self.refs.borrow_mut().as_mut() {
            v.push(crate::RefInfo {
                span,
                name: name.to_string(),
                def,
                first,
                parent,
            });
        }
    }

    pub fn note_module(&self, mid: ModId, name: &str, span: Span) {
        if let Some(ItemRef::Module(_)) = self.lookup(mid, name) {
            if let Some(def) = self.lookup_span(mid, name) {
                self.note_ref(span, name, def, true, None);
            }
        }
    }

    fn lookup_item(&self, mid: ModId, path: &[String], span: Span) -> Option<ItemRef> {
        let (item, def) = match path {
            [n] => (self.lookup(mid, n)?, self.lookup_span(mid, n)),
            [m, n] => {
                let ItemRef::Module(id) = self.lookup(mid, m)? else {
                    return None;
                };
                self.note_module(mid, m, span);
                let (item, def) = self.modules[id].scope.get(n)?;
                (*item, Some(*def))
            }
            _ => return None,
        };
        if let Some(def) = def {
            self.note_ref(span, path.last()?, def, true, None);
        }
        Some(item)
    }

    /// Declaration span of the item `name` in scope of `mid` (like `lookup`).
    pub fn lookup_span(&self, mid: ModId, name: &str) -> Option<Span> {
        self.modules[mid]
            .scope
            .get(name)
            .or_else(|| self.modules[PRELUDE].scope.get(name))
            .map(|(_, s)| *s)
    }

    /// Own items, then the prelude, then C bindings imported without alias.
    pub fn lookup(&self, mid: ModId, name: &str) -> Option<ItemRef> {
        self.modules[mid]
            .scope
            .get(name)
            .or_else(|| self.modules[PRELUDE].scope.get(name))
            .or_else(|| {
                self.modules[mid]
                    .bare
                    .iter()
                    .find_map(|m| self.modules[*m].scope.get(name))
            })
            .map(|(r, _)| *r)
    }

    pub fn unusable_c_name(&self, mid: ModId, name: &str, span: Span) -> Option<Diag> {
        let own = self.modules[mid].c_header.is_some().then_some(mid);
        own.iter()
            .chain(&self.modules[mid].bare)
            .find_map(|m| self.unusable_in(*m, name, span))
    }

    fn unusable_in(&self, header: ModId, name: &str, span: Span) -> Option<Diag> {
        let m = &self.modules[header];
        let (why, fix) = m.c_skipped.get(name)?;
        let header = crate::header_shown(m.c_header.as_deref().unwrap_or(&m.name));
        Some(
            Diag::error(
                span,
                format!("`{name}` của {header} không dùng được từ Dungeon: {why}"),
            )
            .help(fix),
        )
    }

    pub fn unusable_member(&self, a: AdtId, name: &str, span: Span) -> Option<Diag> {
        let ad = &self.adts[a];
        self.unusable_in(ad.module, &format!("{}.{name}", ad.name), span)
    }

    pub fn unusable_c_field(&self, a: AdtId, field: &str, span: Span) -> Option<Diag> {
        let ad = &self.adts[a];
        self.unusable_member(a, field, span).or_else(|| {
            let (why, fix) = self.c_limit(a)?;
            let msg = format!(
                "không đọc được field `{field}` của struct C `{}`: {why}",
                ad.name
            );
            Some(Diag::error(span, msg).help(fix))
        })
    }

    pub fn dropped_c_fields(&self, a: AdtId) -> String {
        let ad = &self.adts[a];
        let prefix = format!("{}.", ad.name);
        self.modules[ad.module]
            .c_skipped
            .iter()
            .filter_map(|(name, (why, _))| {
                Some(format!("`{}` ({why})", name.strip_prefix(&prefix)?))
            })
            .collect::<Vec<_>>()
            .join(", ")
    }

    pub fn c_limit(&self, a: AdtId) -> Option<&(String, String)> {
        let ad = &self.adts[a];
        self.modules[ad.module].c_skipped.get(&ad.name)
    }

    /// Copy types: see `types::is_copy`, plus C structs (POD).
    pub fn is_copy(&self, t: &Ty) -> bool {
        is_copy(t) || matches!(t, Ty::Adt(a, _) if self.adts[*a].c_name.is_some())
    }

    /// A `const` value: literal, negated number literal, or a C struct literal of const
    /// values (the generated binding only writes these).
    fn check_const(&self, e: &Expr, t: &Ty, mid: ModId) -> Result<(), Diag> {
        let ok = match (&e.kind, t) {
            (ExprKind::Lit(Lit::Int(v)), Ty::Int(i)) => *v as i128 <= int_range(*i).1,
            (ExprKind::Unary(UnOp::Neg, x), Ty::Int(i)) => {
                matches!(x.kind, ExprKind::Lit(Lit::Int(v)) if -(v as i128) >= int_range(*i).0)
            }
            (ExprKind::Lit(Lit::Int(_) | Lit::Float(_)), Ty::Float(_)) => true,
            (ExprKind::Unary(UnOp::Neg, x), Ty::Float(_)) => {
                matches!(x.kind, ExprKind::Lit(Lit::Int(_) | Lit::Float(_)))
            }
            (ExprKind::Lit(Lit::Str(_)), Ty::Str) | (ExprKind::Lit(Lit::Bool(_)), Ty::Bool) => true,
            (ExprKind::List(es), Ty::Array(el, n)) if es.len() == *n as usize => {
                for x in es {
                    self.check_const(x, el, mid)?;
                }
                true
            }
            (ExprKind::Call { callee, args }, Ty::Adt(a, _)) => {
                let ad = &self.adts[*a];
                let same = matches!(&callee.kind, ExprKind::Name(n)
                    if self.lookup(mid, n) == Some(ItemRef::Adt(*a)));
                if !same || ad.c_name.is_none() || args.len() != ad.fields.len() {
                    false
                } else {
                    for (i, arg) in args.iter().enumerate() {
                        let k = const_field(ad, i, arg);
                        let Some(k) = k else {
                            return Err(Diag::error(arg.span, "field không hợp lệ trong hằng"));
                        };
                        self.check_const(&arg.value, &ad.fields[k].1, mid)?;
                    }
                    true
                }
            }
            _ => false,
        };
        if ok {
            Ok(())
        } else {
            Err(Diag::error(
                e.span,
                format!("giá trị hằng không hợp lệ cho kiểu `{}`", self.ty_name(t)),
            )
            .help("hằng chỉ gồm literal, số âm, hoặc struct C tạo từ các hằng"))
        }
    }

    /// Enum variants nameable bare from module `mid` (own enums + prelude).
    pub fn bare_variants(&self, mid: ModId, name: &str) -> Vec<(AdtId, usize)> {
        let mut out = vec![];
        for (i, a) in self.adts.iter().enumerate() {
            if a.is_enum && (a.module == mid || a.module == PRELUDE) {
                if let Some(k) = a.variants.iter().position(|(n, _)| n == name) {
                    out.push((i, k));
                }
            }
        }
        out
    }

    pub fn visible_names(&self, mid: ModId) -> Vec<String> {
        let mut v: Vec<String> = self.modules[mid]
            .scope
            .keys()
            .chain(self.modules[PRELUDE].scope.keys())
            .cloned()
            .collect();
        for a in &self.adts {
            if a.is_enum && (a.module == mid || a.module == PRELUDE) {
                v.extend(a.variants.iter().map(|(n, _)| n.clone()));
            }
        }
        v
    }

    pub fn ty_name(&self, t: &Ty) -> String {
        self.ty_name_g(t, &[])
    }

    /// Like `ty_name`, showing generic parameters by name.
    pub fn ty_name_g(&self, t: &Ty, gens: &[String]) -> String {
        let n = |t: &Ty| self.ty_name_g(t, gens);
        match t {
            Ty::Param(i) => gens.get(*i as usize).cloned().unwrap_or_else(|| "_".into()),
            Ty::Var(_) | Ty::Err => "_".into(),
            Ty::Unit => "()".into(),
            Ty::Never => "never".into(),
            Ty::Bool => "bool".into(),
            Ty::Char => "char".into(),
            Ty::Str => "str".into(),
            Ty::Int(i) => int_name(*i).into(),
            Ty::Float(dg_ir::FloatTy::F64) => "float".into(),
            Ty::Float(dg_ir::FloatTy::F32) => "f32".into(),
            Ty::List(e) => format!("list[{}]", n(e)),
            Ty::Ptr(e) => format!("ptr[{}]", n(e)),
            Ty::Array(e, k) => format!("array[{}, {k}]", n(e)),
            Ty::Dict(k, v) => format!("dict[{}, {}]", n(k), n(v)),
            Ty::CFn(ps, r) => {
                let ps: Vec<String> = ps.iter().map(n).collect();
                match **r {
                    Ty::Unit => format!("cfn({})", ps.join(", ")),
                    _ => format!("cfn({}) -> {}", ps.join(", "), n(r)),
                }
            }
            Ty::Fn(ps, r) | Ty::Clo(ps, r, _) => {
                let ps: Vec<String> = ps.iter().map(n).collect();
                let send = if matches!(t, Ty::Clo(.., true)) {
                    " + Send"
                } else {
                    ""
                };
                match **r {
                    Ty::Unit => format!("fn({}){send}", ps.join(", ")),
                    _ => format!("fn({}) -> {}{send}", ps.join(", "), n(r)),
                }
            }
            Ty::Scope => "thread.Scope".into(),
            Ty::JoinHandle(t) => format!("thread.JoinHandle[{}]", n(t)),
            Ty::Sender(t) => format!("thread.Sender[{}]", n(t)),
            Ty::Receiver(t) => format!("thread.Receiver[{}]", n(t)),
            Ty::Rc(t, a) => format!("{}[{}]", if *a { "Arc" } else { "Rc" }, n(t)),
            Ty::Weak(t) => format!("Weak[{}]", n(t)),
            Ty::Task(t) => format!("task.Task[{}]", n(t)),
            Ty::Group => "task.Group".into(),
            Ty::Tuple(ts) => {
                let s: Vec<String> = ts.iter().map(n).collect();
                if ts.len() == 1 {
                    format!("({},)", s[0])
                } else {
                    format!("({})", s.join(", "))
                }
            }
            Ty::Adt(a, ts) => {
                let d = &self.adts[*a].display;
                if ts.is_empty() {
                    d.clone()
                } else {
                    format!("{d}[{}]", ts.iter().map(n).collect::<Vec<_>>().join(", "))
                }
            }
        }
    }

    fn check_no_ref(&self, t: &Ty, span: Span, owner: &str, diags: &mut Vec<Diag>) {
        if let Some(a) = self.find_ref(t) {
            diags.push(
                Diag::error(
                    span,
                    format!(
                        "`ref struct {}` không làm field của `{owner}` được",
                        self.adts[a].name
                    ),
                )
                .note(self.adts[a].span, "ref struct khai báo ở đây")
                .help(format!(
                    "đổi thành `ref struct {owner}`, hoặc lưu giá trị/chỉ số thay vì view"
                )),
            );
        }
    }

    /// A value of `t` holds a borrow from a `-> ref T` result (a `ref struct` with `ref` fields).
    pub fn has_ref_field(&self, t: &Ty) -> bool {
        self.has_ref_field_in(t, &mut vec![])
    }

    fn has_ref_field_in(&self, t: &Ty, seen: &mut Vec<AdtId>) -> bool {
        match t {
            Ty::Adt(a, _) if self.adts[*a].is_ref => {
                if seen.contains(a) {
                    return false;
                }
                seen.push(*a);
                let ad = &self.adts[*a];
                ad.ref_fields.contains(&true)
                    || ad
                        .fields
                        .iter()
                        .any(|(_, t)| self.has_ref_field_in(t, seen))
            }
            Ty::Tuple(ts) => ts.iter().any(|t| self.has_ref_field_in(t, seen)),
            Ty::Task(t) => self.has_ref_field_in(t, seen),
            _ => false,
        }
    }

    pub fn find_ref(&self, t: &Ty) -> Option<AdtId> {
        match t {
            Ty::Adt(a, _) if self.adts[*a].is_ref => Some(*a),
            Ty::Tuple(ts) => ts.iter().find_map(|t| self.find_ref(t)),
            _ => None,
        }
    }

    /// By-value members of an ADT (struct fields, or the payload of each variant).
    pub fn members(&self, a: AdtId, targs: &[Ty]) -> Vec<Vec<Ty>> {
        let ad = &self.adts[a];
        if ad.is_enum {
            ad.variants
                .iter()
                .map(|(_, ts)| ts.iter().map(|t| t.subst(targs)).collect())
                .collect()
        } else {
            ad.fields
                .iter()
                .map(|(_, t)| vec![t.subst(targs)])
                .collect()
        }
    }

    fn contains_adt(&self, t: &Ty, target: AdtId, seen: &mut Vec<Ty>) -> bool {
        match t {
            Ty::Adt(b, args) => {
                if *b == target {
                    return true;
                }
                if seen.contains(t) {
                    return false;
                }
                seen.push(t.clone());
                self.members(*b, args)
                    .iter()
                    .flatten()
                    .any(|m| self.contains_adt(m, target, seen))
            }
            Ty::Tuple(ts) => ts.iter().any(|m| self.contains_adt(m, target, seen)),
            _ => false, // list/dict add indirection
        }
    }

    fn keeps_growing(&self, a: AdtId, targs: &[Ty]) -> bool {
        const MOST_INSTANCES: usize = 1000;
        if targs.is_empty() {
            return false;
        }
        let found = std::cell::RefCell::new(vec![(a, targs.to_vec())]);
        let mut next = 0;
        loop {
            let Some((b, args)) = found.borrow().get(next).cloned() else {
                return false;
            };
            next += 1;
            for member in self.members(b, &args).iter().flatten() {
                member.any(&|t| {
                    if let Ty::Adt(c, args) = t {
                        let one = (*c, args.clone());
                        let mut found = found.borrow_mut();
                        if !args.is_empty() && !found.contains(&one) {
                            found.push(one);
                        }
                    }
                    false
                });
            }
            let found = found.borrow();
            if found.len() > MOST_INSTANCES || found[next..].iter().any(|(_, args)| too_big(args)) {
                return true;
            }
        }
    }

    /// Reject a struct/enum that contains itself by value (infinite size).
    fn check_recursive(&self, a: AdtId, diags: &mut Vec<Diag>) {
        let targs: Vec<Ty> = (0..self.adts[a].generics.len() as u32)
            .map(Ty::Param)
            .collect();
        if self.keeps_growing(a, &targs) {
            let n = &self.adts[a].name;
            diags.push(
                Diag::error(
                    self.adts[a].span,
                    format!("kiểu generic `{n}` chứa chính nó với tham số ngày càng lớn, nên có vô hạn kiểu"),
                )
                .help(format!("dùng lại đúng tham số của `{n}` ở phần đệ quy")),
            );
            return;
        }
        for (i, tys) in self.members(a, &targs).iter().enumerate() {
            let mut seen = vec![];
            if tys.iter().any(|t| self.contains_adt(t, a, &mut seen)) {
                let n = &self.adts[a].name;
                let sp = self.adts[a]
                    .item_spans
                    .get(i)
                    .copied()
                    .unwrap_or(self.adts[a].span);
                diags.push(
                    Diag::error(sp, format!("kiểu `{n}` chứa chính nó, kích thước vô hạn")).help(
                        format!("đặt phần đệ quy trong `list[{n}]` hoặc dùng chỉ số"),
                    ),
                );
                return;
            }
        }
    }

    /// Variant / struct field types of an ADT instance.
    pub fn variant_tys(&self, a: AdtId, k: usize, targs: &[Ty]) -> Vec<Ty> {
        self.adts[a].variants[k]
            .1
            .iter()
            .map(|t| t.subst(targs))
            .collect()
    }

    pub fn resolve_ty(
        &self,
        te: &TypeExpr,
        mid: ModId,
        gens: &[String],
        diags: &mut Vec<Diag>,
    ) -> Ty {
        self.resolve_ty_in(te, mid, gens, diags, false)
    }

    /// `in_ptr`: `te` is the pointee of `ptr[...]`, the only place an opaque C struct may be.
    pub fn resolve_ty_in(
        &self,
        te: &TypeExpr,
        mid: ModId,
        gens: &[String],
        diags: &mut Vec<Diag>,
        in_ptr: bool,
    ) -> Ty {
        match te {
            TypeExpr::Len { span, .. } => {
                diags.push(Diag::error(
                    *span,
                    "độ dài mảng chỉ viết trong `array[T, N]`",
                ));
                Ty::Err
            }
            // outside a plain parameter: an escaping closure value
            TypeExpr::Fn {
                params,
                ret,
                c: true,
                ..
            } => {
                // a C function pointer's parameters and result are C types (DESIGN.md: "A/R là kiểu C")
                let c_ok = |t: &Ty| match t {
                    Ty::Adt(a, _) => self.adts[*a].c_name.is_some() && !self.adts[*a].opaque,
                    t => matches!(
                        t,
                        Ty::Int(_) | Ty::Float(_) | Ty::Bool | Ty::Ptr(_) | Ty::CFn(..) | Ty::Err
                    ),
                };
                let check = |te: &TypeExpr, t: Ty, diags: &mut Vec<Diag>| {
                    if c_ok(&t) {
                        return t;
                    }
                    diags.push(
                        Diag::error(
                            te.span(),
                            format!(
                                "`cfn(..)`: `{}` không phải kiểu C; tham số và kết quả chỉ là số, bool, `ptr`, struct C hoặc `cfn`",
                                self.ty_name_g(&t, gens)
                            ),
                        )
                        .help("dữ liệu Dungeon (str, list, struct thường, kiểu generic) không đi qua con trỏ hàm C được"),
                    );
                    Ty::Err
                };
                let ps = params
                    .iter()
                    .map(|t| {
                        let r = self.resolve_ty(t, mid, gens, diags);
                        check(t, r, diags)
                    })
                    .collect();
                let r = match ret {
                    None => Ty::Unit,
                    Some(t) => match self.resolve_ty(t, mid, gens, diags) {
                        Ty::Unit => Ty::Unit,
                        r => check(t, r, diags),
                    },
                };
                Ty::CFn(ps, Box::new(r))
            }
            TypeExpr::Fn {
                params, ret, send, ..
            } => Ty::Clo(
                params
                    .iter()
                    .map(|t| self.resolve_ty(t, mid, gens, diags))
                    .collect(),
                Box::new(
                    ret.as_ref()
                        .map_or(Ty::Unit, |t| self.resolve_ty(t, mid, gens, diags)),
                ),
                *send,
            ),
            TypeExpr::Tuple { elems, .. } => {
                if elems.is_empty() {
                    Ty::Unit
                } else {
                    Ty::Tuple(
                        elems
                            .iter()
                            .map(|e| self.resolve_ty(e, mid, gens, diags))
                            .collect(),
                    )
                }
            }
            TypeExpr::Named { path, args, span } => {
                let argc = |n: usize, diags: &mut Vec<Diag>| {
                    if args.len() != n {
                        diags.push(Diag::error(
                            *span,
                            format!(
                                "kiểu `{}` cần {n} tham số kiểu, nhận {}",
                                path.join("."),
                                args.len()
                            ),
                        ));
                        false
                    } else {
                        true
                    }
                };
                if path.len() == 1 && path[0] == "Self" && args.is_empty() {
                    if let Some(t) = self.self_ty.borrow().clone() {
                        return t;
                    }
                }
                if path.len() == 1 && path[0] == "array" && gens.iter().all(|g| g != "array") {
                    return self.resolve_array(args, *span, mid, gens, diags);
                }
                let is_ptr = path.len() == 1 && path[0] == "ptr";
                let rargs: Vec<Ty> = args
                    .iter()
                    .map(|a| self.resolve_ty_in(a, mid, gens, diags, is_ptr))
                    .collect();
                for (t, a) in rargs.iter().zip(args) {
                    if let Some(r) = self.find_ref(t) {
                        if path.len() == 1 && path[0] == "list" {
                            diags.push(
                                Diag::error(
                                    a.span(),
                                    format!(
                                        "`ref struct {}` không làm phần tử `list` được",
                                        self.adts[r].name
                                    ),
                                )
                                .help(
                                    "ref struct chỉ sống trên stack; lưu giá trị thường vào list",
                                ),
                            );
                        } else {
                            diags.push(Diag::error(
                                a.span(),
                                format!(
                                    "`ref struct {}` không làm đối số generic được",
                                    self.adts[r].name
                                ),
                            ));
                        }
                        return Ty::Err;
                    }
                }
                if path.len() == 1 {
                    let n = path[0].as_str();
                    if let Some(i) = gens.iter().position(|g| g == n) {
                        return if argc(0, diags) {
                            Ty::Param(i as u32)
                        } else {
                            Ty::Err
                        };
                    }
                    if let Some(t) = self
                        .alias
                        .borrow()
                        .iter()
                        .find(|(a, _)| a == n)
                        .map(|a| a.1.clone())
                    {
                        return if argc(0, diags) { t } else { Ty::Err };
                    }
                    if let Some(p) = prim_by_name(n) {
                        return if argc(0, diags) { p } else { Ty::Err };
                    }
                    match n {
                        "list" => {
                            return if argc(1, diags) {
                                Ty::List(Box::new(rargs[0].clone()))
                            } else {
                                Ty::Err
                            }
                        }
                        "dict" => {
                            if !argc(2, diags) {
                                return Ty::Err;
                            }
                            if !valid_key(&rargs[0]) && !matches!(rargs[0], Ty::Param(_) | Ty::Err)
                            {
                                diags.push(key_error(
                                    args[0].span(),
                                    &self.ty_name_g(&rargs[0], gens),
                                ));
                                return Ty::Err;
                            }
                            return Ty::Dict(
                                Box::new(rargs[0].clone()),
                                Box::new(rargs[1].clone()),
                            );
                        }
                        "Rc" | "Arc" => {
                            if !argc(1, diags) {
                                return Ty::Err;
                            }
                            return Ty::Rc(Box::new(rargs[0].clone()), n == "Arc");
                        }
                        "Weak" => {
                            if !argc(1, diags) {
                                return Ty::Err;
                            }
                            if !matches!(rargs[0], Ty::Rc(..) | Ty::Err) {
                                diags.push(
                                    Diag::error(
                                        args[0].span(),
                                        "`Weak` chỉ trỏ tới `Rc[T]` hoặc `Arc[T]`",
                                    )
                                    .help("viết `Weak[Rc[T]]` hoặc `Weak[Arc[T]]`"),
                                );
                                return Ty::Err;
                            }
                            return Ty::Weak(Box::new(rargs[0].clone()));
                        }
                        "ptr" => {
                            if !argc(1, diags) {
                                return Ty::Err;
                            }
                            let t = &rargs[0];
                            let ok = match t {
                                Ty::Adt(a, _) => self.adts[*a].c_name.is_some(),
                                t => matches!(
                                    t,
                                    Ty::Int(_)
                                        | Ty::Float(_)
                                        | Ty::Bool
                                        | Ty::Ptr(_)
                                        | Ty::Param(_)
                                        | Ty::Err
                                ),
                            };
                            if !ok {
                                diags.push(
                                    Diag::error(
                                        args[0].span(),
                                        format!(
                                            "`ptr[{}]`: con trỏ chỉ trỏ tới số, bool, `ptr` hoặc struct C",
                                            self.ty_name_g(t, gens)
                                        ),
                                    )
                                    .help("dữ liệu Dungeon (str, list, struct thường) không đưa qua con trỏ C được"),
                                );
                                return Ty::Err;
                            }
                            return Ty::Ptr(Box::new(t.clone()));
                        }
                        _ => {}
                    }
                }
                if path.len() == 2 {
                    self.note_module(mid, &path[0], *span);
                }
                if let (2, Some(ItemRef::Module(m))) = (path.len(), self.lookup(mid, &path[0])) {
                    if self.is_task(m) {
                        let t = match path[1].as_str() {
                            "Task" => {
                                (rargs.len() == 1).then(|| Ty::Task(Box::new(rargs[0].clone())))
                            }
                            "Group" => (rargs.is_empty()).then_some(Ty::Group),
                            _ => None,
                        };
                        if t.is_none() {
                            diags.push(
                                Diag::error(
                                    *span,
                                    format!(
                                        "không tìm thấy kiểu `{}` (hoặc sai số tham số kiểu)",
                                        path.join(".")
                                    ),
                                )
                                .help("module `task` có: `Task[T]`, `Group`"),
                            );
                        }
                        return t.unwrap_or(Ty::Err);
                    }
                    if self.is_thread(m) {
                        let one = |diags: &mut Vec<Diag>| {
                            argc(1, diags).then(|| Box::new(rargs[0].clone()))
                        };
                        let t = match path[1].as_str() {
                            "Scope" => argc(0, diags).then_some(Ty::Scope),
                            "JoinHandle" => one(diags).map(Ty::JoinHandle),
                            "Sender" => one(diags).map(Ty::Sender),
                            "Receiver" => one(diags).map(Ty::Receiver),
                            _ => {
                                diags.push(
                                    Diag::error(*span, format!("không tìm thấy kiểu `{}`", path.join(".")))
                                        .help("module `thread` có: `Scope`, `JoinHandle[T]`, `Sender[T]`, `Receiver[T]`"),
                                );
                                None
                            }
                        };
                        return t.unwrap_or(Ty::Err);
                    }
                }
                let item = if path.len() == 1 {
                    self.lookup(mid, &path[0])
                } else if path.len() == 2 {
                    match self.lookup(mid, &path[0]) {
                        Some(ItemRef::Module(m)) => {
                            self.modules[m].scope.get(&path[1]).map(|(r, _)| *r)
                        }
                        Some(ItemRef::Poisoned) => Some(ItemRef::Poisoned),
                        _ => None,
                    }
                } else {
                    None
                };
                match item {
                    Some(ItemRef::Adt(a)) if self.adts[a].opaque && !in_ptr => {
                        let n = &self.adts[a].name;
                        let why = self
                            .c_limit(a)
                            .map_or(String::new(), |(why, _)| format!(": {why}"));
                        diags.push(
                            Diag::error(
                                *span,
                                format!(
                                    "struct C `{n}` là kiểu opaque, chỉ dùng được sau `ptr[...]`{why}"
                                ),
                            )
                            .help(format!("viết `ptr[{}]`", path.join("."))),
                        );
                        Ty::Err
                    }
                    Some(ItemRef::Adt(a)) => {
                        self.note_ref(*span, path.last().unwrap(), self.adts[a].span, true, None);
                        if argc(self.adts[a].generics.len(), diags) {
                            Ty::Adt(a, rargs)
                        } else {
                            Ty::Err
                        }
                    }
                    Some(ItemRef::Poisoned) => Ty::Err,
                    Some(_) => {
                        diags.push(Diag::error(
                            *span,
                            format!("`{}` không phải là kiểu", path.join(".")),
                        ));
                        Ty::Err
                    }
                    None => {
                        let header = match self.lookup(mid, &path[0]) {
                            Some(ItemRef::Module(m)) if path.len() == 2 => m,
                            _ => mid,
                        };
                        let name = path.last().map_or("", String::as_str);
                        if let Some(d) = self.unusable_c_name(header, name, *span) {
                            diags.push(d);
                            return Ty::Err;
                        }
                        let mut cands: Vec<String> = self.visible_names(mid);
                        cands.extend(
                            [
                                "int", "float", "bool", "char", "str", "list", "u8", "u32", "i32",
                            ]
                            .map(String::from),
                        );
                        cands.extend(gens.iter().cloned());
                        let mut d =
                            Diag::error(*span, format!("không tìm thấy kiểu `{}`", path.join(".")));
                        if let Some(s) =
                            suggest(path.last().unwrap(), cands.iter().map(|s| s.as_str()))
                        {
                            d = d.help(format!("có phải ý bạn là `{s}`?"));
                        } else if ["String", "Vec", "i64"].contains(&path[0].as_str()) {
                            d = d.help("Dungeon dùng `str`, `list[T]`, `int`");
                        }
                        diags.push(d);
                        Ty::Err
                    }
                }
            }
        }
    }

    /// `array[T, N]`: N is an integer literal > 0; T a number, bool, `ptr`, C struct or array.
    fn resolve_array(
        &self,
        args: &[TypeExpr],
        span: Span,
        mid: ModId,
        gens: &[String],
        diags: &mut Vec<Diag>,
    ) -> Ty {
        let [el, TypeExpr::Len { value, span: lsp }] = args else {
            diags.push(
                Diag::error(
                    span,
                    "mảng viết dạng `array[T, N]` với N là số nguyên literal",
                )
                .help("ví dụ `array[f32, 4]`"),
            );
            return Ty::Err;
        };
        let t = self.resolve_ty(el, mid, gens, diags);
        if *value == 0 || *value > u32::MAX as u64 {
            diags.push(Diag::error(*lsp, "độ dài mảng phải từ 1 đến 4294967295"));
            return Ty::Err;
        }
        let ok = match &t {
            Ty::Adt(a, _) => self.adts[*a].c_name.is_some() && !self.adts[*a].opaque,
            t => matches!(
                t,
                Ty::Int(_) | Ty::Float(_) | Ty::Bool | Ty::Ptr(_) | Ty::Array(..) | Ty::Err
            ),
        };
        if !ok {
            diags.push(
                Diag::error(
                    el.span(),
                    format!(
                        "`array[{}, {value}]`: phần tử chỉ là số, bool, `ptr`, struct C hoặc mảng",
                        self.ty_name_g(&t, gens)
                    ),
                )
                .help("dữ liệu Dungeon (str, list, struct thường) không nằm trong mảng C được"),
            );
            return Ty::Err;
        }
        Ty::Array(Box::new(t), *value as u32)
    }

    /// The std `task` module (async/await, 5.5): its items are known to the compiler too.
    pub fn is_task(&self, m: ModId) -> bool {
        self.modules[m].name == "task"
            && self.modules[m].c_header.is_none()
            && !self.modules[m].user
    }

    pub fn runs_jobs(&self, m: ModId) -> bool {
        self.is_task(m) || (self.modules[m].name == "pool" && !self.modules[m].user)
    }

    /// The std `thread` module: its items are known to the compiler (`std/thread.dg` is empty).
    pub fn is_thread(&self, m: ModId) -> bool {
        self.modules[m].name == "thread"
            && self.modules[m].c_header.is_none()
            && !self.modules[m].user
    }

    /// Parameter type: like `resolve_ty`, but a top-level `fn(A, B) -> R` is allowed.
    pub fn resolve_param_ty(
        &self,
        te: &TypeExpr,
        mid: ModId,
        gens: &[String],
        diags: &mut Vec<Diag>,
        mode: ParamMode,
    ) -> Ty {
        match te {
            // `f: owned fn(..)` and `inout f: fn(..)` hold an escaping closure
            TypeExpr::Fn { c: false, .. } if mode != ParamMode::Borrow => {
                self.resolve_ty(te, mid, gens, diags)
            }
            // a C function pointer is a plain value in every parameter mode
            TypeExpr::Fn { c: true, .. } => self.resolve_ty(te, mid, gens, diags),
            TypeExpr::Fn {
                params,
                ret,
                send,
                span,
                ..
            } => {
                if *send {
                    diags.push(
                        Diag::error(*span, "`+ Send` không dùng được cho tham số `fn` mượn")
                            .help("viết `f: owned fn(..) + Send` để nhận closure sở hữu"),
                    );
                }
                Ty::Fn(
                    params
                        .iter()
                        .map(|t| self.resolve_ty(t, mid, gens, diags))
                        .collect(),
                    Box::new(
                        ret.as_ref()
                            .map_or(Ty::Unit, |t| self.resolve_ty(t, mid, gens, diags)),
                    ),
                )
            }
            te => self.resolve_ty(te, mid, gens, diags),
        }
    }

    /// An impl method of a generic trait must have the trait's signature with `Self` and the
    /// trait's type parameters replaced (`impl From[int] for Meters` -> `fn from(x: int)`).
    #[allow(clippy::too_many_arguments)]
    fn check_impl_sig(
        &self,
        t: TraitId,
        targs: &[Ty],
        own: &Ty,
        tm: &FnDecl,
        fid: FnId,
        shown: &str,
        sp: Span,
        diags: &mut Vec<Diag>,
    ) {
        let tmod = self.traits[t].module;
        let tgens = self.traits[t].generics.clone();
        let mut sub = targs.to_vec();
        sub.push(own.clone());
        *self.self_ty.borrow_mut() = Some(Ty::Param(tgens.len() as u32));
        let mut scratch = vec![];
        let want: Vec<Ty> = tm
            .params
            .iter()
            .map(|p| match &p.ty {
                Some(te) => self
                    .resolve_param_ty(te, tmod, &tgens, &mut scratch, p.mode)
                    .subst(&sub),
                None => own.clone(),
            })
            .collect();
        let want_ret = tm
            .ret
            .as_ref()
            .map_or(Ty::Unit, |te| {
                self.resolve_ty(te, tmod, &tgens, &mut scratch)
            })
            .subst(&sub);
        let want_ret = call_result(tm, want_ret);
        *self.self_ty.borrow_mut() = None;
        let fd = &self.fns[fid];
        let mut bad = None;
        for ((p, tp), w) in fd.params.iter().zip(&tm.params).zip(&want) {
            if p.mode != passing_mode(tm, tp) {
                bad = Some(format!(
                    "tham số `{}` khác chế độ (`inout`/`owned`) so với trait",
                    p.name
                ));
            } else if p.ty != *w && !p.ty.is_err() && !w.is_err() {
                bad = Some(format!(
                    "tham số `{}` kiểu `{}`, trait cần `{}`",
                    p.name,
                    self.ty_name(&p.ty),
                    self.ty_name(w)
                ));
            }
            if bad.is_some() {
                break;
            }
        }
        if bad.is_none() && fd.ret != want_ret && !fd.ret.is_err() && !want_ret.is_err() {
            bad = Some(format!(
                "kiểu trả về `{}`, trait cần `{}`",
                self.ty_name(&fd.ret),
                self.ty_name(&want_ret)
            ));
        }
        if let Some(why) = bad {
            diags.push(
                Diag::error(
                    sp,
                    format!(
                        "method `{}` không khớp chữ ký trong `{shown}`: {why}",
                        tm.name
                    ),
                )
                .note(tm.span, "khai báo trong trait ở đây"),
            );
        }
    }

    /// The impl's ADT, its implicit generic parameter names (`impl Stack[T]:` -> ["T"]) and, for
    /// `impl Tr for Stack[int]`, the concrete ADT arguments (empty otherwise).
    fn impl_target(
        &self,
        mid: ModId,
        imp: &ImplDecl,
        diags: &mut Vec<Diag>,
    ) -> Option<(AdtId, Vec<String>, Vec<Ty>)> {
        if let TypeExpr::Named { path, args, span } = &imp.ty {
            {
                if let Some(ItemRef::Adt(a)) = self.lookup_item(mid, path, *span) {
                    let mut gens: Vec<String> = vec![];
                    let mut pat: Vec<Ty> = vec![];
                    let is_fresh = |t: &TypeExpr| {
                        matches!(t, TypeExpr::Named { path, args, .. }
                            if path.len() == 1
                                && args.is_empty()
                                && prim_by_name(&path[0]).is_none()
                                && self.lookup(mid, &path[0]).is_none())
                    };
                    let fresh = args.iter().filter(|t| is_fresh(t)).count();
                    if fresh != 0 && fresh != args.len() {
                        diags.push(
                            Diag::error(
                                *span,
                                "đối số kiểu của `impl` phải toàn là tên generic mới (`impl Stack[T]`) hoặc toàn là kiểu cụ thể (`impl Stack[int]`)",
                            )
                            .help("chưa hỗ trợ trộn hai dạng trong cùng một `impl`"),
                        );
                        return None;
                    }
                    for t in args {
                        match t {
                            TypeExpr::Named { path, .. } if fresh != 0 => {
                                if gens.contains(&path[0]) {
                                    diags.push(Diag::error(
                                        t.span(),
                                        "tên tham số generic của `impl` bị lặp",
                                    ));
                                    return None;
                                }
                                gens.push(path[0].clone())
                            }
                            t => pat.push(self.resolve_ty(t, mid, &[], diags)),
                        }
                    }
                    let n_args = args.len();
                    if n_args != self.adts[a].generics.len() {
                        let n = self.adts[a].generics.len();
                        diags.push(
                            Diag::error(
                                *span,
                                format!(
                                    "kiểu `{}` cần {n} tham số kiểu, `impl` ghi {n_args}",
                                    self.adts[a].display,
                                ),
                            )
                            .help(format!(
                                "viết `impl {}[{}]:`",
                                self.adts[a].name,
                                self.adts[a].generics.join(", ")
                            )),
                        );
                        return None;
                    }
                    if pat.iter().any(|t| t.is_err()) {
                        return None;
                    }
                    let foreign = self.adts[a].module != mid;
                    if self.adts[a].opaque || foreign && imp.trait_.is_none() {
                        diags.push(
                            Diag::error(
                                *span,
                                format!(
                                    "không thêm method riêng cho kiểu `{}` khai báo ở module khác được",
                                    self.adts[a].display
                                ),
                            )
                            .help("viết hàm thường nhận kiểu đó, hoặc khai báo trait rồi `impl Trait for ...`"),
                        );
                        return None;
                    }
                    if !pat.is_empty() && imp.trait_.is_none() {
                        diags.push(
                            Diag::error(
                                *span,
                                "`impl` riêng cho một instance cụ thể không có trait",
                            )
                            .help(
                                "viết `impl Trait for ...` hoặc `impl Stack[T]:` cho mọi instance",
                            ),
                        );
                        return None;
                    }
                    return Some((a, gens, pat));
                }
            }
            diags.push(Diag::error(
                *span,
                format!("không tìm thấy struct/enum `{}` để impl", path.join(".")),
            ));
        } else {
            diags.push(Diag::error(imp.ty.span(), "chỉ impl được cho struct/enum"));
        }
        None
    }

    /// `Trait[A, B]` as written for messages.
    pub fn trait_shown(&self, t: TraitId, targs: &[Ty]) -> String {
        let n = self.traits[t].name.clone();
        if targs.is_empty() {
            return n;
        }
        let a: Vec<String> = targs.iter().map(|x| self.ty_name(x)).collect();
        format!("{n}[{}]", a.join(", "))
    }

    pub fn bound_shown(&self, b: &Bound) -> String {
        match b {
            Bound::Ord => "Ord".to_string(),
            Bound::Eq => "Eq".to_string(),
            Bound::Trait(t, ta) => self.trait_shown(*t, ta),
        }
    }

    /// Does `t` satisfy bound `b`? `ctx` = generics (with their bounds) that `Ty::Param` in `t`
    /// refers to.
    pub fn bound_ok(&self, b: &Bound, t: &Ty, ctx: &[(String, Vec<Bound>)]) -> bool {
        match (b, t) {
            (_, Ty::Err) => true,
            (b, Ty::Param(j)) => ctx.get(*j as usize).is_some_and(|(_, bs)| {
                bs.iter().any(|x| match (x, b) {
                    (Bound::Ord, Bound::Ord | Bound::Eq) | (Bound::Eq, Bound::Eq) => true,
                    (Bound::Trait(a, x), Bound::Trait(c, y)) => a == c && x == y,
                    _ => false,
                })
            }),
            (Bound::Ord | Bound::Eq, t) => crate::compare::comparable(
                self,
                t,
                *b == Bound::Ord,
                &|i| self.bound_ok(b, &Ty::Param(i), ctx),
                &mut vec![],
            ),
            (Bound::Trait(tr, ta), Ty::Adt(a, aa)) => {
                self.adts[*a].traits.iter().any(|(tt, xs, pp)| {
                    tt == tr
                        && (pp.is_empty() || pp == aa)
                        && xs.iter().map(|x| x.subst(aa)).collect::<Vec<_>>() == *ta
                })
            }
            (Bound::Trait(..), _) => false,
        }
    }

    /// `Trait[targs]` used (in an impl or a bound): each argument must meet the bounds the trait
    /// declares on its parameter (`trait Sum[T: Num]`).
    fn check_trait_arg_bounds(
        &self,
        span: Span,
        t: TraitId,
        targs: &[Ty],
        ctx: &[(String, Vec<Bound>)],
        diags: &mut Vec<Diag>,
    ) {
        for (i, a) in targs.iter().enumerate() {
            for b in self.traits[t].bounds.get(i).into_iter().flatten() {
                let b = match b {
                    Bound::Trait(tr, ta) => {
                        Bound::Trait(*tr, ta.iter().map(|x| x.subst(targs)).collect())
                    }
                    o => o.clone(),
                };
                if !self.bound_ok(&b, a, ctx) {
                    let bn = self.bound_shown(&b);
                    let an =
                        self.ty_name_g(a, &ctx.iter().map(|c| c.0.clone()).collect::<Vec<_>>());
                    let mut d = Diag::error(
                        span,
                        format!(
                            "kiểu `{an}` không thỏa ràng buộc `{}: {bn}` của trait `{}`",
                            self.traits[t].generics[i], self.traits[t].name
                        ),
                    );
                    if matches!(b, Bound::Trait(..)) {
                        d = d.help(format!("thêm `impl {bn} for {an}:`"));
                    }
                    diags.push(d);
                }
            }
        }
    }

    /// A bound written `T: Ord` / `T: Eq` / `T: Trait[Args]`.
    fn resolve_bound(
        &self,
        b: &TypeExpr,
        mid: ModId,
        gens: &[String],
        diags: &mut Vec<Diag>,
    ) -> Option<Bound> {
        match b {
            TypeExpr::Named { path, span, args } => match path.join(".").as_str() {
                "Ord" => Some(Bound::Ord),
                "Eq" => Some(Bound::Eq),
                n => match self.lookup_item(mid, path, *span) {
                    Some(ItemRef::Trait(t)) => {
                        let want = self.traits[t].generics.len();
                        if args.len() != want {
                            diags.push(Diag::error(
                                *span,
                                format!("trait `{n}` cần {want} tham số kiểu, nhận {}", args.len()),
                            ));
                            return None;
                        }
                        let targs = args
                            .iter()
                            .map(|a| self.resolve_ty(a, mid, gens, diags))
                            .collect();
                        Some(Bound::Trait(t, targs))
                    }
                    _ => {
                        diags.push(
                            Diag::error(*span, format!("không tìm thấy trait `{n}`"))
                                .help("bound có sẵn: `Ord`, `Eq`"),
                        );
                        None
                    }
                },
            },
            b => {
                diags.push(Diag::error(b.span(), "bound phải là tên trait"));
                None
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn add_fn(
        &mut self,
        mid: ModId,
        f: &FnDecl,
        attrs: &[Attr],
        own: Option<(AdtId, Ty)>,
        impl_gens: &[String],
        aliases: Vec<(String, Ty)>,
        in_std: bool,
        diags: &mut Vec<Diag>,
    ) -> FnId {
        let self_adt = own.as_ref().map(|o| o.0);
        *self.self_ty.borrow_mut() = own.as_ref().map(|o| o.1.clone());
        *self.alias.borrow_mut() = aliases.clone();
        let mut extern_c = None;
        let unsafe_body = f.body.as_ref().is_some_and(has_unsafe);
        let mut safe = false;
        let mut is_test = false;
        let mut export_python = false;
        let mut unchecked = false;
        let mut no_panic = false;
        let mut c_varargs = false;
        for a in attrs {
            match a.name.as_str() {
                "test" => {
                    is_test = true;
                    let shape_ok = f.params.is_empty()
                        && f.ret.is_none()
                        && f.generics.is_empty()
                        && self_adt.is_none();
                    if !shape_ok {
                        diags.push(
                            Diag::error(
                                f.span,
                                "hàm `@test` phải có dạng `fn tên():` (không tham số, không giá trị trả về, không generic)",
                            )
                            .help("kiểm tra bằng `assert(...)` / `assert_eq(a, b)` trong thân hàm"),
                        );
                    }
                }
                "safe" => {
                    safe = true;
                    if f.body.is_some() && !unsafe_body {
                        diags.push(Diag::warning(
                            a.span,
                            "`@safe` thừa: hàm không có khối `unsafe:`",
                        ));
                    }
                }
                "unchecked" => unchecked = true,
                "no_panic" => {
                    no_panic = true;
                    if f.is_async || f.body.is_none() {
                        diags.push(
                            Diag::error(a.span, "`@no_panic` chỉ dùng được cho hàm thường có thân")
                                .help("tách phần cần bảo đảm ra một hàm không `async`"),
                        );
                    }
                }
                "export_python" => export_python = mid == MAIN,
                "c_varargs" => {
                    if !in_std {
                        diags.push(
                            Diag::error(
                                a.span,
                                "`@c_varargs` chỉ dùng trong binding C sinh tự động",
                            )
                            .help("nhập hàm C bằng `import c \"x.h\"`"),
                        );
                    }
                    c_varargs = true;
                }
                "extern" => {
                    if !in_std {
                        diags.push(
                            Diag::error(a.span, "`@extern` chỉ dùng trong thư viện chuẩn")
                                .help("hàm C nhập bằng `import c \"x.h\"`"),
                        );
                    }
                    match a.args.first().map(|e| &e.kind) {
                        Some(ExprKind::Lit(Lit::Str(s))) => extern_c = Some(s.clone()),
                        _ => diags.push(Diag::error(a.span, "cần tên symbol: `@extern(\"sym\")`")),
                    }
                }
                n => diags.push(
                    Diag::error(a.span, format!("không có thuộc tính `@{n}`"))
                        .help(format!("có: @{}", FN_ATTRIBUTES.join(", @"))),
                ),
            }
        }
        if f.is_async && extern_c.is_some() {
            diags.push(Diag::error(
                f.span,
                "`async` không dùng được cho hàm `@extern`",
            ));
        }
        if f.body.is_none() && extern_c.is_none() {
            diags.push(
                Diag::error(f.span, format!("hàm `{}` thiếu thân", f.name))
                    .help("thêm `:` và thân thụt lề 4 dấu cách"),
            );
        }
        if f.body.is_some() && extern_c.is_some() {
            diags.push(Diag::error(f.span, "hàm `@extern` không có thân"));
        }
        let gens: Vec<String> = impl_gens
            .iter()
            .cloned()
            .chain(f.generics.iter().map(|g| g.name.clone()))
            .collect();
        let impl_generics = impl_gens.iter().map(|n| (n.clone(), vec![]));
        let generics = impl_generics
            .chain(f.generics.iter().map(|g| {
                let bounds = g
                    .bounds
                    .iter()
                    .filter_map(|b| self.resolve_bound(b, mid, &gens, diags))
                    .collect();
                (g.name.clone(), bounds)
            }))
            .collect();
        let mut params = vec![];
        for (i, p) in f.params.iter().enumerate() {
            let ty = match (&p.ty, &own) {
                (Some(t), _) => {
                    let t = self.resolve_param_ty(t, mid, &gens, diags, p.mode);
                    if extern_c.is_some() && p.mode == ParamMode::Owned {
                        diags.push(Diag::error(
                            p.span,
                            "hàm `@extern` không nhận tham số `owned`",
                        ));
                    }
                    t
                }
                (None, Some((_, o))) if p.name == "self" && i == 0 => o.clone(),
                (None, _) => {
                    diags.push(
                        Diag::error(p.span, format!("tham số `{}` thiếu kiểu", p.name))
                            .help(format!("viết `{}: int` (kiểu tham số là bắt buộc)", p.name)),
                    );
                    Ty::Err
                }
            };
            if params.iter().any(|q: &ParamSig| q.name == p.name) {
                diags.push(Diag::error(
                    p.span,
                    format!("tham số `{}` bị khai báo hai lần", p.name),
                ));
            }
            if f.is_async {
                if p.mode == ParamMode::Inout {
                    diags.push(
                        Diag::error(p.span, "tham số `inout` không dùng được trong `async fn`")
                            .help(
                            "task sống lâu hơn lời gọi; nhận giá trị (`owned`) rồi trả kết quả mới",
                        ),
                    );
                }
                if matches!(ty, Ty::Fn(..)) {
                    diags.push(
                        Diag::error(
                            p.span,
                            "tham số kiểu `fn` của `async fn` phải khai báo `owned`",
                        )
                        .help(format!(
                            "viết `{}: owned fn(..)`; closure mượn không sống qua điểm `await`",
                            p.name
                        )),
                    );
                }
            }
            params.push(ParamSig {
                name: p.name.clone(),
                mode: passing_mode(f, p),
                ty,
                span: p.span,
            });
        }
        let ret = f
            .ret
            .as_ref()
            .map(|t| self.resolve_ty(t, mid, &gens, diags))
            .unwrap_or(Ty::Unit);
        let ret = call_result(f, ret);
        let base = match &own {
            Some((a, o)) if impl_gens.is_empty() && !self.adts[*a].generics.is_empty() => {
                format!("{}.{}", self.ty_name(o), f.name)
            }
            Some((a, _)) => format!("{}.{}", self.adts[*a].display, f.name),
            None => qual(self, mid, &f.name),
        };
        self.fns.push(FnDef {
            name: f.name.clone(),
            ir_name: base,
            module: mid,
            decl: f.clone(),
            generics,
            params,
            ret,
            c_abi: extern_c.is_some() && self.modules[mid].c_header.is_some(),
            c_varargs,
            extern_c,
            is_unsafe: unsafe_body && !safe,
            is_test,
            export_python,
            unchecked,
            no_panic,
            aliases,
        });
        *self.self_ty.borrow_mut() = None;
        self.alias.borrow_mut().clear();
        self.fns.len() - 1
    }
}

/// Could the two type lists describe the same type? `Param` matches anything and an empty list
/// is a wildcard (an `impl` for every instance of a generic type).
fn args_overlap(a: &[Ty], b: &[Ty]) -> bool {
    a.is_empty()
        || b.is_empty()
        || a.len() == b.len() && a.iter().zip(b).all(|(x, y)| ty_overlap(x, y))
}

fn ty_overlap(a: &Ty, b: &Ty) -> bool {
    match (a, b) {
        (Ty::Param(_), _) | (_, Ty::Param(_)) => true,
        (Ty::Adt(x, xs), Ty::Adt(y, ys)) => x == y && args_overlap(xs, ys),
        (Ty::Tuple(xs), Ty::Tuple(ys)) => xs.len() == ys.len() && args_overlap(xs, ys),
        (Ty::List(x), Ty::List(y)) | (Ty::Ptr(x), Ty::Ptr(y)) => ty_overlap(x, y),
        (Ty::Dict(k, v), Ty::Dict(k2, v2)) => ty_overlap(k, k2) && ty_overlap(v, v2),
        _ => a == b,
    }
}
