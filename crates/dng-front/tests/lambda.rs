use dng_ast::{Severity, SourceMap};
use dng_front::{compile, Output, TargetInfo};
use dng_ir::{Func, Program, Rvalue, Stmt, Ty};

fn run(src: &str) -> (SourceMap, Result<Output, Vec<dng_ast::Diag>>) {
    let mut sm = SourceMap::default();
    let f = sm.add("t.dng", src);
    let t = TargetInfo {
        os: "linux".into(),
        arch: "x86_64".into(),
    };
    let r = compile(&mut sm, f, &t, None);
    (sm, r)
}

fn ok(src: &str) -> Program {
    let (sm, r) = run(src);
    match r {
        Ok(o) => {
            if let Err(e) = dng_ir::validate::validate(&o.program) {
                panic!("invalid IR: {e:?}");
            }
            o.program
        }
        Err(ds) => panic!("{}", ds.iter().map(|d| d.render(&sm)).collect::<String>()),
    }
}

/// Source must fail with a diagnostic containing `msg`, at 1-based `line`.
fn fails(src: &str, msg: &str, line: usize) {
    let (sm, r) = run(src);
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

fn func<'a>(p: &'a Program, name: &str) -> &'a Func {
    p.funcs.iter().find(|f| f.name == name).unwrap_or_else(|| {
        panic!(
            "no fn {name}: {:?}",
            p.funcs.iter().map(|f| &f.name).collect::<Vec<_>>()
        )
    })
}

/// Every rvalue in a body (recursively).
fn rvalues(body: &[Stmt], out: &mut Vec<Rvalue>) {
    for s in body {
        match s {
            Stmt::Assign(_, rv) | Stmt::Eval(rv) => out.push(rv.clone()),
            Stmt::If { then, els, .. } => {
                rvalues(then, out);
                rvalues(els, out);
            }
            Stmt::Loop(b) => rvalues(b, out),
            Stmt::Switch { cases, default, .. } => {
                for (_, b) in cases {
                    rvalues(b, out);
                }
                rvalues(default, out);
            }
            _ => {}
        }
    }
}

const MAP: &str = "fn map[T, U](xs: list[T], f: fn(T) -> U) -> list[U]:
    var out: list[U] = []
    for x in xs:
        out.push(f(x))
    return out
";

