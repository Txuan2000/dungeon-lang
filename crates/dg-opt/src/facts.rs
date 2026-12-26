use super::*;
use std::collections::{BTreeMap, BTreeSet};

pub(crate) mod no_panic;

const FACT_LIMIT: usize = 256;
const INVARIANT_ROUNDS: usize = 8;
const CONDITION_LIMIT: usize = 16;
const BEYOND_ANY_INTEGER: i128 = 1 << 65;

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Debug)]
enum Val {
    Num(usize),
    Int(i128),
}

#[derive(Clone, Copy, PartialEq)]
struct Cond {
    op: BinOp,
    a: Val,
    b: Val,
}

#[derive(Clone, Default, PartialEq)]
struct Meaning {
    when_true: Vec<Cond>,
    when_false: Vec<Cond>,
    known: Option<bool>,
}

impl Meaning {
    fn of(c: Cond) -> Meaning {
        Meaning {
            when_true: vec![c],
            when_false: vec![negated(c)],
            known: None,
        }
    }

    fn inverted(self) -> Meaning {
        Meaning {
            when_true: self.when_false,
            when_false: self.when_true,
            known: self.known.map(|k| !k),
        }
    }
}

#[derive(Clone, Default)]
struct State {
    vals: BTreeMap<LocalId, Val>,
    conds: BTreeMap<LocalId, Meaning>,
    lens: BTreeMap<LocalId, Val>,
    path_lens: BTreeMap<Path, Val>,
    points_to: BTreeMap<LocalId, Path>,
    differences_below: BTreeSet<(Base, Base, i128)>,
    lows: BTreeMap<usize, i128>,
    sums: BTreeMap<usize, (usize, i128)>,
    variants: BTreeMap<LocalId, u32>,
    apart: BTreeSet<(usize, i128)>,
}

type Base = Option<usize>;

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Debug)]
enum Step {
    Deref,
    Field(usize),
    Payload(usize, usize),
    At(Val),
}

type Path = (LocalId, Vec<Step>);

impl State {
    fn limit_size(&mut self) {
        let largest = [
            self.vals.len(),
            self.conds.len(),
            self.lens.len(),
            self.path_lens.len(),
            self.points_to.len(),
            self.differences_below.len(),
            self.lows.len(),
            self.sums.len(),
            self.variants.len(),
            self.apart.len(),
        ];
        if largest.iter().any(|n| *n > FACT_LIMIT) {
            *self = State::default();
        }
    }

    fn split(&self, v: Val) -> (Base, i128) {
        match v {
            Val::Int(k) => (None, k),
            Val::Num(n) => match self.sums.get(&n) {
                Some((base, offset)) => (Some(*base), *offset),
                None => (Some(n), 0),
            },
        }
    }

    fn sum(&self, base: usize, offset: i128) -> Option<Val> {
        if offset == 0 {
            return Some(Val::Num(base));
        }
        self.sums
            .iter()
            .find(|(_, sum)| **sum == (base, offset))
            .map(|(n, _)| Val::Num(*n))
    }

    fn low(&self, v: Val) -> Option<i128> {
        let Val::Num(n) = v else {
            return self.split(v).1.into();
        };
        let own = self.lows.get(&n).copied();
        let through_base = self
            .sums
            .get(&n)
            .and_then(|(base, offset)| Some(self.lows.get(base)? + offset));
        own.max(through_base)
    }

    fn is_nonneg(&self, v: Val) -> bool {
        self.low(v).is_some_and(|low| low >= 0)
    }

    fn assume_low(&mut self, v: Val, low: i128) {
        if low < -BEYOND_ANY_INTEGER {
            return;
        }
        if let Val::Num(n) = v {
            let low = low.min(BEYOND_ANY_INTEGER);
            let known = self.lows.entry(n).or_insert(low);
            *known = low.max(*known);
        }
    }

    fn assume_difference_below(&mut self, a: Val, b: Val, limit: i128) {
        let ((base_a, offset_a), (base_b, offset_b)) = (self.split(a), self.split(b));
        self.differences_below
            .insert((base_a, base_b, limit + offset_b - offset_a));
        if let Some(low) = self.low(a) {
            self.assume_low(b, low - limit + 1);
        }
    }

    fn assume_less(&mut self, a: Val, b: Val) {
        self.assume_difference_below(a, b, 0);
    }

    fn assume_at_most(&mut self, a: Val, b: Val) {
        self.assume_difference_below(a, b, 1);
    }

    fn assume_no_more_than(&mut self, now: Val, before: Val) {
        let (base, offset) = self.split(before);
        let limits_before: Vec<(Base, Base, i128)> = self
            .differences_below
            .iter()
            .filter(|(a, ..)| base.is_some() && *a == base)
            .copied()
            .collect();
        for (_, b, limit) in limits_before {
            let limited_by = b.map_or(Val::Int(0), Val::Num);
            self.assume_difference_below(now, limited_by, limit + offset);
        }
        self.assume_at_most(now, before);
    }

