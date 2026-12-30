use crate::*;
use std::collections::{BTreeMap, BTreeSet, HashMap};

const FULL: u8 = 1;
const EMPTY: u8 = 2;
const MOVED: u8 = 4;
const GONE: u8 = 8;
const UNSET: u8 = 16;

const DEEPEST: usize = 8;
const TASK_FRAME: LocalId = LocalId::MAX;

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
enum Step {
    Deref,
    Field(usize),
    Payload(usize, usize),
    Slot,
    Heap,
}

type Path = Vec<Step>;

#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
struct Loan {
    root: LocalId,
    path: Path,
}

#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
struct Held {
    loan: Loan,
    inner: bool,
}

type Loans = BTreeSet<Held>;

#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
struct Lent {
    param: usize,
    through: bool,
    path: Path,
    inner: bool,
}

type Lends = Option<BTreeSet<Lent>>;

#[derive(Clone, Default, PartialEq)]
struct State {
    held: BTreeMap<LocalId, Vec<(Path, u8)>>,
    loans: BTreeMap<LocalId, Loans>,
    dangling: BTreeMap<LocalId, String>,
}

#[derive(Default)]
struct Exits {
    breaks: Option<State>,
    continues: Option<State>,
}

struct Check<'a> {
    p: &'a Program,
    f: &'a Func,
    borrows: &'a [bool],
    lends: &'a [Lends],
    resumed: &'a BTreeSet<FuncId>,
    in_task_frame: bool,
    homes: HashMap<*const Stmt, Vec<LocalId>>,
    open: Vec<*const Stmt>,
    at: &'a str,
    loud: bool,
    exits: Vec<(usize, Exits)>,
    settled: HashMap<*const Stmt, (State, Option<State>)>,
    lent: BTreeSet<Lent>,
    wrong: BTreeSet<String>,
}

pub fn check(p: &Program) -> Result<(), Vec<String>> {
    let borrows = types_with_borrows(p);
    let mut lends: Vec<Lends> = vec![None; p.funcs.len()];
    let resumed = task_bodies(p);
    let mut wrong = vec![];
    for id in callees_first(p) {
        let f = &p.funcs[id];
        let mut homes = Homes::default();
        homes.block(&f.body);
        for l in f.params.iter().chain(&f.captures) {
            homes.at.remove(l);
        }
        let mut c = Check {
            p,
            f,
            borrows: &borrows,
            lends: &lends,
            resumed: &resumed,
            in_task_frame: resumed.contains(&id),
            homes: homes.by_block(),
            open: vec![],
            at: "",
            loud: false,
            exits: vec![],
            settled: HashMap::new(),
            lent: BTreeSet::new(),
            wrong: BTreeSet::new(),
        };
        c.function();
        wrong.extend(c.wrong);
        lends[id] = Some(c.lent);
    }
    match wrong.is_empty() {
        true => Ok(()),
        false => Err(wrong),
    }
}

fn task_bodies(p: &Program) -> BTreeSet<FuncId> {
    let mut out = BTreeSet::new();
    for f in &p.funcs {
        let mut made = vec![];
        let mut starts_a_task = false;
        each_value(&f.body, &mut |rv| match rv {
            Rvalue::CloNew(id, _) => made.push(*id),
            Rvalue::Builtin(Builtin::TaskSpawn, ..) => starts_a_task = true,
            _ => {}
        });
        if starts_a_task {
            out.extend(made);
        }
    }
    out
}

fn callees_first(p: &Program) -> Vec<FuncId> {
    let mut seen = vec![false; p.funcs.len()];
    let mut out = vec![];
    for start in 0..p.funcs.len() {
        let mut stack = vec![(start, false)];
        while let Some((id, done)) = stack.pop() {
            if done {
                out.push(id);
                continue;
            }
            if std::mem::replace(&mut seen[id], true) || p.funcs[id].extern_c.is_some() {
                continue;
            }
            stack.push((id, true));
            each_value(&p.funcs[id].body, &mut |rv| {
                if let Rvalue::Call(callee, _) = rv {
                    if !seen[*callee] {
                        stack.push((*callee, false));
                    }
                }
            });
        }
    }
    out
}

fn each_value(body: &[Stmt], f: &mut dyn FnMut(&Rvalue)) {
    for s in body {
        if let Stmt::Assign(_, rv) | Stmt::Eval(rv) = s {
            f(rv);
        }
        nested(s).into_iter().for_each(|b| each_value(b, f));
    }
}

fn nested(s: &Stmt) -> Vec<&[Stmt]> {
    match s {
        Stmt::If { then, els, .. } => vec![then, els],
        Stmt::Loop(b) | Stmt::Contract(_, b) => vec![b],
        Stmt::Switch { cases, default, .. } => {
            let mut out: Vec<&[Stmt]> = cases.iter().map(|(_, b)| &b[..]).collect();
            out.push(default);
            out
        }
        _ => vec![],
    }
}

#[derive(Default)]
struct Homes {
    open: Vec<*const Stmt>,
    at: HashMap<LocalId, Vec<*const Stmt>>,
}

impl Homes {
    fn block(&mut self, body: &[Stmt]) {
        self.open.push(body.as_ptr());
        for s in body {
            match s {
                Stmt::Assign(to, rv) => {
                    self.place(to);
                    self.value(rv);
                }
                Stmt::Eval(rv) => self.value(rv),
                Stmt::Drop(p) | Stmt::Switch { scrut: p, .. } => self.place(p),
                Stmt::If { cond: o, .. } | Stmt::Return(Some(o)) => self.operand(o),
                _ => {}
            }
            nested(s).into_iter().for_each(|b| self.block(b));
        }
        self.open.pop();
    }

