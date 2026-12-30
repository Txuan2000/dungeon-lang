use super::*;
use dg_ir::caught::runtime_function_never_panics;
use facts::no_panic::{inspect, Bounds, Report, FIX_CALLEE};
use std::collections::HashMap;

pub use facts::no_panic::MayPanic;

struct Calls<'a> {
    program: &'a Program,
    never: &'a [bool],
    reasons: HashMap<FuncId, Option<MayPanic>>,
    returns_of: HashMap<FuncId, Bounds>,
    looked_at: Vec<bool>,
}

pub fn panics_in(p: &Program, roots: &[FuncId]) -> Vec<Vec<MayPanic>> {
    if roots.is_empty() {
        return vec![];
    }
    let mut p = p.clone();
    expose(&mut p);
    keep_bodies_reached_from(&mut p, roots);
    optimize(&mut p);
    let never: Vec<bool> = p.funcs.iter().map(|f| f.ret == Ty::Never).collect();
    let mut calls = Calls {
        program: &p,
        never: &never,
        reasons: HashMap::new(),
        returns_of: HashMap::new(),
        looked_at: vec![false; p.funcs.len()],
    };
    roots.iter().map(|f| calls.all_panics_in(*f)).collect()
}

fn keep_bodies_reached_from(p: &mut Program, roots: &[FuncId]) {
    let mut reached = vec![false; p.funcs.len()];
    let mut todo = roots.to_vec();
    while let Some(f) = todo.pop() {
        if !std::mem::replace(&mut reached[f], true) {
            prune::each_function(&mut p.funcs[f].body, &mut |g| todo.push(*g));
        }
    }
    for (f, _) in p.funcs.iter_mut().zip(reached).filter(|(_, r)| !r) {
        f.body.clear();
    }
}

impl Calls<'_> {
    fn report(&mut self, f: FuncId) -> Report {
        if !std::mem::replace(&mut self.looked_at[f], true) {
            let mut callees = vec![];
            let mut body = self.program.funcs[f].body.clone();
            prune::each_function(&mut body, &mut |g| callees.push(*g));
            for callee in callees {
                if !self.looked_at[callee] {
                    self.report(callee);
                }
            }
        }
        let report = inspect(
            f,
            &self.program.funcs,
            &self.program.types,
            self.never,
            &self.returns_of,
        );
        if let Some(bounds) = report.returns {
            self.returns_of.insert(f, bounds);
        }
        report
    }

    fn all_panics_in(&mut self, f: FuncId) -> Vec<MayPanic> {
        let report = self.report(f);
        let mut found = report.found;
        self.reasons.insert(f, Some(recursion()));
        for (callee, loc) in report.calls {
            if let Some(what) = self.risk_of_calling(callee) {
                let risky = MayPanic {
                    loc,
                    what,
                    fix: FIX_CALLEE,
                };
                if !found.contains(&risky) {
                    found.push(risky);
                }
            }
        }
        self.reasons.remove(&f);
        found
    }

    fn risk_of_calling(&mut self, callee: FuncId) -> Option<String> {
        let MayPanic { loc, what, .. } = self.reason(callee)?;
        let name = &self.program.funcs[callee].name;
        let place = loc.map(|loc| format!(" ({loc})")).unwrap_or_default();
        Some(format!("gọi `{name}` có thể panic: {what}{place}"))
    }

    fn reason(&mut self, f: FuncId) -> Option<MayPanic> {
        if let Some(known) = self.reasons.get(&f) {
            return known.clone();
        }
        let func = &self.program.funcs[f];
        if let Some(symbol) = &func.extern_c {
            let safe = !func.c_abi && runtime_function_never_panics(symbol);
            return (!safe).then(|| MayPanic {
                loc: None,
                what: "hàm bên ngoài, compiler không đọc được thân hàm".to_string(),
                fix: FIX_CALLEE,
            });
        }
        self.reasons.insert(f, Some(recursion()));
        let report = self.report(f);
        let own = report.found.into_iter().next();
        let reason = own.or_else(|| {
            report
                .calls
                .into_iter()
                .find_map(|(callee, _)| self.reason(callee))
        });
        self.reasons.insert(f, reason.clone());
        reason
    }
}

fn recursion() -> MayPanic {
    MayPanic {
        loc: None,
        what: "đệ quy có thể tràn ngăn xếp".to_string(),
        fix: FIX_CALLEE,
    }
}