    fn assume(&mut self, c: Cond) {
        let Cond { op, a, b } = c;
        match op {
            BinOp::Lt => self.assume_less(a, b),
            BinOp::Gt => self.assume_less(b, a),
            BinOp::Le => self.assume_at_most(a, b),
            BinOp::Ge => self.assume_at_most(b, a),
            BinOp::Ne => {
                if a == Val::Int(0) && self.is_nonneg(b) {
                    self.assume_less(a, b);
                } else if b == Val::Int(0) && self.is_nonneg(a) {
                    self.assume_less(b, a);
                }
            }
            _ => {}
        }
    }

    fn is_less(&self, a: Val, b: Val) -> bool {
        let ((base_a, offset_a), (base_b, offset_b)) = (self.split(a), self.split(b));
        if base_a == base_b {
            return offset_a < offset_b;
        }
        let above_a = |low_b: Option<i128>| base_a.is_none() && low_b > Some(offset_a);
        above_a(self.low(b))
            || self.differences_below.iter().any(|(x, y, limit)| {
                let low_x = x.map_or(Some(0), |x| self.low(Val::Num(x)));
                *y == base_b
                    && ((*x == base_a && *limit <= offset_b - offset_a)
                        || above_a(low_x.map(|low| low - limit + 1 + offset_b)))
            })
    }

    fn forget_local(&mut self, x: LocalId) {
        self.vals.remove(&x);
        self.conds.remove(&x);
        self.lens.remove(&x);
        self.variants.remove(&x);
        self.points_to.remove(&x);
        self.forget_paths_from(x);
    }

    fn forget_paths_from(&mut self, x: LocalId) {
        self.path_lens.retain(|path, _| path.0 != x);
        self.points_to.retain(|_, path| path.0 != x);
    }

    fn forget_paths(&mut self) {
        self.path_lens.clear();
        self.points_to.clear();
    }
}

fn cannot_hold_a_list(t: &Ty) -> bool {
    matches!(t, Ty::Bool | Ty::Char | Ty::Int(_) | Ty::Float(_) | Ty::Str)
}

struct Shape<'a> {
    types: &'a [TypeDef],
    local_types: Vec<Ty>,
    path_root: Vec<bool>,
    plain: Vec<bool>,
    integer: Vec<bool>,
    borrowed: Vec<bool>,
    alias_of: Vec<Option<LocalId>>,
    list: Vec<bool>,
    list_param: Vec<bool>,
    is_param: Vec<bool>,
    enum_value: Vec<bool>,
}