    fn place(&mut self, p: &Place) {
        match p {
            Place::Local(l) => {
                let open = &self.open;
                self.at
                    .entry(*l)
                    .and_modify(|at| {
                        let same = at.iter().zip(open).take_while(|(a, b)| a == b).count();
                        at.truncate(same);
                    })
                    .or_insert_with(|| open.clone());
            }
            Place::Deref(b) | Place::Field(b, _) | Place::VariantField(b, ..) => self.place(b),
            Place::Index(b, i) | Place::IndexU(b, i) => {
                self.place(b);
                self.operand(i);
            }
        }
    }

    fn operand(&mut self, o: &Operand) {
        if let Operand::Copy(p) = o {
            self.place(p);
        }
    }

    fn value(&mut self, rv: &Rvalue) {
        match rv {
            Rvalue::Use(o) | Rvalue::Un(_, o) | Rvalue::Cast(o, _) | Rvalue::CloView(o) => {
                self.operand(o)
            }
            Rvalue::Ref(p) | Rvalue::Clone(p) | Rvalue::Tag(p) => self.place(p),
            Rvalue::Bin(_, a, b) => {
                self.operand(a);
                self.operand(b);
            }
            Rvalue::CallFn(o, args) | Rvalue::CallCFn(o, args) => {
                self.operand(o);
                args.iter().for_each(|a| self.operand(a));
            }
            Rvalue::Call(_, args)
            | Rvalue::Builtin(_, args, _)
            | Rvalue::Struct(_, args)
            | Rvalue::Variant(_, _, args)
            | Rvalue::List(_, args)
            | Rvalue::Closure(_, args)
            | Rvalue::CloNew(_, args)
            | Rvalue::Array(_, args) => args.iter().for_each(|a| self.operand(a)),
            Rvalue::Dict(_, _, pairs) => {
                for (k, v) in pairs {
                    self.operand(k);
                    self.operand(v);
                }
            }
            Rvalue::Format(parts) => {
                for part in parts {
                    match part {
                        FmtPart::Lit(_) => {}
                        FmtPart::Val(o, _) | FmtPart::Spec(o, ..) => self.operand(o),
                        FmtPart::SpecDyn(o, _, _, w, p) => {
                            self.operand(o);
                            [w, p].into_iter().flatten().for_each(|o| self.operand(o));
                        }
                    }
                }
            }
            Rvalue::CFnPtr(_) | Rvalue::Zero(_) => {}
        }
    }

    fn by_block(self) -> HashMap<*const Stmt, Vec<LocalId>> {
        let mut out: HashMap<_, Vec<LocalId>> = HashMap::new();
        for (l, at) in self.at {
            if at.len() > 1 {
                out.entry(at[at.len() - 1]).or_default().push(l);
            }
        }
        out
    }
}

fn types_with_borrows(p: &Program) -> Vec<bool> {
    let mut known = vec![false; p.types.len()];
    loop {
        let next: Vec<bool> = p
            .types
            .iter()
            .map(|d| match &d.kind {
                TypeDefKind::Struct { fields, .. } => {
                    fields.iter().any(|(_, t)| holds_borrow(&known, t))
                }
                TypeDefKind::Enum { variants } => variants
                    .iter()
                    .flat_map(|v| &v.1)
                    .any(|t| holds_borrow(&known, t)),
            })
            .collect();
        if next == known {
            return known;
        }
        known = next;
    }
}

fn holds_borrow(types: &[bool], t: &Ty) -> bool {
    match t {
        Ty::Ref(_) | Ty::Fn(..) => true,
        Ty::List(t) | Ty::Array(t, _) | Ty::Rc(t, _) | Ty::Weak(t) => holds_borrow(types, t),
        Ty::Dict(k, v) => holds_borrow(types, k) || holds_borrow(types, v),
        Ty::Adt(i) => types[*i],
        _ => false,
    }
}

fn starts_with(path: &[Step], start: &[Step]) -> bool {
    path.len() >= start.len() && path[..start.len()] == *start
}

fn overlap(a: &Loan, b: &Loan) -> bool {
    a.root == b.root
        && a.root != TASK_FRAME
        && (starts_with(&a.path, &b.path) || starts_with(&b.path, &a.path))
}

fn join(into: &mut Option<State>, other: State) {
    let Some(a) = into else {
        *into = Some(other);
        return;
    };
    let locals: BTreeSet<LocalId> = a.held.keys().chain(other.held.keys()).copied().collect();
    for l in locals {
        if a.held.get(&l) == other.held.get(&l) {
            continue;
        }
        let paths: BTreeSet<Path> = [&*a, &other]
            .iter()
            .filter_map(|s| s.held.get(&l))
            .flatten()
            .map(|(p, _)| p.clone())
            .collect();
        let bits = |p: Path| {
            let bits = a.look(l, &p) | other.look(l, &p);
            (p, bits)
        };
        let both = paths.into_iter().map(bits).collect();
        a.held.insert(l, both);
    }
    for (l, more) in other.loans {
        a.loans.entry(l).or_default().extend(more);
    }
    for (l, why) in other.dangling {
        a.dangling.entry(l).or_insert(why);
    }
}

impl State {
    fn look(&self, root: LocalId, path: &[Step]) -> u8 {
        if root == TASK_FRAME {
            return 0;
        }
        let known = self.held.get(&root).map_or(&[][..], |v| v);
        known
            .iter()
            .filter(|(p, _)| starts_with(path, p))
            .max_by_key(|(p, _)| p.len())
            .map_or(UNSET, |(_, bits)| *bits)
    }

