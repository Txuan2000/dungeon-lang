//! Redundant-work removal that needs "same value at two program points" facts:
//! 1. `DictContains(d, k)` + `DictRef/DictAt(d, k)` on its true branch -> one `DictFind` + `DictSlot`.
//! 2. `for i in range(..)` counter overflow check, and bounds checks of `xs[i]` where the range end
//!    is `xs.len()` taken just before the loop and `xs`'s length cannot change inside it.
//!
//! Facts come from [`Env`], a symbolic value numbering over straight-line code. Anything not
//! understood resets it, so a fact is only used when every statement between its two points is a
//! plain local assignment (no call, no write through a place, no nested control flow).

use super::*;
use std::collections::HashMap;

#[derive(Clone, Debug, PartialEq)]
enum Val {
    /// The local's value at the start of generation `gen` (a reset starts a new generation).
    Init(LocalId, usize),
    /// A constant (its `Debug` text).
    K(String),
    /// The address of a local (epoch bumps whenever the local is assigned).
    Addr(LocalId, usize),
    /// Length of the list local `x` (pointee of the `Ref(List)` local `x` for params), until `x` is assigned.
    Len(LocalId),
    /// Some value, equal only to itself (a result of arithmetic, say).
    Fresh(usize),
    /// Not tracked (address taken, projection): never treated as equal to anything.
    Unk,
}

#[derive(Clone)]
struct Env<'a> {
    m: HashMap<LocalId, Val>,
    epoch: HashMap<LocalId, usize>,
    n: usize,
    gen: usize,
    /// Locals only ever read/written whole (no address taken, no projections): safe to track.
    plain: &'a [bool],
}

impl<'a> Env<'a> {
    fn new(plain: &'a [bool]) -> Self {
        Env {
            m: HashMap::new(),
            epoch: HashMap::new(),
            n: 0,
            gen: 0,
            plain,
        }
    }
    fn fresh(&mut self) -> Val {
        self.n += 1;
        Val::Fresh(self.n)
    }
    fn reset(&mut self) {
        self.m.clear();
        self.gen += 1;
    }
    fn val(&mut self, x: LocalId) -> Val {
        if !self.plain.get(x).copied().unwrap_or(false) {
            return Val::Unk;
        }
        self.m.get(&x).cloned().unwrap_or(Val::Init(x, self.gen))
    }
    fn op(&mut self, o: &Operand) -> Val {
        match o {
            Operand::Copy(Place::Local(x)) => self.val(*x),
            Operand::Const(c) => Val::K(format!("{c:?}")),
            _ => Val::Unk,
        }
    }
    fn assign(&mut self, x: LocalId, v: Val) {
        self.m.retain(|_, w| *w != Val::Len(x));
        *self.epoch.entry(x).or_default() += 1;
        let v = if self.plain.get(x).copied().unwrap_or(false) {
            v
        } else {
            Val::Unk
        };
        self.m.insert(x, v);
    }
    /// Applies a statement if it is straight-line and harmless; otherwise forgets everything.
    fn step(&mut self, s: &Stmt) -> bool {
        match s {
            Stmt::Eval(Rvalue::Builtin(Builtin::SetLoc, ..)) => true,
            Stmt::Assign(Place::Local(x), rv) => {
                let v = match rv {
                    Rvalue::Use(o) => self.op(o),
                    Rvalue::Ref(Place::Local(y)) => {
                        Val::Addr(*y, self.epoch.get(y).copied().unwrap_or(0))
                    }
                    Rvalue::Builtin(Builtin::ListLen, a, _) => match &a[0] {
                        // a `&list` param is "non-plain" (it is projected through `Deref`) but still a fine key
                        Operand::Copy(Place::Local(y)) => match self.val(*y) {
                            Val::Addr(z, _) | Val::Init(z, _) => Val::Len(z),
                            _ => Val::Len(*y),
                        },
                        _ => self.fresh(),
                    },
                    Rvalue::Bin(..)
                    | Rvalue::Un(..)
                    | Rvalue::Cast(..)
                    | Rvalue::Zero(_)
                    | Rvalue::Tag(_) => self.fresh(),
                    _ => {
                        self.reset();
                        return false;
                    }
                };
                self.assign(*x, v);
                true
            }
            _ => {
                self.reset();
                false
            }
        }
    }
    /// After a nested construct: everything assigned inside is unknown.
    fn kill_written(&mut self, b: &mut [Stmt]) {
        let mut w = vec![];
        walk(b, &mut |n| {
            if let Node::Dest(x) = n {
                w.push(x)
            }
        });
        for x in w {
            let v = self.fresh();
            self.assign(x, v);
        }
    }
}

