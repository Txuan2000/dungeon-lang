use super::*;
use std::collections::HashMap;

#[derive(Default)]
struct Clauses {
    requires: Vec<Vec<Stmt>>,
    olds: Vec<Vec<Stmt>>,
    ensures: Vec<Vec<Stmt>>,
    result: Option<LocalId>,
}

pub fn expose(p: &mut Program) {
    let clauses: Vec<Clauses> = p.funcs.iter().map(clauses_of).collect();
    let signatures: Vec<(Vec<LocalId>, Vec<Local>, Ty)> = p
        .funcs
        .iter()
        .map(|f| (f.params.clone(), f.locals.clone(), f.ret.clone()))
        .collect();
    for f in &mut p.funcs {
        let mut body = std::mem::take(&mut f.body);
        own_clauses(&mut body);
        let mut caller = Caller {
            clauses: &clauses,
            signatures: &signatures,
            locals: &mut f.locals,
        };
        caller.block(&mut body);
        f.body = body;
    }
}

fn clauses_of(f: &Func) -> Clauses {
    let mut found = Clauses::default();
    for s in &f.body {
        match s {
            Stmt::Contract(Clause::Requires, b) => found.requires.push(b.clone()),
            Stmt::Contract(Clause::Old, b) => found.olds.push(b.clone()),
            _ => {}
        }
    }
    first_ensures(&f.body, &mut found);
    found
}

fn first_ensures(body: &[Stmt], found: &mut Clauses) -> bool {
    for s in body {
        let inside = match s {
            Stmt::Contract(Clause::Ensures(result), b) => {
                found.result = *result;
                found.ensures.push(b.clone());
                continue;
            }
            _ if !found.ensures.is_empty() => return true,
            Stmt::If { then, els, .. } => first_ensures(then, found) || first_ensures(els, found),
            Stmt::Loop(b) => first_ensures(b, found),
            Stmt::Switch { cases, default, .. } => {
                cases.iter().any(|(_, b)| first_ensures(b, found)) || first_ensures(default, found)
            }
            _ => false,
        };
        if inside {
            return true;
        }
    }
    !found.ensures.is_empty()
}

fn own_clauses(body: &mut Vec<Stmt>) {
    let mut out = vec![];
    for s in std::mem::take(body) {
        match s {
            Stmt::Contract(Clause::Requires, checks) => out.extend(assumed(checks)),
            Stmt::Contract(_, checks) => out.extend(checks),
            Stmt::If {
                cond,
                mut then,
                mut els,
            } => {
                own_clauses(&mut then);
                own_clauses(&mut els);
                out.push(Stmt::If { cond, then, els });
            }
            Stmt::Switch {
                scrut,
                mut cases,
                mut default,
            } => {
                cases.iter_mut().for_each(|(_, b)| own_clauses(b));
                own_clauses(&mut default);
                out.push(Stmt::Switch {
                    scrut,
                    cases,
                    default,
                });
            }
            Stmt::Loop(b) => own_loop(b, &mut out),
            s => out.push(s),
        }
    }
    *body = out;
}

fn own_loop(mut body: Vec<Stmt>, out: &mut Vec<Stmt>) {
    let is_invariant = |s: &Stmt| matches!(s, Stmt::Contract(Clause::Invariant, _));
    let Some(last) = body.iter().rposition(is_invariant) else {
        own_clauses(&mut body);
        out.push(Stmt::Loop(body));
        return;
    };
    let mut rest = body.split_off(last + 1);
    let checked = |when: &str| -> Vec<Stmt> {
        let each = body.iter().cloned().flat_map(|s| match s {
            Stmt::Contract(_, checks) => reworded(checks, when),
            s => vec![s],
        });
        each.collect()
    };
    out.extend(checked(" (khi bắt đầu vòng lặp)"));
    let again = checked(" (sau một lần lặp)");
    before_continue(&mut rest, &again);
    own_clauses(&mut rest);
    let mut looped: Vec<Stmt> = body
        .into_iter()
        .flat_map(|s| match s {
            Stmt::Contract(_, checks) => assumed(checks),
            s => vec![s],
        })
        .collect();
    looped.extend(rest);
    looped.extend(again);
    out.push(Stmt::Loop(looped));
}

fn before_continue(body: &mut Vec<Stmt>, checks: &[Stmt]) {
    let mut out = vec![];
    for mut s in std::mem::take(body) {
        match &mut s {
            Stmt::Continue => out.extend(checks.iter().cloned()),
            Stmt::If { then, els, .. } => {
                before_continue(then, checks);
                before_continue(els, checks);
            }
            Stmt::Switch { cases, default, .. } => {
                cases
                    .iter_mut()
                    .for_each(|(_, b)| before_continue(b, checks));
                before_continue(default, checks);
            }
            _ => {}
        }
        out.push(s);
    }
    *body = out;
}

fn violation(checks: &mut [Stmt]) -> Option<&mut Rvalue> {
    let Some(Stmt::If { els, .. }) = checks.last_mut() else {
        return None;
    };
    els.iter_mut().find_map(|s| match s {
        Stmt::Eval(rv @ Rvalue::Builtin(Builtin::Panic, ..)) => Some(rv),
        _ => None,
    })
}