    fn inside(&self, root: LocalId, path: &[Step]) -> u8 {
        let known = self.held.get(&root).map_or(&[][..], |v| v);
        known
            .iter()
            .filter(|(p, _)| starts_with(p, path))
            .fold(self.look(root, path), |bits, (_, b)| bits | b)
    }

    fn set(&mut self, root: LocalId, path: Path, bits: u8) {
        if root == TASK_FRAME {
            return;
        }
        let known = self.held.entry(root).or_default();
        known.retain(|(p, _)| !starts_with(p, &path));
        known.push((path, bits));
        known.sort();
    }

    fn may_be(&mut self, root: LocalId, path: Path, bits: u8) {
        if root == TASK_FRAME {
            return;
        }
        let old = self.look(root, &path);
        let known = self.held.entry(root).or_default();
        known.retain(|(p, _)| *p != path);
        known.push((path, old | bits));
        known.sort();
    }
}

impl<'a> Check<'a> {
    fn function(&mut self) {
        let mut s = State::default();
        for &l in self.f.params.iter().chain(&self.f.captures) {
            s.set(l, vec![], FULL);
            let ty = &self.f.locals[l].ty;
            let held = |path: Path, inner| Held {
                loan: Loan { root: l, path },
                inner,
            };
            if self.keeps_borrow(ty) {
                let known = s.loans.entry(l).or_default();
                known.insert(held(vec![Step::Deref], false));
                if matches!(ty, Ty::Ref(t) if self.keeps_borrow(t)) {
                    known.insert(held(vec![Step::Deref, Step::Deref], true));
                }
            }
        }
        let is_async = matches!(
            self.f.body.first(),
            Some(Stmt::Eval(Rvalue::Builtin(Builtin::AsyncFn, ..)))
        );
        self.loud = true;
        if self.tied_to_scope(&self.f.ret) {
            self.say("handle của `thread.scope`/`task.group` thoát ra khỏi hàm".into());
        }
        if is_async {
            for &l in &self.f.params {
                if self.keeps_borrow(&self.f.locals[l].ty) {
                    self.say(format!(
                        "task giữ tham chiếu `{}` của nơi gọi",
                        self.name(l)
                    ));
                }
            }
        }
        let end = self.block(&self.f.body, s);
        if let Some(mut s) = end {
            self.leave(&mut s, None);
        }
    }

    fn name(&self, l: LocalId) -> String {
        if l == TASK_FRAME {
            return "khung task".into();
        }
        format!("{}#{l}", self.f.locals[l].name)
    }

    fn say(&mut self, what: String) {
        if self.loud {
            let at = match self.at.is_empty() {
                true => String::new(),
                false => format!(" ({})", self.at),
            };
            self.wrong
                .insert(format!("hàm `{}`{at}: {what}", self.f.name));
        }
    }

    fn keeps_borrow(&self, t: &Ty) -> bool {
        holds_borrow(self.borrows, t)
    }

    fn is_c_struct(&self, t: &Ty) -> bool {
        matches!(t, Ty::Adt(i) if self.p.types[*i].c_name.is_some())
    }

    fn contains(&self, t: &Ty, found: &dyn Fn(&Ty) -> bool, seen: &mut Vec<TypeId>) -> bool {
        if found(t) {
            return true;
        }
        match t {
            Ty::List(t) | Ty::Array(t, _) | Ty::Rc(t, _) | Ty::Weak(t) | Ty::Sender(t) => {
                self.contains(t, found, seen)
            }
            Ty::Receiver(t) => self.contains(t, found, seen),
            Ty::Dict(k, v) => self.contains(k, found, seen) || self.contains(v, found, seen),
            Ty::Adt(i) if !seen.contains(i) => {
                seen.push(*i);
                let parts: Vec<&Ty> = match &self.p.types[*i].kind {
                    TypeDefKind::Struct { fields, .. } => fields.iter().map(|(_, t)| t).collect(),
                    TypeDefKind::Enum { variants } => variants.iter().flat_map(|v| &v.1).collect(),
                };
                parts.into_iter().any(|t| self.contains(t, found, seen))
            }
            _ => false,
        }
    }

    fn tied_to_scope(&self, t: &Ty) -> bool {
        self.contains(
            t,
            &|t| matches!(t, Ty::Scope | Ty::JoinHandle(_)),
            &mut vec![],
        )
    }

    fn one_thread_only(&self, t: &Ty) -> bool {
        let shared = |t: &Ty| matches!(t, Ty::Rc(_, false) | Ty::Ptr(_) | Ty::Scope);
        self.contains(t, &shared, &mut vec![])
    }

