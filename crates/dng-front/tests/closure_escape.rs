use dng_ast::{Severity, SourceMap};
use dng_front::{compile, Output, TargetInfo};
use dng_ir::{FmtPart, Func, Program, Rvalue, Stmt, Ty};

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

fn rvalues(body: &[Stmt], out: &mut Vec<Rvalue>) {
    for s in body {
        match s {
            Stmt::Assign(_, rv) | Stmt::Eval(rv) => out.push(rv.clone()),
            Stmt::If { then, els, .. } => {
                rvalues(then, out);
                rvalues(els, out);
            }
            Stmt::Loop(b) => rvalues(b, out),
            _ => {}
        }
    }
}

const MK: &str = "fn mk(n: int) -> fn(int) -> int:
    return fn(x: int): x + n

";

#[test]
fn escaping_closure_lowering() {
    let p = ok(&format!(
        "{MK}fn main():
    let f = mk(2)
    print(f(1))
"
    ));
    // `mk` builds a heap closure (CloNew) whose capture is a value, returns it
    let m = func(&p, "mk");
    assert!(
        matches!(&m.ret, Ty::Clo(ps, r) if ps.len() == 1 && **r == Ty::Int(dng_ir::IntTy::I64))
    );
    let mut rvs = vec![];
    rvalues(&m.body, &mut rvs);
    assert!(rvs
        .iter()
        .any(|r| matches!(r, Rvalue::CloNew(_, caps) if caps.len() == 1)));
    // the lambda body still sees its capture as `Ref(int)`
    let l = func(&p, "mk.lambda0");
    assert!(
        matches!(&l.locals[l.captures[0]].ty, Ty::Ref(t) if **t == Ty::Int(dng_ir::IntTy::I64))
    );
    // main calls through CallFn on the Clo local and drops it
    let mut rvs = vec![];
    rvalues(&func(&p, "main").body, &mut rvs);
    assert!(rvs.iter().any(|r| matches!(r, Rvalue::CallFn(..))));
}

#[test]
fn plain_fn_param_keeps_borrowed_closure() {
    // a direct lambda argument to a plain `fn` parameter stays a by-reference `Closure`; a stored
    // closure passed there becomes a `CloView`
    let p = ok("fn apply(f: fn(int) -> int) -> int:
    return f(1)

fn main():
    let k = 3
    let g = fn(x: int): x + k
    print(apply(fn(x): x * k), apply(g))
");
    let mut rvs = vec![];
    rvalues(&func(&p, "main").body, &mut rvs);
    assert!(rvs.iter().any(|r| matches!(r, Rvalue::Closure(..))));
    assert!(rvs.iter().any(|r| matches!(r, Rvalue::CloNew(..))));
    assert!(rvs.iter().any(|r| matches!(r, Rvalue::CloView(..))));
}

#[test]
fn closure_forms_accepted() {
    ok(&format!(
        "{MK}struct H:
    f: fn(int) -> int

fn main():
    let h = H(f=mk(1))
    let fs = [mk(1), mk(2)]
    print(h.f(1), fs[0](2))
    let s = fn(x: int): x
    print(s(3))
"
    ));
    // owned fn param: the closure is moved in
    ok("fn run(f: owned fn() -> int) -> int:
    return f()

fn main():
    print(run(fn(): 5))
");
}

#[test]
fn closure_errors() {
    fails(
        "fn main():\n    var n = 0\n    let f = fn():\n        n = 1\n    f()\n",
        "closure chỉ được đọc biến `n` bắt từ bên ngoài",
        4,
    );
    fails(
        &format!("{MK}fn main():\n    let g = mk(1)\n    print(g)\n"),
        "không in được giá trị kiểu `fn(int) -> int`",
        6,
    );
    fails(
        &format!("{MK}fn main():\n    let a = mk(1)\n    let b = mk(2)\n    print(a == b)\n"),
        "không dùng được cho kiểu `fn(int) -> int`",
        7,
    );
    // a borrowed `fn` parameter is only called or passed on
    fails(
        "fn apply(f: fn(int) -> int) -> int:\n    let g = f\n    return 0\n",
        "giá trị hàm chỉ được gọi hoặc truyền thẳng vào tham số kiểu `fn`",
        2,
    );
    fails(
        "fn keep(f: fn(int) -> int) -> fn(int) -> int:\n    return fn(x: int): f(x)\n",
        "không bắt được tham số kiểu `fn`",
        2,
    );
    // the old checks on direct lambda arguments still hold
    let run = "fn run(f: fn()):\n    f()\n\n";
    fails(
        &format!("{run}fn main():\n    var n = 0\n    run(fn():\n        n = 1\n    )\n"),
        "closure chỉ được đọc biến `n` bắt từ bên ngoài",
        7,
    );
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
        "fn apply(f: fn(int) -> int) -> int:\n    return f(1)\n\nfn main():\n    print(apply(fn(a): \"s\"))\n",
        "sai kiểu trả về",
        5,
    );
}

#[test]
fn spawn_send_rules() {
    let head =
        "import std.thread\n\nfn mk(n: int) -> fn(int) -> int:\n    return fn(x: int): x + n\n\n";
    // a `let`-bound closure over Send values is Send
    ok(&format!(
        "{head}fn main():\n    let base = [1, 2]\n    let f = fn(): base.len()\n    let r = thread.scope(fn(s):\n        let h = s.spawn(f)\n        return h.join()\n    )\n    print(r)\n"
    ));
    // a closure over a closure of unknown origin is not
    fails(
        &format!("{head}fn main():\n    let g = mk(1)\n    let f = fn(): g(1)\n    thread.scope(fn(s):\n        s.spawn(f)\n    )\n"),
        "không thỏa `Send`",
        10,
    );
}

#[test]
fn nested_format_spec_lowering() {
    let p = ok(
        "fn main():\n    let w = 6\n    let p = 2\n    print(f\"{3.14159:>{w}.{p}}|{7:*^{w}}\")\n",
    );
    let mut rvs = vec![];
    rvalues(&func(&p, "main").body, &mut rvs);
    let dyns: Vec<_> = rvs
        .iter()
        .filter_map(|r| match r {
            Rvalue::Format(parts) => Some(parts),
            _ => None,
        })
        .flatten()
        .filter_map(|part| match part {
            FmtPart::SpecDyn(_, _, _, w, p) => Some((w.is_some(), p.is_some())),
            _ => None,
        })
        .collect();
    assert_eq!(dyns, vec![(true, true), (true, false)]);
    // the range checks (negative / too large) are emitted as panics before the Format
    fails(
        "fn main():\n    let w = 3\n    print(f\"{5:>{w}.{w}}\")\n",
        "precision (`.N`) chỉ dùng cho số thực",
        3,
    );
    fails("fn main():\n    print(f\"{5:>{\"a\"}}\")\n", "", 2);
}
