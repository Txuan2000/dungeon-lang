use dg_ast::{Severity, SourceMap};
use dg_front::{compile, compile_tests, Output, TargetInfo};
use dg_ir::{Const, FmtPart, Rvalue, Stmt};

fn target() -> TargetInfo {
    TargetInfo {
        os: "linux".into(),
        arch: "x86_64".into(),
    }
}

fn tests(src: &str) -> (SourceMap, Result<Output, Vec<dg_ast::Diag>>) {
    let mut sm = SourceMap::default();
    let f = sm.add("t.dg", src);
    let r = compile_tests(&mut sm, f, &target(), None);
    (sm, r)
}

fn fails(src: &str, msg: &str, line: usize) {
    let (sm, r) = tests(src);
    let ds = match r {
        Ok(_) => panic!("expected error `{msg}`, compiled fine:\n{src}"),
        Err(ds) => ds,
    };
    let all: String = ds.iter().map(|d| d.render(&sm)).collect();
    assert!(
        ds.iter().any(|d| d.severity == Severity::Error
            && d.msg.contains(msg)
            && sm.line_col(d.span.file, d.span.lo).0 == line),
        "expected `{msg}` at line {line}, got:\n{all}"
    );
}

/// Literal text of every panic message format in `body` (recursively).
fn panics(body: &[Stmt], out: &mut Vec<String>) {
    for s in body {
        match s {
            Stmt::Assign(_, Rvalue::Format(ps)) => out.push(
                ps.iter()
                    .map(|p| match p {
                        FmtPart::Lit(s) => s.clone(),
                        _ => "{}".into(),
                    })
                    .collect(),
            ),
            Stmt::Eval(Rvalue::Builtin(dg_ir::Builtin::Panic, a, _)) => {
                if let Some(dg_ir::Operand::Const(Const::Str(m))) = a.first() {
                    out.push(m.clone());
                }
            }
            Stmt::If { then, els, .. } => {
                panics(then, out);
                panics(els, out);
            }
            _ => {}
        }
    }
}

const SRC: &str = "fn add(a: int, b: int) -> int:
    return a + b

@test
fn adds():
    assert_eq(add(1, 2), 3)
    assert_eq(\"a\", \"a\")

@test
fn checks():
    assert(add(1, 1) == 2)
    assert(true, f\"sai {add(0, 0)}\")
";

#[test]
fn tests_listed_and_asserts_lowered() {
    let (sm, r) = tests(SRC);
    let out =
        r.unwrap_or_else(|ds| panic!("{}", ds.iter().map(|d| d.render(&sm)).collect::<String>()));
    let p = out.program;
    dg_ir::validate::validate(&p).unwrap_or_else(|e| panic!("invalid IR: {e:?}"));
    let names: Vec<&str> = p.tests.iter().map(|(n, _)| n.as_str()).collect();
    assert_eq!(names, ["adds", "checks"]);
    assert_eq!(p.entry, p.tests[0].1);
    assert_eq!(p.funcs[p.tests[1].1].name, "checks");
    let mut m = vec![];
    panics(&p.funcs[p.tests[0].1].body, &mut m);
    assert_eq!(
        m,
        [
            "assert_eq thất bại: {} != {}",
            "assert_eq thất bại: {} != {}"
        ]
    );
    let mut m = vec![];
    panics(&p.funcs[p.tests[1].1].body, &mut m);
    assert!(m.contains(&"assert thất bại".to_string()), "{m:?}");
    assert!(m.contains(&"assert thất bại: {}".to_string()), "{m:?}");
    // a normal build accepts `@test` fns and leaves `tests` empty
    let mut sm = SourceMap::default();
    let f = sm.add("t.dg", format!("{SRC}\nfn main():\n    print(add(1, 2))\n"));
    let p = compile(&mut sm, f, &target(), None).ok().unwrap().program;
    assert!(p.tests.is_empty());
    assert_eq!(p.funcs[p.entry].name, "main");
}

#[test]
fn test_mode_errors() {
    fails("fn main():\n    print(1)\n", "không có hàm `@test` nào", 1);
    fails(
        "@test\nfn t(x: int):\n    assert(x == 1)\n",
        "hàm `@test` phải có dạng `fn tên():`",
        2,
    );
    fails(
        "@test\nfn t() -> int:\n    return 1\n",
        "hàm `@test` phải có dạng `fn tên():`",
        2,
    );
    fails(
        "@test\nfn t():\n    assert_eq(1, \"a\")\n",
        "`assert_eq` cần hai đối số cùng kiểu",
        3,
    );
    fails(
        "@test\nfn t():\n    assert_eq([fn(x: int): x], [fn(x: int): x])\n",
        "không dùng được cho kiểu `list[fn(int) -> int]`",
        3,
    );
    fails("@test\nfn t():\n    assert(1)\n", "kiểu không khớp", 3);
    fails(
        "@test\nfn t():\n    assert()\n",
        "`assert` nhận 1 hoặc 2 đối số",
        3,
    );
    // main is optional, but must still be well-formed when present
    fails(
        "fn main(x: int):\n    print(x)\n\n@test\nfn t():\n    assert(true)\n",
        "hàm `main` phải có dạng",
        1,
    );
}

#[test]
fn unsafe_block_spans() {
    let src = "fn a() -> int:
    unsafe:
        print(1)
    return 1

fn run(f: fn()):
    f()

fn main():
    run(fn():
        unsafe:
            print(2)
    )
    when os == \"windows\":
        unsafe:
            print(3)
";
    let mut sm = SourceMap::default();
    let f = sm.add("t.dg", src);
    let out = compile(&mut sm, f, &target(), None).ok().unwrap();
    let lines: Vec<usize> = out
        .unsafe_blocks
        .iter()
        .map(|s| sm.line_col(s.file, s.lo).0)
        .collect();
    assert_eq!(lines, [2, 11, 15]);
    assert!(src[out.unsafe_blocks[0].lo as usize..].starts_with("unsafe:"));
}
