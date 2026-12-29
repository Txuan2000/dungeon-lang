use super::*;
use dg_ir::caught::{never_panics, runtime_function_never_panics, shared_part};

#[derive(Default)]
struct Sources {
    in_place: bool,
    in_runtime: bool,
    callees: Vec<FuncId>,
}

pub(crate) struct Panics<'a> {
    g: &'a Gen<'a>,
    p: &'a Program,
    funcs: Vec<bool>,
}

type Owned = BTreeSet<LocalId>;

struct Holding<'a> {
    panics: &'a Panics<'a>,
    f: &'a Func,
    slots: &'a HashSet<LocalId>,
    temps: &'a HashSet<LocalId>,
    at_panics: Owned,
}

impl<'a> Panics<'a> {
    pub(crate) fn of(g: &'a Gen<'a>, p: &'a Program) -> Self {
        let sources: Vec<Sources> = p.funcs.iter().map(|f| sources_of(g, p, f)).collect();
        let mut funcs: Vec<bool> = sources.iter().map(|s| s.in_place || s.in_runtime).collect();
        loop {
            let mut changed = false;
            for (f, s) in sources.iter().enumerate() {
                if !funcs[f] && s.callees.iter().any(|c| funcs[*c]) {
                    funcs[f] = true;
                    changed = true;
                }
            }
            if !changed {
                return Self { g, p, funcs };
            }
        }
    }

    pub(crate) fn narrow(
        &self,
        f: FuncId,
        slots: Vec<LocalId>,
        mut temps: HashSet<LocalId>,
    ) -> CleanupFrame {
        let func = &self.p.funcs[f];
        let all: HashSet<LocalId> = slots.iter().copied().collect();
        let mut holding = Holding {
            panics: self,
            f: func,
            slots: &all,
            temps: &temps,
            at_panics: Owned::new(),
        };
        let mut owned: Owned = func
            .params
            .iter()
            .copied()
            .filter(|l| all.contains(l))
            .collect();
        let mut first = None;
        for (n, s) in func.body.iter().enumerate() {
            owned = holding.after(s, owned);
            if first.is_none() && !holding.at_panics.is_empty() {
                first = Some(n);
            }
        }
        let needed = holding.at_panics;
        temps.retain(|l| needed.contains(l));
        let registration = match self.outside(&sources_of(self.g, self.p, func)) {
            true => Registration::BeforeStatement(first.unwrap_or(0)),
            false => Registration::BeforeEachPanic,
        };
        CleanupFrame {
            slots: slots.into_iter().filter(|l| needed.contains(l)).collect(),
            temps,
            registration,
        }
    }

    fn outside(&self, s: &Sources) -> bool {
        s.in_runtime || s.callees.iter().any(|c| self.funcs[*c])
    }
}

impl Holding<'_> {
    fn block(&mut self, body: &[Stmt], owned: Owned) -> Owned {
        body.iter().fold(owned, |owned, s| self.after(s, owned))
    }

    fn after(&mut self, s: &Stmt, mut owned: Owned) -> Owned {
        if let Stmt::Assign(_, rv) | Stmt::Eval(rv) = s {
            for l in consumed_temps(rv, self.temps) {
                owned.remove(&l);
            }
        }
        let mut here = Sources::default();
        add_sources(self.panics.g, self.panics.p, self.f, s, &mut here);
        if here.in_place || self.panics.outside(&here) {
            self.at_panics.extend(&owned);
        }
        match s {
            Stmt::Assign(Place::Local(l), Rvalue::Zero(_)) | Stmt::Drop(Place::Local(l)) => {
                owned.remove(l);
            }
            Stmt::Assign(at, rv) => {
                self.fill(&mut owned, at);
                if let Rvalue::Ref(at) = rv {
                    self.fill(&mut owned, at);
                }
            }
            Stmt::If { then, els, .. } => {
                let mut out = self.block(then, owned.clone());
                out.extend(self.block(els, owned));
                return out;
            }
            Stmt::Switch { cases, default, .. } => {
                let mut out = self.block(default, owned.clone());
                for (_, body) in cases {
                    out.extend(self.block(body, owned.clone()));
                }
                return out;
            }
            Stmt::Loop(body) => {
                walk_stmts(body, &mut |s| {
                    if let Stmt::Assign(at, rv) = s {
                        if !matches!((at, rv), (Place::Local(_), Rvalue::Zero(_))) {
                            self.fill(&mut owned, at);
                        }
                        if let Rvalue::Ref(at) = rv {
                            self.fill(&mut owned, at);
                        }
                    }
                });
                self.block(body, owned.clone());
            }
            Stmt::Return(_) | Stmt::Break | Stmt::Continue => owned.clear(),
            _ => {}
        }
        owned
    }

    fn fill(&self, owned: &mut Owned, at: &Place) {
        let l = place_root(at);
        if self.slots.contains(&l) {
            owned.insert(l);
        }
    }
}