pub(crate) fn plain_locals(f: &mut Func) -> Vec<bool> {
    let u = usage(f);
    (0..f.locals.len())
        .map(|x| u[x].1 == u[x].2 && !f.captures.contains(&x))
        .collect()
}

fn known(v: &Val) -> bool {
    !matches!(v, Val::Unk)
}

// ---------------------------------------------------------------- dict lookup fusion

/// `c = contains(d, k); if c: ..  s = DictRef/DictAt(d, k) ..` -> one lookup. Between the two only
/// plain local assignments, and `d`/`k` have the same value at both points, so the key is present
/// and the slot found by the first lookup is still the right one.
pub(crate) fn fuse_dicts(f: &mut Func, st: &mut Stats) {
    let plain = plain_locals(f);
    let mut new_locals: Vec<Local> = vec![];
    let base = f.locals.len();
    let mut n = 0;
    each_block(&mut f.body, &mut |b| {
        let mut env = Env::new(&plain);
        let mut i = 0;
        while i < b.len() {
            if i + 1 < b.len() && try_fuse(b, i, &mut env, base, &mut new_locals).is_some() {
                n += 1;
            }
            env.step(&b[i]);
            i += 1;
        }
    });
    f.locals.extend(new_locals);
    st.dict_fused += n;
}

fn try_fuse(
    b: &mut Vec<Stmt>,
    i: usize,
    env: &mut Env,
    base: usize,
    new_locals: &mut Vec<Local>,
) -> Option<()> {
    let Stmt::Assign(Place::Local(c), Rvalue::Builtin(Builtin::DictContains, args, _)) = &b[i]
    else {
        return None;
    };
    let Stmt::If {
        cond: Operand::Copy(Place::Local(cc)),
        then,
        ..
    } = &b[i + 1]
    else {
        return None;
    };
    if cc != c {
        return None;
    }
    let (c, args) = (*c, args.clone());
    let (vd, vk) = (env.op(&args[0]), env.op(&args[1]));
    if !known(&vd) || !known(&vk) {
        return None;
    }
    // Walk the straight-line prefix of the true branch looking for the second lookup.
    let mut e = env.clone();
    let v = e.fresh();
    e.assign(c, v);
    let mut pos = None;
    for (j, s) in then.iter().enumerate() {
        if let Stmt::Assign(
            Place::Local(_),
            Rvalue::Builtin(Builtin::DictRef | Builtin::DictAt, a2, _),
        ) = s
        {
            if e.op(&a2[0]) == vd && e.op(&a2[1]) == vk {
                pos = Some(j);
                break;
            }
        }
        if !matches!(s, Stmt::Assign(..) | Stmt::Eval(_)) || !e.step(s) {
            return None;
        }
    }
    let j = pos?;
    // Rewrite: t = DictFind(d, k); c = t >= 0;  then: s = DictSlot(d, t, k) [; x = clone(*s)]
    let t = base + new_locals.len();
    new_locals.push(Local {
        name: "fi".into(),
        ty: Ty::Int(IntTy::I64),
    });
    let Stmt::Assign(_, rv) = &mut b[i] else {
        unreachable!()
    };
    *rv = Rvalue::Builtin(Builtin::DictFind, args, Ty::Int(IntTy::I64));
    b.insert(
        i + 1,
        Stmt::Assign(
            Place::Local(c),
            Rvalue::Bin(
                BinOp::Ge,
                Operand::Copy(Place::Local(t)),
                Operand::Const(Const::Int(0, IntTy::I64)),
            ),
        ),
    );
    // the first statement of `b[i]` writes `t`, not `c`
    let Stmt::Assign(d0, _) = &mut b[i] else {
        unreachable!()
    };
    *d0 = Place::Local(t);
    let Stmt::If { then, .. } = &mut b[i + 2] else {
        unreachable!()
    };
    let Stmt::Assign(dest, Rvalue::Builtin(bi, a2, ret)) = then[j].clone() else {
        unreachable!()
    };
    let slot_args = vec![a2[0].clone(), Operand::Copy(Place::Local(t)), a2[1].clone()];
    if bi == Builtin::DictRef {
        then[j] = Stmt::Assign(dest, Rvalue::Builtin(Builtin::DictSlot, slot_args, ret));
    } else {
        let p = base + new_locals.len();
        let pty = Ty::Ref(Box::new(ret.clone()));
        new_locals.push(Local {
            name: "slot".into(),
            ty: pty.clone(),
        });
        let val = Place::Deref(Box::new(Place::Local(p)));
        let read = if ret.is_copy() {
            Rvalue::Use(Operand::Copy(val))
        } else {
            Rvalue::Clone(val)
        };
        then[j] = Stmt::Assign(
            Place::Local(p),
            Rvalue::Builtin(Builtin::DictSlot, slot_args, pty),
        );
        then.insert(j + 1, Stmt::Assign(dest, read));
    }
    Some(())
}

