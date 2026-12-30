//! AST + checker side tables -> dg_ir (monomorphized, ANF, explicit Clone/Drop/move).
//!
//! Every expression lowers to a `Val`:
//! - `Op`: Copy-type value or constant (str literals are free to "own");
//! - `Place`: a borrowed place (variable, field, element) — not owned by the expression;
//! - `Temp`: an owned temporary registered in the current frame's drop list.
//!
//! Frames are blocks (owned locals) and per-statement temp frames; leaving a frame normally
//! drops its owned locals in reverse order, early exits drop every frame being left. A moved
//! value is zeroed, and Drop of a zero value is a no-op, so drops never need move tracking.
use crate::borrowck::children;
use crate::check::*;
use crate::compare::{is_primitive, Cmp};
use crate::resolve::*;
use crate::types::Ty;
use dg_ast::{
    AssignOp, BinOp, Block, ContractKind, Expr, ExprKind, FPart, Lit, NodeId, ParamMode, Pat,
    PatKind, Stmt, StmtKind, UnOp,
};
use dg_ir as ir;
use dg_ir::{Const, FmtPart, LocalId, Operand, Place, Rvalue, Stmt as S};
use std::collections::{HashMap, HashSet};

pub struct ProgB<'g> {
    g: &'g Globals,
    pub types: Vec<ir::TypeDef>,
    tmap: HashMap<Ty, ir::TypeId>,
    pub funcs: HashMap<(FnId, Vec<Ty>), ir::FuncId>,
    /// Lambda bodies, appended after the named functions: FuncId = `funcs.len() + index`.
    pub lambdas: Vec<Option<ir::Func>>,
    pub compares: HashMap<(Cmp, Ty), ir::FuncId>,
    pub spans_of_locs: Option<HashMap<String, dg_ast::Span>>,
    sm: &'g dg_ast::SourceMap,
}