impl<'a> Shape<'a> {
    fn new(f: &mut Func, types: &'a [TypeDef]) -> Shape<'a> {
        let uses = usage(f);
        let plain = fuse::plain_locals(f);
        let n = f.locals.len();
        let aliases = fuse::list_aliases(f, &uses);
        let mut borrowed = vec![false; n];
        fuse::each_stmt(&f.body, &mut |s| {
            if let Stmt::Assign(_, Rvalue::Ref(p)) | Stmt::Eval(Rvalue::Ref(p)) = s {
                borrowed[root(p)] = true;
            }
        });
        for x in &f.captures {
            borrowed[*x] = true;
        }
        let list: Vec<bool> = (0..n)
            .map(|x| {
                matches!(f.locals[x].ty, Ty::List(_))
                    && !f.captures.contains(&x)
                    && !aliases.escaped[x]
            })
            .collect();
        let list_param = (0..n)
            .map(|x| {
                matches!(&f.locals[x].ty, Ty::Ref(t) if matches!(**t, Ty::List(_)))
                    && f.params.contains(&x)
                    && uses[x].0 == 0
                    && !borrowed[x]
            })
            .collect();
        let mut path_root = vec![true; n];
        for x in &f.captures {
            path_root[*x] = false;
        }
        fuse::each_stmt(&f.body, &mut |s| {
            if let Stmt::Assign(_, Rvalue::Ref(Place::Local(x)))
            | Stmt::Eval(Rvalue::Ref(Place::Local(x))) = s
            {
                let can_be_redirected = matches!(f.locals[*x].ty, Ty::Ref(_));
                path_root[*x] &= !can_be_redirected;
            }
        });
        Shape {
            types,
            local_types: f.locals.iter().map(|l| l.ty.clone()).collect(),
            path_root,
            plain,
            integer: f
                .locals
                .iter()
                .map(|l| matches!(l.ty, Ty::Int(_)))
                .collect(),
            borrowed,
            alias_of: aliases.owner,
            list,
            list_param,
            is_param: (0..n).map(|x| f.params.contains(&x)).collect(),
            enum_value: f
                .locals
                .iter()
                .map(|l| matches!(l.ty, Ty::Adt(_)))
                .collect(),
        }
    }

    fn type_of(&self, p: &Place) -> Option<&Ty> {
        Some(match p {
            Place::Local(x) => &self.local_types[*x],
            Place::Deref(q) => match self.type_of(q)? {
                Ty::Ref(t) => t,
                _ => return None,
            },
            Place::Field(q, i) => match self.definition(q)? {
                TypeDefKind::Struct { fields, .. } => &fields.get(*i)?.1,
                _ => return None,
            },
            Place::VariantField(q, variant, i) => match self.definition(q)? {
                TypeDefKind::Enum { variants } => variants.get(*variant)?.1.get(*i)?,
                _ => return None,
            },
            Place::Index(q, _) | Place::IndexU(q, _) => match self.type_of(q)? {
                Ty::List(t) | Ty::Array(t, _) => t,
                _ => return None,
            },
        })
    }

    fn definition(&self, p: &Place) -> Option<&TypeDefKind> {
        match self.type_of(p)? {
            Ty::Adt(t) => Some(&self.types.get(*t)?.kind),
            _ => None,
        }
    }

    fn array_length(&self, p: &Place) -> Option<Val> {
        match self.type_of(p)? {
            Ty::Array(_, n) => Some(Val::Int(*n as i128)),
            _ => None,
        }
    }

    fn leaves_every_list_alone(&self, written: &Place) -> bool {
        self.type_of(written).is_some_and(cannot_hold_a_list)
    }

    fn list_place(&self, p: &Place) -> Option<LocalId> {
        match p {
            Place::Local(x) if self.list[*x] => Some(*x),
            Place::Deref(q) => match &**q {
                Place::Local(x) if self.list_param[*x] => Some(*x),
                _ => None,
            },
            _ => None,
        }
    }

    fn measured_list(&self, o: &Operand) -> Option<LocalId> {
        let Operand::Copy(Place::Local(x)) = o else {
            return None;
        };
        match self.alias_of[*x] {
            Some(list) => self.list[list].then_some(list),
            None => self.list_param[*x].then_some(*x),
        }
    }
}

fn suspends(b: Builtin) -> bool {
    matches!(
        b,
        Builtin::AsyncFn
            | Builtin::Await
            | Builtin::TaskGroup
            | Builtin::GroupWait
            | Builtin::TaskYield
            | Builtin::RunLoop
            | Builtin::ThreadScope
    )
}

fn leaves_lists_alone(b: Builtin) -> bool {
    matches!(
        b,
        Builtin::SetLoc
            | Builtin::PrintStr
            | Builtin::StrLen
            | Builtin::StrAt
            | Builtin::StrSlice
            | Builtin::ListLen
            | Builtin::ListSlice
            | Builtin::IntAbs
            | Builtin::FloatSqrt
            | Builtin::FloatAbs
            | Builtin::CharIsDigit
            | Builtin::CharIsAlpha
            | Builtin::CharIsSpace
    )
}

fn changes_only_its_target(rv: &Rvalue) -> bool {
    match rv {
        Rvalue::Builtin(b, ..) => leaves_lists_alone(*b),
        Rvalue::Call(..)
        | Rvalue::CallFn(..)
        | Rvalue::CallCFn(..)
        | Rvalue::Closure(..)
        | Rvalue::CloNew(..)
        | Rvalue::CloView(..) => false,
        _ => true,
    }
}

struct Pass<'a> {
    shape: Shape<'a>,
    never: &'a [bool],
    next: usize,
    folded_stmts: usize,
    unchecked: usize,
    prover: Option<no_panic::Prover<'a>>,
}

