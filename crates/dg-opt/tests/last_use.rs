use dg_front::TargetInfo;
use dg_ir::{Func, IntTy, Local, Operand, Place, Program, Rvalue, Stmt, Ty};

fn compiled(src: &str) -> Program {
    let mut sm = dg_ast::SourceMap::default();
    let id = sm.add("t.dg", src);
    let target = TargetInfo {
        os: "windows".into(),
        arch: "x86_64".into(),
    };
    match dg_front::compile(&mut sm, id, &target, None) {
        Ok(out) => out.program,
        Err(errors) => panic!(
            "{}",
            errors.iter().map(|e| e.render(&sm)).collect::<String>()
        ),
    }
}

fn copies(p: &Program, name: &str) -> usize {
    fn count(b: &[Stmt]) -> usize {
        b.iter()
            .map(|s| match s {
                Stmt::Assign(_, Rvalue::Clone(_)) => 1,
                Stmt::If { then, els, .. } => count(then) + count(els),
                Stmt::Loop(b) | Stmt::Contract(_, b) => count(b),
                Stmt::Switch { cases, default, .. } => {
                    count(default) + cases.iter().map(|c| count(&c.1)).sum::<usize>()
                }
                _ => 0,
            })
            .sum()
    }
    let f = p.funcs.iter().find(|f| f.name == name).expect(name);
    count(&f.body)
}

fn copies_left(f: &str) -> usize {
    let mut p = compiled(&format!("{f}\nfn main():\n    print(0)\n"));
    dg_opt::move_last_uses(&mut p);
    dg_ir::validate::validate(&p).expect("valid IR");
    copies(&p, "f")
}

#[test]
fn the_last_use_moves() {
    for f in [
        "fn f(a: owned list[str]) -> list[list[str]]:\n    return [a]\n",
        "fn f(a: owned list[str], all: inout list[list[str]]):\n    all.push(a)\n",
        "fn f() -> dict[str, list[str]]:\n    var d: dict[str, list[str]] = {}\n    for i in range(3):\n        let row = [f\"{i}\"]\n        d[\"k\"] = row\n    return d\n",
        "fn f(a: owned list[str], c: bool) -> list[list[str]]:\n    if c:\n        return [a]\n    return [a, [\"x\"]]\n",
        "fn f(a: owned list[str]) -> list[list[str]]:\n    let n = a.len()\n    print(n)\n    return [a]\n",
    ] {
        assert_eq!(copies_left(f), 0, "{f}");
    }
}

#[test]
fn a_value_needed_later_is_still_copied() {
    for (f, kept) in [
        ("fn f(a: owned list[str]) -> list[list[str]]:\n    return [a, a]\n", 1),
        ("fn f(a: owned list[str], all: inout list[list[str]]) -> int:\n    all.push(a)\n    return a.len()\n", 1),
        ("fn f(a: owned list[str]) -> list[list[str]]:\n    var all: list[list[str]] = []\n    for i in range(3):\n        all.push(a)\n    return all\n", 1),
        ("fn f(a: owned list[str]) -> list[list[str]]:\n    let n = fn(): a.len()\n    let all = [a]\n    print(n())\n    return all\n", 1),
        ("ref struct V:\n    r: ref str\n\nfn first(a: list[str]) -> ref str:\n    return a[0]\n\nfn v(a: list[str]) -> V:\n    return V(r=first(a))\n\nfn f(a: owned list[str]) -> int:\n    let w = v(a)\n    let all = [a]\n    return w.r.len() + all.len()\n", 1),
        ("fn f(a: list[str]) -> list[list[str]]:\n    return [a]\n", 1),
    ] {
        assert_eq!(copies_left(f), kept, "{f}");
    }
}

#[test]
fn a_shared_cell_keeps_its_owner_until_the_end_of_the_scope() {
    let f = "struct H:\n    cell: Rc[int]\n\nfn f(h: owned H) -> int:\n    let w = h.cell.downgrade()\n    print([h].len())\n    return 1 if w.upgrade().is_some() else 0\n";
    assert!(copies_left(f) >= 1);
}

#[test]
fn a_raw_pointer_into_the_buffer_keeps_the_copy() {
    let f = "fn f(a: owned list[int]) -> int:\n    var n = 0\n    unsafe:\n        let p = a.as_ptr()\n        let all = [a]\n        n = all.len()\n    return n\n";
    assert_eq!(copies_left(f), 1);
}

#[test]
fn a_local_with_a_shallow_alias_keeps_the_copy() {
    let list = Ty::List(Box::new(Ty::Int(IntTy::I64)));
    let local = |x| Place::Local(x);
    let read = |x| Rvalue::Use(Operand::Copy(Place::Local(x)));
    let mut p = compiled("fn main():\n    print(0)\n");
    for (aliased, kept) in [(false, 0), (true, 1)] {
        let mut body = vec![
            Stmt::Assign(local(0), Rvalue::List(Ty::Int(IntTy::I64), vec![])),
            Stmt::Assign(local(1), read(0)),
            Stmt::Assign(local(2), Rvalue::Clone(local(0))),
            Stmt::Drop(local(2)),
            Stmt::Drop(local(0)),
        ];
        if !aliased {
            body.remove(1);
        }
        p.funcs.push(Func {
            name: format!("made{kept}"),
            params: vec![],
            ret: Ty::Unit,
            locals: vec![
                Local {
                    name: "x".into(),
                    ty: list.clone()
                };
                3
            ],
            body,
            extern_c: None,
            c_abi: false,
            c_varargs: false,
            captures: vec![],
            read_only: vec![],
        });
        dg_opt::move_last_uses(&mut p);
        assert_eq!(copies(&p, &format!("made{kept}")), kept);
    }
}
