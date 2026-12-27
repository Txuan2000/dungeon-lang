//! Front-end types with inference variables and union-find style unification.
use dg_ir::{FloatTy, IntTy};

pub type AdtId = usize;

#[derive(Clone, Debug, PartialEq, Eq, Hash, Default)]
pub enum Ty {
    Var(u32),
    /// Generic parameter of the item being declared (index into its generics).
    Param(u32),
    /// Error recovery: unifies silently with everything.
    Err,
    #[default]
    Unit,
    Never,
    Bool,
    Char,
    Str,
    Int(IntTy),
    Float(FloatTy),
    List(Box<Ty>),
    Dict(Box<Ty>, Box<Ty>),
    Tuple(Vec<Ty>),
    Adt(AdtId, Vec<Ty>),
    /// C pointer `ptr[T]` (phase 3 FFI), Copy.
    Ptr(Box<Ty>),
    /// `array[T, N]` (fixed size, Copy; T is a number, bool, ptr, C struct or array).
    Array(Box<Ty>, u32),
    /// `fn(A, B) -> R` (phase 4): parameter type only; params are read-only borrows. Copy.
    Fn(Vec<Ty>, Box<Ty>),
    /// `cfn(A, B) -> R`: a C function pointer (code address only, may be null). Copy. Params and return are
    /// C-ABI types. Made from the name of a top-level fn or read from a C struct field; calling it needs `unsafe:`.
    CFn(Vec<Ty>, Box<Ty>),
    /// Escaping closure `fn(A, B) -> R` in any position but a plain (borrowed) parameter, or an
    /// `owned` parameter: heap closure capturing by value. NOT Copy (Clone = refcount++).
    /// Unifies with `Fn` (a `Clo` may be passed to a `fn` parameter as a borrowed view).
    /// The `bool` is the `+ Send` bit: `fn(..) -> R + Send`, every capture is `Send`. Two `Clo`
    /// unify only with equal bits; `Send` -> plain is a coercion done where a value meets an
    /// expected type (`expr_want`), plain -> `Send` needs a proof there (see DESIGN.md S5).
    Clo(Vec<Ty>, Box<Ty>, bool),
    /// `thread.Scope`,`thread.JoinHandle[T]`, `thread.Sender[T]`, `thread.Receiver[T]`.
    Scope,
    JoinHandle(Box<Ty>),
    Sender(Box<Ty>),
    Receiver(Box<Ty>),
    Rc(Box<Ty>, bool),
    Weak(Box<Ty>),
    /// `task.Task[T]`: a started async call (a future); `await` consumes it. Not Copy.
    Task(Box<Ty>),
    /// `task.Group`: handle of a `task.group` body; Copy, only meaningful inside the group.
    Group,
}

pub const INT: Ty = Ty::Int(IntTy::I64);
pub const FLOAT: Ty = Ty::Float(FloatTy::F64);

