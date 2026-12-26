#![forbid(unsafe_code)]

mod exec;
mod model;
mod ops;
mod replay;
mod scan;
mod state;
mod value;

pub use model::Value;
pub use replay::{only_computes, replay_program};

use dg_ir::*;
use exec::{Exec, Goal, Input};
use std::collections::BTreeSet;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Mutex;
use value::{index, INDEX};

const MOST_INSTANCES: usize = 600;

pub const OUT_OF_MEMORY: &str = "unknown: out of memory";

pub type Solve<'a> = dyn Fn(&str) -> Result<String, String> + Sync + 'a;

#[derive(Clone, Debug, PartialEq)]
pub enum Verdict {
    Proven,
    Refuted(Vec<(String, Value)>),
    Unknown { out_of_memory: bool },
}

#[derive(Clone, Debug)]
pub struct Finding {
    pub what: String,
    pub loc: Option<String>,
    pub verdict: Verdict,
}

impl Finding {
    pub fn can_be_replayed(&self) -> bool {
        match &self.verdict {
            Verdict::Refuted(inputs) => inputs.iter().all(|(_, v)| v.can_be_replayed()),
            _ => false,
        }
    }
}

#[derive(Clone, Debug)]
pub struct Reason {
    pub code: &'static str,
    pub text: String,
}

