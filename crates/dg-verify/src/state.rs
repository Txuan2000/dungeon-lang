use crate::value::*;
use dg_ir::*;

pub(crate) struct Root {
    pub(crate) ty: Ty,
    pub(crate) writable: bool,
}

#[derive(Clone, Debug)]
pub(crate) struct State {
    pub(crate) pc: String,
    pub(crate) vals: Vec<Option<Sym>>,
}

impl State {
    pub(crate) fn get(&self, root: usize) -> Option<&Sym> {
        self.vals.get(root)?.as_ref()
    }

    pub(crate) fn set(&mut self, root: usize, v: Option<Sym>) {
        if self.vals.len() <= root {
            self.vals.resize(root + 1, None);
        }
        self.vals[root] = v;
    }
}

pub(crate) struct Script {
    pub(crate) lines: Vec<String>,
    next: usize,
    pub(crate) every: Vec<Every>,
    pub(crate) points: Vec<(usize, String)>,
    pub(crate) bound: Option<Bound>,
}

pub(crate) struct Every {
    pub(crate) line: usize,
    pub(crate) when: String,
    pub(crate) k: String,
    pub(crate) holds: String,
}

#[derive(Default)]
pub(crate) struct Bound {
    pub(crate) premise: Vec<String>,
    pub(crate) goals: Vec<(String, String)>,
}

impl Script {
    pub(crate) fn new() -> Script {
        Script {
            lines: vec![],
            next: 0,
            every: vec![],
            points: vec![],
            bound: None,
        }
    }

    pub(crate) fn name(&mut self, prefix: &str) -> String {
        self.next += 1;
        format!("{prefix}!{}!", self.next)
    }

    pub(crate) fn define(&mut self, sort: &str, term: String) -> String {
        if self.bound.is_some() || !term.starts_with('(') || term.starts_with("(_ ") {
            return term;
        }
        let name = self.name("v");
        self.lines
            .push(format!("(define-fun {name} () {sort} {term})"));
        name
    }

    pub(crate) fn declare(&mut self, sort: &str) -> Option<String> {
        if self.bound.is_some() {
            return None;
        }
        let name = self.name("c");
        self.lines.push(format!("(declare-const {name} {sort})"));
        Some(name)
    }

    pub(crate) fn always(&mut self, fact: String) {
        match &mut self.bound {
            Some(b) => b.premise.push(fact),
            None if fact == "true" => {}
            None => self.lines.push(format!("(assert {fact})")),
        }
    }

    pub(crate) fn always_for_every(&mut self, when: String, k: &str, holds: String) {
        self.every.push(Every {
            line: self.lines.len(),
            when,
            k: k.to_string(),
            holds,
        });
    }

    pub(crate) fn point(&mut self, i: &str) {
        if self.bound.is_none() {
            self.points.push((self.lines.len(), i.to_string()));
        }
    }

    pub(crate) fn undo_to(&mut self, line: usize) {
        self.lines.truncate(line);
        self.every.retain(|e| e.line <= line);
        self.points.retain(|p| p.0 <= line);
    }

    pub(crate) fn assume(&mut self, st: &State, fact: &str) {
        if fact != "true" {
            self.always(or(&not(&st.pc), fact));
        }
    }
}
