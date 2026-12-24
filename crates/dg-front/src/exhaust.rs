//! Match exhaustiveness and unreachable arms via the usefulness algorithm (Maranget) over
//! enum / bool / tuple constructors; literals of other types are an infinite constructor set.
use crate::check::{PatRes, Tables};
use crate::resolve::Globals;
use crate::types::Ty;
use dg_ast::{Diag, Lit, Pat, PatKind, Span};

#[derive(Clone, Debug, PartialEq)]
enum Ctor {
    Variant(usize),
    Bool(bool),
    Tuple,
    Lit(String),
}

#[derive(Clone, Debug)]
enum P {
    Wild,
    C(Ctor, Vec<P>),
    Or(Vec<P>),
}

fn expand_or(rows: &[Vec<P>]) -> Vec<Vec<P>> {
    let mut out = vec![];
    for r in rows {
        match &r[0] {
            P::Or(alts) => {
                let split: Vec<Vec<P>> = alts
                    .iter()
                    .map(|a| std::iter::once(a).chain(&r[1..]).cloned().collect())
                    .collect();
                out.extend(expand_or(&split));
            }
            _ => out.push(r.clone()),
        }
    }
    out
}

struct Ex<'a> {
    g: &'a Globals,
}

impl<'a> Ex<'a> {
    fn sub_tys(&self, c: &Ctor, t: &Ty) -> Vec<Ty> {
        match (c, t) {
            (Ctor::Variant(k), Ty::Adt(a, targs)) => self.g.variant_tys(*a, *k, targs),
            (Ctor::Tuple, Ty::Tuple(ts)) => ts.clone(),
            _ => vec![],
        }
    }
    fn all_ctors(&self, t: &Ty) -> Option<Vec<Ctor>> {
        match t {
            Ty::Adt(a, _) if self.g.adts[*a].is_enum => Some(
                (0..self.g.adts[*a].variants.len())
                    .map(Ctor::Variant)
                    .collect(),
            ),
            Ty::Bool => Some(vec![Ctor::Bool(true), Ctor::Bool(false)]),
            Ty::Tuple(_) => Some(vec![Ctor::Tuple]),
            _ => None,
        }
    }
    fn specialize(&self, rows: &[Vec<P>], c: &Ctor, arity: usize) -> Vec<Vec<P>> {
        rows.iter()
            .filter_map(|r| match &r[0] {
                P::C(c2, args) if c2 == c => {
                    Some(args.iter().cloned().chain(r[1..].iter().cloned()).collect())
                }
                P::C(..) | P::Or(_) => None,
                P::Wild => Some(
                    std::iter::repeat_n(P::Wild, arity)
                        .chain(r[1..].iter().cloned())
                        .collect(),
                ),
            })
            .collect()
    }
    /// Some(witness) if `q` matches a value no row matches.
    fn useful(&self, rows: &[Vec<P>], q: &[P], tys: &[Ty]) -> Option<Vec<P>> {
        if q.is_empty() {
            return if rows.is_empty() { Some(vec![]) } else { None };
        }
        let rows = &expand_or(rows)[..];
        let rebuild = |c: Ctor, ar: usize, mut w: Vec<P>| {
            let rest = w.split_off(ar);
            let mut v = vec![P::C(c, w)];
            v.extend(rest);
            v
        };
        match &q[0] {
            P::Or(alts) => alts.iter().find_map(|a| {
                let q2: Vec<P> = std::iter::once(a).chain(&q[1..]).cloned().collect();
                self.useful(rows, &q2, tys)
            }),
            P::C(c, args) => {
                let st = self.sub_tys(c, &tys[0]);
                let ar = args.len();
                let rows2 = self.specialize(rows, c, ar);
                let q2: Vec<P> = args.iter().cloned().chain(q[1..].iter().cloned()).collect();
                let tys2: Vec<Ty> = pad(st, ar)
                    .into_iter()
                    .chain(tys[1..].iter().cloned())
                    .collect();
                self.useful(&rows2, &q2, &tys2)
                    .map(|w| rebuild(c.clone(), ar, w))
            }
            P::Wild => {
                let mut used: Vec<Ctor> = vec![];
                for r in rows {
                    if let P::C(c, _) = &r[0] {
                        if !used.contains(c) {
                            used.push(c.clone());
                        }
                    }
                }
                let all = self.all_ctors(&tys[0]);
                if let Some(all) = &all {
                    if all.iter().all(|c| used.contains(c)) {
                        for c in all {
                            let st = self.sub_tys(c, &tys[0]);
                            let ar = st.len();
                            let rows2 = self.specialize(rows, c, ar);
                            let q2: Vec<P> = std::iter::repeat_n(P::Wild, ar)
                                .chain(q[1..].iter().cloned())
                                .collect();
                            let tys2: Vec<Ty> =
                                st.into_iter().chain(tys[1..].iter().cloned()).collect();
                            if let Some(w) = self.useful(&rows2, &q2, &tys2) {
                                return Some(rebuild(c.clone(), ar, w));
                            }
                        }
                        return None;
                    }
                }
                let rows2: Vec<Vec<P>> = rows
                    .iter()
                    .filter(|r| matches!(r[0], P::Wild))
                    .map(|r| r[1..].to_vec())
                    .collect();
                self.useful(&rows2, &q[1..], &tys[1..]).map(|mut w| {
                    let head = match &all {
                        Some(all) if !used.is_empty() => {
                            let c = all.iter().find(|c| !used.contains(c)).unwrap().clone();
                            let ar = self.sub_tys(&c, &tys[0]).len();
                            P::C(c, vec![P::Wild; ar])
                        }
                        _ => P::Wild,
                    };
                    w.insert(0, head);
                    w
                })
            }
        }
    }
    fn show(&self, p: &P, t: &Ty) -> String {
        match p {
            P::Wild | P::Or(_) => "_".into(),
            P::C(c, args) => {
                let st = pad(self.sub_tys(c, t), args.len());
                let inner: Vec<String> =
                    args.iter().zip(&st).map(|(a, t)| self.show(a, t)).collect();
                match c {
                    Ctor::Variant(k) => {
                        let Ty::Adt(a, _) = t else { return "_".into() };
                        let n = &self.g.adts[*a].variants[*k].0;
                        if inner.is_empty() {
                            n.clone()
                        } else {
                            format!("{n}({})", inner.join(", "))
                        }
                    }
                    Ctor::Bool(b) => b.to_string(),
                    Ctor::Tuple => format!("({})", inner.join(", ")),
                    Ctor::Lit(s) => s.clone(),
                }
            }
        }
    }
}