// ---------------------------------------------------------------- range-loop checks

/// How the list is reached: `Local(x)` (a list local) or `Deref(Local(x))` (a `&list` local).
#[derive(Clone, Copy)]
struct Base {
    x: LocalId,
    deref: bool,
}

impl Base {
    fn is(&self, p: &Place) -> bool {
        match p {
            Place::Local(y) => !self.deref && *y == self.x,
            Place::Deref(b) => self.deref && matches!(&**b, Place::Local(y) if *y == self.x),
            _ => false,
        }
    }
}

pub(crate) fn each_stmt(b: &[Stmt], f: &mut dyn FnMut(&Stmt)) {
    for s in b {
        f(s);
        match s {
            Stmt::If { then, els, .. } => {
                each_stmt(then, f);
                each_stmt(els, f);
            }
            Stmt::Loop(b) => each_stmt(b, f),
            Stmt::Switch { cases, default, .. } => {
                for c in cases {
                    each_stmt(&c.1, f);
                }
                each_stmt(default, f);
            }
            _ => {}
        }
    }
}

/// `ListLen(Copy(Local a))` statements in `b`: how many have `a == x`.
fn len_calls_on(b: &[Stmt], x: LocalId) -> usize {
    let mut n = 0;
    each_stmt(b, &mut |s| {
        if let Stmt::Assign(_, Rvalue::Builtin(Builtin::ListLen, a, _)) = s {
            if matches!(&a[0], Operand::Copy(Place::Local(y)) if *y == x) {
                n += 1;
            }
        }
    });
    n
}

fn holds_no_reference(t: &Ty) -> bool {
    match t {
        Ty::Bool | Ty::Char | Ty::Int(_) | Ty::Float(_) | Ty::Str => true,
        Ty::List(e) => holds_no_reference(e),
        _ => false,
    }
}

fn borrows_ended_by_call(f: &Func, s: &Stmt) -> Vec<LocalId> {
    let args = match s {
        Stmt::Eval(Rvalue::Call(_, args)) => args,
        Stmt::Assign(Place::Local(d), Rvalue::Call(_, args))
            if holds_no_reference(&f.locals[*d].ty) =>
        {
            args
        }
        _ => return vec![],
    };
    let mut lent = vec![];
    for arg in args {
        match arg {
            Operand::Const(_) => {}
            Operand::Copy(Place::Local(y)) => match &f.locals[*y].ty {
                Ty::Ref(t) if holds_no_reference(t) => lent.push(*y),
                t if holds_no_reference(t) => {}
                _ => return vec![],
            },
            _ => return vec![],
        }
    }
    lent
}

pub(crate) struct Aliases {
    pub(crate) owner: Vec<Option<LocalId>>,
    pub(crate) escaped: Vec<bool>,
}

pub(crate) fn list_aliases(f: &Func, uses: &[(usize, usize, usize)]) -> Aliases {
    let n = f.locals.len();
    let mut owner: Vec<Option<LocalId>> = vec![None; n];
    let mut escaped = vec![false; n];
    let mut borrows = vec![0usize; n];
    let mut allowed_reads = vec![0usize; n];
    each_stmt(&f.body, &mut |s| {
        match s {
            Stmt::Assign(Place::Local(a), Rvalue::Ref(Place::Local(x))) => {
                if owner[*a].is_none_or(|y| y == *x) {
                    borrows[*a] += 1;
                    owner[*a] = Some(*x);
                } else {
                    escaped[*x] = true;
                }
            }
            Stmt::Assign(_, Rvalue::Ref(Place::Local(x)))
            | Stmt::Eval(Rvalue::Ref(Place::Local(x))) => escaped[*x] = true,
            _ => {}
        }
        if let Stmt::Assign(_, Rvalue::Builtin(_, a, _)) | Stmt::Eval(Rvalue::Builtin(_, a, _)) = s
        {
            if let Some(Operand::Copy(Place::Local(y))) = a.first() {
                allowed_reads[*y] += 1;
            }
        }
        for y in borrows_ended_by_call(f, s) {
            allowed_reads[y] += 1;
        }
    });
    for a in 0..n {
        let Some(x) = owner[a] else {
            continue;
        };
        let (writes, places, reads) = uses[a];
        let preset = f.params.contains(&a) || f.captures.contains(&a);
        if preset || places != reads || reads != allowed_reads[a] || writes != borrows[a] {
            escaped[x] = true;
            owner[a] = None;
        }
    }
    Aliases { owner, escaped }
}

