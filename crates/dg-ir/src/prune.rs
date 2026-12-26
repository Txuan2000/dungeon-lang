use crate::*;

pub fn prune(p: &mut Program) {
    let mut reached = vec![false; p.funcs.len()];
    let mut todo = vec![p.entry];
    todo.extend(p.tests.iter().chain(&p.exports).map(|(_, f)| *f));
    while let Some(f) = todo.pop() {
        if !std::mem::replace(&mut reached[f], true) {
            each_function(&mut p.funcs[f].body, &mut |g| todo.push(*g));
        }
    }
    let mut kept = 0;
    let renumbered: Vec<FuncId> = reached
        .iter()
        .map(|&r| {
            kept += usize::from(r);
            kept.wrapping_sub(1)
        })
        .collect();
    let mut index = 0;
    p.funcs.retain(|_| {
        index += 1;
        reached[index - 1]
    });
    for f in &mut p.funcs {
        each_function(&mut f.body, &mut |g| *g = renumbered[*g]);
    }
    p.entry = renumbered[p.entry];
    for (_, f) in p.tests.iter_mut().chain(&mut p.exports) {
        *f = renumbered[*f];
    }
}

pub fn each_function(body: &mut [Stmt], visit: &mut dyn FnMut(&mut FuncId)) {
    for s in body {
        match s {
            Stmt::Assign(_, rv) | Stmt::Eval(rv) => {
                if let Rvalue::Call(f, _)
                | Rvalue::Closure(f, _)
                | Rvalue::CloNew(f, _)
                | Rvalue::CFnPtr(f) = rv
                {
                    visit(f);
                }
            }
            Stmt::If { then, els, .. } => {
                each_function(then, visit);
                each_function(els, visit);
            }
            Stmt::Loop(body) | Stmt::Contract(_, body) => each_function(body, visit),
            Stmt::Switch { cases, default, .. } => {
                for (_, body) in cases {
                    each_function(body, visit);
                }
                each_function(default, visit);
            }
            Stmt::Drop(_) | Stmt::Break | Stmt::Continue | Stmt::Return(_) => {}
        }
    }
}