fn pad(mut v: Vec<Ty>, n: usize) -> Vec<Ty> {
    v.resize(n, Ty::Err);
    v
}

fn lower(t: &Tables, p: &Pat) -> P {
    match &p.kind {
        PatKind::Wild => P::Wild,
        PatKind::Ident(_) => match t.pats.get(&p.id) {
            Some(PatRes::Variant(k)) => P::C(Ctor::Variant(*k), vec![]),
            _ => P::Wild,
        },
        PatKind::Variant { args, .. } => match t.pats.get(&p.id) {
            Some(PatRes::Variant(k)) => P::C(
                Ctor::Variant(*k),
                args.iter().map(|a| lower(t, a)).collect(),
            ),
            _ => P::Wild,
        },
        PatKind::Path(_) => match t.pats.get(&p.id) {
            Some(PatRes::Variant(k)) => P::C(Ctor::Variant(*k), vec![]),
            _ => P::Wild,
        },
        PatKind::Lit(Lit::Bool(b)) => P::C(Ctor::Bool(*b), vec![]),
        PatKind::Lit(l) => P::C(
            Ctor::Lit(match l {
                Lit::Int(v) => v.to_string(),
                Lit::NegInt(v) => format!("-{v}"),
                Lit::Float(f) => format!("{f:?}"),
                Lit::Str(s) => format!("{s:?}"),
                Lit::Char(c) => format!("{c:?}"),
                Lit::Bool(b) => b.to_string(),
            }),
            vec![],
        ),
        PatKind::Tuple(ps) => P::C(Ctor::Tuple, ps.iter().map(|a| lower(t, a)).collect()),
        PatKind::Or(ps) => P::Or(ps.iter().map(|a| lower(t, a)).collect()),
    }
}

fn is_resolved(t: &Tables, p: &Pat) -> bool {
    match &p.kind {
        PatKind::Wild | PatKind::Lit(_) => true,
        PatKind::Ident(_) | PatKind::Path(_) => t.pats.contains_key(&p.id),
        PatKind::Variant { args, .. } => {
            t.pats.contains_key(&p.id) && args.iter().all(|a| is_resolved(t, a))
        }
        PatKind::Tuple(ps) | PatKind::Or(ps) => ps.iter().all(|a| is_resolved(t, a)),
    }
}

pub fn check_match(g: &Globals, t: &Tables, span: Span, ty: &Ty, pats: &[&Pat]) -> Vec<Diag> {
    if !pats.iter().all(|p| is_resolved(t, p)) {
        return vec![];
    }
    let ex = Ex { g };
    let tys = [ty.clone()];
    let mut out = vec![];
    let mut rows: Vec<Vec<P>> = vec![];
    let alternatives = pats.iter().flat_map(|p| match &p.kind {
        PatKind::Or(alts) => alts.iter().collect(),
        _ => vec![*p],
    });
    for p in alternatives {
        let lp = lower(t, p);
        if ex.useful(&rows, std::slice::from_ref(&lp), &tys).is_none() {
            out.push(
                Diag::warning(
                    p.span,
                    "nhánh này không bao giờ khớp (các nhánh trước đã phủ)",
                )
                .help("xóa nhánh này hoặc đổi thứ tự"),
            );
        }
        rows.push(vec![lp]);
    }
    let mut missing = vec![];
    while missing.len() < 3 {
        match ex.useful(&rows, &[P::Wild], &tys) {
            Some(w) => {
                missing.push(format!("`{}`", ex.show(&w[0], ty)));
                rows.push(w);
            }
            None => break,
        }
    }
    if !missing.is_empty() {
        let more = if missing.len() == 3 && ex.useful(&rows, &[P::Wild], &tys).is_some() {
            ", ..."
        } else {
            ""
        };
        let first = missing[0].trim_matches('`').to_string();
        out.push(
            Diag::error(
                span,
                format!(
                    "match không đầy đủ: thiếu nhánh {}{more}",
                    missing.join(", ")
                ),
            )
            .help(format!(
                "thêm nhánh `{first} => ...`, hoặc `_ => ...` cho mọi trường hợp còn lại"
            )),
        );
    }
    out
}