impl<'a> Pass<'a> {
    fn new(shape: Shape<'a>, never: &'a [bool]) -> Pass<'a> {
        Pass {
            shape,
            never,
            next: 0,
            folded_stmts: 0,
            unchecked: 0,
            prover: None,
        }
    }

    fn fresh(&mut self) -> Val {
        self.next += 1;
        Val::Num(self.next)
    }

    fn value(&mut self, o: &Operand, st: &mut State) -> Option<Val> {
        match o {
            Operand::Const(Const::Int(k, _)) => Some(Val::Int(*k)),
            Operand::Copy(Place::Local(x)) if self.shape.plain[*x] && self.shape.integer[*x] => {
                let v = match st.vals.get(x) {
                    Some(v) => *v,
                    None => {
                        let v = self.fresh();
                        st.vals.insert(*x, v);
                        v
                    }
                };
                self.note_read(*x, v, st);
                Some(v)
            }
            _ => None,
        }
    }

    fn path(&mut self, p: &Place, st: &mut State) -> Option<Path> {
        match p {
            Place::Local(x) => self.shape.path_root[*x].then(|| (*x, vec![])),
            Place::Deref(q) => {
                let Place::Local(x) = **q else {
                    return None;
                };
                let is_reference = matches!(self.shape.local_types[x], Ty::Ref(_));
                if !is_reference || !self.shape.path_root[x] {
                    return None;
                }
                let target = st.points_to.get(&x).cloned();
                Some(target.unwrap_or_else(|| (x, vec![Step::Deref])))
            }
            Place::Field(q, i) => self.path_step(q, Step::Field(*i), st),
            Place::VariantField(q, variant, i) => {
                self.path_step(q, Step::Payload(*variant, *i), st)
            }
            Place::Index(q, i) | Place::IndexU(q, i) => {
                if !matches!(self.shape.type_of(q)?, Ty::List(_)) {
                    return None;
                }
                let at = self.value(i, st)?;
                self.path_step(q, Step::At(at), st)
            }
        }
    }

    fn path_step(&mut self, p: &Place, step: Step, st: &mut State) -> Option<Path> {
        let (root, mut steps) = self.path(p, st)?;
        steps.push(step);
        Some((root, steps))
    }

    fn path_to_list(&mut self, p: &Place, st: &mut State) -> Option<Path> {
        if !matches!(self.shape.type_of(p)?, Ty::List(_)) {
            return None;
        }
        self.path(p, st)
    }

    fn length_at(&mut self, list: &Place, st: &mut State) -> Option<Val> {
        if let Some(n) = self.shape.array_length(list) {
            return Some(n);
        }
        if let Some(x) = self.shape.list_place(list) {
            return Some(self.length(x, st));
        }
        let path = self.path_to_list(list, st)?;
        if let Some(v) = st.path_lens.get(&path) {
            return Some(*v);
        }
        let v = self.fresh();
        self.note_length(v);
        st.assume_low(v, 0);
        st.path_lens.insert(path, v);
        Some(v)
    }

    fn known_length_at(&mut self, list: &Place, st: &mut State) -> Option<Val> {
        if let Some(n) = self.shape.array_length(list) {
            return Some(n);
        }
        if let Some(x) = self.shape.list_place(list) {
            return st.lens.get(&x).copied();
        }
        let path = self.path_to_list(list, st)?;
        st.path_lens.get(&path).copied()
    }

    fn measured_length(&mut self, o: &Operand, st: &mut State) -> Option<Val> {
        if let Some(list) = self.shape.measured_list(o) {
            return Some(self.length(list, st));
        }
        let Operand::Copy(reference @ Place::Local(_)) = o else {
            return None;
        };
        self.length_at(&Place::Deref(Box::new(reference.clone())), st)
    }

    fn length(&mut self, list: LocalId, st: &mut State) -> Val {
        if let Some(v) = st.lens.get(&list) {
            return *v;
        }
        let v = self.fresh();
        self.note_length(v);
        st.assume_low(v, 0);
        st.lens.insert(list, v);
        v
    }

    fn forget_params(&self, st: &mut State) {
        let shape = &self.shape;
        st.lens.retain(|x, _| !shape.list_param[*x]);
    }

    fn forget_paths_through_returned_refs(&self, st: &mut State) {
        let may_point_at_a_local =
            |path: &Path| path.1.first() == Some(&Step::Deref) && !self.shape.is_param[path.0];
        st.path_lens.retain(|path, _| !may_point_at_a_local(path));
        st.points_to.retain(|_, path| !may_point_at_a_local(path));
    }

    fn forget_borrowed_variants(&self, st: &mut State) {
        let shape = &self.shape;
        st.variants.retain(|x, _| !shape.borrowed[*x]);
    }

    fn forget_moved_lists(&self, s: &mut Stmt, st: &mut State) {
        let shape = &self.shape;
        walk_head(s, &mut |n| {
            let Node::Op(Operand::Copy(p)) = n else {
                return;
            };
            if let Place::Local(x) = p {
                if shape.list[*x] {
                    st.lens.remove(x);
                }
            }
            let copied = shape
                .type_of(p)
                .is_some_and(|t| t.is_copy() || cannot_hold_a_list(t));
            if !copied {
                self.forget_paths_through(p, st);
            }
        });
    }

    fn forget_paths_through(&self, changed: &Place, st: &mut State) {
        match changed {
            Place::Local(x) if !self.shape.borrowed[*x] => st.forget_paths_from(*x),
            _ => st.forget_paths(),
        }
    }

    fn forget_effects_of_rvalue(&self, rv: &Rvalue, st: &mut State) {
        match rv {
            Rvalue::Builtin(b, args, _) => {
                if suspends(*b) {
                    *st = State::default();
                    return;
                }
                if leaves_lists_alone(*b) {
                    return;
                }
                self.forget_borrowed_variants(st);
                let own = match args.first() {
                    Some(Operand::Copy(Place::Local(x))) => self.shape.alias_of[*x],
                    _ => None,
                };
                match own {
                    Some(list) => {
                        st.lens.remove(&list);
                        st.forget_paths_from(list);
                        self.forget_paths_through_returned_refs(st);
                    }
                    None => {
                        self.forget_params(st);
                        st.forget_paths();
                    }
                }
            }
            Rvalue::Ref(p) => {
                st.variants.remove(&root(p));
            }
            rv if self.only_reads_its_arguments(rv) => {}
            rv if !changes_only_its_target(rv) => {
                if let Rvalue::Call(_, args) = rv {
                    for arg in args {
                        if let Operand::Copy(Place::Local(a)) = arg {
                            if let Some(list) = self.shape.alias_of[*a] {
                                st.lens.remove(&list);
                            }
                        }
                    }
                }
                self.forget_borrowed_variants(st);
                self.forget_params(st);
                st.forget_paths();
            }
            _ => {}
        }
    }

    fn forget_effects_of_dest(&self, d: &Place, st: &mut State) {
        let leaves_lists_alone = self.shape.leaves_every_list_alone(d);
        if let Place::Local(x) = d {
            if !leaves_lists_alone {
                self.forget_paths_through(d, st);
            }
            st.forget_local(*x);
            return;
        }
        let x = root(d);
        st.variants.remove(&x);
        self.forget_borrowed_variants(st);
        if self.shape.list_place(d).is_some() {
            st.lens.remove(&x);
        }
        if !leaves_lists_alone {
            self.forget_params(st);
            st.forget_paths();
        }
    }

    fn forget_effects(&self, s: &mut Stmt, st: &mut State) {
        self.forget_moved_lists(s, st);
        match s {
            Stmt::Assign(d, rv) => {
                self.forget_effects_of_rvalue(rv, st);
                self.forget_effects_of_dest(d, st);
            }
            Stmt::Eval(rv) => self.forget_effects_of_rvalue(rv, st),
            Stmt::Drop(p) => self.forget_effects_of_dest(p, st),
            _ => {}
        }
    }

    fn forget_effects_of_block(&self, b: &mut [Stmt], st: &mut State) {
        for s in b {
            self.forget_effects(s, st);
            match s {
                Stmt::If { then, els, .. } => {
                    self.forget_effects_of_block(then, st);
                    self.forget_effects_of_block(els, st);
                }
                Stmt::Loop(b) => self.forget_effects_of_block(b, st),
                Stmt::Switch { cases, default, .. } => {
                    for c in cases {
                        self.forget_effects_of_block(&mut c.1, st);
                    }
                    self.forget_effects_of_block(default, st);
                }
                _ => {}
            }
        }
    }

    fn lows_kept_by_loop(&self, body: &[Stmt], entry: &State) -> BTreeMap<LocalId, i128> {
        let mut lows: BTreeMap<LocalId, i128> = entry
            .vals
            .iter()
            .filter_map(|(x, v)| Some((*x, entry.low(*v)?)))
            .collect();
        for _ in 0..INVARIANT_ROUNDS {
            let mut broken = BTreeSet::new();
            fuse::each_stmt(body, &mut |s| {
                if let Stmt::Assign(Place::Local(x), rv) = s {
                    if lows
                        .get(x)
                        .is_some_and(|low| !stays_at_least(*low, rv, &lows))
                    {
                        broken.insert(*x);
                    }
                }
            });
            if broken.is_empty() {
                return lows;
            }
            for x in broken {
                if lows[&x] > 0 {
                    lows.insert(x, 0);
                } else {
                    lows.remove(&x);
                }
            }
        }
        BTreeMap::new()
    }

    fn only_lowered_by_loop(&self, body: &[Stmt], entry: &State) -> BTreeSet<LocalId> {
        let mut lowered: BTreeSet<LocalId> = entry.vals.keys().copied().collect();
        fuse::each_stmt(body, &mut |s| {
            if let Stmt::Assign(Place::Local(x), rv) = s {
                if !lowers(*x, rv) {
                    lowered.remove(x);
                }
            }
        });
        lowered
    }

    fn loop_head(&mut self, body: &mut [Stmt], entry: &State) -> State {
        let invariant = self.lows_kept_by_loop(body, entry);
        let lowered = self.only_lowered_by_loop(body, entry);
        let mut head = entry.clone();
        self.forget_effects_of_block(body, &mut head);
        for (x, low) in invariant {
            if let std::collections::btree_map::Entry::Vacant(unknown) = head.vals.entry(x) {
                let v = self.fresh();
                unknown.insert(v);
                head.assume_low(v, low);
            }
        }
        for x in lowered {
            let at_entry = entry.vals[&x];
            let now = match head.vals.get(&x) {
                Some(v) if *v == at_entry => continue,
                Some(v) => *v,
                None => {
                    let v = self.fresh();
                    head.vals.insert(x, v);
                    v
                }
            };
            head.assume_no_more_than(now, at_entry);
        }
        head
    }

    fn join(&mut self, a: Option<State>, b: Option<State>) -> Option<State> {
        let (a, b) = match (a, b) {
            (Some(a), Some(b)) => (a, b),
            (a, b) => return a.or(b),
        };
        let mut out = State {
            differences_below: a
                .differences_below
                .intersection(&b.differences_below)
                .copied()
                .collect(),
            lows: a
                .lows
                .iter()
                .filter_map(|(n, low)| Some((*n, *low.min(b.lows.get(n)?))))
                .collect(),
            sums: a
                .sums
                .iter()
                .chain(&b.sums)
                .map(|(n, sum)| (*n, *sum))
                .collect(),
            ..State::default()
        };
        for (x, v) in &a.vals {
            let Some(w) = b.vals.get(x) else {
                continue;
            };
            if v == w {
                out.vals.insert(*x, *v);
            } else if let (Some(low_a), Some(low_b)) = (a.low(*v), b.low(*w)) {
                let merged = self.fresh();
                out.assume_low(merged, low_a.min(low_b));
                out.vals.insert(*x, merged);
            }
        }
        out.conds = same_entries(&a.conds, &b.conds);
        out.lens = same_entries(&a.lens, &b.lens);
        out.path_lens = same_entries(&a.path_lens, &b.path_lens);
        out.points_to = same_entries(&a.points_to, &b.points_to);
        out.variants = same_entries(&a.variants, &b.variants);
        out.apart = a.apart.intersection(&b.apart).copied().collect();
        Some(out)
    }

    fn drop_proven_checks(&mut self, p: &mut Place, st: &mut State) {
        let Place::Index(list, index) = p else {
            return;
        };
        let (Some(i), Some(len)) = (self.value(index, st), self.known_length_at(list, st)) else {
            return;
        };
        if st.is_nonneg(i) && st.is_less(i, len) {
            *p = Place::IndexU(list.clone(), index.clone());
            self.unchecked += 1;
        }
    }

    fn drop_proven_checks_of(&mut self, s: &mut Stmt, st: &mut State) {
        walk_accesses(s, &mut |n| {
            if let Node::Place(p) = n {
                each_projection(p, &mut |q| self.drop_proven_checks(q, st));
            }
        });
    }

    fn learn_from_accesses(&mut self, s: &mut Stmt, st: &mut State) {
        walk_accesses(s, &mut |n| {
            if let Node::Place(p) = n {
                each_projection(p, &mut |q| {
                    let (Place::Index(list, index) | Place::IndexU(list, index)) = q else {
                        return;
                    };
                    let Some(i) = self.value(index, st) else {
                        return;
                    };
                    let Some(len) = self.length_at(list, st) else {
                        return;
                    };
                    st.assume_low(i, 0);
                    st.assume_less(i, len);
                });
            }
        });
    }

    fn learn_from_result(&mut self, x: LocalId, rv: &Rvalue, st: &mut State) -> Learned {
        let mut learned = Learned::default();
        match rv {
            Rvalue::Use(o) => {
                learned.val = self.value(o, st);
                if let Operand::Copy(Place::Local(y)) = o {
                    learned.cond = st.conds.get(y).cloned();
                    learned.len = st.lens.get(y).copied().filter(|_| self.shape.list[*y]);
                    learned.variant = st.variants.get(y).copied();
                }
                if let (Operand::Const(Const::Bool(k)), true) = (o, self.prover.is_some()) {
                    learned.cond = Some(Meaning {
                        known: Some(*k),
                        ..Meaning::default()
                    });
                }
            }
            Rvalue::Clone(Place::Local(y)) => {
                learned.variant = st.variants.get(y).copied();
            }
            Rvalue::Zero(Ty::Int(_)) => learned.val = Some(Val::Int(0)),
            Rvalue::Variant(_, tag, _) => learned.variant = Some(*tag),
            Rvalue::List(_, items) => learned.len = Some(Val::Int(items.len() as i128)),
            Rvalue::Builtin(Builtin::ListLen, args, _) => {
                learned.val = self.measured_length(&args[0], st);
            }
            Rvalue::Ref(p) => learned.target = self.target_of(x, p, st),
            Rvalue::Bin(op, a, b) => {
                if let (Some(a), Some(b)) = (self.value(a, st), self.value(b, st)) {
                    match op {
                        BinOp::Add => learned.val = self.added(a, b, st),
                        BinOp::Sub => {
                            if let Val::Int(k) = b {
                                learned.val = self.added(a, Val::Int(-k), st);
                            }
                        }
                        BinOp::Mul => {
                            if st.is_nonneg(a) && st.is_nonneg(b) {
                                let v = self.fresh();
                                st.assume_low(v, 0);
                                learned.val = Some(v);
                            }
                        }
                        BinOp::Lt | BinOp::Le | BinOp::Gt | BinOp::Ge | BinOp::Eq | BinOp::Ne => {
                            let cond = Cond { op: *op, a, b };
                            let mut meaning = Meaning::of(cond);
                            meaning.known = self.decide(cond, st);
                            learned.cond = Some(meaning);
                        }
                        _ => {}
                    }
                }
            }
            Rvalue::Un(UnOp::Not, Operand::Copy(Place::Local(y))) => {
                learned.cond = st.conds.get(y).cloned().map(Meaning::inverted);
            }
            _ => {}
        }
        self.learn_bounds(rv, st, &mut learned);
        if !self.shape.plain[x] {
            learned.val = None;
            learned.cond = None;
        }
        if !self.shape.integer[x] {
            learned.val = None;
        }
        if !self.shape.enum_value[x] {
            learned.variant = None;
        }
        if !self.shape.list[x] {
            learned.len = None;
        }
        learned
    }

    fn added(&mut self, a: Val, b: Val, st: &mut State) -> Option<Val> {
        let ((base_a, offset_a), (base_b, offset_b)) = (st.split(a), st.split(b));
        let offset = offset_a + offset_b;
        let Some(base) = base_a.xor(base_b) else {
            let low = st.low(a)? + st.low(b)?;
            let v = self.fresh();
            st.assume_low(v, low);
            return Some(v);
        };
        Some(st.sum(base, offset).unwrap_or_else(|| {
            self.next += 1;
            st.sums.insert(self.next, (base, offset));
            Val::Num(self.next)
        }))
    }

    fn name_values_read(&mut self, b: &mut [Stmt], st: &mut State) {
        let before_the_branch = st.points_to.clone();
        for s in b {
            let Stmt::Assign(Place::Local(x), rv) = s else {
                continue;
            };
            st.points_to.remove(x);
            if let Rvalue::Ref(p) = rv {
                if let Some(path) = self.target_of(*x, p, st) {
                    st.points_to.insert(*x, path);
                }
            }
            walk_rv(rv, &mut |n| {
                if let Node::Op(o) = n {
                    self.value(o, st);
                }
            });
            if let Rvalue::Builtin(Builtin::ListLen, args, _) = rv {
                self.measured_length(&args[0], st);
            }
        }
        st.points_to = before_the_branch;
    }

    fn target_of(&mut self, reference: LocalId, p: &Place, st: &mut State) -> Option<Path> {
        if !self.shape.path_root[reference] {
            return None;
        }
        self.path(p, st).filter(|path| path.0 != reference)
    }

    fn straight(&mut self, s: &mut Stmt, st: &mut State) {
        self.drop_proven_checks_of(s, st);
        self.learn_from_accesses(s, st);
        let learned = match s {
            Stmt::Assign(Place::Local(x), rv) => Some((*x, self.learn_from_result(*x, rv, st))),
            _ => None,
        };
        self.forget_effects(s, st);
        if let Some((x, learned)) = learned {
            learned.store(x, st);
        }
        st.limit_size();
    }

    fn block(
        &mut self,
        b: Vec<Stmt>,
        mut state: Option<State>,
        out: &mut Vec<Stmt>,
    ) -> Option<State> {
        for mut s in b {
            let Some(mut st) = state else {
                out.push(s);
                state = None;
                continue;
            };
            self.look_for_panics(&mut s, &mut st);
            state = match &mut s {
                Stmt::If { cond, then, els } => {
                    let tested = match cond {
                        Operand::Copy(Place::Local(x)) => Some(*x),
                        _ => None,
                    };
                    let lazy_and = els.is_empty();
                    let lazy_or = then.is_empty();
                    if lazy_and != lazy_or {
                        self.name_values_read(if lazy_and { then } else { els }, &mut st);
                    }
                    let before = tested.and_then(|x| st.conds.get(&x).cloned());
                    let mut st_then = st.clone();
                    let mut st_els = st;
                    if let Some(meaning) = &before {
                        for c in &meaning.when_true {
                            self.assume_condition(*c, &mut st_then);
                        }
                        for c in &meaning.when_false {
                            self.assume_condition(*c, &mut st_els);
                        }
                    }
                    let known = before.as_ref().and_then(|m| m.known);
                    let mut arm = |b: &mut Vec<Stmt>, st: State, taken: bool| match known {
                        Some(k) if k != taken => None,
                        _ => self.nested(b, st),
                    };
                    let after_then = arm(then, st_then, true);
                    let after_els = arm(els, st_els, false);
                    let combined = tested.filter(|_| lazy_and != lazy_or).and_then(|x| {
                        let arm = if lazy_and { &after_then } else { &after_els };
                        let Some(arm) = arm else {
                            return before.map(|m| (x, m));
                        };
                        let last = arm.conds.get(&x).cloned();
                        Some((x, combine(before, last, lazy_and)))
                    });
                    let mut after = self.join(after_then, after_els);
                    if let (Some(st), Some((x, meaning))) = (&mut after, combined) {
                        st.conds.insert(x, meaning);
                    }
                    after
                }
                Stmt::Loop(body) => {
                    let head = self.loop_head(body, &st);
                    self.nested(body, head.clone());
                    Some(head)
                }
                Stmt::Switch {
                    scrut,
                    cases,
                    default,
                } => {
                    let subject = match scrut {
                        Place::Local(x) if self.shape.enum_value[*x] => Some(*x),
                        _ => None,
                    };
                    let known = subject.and_then(|x| st.variants.get(&x).copied());
                    if let Some(tag) = known {
                        let before = count(std::slice::from_ref(&s));
                        let arm = taken_arm(s, tag);
                        self.folded_stmts += before - count(&arm);
                        state = self.block(arm, Some(st), out);
                        continue;
                    }
                    let covered = self.default_is_unreachable(scrut, cases.len());
                    let mut after = None;
                    for (tag, arm) in cases.iter_mut() {
                        let mut st = st.clone();
                        if let Some(x) = subject {
                            st.variants.insert(x, *tag);
                        }
                        let end = self.nested(arm, st);
                        after = self.join(after, end);
                    }
                    if covered {
                        after
                    } else {
                        let end = self.nested(default, st);
                        self.join(after, end)
                    }
                }
                s => {
                    self.straight(s, &mut st);
                    (!diverges(s, self.never)).then_some(st)
                }
            };
            out.push(s);
        }
        state
    }

    fn nested(&mut self, b: &mut Vec<Stmt>, st: State) -> Option<State> {
        let mut out = Vec::with_capacity(b.len());
        let end = self.block(std::mem::take(b), Some(st), &mut out);
        *b = out;
        end
    }
}

