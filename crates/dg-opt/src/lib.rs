//! Optimization passes on Dungeon IR (spec F18). Every pass is conservative: anything not
//! explicitly understood is left alone. Run to a fixed point (bounded) by [`optimize`].
//!
//! Never done on purpose: folding an op that can panic (overflow, div by zero, bad shift,
//! out-of-range cast, float->int cast that does not fit), producing inf/NaN/-0.0, removing anything
//! that calls, allocates, moves or may index out of bounds.
#![forbid(unsafe_code)]

use dg_ir::*;

mod fuse;

/// Work done per pass over a whole program (see `optimize_stats`).
#[derive(Clone, Copy, Debug, Default)]
pub struct Stats {
    /// Rvalues replaced by a constant.
    pub folded: usize,
    /// Statements removed by branch folding (the `If`/`Switch` and the untaken arms).
    pub branch_stmts: usize,
    /// Statements removed after a diverging statement.
    pub dead_stmts: usize,
    /// Dead assignments removed.
    pub unused_stmts: usize,
    /// Operands replaced by a propagated constant.
    pub propagated: usize,
    /// `contains(d, k)` + `d[k]` pairs fused into one hash lookup.
    pub dict_fused: usize,
    /// Range-loop counter increments whose overflow check was removed (`c < end` held).
    pub counter_unchecked: usize,
    /// `xs[i]` bounds checks removed (`for i in range(xs.len())`, `xs` length fixed in the body).
    pub index_unchecked: usize,
}

impl Stats {
    pub fn removed(&self) -> usize {
        self.branch_stmts + self.dead_stmts + self.unused_stmts
    }
}

pub fn optimize(p: &mut Program) {
    optimize_stats(p);
}

pub fn optimize_stats(p: &mut Program) -> Stats {
    let never: Vec<bool> = p.funcs.iter().map(|f| f.ret == Ty::Never).collect();
    let panics_can_be_caught = !p.exports.is_empty() || makes_c_callbacks(p);
    let mut st = Stats::default();
    for f in p.funcs.iter_mut().filter(|f| f.extern_c.is_none()) {
        for _ in 0..16 {
            let (d0, c0, i0) = (st.dict_fused, st.counter_unchecked, st.index_unchecked);
            fuse::fuse_dicts(f, &mut st);
            fuse::run_ranges(f, &mut st);
            let fused =
                (st.dict_fused - d0) + (st.counter_unchecked - c0) + (st.index_unchecked - i0);
            let folded = fold_consts(&mut f.body);
            let propagated = copy_prop(f);
            let n0 = count(&f.body);
            branch_fold(&mut f.body);
            let n1 = count(&f.body);
            dead_code(&mut f.body, &never, panics_can_be_caught);
            let n2 = count(&f.body);
            unused_assigns(f);
            let n3 = count(&f.body);
            st.folded += folded;
            st.propagated += propagated;
            st.branch_stmts += n0 - n1;
            st.dead_stmts += n1 - n2;
            st.unused_stmts += n2 - n3;
            if fused + folded + propagated + (n0 - n3) == 0 {
                break;
            }
        }
    }
    st
}

fn count(b: &[Stmt]) -> usize {
    b.iter()
        .map(|s| {
            1 + match s {
                Stmt::If { then, els, .. } => count(then) + count(els),
                Stmt::Loop(b) => count(b),
                Stmt::Switch { cases, default, .. } => {
                    cases.iter().map(|c| count(&c.1)).sum::<usize>() + count(default)
                }
                _ => 0,
            }
        })
        .sum()
}

// ---------------------------------------------------------------- traversal

/// Pre-order over a block and all nested blocks.
fn each_block(b: &mut Vec<Stmt>, f: &mut dyn FnMut(&mut Vec<Stmt>)) {
    f(b);
    for s in b.iter_mut() {
        match s {
            Stmt::If { then, els, .. } => {
                each_block(then, f);
                each_block(els, f);
            }
            Stmt::Loop(b) => each_block(b, f),
            Stmt::Switch { cases, default, .. } => {
                for c in cases {
                    each_block(&mut c.1, f);
                }
                each_block(default, f);
            }
            _ => {}
        }
    }
}