fn assumed(mut checks: Vec<Stmt>) -> Vec<Stmt> {
    if let Some(Rvalue::Builtin(b, ..)) = violation(&mut checks) {
        *b = Builtin::Unreachable;
    }
    checks
}

fn reworded(mut checks: Vec<Stmt>, when: &str) -> Vec<Stmt> {
    if let Some(Rvalue::Builtin(_, args, _)) = violation(&mut checks) {
        if let Some(Operand::Const(Const::Str(msg))) = args.first_mut() {
            msg.push_str(when);
        }
    }
    checks
}

struct Caller<'a> {
    clauses: &'a [Clauses],
    signatures: &'a [(Vec<LocalId>, Vec<Local>, Ty)],
    locals: &'a mut Vec<Local>,
}

impl Caller<'_> {
    fn block(&mut self, body: &mut Vec<Stmt>) {
        let mut out = vec![];
        for mut s in std::mem::take(body) {
            match &mut s {
                Stmt::If { then, els, .. } => {
                    self.block(then);
                    self.block(els);
                }
                Stmt::Loop(b) => self.block(b),
                Stmt::Switch { cases, default, .. } => {
                    cases.iter_mut().for_each(|(_, b)| self.block(b));
                    self.block(default);
                }
                Stmt::Assign(_, Rvalue::Call(f, _)) | Stmt::Eval(Rvalue::Call(f, _)) => {
                    let c = &self.clauses[*f];
                    if !c.requires.is_empty() || !c.ensures.is_empty() {
                        self.call(s, &mut out);
                        continue;
                    }
                }
                _ => {}
            }
            out.push(s);
        }
        *body = out;
    }

    fn call(&mut self, s: Stmt, out: &mut Vec<Stmt>) {
        let (dest, f, args) = match s {
            Stmt::Assign(d, Rvalue::Call(f, args)) => (Some(d), f, args),
            Stmt::Eval(Rvalue::Call(f, args)) => (None, f, args),
            _ => unreachable!(),
        };
        let (clauses, signatures) = (self.clauses, self.signatures);
        let (params, locals, ret) = &signatures[f];
        let clauses = &clauses[f];
        let mut renamed: HashMap<LocalId, LocalId> = HashMap::new();
        for (p, arg) in params.iter().zip(args) {
            if let Operand::Copy(Place::Local(x)) = arg {
                renamed.insert(*p, x);
                continue;
            }
            let l = self.fresh(&locals[*p]);
            renamed.insert(*p, l);
            out.push(Stmt::Assign(Place::Local(l), Rvalue::Use(arg)));
        }
        for checks in clauses.requires.iter().chain(&clauses.olds) {
            out.extend(self.here(checks, locals, &mut renamed));
        }
        let args = params
            .iter()
            .map(|p| Operand::Copy(Place::Local(renamed[p])))
            .collect();
        let call = Rvalue::Call(f, args);
        let result = dest.is_some().then(|| {
            let ty = ret.clone();
            let name = "result".to_string();
            self.fresh(&Local { name, ty })
        });
        out.push(match result {
            Some(r) => Stmt::Assign(Place::Local(r), call),
            None => Stmt::Eval(call),
        });
        if let (Some(theirs), Some(ours)) = (clauses.result, result) {
            renamed.insert(theirs, ours);
        }
        for checks in &clauses.ensures {
            out.extend(assumed(self.here(checks, locals, &mut renamed)));
        }
        if let (Some(d), Some(r)) = (dest, result) {
            out.push(Stmt::Assign(d, Rvalue::Use(Operand::Copy(Place::Local(r)))));
        }
    }

    fn fresh(&mut self, l: &Local) -> LocalId {
        self.locals.push(l.clone());
        self.locals.len() - 1
    }

    fn here(
        &mut self,
        checks: &[Stmt],
        theirs: &[Local],
        renamed: &mut HashMap<LocalId, LocalId>,
    ) -> Vec<Stmt> {
        let mut checks = checks.to_vec();
        without_locations(&mut checks);
        each_local(&mut checks, &mut |x| {
            let next = *renamed.entry(*x).or_insert_with(|| self.fresh(&theirs[*x]));
            *x = next;
        });
        checks
    }
}

fn without_locations(body: &mut Vec<Stmt>) {
    each_block(body, &mut |b| {
        b.retain(|s| !matches!(s, Stmt::Eval(Rvalue::Builtin(Builtin::SetLoc, ..))))
    });
}

fn each_local(body: &mut Vec<Stmt>, f: &mut dyn FnMut(&mut LocalId)) {
    each_block(body, &mut |b| {
        for s in b {
            if let Stmt::Assign(Place::Local(x), _) = s {
                f(x);
            }
        }
    });
    walk(body, &mut |n| {
        if let Node::Place(p) = n {
            local_at_root(p, f);
        }
    });
}

fn local_at_root(p: &mut Place, f: &mut dyn FnMut(&mut LocalId)) {
    match p {
        Place::Local(x) => f(x),
        Place::Deref(b)
        | Place::Field(b, _)
        | Place::VariantField(b, ..)
        | Place::Index(b, _)
        | Place::IndexU(b, _) => local_at_root(b, f),
    }
}