impl<'g> ProgB<'g> {
    pub fn new(
        g: &'g Globals,
        funcs: HashMap<(FnId, Vec<Ty>), ir::FuncId>,
        sm: &'g dg_ast::SourceMap,
    ) -> Self {
        ProgB {
            g,
            types: vec![],
            tmap: HashMap::new(),
            funcs,
            lambdas: vec![],
            compares: HashMap::new(),
            spans_of_locs: g.fns.iter().any(|f| f.no_panic).then(HashMap::new),
            sm,
        }
    }
    pub fn globals(&self) -> &'g Globals {
        self.g
    }
    /// `file:line:col` of a span start, as the file name was given to the compiler.
    pub fn loc(&self, span: dg_ast::Span) -> String {
        let (line, col) = self.sm.line_col(span.file, span.lo);
        format!("{}:{line}:{col}", self.sm.loc_name(span.file))
    }
    pub fn ir_ty(&mut self, t: &Ty) -> ir::Ty {
        match t {
            Ty::Unit => ir::Ty::Unit,
            Ty::Never => ir::Ty::Never,
            Ty::Bool => ir::Ty::Bool,
            Ty::Char => ir::Ty::Char,
            Ty::Str => ir::Ty::Str,
            Ty::Int(i) => ir::Ty::Int(*i),
            Ty::Float(f) => ir::Ty::Float(*f),
            Ty::List(e) => ir::Ty::List(Box::new(self.slot_ty(e))),
            Ty::Ptr(e) => ir::Ty::Ptr(Box::new(self.ir_ty(e))),
            Ty::Array(e, n) => ir::Ty::Array(Box::new(self.slot_ty(e)), *n),
            Ty::Dict(k, v) => ir::Ty::Dict(Box::new(self.slot_ty(k)), Box::new(self.slot_ty(v))),
            Ty::Tuple(_) | Ty::Adt(..) => ir::Ty::Adt(self.intern(t)),
            // closure params follow the parameter convention: Copy by value, else a borrow
            Ty::Fn(ps, r) | Ty::Clo(ps, r, _) => {
                let params = ps
                    .iter()
                    .map(|p| {
                        let it = self.slot_ty(p);
                        if self.g.is_copy(p) {
                            it
                        } else {
                            ir::Ty::Ref(Box::new(it))
                        }
                    })
                    .collect();
                let ret = Box::new(self.ir_ty(r));
                if matches!(t, Ty::Clo(..)) {
                    ir::Ty::Clo(params, ret)
                } else {
                    ir::Ty::Fn(params, ret)
                }
            }
            Ty::CFn(ps, r) => ir::Ty::CFn(
                ps.iter().map(|p| self.ir_ty(p)).collect(),
                Box::new(self.ir_ty(r)),
            ),
            Ty::Scope => ir::Ty::Scope,
            Ty::JoinHandle(e) => ir::Ty::JoinHandle(Box::new(self.ir_ty(e))),
            Ty::Sender(e) => ir::Ty::Sender(Box::new(self.slot_ty(e))),
            Ty::Receiver(e) => ir::Ty::Receiver(Box::new(self.slot_ty(e))),
            Ty::Rc(e, a) => ir::Ty::Rc(Box::new(self.slot_ty(e)), *a),
            Ty::Weak(e) => ir::Ty::Weak(Box::new(self.ir_ty(e))),
            Ty::Task(e) => ir::Ty::Receiver(Box::new(self.slot_ty(e))),
            Ty::Group => ir::Ty::Scope,
            Ty::Var(_) | Ty::Param(_) | Ty::Err => {
                panic!("internal: unresolved type {t:?} reached lowering")
            }
        }
    }
    pub fn slot_ty(&mut self, t: &Ty) -> ir::Ty {
        match t {
            Ty::Unit => ir::Ty::Int(ir::IntTy::U8),
            t => self.ir_ty(t),
        }
    }
    /// Parameter type of a C-ABI function: a callback `fn(..)` is a C function pointer.
    fn ir_c_param(&mut self, t: &Ty) -> ir::Ty {
        match t {
            Ty::Fn(ps, r) => ir::Ty::CFn(
                ps.iter().map(|p| self.ir_ty(p)).collect(),
                Box::new(self.ir_ty(r)),
            ),
            t => self.ir_ty(t),
        }
    }
    pub fn intern(&mut self, t: &Ty) -> ir::TypeId {
        if let Some(&id) = self.tmap.get(t) {
            return id;
        }
        let id = self.types.len();
        self.types.push(ir::TypeDef {
            c_name: match t {
                Ty::Adt(a, _) => self.g.adts[*a].c_name.clone(),
                _ => None,
            },
            c_union: matches!(t, Ty::Adt(a, _) if self.g.adts[*a].c_union),
            name: self.g.ty_name(t),
            kind: ir::TypeDefKind::Struct {
                fields: vec![],
                is_tuple: false,
            },
        });
        self.tmap.insert(t.clone(), id);
        let g = self.g;
        let kind = match t {
            Ty::Tuple(ts) => ir::TypeDefKind::Struct {
                fields: ts
                    .iter()
                    .enumerate()
                    .map(|(i, t)| (i.to_string(), self.slot_ty(t)))
                    .collect(),
                is_tuple: true,
            },
            Ty::Adt(a, targs) if g.adts[*a].is_enum => ir::TypeDefKind::Enum {
                variants: g.adts[*a]
                    .variants
                    .iter()
                    .map(|(n, tys)| {
                        (
                            n.clone(),
                            tys.iter().map(|t| self.slot_ty(&t.subst(targs))).collect(),
                        )
                    })
                    .collect(),
            },
            Ty::Adt(a, targs) => ir::TypeDefKind::Struct {
                fields: g.adts[*a]
                    .fields
                    .iter()
                    .enumerate()
                    .map(|(k, (n, t))| {
                        let it = self.slot_ty(&t.subst(targs));
                        let it = if g.adts[*a].ref_fields[k] {
                            ir::Ty::Ref(Box::new(it))
                        } else {
                            it
                        };
                        (n.clone(), it)
                    })
                    .collect(),
                is_tuple: false,
            },
            _ => unreachable!(),
        };
        self.types[id].kind = kind;
        id
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Pass {
    Owned,
    Ref,
    /// by value, not consumed (Copy types; borrowed str to `@extern` fns)
    ByVal,
}

fn pass(g: &Globals, fd: &FnDef, mode: ParamMode, ty: &Ty) -> Pass {
    match mode {
        ParamMode::Owned => Pass::Owned,
        ParamMode::Inout => Pass::Ref,
        // C functions take borrowed params by value (str: the backend makes the NUL copy)
        ParamMode::Borrow if g.is_copy(ty) || fd.extern_c.is_some() => Pass::ByVal,
        ParamMode::Borrow => Pass::Ref,
    }
}

#[derive(Clone)]
enum Val {
    Op(Operand),
    Place(Place),
    Temp(LocalId),
    Unit,
}

struct Frame {
    owned: Vec<LocalId>,
    block: bool,
}

struct Lx<'a, 'g> {
    pb: &'a mut ProgB<'g>,
    g: &'g Globals,
    t: &'a Tables,
    locals: Vec<ir::Local>,
    vars: Vec<Option<(LocalId, bool)>>,
    or_vars: HashSet<VarId>,
    frames: Vec<Frame>,
    bufs: Vec<Vec<S>>,
    loop_depths: Vec<usize>,
    ret_ir: ir::Ty,
    ret_ty: Ty,
    /// `-> ref T` function: returns a `Ref` into its borrowed parameter
    ret_ref: bool,
    /// IR name of the function being lowered, and how many lambdas it has so far
    name: String,
    nlambda: usize,
    /// `@unchecked` function: integer `+ - *` wrap
    unchecked: bool,
    /// span of the innermost expression/statement being lowered, and the location last recorded
    /// (`SetLoc`) in the current straight-line run of statements
    cur: Option<dg_ast::Span>,
    last_loc: Option<String>,
    ensures: Vec<&'g Stmt>,
    olds: HashMap<NodeId, LocalId>,
}

pub fn lower_fn(pb: &mut ProgB, f: FnId, targs: &[Ty], t: &Tables, name: String) -> ir::Func {
    let g = pb.g;
    let fd = &g.fns[f];
    let ret_ref = pb.g.fns[f].decl.ret_ref;
    let ret_ir = pb.ir_ty(&t.ret);
    let ret_ir = if ret_ref {
        ir::Ty::Ref(Box::new(ret_ir))
    } else {
        ret_ir
    };
    let mut lx = Lx::new(
        pb,
        t,
        ret_ir.clone(),
        t.ret.clone(),
        name.clone(),
        fd.unchecked,
    );
    lx.ret_ref = ret_ref;
    let _ = targs;
    let mut params = vec![];
    let mut read_only = vec![];
    let mut owned = vec![];
    for (k, p) in fd.params.iter().enumerate() {
        let ty = &t.vars[k].ty;
        let it = if fd.c_abi {
            lx.pb.ir_c_param(ty)
        } else {
            lx.pb.slot_ty(ty)
        };
        let ps = pass(g, fd, p.mode, ty);
        let lt = if ps == Pass::Ref {
            ir::Ty::Ref(Box::new(it))
        } else {
            it
        };
        let l = lx.new_local(&p.name, lt);
        lx.vars[k] = Some((l, ps == Pass::Ref));
        if ps == Pass::Ref && p.mode == ParamMode::Borrow {
            read_only.push(l);
        }
        params.push(l);
        if ps == Pass::Owned && !g.is_copy(ty) {
            owned.push(l);
        }
    }
    if let Some(body) = &fd.decl.body {
        lx.frames.push(Frame { owned, block: true });
        lx.enter_contract(body);
        lx.block(body);
        if t.ret == Ty::Unit {
            lx.check_ensures(None);
        }
        lx.pop_frame();
    }
    let mut body = lx.bufs.pop().unwrap();
    let ret_ir = if fd.decl.is_async {
        mark_async(&mut body, ret_ir)
    } else {
        ret_ir
    };
    ir::Func {
        name,
        params,
        ret: ret_ir,
        locals: lx.locals,
        body,
        extern_c: fd.extern_c.clone(),
        c_abi: fd.c_abi,
        c_varargs: fd.c_varargs,
        captures: vec![],
        read_only,
    }
}

/// A lambda body as its own function: captures are `Ref` locals filled from the closure
/// environment, params follow the parameter convention (Copy by value, else `Ref`).
fn lower_lambda(
    pb: &mut ProgB,
    t: &Tables,
    info: &LambdaInfo,
    body: &Block,
    name: String,
    unchecked: bool,
) -> ir::Func {
    if info.is_async {
        return lower_async_lambda(pb, t, info, body, name, unchecked);
    }
    let g = pb.g;
    let ret_ir = pb.ir_ty(&info.ret);
    let mut lx = Lx::new(
        pb,
        t,
        ret_ir.clone(),
        info.ret.clone(),
        name.clone(),
        unchecked,
    );
    let mut captures = vec![];
    for &(v, _) in &info.captures {
        let it = lx.pb.slot_ty(&t.vars[v].ty);
        let l = lx.new_local(&t.vars[v].name, ir::Ty::Ref(Box::new(it)));
        lx.vars[v] = Some((l, true));
        captures.push(l);
    }
    let mut params = vec![];
    for &v in &info.params {
        let ty = &t.vars[v].ty;
        let it = lx.pb.slot_ty(ty);
        let by_ref = !g.is_copy(ty) || info.inout;
        let lt = if by_ref {
            ir::Ty::Ref(Box::new(it))
        } else {
            it
        };
        let l = lx.new_local(&t.vars[v].name, lt);
        lx.vars[v] = Some((l, by_ref));
        params.push(l);
    }
    lx.frames.push(Frame {
        owned: vec![],
        block: true,
    });
    lx.block(body);
    lx.pop_frame();
    ir::Func {
        name,
        params,
        ret: ret_ir,
        locals: lx.locals,
        body: lx.bufs.pop().unwrap(),
        extern_c: None,
        c_abi: false,
        c_varargs: false,
        captures,
        read_only: vec![],
    }
}

fn mark_async(body: &mut Vec<S>, ret: ir::Ty) -> ir::Ty {
    let unit = ret == ir::Ty::Unit;
    body.insert(
        0,
        S::Eval(Rvalue::Builtin(
            ir::Builtin::AsyncFn,
            vec![Operand::Const(Const::Bool(unit))],
            ir::Ty::Unit,
        )),
    );
    ir::Ty::Receiver(Box::new(if unit {
        ir::Ty::Int(ir::IntTy::U8)
    } else {
        ret
    }))
}

fn lower_async_lambda(
    pb: &mut ProgB,
    t: &Tables,
    info: &LambdaInfo,
    body: &Block,
    name: String,
    unchecked: bool,
) -> ir::Func {
    let g = pb.g;
    let Ty::Task(value) = &info.ret else {
        unreachable!("checked: an async lambda returns a task")
    };
    let inputs: Vec<VarId> = info
        .captures
        .iter()
        .map(|c| c.0)
        .chain(info.params.iter().copied())
        .collect();

    let k = pb.lambdas.len();
    let fid = pb.funcs.len() + k;
    pb.lambdas.push(None);
    let value_ir = pb.ir_ty(value);
    let mut lx = Lx::new(
        pb,
        t,
        value_ir.clone(),
        (**value).clone(),
        name.clone(),
        unchecked,
    );
    let mut params = vec![];
    let mut owned = vec![];
    for &v in &inputs {
        let ty = &t.vars[v].ty;
        let it = lx.pb.slot_ty(ty);
        let l = lx.new_local(&t.vars[v].name, it);
        lx.vars[v] = Some((l, false));
        params.push(l);
        if !g.is_copy(ty) {
            owned.push(l);
        }
    }
    lx.frames.push(Frame { owned, block: true });
    lx.block(body);
    lx.pop_frame();
    let locals = lx.locals;
    let mut stmts = lx.bufs.pop().unwrap();
    let ret = mark_async(&mut stmts, value_ir);
    pb.lambdas[k] = Some(ir::Func {
        name: name.clone(),
        params,
        ret: ret.clone(),
        locals,
        body: stmts,
        extern_c: None,
        c_abi: false,
        c_varargs: false,
        captures: vec![],
        read_only: vec![],
    });

    let mut lx = Lx::new(pb, t, ret.clone(), info.ret.clone(), name.clone(), false);
    lx.frames.push(Frame {
        owned: vec![],
        block: true,
    });
    let mut own = vec![];
    let mut args = vec![];
    for (i, &v) in inputs.iter().enumerate() {
        let ty = &t.vars[v].ty;
        let it = lx.pb.slot_ty(ty);
        let by_ref = i < info.captures.len() || !g.is_copy(ty);
        let lt = if by_ref {
            ir::Ty::Ref(Box::new(it))
        } else {
            it
        };
        let l = lx.new_local(&t.vars[v].name, lt);
        own.push(l);
        let place = if by_ref {
            Place::Deref(Box::new(local(l)))
        } else {
            local(l)
        };
        args.push(lx.consume(Val::Place(place), ty));
    }
    lx.cur = Some(body.span);
    lx.mark_loc();
    let task = lx.new_local("task", ret.clone());
    lx.emit(S::Assign(local(task), Rvalue::Call(fid, args)));
    lx.emit(S::Return(Some(cp(local(task)))));
    let params = own.split_off(info.captures.len());
    ir::Func {
        name: format!("{name}.start"),
        params,
        ret,
        locals: lx.locals,
        body: lx.bufs.pop().unwrap(),
        extern_c: None,
        c_abi: false,
        c_varargs: false,
        captures: own,
        read_only: vec![],
    }
}

enum Named {
    Fn(FnId, ir::FuncId),
    Variant(ir::TypeId, usize),
}

fn lower_fn_value(
    pb: &mut ProgB,
    t: &Tables,
    named: Named,
    ps: &[Ty],
    ret: &Ty,
    name: String,
    used_at: dg_ast::Span,
) -> ir::Func {
    let g = pb.g;
    let ret_ir = pb.ir_ty(ret);
    let mut lx = Lx::new(pb, t, ret_ir.clone(), ret.clone(), name.clone(), false);
    lx.frames.push(Frame {
        owned: vec![],
        block: true,
    });
    let mut params = vec![];
    let mut args = vec![];
    for (i, ty) in ps.iter().enumerate() {
        let it = lx.pb.slot_ty(ty);
        let copy = g.is_copy(ty);
        let lt = if copy { it } else { ir::Ty::Ref(Box::new(it)) };
        let l = lx.new_local(&format!("p{i}"), lt);
        params.push(l);
        let place = if copy {
            local(l)
        } else {
            Place::Deref(Box::new(local(l)))
        };
        let how = match named {
            Named::Fn(f, _) => pass(g, &g.fns[f], g.fns[f].params[i].mode, ty),
            Named::Variant(..) => Pass::Owned,
        };
        args.push(match how {
            Pass::Ref => cp(local(l)),
            Pass::ByVal => cp(place),
            Pass::Owned => lx.consume(Val::Place(place), ty),
        });
    }
    if matches!(named, Named::Fn(..)) {
        lx.cur = Some(used_at);
        lx.mark_loc();
    }
    let call = match named {
        Named::Fn(_, fid) => Rvalue::Call(fid, args),
        Named::Variant(tid, k) => Rvalue::Variant(tid, k as u32, args),
    };
    if ret_ir == ir::Ty::Unit {
        lx.emit(S::Eval(call));
        lx.emit(S::Return(None));
    } else {
        let r = lx.new_local("ret", ret_ir.clone());
        lx.emit(S::Assign(local(r), call));
        lx.emit(S::Return(Some(cp(local(r)))));
    }
    ir::Func {
        name,
        params,
        ret: ret_ir,
        locals: lx.locals,
        body: lx.bufs.pop().unwrap(),
        extern_c: None,
        c_abi: false,
        c_varargs: false,
        captures: vec![],
        read_only: vec![],
    }
}

fn place_indexed(p: &Place) -> bool {
    match p {
        Place::Local(_) => false,
        Place::Deref(b) | Place::Field(b, _) | Place::VariantField(b, ..) => place_indexed(b),
        Place::Index(..) | Place::IndexU(..) => true,
    }
}

fn op_indexed(o: &Operand) -> bool {
    matches!(o, Operand::Copy(p) if place_indexed(p))
}

/// Whether running `s` can panic (so it needs the source location recorded first). Unknown ops
/// count as panicking; only provably safe ones are listed.
fn may_panic(s: &S) -> bool {
    use ir::{BinOp as B, Builtin as Bi};
    let (target, rv) = match s {
        S::Assign(p, rv) => (place_indexed(p), rv),
        S::Eval(rv) => (false, rv),
        S::Drop(p) | S::Switch { scrut: p, .. } => return place_indexed(p),
        S::If { cond: o, .. } | S::Return(Some(o)) => return op_indexed(o),
        _ => return false,
    };
    target
        || match rv {
            Rvalue::Use(o) | Rvalue::Un(ir::UnOp::Not, o) => op_indexed(o),
            Rvalue::Ref(p) | Rvalue::Tag(p) => place_indexed(p),
            Rvalue::Zero(_) => false,
            Rvalue::Bin(op, a, b) => {
                !matches!(
                    op,
                    B::WrapAdd
                        | B::WrapSub
                        | B::WrapMul
                        | B::BitAnd
                        | B::BitOr
                        | B::BitXor
                        | B::Eq
                        | B::Ne
                        | B::Lt
                        | B::Le
                        | B::Gt
                        | B::Ge
                ) || op_indexed(a)
                    || op_indexed(b)
            }
            Rvalue::Builtin(b, args, _) => {
                !matches!(
                    b,
                    Bi::SetLoc
                        | Bi::PrintStr
                        | Bi::StrLen
                        | Bi::ListLen
                        | Bi::DictLen
                        | Bi::CharIsDigit
                        | Bi::CharIsAlpha
                        | Bi::CharIsSpace
                        | Bi::FloatSqrt
                        | Bi::FloatAbs
                ) || args.iter().any(op_indexed)
            }
            _ => true,
        }
}

/// Plain data ops: they never run user code, so a location set before them stays current.
fn simple(s: &S) -> bool {
    match s {
        S::Assign(_, rv) | S::Eval(rv) => matches!(
            rv,
            Rvalue::Use(_)
                | Rvalue::Ref(_)
                | Rvalue::Bin(..)
                | Rvalue::Un(..)
                | Rvalue::Cast(..)
                | Rvalue::Tag(_)
                | Rvalue::Zero(_)
        ),
        S::Drop(_) => true,
        _ => false,
    }
}

fn is_contract(s: &Stmt) -> bool {
    matches!(s.kind, StmtKind::Contract(..))
}

fn has_contract(body: &Block) -> bool {
    body.stmts.first().is_some_and(is_contract)
}

fn panic_stmt(msg: &str) -> S {
    S::Eval(Rvalue::Builtin(
        ir::Builtin::Panic,
        vec![Operand::Const(Const::Str(msg.into()))],
        ir::Ty::Never,
    ))
}

fn unreachable_stmt() -> S {
    S::Eval(Rvalue::Builtin(
        ir::Builtin::Unreachable,
        vec![Operand::Const(Const::Str("unreachable".into()))],
        ir::Ty::Never,
    ))
}

fn local(l: LocalId) -> Place {
    Place::Local(l)
}
fn cp(p: Place) -> Operand {
    Operand::Copy(p)
}
fn bool_c(b: bool) -> Operand {
    Operand::Const(Const::Bool(b))
}

impl<'a, 'g> Lx<'a, 'g> {
    fn new(
        pb: &'a mut ProgB<'g>,
        t: &'a Tables,
        ret_ir: ir::Ty,
        ret_ty: Ty,
        name: String,
        unchecked: bool,
    ) -> Self {
        Lx {
            g: pb.g,
            pb,
            t,
            locals: vec![],
            vars: vec![None; t.vars.len()],
            or_vars: HashSet::new(),
            frames: vec![],
            bufs: vec![vec![]],
            loop_depths: vec![],
            ret_ir,
            ret_ty,
            ret_ref: false,
            name,
            nlambda: 0,
            unchecked,
            cur: None,
            last_loc: None,
            ensures: vec![],
            olds: HashMap::new(),
        }
    }

    // ------------------------------------------------------------ plumbing

    fn mark_loc(&mut self) {
        let Some(span) = self.cur else { return };
        let loc = self.pb.loc(span);
        if self.last_loc.as_ref() != Some(&loc) {
            if let Some(spans) = &mut self.pb.spans_of_locs {
                spans.insert(loc.clone(), span);
            }
            let set = S::Eval(Rvalue::Builtin(
                ir::Builtin::SetLoc,
                vec![Operand::Const(Const::Str(loc.clone()))],
                ir::Ty::Unit,
            ));
            self.bufs.last_mut().unwrap().push(set);
            self.last_loc = Some(loc);
        }
    }

    fn emit(&mut self, s: S) {
        if may_panic(&s) {
            self.mark_loc();
        }
        // anything but plain data ops may run other code (which sets its own location)
        if !simple(&s) {
            self.last_loc = None;
        }
        self.bufs.last_mut().unwrap().push(s);
    }
    fn sub(&mut self, f: impl FnOnce(&mut Self)) -> Vec<S> {
        self.bufs.push(vec![]);
        self.last_loc = None;
        f(self);
        self.last_loc = None;
        self.bufs.pop().unwrap()
    }
    fn new_local(&mut self, name: &str, ty: ir::Ty) -> LocalId {
        self.locals.push(ir::Local {
            name: name.to_string(),
            ty,
        });
        self.locals.len() - 1
    }
    fn tmp(&mut self, ty: &Ty) -> LocalId {
        let it = self.pb.slot_ty(ty);
        let name = if self.pb.sm.mark_statements {
            "$t"
        } else {
            "t"
        };
        self.new_local(name, it)
    }
    fn ty(&self, e: &Expr) -> Ty {
        self.t.expr_ty[&e.id].clone()
    }
    fn push_frame(&mut self, block: bool) {
        self.frames.push(Frame {
            owned: vec![],
            block,
        });
    }
    fn pop_frame(&mut self) {
        let f = self.frames.pop().unwrap();
        for l in f.owned.into_iter().rev() {
            self.emit(S::Drop(local(l)));
        }
    }
    /// Drops for every frame at index >= `down_to` (early exit), without popping.
    fn exit_drops(&mut self, down_to: usize) {
        let mut ds = vec![];
        for f in self.frames[down_to..].iter().rev() {
            for l in f.owned.iter().rev() {
                ds.push(S::Drop(local(*l)));
            }
        }
        for d in ds {
            self.emit(d);
        }
    }
    fn register(&mut self, l: LocalId) {
        self.frames.last_mut().unwrap().owned.push(l);
    }
    fn register_block(&mut self, l: LocalId) {
        self.frames
            .iter_mut()
            .rev()
            .find(|f| f.block)
            .unwrap()
            .owned
            .push(l);
    }
    /// Store an rvalue of type `ty` and classify it.
    fn assign_temp(&mut self, ty: &Ty, rv: Rvalue) -> Val {
        if matches!(ty, Ty::Unit | Ty::Never) {
            self.emit(S::Eval(rv));
            return Val::Unit;
        }
        let l = self.tmp(ty);
        self.emit(S::Assign(local(l), rv));
        if self.g.is_copy(ty) {
            Val::Op(cp(local(l)))
        } else {
            self.register(l);
            Val::Temp(l)
        }
    }
    /// A suspension point (`Await`, `TaskGroup`) of an async function: `assign_temp`, then the check that
    /// makes cancellation work. A task cancelled while suspended (a sibling in its group panicked) is
    /// resumed past the point with `Cancelled()` true and no value; it then runs the drops of a `return`
    /// (everything it owns, nothing it moved out) and finishes, so it runs no further user code. The
    /// result temp is registered only afterwards: the check drops it explicitly (`asynclower` zeroes it
    /// when there is no value).
    fn suspend(&mut self, ty: &Ty, rv: Rvalue) -> Val {
        if matches!(ty, Ty::Unit | Ty::Never) {
            self.emit(S::Eval(rv));
            self.cancel_check(None);
            return Val::Unit;
        }
        let l = self.tmp(ty);
        self.emit(S::Assign(local(l), rv));
        self.cancel_check((!self.g.is_copy(ty)).then_some(l));
        if self.g.is_copy(ty) {
            Val::Op(cp(local(l)))
        } else {
            self.register(l);
            Val::Temp(l)
        }
    }
    fn cancel_check(&mut self, res: Option<LocalId>) {
        let c = self.new_local("cancelled", ir::Ty::Bool);
        self.emit(S::Assign(
            local(c),
            Rvalue::Builtin(ir::Builtin::Cancelled, vec![], ir::Ty::Bool),
        ));
        let then = self.sub(|s| {
            if let Some(l) = res {
                s.emit(S::Drop(local(l)));
            }
            s.exit_drops(0);
            if s.ret_ir == ir::Ty::Unit {
                s.emit(S::Return(None));
            } else {
                let r = s.new_local("ret", s.ret_ir.clone());
                s.emit(S::Assign(local(r), Rvalue::Zero(s.ret_ir.clone())));
                s.emit(S::Return(Some(cp(local(r)))));
            }
        });
        self.emit(S::If {
            cond: cp(local(c)),
            then,
            els: vec![],
        });
    }
    /// A list / array index operand as `int` (other integer types are cast first).
    fn index_op(&mut self, i: &Expr, base: &Place, bty: &Ty) -> Operand {
        let ity = self.ty(i);
        let iv = self.expr(i);
        let mut io = self.read(iv, &ity);
        if ity == Ty::Int(ir::IntTy::U64) {
            // above i64::MAX it cannot be an index: panic like any out-of-range index
            // (the cast below would panic with the conversion message instead)
            let io = self.stabilize(io.clone(), &ity);
            let big = self.new_local("big", ir::Ty::Bool);
            let max = Operand::Const(Const::Int(i64::MAX as i128, ir::IntTy::U64));
            self.emit(S::Assign(
                local(big),
                Rvalue::Bin(ir::BinOp::Gt, io.clone(), max),
            ));
            let i64t = ir::Ty::Int(ir::IntTy::I64);
            let len = match bty {
                Ty::Array(_, n) => Operand::Const(Const::Int(*n as i128, ir::IntTy::I64)),
                _ => {
                    let it = self.pb.ir_ty(bty);
                    let r = self.new_local("r", ir::Ty::Ref(Box::new(it)));
                    self.emit(S::Assign(local(r), Rvalue::Ref(base.clone())));
                    let n = self.new_local("n", i64t.clone());
                    self.emit(S::Assign(
                        local(n),
                        Rvalue::Builtin(ir::Builtin::ListLen, vec![cp(local(r))], i64t.clone()),
                    ));
                    cp(local(n))
                }
            };
            let then = self.sub(|s| {
                s.push_frame(false);
                s.panic_fmt(vec![
                    FmtPart::Lit("chỉ số ngoài phạm vi: ".into()),
                    FmtPart::Val(io, ir::Ty::Int(ir::IntTy::U64)),
                    FmtPart::Lit(" (độ dài ".into()),
                    FmtPart::Val(len, i64t),
                    FmtPart::Lit(")".into()),
                ]);
                s.frames.pop();
            });
            self.emit(S::If {
                cond: cp(local(big)),
                then,
                els: vec![],
            });
        }
        if ity != crate::types::INT {
            let l = self.tmp(&crate::types::INT);
            let it = self.pb.ir_ty(&crate::types::INT);
            self.emit(S::Assign(local(l), Rvalue::Cast(io, it)));
            io = cp(local(l));
        }
        self.stabilize(io, &crate::types::INT)
    }
    /// `+ - *` on integers wrap inside an `@unchecked` function.
    fn arith(&self, op: ir::BinOp, ty: &Ty) -> ir::BinOp {
        match (self.unchecked && matches!(ty, Ty::Int(_)), op) {
            (true, ir::BinOp::Add) => ir::BinOp::WrapAdd,
            (true, ir::BinOp::Sub) => ir::BinOp::WrapSub,
            (true, ir::BinOp::Mul) => ir::BinOp::WrapMul,
            _ => op,
        }
    }
    fn stabilize(&mut self, op: Operand, ty: &Ty) -> Operand {
        match op {
            Operand::Const(_) => op,
            op => {
                let l = self.tmp(ty);
                self.emit(S::Assign(local(l), Rvalue::Use(op)));
                cp(local(l))
            }
        }
    }
    /// Non-consuming read (operand evaluated now for Copy types).
    fn read(&mut self, v: Val, ty: &Ty) -> Operand {
        match v {
            Val::Op(o) => o,
            Val::Temp(l) => cp(local(l)),
            Val::Place(p) if self.g.is_copy(ty) => self.stabilize(cp(p), ty),
            Val::Place(p) => cp(p),
            Val::Unit => Operand::Const(Const::Int(0, ir::IntTy::U8)),
        }
    }
    /// Owned value for a consuming position (clone places, take temps).
    fn consume(&mut self, v: Val, ty: &Ty) -> Operand {
        match v {
            Val::Temp(l) => {
                let top = self.frames.last_mut().unwrap();
                if let Some(i) = top.owned.iter().rposition(|x| *x == l) {
                    top.owned.remove(i);
                    cp(local(l))
                } else {
                    let it = self.pb.slot_ty(ty);
                    let n = self.new_local("t", it.clone());
                    self.emit(S::Assign(local(n), Rvalue::Use(cp(local(l)))));
                    self.emit(S::Assign(local(l), Rvalue::Zero(it)));
                    cp(local(n))
                }
            }
            Val::Place(p) if !self.g.is_copy(ty) => {
                let l = self.tmp(ty);
                self.emit(S::Assign(local(l), Rvalue::Clone(p)));
                cp(local(l))
            }
            v => self.read(v, ty),
        }
    }
    /// `Ref` operand for a borrowed / inout parameter.
    fn borrow(&mut self, v: Val, ty: &Ty) -> Operand {
        let p = match v {
            Val::Place(Place::Deref(b)) if matches!(*b, Place::Local(_)) => return cp(*b),
            Val::Place(p) => p,
            v => self.place_of(v, ty),
        };
        let it = self.pb.slot_ty(ty);
        let r = self.new_local("r", ir::Ty::Ref(Box::new(it)));
        self.emit(S::Assign(local(r), Rvalue::Ref(p)));
        cp(local(r))
    }
    fn place_of(&mut self, v: Val, ty: &Ty) -> Place {
        match v {
            Val::Place(p) => p,
            Val::Temp(l) => local(l),
            Val::Op(o) => {
                let l = self.tmp(ty);
                self.emit(S::Assign(local(l), Rvalue::Use(o)));
                if !self.g.is_copy(ty) {
                    self.register(l);
                }
                local(l)
            }
            Val::Unit => self.place_of(Val::Op(Operand::Const(Const::Int(0, ir::IntTy::U8))), ty),
        }
    }
    fn var_place(&self, v: VarId) -> Option<Place> {
        self.vars[v].map(|(l, r)| {
            if r {
                Place::Deref(Box::new(local(l)))
            } else {
                local(l)
            }
        })
    }
    /// Move a whole local variable: copy bits out, zero the variable.
    fn move_var(&mut self, e: &Expr) -> Operand {
        let Some(Res::Var(v)) = self.t.res.get(&e.id) else {
            unreachable!()
        };
        let ty = self.t.vars[*v].ty.clone();
        let p = self.var_place(*v).unwrap();
        let it = self.pb.slot_ty(&ty);
        let n = self.new_local("mv", it.clone());
        self.emit(S::Assign(local(n), Rvalue::Use(cp(p.clone()))));
        self.emit(S::Assign(p, Rvalue::Zero(it)));
        cp(local(n))
    }

    fn enter_contract(&mut self, body: &'g Block) {
        for s in body.stmts.iter().take_while(|s| is_contract(s)) {
            if matches!(s.kind, StmtKind::Contract(ContractKind::Requires, _)) {
                self.clause(ir::Clause::Requires, s);
            } else {
                self.ensures.push(s);
            }
        }
        let mut olds = vec![];
        for s in &self.ensures {
            if let StmtKind::Contract(_, cond) = &s.kind {
                self.find_olds(cond, &mut olds);
            }
        }
        for e in olds {
            let ExprKind::Call { args, .. } = &e.kind else {
                unreachable!()
            };
            let ty = self.ty(e);
            let l = self.tmp(&ty);
            let keep = self.sub(|s| {
                s.push_frame(false);
                let v = s.expr(&args[0].value);
                let op = s.read(v, &ty);
                s.emit(S::Assign(local(l), Rvalue::Use(op)));
                s.pop_frame();
            });
            self.emit(S::Contract(ir::Clause::Old, keep));
            self.olds.insert(e.id, l);
        }
    }

    fn find_olds(&self, e: &'g Expr, out: &mut Vec<&'g Expr>) {
        if matches!(self.t.res.get(&e.id), Some(Res::Call(CallRes::Old))) {
            out.push(e);
            return;
        }
        for c in children(e) {
            self.find_olds(c, out);
        }
    }

    fn check_ensures(&mut self, ret: Option<LocalId>) {
        if let (Some(v), Some(l)) = (self.t.result, ret) {
            self.vars[v] = Some((l, self.ret_ref));
        }
        for s in self.ensures.clone() {
            self.clause(ir::Clause::Ensures(ret), s);
        }
    }

    fn check_invariants(&mut self, body: &Block) {
        for s in body.stmts.iter().take_while(|s| is_contract(s)) {
            self.clause(ir::Clause::Invariant, s);
        }
    }

    fn clause(&mut self, clause: ir::Clause, s: &Stmt) {
        let StmtKind::Contract(kind, cond) = &s.kind else {
            unreachable!()
        };
        let src = &self.pb.sm.get(s.span.file).src;
        let words = src[s.span.lo as usize..s.span.hi as usize].split_whitespace();
        let text = words.skip(1).collect::<Vec<_>>().join(" ");
        let msg = format!("vi phạm `{}` của `{}`: {text}", kind.word(), self.name);
        let prev = self.cur.replace(s.span);
        let checks = self.sub(|s| {
            let ok = s.cond(cond);
            let els = s.sub(|s| s.emit(panic_stmt(&msg)));
            s.emit(S::If {
                cond: ok,
                then: vec![],
                els,
            });
        });
        self.cur = prev;
        self.emit(S::Contract(clause, checks));
    }

    // ------------------------------------------------------------ statements

    fn block(&mut self, b: &Block) {
        self.push_frame(true);
        for s in &b.stmts {
            self.stmt(s);
        }
        self.pop_frame();
    }

    fn cond(&mut self, c: &Expr) -> Operand {
        self.push_frame(false);
        let v = self.expr(c);
        let op = self.read(v, &Ty::Bool);
        let op = if self.frames.last().unwrap().owned.is_empty() {
            op
        } else {
            self.stabilize(op, &Ty::Bool)
        };
        self.pop_frame();
        op
    }

    fn stmt(&mut self, s: &Stmt) {
        let prev = self.cur.replace(s.span);
        if self.pb.sm.mark_statements {
            self.mark_loc();
        }
        self.stmt_inner(s);
        self.cur = prev;
    }
    fn stmt_inner(&mut self, s: &Stmt) {
        match &s.kind {
            StmtKind::Let { pat, value, .. } => {
                self.push_frame(false);
                let pty = self.t.pat_ty[&pat.id].clone();
                let v = self.expr(value);
                match &pat.kind {
                    PatKind::Ident(_) if matches!(self.t.pats.get(&pat.id), Some(PatRes::Bind(v)) if self.t.vars[*v].kind == crate::check::VKind::Bind) =>
                    {
                        // `let r = f(x)` with `f -> ref T`: a borrow into the argument
                        let Val::Place(p) = v else { unreachable!() };
                        self.bind_pat(pat, p);
                    }
                    PatKind::Ident(n) => {
                        let Some(PatRes::Bind(var)) = self.t.pats.get(&pat.id) else {
                            unreachable!()
                        };
                        let op = self.consume(v, &pty);
                        let it = self.pb.slot_ty(&pty);
                        let l = self.new_local(n, it);
                        self.emit(S::Assign(local(l), Rvalue::Use(op)));
                        self.vars[*var] = Some((l, false));
                        if !self.g.is_copy(&pty) {
                            self.register_block(l);
                        }
                    }
                    PatKind::Tuple(_) => {
                        let op = self.consume(v, &pty);
                        let l = self.tmp(&pty);
                        self.emit(S::Assign(local(l), Rvalue::Use(op)));
                        self.register(l);
                        self.destructure(pat, local(l));
                    }
                    _ => {
                        if let Val::Temp(_) | Val::Op(_) = v {
                            let _ = self.place_of(v, &pty);
                        }
                    }
                }
                self.pop_frame();
            }
            StmtKind::Assign { target, op, value } => {
                self.push_frame(false);
                let ty = self.ty(target);
                if let ExprKind::Index(d, k) = &target.kind {
                    if matches!(self.ty(d), Ty::Dict(..)) {
                        self.dict_assign(d, k, *op, value, &ty);
                        self.pop_frame();
                        return;
                    }
                }
                if *op == AssignOp::Set {
                    let nv = self.expr(value);
                    let newop = self.consume(nv, &ty);
                    let mut held = vec![];
                    self.hold(&newop, &ty, &mut held);
                    let tv = self.expr(target);
                    let tp = self.place_of(tv, &ty);
                    self.release(held);
                    if !self.g.is_copy(&ty) {
                        self.emit(S::Drop(tp.clone()));
                    }
                    self.emit(S::Assign(tp, Rvalue::Use(newop)));
                } else {
                    let rv = self.expr(value);
                    let rop = self.read(rv, &ty);
                    let tv = self.expr(target);
                    let tp = self.place_of(tv, &ty);
                    let bop = match op {
                        AssignOp::Add => ir::BinOp::Add,
                        AssignOp::Sub => ir::BinOp::Sub,
                        AssignOp::Mul => ir::BinOp::Mul,
                        AssignOp::Div => ir::BinOp::Div,
                        AssignOp::Mod => ir::BinOp::Mod,
                        AssignOp::Set => unreachable!(),
                    };
                    if ty == Ty::Str {
                        let t = self.tmp(&ty);
                        self.emit(S::Assign(local(t), Rvalue::Bin(bop, cp(tp.clone()), rop)));
                        self.emit(S::Drop(tp.clone()));
                        self.emit(S::Assign(tp, Rvalue::Use(cp(local(t)))));
                    } else {
                        let bop = self.arith(bop, &ty);
                        self.emit(S::Assign(tp.clone(), Rvalue::Bin(bop, cp(tp), rop)));
                    }
                }
                self.pop_frame();
            }
            StmtKind::Return(Some(e)) => self.ret(e),
            StmtKind::Return(None) => {
                self.check_ensures(None);
                self.exit_drops(0);
                self.emit(S::Return(None));
            }
            StmtKind::Break | StmtKind::Continue => {
                let d = *self.loop_depths.last().unwrap();
                self.exit_drops(d);
                self.emit(if matches!(s.kind, StmtKind::Break) {
                    S::Break
                } else {
                    S::Continue
                });
            }
            StmtKind::Pass | StmtKind::Contract(..) => {}
            StmtKind::If { branches, else_ } => self.lower_if(branches, else_.as_ref()),
            StmtKind::While { cond, body } => {
                let depth = self.frames.len();
                let infinite = matches!(cond.kind, ExprKind::Lit(Lit::Bool(true)));
                let b = self.sub(|s| {
                    s.loop_depths.push(depth);
                    s.check_invariants(body);
                    if !infinite {
                        let c = s.cond(cond);
                        s.emit(S::If {
                            cond: c,
                            then: vec![],
                            els: vec![S::Break],
                        });
                    }
                    s.block(body);
                    s.loop_depths.pop();
                });
                self.emit(S::Loop(b));
            }
            StmtKind::For { pat, iter, body } => self.lower_for(s, pat, iter, body),
            StmtKind::Match { scrut, arms } => {
                self.push_frame(false);
                let ty = self.ty(scrut);
                let v = self.expr(scrut);
                let place = match v {
                    Val::Place(p) => p,
                    v => self.place_of(v, &ty),
                };
                let switchable = matches!(&ty, Ty::Adt(a, _) if self.g.adts[*a].is_enum)
                    && arms
                        .iter()
                        .all(|a| self.irrefutable(&a.pat) || self.variant_head(&a.pat).is_some());
                if switchable {
                    let mut cases: Vec<(u32, Vec<S>)> = vec![];
                    let mut default = None;
                    for arm in arms {
                        if self.irrefutable(&arm.pat) {
                            default = Some(self.arm_body(&arm.pat, &arm.body, &place));
                            break;
                        }
                        let k = self.variant_head(&arm.pat).unwrap() as u32;
                        if cases.iter().any(|(c, _)| *c == k) {
                            continue;
                        }
                        let b = self.arm_body(&arm.pat, &arm.body, &place);
                        cases.push((k, b));
                    }
                    let default = default.unwrap_or_else(|| vec![unreachable_stmt()]);
                    self.emit(S::Switch {
                        scrut: place,
                        cases,
                        default,
                    });
                } else {
                    let mut tail = vec![unreachable_stmt()];
                    for arm in arms.iter().rev() {
                        let body = self.arm_body(&arm.pat, &arm.body, &place);
                        if self.irrefutable(&arm.pat) {
                            tail = body;
                            continue;
                        }
                        let ok = self.new_local("ok", ir::Ty::Bool);
                        let mut v = vec![S::Assign(local(ok), Rvalue::Use(bool_c(false)))];
                        v.extend(self.test(&[(&arm.pat, place.clone())], ok));
                        v.push(S::If {
                            cond: cp(local(ok)),
                            then: body,
                            els: tail,
                        });
                        tail = v;
                    }
                    for s in tail {
                        self.emit(s);
                    }
                }
                self.pop_frame();
            }
            StmtKind::Unsafe(b) => self.block(b),
            StmtKind::When { cond, body } => {
                if matches!(eval_when(cond, &self.g.target), Ok(true)) {
                    self.block(body);
                }
            }
            StmtKind::Expr(e) => {
                if self.t.tail_ret.contains(&s.id) {
                    self.ret(e);
                } else {
                    self.push_frame(false);
                    let _ = self.expr(e);
                    self.pop_frame();
                }
            }
        }
    }

    fn ret(&mut self, e: &Expr) {
        self.push_frame(false);
        let ty = self.ty(e);
        if ty == Ty::Never {
            let _ = self.expr(e);
        } else if self.ret_ir == ir::Ty::Unit {
            let _ = self.expr(e);
            self.check_ensures(None);
            self.exit_drops(0);
            self.emit(S::Return(None));
        } else if self.ret_ref {
            let v = self.expr(e);
            let p = self.place_of(v, &ty);
            let r = self.new_local("ret", self.ret_ir.clone());
            self.emit(S::Assign(local(r), Rvalue::Ref(p)));
            self.check_ensures(Some(r));
            self.exit_drops(0);
            self.emit(S::Return(Some(cp(local(r)))));
        } else {
            let op = if self.t.moves.contains(&e.id) {
                self.move_var(e)
            } else {
                let v = self.expr(e);
                self.consume(v, &ty)
            };
            let r = self.new_local("ret", self.ret_ir.clone());
            self.emit(S::Assign(local(r), Rvalue::Use(op)));
            self.check_ensures(Some(r));
            self.exit_drops(0);
            self.emit(S::Return(Some(cp(local(r)))));
        }
        self.frames.pop(); // dead code after the return: no drops
    }

    fn lower_if(&mut self, branches: &[(Expr, Block)], else_: Option<&Block>) {
        let (c, b) = &branches[0];
        let cond = self.cond(c);
        let then = self.sub(|s| s.block(b));
        let els = self.sub(|s| {
            if branches.len() > 1 {
                s.lower_if(&branches[1..], else_);
            } else if let Some(e) = else_ {
                s.block(e);
            }
        });
        self.emit(S::If { cond, then, els });
    }

    /// `d[k] = v` inserts; `d[k] op= v` reads (panics if missing), computes, inserts.
    fn dict_assign(&mut self, d: &Expr, k: &Expr, op: AssignOp, value: &Expr, vty: &Ty) {
        let dty = self.ty(d);
        let Ty::Dict(kty, _) = &dty else {
            unreachable!()
        };
        let kty = (**kty).clone();
        let vv = self.expr(value);
        let dv = self.expr(d);
        let r = self.borrow(dv, &dty);
        let kv = self.expr(k);
        let newop = if op == AssignOp::Set {
            self.consume(vv, vty)
        } else {
            let rop = self.read(vv, vty);
            let kr = self.read(kv.clone(), &kty);
            let vit = self.pb.slot_ty(vty);
            let slot = self.new_local("slot", ir::Ty::Ref(Box::new(vit.clone())));
            self.emit(S::Assign(
                local(slot),
                Rvalue::Builtin(
                    ir::Builtin::DictRef,
                    vec![r.clone(), kr],
                    ir::Ty::Ref(Box::new(vit)),
                ),
            ));
            let bop = match op {
                AssignOp::Add => ir::BinOp::Add,
                AssignOp::Sub => ir::BinOp::Sub,
                AssignOp::Mul => ir::BinOp::Mul,
                AssignOp::Div => ir::BinOp::Div,
                AssignOp::Mod => ir::BinOp::Mod,
                AssignOp::Set => unreachable!(),
            };
            // One hash lookup: compute in place through the value slot (same shape as `x op= v`).
            let tp = Place::Deref(Box::new(local(slot)));
            if *vty == Ty::Str {
                let t = self.tmp(vty);
                self.emit(S::Assign(local(t), Rvalue::Bin(bop, cp(tp.clone()), rop)));
                self.emit(S::Drop(tp.clone()));
                self.emit(S::Assign(tp, Rvalue::Use(cp(local(t)))));
            } else {
                let bop = self.arith(bop, vty);
                self.emit(S::Assign(tp.clone(), Rvalue::Bin(bop, cp(tp), rop)));
            }
            return;
        };
        let ko = self.consume(kv, &kty);
        self.emit(S::Eval(Rvalue::Builtin(
            ir::Builtin::DictInsert,
            vec![r, ko, newop],
            ir::Ty::Unit,
        )));
    }

    fn lower_for(&mut self, s: &Stmt, pat: &Pat, iter: &Expr, body: &Block) {
        self.push_frame(false);
        let depth = self.frames.len();
        let ety = self.t.pat_ty[&pat.id].clone();
        let it = match (&ety, self.t.range_for.contains(&s.id)) {
            (Ty::Int(it), true) => *it,
            _ => {
                // list iteration (a dict iterates over a snapshot of its keys)
                let mut lty = self.ty(iter);
                let mut v = self.expr(iter);
                if let Ty::Dict(k, _) = lty.clone() {
                    let r = self.borrow(v, &lty);
                    lty = Ty::List(k);
                    let lit = self.pb.ir_ty(&lty);
                    v = self
                        .assign_temp(&lty, Rvalue::Builtin(ir::Builtin::DictKeys, vec![r], lit));
                }
                let lp = self.place_of(v, &lty);
                let lit = self.pb.ir_ty(&lty);
                let r = self.new_local("it", ir::Ty::Ref(Box::new(lit)));
                self.emit(S::Assign(local(r), Rvalue::Ref(lp.clone())));
                let idx = self.new_local("i", ir::Ty::Int(ir::IntTy::I64));
                self.emit(S::Assign(
                    local(idx),
                    Rvalue::Use(Operand::Const(Const::Int(0, ir::IntTy::I64))),
                ));
                let b = self.sub(|s| {
                    s.loop_depths.push(depth);
                    s.check_invariants(body);
                    let n = s.new_local("n", ir::Ty::Int(ir::IntTy::I64));
                    let len = match &lty {
                        Ty::Array(_, k) => {
                            Rvalue::Use(Operand::Const(Const::Int(*k as i128, ir::IntTy::I64)))
                        }
                        _ => Rvalue::Builtin(
                            ir::Builtin::ListLen,
                            vec![cp(local(r))],
                            ir::Ty::Int(ir::IntTy::I64),
                        ),
                    };
                    s.emit(S::Assign(local(n), len));
                    let c = s.new_local("c", ir::Ty::Bool);
                    s.emit(S::Assign(
                        local(c),
                        Rvalue::Bin(ir::BinOp::Lt, cp(local(idx)), cp(local(n))),
                    ));
                    s.emit(S::If {
                        cond: cp(local(c)),
                        then: vec![],
                        els: vec![S::Break],
                    });
                    s.bind_pat(
                        pat,
                        Place::Index(Box::new(lp.clone()), Box::new(cp(local(idx)))),
                    );
                    s.emit(S::Assign(
                        local(idx),
                        Rvalue::Bin(
                            ir::BinOp::Add,
                            cp(local(idx)),
                            Operand::Const(Const::Int(1, ir::IntTy::I64)),
                        ),
                    ));
                    s.block(body);
                    s.loop_depths.pop();
                });
                self.emit(S::Loop(b));
                self.pop_frame();
                return;
            }
        };
        let ExprKind::Call { args, .. } = &iter.kind else {
            unreachable!()
        };
        let (lo, hi) = if args.len() == 2 {
            let a = self.expr(&args[0].value);
            let a = self.read(a, &ety);
            let b = self.expr(&args[1].value);
            (a, self.read(b, &ety))
        } else {
            let b = self.expr(&args[0].value);
            (Operand::Const(Const::Int(0, it)), self.read(b, &ety))
        };
        let cur = self.new_local("i", ir::Ty::Int(it));
        let end = self.new_local("end", ir::Ty::Int(it));
        self.emit(S::Assign(local(cur), Rvalue::Use(lo)));
        self.emit(S::Assign(local(end), Rvalue::Use(hi)));
        let has_invariant = has_contract(body);
        let b = self.sub(|s| {
            s.loop_depths.push(depth);
            if has_invariant {
                s.bind_pat(pat, local(cur));
                s.check_invariants(body);
            }
            let c = s.new_local("c", ir::Ty::Bool);
            s.emit(S::Assign(
                local(c),
                Rvalue::Bin(ir::BinOp::Lt, cp(local(cur)), cp(local(end))),
            ));
            s.emit(S::If {
                cond: cp(local(c)),
                then: vec![],
                els: vec![S::Break],
            });
            if !has_invariant {
                s.bind_pat(pat, local(cur));
            }
            s.emit(S::Assign(
                local(cur),
                Rvalue::Bin(
                    ir::BinOp::Add,
                    cp(local(cur)),
                    Operand::Const(Const::Int(1, it)),
                ),
            ));
            s.block(body);
            s.loop_depths.pop();
        });
        self.emit(S::Loop(b));
        self.pop_frame();
    }

    // ------------------------------------------------------------ patterns

    fn irrefutable(&self, p: &Pat) -> bool {
        match &p.kind {
            PatKind::Wild => true,
            PatKind::Ident(_) => matches!(self.t.pats.get(&p.id), Some(PatRes::Bind(_))),
            PatKind::Tuple(ps) => ps.iter().all(|p| self.irrefutable(p)),
            PatKind::Or(ps) => ps.iter().any(|p| self.irrefutable(p)),
            _ => false,
        }
    }
    /// Variant index if `p` is a variant pattern whose sub-patterns are all irrefutable.
    fn variant_head(&self, p: &Pat) -> Option<usize> {
        let Some(PatRes::Variant(k)) = self.t.pats.get(&p.id) else {
            return None;
        };
        match &p.kind {
            PatKind::Variant { args, .. } if !args.iter().all(|a| self.irrefutable(a)) => None,
            _ => Some(*k),
        }
    }

    fn arm_body(&mut self, pat: &Pat, body: &Block, place: &Place) -> Vec<S> {
        self.sub(|s| {
            s.bind_pat(pat, place.clone());
            s.block(body);
        })
    }

    /// Bind match/for variables: Copy types by value, others as Ref into the place.
    fn bind_pat(&mut self, p: &Pat, place: Place) {
        match &p.kind {
            PatKind::Ident(n) => {
                if let Some(PatRes::Bind(v)) = self.t.pats.get(&p.id) {
                    if !self.or_vars.contains(v) {
                        self.declare_binding(p, n, *v);
                    }
                    let (l, by_ref) = self.vars[*v].expect("declared above");
                    self.emit(S::Assign(
                        local(l),
                        if by_ref {
                            Rvalue::Ref(place)
                        } else {
                            Rvalue::Use(cp(place))
                        },
                    ));
                }
            }
            PatKind::Or(alts) => {
                let mut names = vec![];
                self.bindings(&alts[0], &mut names);
                if names.is_empty() {
                    return;
                }
                let outer = self.or_vars.clone();
                for (p, n, v) in names {
                    if self.or_vars.insert(v) {
                        self.declare_binding(p, n, v);
                    }
                }
                let mut tail = vec![];
                for (i, alt) in alts.iter().enumerate().rev() {
                    let bind = self.sub(|s| s.bind_pat(alt, place.clone()));
                    if i + 1 == alts.len() {
                        tail = bind;
                        continue;
                    }
                    let ok = self.new_local("ok", ir::Ty::Bool);
                    let mut v = vec![S::Assign(local(ok), Rvalue::Use(bool_c(false)))];
                    v.extend(self.test(&[(alt, place.clone())], ok));
                    v.push(S::If {
                        cond: cp(local(ok)),
                        then: bind,
                        els: tail,
                    });
                    tail = v;
                }
                for s in tail {
                    self.emit(s);
                }
                self.or_vars = outer;
            }
            PatKind::Variant { args, .. } => {
                if let Some(PatRes::Variant(k)) = self.t.pats.get(&p.id) {
                    let k = *k;
                    for (i, a) in args.iter().enumerate() {
                        self.bind_pat(a, Place::VariantField(Box::new(place.clone()), k, i));
                    }
                }
            }
            PatKind::Tuple(ps) => {
                for (i, a) in ps.iter().enumerate() {
                    self.bind_pat(a, Place::Field(Box::new(place.clone()), i));
                }
            }
            _ => {}
        }
    }

    fn declare_binding(&mut self, p: &Pat, name: &str, v: VarId) {
        let ty = &self.t.pat_ty[&p.id];
        let copy = self.g.is_copy(ty);
        let it = self.pb.slot_ty(ty);
        let it = if copy { it } else { ir::Ty::Ref(Box::new(it)) };
        self.vars[v] = Some((self.new_local(name, it), !copy));
    }

    fn bindings<'p>(&self, p: &'p Pat, out: &mut Vec<(&'p Pat, &'p str, VarId)>) {
        match &p.kind {
            PatKind::Ident(n) => {
                if let Some(PatRes::Bind(v)) = self.t.pats.get(&p.id) {
                    out.push((p, n, *v));
                }
            }
            PatKind::Variant { args: ps, .. } | PatKind::Tuple(ps) => {
                ps.iter().for_each(|a| self.bindings(a, out))
            }
            PatKind::Or(ps) => self.bindings(&ps[0], out),
            PatKind::Wild | PatKind::Path(_) | PatKind::Lit(_) => {}
        }
    }

    /// `let (a, b) = ...`: move fields out of the owned temporary.
    fn destructure(&mut self, p: &Pat, place: Place) {
        match &p.kind {
            PatKind::Ident(n) => {
                if let Some(PatRes::Bind(v)) = self.t.pats.get(&p.id) {
                    let ty = self.t.pat_ty[&p.id].clone();
                    let it = self.pb.slot_ty(&ty);
                    let l = self.new_local(n, it.clone());
                    self.emit(S::Assign(local(l), Rvalue::Use(cp(place.clone()))));
                    if !self.g.is_copy(&ty) {
                        self.emit(S::Assign(place, Rvalue::Zero(it)));
                        self.register_block(l);
                    }
                    self.vars[*v] = Some((l, false));
                }
            }
            PatKind::Tuple(ps) => {
                for (i, a) in ps.iter().enumerate() {
                    self.destructure(a, Place::Field(Box::new(place.clone()), i));
                }
            }
            _ => {}
        }
    }

    /// Statements that set `ok = true` iff all (pattern, place) pairs match.
    fn test(&mut self, items: &[(&Pat, Place)], ok: LocalId) -> Vec<S> {
        let Some(((p, pl), rest)) = items.split_first() else {
            return vec![S::Assign(local(ok), Rvalue::Use(bool_c(true)))];
        };
        match &p.kind {
            PatKind::Wild => self.test(rest, ok),
            PatKind::Ident(_) | PatKind::Path(_) | PatKind::Variant { .. } => {
                match self.t.pats.get(&p.id) {
                    Some(PatRes::Variant(k)) => {
                        let k = *k;
                        let args: &[Pat] = if let PatKind::Variant { args, .. } = &p.kind {
                            args
                        } else {
                            &[]
                        };
                        let mut sub: Vec<(&Pat, Place)> = args
                            .iter()
                            .enumerate()
                            .map(|(i, a)| (a, Place::VariantField(Box::new(pl.clone()), k, i)))
                            .collect();
                        sub.extend(rest.iter().cloned());
                        let tag = self.new_local("tag", ir::Ty::Int(ir::IntTy::U32));
                        let c = self.new_local("c", ir::Ty::Bool);
                        let inner = self.test(&sub, ok);
                        vec![
                            S::Assign(local(tag), Rvalue::Tag(pl.clone())),
                            S::Assign(
                                local(c),
                                Rvalue::Bin(
                                    ir::BinOp::Eq,
                                    cp(local(tag)),
                                    Operand::Const(Const::Int(k as i128, ir::IntTy::U32)),
                                ),
                            ),
                            S::If {
                                cond: cp(local(c)),
                                then: inner,
                                els: vec![],
                            },
                        ]
                    }
                    _ => self.test(rest, ok),
                }
            }
            PatKind::Or(alts) => {
                let hit = self.new_local("hit", ir::Ty::Bool);
                let mut v = vec![S::Assign(local(hit), Rvalue::Use(bool_c(false)))];
                for alt in alts {
                    let t = self.test(&[(alt, pl.clone())], hit);
                    v.push(S::If {
                        cond: cp(local(hit)),
                        then: vec![],
                        els: t,
                    });
                }
                v.push(S::If {
                    cond: cp(local(hit)),
                    then: self.test(rest, ok),
                    els: vec![],
                });
                v
            }
            PatKind::Tuple(ps) => {
                let mut sub: Vec<(&Pat, Place)> = ps
                    .iter()
                    .enumerate()
                    .map(|(i, a)| (a, Place::Field(Box::new(pl.clone()), i)))
                    .collect();
                sub.extend(rest.iter().cloned());
                self.test(&sub, ok)
            }
            PatKind::Lit(l) => {
                let ty = self.t.pat_ty[&p.id].clone();
                let c = self.new_local("c", ir::Ty::Bool);
                let rv = match (l, &ty) {
                    (Lit::Bool(true), _) => Rvalue::Use(cp(pl.clone())),
                    (Lit::Bool(false), _) => Rvalue::Un(ir::UnOp::Not, cp(pl.clone())),
                    (l, ty) => {
                        let k = match (l, ty) {
                            (Lit::Int(v), Ty::Int(i)) => Const::Int(*v as i128, *i),
                            (Lit::NegInt(v), Ty::Int(i)) => Const::Int(-(*v as i128), *i),
                            (Lit::Float(f), Ty::Float(ft)) => Const::Float(*f, *ft),
                            (Lit::Str(s), _) => Const::Str(s.clone()),
                            (Lit::Char(ch), _) => Const::Char(*ch),
                            _ => unreachable!(),
                        };
                        Rvalue::Bin(ir::BinOp::Eq, cp(pl.clone()), Operand::Const(k))
                    }
                };
                let inner = self.test(rest, ok);
                vec![
                    S::Assign(local(c), rv),
                    S::If {
                        cond: cp(local(c)),
                        then: inner,
                        els: vec![],
                    },
                ]
            }
        }
    }

    // ------------------------------------------------------------ expressions

    fn expr(&mut self, e: &Expr) -> Val {
        let prev = self.cur.replace(e.span);
        let v = self.expr_inner(e);
        self.cur = prev;
        v
    }
    fn expr_inner(&mut self, e: &Expr) -> Val {
        let ty = self.ty(e);
        match &e.kind {
            ExprKind::Lit(l) => match (l, &ty) {
                (Lit::Int(v), Ty::Int(i)) => Val::Op(Operand::Const(Const::Int(*v as i128, *i))),
                (Lit::NegInt(v), Ty::Int(i)) => {
                    Val::Op(Operand::Const(Const::Int(-(*v as i128), *i)))
                }
                (Lit::Float(f), Ty::Float(ft)) => Val::Op(Operand::Const(Const::Float(*f, *ft))),
                (Lit::Str(s), _) => Val::Op(Operand::Const(Const::Str(s.clone()))),
                (Lit::Char(c), _) => Val::Op(Operand::Const(Const::Char(*c))),
                (Lit::Bool(b), _) => Val::Op(bool_c(*b)),
                _ => unreachable!("literal type {ty:?}"),
            },
            ExprKind::FStr(parts) => {
                let ps = self.fmt_parts(parts);
                self.assign_temp(&Ty::Str, Rvalue::Format(ps))
            }
            ExprKind::Name(_) | ExprKind::Field(..) => match self.t.res.get(&e.id).cloned() {
                Some(Res::Var(v)) => match self.var_place(v) {
                    Some(p) => Val::Place(p),
                    None => Val::Unit,
                },
                Some(Res::Field(i)) => {
                    let ExprKind::Field(b, _) = &e.kind else {
                        unreachable!()
                    };
                    let bty = self.ty(b);
                    let bv = self.expr(b);
                    let bp = self.place_of(bv, &bty);
                    let fp = Place::Field(Box::new(bp), i);
                    let is_ref = matches!(&bty, Ty::Adt(a, _) if self.g.adts[*a].ref_fields.get(i) == Some(&true));
                    Val::Place(if is_ref {
                        Place::Deref(Box::new(fp))
                    } else {
                        fp
                    })
                }
                Some(Res::Const(c)) => {
                    let cd = &self.g.consts[c];
                    Val::Op(self.const_op(&cd.value, &cd.ty))
                }
                Some(Res::CFnPtr(f)) => {
                    let fid = self.pb.funcs[&(f, vec![])];
                    let it = self.pb.ir_c_param(&ty);
                    let l = self.new_local("cb", it);
                    self.emit(S::Assign(local(l), Rvalue::CFnPtr(fid)));
                    Val::Op(cp(local(l)))
                }
                Some(r @ (Res::FnValue(..) | Res::VariantFn(..))) => {
                    let (Ty::Fn(ps, ret) | Ty::Clo(ps, ret, _)) = &ty else {
                        unreachable!("a function value has a function type")
                    };
                    let named = match r {
                        Res::FnValue(f, targs) => Named::Fn(f, self.pb.funcs[&(f, targs)]),
                        Res::VariantFn(t, k) => Named::Variant(self.pb.intern(&t), k),
                        _ => unreachable!(),
                    };
                    let name = format!("{}.lambda{}", self.name, self.nlambda);
                    self.nlambda += 1;
                    let fid = self.pb.funcs.len() + self.pb.lambdas.len();
                    let func = lower_fn_value(self.pb, self.t, named, ps, ret, name, e.span);
                    self.pb.lambdas.push(Some(func));
                    if matches!(ty, Ty::Clo(..)) {
                        return self.assign_temp(&ty, Rvalue::CloNew(fid, vec![]));
                    }
                    let fty = self.pb.ir_ty(&ty);
                    let l = self.new_local("f", fty);
                    self.emit(S::Assign(local(l), Rvalue::Closure(fid, vec![])));
                    Val::Op(cp(local(l)))
                }
                Some(Res::UnitVariant(t, k)) => {
                    let tid = self.pb.intern(&t);
                    self.assign_temp(&t, Rvalue::Variant(tid, k as u32, vec![]))
                }
                r => unreachable!("name/field without resolution: {r:?}"),
            },
            ExprKind::Index(a, i) if matches!(self.ty(a), Ty::Dict(..)) => {
                let aty = self.ty(a);
                let av = self.expr(a);
                let r = self.borrow(av, &aty);
                let kty = self.ty(i);
                let kv = self.expr(i);
                let ko = self.read(kv, &kty);
                let it = self.pb.ir_ty(&ty);
                self.assign_temp(&ty, Rvalue::Builtin(ir::Builtin::DictAt, vec![r, ko], it))
            }
            ExprKind::Index(a, i) => {
                let aty = self.ty(a);
                let av = self.expr(a);
                let ap = self.place_of(av, &aty);
                let io = self.index_op(i, &ap, &aty);
                Val::Place(Place::Index(Box::new(ap), Box::new(io)))
            }
            ExprKind::Call { callee, args } => self.call(e, &ty, callee, args),
            ExprKind::Try(x) => self.try_(x),
            ExprKind::Unary(UnOp::Neg, x) => {
                if let (ExprKind::Lit(Lit::Int(v)), Ty::Int(i)) = (&x.kind, &ty) {
                    return Val::Op(Operand::Const(Const::Int(-(*v as i128), *i)));
                }
                let xv = self.expr(x);
                let o = self.read(xv, &ty);
                let rv = match (self.unchecked, self.pb.ir_ty(&ty)) {
                    (true, ir::Ty::Int(k)) => {
                        Rvalue::Bin(ir::BinOp::WrapSub, Operand::Const(Const::Int(0, k)), o)
                    }
                    _ => Rvalue::Un(ir::UnOp::Neg, o),
                };
                self.assign_temp(&ty, rv)
            }
            ExprKind::Unary(UnOp::Not, x) => {
                let xv = self.expr(x);
                let o = self.read(xv, &Ty::Bool);
                self.assign_temp(&Ty::Bool, Rvalue::Un(ir::UnOp::Not, o))
            }
            ExprKind::Binary(op @ (BinOp::And | BinOp::Or), a, b) => {
                let r = self.new_local("b", ir::Ty::Bool);
                let av = self.expr(a);
                let ao = self.read(av, &Ty::Bool);
                self.emit(S::Assign(local(r), Rvalue::Use(ao)));
                let rhs = self.sub(|s| {
                    s.push_frame(false);
                    let bv = s.expr(b);
                    let bo = s.read(bv, &Ty::Bool);
                    s.emit(S::Assign(local(r), Rvalue::Use(bo)));
                    s.pop_frame();
                });
                let st = if *op == BinOp::And {
                    S::If {
                        cond: cp(local(r)),
                        then: rhs,
                        els: vec![],
                    }
                } else {
                    S::If {
                        cond: cp(local(r)),
                        then: vec![],
                        els: rhs,
                    }
                };
                self.emit(st);
                Val::Op(cp(local(r)))
            }
            ExprKind::Binary(op, a, b) => {
                let aty = self.ty(a);
                let av = self.expr(a);
                if !is_primitive(&aty) {
                    let pa = self.place_of(av, &aty);
                    let bv = self.expr(b);
                    let pb = self.place_of(bv, &aty);
                    return self.compare(*op, &aty, pa, pb);
                }
                let ao = self.read(av, &aty);
                let bv = self.expr(b);
                let bo = self.read(bv, &aty);
                let bop = match op {
                    BinOp::Add => ir::BinOp::Add,
                    BinOp::Sub => ir::BinOp::Sub,
                    BinOp::Mul => ir::BinOp::Mul,
                    BinOp::Div => ir::BinOp::Div,
                    BinOp::Mod => ir::BinOp::Mod,
                    BinOp::Eq => ir::BinOp::Eq,
                    BinOp::Ne => ir::BinOp::Ne,
                    BinOp::Lt => ir::BinOp::Lt,
                    BinOp::Le => ir::BinOp::Le,
                    BinOp::Gt => ir::BinOp::Gt,
                    BinOp::Ge => ir::BinOp::Ge,
                    BinOp::BitAnd => ir::BinOp::BitAnd,
                    BinOp::BitOr => ir::BinOp::BitOr,
                    BinOp::BitXor => ir::BinOp::BitXor,
                    BinOp::Shl => ir::BinOp::Shl,
                    BinOp::Shr => ir::BinOp::Shr,
                    BinOp::And | BinOp::Or => unreachable!(),
                };
                self.assign_temp(&ty, Rvalue::Bin(self.arith(bop, &ty), ao, bo))
            }
            ExprKind::If { cond, then, else_ } => {
                let c = self.cond(cond);
                let branch_ir = |this: &mut Self, branch: &Expr, dst: Option<usize>| {
                    this.sub(|s| {
                        s.push_frame(false);
                        if let Some(res) = dst {
                            if s.ty(branch) == Ty::Never {
                                let _ = s.expr(branch);
                            } else {
                                let op = s.consume_expr(branch);
                                s.emit(S::Assign(local(res), Rvalue::Use(op)));
                            }
                        } else {
                            let _ = s.expr(branch);
                        }
                        s.pop_frame();
                    })
                };
                if matches!(ty, Ty::Unit | Ty::Never) {
                    let then_s = branch_ir(self, then, None);
                    let els_s = branch_ir(self, else_, None);
                    self.emit(S::If {
                        cond: c,
                        then: then_s,
                        els: els_s,
                    });
                    Val::Unit
                } else {
                    let res = self.tmp(&ty);
                    let then_s = branch_ir(self, then, Some(res));
                    let els_s = branch_ir(self, else_, Some(res));
                    self.emit(S::If {
                        cond: c,
                        then: then_s,
                        els: els_s,
                    });
                    if self.g.is_copy(&ty) {
                        Val::Op(cp(local(res)))
                    } else {
                        self.register(res);
                        Val::Temp(res)
                    }
                }
            }
            ExprKind::Tuple(es) => {
                if es.is_empty() {
                    return Val::Unit;
                }
                let ops = self.consume_all(es.iter());
                let tid = self.pb.intern(&ty);
                self.assign_temp(&ty, Rvalue::Struct(tid, ops))
            }
            ExprKind::List(es) => {
                let ops = self.consume_all(es.iter());
                match &ty {
                    Ty::Array(el, _) => {
                        let eit = self.pb.slot_ty(el);
                        self.assign_temp(&ty, Rvalue::Array(eit, ops))
                    }
                    Ty::List(el) => {
                        let eit = self.pb.slot_ty(el);
                        self.assign_temp(&ty, Rvalue::List(eit, ops))
                    }
                    _ => unreachable!(),
                }
            }
            ExprKind::Dict(kvs) => {
                let Ty::Dict(k, v) = &ty else { unreachable!() };
                let mut held = vec![];
                let pairs = kvs
                    .iter()
                    .map(|(a, b)| (self.held_expr(a, &mut held), self.held_expr(b, &mut held)))
                    .collect();
                self.release(held);
                let (kit, vit) = (self.pb.slot_ty(k), self.pb.slot_ty(v));
                self.assign_temp(&ty, Rvalue::Dict(kit, vit, pairs))
            }
            ExprKind::Lambda { body, .. } if matches!(&ty, Ty::Clo(..)) => {
                self.closure_heap(e, &ty, body)
            }
            ExprKind::Lambda { body, .. } => self.closure(e, body),
            ExprKind::Types(_) => unreachable!("checked: types are not values"),
            ExprKind::Await(inner) => {
                if matches!(
                    self.t.res.get(&inner.id),
                    Some(Res::Call(CallRes::TaskGroup))
                ) {
                    return self.expr(inner); // `await task.group(..)`: the value of the body
                }
                if matches!(
                    self.t.res.get(&inner.id),
                    Some(Res::Call(CallRes::Builtin(BM::Ir(
                        ir::Builtin::ChannelRecv
                    ))))
                ) {
                    // `await rx.recv()`: wait on a shared end of the channel (the IR `Await` consumes it)
                    let ExprKind::Call { callee, .. } = &inner.kind else {
                        unreachable!()
                    };
                    let ExprKind::Field(r, _) = &callee.kind else {
                        unreachable!()
                    };
                    let rty = self.ty(r);
                    let rv = self.expr(r);
                    let op = self.consume(rv, &rty);
                    let it = self.pb.ir_ty(&ty);
                    return self.suspend(&ty, Rvalue::Builtin(ir::Builtin::Await, vec![op], it));
                }
                let op = if self.t.moves.contains(&inner.id) {
                    self.move_var(inner)
                } else {
                    self.consume_expr(inner)
                };
                let it = self.pb.ir_ty(&ty);
                self.suspend(&ty, Rvalue::Builtin(ir::Builtin::Await, vec![op], it))
            }
        }
    }

    /// `Rvalue::Closure` over a new function for the lambda body; captures are borrows of the
    /// variables as seen here.
    fn closure(&mut self, e: &Expr, body: &Block) -> Val {
        let t = self.t;
        let info = &t.lambdas[&e.id];
        let caps: Vec<Operand> = info
            .captures
            .iter()
            .map(|&(v, _)| {
                let p = self.var_place(v).expect("captured variable is lowered");
                self.borrow(Val::Place(p), &t.vars[v].ty)
            })
            .collect();
        let name = format!("{}.lambda{}", self.name, self.nlambda);
        self.nlambda += 1;
        let k = self.pb.lambdas.len();
        let fid = self.pb.funcs.len() + k;
        self.pb.lambdas.push(None);
        let func = lower_lambda(self.pb, t, info, body, name, self.unchecked);
        let fty = ir::Ty::Fn(
            func.params
                .iter()
                .map(|&l| func.locals[l].ty.clone())
                .collect(),
            Box::new(func.ret.clone()),
        );
        self.pb.lambdas[k] = Some(func);
        let l = self.new_local("f", fty);
        self.emit(S::Assign(local(l), Rvalue::Closure(fid, caps)));
        Val::Op(cp(local(l)))
    }

    /// Escaping closure: `Rvalue::CloNew` over a new function for the lambda body; every capture
    /// is copied (cloned) into the closure's heap environment.
    fn closure_heap(&mut self, e: &Expr, ty: &Ty, body: &Block) -> Val {
        let t = self.t;
        let info = &t.lambdas[&e.id];
        let caps: Vec<Operand> = info
            .captures
            .iter()
            .map(|&(v, _)| {
                let p = self.var_place(v).expect("captured variable is lowered");
                self.consume(Val::Place(p), &t.vars[v].ty)
            })
            .collect();
        let name = format!("{}.lambda{}", self.name, self.nlambda);
        self.nlambda += 1;
        let k = self.pb.lambdas.len();
        let fid = self.pb.funcs.len() + k;
        self.pb.lambdas.push(None);
        let func = lower_lambda(self.pb, t, info, body, name, self.unchecked);
        self.pb.lambdas[k] = Some(func);
        self.assign_temp(ty, Rvalue::CloNew(fid, caps))
    }

    /// Borrowed `Ty::Fn` view of a `Clo` operand (for a plain `fn` parameter).
    fn fn_view(&mut self, o: Operand, at: &Ty) -> Operand {
        let Ty::Clo(ps, r, _) = at else { return o };
        let fty = self.pb.ir_ty(&Ty::Fn(ps.clone(), r.clone()));
        let l = self.new_local("fv", fty);
        self.emit(S::Assign(local(l), Rvalue::CloView(o)));
        cp(local(l))
    }

    /// Inline a `const` value (checked by `resolve::check_const`).
    fn const_op(&mut self, e: &Expr, ty: &Ty) -> Operand {
        let k = match (&e.kind, ty) {
            (ExprKind::Lit(Lit::Int(v)), Ty::Int(i)) => Const::Int(*v as i128, *i),
            (ExprKind::Lit(Lit::Int(v)), Ty::Float(f)) => Const::Float(*v as f64, *f),
            (ExprKind::Lit(Lit::Float(v)), Ty::Float(f)) => Const::Float(*v, *f),
            (ExprKind::Lit(Lit::Str(v)), _) => Const::Str(v.clone()),
            (ExprKind::Lit(Lit::Bool(b)), _) => Const::Bool(*b),
            (ExprKind::Unary(UnOp::Neg, x), _) => match self.const_op(x, ty) {
                Operand::Const(Const::Int(v, i)) => Const::Int(-v, i),
                Operand::Const(Const::Float(v, f)) => Const::Float(-v, f),
                _ => unreachable!("checked const"),
            },
            (ExprKind::List(es), Ty::Array(el, _)) => {
                let ops = es.iter().map(|x| self.const_op(x, el)).collect();
                let eit = self.pb.slot_ty(el);
                let v = self.assign_temp(ty, Rvalue::Array(eit, ops));
                return self.read(v, ty);
            }
            (ExprKind::Call { args, .. }, Ty::Adt(a, _)) => {
                let ad = &self.g.adts[*a];
                let mut ops = vec![None; ad.fields.len()];
                for (i, arg) in args.iter().enumerate() {
                    let k = const_field(ad, i, arg).unwrap();
                    ops[k] = Some(self.const_op(&arg.value, &ad.fields[k].1));
                }
                let tid = self.pb.intern(ty);
                let ops = ops.into_iter().map(Option::unwrap).collect();
                let v = self.assign_temp(ty, Rvalue::Struct(tid, ops));
                return self.read(v, ty);
            }
            _ => unreachable!("checked const"),
        };
        Operand::Const(k)
    }

    fn consume_expr(&mut self, e: &Expr) -> Operand {
        let ty = self.ty(e);
        let v = self.expr(e);
        self.consume(v, &ty)
    }

    fn hold(&mut self, op: &Operand, ty: &Ty, held: &mut Vec<LocalId>) {
        if let Operand::Copy(Place::Local(l)) = op {
            if !self.g.is_copy(ty) {
                self.register(*l);
                held.push(*l);
            }
        }
    }

    fn release(&mut self, held: Vec<LocalId>) {
        let owned = &mut self.frames.last_mut().unwrap().owned;
        owned.retain(|l| !held.contains(l));
    }

    fn held_expr(&mut self, e: &Expr, held: &mut Vec<LocalId>) -> Operand {
        let op = self.consume_expr(e);
        self.hold(&op, &self.ty(e), held);
        op
    }

    fn consume_all<'e>(&mut self, es: impl Iterator<Item = &'e Expr>) -> Vec<Operand> {
        let mut held = vec![];
        let ops = es.map(|e| self.held_expr(e, &mut held)).collect();
        self.release(held);
        ops
    }

    fn fmt_parts(&mut self, parts: &[FPart]) -> Vec<FmtPart> {
        let mut out = vec![];
        for p in parts {
            match p {
                FPart::Lit(s) => out.push(FmtPart::Lit(s.clone())),
                FPart::Expr(x) => self.fmt_val(x, &mut out),
                FPart::FmtDyn {
                    expr, spec, args, ..
                } => {
                    let (fs, wdyn, pdyn) =
                        crate::check::parse_spec_dyn(spec).expect("validated by checker");
                    let ty = self.ty(expr);
                    let v = self.expr(expr);
                    let o = self.read(v, &ty);
                    let it = self.pb.ir_ty(&ty);
                    let mut dims = args.iter();
                    let w = wdyn.then(|| self.fmt_dim(dims.next().unwrap(), "độ rộng", 1000));
                    let p = pdyn.then(|| self.fmt_dim(dims.next().unwrap(), "precision", 100));
                    out.push(FmtPart::SpecDyn(o, it, fs, w, p));
                }
                FPart::Fmt { expr, spec, .. } => {
                    let ty = self.ty(expr);
                    let v = self.expr(expr);
                    let o = self.read(v, &ty);
                    let it = self.pb.ir_ty(&ty);
                    out.push(FmtPart::Spec(
                        o,
                        it,
                        crate::check::parse_spec(spec).expect("validated by checker"),
                    ));
                }
            }
        }
        out
    }
    /// A nested `{expr}` width/precision as an `int` operand, panicking when it is negative or
    /// above `max` (the same limits as the literal forms).
    fn fmt_dim(&mut self, x: &Expr, what: &str, max: i128) -> Operand {
        let i64t = ir::Ty::Int(ir::IntTy::I64);
        let ty = self.ty(x);
        let v = self.expr(x);
        let mut o = self.read(v, &ty);
        if self.pb.ir_ty(&ty) != i64t {
            let l = self.new_local("dim", i64t.clone());
            self.emit(S::Assign(local(l), Rvalue::Cast(o, i64t.clone())));
            o = cp(local(l));
        }
        for (op, bound, msg) in [
            (
                ir::BinOp::Lt,
                0,
                format!("{what} định dạng không được âm: "),
            ),
            (
                ir::BinOp::Gt,
                max,
                format!("{what} định dạng quá lớn (tối đa {max}): "),
            ),
        ] {
            let c = self.new_local("bad", ir::Ty::Bool);
            self.emit(S::Assign(
                local(c),
                Rvalue::Bin(
                    op,
                    o.clone(),
                    Operand::Const(Const::Int(bound, ir::IntTy::I64)),
                ),
            ));
            let then = self.sub(|s| {
                s.push_frame(false);
                s.panic_fmt(vec![
                    FmtPart::Lit(msg),
                    FmtPart::Val(o.clone(), i64t.clone()),
                ]);
                s.pop_frame();
            });
            self.emit(S::If {
                cond: cp(local(c)),
                then,
                els: vec![],
            });
        }
        o
    }
    fn fmt_val(&mut self, x: &Expr, out: &mut Vec<FmtPart>) {
        let ty = self.ty(x);
        let v = self.expr(x);
        if let Val::Unit = v {
            return;
        }
        let o = self.read(v, &ty);
        let it = self.pb.ir_ty(&ty);
        out.push(FmtPart::Val(o, it));
    }

    fn try_(&mut self, x: &Expr) -> Val {
        let xt = self.ty(x);
        let op = self.consume_expr(x);
        let t = self.tmp(&xt);
        self.emit(S::Assign(local(t), Rvalue::Use(op)));
        self.register(t);
        let Ty::Adt(a, targs) = &xt else {
            unreachable!()
        };
        let is_result = *a == self.g.result;
        let tag = self.new_local("tag", ir::Ty::Int(ir::IntTy::U32));
        self.emit(S::Assign(local(tag), Rvalue::Tag(local(t))));
        let c = self.new_local("c", ir::Ty::Bool);
        self.emit(S::Assign(
            local(c),
            Rvalue::Bin(
                ir::BinOp::Eq,
                cp(local(tag)),
                Operand::Const(Const::Int(1, ir::IntTy::U32)),
            ),
        ));
        let rty = self.ret_ty.clone();
        let then = self.sub(|s| {
            let rtid = s.pb.intern(&rty);
            let ops = if is_result {
                let et = &targs[1];
                let eit = s.pb.slot_ty(et);
                let el = s.new_local("err", eit.clone());
                let f = Place::VariantField(Box::new(local(t)), 1, 0);
                s.emit(S::Assign(local(el), Rvalue::Use(cp(f.clone()))));
                if !self.g.is_copy(et) {
                    s.emit(S::Assign(f, Rvalue::Zero(eit)));
                }
                vec![cp(local(el))]
            } else {
                vec![]
            };
            let r = s.new_local("ret", s.ret_ir.clone());
            s.emit(S::Assign(local(r), Rvalue::Variant(rtid, 1, ops)));
            s.check_ensures(Some(r));
            s.exit_drops(0);
            s.emit(S::Return(Some(cp(local(r)))));
        });
        self.emit(S::If {
            cond: cp(local(c)),
            then,
            els: vec![],
        });
        let pt = targs[0].clone();
        let pit = self.pb.slot_ty(&pt);
        let p = self.new_local("t", pit.clone());
        let f = Place::VariantField(Box::new(local(t)), 0, 0);
        self.emit(S::Assign(local(p), Rvalue::Use(cp(f.clone()))));
        if self.g.is_copy(&pt) {
            Val::Op(cp(local(p)))
        } else {
            self.emit(S::Assign(f, Rvalue::Zero(pit)));
            self.register(p);
            Val::Temp(p)
        }
    }

    fn call(&mut self, e: &Expr, ty: &Ty, callee: &Expr, args: &[dg_ast::Arg]) -> Val {
        let Some(Res::Call(cr)) = self.t.res.get(&e.id).cloned() else {
            unreachable!("call without resolution")
        };
        let recv = match &callee.kind {
            ExprKind::Field(b, _) => Some(&**b),
            // `p.cast[U]()`
            ExprKind::Index(b, _) if matches!(cr, CallRes::Builtin(_)) => match &b.kind {
                ExprKind::Field(r, _) => Some(&**r),
                _ => None,
            },
            _ => None,
        };
        match cr {
            CallRes::Print => {
                if args.len() == 1
                    && self.ty(&args[0].value) == Ty::Str
                    && !matches!(args[0].value.kind, ExprKind::FStr(_))
                {
                    let v = self.expr(&args[0].value);
                    let o = self.read(v, &Ty::Str);
                    self.emit(S::Eval(Rvalue::Builtin(
                        ir::Builtin::PrintStr,
                        vec![o],
                        ir::Ty::Unit,
                    )));
                    return Val::Unit;
                }
                let mut parts = vec![];
                for (i, a) in args.iter().enumerate() {
                    if i > 0 {
                        parts.push(FmtPart::Lit(" ".into()));
                    }
                    match &a.value.kind {
                        ExprKind::FStr(ps) => {
                            let mut p = self.fmt_parts(ps);
                            parts.append(&mut p);
                        }
                        _ => self.fmt_val(&a.value, &mut parts),
                    }
                }
                let s = self.assign_temp(&Ty::Str, Rvalue::Format(parts));
                let o = self.read(s, &Ty::Str);
                self.emit(S::Eval(Rvalue::Builtin(
                    ir::Builtin::PrintStr,
                    vec![o],
                    ir::Ty::Unit,
                )));
                Val::Unit
            }
            CallRes::NullPtr => {
                let it = self.pb.ir_ty(ty);
                self.assign_temp(ty, Rvalue::Zero(it))
            }
            CallRes::Panic => {
                let v = self.expr(&args[0].value);
                let o = self.read(v, &Ty::Str);
                self.emit(S::Eval(Rvalue::Builtin(
                    ir::Builtin::Panic,
                    vec![o],
                    ir::Ty::Never,
                )));
                Val::Unit
            }
            CallRes::Struct { ty: st, order } => {
                let Ty::Adt(sa, _) = &st else { unreachable!() };
                let ref_fields = self.g.adts[*sa].ref_fields.clone();
                let mut held = vec![];
                let ops: Vec<Operand> = args
                    .iter()
                    .enumerate()
                    .map(|(i, a)| match order.iter().position(|&o| o == i) {
                        // `x: ref T` field: store a borrow of the `-> ref T` call's result
                        Some(k) if ref_fields[k] => {
                            let v = self.expr(&a.value);
                            let aty = self.ty(&a.value);
                            let Val::Place(p) = v else {
                                unreachable!("ref field argument is a place")
                            };
                            let it = self.pb.slot_ty(&aty);
                            let l = self.new_local("rf", ir::Ty::Ref(Box::new(it)));
                            self.emit(S::Assign(local(l), Rvalue::Ref(p)));
                            cp(local(l))
                        }
                        _ => self.held_expr(&a.value, &mut held),
                    })
                    .collect();
                self.release(held);
                let ops = order.iter().map(|&i| ops[i].clone()).collect();
                let tid = self.pb.intern(&st);
                self.assign_temp(&st, Rvalue::Struct(tid, ops))
            }
            CallRes::Union { ty: ut, field } => {
                // a union is built as Zero + one member assignment
                let it = self.pb.ir_ty(&ut);
                let l = self.tmp(&ut);
                self.emit(S::Assign(local(l), Rvalue::Zero(it)));
                let op = self.consume_expr(&args[0].value);
                let fp = Place::Field(Box::new(local(l)), field);
                self.emit(S::Assign(fp, Rvalue::Use(op)));
                Val::Op(cp(local(l)))
            }
            CallRes::Variant { ty: vt, idx } => {
                let ops = self.consume_all(args.iter().map(|a| &a.value));
                let tid = self.pb.intern(&vt);
                self.assign_temp(&vt, Rvalue::Variant(tid, idx as u32, ops))
            }
            CallRes::Fn {
                f,
                targs,
                order,
                method,
            } => {
                let fd = &self.g.fns[f];
                let fid = self.pb.funcs[&(f, targs.clone())];
                let skip = method as usize;
                let mut ops: Vec<Option<Operand>> = vec![None; fd.params.len()];
                let mut held = vec![];
                if let Some(r) = recv.filter(|_| method) {
                    ops[0] = Some(self.arg(fd, 0, &targs, r, &mut held));
                }
                let mut extra = vec![];
                for (i, a) in args.iter().enumerate() {
                    match order.iter().position(|&o| o == i) {
                        Some(k) => {
                            let op = self.arg(fd, k + skip, &targs, &a.value, &mut held);
                            ops[k + skip] = Some(op);
                        }
                        // `@c_varargs` extra argument: by value (str stays a str)
                        None => {
                            let aty = self.ty(&a.value);
                            let v = self.expr(&a.value);
                            extra.push(self.read(v, &aty));
                        }
                    }
                }
                self.release(held);
                let mut ops: Vec<Operand> = ops.into_iter().map(|o| o.unwrap()).collect();
                ops.extend(extra);
                if fd.decl.ret_ref {
                    // the result is a borrow: use it as a place
                    let it = self.pb.ir_ty(ty);
                    let r = self.new_local("rr", ir::Ty::Ref(Box::new(it)));
                    self.emit(S::Assign(local(r), Rvalue::Call(fid, ops)));
                    return Val::Place(Place::Deref(Box::new(local(r))));
                }
                self.assign_temp(ty, Rvalue::Call(fid, ops))
            }
            CallRes::Builtin(bm) => {
                let r = recv.unwrap();
                let rty = self.ty(r);
                self.builtin(bm, ty, r, &rty, args)
            }
            CallRes::CallFn(v) => {
                let fty = self.t.vars[v].ty.clone();
                let (Ty::Fn(ps, _) | Ty::Clo(ps, _, _)) = &fty else {
                    unreachable!()
                };
                let p = self.var_place(v).unwrap();
                let f = self.read(Val::Place(p), &fty);
                let mut ops = vec![];
                for (a, pt) in args.iter().zip(ps) {
                    let av = self.expr(&a.value);
                    ops.push(if self.g.is_copy(pt) {
                        self.read(av, pt)
                    } else {
                        self.borrow(av, pt)
                    });
                }
                self.assign_temp(ty, Rvalue::CallFn(f, ops))
            }
            CallRes::CallCFn => {
                let cty = self.ty(callee);
                let Ty::CFn(ps, _) = &cty else { unreachable!() };
                let cv = self.expr(callee);
                let f = self.read(cv, &cty);
                let mut ops = vec![];
                for (a, pt) in args.iter().zip(ps) {
                    let av = self.expr(&a.value);
                    ops.push(self.read(av, pt)); // C-ABI params are all by value
                }
                self.assign_temp(ty, Rvalue::CallCFn(f, ops))
            }
            CallRes::CallExpr => {
                let cty = self.ty(callee);
                let Ty::Clo(ps, _, _) = &cty else {
                    unreachable!()
                };
                let cv = self.expr(callee);
                let f = self.read(cv, &cty);
                let mut ops = vec![];
                for (a, pt) in args.iter().zip(ps) {
                    let av = self.expr(&a.value);
                    ops.push(if self.g.is_copy(pt) {
                        self.read(av, pt)
                    } else {
                        self.borrow(av, pt)
                    });
                }
                self.assign_temp(ty, Rvalue::CallFn(f, ops))
            }
            CallRes::ThreadScope => {
                let a = &args[0].value;
                let aty = self.ty(a);
                let v = self.expr(a);
                let f = self.read(v, &aty);
                let f = self.fn_view(f, &aty);
                let it = self.pb.ir_ty(ty);
                self.assign_temp(ty, Rvalue::Builtin(ir::Builtin::ThreadScope, vec![f], it))
            }
            CallRes::TaskGroup => {
                let a = &args[0].value;
                let aty = self.ty(a);
                let v = self.expr(a);
                let f = self.read(v, &aty);
                let f = self.fn_view(f, &aty);
                let Ty::Task(r) = ty else { unreachable!() };
                let it = self.pb.ir_ty(r);
                self.suspend(r, Rvalue::Builtin(ir::Builtin::TaskGroup, vec![f], it))
            }
            CallRes::Sleep => {
                let a = &args[0].value;
                let v = self.expr(a);
                let ms = self.read(v, &crate::types::INT);
                let it = self.pb.ir_ty(ty);
                self.assign_temp(ty, Rvalue::Builtin(ir::Builtin::Sleep, vec![ms], it))
            }
            CallRes::JobCount => {
                let ops = args.iter().map(|a| self.consume_expr(&a.value)).collect();
                self.assign_temp(
                    ty,
                    Rvalue::Builtin(ir::Builtin::JobCount, ops, ir::Ty::Unit),
                )
            }
            CallRes::JobStart => {
                let a = &args[0].value;
                let op = if self.t.moves.contains(&a.id) {
                    self.move_var(a)
                } else {
                    self.consume_expr(a)
                };
                self.assign_temp(
                    ty,
                    Rvalue::Builtin(ir::Builtin::JobStart, vec![op], ir::Ty::Unit),
                )
            }
            CallRes::RcNew => {
                let a = &args[0].value;
                let op = if self.t.moves.contains(&a.id) {
                    self.move_var(a)
                } else {
                    self.consume_expr(a)
                };
                let it = self.pb.ir_ty(ty);
                self.assign_temp(ty, Rvalue::Builtin(ir::Builtin::RcNew, vec![op], it))
            }
            CallRes::Channel => {
                let it = self.pb.ir_ty(ty);
                self.assign_temp(ty, Rvalue::Builtin(ir::Builtin::ChannelNew, vec![], it))
            }
            CallRes::Old => Val::Op(cp(local(self.olds[&e.id]))),
            CallRes::Assert => {
                let c = self.expr(&args[0].value);
                let c = self.read(c, &Ty::Bool);
                let els = self.sub(|s| {
                    s.push_frame(false);
                    match args.get(1) {
                        Some(m) => {
                            let mv = s.expr(&m.value);
                            let mo = s.read(mv, &Ty::Str);
                            s.panic_fmt(vec![
                                FmtPart::Lit("assert thất bại: ".into()),
                                FmtPart::Val(mo, ir::Ty::Str),
                            ]);
                        }
                        None => s.emit(panic_stmt("assert thất bại")),
                    }
                    s.frames.pop(); // the panic never returns: nothing to drop
                });
                self.emit(S::If {
                    cond: c,
                    then: vec![],
                    els,
                });
                Val::Unit
            }
            CallRes::AssertEq => {
                let aty = self.ty(&args[0].value);
                let av = self.expr(&args[0].value);
                let (ao, bo, same);
                if is_primitive(&aty) {
                    ao = self.read(av, &aty);
                    let bv = self.expr(&args[1].value);
                    bo = self.read(bv, &aty);
                    same = Rvalue::Bin(ir::BinOp::Eq, ao.clone(), bo.clone());
                } else {
                    let pa = self.place_of(av, &aty);
                    let bv = self.expr(&args[1].value);
                    let pb = self.place_of(bv, &aty);
                    let v = self.compare(BinOp::Eq, &aty, pa.clone(), pb.clone());
                    same = Rvalue::Use(self.read(v, &Ty::Bool));
                    (ao, bo) = (cp(pa), cp(pb));
                }
                let c = self.new_local("c", ir::Ty::Bool);
                self.emit(S::Assign(local(c), same));
                let it = self.pb.slot_ty(&aty);
                let els = self.sub(|s| {
                    s.push_frame(false);
                    s.panic_fmt(vec![
                        FmtPart::Lit("assert_eq thất bại: ".into()),
                        FmtPart::Val(ao, it.clone()),
                        FmtPart::Lit(" != ".into()),
                        FmtPart::Val(bo, it),
                    ]);
                    s.frames.pop();
                });
                self.emit(S::If {
                    cond: cp(local(c)),
                    then: vec![],
                    els,
                });
                Val::Unit
            }
        }
    }

    fn compare(&mut self, op: BinOp, ty: &Ty, a: Place, b: Place) -> Val {
        let (cmp, a, b) = match op {
            BinOp::Eq | BinOp::Ne => (Cmp::Eq, a, b),
            BinOp::Lt => (Cmp::Lt, a, b),
            BinOp::Le => (Cmp::Le, a, b),
            BinOp::Gt => (Cmp::Lt, b, a),
            BinOp::Ge => (Cmp::Le, b, a),
            _ => unreachable!("not a comparison"),
        };
        if *ty == Ty::Unit {
            return Val::Op(bool_c(op == BinOp::Eq));
        }
        let ra = self.borrow(Val::Place(a), ty);
        let rb = self.borrow(Val::Place(b), ty);
        let f = self.pb.compare_fn(cmp, ty);
        let v = self.assign_temp(&Ty::Bool, Rvalue::Call(f, vec![ra, rb]));
        if op != BinOp::Ne {
            return v;
        }
        let o = self.read(v, &Ty::Bool);
        self.assign_temp(&Ty::Bool, Rvalue::Un(ir::UnOp::Not, o))
    }

    /// `panic(<formatted message>)`
    fn panic_fmt(&mut self, parts: Vec<FmtPart>) {
        let m = self.assign_temp(&Ty::Str, Rvalue::Format(parts));
        let o = self.read(m, &Ty::Str);
        self.emit(S::Eval(Rvalue::Builtin(
            ir::Builtin::Panic,
            vec![o],
            ir::Ty::Never,
        )));
    }

    fn arg(
        &mut self,
        fd: &FnDef,
        k: usize,
        targs: &[Ty],
        a: &Expr,
        held: &mut Vec<LocalId>,
    ) -> Operand {
        let p = &fd.params[k];
        let pty = p.ty.subst(targs);
        let at = self.ty(a);
        if fd.takes_pointer_for(p, &at) {
            let v = self.expr(a);
            return self.read(v, &at);
        }
        match pass(self.g, fd, p.mode, &pty) {
            Pass::Owned if self.t.moves.contains(&a.id) => {
                let op = self.move_var(a);
                self.hold(&op, &pty, held);
                op
            }
            Pass::Owned => self.held_expr(a, held),
            Pass::Ref => {
                let v = self.expr(a);
                self.borrow(v, &pty)
            }
            Pass::ByVal => {
                let at = self.ty(a);
                let v = self.expr(a);
                if matches!(pty, Ty::Fn(..)) && matches!(at, Ty::Clo(..)) {
                    let o = self.read(v, &at);
                    return self.fn_view(o, &at);
                }
                // a ready C function pointer given to a C callback parameter
                if matches!(pty, Ty::Fn(..)) && matches!(at, Ty::CFn(..)) {
                    return self.read(v, &at);
                }
                self.read(v, &pty)
            }
        }
    }

    fn builtin(&mut self, bm: BM, ty: &Ty, recv: &Expr, rty: &Ty, args: &[dg_ast::Arg]) -> Val {
        use ir::Builtin as B;
        let ity = self.pb.ir_ty(ty);
        match bm {
            BM::Ir(
                b @ (B::ListLen
                | B::ListPush
                | B::ListPop
                | B::ListRemove
                | B::ListInsert
                | B::ListExtend
                | B::ListClear
                | B::ListAsPtr
                | B::ListSlice
                | B::ArrayToStr),
            ) => {
                let rv = self.expr(recv);
                let r = self.borrow(rv, rty);
                let mut ops = vec![r];
                for (i, a) in args.iter().enumerate() {
                    let owned_elem = matches!((b, i), (B::ListPush, 0) | (B::ListInsert, 1));
                    let o = if owned_elem {
                        self.consume_expr(&a.value)
                    } else if b == B::ListExtend {
                        let aty = self.ty(&a.value);
                        let v = self.expr(&a.value);
                        self.borrow(v, &aty)
                    } else {
                        let v = self.expr(&a.value);
                        self.read(v, &crate::types::INT)
                    };
                    ops.push(o);
                }
                self.assign_temp(ty, Rvalue::Builtin(b, ops, ity))
            }
            BM::Ir(
                b @ (B::DictLen
                | B::DictGet
                | B::DictContains
                | B::DictInsert
                | B::DictRemove
                | B::DictKeys
                | B::DictValues
                | B::DictClear),
            ) => {
                let rv = self.expr(recv);
                let mut ops = vec![self.borrow(rv, rty)];
                let mut held = vec![];
                for a in args {
                    let o = if b == B::DictInsert {
                        self.held_expr(&a.value, &mut held)
                    } else {
                        let aty = self.ty(&a.value);
                        let v = self.expr(&a.value);
                        self.read(v, &aty)
                    };
                    ops.push(o);
                }
                self.release(held);
                self.assign_temp(ty, Rvalue::Builtin(b, ops, ity))
            }
            BM::Ir(B::GroupSpawn) => {
                let rv = self.expr(recv);
                let g = self.read(rv, rty);
                let a = &args[0].value;
                let t = if self.t.moves.contains(&a.id) {
                    self.move_var(a)
                } else {
                    self.consume_expr(a)
                };
                self.assign_temp(ty, Rvalue::Builtin(B::GroupSpawn, vec![g, t], ity))
            }
            BM::Ir(b @ B::RcPtrEq) => {
                let rv = self.expr(recv);
                let mut ops = vec![self.borrow(rv, rty)];
                let aty = self.ty(&args[0].value);
                let v = self.expr(&args[0].value);
                ops.push(self.borrow(v, &aty));
                self.assign_temp(ty, Rvalue::Builtin(b, ops, ity))
            }
            BM::RcUpdate => {
                let Ty::Rc(el, _) = rty else { unreachable!() };
                let pt = ir::Ty::Ref(Box::new(self.pb.slot_ty(el)));
                let rv = self.expr(recv);
                let r = self.borrow(rv, rty);
                let aty = self.ty(&args[0].value);
                let fv = self.expr(&args[0].value);
                let f = self.read(fv, &aty);
                let p = self.new_local("rv", pt.clone());
                self.emit(S::Assign(
                    local(p),
                    Rvalue::Builtin(B::RcBegin, vec![r.clone()], pt),
                ));
                self.emit(S::Eval(Rvalue::CallFn(f, vec![cp(local(p))])));
                self.emit(S::Eval(Rvalue::Builtin(B::RcEnd, vec![r], ir::Ty::Unit)));
                Val::Unit
            }
            BM::Ir(
                b @ (B::JoinWait
                | B::ChannelSend
                | B::ChannelRecv
                | B::ChannelNext
                | B::ChannelTryRecv
                | B::RcGet
                | B::RcSet
                | B::RcReplace
                | B::RcDowngrade
                | B::RcUpgrade),
            ) => {
                let rv = self.expr(recv);
                let mut ops = vec![self.borrow(rv, rty)];
                for a in args {
                    ops.push(if self.t.moves.contains(&a.value.id) {
                        self.move_var(&a.value)
                    } else {
                        self.consume_expr(&a.value)
                    });
                }
                let ity = if matches!(b, B::ChannelRecv | B::RcGet | B::RcReplace) {
                    self.pb.slot_ty(ty)
                } else {
                    ity
                };
                self.assign_temp(ty, Rvalue::Builtin(b, ops, ity))
            }
            BM::DictIsEmpty => {
                let rv = self.expr(recv);
                let r = self.borrow(rv, rty);
                let n = self.new_local("n", ir::Ty::Int(ir::IntTy::I64));
                self.emit(S::Assign(
                    local(n),
                    Rvalue::Builtin(B::DictLen, vec![r], ir::Ty::Int(ir::IntTy::I64)),
                ));
                self.assign_temp(
                    &Ty::Bool,
                    Rvalue::Bin(
                        ir::BinOp::Eq,
                        cp(local(n)),
                        Operand::Const(Const::Int(0, ir::IntTy::I64)),
                    ),
                )
            }
            BM::Ir(b) => {
                let rv = self.expr(recv);
                let mut ops = vec![self.read(rv, rty)];
                for a in args {
                    let aty = self.ty(&a.value);
                    let v = self.expr(&a.value);
                    // a spawned thread outlives this statement: it gets its own reference
                    if b == B::ScopeSpawn && matches!(aty, Ty::Clo(..)) {
                        ops.push(self.consume(v, &aty));
                    } else {
                        ops.push(self.read(v, &aty));
                    }
                }
                self.assign_temp(ty, Rvalue::Builtin(b, ops, ity))
            }
            BM::ArrayLen(n) => {
                let _ = self.expr(recv);
                Val::Op(Operand::Const(Const::Int(n as i128, ir::IntTy::I64)))
            }
            BM::ListSplitHalf => {
                let rv = self.expr(recv);
                let r = self.borrow(rv, rty);
                let i64t = ir::Ty::Int(ir::IntTy::I64);
                let int = |v: i128| Operand::Const(Const::Int(v, ir::IntTy::I64));
                let n = self.new_local("n", i64t.clone());
                self.emit(S::Assign(
                    local(n),
                    Rvalue::Builtin(B::ListLen, vec![r.clone()], i64t.clone()),
                ));
                let h = self.new_local("h", i64t);
                self.emit(S::Assign(
                    local(h),
                    Rvalue::Bin(ir::BinOp::Div, cp(local(n)), int(2)),
                ));
                let Ty::Tuple(parts) = ty else { unreachable!() };
                let lit = self.pb.ir_ty(&parts[0]);
                let a = self.tmp(&parts[0]);
                self.emit(S::Assign(
                    local(a),
                    Rvalue::Builtin(
                        B::ListSlice,
                        vec![r.clone(), int(0), cp(local(h))],
                        lit.clone(),
                    ),
                ));
                let b = self.tmp(&parts[1]);
                self.emit(S::Assign(
                    local(b),
                    Rvalue::Builtin(B::ListSlice, vec![r, cp(local(h)), cp(local(n))], lit),
                ));
                let tid = self.pb.intern(ty);
                self.assign_temp(ty, Rvalue::Struct(tid, vec![cp(local(a)), cp(local(b))]))
            }
            BM::ListIsEmpty => {
                let rv = self.expr(recv);
                let r = self.borrow(rv, rty);
                let n = self.new_local("n", ir::Ty::Int(ir::IntTy::I64));
                self.emit(S::Assign(
                    local(n),
                    Rvalue::Builtin(B::ListLen, vec![r], ir::Ty::Int(ir::IntTy::I64)),
                ));
                self.assign_temp(
                    &Ty::Bool,
                    Rvalue::Bin(
                        ir::BinOp::Eq,
                        cp(local(n)),
                        Operand::Const(Const::Int(0, ir::IntTy::I64)),
                    ),
                )
            }
            BM::ListAt => {
                let rv = self.expr(recv);
                let lp = self.place_of(rv, rty);
                let iv = self.expr(&args[0].value);
                let io = self.read(iv, &crate::types::INT);
                let io = self.stabilize(io, &crate::types::INT);
                let p = Place::Index(Box::new(lp), Box::new(io));
                if self.g.is_copy(ty) {
                    self.assign_temp(ty, Rvalue::Use(cp(p)))
                } else {
                    self.assign_temp(ty, Rvalue::Clone(p))
                }
            }
            BM::Cast(t) => {
                let rv = self.expr(recv);
                let o = self.read(rv, rty);
                let it = self.pb.ir_ty(&t);
                self.assign_temp(&t, Rvalue::Cast(o, it))
            }
            BM::Wrap(op) => {
                let rv = self.expr(recv);
                let a = self.read(rv, rty);
                let bv = self.expr(&args[0].value);
                let b = self.read(bv, rty);
                self.assign_temp(ty, Rvalue::Bin(op, a, b))
            }
        }
    }
}
