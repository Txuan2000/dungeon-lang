//! Async lowering (5.5): turns every `async` function (marked by `Builtin::AsyncFn`) into a
//! constructor plus a stackless state machine, using only IR the backends already know plus the
//! executor builtins (`TaskSpawn`, `TaskWait`, `GroupNew/Wait/End`, `RunLoop`). See DESIGN.md,
//! "async/await (5.5)". The JS backend does not run this pass (it maps async to Promises).
//!
//! For `async fn f(a, b) -> T` with original locals `L0..Ln`:
//! - `f` keeps its `FuncId`, params and `ret = Receiver[T]`; its body becomes the constructor:
//!   a channel `(tx, rx)`, a heap closure (`CloNew`) whose captured VALUES are all locals of the
//!   body (the "frame": params moved in, the rest zeroed), `TaskSpawn(closure)` (polls once, eagerly),
//!   `return rx`.
//! - the poll function (appended) has no params, `ret = bool` (true = finished) and one capture
//!   per frame slot (`Ref(T)` locals); every original local `Li` becomes `Deref(Li)`. Its body is
//!   `loop { if state == 0 {block0} if state == 1 {block1} ... panic }`: only statements that
//!   contain a suspension point (`Await`, `TaskGroup`) are split into blocks (If/Loop/Switch become
//!   gotos); everything else is copied as is. A block ends with `state = k; continue` (goto), or
//!   `return false` (suspended), or the completion sequence (send the value, zero the locals,
//!   `return true`).
//! - an `Await` is `try_recv` on the future; Some: take the value and go on; None: `TaskWait`,
//!   remember this block as the state and return false (the poll re-runs the same block when woken).

use crate::validate::async_out;
use crate::*;
use std::cell::RefCell;
use std::collections::{HashMap, HashSet};

const U8: Ty = Ty::Int(IntTy::U8);
const I64: Ty = Ty::Int(IntTy::I64);

pub fn lower(p: &mut Program) {
    let asyncs: Vec<FuncId> = (0..p.funcs.len())
        .filter(|&i| async_out(&p.funcs[i]).is_some())
        .collect();
    if asyncs.is_empty() {
        return;
    }
    let caught = crate::caught::catches_panics(p);
    for &fid in &asyncs {
        lower_one(p, fid, caught);
    }
    if asyncs.contains(&p.entry) && p.exports.is_empty() {
        p.entry = push_loop_entry(p, p.entry, "main".into());
    }
    for i in 0..p.tests.len() {
        let (name, fid) = p.tests[i].clone();
        if asyncs.contains(&fid) {
            p.tests[i].1 = push_loop_entry(p, fid, name);
        }
    }
}

fn push_loop_entry(p: &mut Program, target: FuncId, name: String) -> FuncId {
    let rx_ty = Ty::Receiver(Box::new(U8));
    let rxr = Ty::Ref(Box::new(rx_ty.clone()));
    let body = vec![
        Stmt::Assign(Place::Local(0), Rvalue::Call(target, vec![])),
        Stmt::Assign(Place::Local(1), Rvalue::Ref(Place::Local(0))),
        Stmt::Eval(Rvalue::Builtin(
            Builtin::RunLoop,
            vec![Operand::Copy(Place::Local(1))],
            Ty::Unit,
        )),
        Stmt::Drop(Place::Local(0)),
    ];
    p.funcs.push(Func {
        name,
        params: vec![],
        ret: Ty::Unit,
        locals: vec![
            Local {
                name: "rx".into(),
                ty: rx_ty,
            },
            Local {
                name: "r".into(),
                ty: rxr,
            },
        ],
        body,
        extern_c: None,
        c_abi: false,
        c_varargs: false,
        captures: vec![],
        read_only: vec![],
    });
    p.funcs.len() - 1
}

fn has_suspend(stmts: &[Stmt]) -> bool {
    stmts.iter().any(|s| match s {
        Stmt::Assign(_, Rvalue::Builtin(b, ..)) | Stmt::Eval(Rvalue::Builtin(b, ..)) => {
            matches!(b, Builtin::Await | Builtin::TaskGroup)
        }
        Stmt::If { then, els, .. } => has_suspend(then) || has_suspend(els),
        Stmt::Loop(b) => has_suspend(b),
        Stmt::Switch { cases, default, .. } => {
            cases.iter().any(|(_, b)| has_suspend(b)) || has_suspend(default)
        }
        _ => false,
    })
}

