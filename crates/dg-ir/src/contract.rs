use crate::*;

pub fn flatten(p: &mut Program) {
    for f in &mut p.funcs {
        flatten_block(&mut f.body);
    }
}

fn flatten_block(body: &mut Vec<Stmt>) {
    if body.iter().any(|s| matches!(s, Stmt::Contract(..))) {
        *body = std::mem::take(body)
            .into_iter()
            .flat_map(|s| match s {
                Stmt::Contract(_, checks) => checks,
                s => vec![s],
            })
            .collect();
    }
    each_nested(body, &mut flatten_block);
}

fn each_nested(body: &mut [Stmt], f: &mut dyn FnMut(&mut Vec<Stmt>)) {
    for s in body {
        match s {
            Stmt::If { then, els, .. } => {
                f(then);
                f(els);
            }
            Stmt::Loop(body) | Stmt::Contract(_, body) => f(body),
            Stmt::Switch { cases, default, .. } => {
                cases.iter_mut().for_each(|(_, body)| f(body));
                f(default);
            }
            _ => {}
        }
    }
}

pub fn is_in(body: &[Stmt]) -> bool {
    body.iter().any(|s| match s {
        Stmt::Contract(..) => true,
        Stmt::If { then, els, .. } => is_in(then) || is_in(els),
        Stmt::Loop(b) => is_in(b),
        Stmt::Switch { cases, default, .. } => {
            cases.iter().any(|(_, b)| is_in(b)) || is_in(default)
        }
        _ => false,
    })
}

pub fn first_location(body: &[Stmt]) -> String {
    let here = body.iter().find_map(|s| match s {
        Stmt::Eval(Rvalue::Builtin(Builtin::SetLoc, args, _)) => match args.as_slice() {
            [Operand::Const(Const::Str(loc))] => Some(loc.clone()),
            _ => None,
        },
        Stmt::Loop(b) | Stmt::Contract(_, b) => {
            Some(first_location(b)).filter(|loc| !loc.is_empty())
        }
        _ => None,
    });
    here.unwrap_or_default()
}