#[derive(Clone, Debug)]
pub struct Report {
    pub func: FuncId,
    pub findings: Vec<Finding>,
    pub unsupported: Option<Reason>,
    pub taken_on_trust: Vec<String>,
    pub recursive: bool,
    pub never_returns: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Status {
    Proven,
    Conditional,
    Unproven,
    Unsupported,
}

impl Report {
    pub fn status(&self) -> Status {
        let proven = |f: &Finding| f.verdict == Verdict::Proven;
        if self.unsupported.is_some() {
            Status::Unsupported
        } else if self.never_returns || !self.findings.iter().all(proven) {
            Status::Unproven
        } else if !self.taken_on_trust.is_empty() {
            Status::Conditional
        } else {
            Status::Proven
        }
    }
}

struct Subject {
    func: FuncId,
    lines: Vec<String>,
    every: Vec<state::Every>,
    points: Vec<(usize, String)>,
    goals: Vec<Goal>,
    inputs: Vec<Input>,
    strings: Vec<String>,
    trusted: Vec<String>,
    called: Vec<FuncId>,
    reached: Option<String>,
    unsupported: Option<Reason>,
}

pub fn verify(
    p: &Program,
    functions: &[FuncId],
    solve: &Solve,
    at_once: usize,
) -> Result<Vec<Report>, String> {
    let with_contract: Vec<bool> = p.funcs.iter().map(|f| contract::is_in(&f.body)).collect();
    let mut exposed = p.clone();
    dg_opt::expose(&mut exposed);
    let subjects: Vec<Subject> = functions
        .iter()
        .map(|&f| subject(&exposed, &with_contract, f))
        .collect();
    let mut jobs = vec![];
    for (s, subject) in subjects.iter().enumerate() {
        jobs.extend((0..subject.goals.len()).map(|g| (s, Some(g))));
        if subject.reached.is_some() {
            jobs.push((s, None));
        }
    }
    let answers = in_parallel(jobs.len(), at_once, &|i| {
        let (s, goal) = jobs[i];
        let s = &subjects[s];
        match goal {
            Some(g) => decide(s, &s.goals[g], &p.types, solve),
            None => {
                let answer = solve(&s.may_return())?;
                Ok(match answer.starts_with("unsat") {
                    true => Verdict::Proven,
                    false => unknown(&answer),
                })
            }
        }
    })?;
    let mut reports: Vec<Report> = subjects
        .iter()
        .map(|s| Report {
            func: s.func,
            findings: vec![],
            unsupported: s.unsupported.clone(),
            taken_on_trust: s.trusted.clone(),
            recursive: calls_itself(&subjects, s.func),
            never_returns: false,
        })
        .collect();
    for ((s, goal), verdict) in jobs.into_iter().zip(answers) {
        match goal {
            Some(g) => reports[s].findings.push(Finding {
                what: subjects[s].goals[g].what.clone(),
                loc: subjects[s].goals[g].loc.clone(),
                verdict,
            }),
            None => reports[s].never_returns = verdict == Verdict::Proven,
        }
    }
    let called: Vec<&[FuncId]> = subjects.iter().map(|s| s.called.as_slice()).collect();
    assume_unproven_callees(p, &called, &mut reports);
    Ok(reports)
}

fn calls_itself(subjects: &[Subject], f: FuncId) -> bool {
    let (mut seen, mut next) = (BTreeSet::new(), vec![f]);
    while let Some(at) = next.pop() {
        for s in subjects.iter().filter(|s| s.func == at) {
            next.extend(s.called.iter().filter(|c| seen.insert(**c)));
        }
    }
    seen.contains(&f)
}

fn unknown(answer: &str) -> Verdict {
    Verdict::Unknown {
        out_of_memory: answer == OUT_OF_MEMORY,
    }
}

fn assume_unproven_callees(p: &Program, called: &[&[FuncId]], reports: &mut [Report]) {
    loop {
        let proven: BTreeSet<FuncId> = reports
            .iter()
            .filter(|r| r.status() == Status::Proven)
            .map(|r| r.func)
            .collect();
        for (r, called) in reports.iter_mut().zip(called) {
            for f in called.iter().filter(|f| !proven.contains(f)) {
                let name = &p.funcs[*f].name;
                if !r.taken_on_trust.contains(name) {
                    r.taken_on_trust.push(name.clone());
                }
            }
        }
        let still = reports.iter().filter(|r| r.status() == Status::Proven);
        if still.count() == proven.len() {
            return;
        }
    }
}

fn in_parallel<T: Send>(
    n: usize,
    at_once: usize,
    work: &(dyn Fn(usize) -> Result<T, String> + Sync),
) -> Result<Vec<T>, String> {
    let next = AtomicUsize::new(0);
    let done: Mutex<Vec<(usize, Result<T, String>)>> = Mutex::new(vec![]);
    std::thread::scope(|scope| {
        for _ in 0..at_once.max(1).min(n) {
            scope.spawn(|| loop {
                let i = next.fetch_add(1, Ordering::Relaxed);
                if i >= n {
                    break;
                }
                let r = work(i);
                let failed = r.is_err();
                if let Ok(mut done) = done.lock() {
                    done.push((i, r));
                }
                if failed {
                    next.store(n, Ordering::Relaxed);
                }
            });
        }
    });
    let mut done = done.into_inner().map_err(|e| e.to_string())?;
    done.sort_by_key(|(i, _)| *i);
    done.into_iter().map(|(_, r)| r).collect()
}

fn subject(p: &Program, has_contract: &[bool], f: FuncId) -> Subject {
    let mut exec = Exec::new(p, has_contract);
    let mut inputs = vec![];
    let (reached, unsupported) = match exec.function(f, &mut inputs) {
        Ok(reached) => (Some(reached), None),
        Err(e) => {
            let place = exec.loc.as_ref().map(|l| format!(" ({l})"));
            let text = format!("{}{}", e.1, place.unwrap_or_default());
            (None, Some(Reason { code: e.0, text }))
        }
    };
    if unsupported.is_some() {
        exec.goals.clear();
    }
    Subject {
        func: f,
        lines: exec.script.lines,
        every: exec.script.every,
        points: exec.script.points,
        goals: exec.goals,
        inputs,
        strings: exec.strings,
        trusted: exec.taken_on_trust.into_iter().collect(),
        called: exec.called.into_iter().collect(),
        reached: reached.filter(|_| p.funcs[f].ret != Ty::Never),
        unsupported,
    }
}

impl Subject {
    fn script(&self, line: usize, quantifiers: bool) -> (Vec<String>, bool) {
        let mut out = vec![
            "(set-logic ALL)".to_string(),
            "(set-option :produce-models true)".to_string(),
            format!("(declare-fun strlen ({INDEX}) {INDEX})"),
        ];
        for (id, s) in self.strings.iter().enumerate() {
            let (id, len) = (index(id as u64), index(s.len() as u64));
            out.push(format!("(assert (= (strlen {id}) {len}))"));
        }
        out.extend(self.lines[..line].iter().cloned());
        let points: BTreeSet<&str> = self
            .points
            .iter()
            .filter(|p| p.0 <= line)
            .map(|p| p.1.as_str())
            .collect();
        let known: Vec<&state::Every> = self.every.iter().filter(|e| e.line <= line).collect();
        let instances = known
            .iter()
            .flat_map(|e| points.iter().map(move |i| (*e, *i)));
        for (e, i) in instances.take(MOST_INSTANCES) {
            let holds = e.holds.replace(&e.k, i);
            out.push(format!("(assert (=> {} {holds}))", e.when));
        }
        if quantifiers {
            out.extend(known.iter().map(|e| {
                let forall = format!("(forall (({} {INDEX})) {})", e.k, e.holds);
                format!("(assert (=> {} {forall}))", e.when)
            }));
        }
        (out, !known.is_empty())
    }