fn sources_of(g: &Gen, p: &Program, f: &Func) -> Sources {
    if let Some(symbol) = &f.extern_c {
        return Sources {
            in_runtime: f.c_abi || !runtime_function_never_panics(symbol),
            ..Sources::default()
        };
    }
    let mut out = Sources::default();
    walk_stmts(&f.body, &mut |s| add_sources(g, p, f, s, &mut out));
    out
}

fn add_sources(g: &Gen, p: &Program, f: &Func, s: &Stmt, out: &mut Sources) {
    out.in_place |= places_of(s).into_iter().any(checks_an_index);
    if let Stmt::Drop(at) = s {
        out.in_runtime |= is_shared(p, &g.place_ty(f, at));
    }
    let (Stmt::Assign(_, rv) | Stmt::Eval(rv)) = s else {
        return;
    };
    match rv {
        Rvalue::Call(callee, _) => out.callees.push(*callee),
        Rvalue::CallFn(..) | Rvalue::CallCFn(..) => out.in_runtime = true,
        Rvalue::Builtin(Builtin::Panic | Builtin::DictRef | Builtin::DictAt, ..) => {
            out.in_place = true
        }
        Rvalue::Builtin(b, ..) if !never_panics(*b) => out.in_runtime = true,
        Rvalue::Builtin(..) | Rvalue::Dict(..) => {
            out.in_runtime |= rv_ops(rv)
                .into_iter()
                .filter_map(place_in)
                .any(|at| is_shared(p, &g.place_ty(f, at)))
        }
        Rvalue::Bin(op, a, b) => {
            out.in_place |= is_checked(*op) && !is_safe_divisor(*op, b) && is_int(g, f, a)
        }
        Rvalue::Un(UnOp::Neg, a) => out.in_place |= is_int(g, f, a),
        Rvalue::Cast(..) => out.in_place = true,
        _ => {}
    }
}

fn is_shared(p: &Program, ty: &Ty) -> bool {
    shared_part(ty, &p.types, &mut BTreeSet::new()).is_some()
}

fn is_checked(op: BinOp) -> bool {
    use BinOp::*;
    matches!(op, Add | Sub | Mul | Div | Mod | Shl | Shr)
}

fn is_safe_divisor(op: BinOp, by: &Operand) -> bool {
    matches!(op, BinOp::Div | BinOp::Mod)
        && matches!(by, Operand::Const(Const::Int(v, _)) if *v != 0 && *v != -1)
}

fn is_int(g: &Gen, f: &Func, op: &Operand) -> bool {
    match op {
        Operand::Copy(at) => {
            let mut ty = g.place_ty(f, at);
            while let Ty::Ref(inner) = ty {
                ty = *inner;
            }
            matches!(ty, Ty::Int(_))
        }
        Operand::Const(c) => matches!(c, Const::Int(..)),
    }
}

fn checks_an_index(p: &Place) -> bool {
    match p {
        Place::Local(_) => false,
        Place::Index(..) => true,
        Place::IndexU(q, i) => {
            checks_an_index(q) || matches!(&**i, Operand::Copy(at) if checks_an_index(at))
        }
        Place::Field(q, _) | Place::VariantField(q, ..) | Place::Deref(q) => checks_an_index(q),
    }
}

fn places_of(s: &Stmt) -> Vec<&Place> {
    let mut out: Vec<&Place> = stmt_ops(s).into_iter().filter_map(place_in).collect();
    match s {
        Stmt::Assign(at, _) | Stmt::Drop(at) => out.push(at),
        Stmt::Switch { scrut, .. } => out.push(scrut),
        _ => {}
    }
    if let Stmt::Assign(_, rv) | Stmt::Eval(rv) = s {
        match rv {
            Rvalue::Ref(at) | Rvalue::Clone(at) | Rvalue::Tag(at) => out.push(at),
            Rvalue::Format(parts) => out.extend(parts.iter().flat_map(format_places)),
            _ => {}
        }
    }
    out
}

fn place_in(op: &Operand) -> Option<&Place> {
    match op {
        Operand::Copy(at) => Some(at),
        Operand::Const(_) => None,
    }
}

fn format_places(part: &FmtPart) -> Vec<&Place> {
    let ops: Vec<&Operand> = match part {
        FmtPart::Lit(_) => vec![],
        FmtPart::Val(op, _) | FmtPart::Spec(op, ..) => vec![op],
        FmtPart::SpecDyn(op, _, _, width, precision) => {
            std::iter::once(op).chain(width).chain(precision).collect()
        }
    };
    ops.into_iter().filter_map(place_in).collect()
}