fn find_or_add(types: &mut Vec<TypeDef>, kind: TypeDefKind, name: String) -> TypeId {
    let same = |k: &TypeDefKind| match (k, &kind) {
        (
            TypeDefKind::Struct {
                fields: a,
                is_tuple: ta,
            },
            TypeDefKind::Struct {
                fields: b,
                is_tuple: tb,
            },
        ) => ta == tb && a.len() == b.len() && a.iter().zip(b).all(|(x, y)| x.1 == y.1),
        (TypeDefKind::Enum { variants: a }, TypeDefKind::Enum { variants: b }) => {
            a.iter().zip(b).all(|(x, y)| x.0 == y.0 && x.1 == y.1) && a.len() == b.len()
        }
        _ => false,
    };
    let want_opt = matches!(kind, TypeDefKind::Enum { .. });
    if let Some(i) = types.iter().position(|t| {
        t.c_name.is_none() && same(&t.kind) && (!want_opt || t.name.starts_with("Option["))
    }) {
        return i;
    }
    types.push(TypeDef {
        name,
        kind,
        c_name: None,
        c_union: false,
    });
    types.len() - 1
}

struct Lw<'a> {
    types: &'a mut Vec<TypeDef>,
    locals: Vec<Local>,
    env: Vec<LocalId>,
    norig: usize,
    state: LocalId,
    tx: LocalId,
    blocks: Vec<Vec<Stmt>>,
    cur: usize,
    loops: Vec<(usize, usize)>,
    loc: Option<String>,
    unit: bool,
    cond: Option<LocalId>,
    set_once: HashSet<LocalId>,
    set_here: RefCell<HashSet<(usize, LocalId)>>,
    outside_closure: RefCell<HashSet<usize>>,
}

fn lcl(l: LocalId) -> Place {
    Place::Local(l)
}
fn cp(p: Place) -> Operand {
    Operand::Copy(p)
}
fn int(v: i128) -> Operand {
    Operand::Const(Const::Int(v, IntTy::I64))
}

impl<'a> Lw<'a> {
    fn slot(&mut self, name: &str, ty: Ty) -> LocalId {
        self.locals.push(Local {
            name: name.into(),
            ty: Ty::Ref(Box::new(ty)),
        });
        let id = self.locals.len() - 1;
        self.env.push(id);
        id
    }
    fn tmp(&mut self, name: &str, ty: Ty) -> LocalId {
        self.locals.push(Local {
            name: name.into(),
            ty,
        });
        self.locals.len() - 1
    }
    /// The frame slot `l` as a place of its value type.
    fn sp(l: LocalId) -> Place {
        Place::Deref(Box::new(lcl(l)))
    }
    fn new_block(&mut self) -> usize {
        self.blocks.push(vec![]);
        self.blocks.len() - 1
    }
    fn push(&mut self, s: Stmt) {
        self.blocks[self.cur].push(s);
    }
    fn goto(&self, k: usize) -> Vec<Stmt> {
        vec![
            Stmt::Assign(Self::sp(self.state), Rvalue::Use(int(k as i128))),
            Stmt::Continue,
        ]
    }
    fn goto_here(&mut self, k: usize) {
        for s in self.goto(k) {
            self.push(s);
        }
    }
    /// Start block `k` as the current one; `inherit`: the straight-line run (and its panic
    /// location) goes on from the previous block.
    fn enter(&mut self, k: usize, inherit: bool) {
        self.cur = k;
        if !inherit {
            self.loc = None;
        }
        if let Some(l) = self.loc.clone() {
            self.push(setloc(&l));
        }
    }

