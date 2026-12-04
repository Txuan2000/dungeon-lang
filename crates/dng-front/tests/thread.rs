use dng_ast::{Severity, SourceMap};
use dng_front::{compile, Output, TargetInfo};
use dng_ir::{Builtin, Func, Program, Rvalue, Stmt, Ty};

fn run_on(src: &str, arch: &str) -> (SourceMap, Result<Output, Vec<dng_ast::Diag>>) {
    let mut sm = SourceMap::default();
    let f = sm.add("t.dng", src);
    let t = TargetInfo {
        os: "linux".into(),
        arch: arch.into(),
    };
    let r = compile(&mut sm, f, &t, None);
    (sm, r)
}

fn ok(src: &str) -> Program {
    let (sm, r) = run_on(src, "x86_64");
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

fn fails_on(src: &str, msg: &str, line: usize, arch: &str) {
    let (sm, r) = run_on(src, arch);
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

fn fails(src: &str, msg: &str, line: usize) {
    fails_on(src, msg, line, "x86_64")
}

fn func<'a>(p: &'a Program, name: &str) -> &'a Func {
    p.funcs.iter().find(|f| f.name == name).unwrap_or_else(|| {
        panic!(
            "no fn {name}: {:?}",
            p.funcs.iter().map(|f| &f.name).collect::<Vec<_>>()
        )
    })
}

fn builtins(body: &[Stmt], out: &mut Vec<(Builtin, usize)>) {
    for s in body {
        match s {
            Stmt::Assign(_, Rvalue::Builtin(b, a, _)) | Stmt::Eval(Rvalue::Builtin(b, a, _)) => {
                out.push((*b, a.len()))
            }
            Stmt::If { then, els, .. } => {
                builtins(then, out);
                builtins(els, out);
            }
            Stmt::Loop(b) => builtins(b, out),
            _ => {}
        }
    }
}

fn has(p: &Program, f: &str, b: Builtin) -> bool {
    let mut v = vec![];
    builtins(&func(p, f).body, &mut v);
    v.iter().any(|(x, _)| *x == b)
}

const H: &str = "import std.thread\n\n";

#[test]
fn example_08_lowering() {
    let src = std::fs::read_to_string(format!(
        "{}/../../examples/08_concurrency.dng",
        env!("CARGO_MANIFEST_DIR")
    ))
    .unwrap();
    let p = ok(&src);
    assert!(has(&p, "sum_parallel", Builtin::ListSlice));
    assert!(has(&p, "sum_parallel", Builtin::ThreadScope));
    let body = func(&p, "sum_parallel.lambda0");
    assert_eq!(body.locals[body.params[0]].ty, Ty::Scope);
    assert!(body.captures.len() == 2, "left, right");
    assert!(has(&p, "sum_parallel.lambda0", Builtin::ScopeSpawn));
    assert!(has(&p, "sum_parallel.lambda0", Builtin::JoinWait));
    let t = func(&p, "sum_parallel.lambda0.lambda0");
    assert!(t.params.is_empty());
    assert_eq!(t.locals[t.captures[0]].name, "left");
    assert!(has(&p, "main", Builtin::ChannelNew));
    assert!(has(&p, "main.lambda0", Builtin::ChannelRecv));
    assert!(has(&p, "main.lambda0.lambda0", Builtin::ChannelSend));
}