    fn type_at(&self, l: &Loan) -> Option<&'a Ty> {
        let mut t = &self.f.locals.get(l.root)?.ty;
        for step in &l.path {
            t = match (step, t) {
                (Step::Deref, Ty::Ref(t)) => t,
                (Step::Slot, Ty::Array(t, _)) | (Step::Heap, Ty::List(t)) => t,
                (Step::Field(i), Ty::Adt(a)) => match &self.p.types[*a].kind {
                    TypeDefKind::Struct { fields, .. } => &fields.get(*i)?.1,
                    _ => return None,
                },
                (Step::Payload(v, i), Ty::Adt(a)) => match &self.p.types[*a].kind {
                    TypeDefKind::Enum { variants } => variants.get(*v)?.1.get(*i)?,
                    _ => return None,
                },
                _ => return None,
            };
        }
        Some(t)
    }

    fn sent(&mut self, s: &State, o: &Operand) {
        if self.operand_ty(o).is_some_and(|t| self.one_thread_only(t)) {
            self.say("giá trị chỉ dùng trong một thread bị gửi sang thread khác".into());
        }
        for h in self.loans_of(s, o) {
            if self
                .type_at(&h.loan)
                .is_some_and(|t| self.one_thread_only(t))
            {
                let what = self.shown(&h.loan);
                self.say(format!(
                    "`{what}` chỉ dùng trong một thread, bị thread khác mượn"
                ));
            }
        }
    }

    fn owns(&self, t: &Ty) -> bool {
        !t.is_copy() && !self.is_c_struct(t)
    }

    fn ty(&self, p: &Place) -> Option<&'a Ty> {
        Some(match p {
            Place::Local(l) => &self.f.locals.get(*l)?.ty,
            Place::Deref(b) => match self.ty(b)? {
                Ty::Ref(t) | Ty::Ptr(t) => t,
                _ => return None,
            },
            Place::Field(b, i) => match self.ty(b)? {
                Ty::Adt(a) => match &self.p.types[*a].kind {
                    TypeDefKind::Struct { fields, .. } => &fields.get(*i)?.1,
                    _ => return None,
                },
                _ => return None,
            },
            Place::VariantField(b, v, i) => match self.ty(b)? {
                Ty::Adt(a) => match &self.p.types[*a].kind {
                    TypeDefKind::Enum { variants } => variants.get(*v)?.1.get(*i)?,
                    _ => return None,
                },
                _ => return None,
            },
            Place::Index(b, _) | Place::IndexU(b, _) => match self.ty(b)? {
                Ty::List(t) | Ty::Array(t, _) => t,
                _ => return None,
            },
        })
    }

    fn is_task_frame(&self, l: LocalId) -> bool {
        self.in_task_frame && self.f.captures.contains(&l)
    }

    fn place_holds(&self, p: &Place) -> bool {
        self.ty(p).is_some_and(|t| self.keeps_borrow(t))
    }

    fn operand_ty(&self, o: &Operand) -> Option<&'a Ty> {
        match o {
            Operand::Copy(p) => self.ty(p),
            Operand::Const(_) => None,
        }
    }

    fn operand_holds(&self, o: &Operand) -> bool {
        matches!(o, Operand::Copy(p) if self.place_holds(p))
    }

    fn held_in(&self, s: &State, p: &Place) -> Loans {
        let known = s.loans.get(&root(p));
        if !self.place_holds(p) || self.is_task_frame(root(p)) {
            return Loans::new();
        }
        let known = known.into_iter().flatten();
        match through_borrow(p) {
            false => known.cloned().collect(),
            true => known
                .filter(|h| h.inner)
                .flat_map(|h| {
                    [false, true].map(|inner| Held {
                        loan: h.loan.clone(),
                        inner,
                    })
                })
                .collect(),
        }
    }

    fn uses_index(&mut self, s: &mut State, p: &Place) {
        match p {
            Place::Local(_) => {}
            Place::Deref(b) | Place::Field(b, _) | Place::VariantField(b, ..) => {
                self.uses_index(s, b)
            }
            Place::Index(b, i) | Place::IndexU(b, i) => {
                self.uses_index(s, b);
                self.read(s, i);
            }
        }
    }

    fn places(&mut self, s: &State, p: &Place) -> Vec<Loan> {
        let step = |mut at: Vec<Loan>, step: Step| {
            for l in &mut at {
                if l.path.len() < DEEPEST {
                    l.path.push(step);
                }
            }
            at
        };
        match p {
            Place::Local(l) => vec![Loan {
                root: match self.is_task_frame(*l) {
                    true => TASK_FRAME,
                    false => *l,
                },
                path: vec![],
            }],
            Place::Deref(b) => {
                let base = self.places(s, b);
                let holder = root(b);
                if let Some(why) = s.dangling.get(&holder).cloned() {
                    self.say(format!(
                        "dùng tham chiếu `{}` sau khi {why}",
                        self.name(holder)
                    ));
                }
                let known: Vec<Loan> = self
                    .held_in(s, b)
                    .into_iter()
                    .filter(|h| !h.inner)
                    .map(|h| h.loan)
                    .collect();
                match known.is_empty() {
                    true => step(base, Step::Deref),
                    false => known,
                }
            }
            Place::Field(b, i) => step(self.places(s, b), Step::Field(*i)),
            Place::VariantField(b, v, i) => step(self.places(s, b), Step::Payload(*v, *i)),
            Place::Index(b, _) | Place::IndexU(b, _) => {
                let inline = matches!(self.ty(b), Some(Ty::Array(..)));
                let kind = if inline { Step::Slot } else { Step::Heap };
                step(self.places(s, b), kind)
            }
        }
    }

    fn shown(&self, l: &Loan) -> String {
        let mut out = self.name(l.root);
        for step in &l.path {
            match step {
                Step::Deref => out.push_str(".*"),
                Step::Field(i) => out.push_str(&format!(".{i}")),
                Step::Payload(v, i) => out.push_str(&format!(".v{v}.{i}")),
                Step::Slot | Step::Heap => out.push_str("[..]"),
            }
        }
        out
    }

    fn readable(&mut self, s: &mut State, p: &Place) {
        self.uses_index(s, p);
        for at in self.places(s, p) {
            let bits = s.inside(at.root, &at.path);
            let what = match bits {
                b if b & GONE != 0 => "đã giải phóng hoặc đã chuyển đi",
                b if b & MOVED != 0 => "đã chuyển đi",
                b if b & UNSET != 0 => "chưa có giá trị",
                _ => continue,
            };
            self.say(format!("đọc `{}` {what}", self.shown(&at)));
        }
        let holder = root(p);
        if let Some(why) = s.dangling.get(&holder).cloned() {
            self.say(format!(
                "dùng tham chiếu `{}` sau khi {why}",
                self.name(holder)
            ));
        }
    }

    fn read(&mut self, s: &mut State, o: &Operand) {
        if let Operand::Copy(p) = o {
            self.readable(s, p);
        }
    }

    fn take(&mut self, s: &mut State, o: &Operand) {
        self.read(s, o);
        let Operand::Copy(p) = o else { return };
        if self.ty(p).is_none_or(|t| !self.owns(t)) {
            return;
        }
        for at in self.places(s, p) {
            self.not_read_only(&at, "chuyển đi");
            self.ends(s, &at, &format!("`{}` bị chuyển đi", self.shown(&at)));
            s.set(at.root, at.path, GONE);
        }
    }

    fn ends(&self, s: &mut State, at: &Loan, why: &str) {
        if at.root == TASK_FRAME {
            return;
        }
        let dead: Vec<LocalId> = s
            .loans
            .iter()
            .filter(|(_, loans)| loans.iter().any(|h| cut_off(&h.loan, at)))
            .map(|(l, _)| *l)
            .collect();
        for l in dead {
            s.dangling.entry(l).or_insert_with(|| why.to_string());
        }
    }

    fn not_read_only(&mut self, at: &Loan, what: &str) {
        let fixed = self.f.read_only.contains(&at.root) || self.f.captures.contains(&at.root);
        if fixed && at.path.first() == Some(&Step::Deref) {
            self.say(format!(
                "{what} `{}` qua tham chiếu chỉ đọc",
                self.shown(at)
            ));
        }
    }

    fn loans_of(&self, s: &State, o: &Operand) -> Loans {
        match o {
            Operand::Copy(p) => self.held_in(s, p),
            Operand::Const(_) => Loans::new(),
        }
    }

    fn borrowed_by(&self, s: &State, args: &[Operand]) -> Loans {
        args.iter().flat_map(|a| self.loans_of(s, a)).collect()
    }

    fn changes(&mut self, s: &mut State, args: &[Operand], changed: &[usize]) {
        for &i in changed {
            let Some(Operand::Copy(p)) = args.get(i) else {
                continue;
            };
            let Some(Ty::Ref(target)) = self.ty(p) else {
                continue;
            };
            for at in self.held_in(s, p).into_iter().filter(|h| !h.inner) {
                let at = at.loan;
                self.not_read_only(&at, "sửa");
                for (j, other) in args.iter().enumerate() {
                    if j != i
                        && self
                            .loans_of(s, other)
                            .iter()
                            .any(|h| overlap(&h.loan, &at))
                    {
                        self.say(format!(
                            "sửa `{}` trong khi một đối số khác còn giữ nó",
                            self.shown(&at)
                        ));
                    }
                }
                self.ends(s, &at, &format!("`{}` bị sửa", self.shown(&at)));
                if self.keeps_borrow(target) {
                    let stored = self.borrowed_by(s, args);
                    s.loans.entry(at.root).or_default().extend(stored);
                }
            }
        }
    }

    fn escapes(&mut self, s: &State, o: &Operand, to: &str) {
        for h in self.loans_of(s, o) {
            if h.loan.path.first() != Some(&Step::Deref) && h.loan.root != TASK_FRAME {
                self.say(format!(
                    "tham chiếu tới `{}` thoát ra {to}",
                    self.shown(&h.loan)
                ));
            }
        }
    }

    fn value(&mut self, s: &mut State, rv: &Rvalue) -> Loans {
        match rv {
            Rvalue::Use(o) | Rvalue::Cast(o, _) | Rvalue::Un(_, o) => {
                let loans = self.loans_of(s, o);
                self.take(s, o);
                loans
            }
            Rvalue::Bin(_, a, b) => {
                self.read(s, a);
                self.read(s, b);
                BTreeSet::new()
            }
            Rvalue::Ref(p) => {
                self.uses_index(s, p);
                let at = self.places(s, p);
                for l in &at {
                    if s.inside(l.root, &l.path) & (GONE | MOVED) != 0 {
                        self.say(format!(
                            "mượn `{}` đã giải phóng hoặc đã chuyển đi",
                            self.shown(l)
                        ));
                    }
                }
                let slots = at.into_iter().map(|loan| Held { loan, inner: false });
                let within = self.held_in(s, p).into_iter().map(|h| Held {
                    loan: h.loan,
                    inner: true,
                });
                slots.chain(within).collect()
            }
            Rvalue::Clone(p) => {
                self.readable(s, p);
                self.held_in(s, p)
            }
            Rvalue::Tag(p) => {
                self.readable(s, p);
                Loans::new()
            }
            Rvalue::Struct(_, args)
            | Rvalue::Variant(_, _, args)
            | Rvalue::List(_, args)
            | Rvalue::Array(_, args) => {
                let loans = self.borrowed_by(s, args);
                args.iter().for_each(|a| self.take(s, a));
                loans
            }
            Rvalue::Dict(_, _, pairs) => {
                for (k, v) in pairs {
                    self.take(s, k);
                    self.take(s, v);
                }
                BTreeSet::new()
            }
            Rvalue::Closure(_, args) => {
                args.iter().for_each(|a| self.read(s, a));
                self.borrowed_by(s, args)
            }
            Rvalue::CloNew(id, args) => {
                let kept = !self.resumed.contains(id);
                for a in args {
                    if kept && self.operand_holds(a) {
                        self.say("closure lưu lại giữ tham chiếu".into());
                    }
                    if kept && self.operand_ty(a).is_some_and(|t| self.tied_to_scope(t)) {
                        self.say(
                            "closure lưu lại giữ handle của `thread.scope`/`task.group`".into(),
                        );
                    }
                    self.take(s, a);
                }
                BTreeSet::new()
            }
            Rvalue::CloView(o) => {
                self.read(s, o);
                match o {
                    Operand::Copy(p) => self
                        .places(s, p)
                        .into_iter()
                        .map(|mut loan| {
                            loan.path.push(Step::Heap);
                            Held { loan, inner: false }
                        })
                        .collect(),
                    Operand::Const(_) => BTreeSet::new(),
                }
            }
            Rvalue::CFnPtr(_) | Rvalue::Zero(_) => BTreeSet::new(),
            Rvalue::CallCFn(f, args) => {
                self.read(s, f);
                args.iter().for_each(|a| self.read(s, a));
                BTreeSet::new()
            }
            Rvalue::CallFn(f, args) => {
                self.read(s, f);
                args.iter().for_each(|a| self.read(s, a));
                self.borrowed_by(s, args)
            }
            Rvalue::Format(parts) => {
                for part in parts {
                    match part {
                        FmtPart::Lit(_) => {}
                        FmtPart::Val(o, _) | FmtPart::Spec(o, ..) => self.read(s, o),
                        FmtPart::SpecDyn(o, _, _, w, p) => {
                            self.read(s, o);
                            [w, p].into_iter().flatten().for_each(|o| self.read(s, o));
                        }
                    }
                }
                BTreeSet::new()
            }
            Rvalue::Call(id, args) => self.call(s, *id, args),
            Rvalue::Builtin(b, args, ret) => self.builtin(s, *b, args, ret),
        }
    }

    fn call(&mut self, s: &mut State, id: FuncId, args: &[Operand]) -> Loans {
        let callee = &self.p.funcs[id];
        let loans = match (&self.lends[id], self.keeps_borrow(&callee.ret)) {
            (_, false) => Loans::new(),
            (None, true) => inner(self.borrowed_by(s, args)),
            (Some(lent), true) => self.lent_by(s, lent, args),
        };
        let keeps = |i: usize| {
            callee
                .params
                .get(i)
                .is_none_or(|l| callee.read_only.contains(l))
        };
        for (i, a) in args.iter().enumerate() {
            match keeps(i) || callee.c_abi {
                true => self.read(s, a),
                false => self.take(s, a),
            }
        }
        let changed: Vec<usize> = (0..args.len()).filter(|i| !keeps(*i)).collect();
        self.changes(s, args, &changed);
        for a in args {
            self.still_good(s, a);
        }
        loans
    }

    fn lent_by(&self, s: &State, lent: &BTreeSet<Lent>, args: &[Operand]) -> Loans {
        let mut out = Loans::new();
        for from in lent {
            let Some(arg) = args.get(from.param) else {
                continue;
            };
            for mut h in self.loans_of(s, arg) {
                if h.inner != from.through {
                    continue;
                }
                h.loan.path.extend(&from.path);
                h.loan.path.truncate(DEEPEST);
                h.inner = from.inner;
                out.insert(h);
            }
        }
        out
    }

    fn lend(&mut self, s: &State, o: &Operand) {
        for h in self.loans_of(s, o) {
            let param = self.f.params.iter().position(|l| *l == h.loan.root);
            let (Some(param), Some(Step::Deref)) = (param, h.loan.path.first()) else {
                continue;
            };
            let nested =
                matches!(&self.f.locals[h.loan.root].ty, Ty::Ref(t) if self.keeps_borrow(t));
            let through = nested && h.loan.path.get(1) == Some(&Step::Deref);
            self.lent.insert(Lent {
                param,
                through,
                path: h.loan.path[1 + through as usize..].to_vec(),
                inner: h.inner,
            });
        }
    }

    fn still_good(&mut self, s: &State, o: &Operand) {
        let Operand::Copy(p) = o else { return };
        if self.place_holds(p) {
            if let Some(why) = s.dangling.get(&root(p)).cloned() {
                let holder = self.name(root(p));
                self.say(format!("dùng tham chiếu `{holder}` sau khi {why}"));
            }
        }
    }

    fn builtin(&mut self, s: &mut State, b: Builtin, args: &[Operand], ret: &Ty) -> Loans {
        use Builtin::*;
        let taken: &[usize] = match b {
            ListPush | ChannelSend | RcSet | RcReplace | GroupSpawn => &[1],
            ListInsert => &[2],
            DictInsert => &[1, 2],
            RcNew | Await | JobStart | TaskSpawn => &[0],
            _ => &[],
        };
        let loans = self.borrowed_by(s, args);
        let spawned =
            |a: &Operand| matches!(a, Operand::Copy(p) if matches!(self.ty(p), Some(Ty::Clo(..))));
        let taken = match b {
            ScopeSpawn if spawned(&args[1]) => &[1],
            _ => taken,
        };
        for (i, a) in args.iter().enumerate() {
            match taken.contains(&i) {
                true => {
                    if b != Await && self.operand_holds(a) {
                        self.say(format!("{b:?} cất một tham chiếu"));
                    }
                    self.take(s, a)
                }
                false => self.read(s, a),
            }
        }
        match b {
            ListPush | ListPop | ListRemove | ListInsert | ListExtend | ListClear | DictInsert
            | DictRemove | DictClear => self.changes(s, args, &[0]),
            ScopeSpawn => {
                self.escapes(s, &args[1], "sang thread khác");
                self.sent(s, &args[1]);
            }
            ChannelSend if !self.in_task_frame => self.sent(s, &args[1]),
            _ => {}
        }
        for a in args {
            self.still_good(s, a);
        }
        match self.keeps_borrow(ret) {
            true => inner(loans),
            false => BTreeSet::new(),
        }
    }

    fn leave(&mut self, s: &mut State, returned: Option<&Operand>) {
        if let Some(o) = returned {
            self.escapes(s, o, "khỏi hàm");
            self.lend(s, o);
            self.take(s, o);
        }
        for l in s.held.keys().copied().collect::<Vec<_>>() {
            self.freed(s, l);
        }
    }

    fn freed(&mut self, s: &State, l: LocalId) {
        if self.still_owns(s, l, &mut vec![], &self.f.locals[l].ty) {
            self.say(format!("`{}` không được giải phóng", self.name(l)));
        }
    }

    fn still_owns(&self, s: &State, l: LocalId, path: &mut Path, ty: &Ty) -> bool {
        if !self.owns(ty) || matches!(ty, Ty::JoinHandle(_)) || s.look(l, path) & FULL == 0 {
            return false;
        }
        let taken_apart = |at: &[Step]| {
            let known = s.held.get(&l).into_iter().flatten();
            known
                .clone()
                .any(|(p, _)| p.len() > at.len() && starts_with(p, at))
        };
        let Ty::Adt(id) = ty else { return true };
        if !taken_apart(path) {
            return true;
        }
        let parts: Vec<(Step, &Ty)> = match &self.p.types[*id].kind {
            TypeDefKind::Struct { fields, .. } => {
                let types = fields.iter().map(|(_, t)| t);
                types
                    .enumerate()
                    .map(|(i, t)| (Step::Field(i), t))
                    .collect()
            }
            TypeDefKind::Enum { variants } => {
                let mut parts = vec![];
                for (v, (_, fields)) in variants.iter().enumerate() {
                    let steps: Vec<Step> = (0..fields.len()).map(|i| Step::Payload(v, i)).collect();
                    let is_this_one =
                        steps.iter().any(|step| {
                            s.held.get(&l).into_iter().flatten().any(|(p, _)| {
                                starts_with(p, path) && p.get(path.len()) == Some(step)
                            })
                        });
                    if is_this_one {
                        parts.extend(steps.into_iter().zip(fields));
                    }
                }
                parts
            }
        };
        parts.into_iter().any(|(step, t)| {
            path.push(step);
            let owns = self.still_owns(s, l, path, t);
            path.pop();
            owns
        })
    }

    fn close(&mut self, s: &mut State, blocks: &[*const Stmt]) {
        for b in blocks {
            for l in self.homes.get(b).cloned().unwrap_or_default() {
                self.freed(s, l);
                s.held.remove(&l);
                s.loans.remove(&l);
                s.dangling.remove(&l);
            }
        }
    }

    fn assign(&mut self, s: &mut State, to: &Place, rv: &Rvalue) {
        let zero = matches!(rv, Rvalue::Zero(_));
        let literal = matches!(rv, Rvalue::Use(Operand::Const(_)));
        let stale = match rv {
            Rvalue::Ref(p) if self.place_holds(p) => s.dangling.get(&root(p)).cloned(),
            _ => None,
        };
        let loans = self.value(s, rv);
        self.uses_index(s, to);
        let owns = self.ty(to).is_some_and(|t| self.owns(t));
        let at = self.places(s, to);
        let exact = at.len() == 1;
        if !loans.is_empty() && matches!(to, Place::Deref(_)) {
            for l in &at {
                if l.root != TASK_FRAME && loans.iter().any(|h| h.loan.root != l.root) {
                    self.say(format!(
                        "cất tham chiếu vào `{}` của nơi gọi",
                        self.shown(l)
                    ));
                }
            }
        }
        for l in at {
            let before = s.inside(l.root, &l.path);
            if !(zero && before == GONE) {
                self.not_read_only(&l, "ghi");
            }
            if owns && exact && before & FULL != 0 {
                self.say(format!(
                    "ghi đè `{}` khi chưa giải phóng giá trị cũ",
                    self.shown(&l)
                ));
            }
            self.ends(s, &l, &format!("`{}` bị ghi đè", self.shown(&l)));
            let bits = match (zero, literal) {
                (true, _) if before & (GONE | MOVED) != 0 => MOVED,
                (true, _) | (_, true) => EMPTY,
                _ => FULL,
            };
            match exact {
                true => s.set(l.root, l.path, bits),
                false => s.may_be(l.root, l.path, bits),
            }
        }
        let holder = root(to);
        if matches!(to, Place::Local(_)) {
            s.dangling.remove(&holder);
            s.loans.remove(&holder);
            if let Some(why) = stale {
                s.dangling.insert(holder, why);
            }
        }
        if !loans.is_empty() && !matches!(to, Place::Deref(_)) {
            s.loans.entry(holder).or_default().extend(loans);
        }
    }

    fn block(&mut self, body: &'a [Stmt], s: State) -> Option<State> {
        self.open.push(body.as_ptr());
        let mut s = Some(s);
        for stmt in body {
            let Some(now) = s else { break };
            s = self.stmt(stmt, now);
        }
        self.open.pop();
        let mut s = s?;
        self.close(&mut s, &[body.as_ptr()]);
        Some(s)
    }

    fn jump(&mut self, mut s: State, out: fn(&mut Exits) -> &mut Option<State>) {
        let Some((depth, _)) = self.exits.last() else {
            return;
        };
        let inside = self.open[*depth..].to_vec();
        self.close(&mut s, &inside);
        if let Some((_, e)) = self.exits.last_mut() {
            join(out(e), s);
        }
    }

    fn stmt(&mut self, stmt: &'a Stmt, mut s: State) -> Option<State> {
        match stmt {
            Stmt::Eval(Rvalue::Builtin(Builtin::SetLoc, args, _)) => {
                if let Some(Operand::Const(Const::Str(at))) = args.first() {
                    self.at = at;
                }
            }
            Stmt::Eval(Rvalue::Builtin(Builtin::AsyncFn, ..)) => {}
            Stmt::Eval(rv) => {
                self.value(&mut s, rv);
                let ends = match rv {
                    Rvalue::Builtin(Builtin::Panic | Builtin::Unreachable, ..) => true,
                    Rvalue::Call(f, _) => self.p.funcs[*f].ret == Ty::Never,
                    _ => false,
                };
                if ends {
                    return None;
                }
            }
            Stmt::Assign(to, rv) => self.assign(&mut s, to, rv),
            Stmt::Drop(p) => {
                if self.ty(p).is_some_and(|t| self.owns(t)) {
                    self.uses_index(&mut s, p);
                    for at in self.places(&s, p) {
                        if s.inside(at.root, &at.path) & (GONE | UNSET) != 0 {
                            self.say(format!(
                                "giải phóng `{}` hai lần hoặc khi chưa có giá trị",
                                self.shown(&at)
                            ));
                        }
                        self.not_read_only(&at, "giải phóng");
                        self.ends(&mut s, &at, &format!("`{}` bị giải phóng", self.shown(&at)));
                        s.set(at.root, at.path, GONE);
                    }
                }
            }
            Stmt::If { cond, then, els } => {
                self.read(&mut s, cond);
                let mut out = self.block(then, s.clone());
                if let Some(other) = self.block(els, s) {
                    join(&mut out, other);
                }
                return out;
            }
            Stmt::Switch {
                scrut,
                cases,
                default,
            } => {
                self.readable(&mut s, scrut);
                let listed: Vec<usize> = cases.iter().map(|(v, _)| *v as usize).collect();
                let rest = self.known_variant(&s, scrut, &|v| !listed.contains(&v));
                let mut out = self.block(default, rest);
                for (v, body) in cases {
                    let this = self.known_variant(&s, scrut, &|x| x == *v as usize);
                    if let Some(other) = self.block(body, this) {
                        join(&mut out, other);
                    }
                }
                return out;
            }
            Stmt::Loop(body) => return self.repeat(body, s),
            Stmt::Break => {
                self.jump(s, |e| &mut e.breaks);
                return None;
            }
            Stmt::Continue => {
                self.jump(s, |e| &mut e.continues);
                return None;
            }
            Stmt::Return(o) => {
                self.leave(&mut s, o.as_ref());
                return None;
            }
            Stmt::Contract(_, body) => return self.block(body, s),
        }
        Some(s)
    }

    fn known_variant(&mut self, s: &State, p: &Place, may_be: &dyn Fn(usize) -> bool) -> State {
        let mut s = s.clone();
        let (Some(Ty::Adt(id)), [at]) = (self.ty(p), &self.places(&s, p)[..]) else {
            return s;
        };
        let TypeDefKind::Enum { variants } = &self.p.types[*id].kind else {
            return s;
        };
        let possible = variants.iter().enumerate().filter(|(v, _)| may_be(*v));
        let owns = possible
            .flat_map(|(_, (_, fields))| fields)
            .any(|t| self.owns(t));
        if !owns && s.inside(at.root, &at.path) == FULL {
            s.set(at.root, at.path.clone(), EMPTY);
        }
        s
    }

    fn repeat(&mut self, body: &'a [Stmt], start: State) -> Option<State> {
        let known = self.settled.get(&body.as_ptr());
        let mut next = known.map(|(head, _)| head.clone());
        join(&mut next, start);
        let mut head = next?;
        let mut breaks = match known {
            Some((same, breaks)) if *same == head => Some(breaks.clone()),
            _ => None,
        };
        let loud = std::mem::replace(&mut self.loud, false);
        while breaks.is_none() {
            let (end, exits) = self.once(body, head.clone());
            let mut next = Some(head.clone());
            for s in [end, exits.continues].into_iter().flatten() {
                join(&mut next, s);
            }
            match next? {
                same if same == head => breaks = Some(exits.breaks),
                more => head = more,
            }
        }
        self.loud = loud;
        if loud {
            self.once(body, head.clone());
        }
        let breaks = breaks?;
        self.settled.insert(body.as_ptr(), (head, breaks.clone()));
        breaks
    }

    fn once(&mut self, body: &'a [Stmt], s: State) -> (Option<State>, Exits) {
        self.exits.push((self.open.len(), Exits::default()));
        let end = self.block(body, s);
        let (_, exits) = self.exits.pop().unwrap_or_default();
        (end, exits)
    }
}

fn through_borrow(p: &Place) -> bool {
    match p {
        Place::Local(_) => false,
        Place::Deref(_) => true,
        Place::Field(b, _)
        | Place::VariantField(b, ..)
        | Place::Index(b, _)
        | Place::IndexU(b, _) => through_borrow(b),
    }
}

fn cut_off(l: &Loan, at: &Loan) -> bool {
    l.root == at.root
        && starts_with(&l.path, &at.path)
        && l.path[at.path.len()..]
            .iter()
            .any(|x| matches!(x, Step::Heap | Step::Payload(..)))
}

fn inner(loans: Loans) -> Loans {
    loans
        .into_iter()
        .map(|mut h| {
            if h.loan.path.last() != Some(&Step::Heap) && h.loan.path.len() < DEEPEST {
                h.loan.path.push(Step::Heap);
            }
            h.inner = false;
            h
        })
        .collect()
}

fn root(p: &Place) -> LocalId {
    match p {
        Place::Local(l) => *l,
        Place::Deref(b)
        | Place::Field(b, _)
        | Place::VariantField(b, ..)
        | Place::Index(b, _)
        | Place::IndexU(b, _) => root(b),
    }
}