    // ---- rewriting original code: locals become frame slots
    fn rp(&self, p: &Place) -> Place {
        match p {
            Place::Local(l) => {
                self.note_closure_use(*l);
                Self::sp(*l)
            }
            Place::Deref(b) => Place::Deref(Box::new(self.rp(b))),
            Place::Field(b, n) => Place::Field(Box::new(self.rp(b)), *n),
            Place::VariantField(b, v, n) => Place::VariantField(Box::new(self.rp(b)), *v, *n),
            Place::Index(b, o) => Place::Index(Box::new(self.rp(b)), Box::new(self.ro(o))),
            Place::IndexU(b, o) => Place::IndexU(Box::new(self.rp(b)), Box::new(self.ro(o))),
        }
    }
    fn note_closure_use(&self, l: LocalId) {
        let Ty::Ref(t) = &self.locals[l].ty else {
            return;
        };
        if matches!(**t, Ty::Fn(..)) && !self.set_here.borrow().contains(&(self.cur, l)) {
            self.outside_closure.borrow_mut().insert(self.cur);
        }
    }
    fn assign_closure(&self, l: LocalId, r: &Rvalue) -> Stmt {
        let r = self.rr(r);
        if self.set_once.contains(&l) {
            self.set_here.borrow_mut().insert((self.cur, l));
        }
        Stmt::Assign(Self::sp(l), r)
    }
    fn ro(&self, o: &Operand) -> Operand {
        match o {
            Operand::Copy(p) => Operand::Copy(self.rp(p)),
            c => c.clone(),
        }
    }
    fn ros(&self, os: &[Operand]) -> Vec<Operand> {
        os.iter().map(|o| self.ro(o)).collect()
    }
    fn rr(&self, r: &Rvalue) -> Rvalue {
        match r {
            Rvalue::Use(o) => Rvalue::Use(self.ro(o)),
            Rvalue::Ref(p) => Rvalue::Ref(self.rp(p)),
            Rvalue::Bin(op, a, b) => Rvalue::Bin(*op, self.ro(a), self.ro(b)),
            Rvalue::Un(op, a) => Rvalue::Un(*op, self.ro(a)),
            Rvalue::Cast(o, t) => Rvalue::Cast(self.ro(o), t.clone()),
            Rvalue::Call(f, a) => Rvalue::Call(*f, self.ros(a)),
            Rvalue::Builtin(b, a, t) => Rvalue::Builtin(*b, self.ros(a), t.clone()),
            Rvalue::Struct(i, a) => Rvalue::Struct(*i, self.ros(a)),
            Rvalue::Variant(i, v, a) => Rvalue::Variant(*i, *v, self.ros(a)),
            Rvalue::List(t, a) => Rvalue::List(t.clone(), self.ros(a)),
            Rvalue::Dict(k, v, ps) => Rvalue::Dict(
                k.clone(),
                v.clone(),
                ps.iter().map(|(a, b)| (self.ro(a), self.ro(b))).collect(),
            ),
            Rvalue::Clone(p) => Rvalue::Clone(self.rp(p)),
            Rvalue::Closure(f, a) => Rvalue::Closure(*f, self.ros(a)),
            Rvalue::CallFn(c, a) => Rvalue::CallFn(self.ro(c), self.ros(a)),
            Rvalue::CallCFn(c, a) => Rvalue::CallCFn(self.ro(c), self.ros(a)),
            Rvalue::CloNew(f, a) => Rvalue::CloNew(*f, self.ros(a)),
            Rvalue::CloView(c) => Rvalue::CloView(self.ro(c)),
            Rvalue::CFnPtr(f) => Rvalue::CFnPtr(*f),
            Rvalue::Array(t, a) => Rvalue::Array(t.clone(), self.ros(a)),
            Rvalue::Tag(p) => Rvalue::Tag(self.rp(p)),
            Rvalue::Format(parts) => Rvalue::Format(
                parts
                    .iter()
                    .map(|p| match p {
                        FmtPart::Lit(s) => FmtPart::Lit(s.clone()),
                        FmtPart::Val(o, t) => FmtPart::Val(self.ro(o), t.clone()),
                        FmtPart::Spec(o, t, s) => FmtPart::Spec(self.ro(o), t.clone(), s.clone()),
                        FmtPart::SpecDyn(o, t, s, w, pr) => FmtPart::SpecDyn(
                            self.ro(o),
                            t.clone(),
                            s.clone(),
                            w.as_ref().map(|x| self.ro(x)),
                            pr.as_ref().map(|x| self.ro(x)),
                        ),
                    })
                    .collect(),
            ),
            Rvalue::Zero(t) => Rvalue::Zero(t.clone()),
        }
    }