#[test]
fn closure_lowering() {
    let src = format!(
        "{MAP}
fn main():
    let k = 3
    let names = [\"a\", \"bb\"]
    let ys = map([1, 2], fn(x): x * k)
    let ls = map(names, fn(s):
        return s.len() + k
    )
    print(ys, ls)
"
    );
    let p = ok(&src);
    // the lambda: param x by value, one capture `k` as Ref(int)
    let l0 = func(&p, "main.lambda0");
    assert_eq!(l0.params.len(), 1);
    assert_eq!(l0.locals[l0.params[0]].ty, Ty::Int(dng_ir::IntTy::I64));
    assert_eq!(l0.captures.len(), 1);
    assert_eq!(l0.locals[l0.captures[0]].name, "k");
    assert!(
        matches!(&l0.locals[l0.captures[0]].ty, Ty::Ref(t) if **t == Ty::Int(dng_ir::IntTy::I64))
    );
    // non-Copy params are borrows
    let l1 = func(&p, "main.lambda1");
    assert!(matches!(&l1.locals[l1.params[0]].ty, Ty::Ref(t) if **t == Ty::Str));
    // main builds closures, map[int, int] calls through CallFn
    let mut rvs = vec![];
    rvalues(&func(&p, "main").body, &mut rvs);
    let closures: Vec<_> = rvs
        .iter()
        .filter_map(|r| match r {
            Rvalue::Closure(f, caps) => Some((p.funcs[*f].name.clone(), caps.len())),
            _ => None,
        })
        .collect();
    assert_eq!(
        closures,
        vec![
            ("main.lambda0".to_string(), 1),
            ("main.lambda1".to_string(), 1)
        ]
    );
    let m = func(&p, "map[int, int]");
    let fty = &m.locals[m.params[1]].ty;
    assert!(matches!(fty, Ty::Fn(ps, r) if ps.len() == 1 && **r == Ty::Int(dng_ir::IntTy::I64)));
    let mut rvs = vec![];
    rvalues(&m.body, &mut rvs);
    assert!(rvs
        .iter()
        .any(|r| matches!(r, Rvalue::CallFn(_, a) if a.len() == 1)));
    let m = func(&p, "map[str, int]");
    assert!(matches!(&m.locals[m.params[1]].ty, Ty::Fn(ps, _) if matches!(ps[0], Ty::Ref(_))));
}

#[test]
fn nested_lambdas_capture_through() {
    let src = "fn apply(f: fn() -> int) -> int:
    return f()

fn twice(x: int, f: fn(int) -> int) -> int:
    return f(f(x))

fn main():
    let base = 10
    let r = apply(fn():
        let inner = 1
        return apply(fn(): base + inner)
    )
    print(r, twice(1, fn(v): v + base))
";
    let p = ok(src);
    let outer = func(&p, "main.lambda0");
    let inner = func(&p, "main.lambda0.lambda0");
    let cap = |f: &Func| -> Vec<String> {
        f.captures
            .iter()
            .map(|&l| f.locals[l].name.clone())
            .collect()
    };
    assert_eq!(cap(outer), vec!["base"]);
    assert_eq!(cap(inner), vec!["base", "inner"]);
    assert_eq!(func(&p, "main.lambda1").captures.len(), 1);
    // a fn value passed straight on to another `fn` parameter
    ok("fn apply(f: fn(int) -> int) -> int:\n    return f(1)\n\nfn relay(g: fn(int) -> int) -> int:\n    return apply(g)\n\nfn main():\n    print(relay(fn(x): x + 1))\n");
}

#[test]
fn lambda_forms_and_inference() {
    // unit-returning lambdas, explicit param types, captured value cloned into `owned`
    ok("fn each(xs: list[str], f: fn(str)):
    for x in xs:
        f(x)

fn keep(s: owned str) -> int:
    return s.len()

fn main():
    let tag = \"x\"
    each([\"a\"], fn(s: str): print(s, tag))
    each([\"a\"], fn(s):
        let n = keep(tag)
        print(n)
    )
");
    // no return in the block form = unit
    ok("fn run(f: fn()):\n    f()\n\nfn main():\n    run(fn():\n        print(1)\n    )\n");
}

#[test]
fn lambda_errors() {
    let esc = "giá trị hàm chỉ được gọi hoặc truyền thẳng vào tham số kiểu `fn`";
    // escaping closures (2026-12-04, approved): storing a lambda is allowed now
    ok("fn main():\n    let f = fn(x): x * 2\n    print(f(3))\n");
    fails(
        "fn apply(f: fn(int) -> int) -> int:\n    let g = f\n    return 0\n",
        esc,
        2,
    );
    fails(
        "fn apply(f: fn(int) -> int) -> int:\n    print(f)\n    return 0\n",
        esc,
        2,
    );
    fails(
        "fn id(x: int) -> int:\n    return x\n\nfn main():\n    print(id(fn(): 1))\n",
        "kiểu không khớp: cần `int`, nhận `fn() -> _`",
        5,
    );
    // fn values in lists / return types are allowed now; a wrong return value is still an error
    ok("fn main():\n    let xs: list[fn(int)] = []\n    print(xs.len())\n");
    fails(
        "fn mk() -> fn(int):\n    return 1\n\nfn main():\n    print(1)\n",
        "sai kiểu trả về: hàm trả `fn(int)`",
        2,
    );
    let ro = "closure chỉ được đọc biến `n` bắt từ bên ngoài";
    let run = "fn run(f: fn()):\n    f()\n\n";
    fails(
        &format!("{run}fn main():\n    var n = 0\n    run(fn():\n        n = 1\n    )\n"),
        ro,
        7,
    );
    fails(
        &format!("{run}fn main():\n    var n = [1]\n    run(fn(): n.push(2))\n"),
        ro,
        6,
    );
    fails(
        &format!("{run}fn bump(x: inout list[int]):\n    x.push(1)\n\nfn main():\n    var n = [1]\n    run(fn():\n        run(fn(): bump(n))\n    )\n"),
        ro,
        10,
    );
    // exclusivity: the lambda reads `x` while `x` is passed `inout`
    fails(
        "fn f(x: inout list[int], g: fn() -> int):\n    x.push(g())\n\nfn main():\n    var x = [1]\n    f(x, fn(): x.len())\n",
        "đang được mượn sửa",
        6,
    );
    fails(
        "fn apply(f: fn(int) -> int) -> int:\n    return f(1)\n\nfn main():\n    print(apply(fn(a, b): a))\n",
        "lambda có 2 tham số",
        5,
    );
    fails(
        "fn apply(f: fn(int) -> int) -> int:\n    return f(1)\n\nfn main():\n    print(apply(fn(a):\n        print(a)\n    ))\n",
        "lambda có thể kết thúc mà không trả về `int`",
        5,
    );
    fails(
        "fn apply(f: fn(int) -> int) -> int:\n    return f(1)\n\nfn main():\n    print(apply(fn(a): \"s\"))\n",
        "sai kiểu trả về",
        5,
    );
}
