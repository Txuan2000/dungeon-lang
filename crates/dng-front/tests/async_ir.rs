//! async/await (5.5) at the IR level: the front end marks async functions, `asynclower` turns
//! them into constructor + poll function and the result still validates.
use dng_ast::SourceMap;
use dng_front::{compile, TargetInfo};
use dng_ir::{validate::async_out, Builtin, Program, Rvalue, Stmt, Ty};

fn ok(src: &str) -> Program {
    let mut sm = SourceMap::default();
    let f = sm.add("t.dng", src);
    let t = TargetInfo {
        os: "linux".into(),
        arch: "x86_64".into(),
    };
    match compile(&mut sm, f, &t, None) {
        Ok(o) => {
            dng_ir::validate::validate(&o.program).unwrap_or_else(|e| panic!("invalid IR: {e:?}"));
            o.program
        }
        Err(ds) => panic!("{}", ds.iter().map(|d| d.render(&sm)).collect::<String>()),
    }
}

fn has_builtin(stmts: &[Stmt], b: Builtin) -> bool {
    stmts.iter().any(|s| match s {
        Stmt::Assign(_, Rvalue::Builtin(x, ..)) | Stmt::Eval(Rvalue::Builtin(x, ..)) => *x == b,
        Stmt::If { then, els, .. } => has_builtin(then, b) || has_builtin(els, b),
        Stmt::Loop(body) => has_builtin(body, b),
        Stmt::Switch { cases, default, .. } => {
            cases.iter().any(|(_, c)| has_builtin(c, b)) || has_builtin(default, b)
        }
        _ => false,
    })
}

const SRC: &str = "import std.task

async fn double(x: int) -> int:
    await task.sleep_ms(1)
    return x * 2

async fn main():
    let r = await task.group(fn(g):
        let a = g.spawn(double(4))
        return a
    )
    print(await r)
";

#[test]
fn front_end_marks_async_functions_and_futures() {
    let p = ok(SRC);
    let double = p.funcs.iter().find(|f| f.name == "double").unwrap();
    assert_eq!(async_out(double), Some(Ty::Int(dng_ir::IntTy::I64)));
    assert!(matches!(double.ret, Ty::Receiver(_)));
    assert!(has_builtin(&double.body, Builtin::Await));
    assert!(has_builtin(&double.body, Builtin::Sleep));
    let main = &p.funcs[p.entry];
    assert_eq!(async_out(main), Some(Ty::Unit)); // unit future: Receiver[u8] + marker
    assert!(has_builtin(&main.body, Builtin::TaskGroup));
}

#[test]
fn lowering_gives_constructor_and_poll_and_validates() {
    let mut p = ok(SRC);
    let before = p.funcs.len();
    dng_ir::asynclower::lower(&mut p);
    dng_ir::validate::validate(&p).unwrap_or_else(|e| panic!("invalid lowered IR: {e:?}"));
    // 2 async fns -> 2 polls, plus the `main` entry wrapper
    assert_eq!(p.funcs.len(), before + 3);
    assert!(p.funcs.iter().all(|f| async_out(f).is_none()));
    assert!(p.funcs[p.entry].ret == Ty::Unit);
    let polls: Vec<_> = p
        .funcs
        .iter()
        .filter(|f| {
            f.ret == Ty::Bool && f.params.is_empty() && f.name == "double"
                || f.name == "main" && f.ret == Ty::Bool
        })
        .collect();
    assert_eq!(polls.len(), 2);
    assert!(polls.iter().all(|f| !f.captures.is_empty()));
    assert!(has_builtin(&p.funcs[p.entry].body, Builtin::RunLoop));
}