    /// The completion sequence: deliver the result, zero what the frame still owns, finish.
    fn completion(&self, op: Option<&Operand>) -> Vec<Stmt> {
        let v = match op {
            Some(o) => self.ro(o),
            None => Operand::Const(Const::Int(0, IntTy::U8)),
        };
        let mut out = vec![Stmt::Eval(Rvalue::Builtin(
            Builtin::ChannelSend,
            vec![cp(lcl(self.tx)), v],
            Ty::Unit,
        ))];
        for (i, l) in self.locals.iter().enumerate().take(self.norig) {
            let ty = match &l.ty {
                Ty::Ref(t) => (**t).clone(),
                t => t.clone(),
            };
            if !ty.is_copy() {
                out.push(Stmt::Assign(Self::sp(i), Rvalue::Zero(ty)));
            }
        }
        out.push(Stmt::Return(Some(Operand::Const(Const::Bool(true)))));
        out
    }

    /// A statement without suspension points, copied with places rewritten; `Return` and the
    /// `Break`/`Continue` of lowered loops become jumps. `in_loop`: nesting depth of copied loops.
    fn verb(&self, s: &Stmt, in_loop: u32, out: &mut Vec<Stmt>) {
        let blk = |me: &Self, b: &[Stmt], d: u32| {
            let mut v = vec![];
            for s in b {
                me.verb(s, d, &mut v);
            }
            v
        };
        match s {
            Stmt::Assign(Place::Local(l), r @ Rvalue::Closure(..)) => {
                out.push(self.assign_closure(*l, r))
            }
            Stmt::Assign(p, r) => out.push(Stmt::Assign(self.rp(p), self.rr(r))),
            Stmt::Eval(r) => out.push(Stmt::Eval(self.rr(r))),
            Stmt::Drop(p) => out.push(Stmt::Drop(self.rp(p))),
            Stmt::If { cond, then, els } => out.push(Stmt::If {
                cond: self.ro(cond),
                then: blk(self, then, in_loop),
                els: blk(self, els, in_loop),
            }),
            Stmt::Loop(b) => out.push(Stmt::Loop(blk(self, b, in_loop + 1))),
            Stmt::Contract(..) => unreachable!("dg_ir::contract::flatten runs first"),
            Stmt::Break | Stmt::Continue if in_loop == 0 => {
                let &(brk, cont) = self.loops.last().expect("break outside a loop");
                let k = if matches!(s, Stmt::Break) { brk } else { cont };
                out.extend(self.goto(k));
            }
            Stmt::Break => out.push(Stmt::Break),
            Stmt::Continue => out.push(Stmt::Continue),
            Stmt::Return(op) => out.extend(self.completion(op.as_ref())),
            Stmt::Switch {
                scrut,
                cases,
                default,
            } => out.push(Stmt::Switch {
                scrut: self.rp(scrut),
                cases: cases
                    .iter()
                    .map(|(t, b)| (*t, blk(self, b, in_loop)))
                    .collect(),
                default: blk(self, default, in_loop),
            }),
        }
    }

    fn arm(&mut self, body: &[Stmt], join: usize) -> Vec<Stmt> {
        // lower `body` into a fresh block and return the jump to it
        let k = self.new_block();
        let saved = self.cur;
        self.enter(k, false);
        self.seq(body);
        self.goto_here(join);
        self.cur = saved;
        self.goto(k)
    }