impl Ty {
    pub fn subst(&self, args: &[Ty]) -> Ty {
        match self {
            Ty::Param(i) => args.get(*i as usize).cloned().unwrap_or(Ty::Err),
            Ty::List(t) => Ty::List(Box::new(t.subst(args))),
            Ty::Ptr(t) => Ty::Ptr(Box::new(t.subst(args))),
            Ty::Array(t, n) => Ty::Array(Box::new(t.subst(args)), *n),
            Ty::JoinHandle(t) => Ty::JoinHandle(Box::new(t.subst(args))),
            Ty::Sender(t) => Ty::Sender(Box::new(t.subst(args))),
            Ty::Receiver(t) => Ty::Receiver(Box::new(t.subst(args))),
            Ty::Rc(t, a) => Ty::Rc(Box::new(t.subst(args)), *a),
            Ty::Weak(t) => Ty::Weak(Box::new(t.subst(args))),
            Ty::Task(t) => Ty::Task(Box::new(t.subst(args))),
            Ty::Fn(ps, r) => Ty::Fn(
                ps.iter().map(|t| t.subst(args)).collect(),
                Box::new(r.subst(args)),
            ),
            Ty::CFn(ps, r) => Ty::CFn(
                ps.iter().map(|t| t.subst(args)).collect(),
                Box::new(r.subst(args)),
            ),
            Ty::Clo(ps, r, s) => Ty::Clo(
                ps.iter().map(|t| t.subst(args)).collect(),
                Box::new(r.subst(args)),
                *s,
            ),
            Ty::Dict(k, v) => Ty::Dict(Box::new(k.subst(args)), Box::new(v.subst(args))),
            Ty::Tuple(ts) => Ty::Tuple(ts.iter().map(|t| t.subst(args)).collect()),
            Ty::Adt(a, ts) => Ty::Adt(*a, ts.iter().map(|t| t.subst(args)).collect()),
            t => t.clone(),
        }
    }
    pub fn any(&self, f: &dyn Fn(&Ty) -> bool) -> bool {
        if f(self) {
            return true;
        }
        match self {
            Ty::List(t)
            | Ty::Ptr(t)
            | Ty::Array(t, _)
            | Ty::JoinHandle(t)
            | Ty::Task(t)
            | Ty::Sender(t)
            | Ty::Receiver(t)
            | Ty::Weak(t)
            | Ty::Rc(t, _) => t.any(f),
            Ty::Dict(k, v) => k.any(f) || v.any(f),
            Ty::Fn(ps, r) | Ty::CFn(ps, r) | Ty::Clo(ps, r, _) => {
                ps.iter().any(|t| t.any(f)) || r.any(f)
            }
            Ty::Tuple(ts) | Ty::Adt(_, ts) => ts.iter().any(|t| t.any(f)),
            _ => false,
        }
    }
    pub fn is_err(&self) -> bool {
        self.any(&|t| matches!(t, Ty::Err))
    }
}

const LARGEST_TYPE: usize = 100;

