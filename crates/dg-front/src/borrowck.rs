//! Ownership helpers used by the checker (check.rs drives the flow analysis in evaluation
//! order): move state with branch merging, roots changed by nested calls for the exclusivity rule (S1).
use crate::check::{CallRes, Cx, Res, VarId, BM};
use dg_ast::{Arm, Block, Expr, ExprKind, FPart, ParamMode, Pat, PatKind, Span, Stmt, StmtKind};
use dg_ir::Builtin;
use std::collections::BTreeMap;

/// Variables that may have been moved on some path reaching the current point.
#[derive(Clone, Default, Debug)]
pub struct MoveState(BTreeMap<VarId, Span>);

impl MoveState {
    pub fn get(&self, v: VarId) -> Option<Span> {
        self.0.get(&v).copied()
    }
    pub fn contains(&self, v: VarId) -> bool {
        self.0.contains_key(&v)
    }
    pub fn insert(&mut self, v: VarId, s: Span) {
        self.0.insert(v, s);
    }
    pub fn remove(&mut self, v: VarId) {
        self.0.remove(&v);
    }
    /// Conditional moves count as moves (merge = union).
    pub fn union(&mut self, o: &MoveState) {
        for (v, s) in &o.0 {
            self.0.entry(*v).or_insert(*s);
        }
    }
    pub fn iter(&self) -> impl Iterator<Item = (VarId, Span)> + '_ {
        self.0.iter().map(|(v, s)| (*v, *s))
    }
}

pub fn children(e: &Expr) -> Vec<&Expr> {
    match &e.kind {
        ExprKind::Lit(_) | ExprKind::Name(_) | ExprKind::Types(_) | ExprKind::Lambda { .. } => {
            vec![]
        }
        ExprKind::FStr(ps) => ps
            .iter()
            .flat_map(|p| match p {
                FPart::Expr(x) | FPart::Fmt { expr: x, .. } => vec![x],
                FPart::FmtDyn { expr, args, .. } => {
                    std::iter::once(expr).chain(args.iter()).collect()
                }
                FPart::Lit(_) => vec![],
            })
            .collect(),
        ExprKind::Field(b, _) | ExprKind::Try(b) | ExprKind::Unary(_, b) | ExprKind::Await(b) => {
            vec![b]
        }
        ExprKind::Call { callee, args } => {
            let mut v: Vec<&Expr> = vec![callee];
            v.extend(args.iter().map(|a| &a.value));
            v
        }
        ExprKind::Index(a, b) | ExprKind::Binary(_, a, b) => vec![a, b],
        ExprKind::If { cond, then, else_ } => vec![cond, then, else_],
        ExprKind::Tuple(es) | ExprKind::List(es) => es.iter().collect(),
        ExprKind::Dict(kvs) => kvs.iter().flat_map(|(k, v)| [k, v]).collect(),
    }
}

pub fn nested_changes(cx: &Cx, e: &Expr) -> Vec<VarId> {
    let mut out = vec![];
    go(cx, e, &mut out);
    out
}

fn go(cx: &Cx, e: &Expr, out: &mut Vec<VarId>) {
    if cx.t.moves.contains(&e.id) {
        out.extend(cx.var_of(e));
    }
    if let (ExprKind::Call { callee, args }, Some(Res::Call(r))) = (&e.kind, cx.t.res.get(&e.id)) {
        let recv = match &callee.kind {
            ExprKind::Field(b, _) => Some(&**b),
            _ => None,
        };
        match r {
            CallRes::Fn {
                f, order, method, ..
            } => {
                let ps = &cx.g.fns[*f].params;
                let skip = *method as usize;
                if *method && ps[0].mode == ParamMode::Inout {
                    out.extend(recv.and_then(|r| cx.place_root(r)));
                }
                for (k, ai) in order.iter().enumerate() {
                    if ps[k + skip].mode == ParamMode::Inout {
                        if let Some(a) = args.get(*ai) {
                            out.extend(cx.place_root(&a.value));
                        }
                    }
                }
            }
            CallRes::Builtin(BM::Ir(
                Builtin::DictInsert
                | Builtin::DictRemove
                | Builtin::DictClear
                | Builtin::ListPush
                | Builtin::ListPop
                | Builtin::ListRemove
                | Builtin::ListInsert
                | Builtin::ListExtend
                | Builtin::ListClear,
            )) => {
                out.extend(recv.and_then(|r| cx.place_root(r)));
            }
            _ => {}
        }
    }
    for c in children(e) {
        go(cx, c, out);
    }
}

/// Short source-like rendering for messages: `x`, `p.hp`, `fs.read_text`.
pub fn expr_text(e: &Expr) -> String {
    match &e.kind {
        ExprKind::Name(n) => n.clone(),
        ExprKind::Field(b, f) => format!("{}.{f}", expr_text(b)),
        ExprKind::Index(b, _) => format!("{}[..]", expr_text(b)),
        ExprKind::Call { callee, .. } => format!("{}(..)", expr_text(callee)),
        _ => "biểu thức".into(),
    }
}