    fn seq(&mut self, stmts: &[Stmt]) {
        for s in stmts {
            if !has_suspend(std::slice::from_ref(s)) {
                if let Stmt::Eval(Rvalue::Builtin(Builtin::SetLoc, a, _)) = s {
                    if let [Operand::Const(Const::Str(l))] = a.as_slice() {
                        self.loc = Some(l.clone());
                    }
                }
                let mut v = vec![];
                self.verb(s, 0, &mut v);
                self.blocks[self.cur].extend(v);
                if matches!(s, Stmt::If { .. } | Stmt::Loop(_) | Stmt::Switch { .. }) {
                    self.loc = None; // a nested block ends the straight-line run
                }
                continue;
            }
            match s {
                Stmt::Assign(dst, Rvalue::Builtin(Builtin::Await, a, t)) => {
                    self.await_(Some(dst), &a[0], t)
                }
                Stmt::Eval(Rvalue::Builtin(Builtin::Await, a, t)) => self.await_(None, &a[0], t),
                Stmt::Assign(dst, Rvalue::Builtin(Builtin::TaskGroup, a, t)) => {
                    self.group(Some(dst), &a[0], t)
                }
                Stmt::Eval(Rvalue::Builtin(Builtin::TaskGroup, a, t)) => self.group(None, &a[0], t),
                Stmt::If { cond, then, els } => {
                    let join = self.new_block();
                    let cond = self.ro(cond);
                    let t = self.arm(then, join);
                    let e = self.arm(els, join);
                    self.push(Stmt::If {
                        cond,
                        then: t,
                        els: e,
                    });
                    self.enter(join, false);
                }
                Stmt::Loop(body) => {
                    let (head, exit) = (self.new_block(), self.new_block());
                    self.goto_here(head);
                    self.enter(head, false);
                    self.loops.push((exit, head));
                    self.seq(body);
                    self.goto_here(head);
                    self.loops.pop();
                    self.enter(exit, false);
                }
                Stmt::Switch {
                    scrut,
                    cases,
                    default,
                } => {
                    let join = self.new_block();
                    let scrut = self.rp(scrut);
                    let cases: Vec<(u32, Vec<Stmt>)> =
                        cases.iter().map(|(t, b)| (*t, self.arm(b, join))).collect();
                    let default = self.arm(default, join);
                    self.push(Stmt::Switch {
                        scrut,
                        cases,
                        default,
                    });
                    self.enter(join, false);
                }
                other => panic!("asynclower: suspension point in {other:?}"),
            }
        }
    }

    fn option_of(&mut self, t: &Ty) -> TypeId {
        let kind = TypeDefKind::Enum {
            variants: vec![("Some".into(), vec![t.clone()]), ("None".into(), vec![])],
        };
        find_or_add(self.types, kind, format!("Option[{t:?}]"))
    }

    fn await_(&mut self, dst: Option<&Place>, rx: &Operand, t: &Ty) {
        let Operand::Copy(src) = rx else {
            panic!("asynclower: await of a constant")
        };
        let elem = if *t == Ty::Unit { U8 } else { t.clone() };
        let rty = Ty::Receiver(Box::new(elem.clone()));
        // move the future into the frame, then poll it until it has its value
        let h = self.slot("fut", rty.clone());
        let src = self.rp(src);
        self.push(Stmt::Assign(Self::sp(h), Rvalue::Use(cp(src.clone()))));
        self.push(Stmt::Assign(src, Rvalue::Zero(rty.clone())));
        // block `a` registers (an already complete future wakes the task at once), then `b` takes the
        // value: an `await` always yields once, like a JS `await`
        let (a, b, r) = (self.new_block(), self.new_block(), self.new_block());
        self.goto_here(a);
        self.enter(a, true);
        self.push(Stmt::Eval(Rvalue::Builtin(
            Builtin::TaskWait,
            vec![cp(lcl(h))],
            Ty::Unit,
        )));
        self.push(Stmt::Assign(
            Self::sp(self.state),
            Rvalue::Use(int(b as i128)),
        ));
        self.push(Stmt::Return(Some(Operand::Const(Const::Bool(false)))));
        self.enter(b, true);
        // cancelled: resume past the await without a value (`dst` zeroed, so dropping it is safe)
        let mut cancel = vec![];
        if let Some(d) = dst.filter(|_| *t != Ty::Unit) {
            cancel.push(Stmt::Assign(self.rp(d), Rvalue::Zero(t.clone())));
        }
        cancel.push(Stmt::Drop(Self::sp(h)));
        cancel.push(Stmt::Assign(Self::sp(h), Rvalue::Zero(rty.clone())));
        cancel.extend(self.goto(r));
        let cx = self.tmp("cancelled", Ty::Bool);
        self.push(Stmt::Assign(
            lcl(cx),
            Rvalue::Builtin(Builtin::Cancelled, vec![], Ty::Bool),
        ));
        self.push(Stmt::If {
            cond: cp(lcl(cx)),
            then: cancel,
            els: vec![],
        });
        let opt = self.option_of(&elem);
        let o = self.tmp("o", Ty::Adt(opt));
        self.push(Stmt::Assign(
            lcl(o),
            Rvalue::Builtin(Builtin::ChannelTryRecv, vec![cp(lcl(h))], Ty::Adt(opt)),
        ));
        let mut some = vec![];
        if let Some(d) = dst {
            some.push(Stmt::Assign(
                self.rp(d),
                Rvalue::Use(cp(Place::VariantField(Box::new(lcl(o)), 0, 0))),
            ));
        }
        some.push(Stmt::Drop(Self::sp(h)));
        some.push(Stmt::Assign(Self::sp(h), Rvalue::Zero(rty)));
        some.extend(self.goto(r));
        let none = self.goto(a); // spurious wake-up: wait again
        self.push(Stmt::Switch {
            scrut: lcl(o),
            cases: vec![(0, some)],
            default: none,
        });
        self.enter(r, true);
    }