#[derive(Default)]
struct Learned {
    val: Option<Val>,
    cond: Option<Meaning>,
    len: Option<Val>,
    variant: Option<u32>,
    target: Option<Path>,
}

impl Learned {
    fn store(self, x: LocalId, st: &mut State) {
        if let Some(v) = self.val {
            st.vals.insert(x, v);
        }
        if let Some(c) = self.cond {
            st.conds.insert(x, c);
        }
        if let Some(v) = self.len {
            st.lens.insert(x, v);
        }
        if let Some(tag) = self.variant {
            st.variants.insert(x, tag);
        }
        if let Some(path) = self.target {
            st.points_to.insert(x, path);
        }
    }
}

fn combine(first: Option<Meaning>, second: Option<Meaning>, lazy_and: bool) -> Meaning {
    let (first, second) = (first.unwrap_or_default(), second.unwrap_or_default());
    let mut both = Meaning {
        known: match (first.known, second.known) {
            (Some(k), _) | (_, Some(k)) if k != lazy_and => Some(k),
            (Some(_), Some(k)) => Some(k),
            _ => None,
        },
        ..Meaning::default()
    };
    if lazy_and {
        both.when_true = [first.when_true, second.when_true].concat();
        both.when_true.truncate(CONDITION_LIMIT);
    } else {
        both.when_false = [first.when_false, second.when_false].concat();
        both.when_false.truncate(CONDITION_LIMIT);
    }
    both
}

