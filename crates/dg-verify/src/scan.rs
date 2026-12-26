use dg_ir::*;
use std::collections::HashSet;

pub(crate) fn is_async(f: &Func) -> bool {
    matches!(
        f.body.first(),
        Some(Stmt::Eval(Rvalue::Builtin(Builtin::AsyncFn, ..)))
    )
}

pub(crate) fn size_without_loops(body: &[Stmt]) -> Option<usize> {
    let mut n = body.len();
    for s in body {
        n += match s {
            Stmt::Loop(_) => return None,
            Stmt::If { then, els, .. } => size_without_loops(then)? + size_without_loops(els)?,
            Stmt::Switch { cases, default, .. } => {
                let mut n = size_without_loops(default)?;
                for (_, b) in cases {
                    n += size_without_loops(b)?;
                }
                n
            }
            _ => 0,
        };
    }
    Some(n)
}

pub(crate) fn each_statement(body: &[Stmt], f: &mut dyn FnMut(&Stmt)) {
    for s in body {
        f(s);
        match s {
            Stmt::If { then, els, .. } => {
                each_statement(then, f);
                each_statement(els, f);
            }
            Stmt::Loop(b) | Stmt::Contract(_, b) => each_statement(b, f),
            Stmt::Switch { cases, default, .. } => {
                cases.iter().for_each(|(_, b)| each_statement(b, f));
                each_statement(default, f);
            }
            _ => {}
        }
    }
}

pub(crate) fn borrowed_locals(body: &[Stmt]) -> HashSet<LocalId> {
    fn root(p: &Place) -> LocalId {
        match p {
            Place::Local(x) => *x,
            Place::Deref(q)
            | Place::Field(q, _)
            | Place::VariantField(q, ..)
            | Place::Index(q, _)
            | Place::IndexU(q, _) => root(q),
        }
    }
    let mut found = HashSet::new();
    each_statement(body, &mut |s| {
        if let Stmt::Assign(_, Rvalue::Ref(p)) | Stmt::Eval(Rvalue::Ref(p)) = s {
            found.insert(root(p));
        }
    });
    found
}

fn is_local(o: &Operand, x: LocalId) -> bool {
    matches!(o, Operand::Copy(Place::Local(y)) if *y == x)
}

pub(crate) fn steps_of(x: LocalId, body: &[Stmt]) -> Vec<Option<i128>> {
    let mut steps = vec![];
    each_statement(body, &mut |s| {
        if let Stmt::Assign(Place::Local(y), rv) = s {
            if *y == x {
                steps.push(match rv {
                    Rvalue::Bin(op, a, Operand::Const(Const::Int(k, _))) if is_local(a, x) => {
                        match op {
                            BinOp::Add => Some(*k),
                            BinOp::Sub => Some(-k),
                            _ => None,
                        }
                    }
                    _ => None,
                });
            }
        }
    });
    steps
}

pub(crate) fn limit_of_range(x: LocalId, body: &[Stmt]) -> Option<LocalId> {
    let mut found = None;
    for (i, pair) in body.windows(2).enumerate() {
        let (
            Stmt::Assign(
                Place::Local(c),
                Rvalue::Bin(BinOp::Lt, a, Operand::Copy(Place::Local(end))),
            ),
            Stmt::If { cond, then, els },
        ) = (&pair[0], &pair[1])
        else {
            continue;
        };
        let leaves_when_false = then.is_empty() && matches!(els.last(), Some(Stmt::Break));
        if is_local(a, x) && is_local(cond, *c) && leaves_when_false {
            found = Some((i, *end));
            break;
        }
    }
    let (at, end) = found?;
    let moves_after_the_test = body[at..]
        .iter()
        .any(|s| matches!(s, Stmt::Assign(Place::Local(y), _) if *y == x));
    (steps_of(x, &body[..at]).is_empty() && moves_after_the_test).then_some(end)
}