pub fn too_big(targs: &[Ty]) -> bool {
    let nodes = std::cell::Cell::new(0);
    targs.iter().any(|t| {
        t.any(&|_| {
            nodes.set(nodes.get() + 1);
            nodes.get() > LARGEST_TYPE
        })
    })
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum VarKind {
    Any,
    Int,
    Float,
}

#[derive(Default, Clone)]
pub struct Infer {
    vars: Vec<(Option<Ty>, VarKind)>,
}

impl Infer {
    pub fn fresh(&mut self, kind: VarKind) -> Ty {
        self.vars.push((None, kind));
        Ty::Var(self.vars.len() as u32 - 1)
    }
    pub fn kind(&self, v: u32) -> VarKind {
        self.vars[v as usize].1
    }
    /// Follow bindings of the outermost var.
    pub fn shallow(&self, t: &Ty) -> Ty {
        let mut t = t.clone();
        while let Ty::Var(v) = t {
            match &self.vars[v as usize].0 {
                Some(b) => t = b.clone(),
                None => return t,
            }
        }
        t
    }
    pub fn zonk(&self, t: &Ty) -> Ty {
        match self.shallow(t) {
            Ty::List(e) => Ty::List(Box::new(self.zonk(&e))),
            Ty::Ptr(e) => Ty::Ptr(Box::new(self.zonk(&e))),
            Ty::Array(e, n) => Ty::Array(Box::new(self.zonk(&e)), n),
            Ty::JoinHandle(e) => Ty::JoinHandle(Box::new(self.zonk(&e))),
            Ty::Sender(e) => Ty::Sender(Box::new(self.zonk(&e))),
            Ty::Receiver(e) => Ty::Receiver(Box::new(self.zonk(&e))),
            Ty::Rc(e, a) => Ty::Rc(Box::new(self.zonk(&e)), a),
            Ty::Weak(e) => Ty::Weak(Box::new(self.zonk(&e))),
            Ty::Task(e) => Ty::Task(Box::new(self.zonk(&e))),
            Ty::Fn(ps, r) => Ty::Fn(
                ps.iter().map(|t| self.zonk(t)).collect(),
                Box::new(self.zonk(&r)),
            ),
            Ty::CFn(ps, r) => Ty::CFn(
                ps.iter().map(|t| self.zonk(t)).collect(),
                Box::new(self.zonk(&r)),
            ),
            Ty::Clo(ps, r, s) => Ty::Clo(
                ps.iter().map(|t| self.zonk(t)).collect(),
                Box::new(self.zonk(&r)),
                s,
            ),
            Ty::Dict(k, v) => Ty::Dict(Box::new(self.zonk(&k)), Box::new(self.zonk(&v))),
            Ty::Tuple(ts) => Ty::Tuple(ts.iter().map(|t| self.zonk(t)).collect()),
            Ty::Adt(a, ts) => Ty::Adt(a, ts.iter().map(|t| self.zonk(t)).collect()),
            t => t,
        }
    }
    fn occurs(&self, v: u32, t: &Ty) -> bool {
        match self.shallow(t) {
            Ty::Var(w) => v == w,
            Ty::List(e)
            | Ty::Ptr(e)
            | Ty::Array(e, _)
            | Ty::JoinHandle(e)
            | Ty::Task(e)
            | Ty::Sender(e)
            | Ty::Receiver(e)
            | Ty::Weak(e)
            | Ty::Rc(e, _) => self.occurs(v, &e),
            Ty::Dict(k, w) => self.occurs(v, &k) || self.occurs(v, &w),
            Ty::Fn(ps, r) | Ty::CFn(ps, r) | Ty::Clo(ps, r, _) => {
                ps.iter().any(|t| self.occurs(v, t)) || self.occurs(v, &r)
            }
            Ty::Tuple(ts) | Ty::Adt(_, ts) => ts.iter().any(|t| self.occurs(v, t)),
            _ => false,
        }
    }
    pub fn unify(&mut self, a: &Ty, b: &Ty) -> bool {
        let (a, b) = (self.shallow(a), self.shallow(b));
        match (&a, &b) {
            (Ty::Err, _) | (_, Ty::Err) | (Ty::Never, _) | (_, Ty::Never) => true,
            (Ty::Var(x), Ty::Var(y)) => {
                if x == y {
                    return true;
                }
                let (kx, ky) = (self.kind(*x), self.kind(*y));
                let k = match (kx, ky) {
                    (VarKind::Any, k) | (k, VarKind::Any) => k,
                    (k1, k2) if k1 == k2 => k1,
                    _ => return false,
                };
                self.vars[*y as usize].1 = k;
                self.vars[*x as usize].0 = Some(b.clone());
                true
            }
            (Ty::Var(x), t) | (t, Ty::Var(x)) => {
                let ok = match self.kind(*x) {
                    VarKind::Any => !self.occurs(*x, t),
                    VarKind::Int => matches!(t, Ty::Int(_)),
                    VarKind::Float => matches!(t, Ty::Float(_)),
                };
                if ok {
                    self.vars[*x as usize].0 = Some(t.clone());
                }
                ok
            }
            (Ty::List(x), Ty::List(y))
            | (Ty::Ptr(x), Ty::Ptr(y))
            | (Ty::JoinHandle(x), Ty::JoinHandle(y))
            | (Ty::Task(x), Ty::Task(y))
            | (Ty::Sender(x), Ty::Sender(y))
            | (Ty::Weak(x), Ty::Weak(y))
            | (Ty::Receiver(x), Ty::Receiver(y)) => self.unify(x, y),
            (Ty::Rc(x, p), Ty::Rc(y, q)) => p == q && self.unify(x, y),
            (Ty::Array(x, n), Ty::Array(y, m)) => n == m && self.unify(x, y),
            (Ty::Fn(xs, r1) | Ty::Clo(xs, r1, _), Ty::Fn(ys, r2) | Ty::Clo(ys, r2, _)) => {
                !matches!((&a, &b), (Ty::Clo(.., s), Ty::Clo(.., t)) if s != t)
                    && xs.len() == ys.len()
                    && xs.iter().zip(ys).all(|(x, y)| self.unify(x, y))
                    && self.unify(r1, r2)
            }
            (Ty::CFn(xs, r1), Ty::CFn(ys, r2)) => {
                xs.len() == ys.len()
                    && xs.iter().zip(ys).all(|(x, y)| self.unify(x, y))
                    && self.unify(r1, r2)
            }
            (Ty::Dict(k1, v1), Ty::Dict(k2, v2)) => self.unify(k1, k2) && self.unify(v1, v2),
            (Ty::Tuple(xs), Ty::Tuple(ys)) => {
                xs.len() == ys.len() && xs.iter().zip(ys).all(|(x, y)| self.unify(x, y))
            }
            (Ty::Adt(i, xs), Ty::Adt(j, ys)) => {
                i == j && xs.iter().zip(ys).all(|(x, y)| self.unify(x, y))
            }
            _ => a == b,
        }
    }
    /// Integer literal vars -> int, float literal vars -> float.
    pub fn apply_defaults(&mut self) {
        for i in 0..self.vars.len() {
            if self.vars[i].0.is_none() {
                match self.vars[i].1 {
                    VarKind::Int => self.vars[i].0 = Some(INT),
                    VarKind::Float => self.vars[i].0 = Some(FLOAT),
                    VarKind::Any => {}
                }
            }
        }
    }
}

/// Copy types: numbers, bool, char, `ptr` (+ unit/never/err for recovery). C structs are Copy
/// too, which needs the item tables: see `Globals::is_copy`.
/// shortcut: tuples of Copy types are treated as non-Copy (IR Adt is never Copy), upgrade when
/// the IR gets Copy aggregates.
pub fn is_copy(t: &Ty) -> bool {
    matches!(
        t,
        Ty::Unit
            | Ty::Never
            | Ty::Err
            | Ty::Bool
            | Ty::Char
            | Ty::Int(_)
            | Ty::Float(_)
            | Ty::Ptr(_)
            | Ty::Array(..)
            | Ty::Fn(..)
            | Ty::CFn(..)
            | Ty::Scope
            | Ty::Group
    )
}

pub fn int_name(i: IntTy) -> &'static str {
    match i {
        IntTy::I8 => "i8",
        IntTy::I16 => "i16",
        IntTy::I32 => "i32",
        IntTy::I64 => "int",
        IntTy::U8 => "u8",
        IntTy::U16 => "u16",
        IntTy::U32 => "u32",
        IntTy::U64 => "u64",
    }
}