fn ok_place(p: &Place, b: Base) -> bool {
    match p {
        Place::Index(q, _) | Place::IndexU(q, _) if b.is(q) => true,
        Place::Index(q, _)
        | Place::IndexU(q, _)
        | Place::Field(q, _)
        | Place::VariantField(q, ..)
        | Place::Deref(q) => ok_place(q, b),
        Place::Local(_) => false,
    }
}

/// Inside `body`, the length of the list at `b` cannot change: it is only indexed (element reads or
/// writes), or measured by `ListLen`; never assigned, borrowed, moved, cloned or dropped.
fn len_stable(body: &mut [Stmt], b: Base, aliases: &[LocalId]) -> bool {
    let (mut bare, mut alias_reads, mut bad) = (0usize, 0usize, false);
    walk(body, &mut |n| match n {
        Node::Dest(x) if x == b.x => bad = true,
        Node::Place(p) if root(p) == b.x => {
            if matches!(p, Place::Local(_)) && b.deref {
                bare += 1;
            } else if !ok_place(p, b) {
                bad = true;
            }
        }
        Node::Op(Operand::Copy(Place::Local(a))) if aliases.contains(a) => alias_reads += 1,
        _ => {}
    });
    let mut lens = 0;
    if b.deref {
        // `ListLen(Copy(Local p))` reads the pointee only
        lens = len_calls_on(body, b.x);
    }
    let alias_lens: usize = aliases.iter().map(|a| len_calls_on(body, *a)).sum();
    !bad && bare == lens && alias_reads == alias_lens
}

fn conv_place(p: &mut Place, b: Base, ok: &mut dyn FnMut(&Operand) -> bool) -> usize {
    match p {
        Place::Index(q, ix) => {
            let mut n = conv_place(q, b, ok);
            if b.is(q) && ok(ix) {
                let (q, ix) = (q.clone(), ix.clone());
                *p = Place::IndexU(q, ix);
                n += 1;
            }
            n
        }
        Place::IndexU(q, _) | Place::Field(q, _) | Place::VariantField(q, ..) | Place::Deref(q) => {
            conv_place(q, b, ok)
        }
        Place::Local(_) => 0,
    }
}

struct Conv {
    b: Base,
    c: LocalId,
    n: usize,
}

impl Conv {
    fn stmt_places(&mut self, s: &mut Stmt, env: &mut Env) {
        let (b, c) = (self.b, self.c);
        let mut n = 0;
        walk(std::slice::from_mut(s), &mut |nd| {
            if let Node::Place(p) = nd {
                n += conv_place(p, b, &mut |ix| {
                    matches!(ix, Operand::Copy(Place::Local(_))) && env.op(ix) == Val::Init(c, 0)
                });
            }
        });
        self.n += n;
    }
    fn block(&mut self, b: &mut [Stmt], env: &mut Env) {
        for s in b.iter_mut() {
            match s {
                Stmt::If { cond, then, els } => {
                    let _ = cond; // a bare local: no place to convert
                    let mut e1 = env.clone();
                    self.block(then, &mut e1);
                    let mut e2 = env.clone();
                    self.block(els, &mut e2);
                    env.kill_written(then);
                    env.kill_written(els);
                }
                Stmt::Loop(body) => {
                    env.kill_written(body);
                    let mut e = env.clone();
                    self.block(body, &mut e);
                }
                Stmt::Switch { cases, default, .. } => {
                    for c in cases.iter_mut() {
                        let mut e = env.clone();
                        self.block(&mut c.1, &mut e);
                        env.kill_written(&mut c.1);
                    }
                    let mut e = env.clone();
                    self.block(default, &mut e);
                    env.kill_written(default);
                    // the scrutinee place has no index we could prove anything about
                }
                s => {
                    self.stmt_places(s, env);
                    env.step(s);
                }
            }
        }
    }
}