    fn may_return(&self) -> String {
        let (mut out, _) = self.script(self.lines.len(), false);
        let reached = self.reached.as_deref().unwrap_or("true");
        out.push(format!("(assert {reached})"));
        out.push("(check-sat)".into());
        out.join("\n")
    }
}

fn decide(s: &Subject, g: &Goal, types: &[TypeDef], solve: &Solve) -> Result<Verdict, String> {
    let small = model::small(&s.inputs);
    let ask_for = |quantifiers: bool, only_small: bool, items: u64| -> Result<Verdict, String> {
        let asked = model::asked(&s.inputs, items);
        let (mut out, _) = s.script(g.lines, quantifiers);
        out.push(format!("(assert {})", g.pc));
        out.push(format!("(assert {})", value::not(&g.goal)));
        if only_small {
            out.extend(small.iter().cloned());
        }
        out.push("(check-sat)".into());
        if !asked.is_empty() {
            out.push(format!("(get-value ({}))", asked.join(" ")));
        }
        let answer = solve(&out.join("\n"))?;
        if answer.starts_with("unsat") {
            return Ok(Verdict::Proven);
        }
        let Some(model) = answer.strip_prefix("sat") else {
            return Ok(unknown(&answer));
        };
        Ok(read_model(s, model, items, types).map_or(unknown(&answer), Verdict::Refuted))
    };
    let ask = |quantifiers: bool, only_small: bool| -> Result<Verdict, String> {
        let v = ask_for(quantifiers, only_small, model::SHOWN)?;
        let Verdict::Refuted(inputs) = &v else {
            return Ok(v);
        };
        let left_out = inputs.iter().filter_map(|(_, v)| v.items_left_out());
        match left_out.max() {
            Some(items) => ask_for(quantifiers, only_small, items),
            None => Ok(v),
        }
    };
    let first = ask(false, false)?;
    if first == Verdict::Proven {
        return Ok(first);
    }
    let quantified = s.every.iter().any(|e| e.line <= g.lines);
    let full = match quantified {
        true => ask(true, false)?,
        false => first.clone(),
    };
    if full == Verdict::Proven {
        return Ok(full);
    }
    let best = match (&full, first) {
        (Verdict::Refuted(_), _) => full,
        (_, first) => first,
    };
    if small.is_empty() || matches!(best, Verdict::Unknown { .. }) && !quantified {
        return Ok(best);
    }
    Ok(match ask(quantified, true)? {
        Verdict::Refuted(inputs) => Verdict::Refuted(inputs),
        _ => best,
    })
}

fn read_model(
    s: &Subject,
    text: &str,
    items: u64,
    types: &[TypeDef],
) -> Option<Vec<(String, Value)>> {
    let answers = match model::asked(&s.inputs, items).is_empty() {
        true => vec![],
        false => model::answers(text)?,
    };
    let mut reader = model::Reader {
        types,
        strings: &s.strings,
        items,
        answers: answers.into_iter(),
    };
    s.inputs
        .iter()
        .map(|i| Some((i.name.clone(), reader.input(i)?)))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn work_never_exceeds_the_limit_and_keeps_its_order() {
        for (at_once, most) in [(0, 1), (1, 1), (3, 3), (64, 20)] {
            let (running, peak) = (AtomicUsize::new(0), AtomicUsize::new(0));
            let done = in_parallel(20, at_once, &|i| {
                let now = running.fetch_add(1, Ordering::SeqCst) + 1;
                peak.fetch_max(now, Ordering::SeqCst);
                std::thread::sleep(std::time::Duration::from_millis(2));
                running.fetch_sub(1, Ordering::SeqCst);
                Ok(i)
            });
            assert_eq!(done.unwrap(), (0..20).collect::<Vec<_>>());
            assert!(peak.into_inner() <= most, "{at_once}");
        }
    }

    #[test]
    fn a_solver_without_an_answer_proves_nothing() {
        let subject = Subject {
            func: 0,
            lines: vec![],
            every: vec![],
            points: vec![],
            goals: vec![],
            inputs: vec![],
            strings: vec![],
            trusted: vec![],
            called: vec![],
            reached: None,
            unsupported: None,
        };
        let goal = Goal {
            what: String::new(),
            loc: None,
            lines: 0,
            pc: "true".into(),
            goal: "true".into(),
        };
        for (answer, out_of_memory) in [(OUT_OF_MEMORY, true), ("unknown", false)] {
            let verdict = decide(&subject, &goal, &[], &|_| Ok(answer.into())).unwrap();
            assert_eq!(verdict, Verdict::Unknown { out_of_memory });
            let report = Report {
                func: 0,
                findings: vec![Finding {
                    what: String::new(),
                    loc: None,
                    verdict,
                }],
                unsupported: None,
                taken_on_trust: vec![],
                recursive: false,
                never_returns: false,
            };
            assert_eq!(report.status(), Status::Unproven);
        }
    }
}