pub fn int_range(i: IntTy) -> (i128, i128) {
    let b = i.bits();
    if i.signed() {
        (-(1i128 << (b - 1)), (1i128 << (b - 1)) - 1)
    } else {
        (0, (1i128 << b) - 1)
    }
}

pub fn prim_by_name(n: &str) -> Option<Ty> {
    Some(match n {
        "int" | "i64" => INT,
        "i8" => Ty::Int(IntTy::I8),
        "i16" => Ty::Int(IntTy::I16),
        "i32" => Ty::Int(IntTy::I32),
        "u8" => Ty::Int(IntTy::U8),
        "u16" => Ty::Int(IntTy::U16),
        "u32" => Ty::Int(IntTy::U32),
        "u64" => Ty::Int(IntTy::U64),
        "float" => FLOAT,
        "f32" => Ty::Float(FloatTy::F32),
        "bool" => Ty::Bool,
        "char" => Ty::Char,
        "str" => Ty::Str,
        _ => return None,
    })
}

/// Levenshtein distance, for "có phải ý bạn là ...?" suggestions.
pub fn edit_distance(a: &str, b: &str) -> usize {
    let b: Vec<char> = b.chars().collect();
    let mut prev: Vec<usize> = (0..=b.len()).collect();
    for (i, ca) in a.chars().enumerate() {
        let mut cur = vec![i + 1];
        for (j, cb) in b.iter().enumerate() {
            cur.push(
                (prev[j] + (ca != *cb) as usize)
                    .min(prev[j + 1] + 1)
                    .min(cur[j] + 1),
            );
        }
        prev = cur;
    }
    prev[b.len()]
}

pub fn suggest<'a>(name: &str, cands: impl Iterator<Item = &'a str>) -> Option<String> {
    let max = name.chars().count().div_ceil(3).max(1);
    cands
        .filter(|c| *c != name)
        .map(|c| (edit_distance(name, c), c))
        .filter(|(d, _)| *d <= max)
        .min()
        .map(|(_, c)| c.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn unify_literals() {
        let mut inf = Infer::default();
        let a = inf.fresh(VarKind::Int);
        assert!(!inf.unify(&a, &Ty::Str));
        assert!(inf.unify(&a, &Ty::Int(IntTy::U32)));
        assert_eq!(inf.zonk(&a), Ty::Int(IntTy::U32));
        let l = inf.fresh(VarKind::Any);
        assert!(inf.unify(
            &Ty::List(Box::new(l.clone())),
            &Ty::List(Box::new(Ty::Never))
        ));
        let f = inf.fresh(VarKind::Float);
        inf.apply_defaults();
        assert_eq!(inf.zonk(&f), FLOAT);
        assert_eq!(
            suggest("prnt", ["print", "panic"].into_iter()),
            Some("print".into())
        );
    }
}