fn same_entries<K: Clone + Ord, T: Clone + PartialEq>(
    a: &BTreeMap<K, T>,
    b: &BTreeMap<K, T>,
) -> BTreeMap<K, T> {
    a.iter()
        .filter(|(x, v)| b.get(x) == Some(v))
        .map(|(x, v)| (x.clone(), v.clone()))
        .collect()
}

fn negated(c: Cond) -> Cond {
    let op = match c.op {
        BinOp::Lt => BinOp::Ge,
        BinOp::Ge => BinOp::Lt,
        BinOp::Gt => BinOp::Le,
        BinOp::Le => BinOp::Gt,
        BinOp::Eq => BinOp::Ne,
        BinOp::Ne => BinOp::Eq,
        op => op,
    };
    Cond { op, ..c }
}

fn lowers(x: LocalId, rv: &Rvalue) -> bool {
    match rv {
        Rvalue::Use(Operand::Copy(Place::Local(y))) => *y == x,
        Rvalue::Bin(
            BinOp::Sub,
            Operand::Copy(Place::Local(y)),
            Operand::Const(Const::Int(k, _)),
        ) => *y == x && *k >= 0,
        _ => false,
    }
}

fn stays_at_least(low: i128, rv: &Rvalue, lows: &BTreeMap<LocalId, i128>) -> bool {
    let low_of = |o: &Operand| match o {
        Operand::Const(Const::Int(k, _)) => Some(*k),
        Operand::Copy(Place::Local(x)) => lows.get(x).copied(),
        _ => None,
    };
    let result = match rv {
        Rvalue::Use(o) => low_of(o),
        Rvalue::Bin(BinOp::Add, a, b) => low_of(a).zip(low_of(b)).map(|(a, b)| a + b),
        Rvalue::Bin(BinOp::Mul, a, b) => low_of(a)
            .zip(low_of(b))
            .filter(|(a, b)| *a >= 0 && *b >= 0)
            .map(|_| 0),
        _ => None,
    };
    result >= Some(low)
}