    fn group(&mut self, dst: Option<&Place>, body: &Operand, t: &Ty) {
        let g = self.slot("group", Ty::Scope);
        let res = (*t != Ty::Unit).then(|| self.slot("group_res", t.clone()));
        self.push(Stmt::Assign(
            Self::sp(g),
            Rvalue::Builtin(Builtin::GroupNew, vec![], Ty::Scope),
        ));
        let call = Rvalue::CallFn(self.ro(body), vec![cp(Self::sp(g))]);
        match res {
            Some(r) => self.push(Stmt::Assign(Self::sp(r), call)),
            None => self.push(Stmt::Eval(call)),
        }
        let (y, w, done) = (self.new_block(), self.new_block(), self.new_block());
        self.goto_here(y);
        self.enter(y, true);
        self.push(Stmt::Eval(Rvalue::Builtin(
            Builtin::TaskYield,
            vec![],
            Ty::Unit,
        )));
        self.push(Stmt::Assign(
            Self::sp(self.state),
            Rvalue::Use(int(w as i128)),
        ));
        self.push(Stmt::Return(Some(Operand::Const(Const::Bool(false)))));
        self.enter(w, true);
        let rd = self.tmp("ready", Ty::Bool);
        self.push(Stmt::Assign(
            lcl(rd),
            Rvalue::Builtin(Builtin::GroupWait, vec![cp(Self::sp(g))], Ty::Bool),
        ));
        let mut wait = vec![Stmt::Assign(
            Self::sp(self.state),
            Rvalue::Use(int(w as i128)),
        )];
        wait.push(Stmt::Return(Some(Operand::Const(Const::Bool(false)))));
        let go = self.goto(done);
        self.push(Stmt::If {
            cond: cp(lcl(rd)),
            then: go,
            els: wait,
        });
        self.enter(done, true);
        self.push(Stmt::Eval(Rvalue::Builtin(
            Builtin::GroupEnd,
            vec![cp(Self::sp(g))],
            Ty::Unit,
        )));
        if let (Some(r), Some(d)) = (res, dst) {
            let d = self.rp(d);
            self.push(Stmt::Assign(d, Rvalue::Use(cp(Self::sp(r)))));
            if !t.is_copy() {
                self.push(Stmt::Assign(Self::sp(r), Rvalue::Zero(t.clone())));
            }
        }
    }
}

/// The `Closure` assignments of `stmts` (rewritten onto the frame), in order.
fn closure_sites(stmts: &[Stmt], lw: &Lw, out: &mut Vec<Stmt>) {
    for s in stmts {
        match s {
            Stmt::Assign(p @ Place::Local(_), r @ Rvalue::Closure(_, caps)) if !caps.is_empty() => {
                out.push(Stmt::Assign(lw.rp(p), lw.rr(r)))
            }
            Stmt::If { then, els, .. } => {
                closure_sites(then, lw, out);
                closure_sites(els, lw, out);
            }
            Stmt::Loop(b) => closure_sites(b, lw, out),
            Stmt::Switch { cases, default, .. } => {
                for (_, b) in cases {
                    closure_sites(b, lw, out);
                }
                closure_sites(default, lw, out);
            }
            _ => {}
        }
    }
}