pub struct Loan {
    pub root: VarId,
    pub span: Span,
    holders: Vec<String>,
    whole_block: bool,
}

impl Loan {
    pub fn new(root: VarId, span: Span, holder: &Pat) -> Loan {
        let mut holders = vec![];
        pat_names(holder, &mut holders);
        Loan {
            root,
            span,
            holders,
            whole_block: false,
        }
    }

    pub fn used_by(&self, rest: &[Stmt]) -> bool {
        self.whole_block || rest.iter().any(|s| mentions(s, &self.holders))
    }

    pub fn follow(&mut self, s: &Stmt, holds_ref: &dyn Fn(&Expr) -> bool, bound: &[String]) {
        if !mentions(s, &self.holders) {
            return;
        }
        let mut names = self.holders.clone();
        loop {
            let before = names.len();
            each_part(s, &mut |part| {
                let (pats, source): (Vec<&Pat>, &Expr) = match part {
                    Part::Let(pat, value) => (vec![pat], value),
                    Part::Match(scrut, arms) => (arms.iter().map(|a| &a.pat).collect(), scrut),
                    _ => return,
                };
                if expr_mentions(source, &names) {
                    let mut new = vec![];
                    pats.into_iter().for_each(|p| pat_names(p, &mut new));
                    new.retain(|n| !names.contains(n));
                    names.extend(new);
                }
            });
            if names.len() == before {
                break;
            }
        }
        each_part(s, &mut |part| match part {
            Part::Assign(target, value) => {
                let known = matches!(&target.kind, ExprKind::Name(n) if self.holders.contains(n));
                self.whole_block |= !known && expr_mentions(value, &names) && holds_ref(target);
            }
            Part::Lambda(body) => {
                self.whole_block |= body.stmts.iter().any(|s| mentions(s, &names));
            }
            _ => {}
        });
        self.holders.extend(bound.iter().cloned());
    }
}

enum Part<'a> {
    Let(&'a Pat, &'a Expr),
    Match(&'a Expr, &'a [Arm]),
    Assign(&'a Expr, &'a Expr),
    Lambda(&'a Block),
    Name(&'a str),
}

pub fn pat_names(p: &Pat, out: &mut Vec<String>) {
    match &p.kind {
        PatKind::Ident(n) => out.push(n.clone()),
        PatKind::Variant { args: ps, .. } | PatKind::Tuple(ps) | PatKind::Or(ps) => {
            ps.iter().for_each(|p| pat_names(p, out))
        }
        PatKind::Wild | PatKind::Path(_) | PatKind::Lit(_) => {}
    }
}

fn mentions(s: &Stmt, names: &[String]) -> bool {
    let mut found = false;
    each_part(s, &mut |part| {
        found |= matches!(part, Part::Name(n) if names.iter().any(|x| x == n));
    });
    found
}

fn expr_mentions(e: &Expr, names: &[String]) -> bool {
    let mut found = false;
    each_expr(e, &mut |part| {
        found |= matches!(part, Part::Name(n) if names.iter().any(|x| x == n));
    });
    found
}

fn each_expr<'a>(e: &'a Expr, f: &mut dyn FnMut(Part<'a>)) {
    match &e.kind {
        ExprKind::Name(n) => f(Part::Name(n)),
        ExprKind::Lambda { body, .. } => {
            f(Part::Lambda(body));
            body.stmts.iter().for_each(|s| each_part(s, f));
        }
        _ => children(e).into_iter().for_each(|c| each_expr(c, f)),
    }
}

fn each_part<'a>(s: &'a Stmt, f: &mut dyn FnMut(Part<'a>)) {
    let mut exprs: Vec<&'a Expr> = vec![];
    let mut blocks: Vec<&'a Block> = vec![];
    match &s.kind {
        StmtKind::Let { pat, value, .. } => {
            f(Part::Let(pat, value));
            exprs.push(value);
        }
        StmtKind::Assign { target, value, .. } => {
            f(Part::Assign(target, value));
            exprs.extend([target, value]);
        }
        StmtKind::Return(value) => exprs.extend(value),
        StmtKind::Expr(e) | StmtKind::Contract(_, e) => exprs.push(e),
        StmtKind::If { branches, else_ } => {
            for (cond, body) in branches {
                exprs.push(cond);
                blocks.push(body);
            }
            blocks.extend(else_);
        }
        StmtKind::While { cond, body } | StmtKind::When { cond, body } => {
            exprs.push(cond);
            blocks.push(body);
        }
        StmtKind::For { pat, iter, body } => {
            f(Part::Let(pat, iter));
            exprs.push(iter);
            blocks.push(body);
        }
        StmtKind::Match { scrut, arms } => {
            f(Part::Match(scrut, arms));
            exprs.push(scrut);
            blocks.extend(arms.iter().map(|a| &a.body));
        }
        StmtKind::Unsafe(body) => blocks.push(body),
        StmtKind::Break | StmtKind::Continue | StmtKind::Pass => {}
    }
    exprs.into_iter().for_each(|e| each_expr(e, f));
    let inner = blocks.into_iter().flat_map(|b| &b.stmts);
    inner.for_each(|s| each_part(s, f));
}