fn range_loops(f: &mut Func, st: &mut Stats) {
    let u = usage(f);
    let plain = plain_locals(f);
    let snapshot_locals = f.locals.clone();
    let found = list_aliases(f, &u);
    let mut alias_cache: Cache = HashMap::new();
    for (x, l) in snapshot_locals.iter().enumerate() {
        if matches!(l.ty, Ty::List(_)) && !f.captures.contains(&x) && !found.escaped[x] {
            alias_cache.insert(x, vec![]);
        }
    }
    for (a, x) in found.owner.iter().enumerate() {
        if let Some(aliases) = x.and_then(|x| alias_cache.get_mut(&x)) {
            aliases.push(a);
        }
    }
    let (mut idx_n, mut add_n) = (0, 0);
    each_block(&mut f.body, &mut |b| {
        let mut env = Env::new(&plain);
        for s in b.iter_mut() {
            if matches!(s, Stmt::Loop(_)) {
                let (a, i) = one_loop(s, &mut env, &plain, &snapshot_locals, &alias_cache);
                add_n += a;
                idx_n += i;
            }
            env.step(s);
        }
    });
    st.counter_unchecked += add_n;
    st.index_unchecked += idx_n;
}

type Cache = HashMap<LocalId, Vec<LocalId>>;

/// Returns (counter adds made unchecked, index places made unchecked).
fn one_loop(
    s: &mut Stmt,
    env: &mut Env,
    plain: &[bool],
    locals: &[Local],
    cache: &Cache,
) -> (usize, usize) {
    let Stmt::Loop(body) = s else {
        return (0, 0);
    };
    let none = (0, 0);
    if body.len() < 3 {
        return none;
    }
    // t = c < e; if t {} else { break }
    let (
        Stmt::Assign(Place::Local(t), Rvalue::Bin(BinOp::Lt, Operand::Copy(Place::Local(c)), e)),
        Stmt::If {
            cond: Operand::Copy(Place::Local(t2)),
            then,
            els,
        },
    ) = (&body[0], &body[1])
    else {
        return none;
    };
    if t != t2 || !then.is_empty() || !matches!(els.as_slice(), [Stmt::Break]) {
        return none;
    }
    let (c, e) = (*c, e.clone());
    let int_c = matches!(locals[c].ty, Ty::Int(_));
    if !int_c || !plain.get(c).copied().unwrap_or(false) {
        return none;
    }
    // the single write of `c` in the whole body: top-level `c = c + 1`
    let mut writes = 0;
    walk(&mut body[..], &mut |n| {
        if matches!(n, Node::Dest(x) if x == c) {
            writes += 1;
        }
    });
    let m = body.iter().position(|s| {
        matches!(s, Stmt::Assign(Place::Local(x), Rvalue::Bin(BinOp::Add, Operand::Copy(Place::Local(y)), Operand::Const(Const::Int(1, _)))) if *x == c && *y == c)
    });
    let Some(m) = m.filter(|m| writes == 1 && *m >= 2) else {
        return none;
    };
    // Loop entry value of c: a non-negative constant (checked before any rewrite).
    let start = env.val(c);
    let nonneg = matches!(&start, Val::K(s) if s.starts_with("Int(") && !s.starts_with("Int(-"));
    let Stmt::Assign(_, rv) = &mut body[m] else {
        unreachable!()
    };
    let Rvalue::Bin(op, ..) = rv else {
        unreachable!()
    };
    *op = BinOp::WrapAdd; // c < e held and c is not written since: c + 1 cannot overflow
    let mut adds = 1;
    if !nonneg {
        return (adds, 0);
    }
    // bounds: end must be the length of a list that cannot change in the body
    let Operand::Copy(Place::Local(el)) = &e else {
        return (adds, 0);
    };
    let mut e_written = false;
    walk(&mut body[..], &mut |n| {
        if matches!(n, Node::Dest(x) if x == *el) {
            e_written = true;
        }
    });
    let ve = env.val(*el);
    let Val::Len(x) = ve else {
        return (adds, 0);
    };
    let b = match &locals[x].ty {
        Ty::List(_) => Base { x, deref: false },
        Ty::Ref(t) if matches!(**t, Ty::List(_)) => Base { x, deref: true },
        _ => return (adds, 0),
    };
    let aliases = if b.deref {
        vec![]
    } else {
        match cache.get(&x) {
            Some(a) => a.clone(),
            _ => return (adds, 0),
        }
    };
    if e_written || !len_stable(&mut body[..], b, &aliases) {
        return (adds, 0);
    }
    let mut cv = Conv { b, c, n: 0 };
    let mut e2 = Env::new(plain);
    cv.block(&mut body[2..], &mut e2);
    adds += 0;
    (adds, cv.n)
}

pub(crate) fn run_ranges(f: &mut Func, st: &mut Stats) {
    range_loops(f, st);
}