fn count_sets(stmts: &[Stmt], out: &mut HashMap<LocalId, usize>) {
    for s in stmts {
        match s {
            Stmt::Assign(Place::Local(l), _) => *out.entry(*l).or_default() += 1,
            Stmt::If { then, els, .. } => {
                count_sets(then, out);
                count_sets(els, out);
            }
            Stmt::Loop(b) => count_sets(b, out),
            Stmt::Switch { cases, default, .. } => {
                cases.iter().for_each(|(_, b)| count_sets(b, out));
                count_sets(default, out);
            }
            _ => {}
        }
    }
}

fn setloc(l: &str) -> Stmt {
    Stmt::Eval(Rvalue::Builtin(
        Builtin::SetLoc,
        vec![Operand::Const(Const::Str(l.into()))],
        Ty::Unit,
    ))
}

fn lower_one(p: &mut Program, fid: FuncId, caught: bool) {
    let empty = Func {
        name: String::new(),
        params: vec![],
        ret: Ty::Unit,
        locals: vec![],
        body: vec![],
        extern_c: None,
        c_abi: false,
        c_varargs: false,
        captures: vec![],
        read_only: vec![],
    };
    let orig = std::mem::replace(&mut p.funcs[fid], empty);
    let out_ty = async_out(&orig).expect("async function");
    let unit = out_ty == Ty::Unit;
    let elem = if unit { U8 } else { out_ty.clone() };
    let n = orig.locals.len();
    let mut sets = HashMap::new();
    count_sets(&orig.body, &mut sets);
    let mut lw = Lw {
        types: &mut p.types,
        locals: orig
            .locals
            .iter()
            .map(|l| Local {
                name: l.name.clone(),
                ty: Ty::Ref(Box::new(l.ty.clone())),
            })
            .collect(),
        env: (0..n).collect(),
        norig: n,
        state: 0,
        tx: 0,
        blocks: vec![vec![]],
        cur: 0,
        loops: vec![],
        loc: None,
        unit,
        cond: None,
        set_once: sets.into_iter().filter(|s| s.1 == 1).map(|s| s.0).collect(),
        set_here: RefCell::default(),
        outside_closure: RefCell::default(),
    };
    lw.state = lw.slot("state", I64);
    lw.tx = lw.slot("tx", Ty::Sender(Box::new(elem.clone())));
    lw.seq(&orig.body[1..]);
    let tail = if lw.unit {
        lw.completion(None)
    } else {
        vec![Stmt::Eval(Rvalue::Builtin(
            Builtin::Panic,
            vec![Operand::Const(Const::Str(
                "hàm async kết thúc mà không trả về".into(),
            ))],
            Ty::Never,
        ))]
    };
    let cur = lw.cur;
    lw.blocks[cur].extend(tail);
    // dispatch loop
    let cond = lw.tmp("is_state", Ty::Bool);
    lw.cond = Some(cond);
    // A borrowed closure's environment lives on the C stack of the poll call, which is gone after a
    // suspension; its captures are pointers into the frame, so a block that uses one set elsewhere rebuilds them.
    let mut body = vec![];
    let rebuild_in = lw.outside_closure.take();
    let mut closures = vec![];
    closure_sites(&orig.body[1..], &lw, &mut closures);
    let blocks = std::mem::take(&mut lw.blocks);
    for (k, mut b) in blocks.into_iter().enumerate() {
        if rebuild_in.contains(&k) {
            b.splice(0..0, closures.iter().cloned());
        }
        body.push(Stmt::Assign(
            lcl(cond),
            Rvalue::Bin(BinOp::Eq, cp(Lw::sp(lw.state)), int(k as i128)),
        ));
        body.push(Stmt::If {
            cond: cp(lcl(cond)),
            then: b,
            els: vec![],
        });
    }
    body.push(Stmt::Eval(Rvalue::Builtin(
        Builtin::Panic,
        vec![Operand::Const(Const::Str("trạng thái async hỏng".into()))],
        Ty::Never,
    )));
    if caught {
        let owners = crate::caught::Owners::of(&orig, lw.types);
        body = crate::caught::one_owner_at_a_time(body, &owners, lw.types, &mut lw.locals);
    }
    let env = lw.env.clone();
    let tx_pos = env.iter().position(|&e| e == lw.tx).unwrap();
    // The frame's capture order puts the result `Sender` first: the runtime finds the future of a task
    // there (`dg_task_spawn`) to cancel a group's children when one of them panics.
    let mut order: Vec<usize> = (0..env.len()).collect(); // frame positions
    order.remove(tx_pos);
    order.insert(0, tx_pos);
    let env_tys: Vec<Ty> = env
        .iter()
        .map(|&e| match &lw.locals[e].ty {
            Ty::Ref(t) => (**t).clone(),
            _ => unreachable!(),
        })
        .collect();
    let poll = Func {
        name: orig.name.clone(),
        params: vec![],
        ret: Ty::Bool,
        locals: lw.locals,
        body: vec![Stmt::Loop(body)],
        extern_c: None,
        c_abi: false,
        c_varargs: false,
        captures: order.iter().map(|&j| env[j]).collect(),
        read_only: vec![],
    };
    let tup = find_or_add(
        &mut p.types,
        TypeDefKind::Struct {
            fields: vec![
                ("0".into(), Ty::Sender(Box::new(elem.clone()))),
                ("1".into(), Ty::Receiver(Box::new(elem.clone()))),
            ],
            is_tuple: true,
        },
        format!("(Sender[{elem:?}], Receiver[{elem:?}])"),
    );
    let poll_id = p.funcs.len();
    p.funcs.push(poll);
    // constructor: params keep their locals (the first `n` slots), the rest start zeroed
    let m = env_tys.len();
    let mut locals: Vec<Local> = env_tys
        .iter()
        .enumerate()
        .map(|(j, t)| Local {
            name: if j < n {
                orig.locals[j].name.clone()
            } else {
                "slot".into()
            },
            ty: t.clone(),
        })
        .collect();
    let rx_ty = Ty::Receiver(Box::new(elem.clone()));
    let clo_ty = Ty::Clo(vec![], Box::new(Ty::Bool));
    let (tup_l, rx_l, clo_l) = (m, m + 1, m + 2);
    locals.push(Local {
        name: "chan".into(),
        ty: Ty::Adt(tup),
    });
    locals.push(Local {
        name: "rx".into(),
        ty: rx_ty.clone(),
    });
    locals.push(Local {
        name: "poll".into(),
        ty: clo_ty,
    });
    let mut body = vec![];
    for (j, t) in env_tys.iter().enumerate() {
        if j != tx_pos && !orig.params.contains(&j) {
            match t {
                // no null borrows: a borrow slot points at a dummy until the body assigns it
                Ty::Ref(inner) => {
                    locals.push(Local {
                        name: "dummy".into(),
                        ty: (**inner).clone(),
                    });
                    let d = locals.len() - 1;
                    body.push(Stmt::Assign(lcl(j), Rvalue::Ref(lcl(d))));
                }
                t => body.push(Stmt::Assign(lcl(j), Rvalue::Zero(t.clone()))),
            }
        }
    }
    body.push(Stmt::Assign(
        lcl(tup_l),
        Rvalue::Builtin(Builtin::ChannelNew, vec![], Ty::Adt(tup)),
    ));
    body.push(Stmt::Assign(
        lcl(tx_pos),
        Rvalue::Use(cp(Place::Field(Box::new(lcl(tup_l)), 0))),
    ));
    body.push(Stmt::Assign(
        lcl(rx_l),
        Rvalue::Use(cp(Place::Field(Box::new(lcl(tup_l)), 1))),
    ));
    body.push(Stmt::Assign(
        lcl(clo_l),
        Rvalue::CloNew(poll_id, order.iter().map(|&j| cp(lcl(j))).collect()),
    ));
    for &l in &orig.params {
        let ty = &orig.locals[l].ty;
        if caught && !ty.is_copy() {
            body.push(Stmt::Assign(lcl(l), Rvalue::Zero(ty.clone())));
        }
    }
    body.push(Stmt::Eval(Rvalue::Builtin(
        Builtin::TaskSpawn,
        vec![cp(lcl(clo_l))],
        Ty::Unit,
    )));
    body.push(Stmt::Return(Some(cp(lcl(rx_l)))));
    p.funcs[fid] = Func {
        name: orig.name,
        params: orig.params,
        ret: Ty::Receiver(Box::new(elem)),
        locals,
        body,
        extern_c: None,
        c_abi: false,
        c_varargs: false,
        captures: vec![],
        read_only: vec![],
    };
}