enum Node<'a> {
    /// An operand (reported before the place it contains).
    Op(&'a mut Operand),
    /// Any place occurrence except a plain-local assignment target.
    Place(&'a mut Place),
    /// `Assign(Local(x), _)` target.
    Dest(LocalId),
}

fn walk_place(p: &mut Place, f: &mut dyn FnMut(Node)) {
    f(Node::Place(p));
    walk_place_inner(p, f);
}

fn walk_place_inner(p: &mut Place, f: &mut dyn FnMut(Node)) {
    match p {
        Place::Local(_) => {}
        Place::Deref(b) | Place::Field(b, _) | Place::VariantField(b, ..) => walk_place_inner(b, f),
        Place::Index(b, i) | Place::IndexU(b, i) => {
            walk_place_inner(b, f);
            walk_op(i, f);
        }
    }
}

fn walk_op(o: &mut Operand, f: &mut dyn FnMut(Node)) {
    f(Node::Op(o));
    if let Operand::Copy(p) = o {
        walk_place(p, f);
    }
}

fn walk_rv(rv: &mut Rvalue, f: &mut dyn FnMut(Node)) {
    match rv {
        Rvalue::Use(o) | Rvalue::Un(_, o) | Rvalue::Cast(o, _) => walk_op(o, f),
        Rvalue::Ref(p) | Rvalue::Clone(p) | Rvalue::Tag(p) => walk_place(p, f),
        Rvalue::Bin(_, a, b) => {
            walk_op(a, f);
            walk_op(b, f);
        }
        Rvalue::Call(_, v)
        | Rvalue::Builtin(_, v, _)
        | Rvalue::Struct(_, v)
        | Rvalue::Variant(_, _, v)
        | Rvalue::List(_, v)
        | Rvalue::Closure(_, v)
        | Rvalue::CloNew(_, v)
        | Rvalue::Array(_, v) => v.iter_mut().for_each(|o| walk_op(o, f)),
        Rvalue::CloView(c) => walk_op(c, f),
        Rvalue::CallFn(c, v) | Rvalue::CallCFn(c, v) => {
            walk_op(c, f);
            v.iter_mut().for_each(|o| walk_op(o, f));
        }
        Rvalue::Dict(_, _, kv) => {
            for (k, v) in kv {
                walk_op(k, f);
                walk_op(v, f);
            }
        }
        Rvalue::Format(parts) => {
            for p in parts {
                match p {
                    FmtPart::Lit(_) => {}
                    FmtPart::Val(o, _) | FmtPart::Spec(o, _, _) => walk_op(o, f),
                    FmtPart::SpecDyn(o, _, _, w, p) => {
                        walk_op(o, f);
                        for x in [w, p].into_iter().flatten() {
                            walk_op(x, f);
                        }
                    }
                }
            }
        }
        Rvalue::CFnPtr(_) | Rvalue::Zero(_) => {}
    }
}

/// Deep walk over every operand/place of the given statements.
fn walk(b: &mut [Stmt], f: &mut dyn FnMut(Node)) {
    for s in b {
        match s {
            Stmt::Assign(d, rv) => {
                match d {
                    Place::Local(x) => f(Node::Dest(*x)),
                    d => walk_place(d, f),
                }
                walk_rv(rv, f);
            }
            Stmt::Eval(rv) => walk_rv(rv, f),
            Stmt::Drop(p) => walk_place(p, f),
            Stmt::If { cond, then, els } => {
                walk_op(cond, f);
                walk(then, f);
                walk(els, f);
            }
            Stmt::Loop(b) => walk(b, f),
            Stmt::Return(Some(o)) => walk_op(o, f),
            Stmt::Return(None) | Stmt::Break | Stmt::Continue => {}
            Stmt::Switch {
                scrut,
                cases,
                default,
            } => {
                walk_place(scrut, f);
                for c in cases {
                    walk(&mut c.1, f);
                }
                walk(default, f);
            }
        }
    }
}

fn root(p: &Place) -> LocalId {
    match p {
        Place::Local(x) => *x,
        Place::Deref(b)
        | Place::Field(b, _)
        | Place::VariantField(b, ..)
        | Place::Index(b, _)
        | Place::IndexU(b, _) => root(b),
    }
}

// ---------------------------------------------------------------- 1. constant folding

fn int_min(t: IntTy) -> i128 {
    if t.signed() {
        -(1i128 << (t.bits() - 1))
    } else {
        0
    }
}

fn int_max(t: IntTy) -> i128 {
    if t.signed() {
        (1i128 << (t.bits() - 1)) - 1
    } else {
        (1i128 << t.bits()) - 1
    }
}

fn fits(v: i128, t: IntTy) -> bool {
    (int_min(t)..=int_max(t)).contains(&v)
}

/// Two's complement wrap into `t`.
fn wrap(v: i128, t: IntTy) -> i128 {
    let m = v & ((1i128 << t.bits()) - 1);
    if t.signed() && m > int_max(t) {
        m - (1i128 << t.bits())
    } else {
        m
    }
}

fn cmp<T: PartialOrd>(op: BinOp, a: T, b: T) -> Option<bool> {
    Some(match op {
        BinOp::Eq => a == b,
        BinOp::Ne => a != b,
        BinOp::Lt => a < b,
        BinOp::Le => a <= b,
        BinOp::Gt => a > b,
        BinOp::Ge => a >= b,
        _ => return None,
    })
}

fn int_bin(op: BinOp, a: i128, b: i128, t: IntTy) -> Option<Const> {
    // Operands fit 64 bits, so i128 + - never overflows; * can (u64 * u64), hence checked/wrapping.
    let int = |v: i128| fits(v, t).then_some(Const::Int(v, t));
    let shift = (0..t.bits() as i128).contains(&b);
    match op {
        BinOp::Add => int(a + b),
        BinOp::Sub => int(a - b),
        BinOp::Mul => int(a.checked_mul(b)?),
        BinOp::Div if b != 0 => int(a / b),
        BinOp::Mod if b != 0 && !(b == -1 && a == int_min(t)) => int(a % b),
        BinOp::WrapAdd => Some(Const::Int(wrap(a + b, t), t)),
        BinOp::WrapSub => Some(Const::Int(wrap(a - b, t), t)),
        BinOp::WrapMul => Some(Const::Int(wrap(a.wrapping_mul(b), t), t)),
        BinOp::BitAnd => Some(Const::Int(a & b, t)),
        BinOp::BitOr => Some(Const::Int(a | b, t)),
        BinOp::BitXor => Some(Const::Int(a ^ b, t)),
        BinOp::Shl if shift => Some(Const::Int(wrap(a << b, t), t)),
        BinOp::Shr if shift => Some(Const::Int(a >> b, t)),
        _ => cmp(op, a, b).map(Const::Bool),
    }
}

fn float_ok(v: f64) -> Option<Const> {
    // Non-finite and -0.0 results are left to the C compiler / runtime.
    (v.is_finite() && !(v == 0.0 && v.is_sign_negative())).then_some(Const::Float(v, FloatTy::F64))
}

/// Same for an f32 result (computed with real f32 ops, stored widened).
fn float_ok32(v: f32) -> Option<Const> {
    (v.is_finite() && !(v == 0.0 && v.is_sign_negative()))
        .then_some(Const::Float(v as f64, FloatTy::F32))
}

fn fold_bin(op: BinOp, a: &Const, b: &Const) -> Option<Const> {
    match (a, b) {
        (Const::Int(a, t), Const::Int(b, u)) if t == u => int_bin(op, *a, *b, *t),
        (Const::Float(a, FloatTy::F32), Const::Float(b, FloatTy::F32)) => {
            let (a, b) = (*a as f32, *b as f32);
            match op {
                BinOp::Add => float_ok32(a + b),
                BinOp::Sub => float_ok32(a - b),
                BinOp::Mul => float_ok32(a * b),
                BinOp::Div => float_ok32(a / b),
                _ => cmp(op, a, b).map(Const::Bool),
            }
        }
        (Const::Float(a, t), Const::Float(b, u)) if t == u => match op {
            BinOp::Add if *t == FloatTy::F64 => float_ok(a + b),
            BinOp::Sub if *t == FloatTy::F64 => float_ok(a - b),
            BinOp::Mul if *t == FloatTy::F64 => float_ok(a * b),
            BinOp::Div if *t == FloatTy::F64 => float_ok(a / b),
            _ => cmp(op, a, b).map(Const::Bool),
        },
        (Const::Str(a), Const::Str(b)) if op == BinOp::Add => Some(Const::Str(format!("{a}{b}"))),
        (Const::Bool(a), Const::Bool(b)) if matches!(op, BinOp::Eq | BinOp::Ne) => {
            cmp(op, a, b).map(Const::Bool)
        }
        (Const::Char(a), Const::Char(b)) => cmp(op, a, b).map(Const::Bool),
        _ => None,
    }
}

fn fold_rvalue(rv: &Rvalue) -> Option<Const> {
    match rv {
        Rvalue::Bin(op, Operand::Const(a), Operand::Const(b)) => fold_bin(*op, a, b),
        Rvalue::Un(UnOp::Not, Operand::Const(Const::Bool(b))) => Some(Const::Bool(!b)),
        Rvalue::Un(UnOp::Neg, Operand::Const(Const::Int(a, t))) => {
            fits(-a, *t).then_some(Const::Int(-a, *t))
        }
        Rvalue::Un(UnOp::Neg, Operand::Const(Const::Float(a, FloatTy::F64))) => float_ok(-a),
        Rvalue::Un(UnOp::Neg, Operand::Const(Const::Float(a, FloatTy::F32))) => {
            float_ok32(-(*a as f32))
        }
        // int -> float: always representable as "nearest", rounded once straight from the integer (as C does).
        Rvalue::Cast(Operand::Const(Const::Int(v, _)), Ty::Float(FloatTy::F64)) => {
            float_ok(*v as f64)
        }
        Rvalue::Cast(Operand::Const(Const::Int(v, _)), Ty::Float(FloatTy::F32)) => {
            float_ok32(*v as f32)
        }
        // float -> int: only when the truncated value fits (the runtime check passes), else it panics.
        Rvalue::Cast(Operand::Const(Const::Float(v, _)), Ty::Int(t)) if v.is_finite() => {
            let v = v.trunc();
            fits(v as i128, *t).then_some(Const::Int(v as i128, *t))
        }
        Rvalue::Cast(Operand::Const(c), Ty::Int(t)) => {
            let v = match c {
                Const::Int(v, _) => *v,
                Const::Char(c) => *c as i128,
                _ => return None,
            };
            fits(v, *t).then_some(Const::Int(v, *t))
        }
        Rvalue::Cast(Operand::Const(Const::Int(v, _)), Ty::Char) => {
            char::from_u32(u32::try_from(*v).ok()?).map(Const::Char)
        }
        _ => None,
    }
}

fn fold_consts(body: &mut Vec<Stmt>) -> usize {
    let mut n = 0;
    each_block(body, &mut |b| {
        for s in b {
            if let Stmt::Assign(_, rv) = s {
                if let Some(c) = fold_rvalue(rv) {
                    *rv = Rvalue::Use(Operand::Const(c));
                    n += 1;
                }
            }
        }
    });
    n
}

// ---------------------------------------------------------------- 2. branch folding

/// The variant tag local `x` holds at the end of `out`: the nearest earlier `x = Variant(..)` of the
/// same block, with only plain assignments to *other* locals in between (no call, no write through a
/// place, no borrow of `x`, no control flow), so nothing can have changed `x`.
fn known_variant(out: &[Stmt], x: LocalId) -> Option<u32> {
    fn borrows_x(rv: &Rvalue, x: LocalId) -> bool {
        match rv {
            Rvalue::Ref(p) => root(p) == x,
            Rvalue::Call(..)
            | Rvalue::CallFn(..)
            | Rvalue::CallCFn(..)
            | Rvalue::Builtin(..)
            | Rvalue::Closure(..)
            | Rvalue::CloNew(..)
            | Rvalue::CloView(..) => true,
            _ => false,
        }
    }
    for s in out.iter().rev() {
        match s {
            Stmt::Assign(Place::Local(y), Rvalue::Variant(_, tag, _)) if *y == x => {
                return Some(*tag)
            }
            Stmt::Assign(Place::Local(y), rv) if *y != x && !borrows_x(rv, x) => {}
            _ => return None,
        }
    }
    None
}

fn branch_fold(body: &mut Vec<Stmt>) {
    each_block(body, &mut |b| {
        let mut out: Vec<Stmt> = Vec::with_capacity(b.len());
        for s in std::mem::take(b) {
            let known = match &s {
                Stmt::Switch {
                    scrut: Place::Local(x),
                    ..
                } => known_variant(&out, *x),
                _ => None,
            };
            match s {
                Stmt::If {
                    cond: Operand::Const(Const::Bool(c)),
                    then,
                    els,
                } => out.extend(if c { then } else { els }),
                Stmt::Switch { cases, default, .. } if known.is_some() => {
                    match cases.into_iter().find(|c| Some(c.0) == known) {
                        Some(c) => out.extend(c.1),
                        None => out.extend(default),
                    }
                }
                s => out.push(s),
            }
        }
        *b = out;
    });
}

// ---------------------------------------------------------------- 3. dead code

fn diverges(s: &Stmt, never: &[bool]) -> bool {
    let call_never = |rv: &Rvalue| match rv {
        Rvalue::Call(f, _) => never[*f],
        Rvalue::Builtin(Builtin::Panic, ..) => true,
        _ => false,
    };
    match s {
        Stmt::Return(_) | Stmt::Break | Stmt::Continue => true,
        Stmt::Eval(rv) | Stmt::Assign(_, rv) => call_never(rv),
        _ => false,
    }
}

fn makes_c_callbacks(p: &mut Program) -> bool {
    let mut found = false;
    for f in &mut p.funcs {
        each_block(&mut f.body, &mut |b| {
            found |= b.iter().any(|s| {
                matches!(
                    s,
                    Stmt::Assign(_, Rvalue::CFnPtr(_)) | Stmt::Eval(Rvalue::CFnPtr(_))
                )
            });
        });
    }
    found
}

fn dead_code(body: &mut Vec<Stmt>, never: &[bool], drops_mark_owners_for_unwinding: bool) {
    each_block(body, &mut |b| {
        if let Some(i) = b.iter().position(|s| diverges(s, never)) {
            let dead = b.split_off(i + 1);
            let may_unwind = matches!(b[i], Stmt::Eval(_) | Stmt::Assign(..));
            if drops_mark_owners_for_unwinding && may_unwind {
                b.extend(dead.into_iter().filter(|s| matches!(s, Stmt::Drop(_))));
            }
        }
    });
}

// ---------------------------------------------------------------- 4. unused temporaries

/// No panic, call, allocation or move: only plain reads of index-free places.
fn pure_place(p: &Place) -> bool {
    match p {
        Place::Local(_) => true,
        Place::Deref(b) | Place::Field(b, _) | Place::VariantField(b, ..) => pure_place(b),
        Place::Index(..) | Place::IndexU(..) => false,
    }
}

fn pure_op(o: &Operand) -> bool {
    match o {
        Operand::Const(_) => true,
        Operand::Copy(p) => pure_place(p),
    }
}

fn pure_rvalue(rv: &Rvalue) -> bool {
    match rv {
        Rvalue::Use(o) | Rvalue::Un(UnOp::Not, o) => pure_op(o),
        Rvalue::Ref(p) | Rvalue::Tag(p) => pure_place(p),
        Rvalue::Zero(_) => true,
        // Comparisons, wrapping and bitwise ops never panic (str `Add` allocates: not listed).
        Rvalue::Bin(op, a, b) => {
            matches!(
                op,
                BinOp::WrapAdd
                    | BinOp::WrapSub
                    | BinOp::WrapMul
                    | BinOp::BitAnd
                    | BinOp::BitOr
                    | BinOp::BitXor
                    | BinOp::Eq
                    | BinOp::Ne
                    | BinOp::Lt
                    | BinOp::Le
                    | BinOp::Gt
                    | BinOp::Ge
            ) && pure_op(a)
                && pure_op(b)
        }
        _ => false,
    }
}

/// Per local: (plain-assignment count, other place occurrences, operand reads of the bare local).
fn usage(f: &mut Func) -> Vec<(usize, usize, usize)> {
    let mut u = vec![(0, 0, 0); f.locals.len()];
    walk(&mut f.body, &mut |n| match n {
        Node::Dest(x) => u[x].0 += 1,
        Node::Place(p) => u[root(p)].1 += 1,
        Node::Op(Operand::Copy(Place::Local(x))) => u[*x].2 += 1,
        Node::Op(_) => {}
    });
    u
}

/// Removes `x = pure` for a Copy-typed local `x` that is never read anywhere in the function.
fn unused_assigns(f: &mut Func) {
    let u = usage(f);
    let keep: Vec<bool> = (0..f.locals.len())
        .map(|x| u[x].1 > 0 || f.params.contains(&x) || f.captures.contains(&x))
        .collect();
    let locals = &f.locals;
    each_block(&mut f.body, &mut |b| {
        b.retain(|s| match s {
            Stmt::Assign(Place::Local(x), rv) => {
                keep[*x] || !locals[*x].ty.is_copy() || !pure_rvalue(rv)
            }
            _ => true,
        })
    });
}

// ---------------------------------------------------------------- 5. copy propagation

/// A scalar local written exactly once (`x = const`, never a param/capture, never borrowed or
/// partially accessed): later statements of the same block read the constant instead.
fn copy_prop(f: &mut Func) -> usize {
    let u = usage(f);
    let cand: Vec<bool> = (0..f.locals.len())
        .map(|x| {
            // u.1 counts every place occurrence, including the bare-read operands (u.2).
            u[x].0 == 1
                && u[x].1 == u[x].2
                && matches!(
                    f.locals[x].ty,
                    Ty::Bool | Ty::Char | Ty::Int(_) | Ty::Float(_)
                )
                && !f.params.contains(&x)
                && !f.captures.contains(&x)
        })
        .collect();
    let mut n = 0;
    each_block(&mut f.body, &mut |b| {
        for i in 0..b.len() {
            let Stmt::Assign(Place::Local(x), Rvalue::Use(Operand::Const(c))) = &b[i] else {
                continue;
            };
            let (x, c) = (*x, c.clone());
            if !cand[x] {
                continue;
            }
            walk(&mut b[i + 1..], &mut |nd| {
                if let Node::Op(o) = nd {
                    if matches!(o, Operand::Copy(Place::Local(y)) if *y == x) {
                        *o = Operand::Const(c.clone());
                        n += 1;
                    }
                }
            });
        }
    });
    n
}