fn each_projection(p: &mut Place, f: &mut dyn FnMut(&mut Place)) {
    match p {
        Place::Local(_) => {}
        Place::Deref(q)
        | Place::Field(q, _)
        | Place::VariantField(q, ..)
        | Place::Index(q, _)
        | Place::IndexU(q, _) => each_projection(q, f),
    }
    f(p);
}

fn walk_accesses(s: &mut Stmt, f: &mut dyn FnMut(Node)) {
    match s {
        Stmt::Assign(d, rv) => {
            if !matches!(d, Place::Local(_)) && changes_only_its_target(rv) {
                walk_place(d, f);
            }
            walk_rv(rv, f);
        }
        Stmt::Eval(rv) => walk_rv(rv, f),
        _ => {}
    }
}

fn taken_arm(s: Stmt, tag: u32) -> Vec<Stmt> {
    let Stmt::Switch { cases, default, .. } = s else {
        return vec![s];
    };
    cases
        .into_iter()
        .find(|c| c.0 == tag)
        .map_or(default, |c| c.1)
}

fn walk_head(s: &mut Stmt, f: &mut dyn FnMut(Node)) {
    match s {
        Stmt::Assign(d, rv) => {
            if !matches!(d, Place::Local(_)) {
                walk_place(d, f);
            }
            walk_rv(rv, f);
        }
        Stmt::Eval(rv) => walk_rv(rv, f),
        _ => {}
    }
}

pub(crate) fn run(f: &mut Func, types: &[TypeDef], never: &[bool], st: &mut Stats) -> bool {
    let shape = Shape::new(f, types);
    let mut pass = Pass::new(shape, never);
    let mut body = std::mem::take(&mut f.body);
    pass.nested(&mut body, State::default());
    f.body = body;
    st.branch_stmts += pass.folded_stmts;
    st.index_unchecked += pass.unchecked;
    pass.folded_stmts + pass.unchecked > 0
}