#[test]
fn thread_api() {
    let p = ok(&format!(
        "{H}fn total(h: thread.JoinHandle[int]) -> int:
    return h.join()

fn feed(tx: thread.Sender[str], n: int):
    tx.send(f\"{{n}}\")

fn drain(rx: thread.Receiver[str]) -> int:
    var n = 0
    while true:
        match rx.try_recv():
            Some(s) => n += s.len()
            None => break
    return n

fn main():
    let (tx, rx) = thread.channel()
    let xs = [1, 2, 3]
    let r = thread.scope(fn(s):
        let h = s.spawn(fn(): xs.slice(1, 3).len())
        s.spawn(fn(): feed(tx, 7))
        return total(h)
    )
    print(r, drain(rx))
"
    ));
    assert!(has(&p, "drain", Builtin::ChannelTryRecv));
    // `send` moves a local
    fails(
        &format!("{H}fn main():\n    let (tx, rx) = thread.channel[str]()\n    let m = \"a\"\n    tx.send(m)\n    print(m)\n"),
        "đã bị move",
        7,
    );
}

#[test]
fn scope_restrictions() {
    let msg = "`thread.Scope` chỉ dùng để gọi `.spawn` trong thân `thread.scope`";
    fails(
        &format!("{H}fn main():\n    thread.scope(fn(s):\n        let t = s\n    )\n"),
        msg,
        5,
    );
    fails(
        &format!("{H}fn main():\n    thread.scope(fn(s):\n        s.spawn(fn(): s.spawn(fn(): 1))\n    )\n"),
        msg,
        5,
    );
    fails(
        &format!("{H}fn go(s: thread.Scope):\n    s.spawn(fn(): 1)\n\nfn main():\n    thread.scope(fn(s):\n        go(s)\n    )\n"),
        msg,
        8,
    );
    // captured variables must outlive the scope
    fails(
        &format!("{H}fn main():\n    thread.scope(fn(s):\n        let xs = [1]\n        s.spawn(fn(): xs.len())\n    )\n"),
        "thread không được mượn biến `xs` khai báo bên trong thân `thread.scope`",
        6,
    );
    fails(
        &format!("{H}fn run(body: fn(thread.Scope)):\n    thread.scope(body)\n\nfn main():\n    run(fn(s):\n        let xs = [1]\n        s.spawn(fn(): xs.len())\n    )\n"),
        "thread không được mượn biến `xs`",
        9,
    );
    fails(
        &format!("{H}fn main():\n    let h = thread.scope(fn(s):\n        return s.spawn(fn(): 1)\n    )\n"),
        "`thread.JoinHandle` không được trả ra khỏi thân `thread.scope`",
        4,
    );
}

#[test]
fn send_checks() {
    let msg = "không thỏa `Send` nên không chuyển sang thread khác được";
    fails(
        &format!("{H}fn main():\n    let p = null_ptr[int]()\n    thread.scope(fn(s):\n        s.spawn(fn(): p.is_null())\n    )\n"),
        "kiểu `ptr[int]` không thỏa `Send`",
        6,
    );
    fails(
        &format!("{H}fn main():\n    let (tx, rx) = thread.channel[ptr[int]]()\n"),
        msg,
        4,
    );
    fails(
        &format!("{H}fn main():\n    thread.scope(fn(s):\n        s.spawn(fn(): null_ptr[u8]())\n    )\n"),
        msg,
        5,
    );
    fails(
        &format!("{H}fn go(f: fn() -> int):\n    thread.scope(fn(s):\n        s.spawn(f)\n    )\n"),
        "kiểu `fn() -> int` không thỏa `Send`",
        5,
    );
    fails(
        &format!("{H}struct P:\n    p: ptr[int]\n\nfn main():\n    let (tx, rx) = thread.channel[list[P]]()\n"),
        "kiểu `list[P]` không thỏa `Send`",
        7,
    );
}

#[test]
fn imports_and_types() {
    fails_on(
        "import std.thread\n\nfn main():\n    print(1)\n",
        "`std.thread` không có trên wasm32",
        1,
        "wasm32",
    );
    fails(
        &format!("{H}fn f(x: thread.Foo):\n    print(1)\n"),
        "không tìm thấy kiểu `thread.Foo`",
        3,
    );
    fails(
        "fn main():\n    let xs = [1, 2]\n    let s: str = xs.slice(0, 1)\n",
        "kiểu không khớp",
        3,
    );
}

#[test]
fn thread_values_not_printable() {
    let chan = "let (tx, rx) = thread.channel[int]()";
    for (stmt, ty) in [
        ("print(tx)", "thread.Sender[int]"),
        ("print(rx)", "thread.Receiver[int]"),
        ("let s = f\"{rx}\"", "thread.Receiver[int]"),
        ("let s = f\"{tx:>5}\"", "thread.Sender[int]"),
        (
            "let h = thread.scope(fn(s):\n        let h = s.spawn(fn(): 1)\n        print(h)\n    )",
            "thread.JoinHandle[int]",
        ),
    ] {
        let (sm, r) = run_on(&format!("{H}fn main():\n    {chan}\n    {stmt}\n"), "x86_64");
        let all: String = r
            .err()
            .unwrap_or_else(|| panic!("`{stmt}` compiled"))
            .iter()
            .map(|d| d.render(&sm))
            .collect();
        assert!(
            all.contains(&format!("không in được giá trị kiểu `{ty}`")),
            "{stmt}: {all}"
        );
    }
}
