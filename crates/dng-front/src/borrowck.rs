//! Ownership helpers used by the checker (check.rs drives the flow analysis in evaluation
//! order): move state with branch merging, nested `inout` roots for the exclusivity rule (S1).
use crate::check::{CallRes, Cx, Res, VarId, BM};
use dng_ast::{Expr, ExprKind, FPart, ParamMode, Span};
use dng_ir::Builtin;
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
        ExprKind::Lit(_) | ExprKind::Name(_) | ExprKind::Lambda { .. } => vec![],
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

/// Roots of every `inout` operation performed while evaluating `e` (including `e` itself).
pub fn nested_inout(cx: &Cx, e: &Expr) -> Vec<VarId> {
    let mut out = vec![];
    go(cx, e, &mut out);
    out
}

fn go(cx: &Cx, e: &Expr, out: &mut Vec<VarId>) {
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
