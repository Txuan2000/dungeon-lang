use dg_ast::*;
use dg_parse::parse_file;

fn parse(src: &str) -> Result<Module, String> {
    let mut sm = SourceMap::default();
    let f = sm.add("test.dg", src);
    let mut id = 0;
    parse_file(f, src, &mut id).map_err(|ds| {
        ds.iter()
            .map(|d| d.render(&sm))
            .collect::<Vec<_>>()
            .join("\n")
    })
}

fn ok(src: &str) -> Module {
    parse(src).unwrap_or_else(|e| panic!("unexpected errors:\n{e}"))
}

/// Errors as (line, msg, help), rendered output printed for eyeballing.
fn errs(src: &str) -> Vec<(usize, String, String)> {
    let mut sm = SourceMap::default();
    let f = sm.add("test.dg", src);
    let mut id = 0;
    let ds = parse_file(f, src, &mut id).expect_err("expected errors");
    ds.iter()
        .map(|d| {
            println!("{}", d.render(&sm));
            (
                sm.line_col(f, d.span.lo).0,
                d.msg.clone(),
                d.help.clone().unwrap_or_default(),
            )
        })
        .collect()
}

fn first_fn(m: &Module) -> &FnDecl {
    m.items
        .iter()
        .find_map(|i| {
            if let ItemKind::Fn(f) = &i.kind {
                Some(f)
            } else {
                None
            }
        })
        .unwrap()
}
fn body(m: &Module) -> &[Stmt] {
    &first_fn(m).body.as_ref().unwrap().stmts
}
fn expr_of(src: &str) -> Expr {
    let m = ok(&format!("fn main():\n    {src}\n"));
    match &body(&m)[0].kind {
        StmtKind::Expr(e) => e.clone(),
        k => panic!("{k:?}"),
    }
}
/// Compact s-expression form of an expression.
fn sx(e: &Expr) -> String {
    match &e.kind {
        ExprKind::Lit(Lit::Int(v)) => v.to_string(),
        ExprKind::Lit(l) => format!("{l:?}"),
        ExprKind::Name(n) => n.clone(),
        ExprKind::Binary(op, a, b) => format!("({op:?} {} {})", sx(a), sx(b)),
        ExprKind::Unary(op, a) => format!("({op:?} {})", sx(a)),
        ExprKind::Field(a, n) => format!("{}.{n}", sx(a)),
        ExprKind::Call { callee, args } => {
            format!(
                "{}({})",
                sx(callee),
                args.iter()
                    .map(|a| sx(&a.value))
                    .collect::<Vec<_>>()
                    .join(" ")
            )
        }
        ExprKind::Index(a, i) => format!("{}[{}]", sx(a), sx(i)),
        ExprKind::Try(a) => format!("{}?", sx(a)),
        ExprKind::Await(a) => format!("(await {})", sx(a)),
        k => format!("{k:?}"),
    }
}

#[test]
fn all_examples_parse() {
    let dir = concat!(env!("CARGO_MANIFEST_DIR"), "/../../examples");
    let mut n = 0;
    for e in std::fs::read_dir(dir).unwrap() {
        let p = e.unwrap().path();
        if p.extension().is_some_and(|x| x == "dg") {
            let src = std::fs::read_to_string(&p).unwrap();
            if let Err(e) = parse(&src) {
                panic!("{}:\n{e}", p.display());
            }
            n += 1;
        }
    }
    assert!(n >= 10);
}

#[test]
fn example_shapes() {
    let src = std::fs::read_to_string(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../examples/08_concurrency.dg"
    ))
    .unwrap();
    let m = ok(&src);
    let ItemKind::Fn(f) = &m.items[2].kind else {
        panic!()
    };
    // return thread.scope(fn(s): <3-stmt block>)
    // spec form: `let (left, right) = xs.split_half()` then the return
    let StmtKind::Return(Some(e)) = &f.body.as_ref().unwrap().stmts[1].kind else {
        panic!()
    };
    let ExprKind::Call { args, .. } = &e.kind else {
        panic!()
    };
    let ExprKind::Lambda { params, body, .. } = &args[0].value.kind else {
        panic!()
    };
    assert_eq!(params[0].name, "s");
    assert!(params[0].ty.is_none());
    assert_eq!(body.stmts.len(), 3);

    let src = std::fs::read_to_string(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../examples/09_ffi_c.dg"
    ))
    .unwrap();
    let m = ok(&src);
    let ItemKind::Import(i) = &m.items[0].kind else {
        panic!()
    };
    assert_eq!(
        (i.kind.clone(), i.path.clone()),
        (ImportKind::C, vec!["raylib.h".to_string()])
    );
    assert_eq!(m.items[1].attrs[0].name, "safe");

    let src = std::fs::read_to_string(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../examples/10_when_target.dg"
    ))
    .unwrap();
    let m = ok(&src);
    let ItemKind::When { items, .. } = &m.items[0].kind else {
        panic!()
    };
    assert_eq!(items.len(), 1);
    assert_eq!(m.items[2].attrs[0].name, "export_python");
}

#[test]
fn unique_ids_and_next_id() {
    let src = "fn main():\n    let x = 1 + 2\n    print(x)\n";
    let mut id = 100;
    parse_file(0, src, &mut id).unwrap();
    // Stmt x2, Pat x1, Expr: 1, 2, +, print, x, call = 6
    assert_eq!(id, 109);
}

#[test]
fn indentation_edge_cases() {
    let src = "\
# leading comment

fn f(x: int) -> int:
    if x > 0:
        if x > 1:
            while true:
                    # odd comment indentation is fine
                break

            return 2
    # comment at block level
    return 0
fn g():
    let a = 1";
    let m = ok(src);
    assert_eq!(m.items.len(), 2);
    let ItemKind::Fn(f) = &m.items[0].kind else {
        panic!()
    };
    let stmts = &f.body.as_ref().unwrap().stmts;
    assert_eq!(stmts.len(), 2); // if + return 0 (dedent 3 levels at once)
    let StmtKind::If { branches, .. } = &stmts[0].kind else {
        panic!()
    };
    let StmtKind::If {
        branches: inner, ..
    } = &branches[0].1.stmts[0].kind
    else {
        panic!()
    };
    assert_eq!(inner[0].1.stmts.len(), 2); // while + return 2
                                           // EOF without trailing newline inside nested block dedents cleanly
    ok("fn main():\n    if true:\n        print(1)");
    // CRLF line endings
    ok("fn main():\r\n    print(1)\r\n\r\n    print(2)\r\n");
}

#[test]
fn match_arms() {
    let m = ok("fn f(c: Cmd):\n    match c:\n        Heal(n) => p.hp += n\n        Shape.Empty => return\n        -1 => break\n        (a, _) =>\n            print(a)\n            print(a)\n        Quit => print(1)\n");
    let StmtKind::Match { arms, .. } = &body(&m)[0].kind else {
        panic!()
    };
    assert_eq!(arms.len(), 5);
    assert!(matches!(arms[0].pat.kind, PatKind::Variant { .. }));
    assert!(matches!(
        arms[0].body.stmts[0].kind,
        StmtKind::Assign {
            op: AssignOp::Add,
            ..
        }
    ));
    assert!(matches!(&arms[1].pat.kind, PatKind::Path(p) if p.len() == 2));
    assert!(matches!(arms[2].pat.kind, PatKind::Lit(Lit::NegInt(1))));
    assert!(matches!(&arms[3].pat.kind, PatKind::Tuple(ps) if matches!(ps[1].kind, PatKind::Wild)));
    assert_eq!(arms[3].body.stmts.len(), 2);
    assert!(matches!(&arms[4].pat.kind, PatKind::Ident(n) if n == "Quit"));
}

#[test]
fn decls() {
    let m = ok("\
import std.fs as f
import py \"numpy\" as np
trait Area:
    fn area(self) -> float
struct Pair[T: Ord + Eq, U]:
    a: T
    b: list[(U, fs.Error)]
impl Area for Shape:
    @inline
    fn area(inout self, x: owned int, y: inout list[int]) -> ():
        return
@extern(\"dg_x\")
fn ext(a: str) -> int
async fn g():
    await h()
");
    let ItemKind::Import(i) = &m.items[0].kind else {
        panic!()
    };
    assert_eq!((i.path.len(), i.alias.as_deref()), (2, Some("f")));
    let ItemKind::Import(i) = &m.items[1].kind else {
        panic!()
    };
    assert_eq!(
        (i.kind.clone(), i.alias.as_deref()),
        (ImportKind::Py, Some("np"))
    );
    let ItemKind::Trait(t) = &m.items[2].kind else {
        panic!()
    };
    assert!(t.methods[0].body.is_none());
    let ItemKind::Struct(s) = &m.items[3].kind else {
        panic!()
    };
    assert_eq!(s.generics[0].bounds.len(), 2);
    let ItemKind::Impl(im) = &m.items[4].kind else {
        panic!()
    };
    assert!(im.trait_.is_some());
    assert_eq!(im.methods[0].attrs[0].name, "inline");
    let ItemKind::Fn(f) = &im.methods[0].kind else {
        panic!()
    };
    let modes: Vec<_> = f.params.iter().map(|p| p.mode).collect();
    assert_eq!(
        modes,
        [ParamMode::Inout, ParamMode::Owned, ParamMode::Inout]
    );
    assert!(matches!(&f.ret, Some(TypeExpr::Tuple { elems, .. }) if elems.is_empty()));
    let ItemKind::Fn(f) = &m.items[5].kind else {
        panic!()
    };
    assert!(f.body.is_none());
    let ItemKind::Fn(f) = &m.items[6].kind else {
        panic!()
    };
    assert!(f.is_async);
}

#[test]
fn statements() {
    let m = ok("fn main():\n    let (a, b) = t\n    var x: int = 0\n    xs[0] = 1\n    if a:\n        x = 1\n    elif b:\n        x = 2\n    else:\n        x = 3\n    when os == \"linux\":\n        x %= 2\n    for i in range(0, 3):\n        continue\n");
    let s = body(&m);
    assert!(matches!(
        &s[0].kind,
        StmtKind::Let {
            mutable: false,
            pat: Pat {
                kind: PatKind::Tuple(_),
                ..
            },
            ..
        }
    ));
    assert!(matches!(
        &s[1].kind,
        StmtKind::Let {
            mutable: true,
            ty: Some(_),
            ..
        }
    ));
    assert!(matches!(
        &s[2].kind,
        StmtKind::Assign {
            target: Expr {
                kind: ExprKind::Index(..),
                ..
            },
            ..
        }
    ));
    assert!(matches!(&s[3].kind, StmtKind::If { branches, else_: Some(_) } if branches.len() == 2));
    assert!(matches!(&s[4].kind, StmtKind::When { .. }));
    assert!(matches!(&s[5].kind, StmtKind::For { .. }));
}

#[test]
fn precedence() {
    assert_eq!(sx(&expr_of("1 + 2 * 3 - 4")), "(Sub (Add 1 (Mul 2 3)) 4)");
    assert_eq!(
        sx(&expr_of("a or b and not c == d")),
        "(Or a (And b (Not (Eq c d))))"
    );
    assert_eq!(
        sx(&expr_of("a | b ^ c & d << 1 + 2")),
        "(BitOr a (BitXor b (BitAnd c (Shl d (Add 1 2)))))"
    );
    assert_eq!(sx(&expr_of("-x.abs() * 2")), "(Mul (Neg x.abs()) 2)");
    assert_eq!(sx(&expr_of("f(a)?.b[1]")), "f(a)?.b[1]");
    assert_eq!(sx(&expr_of("await f() + 1")), "(Add (await f()) 1)");
    assert_eq!(sx(&expr_of("(a + b) * c")), "(Mul (Add a b) c)");
    assert_eq!(sx(&expr_of("a < b + 1")), "(Lt a (Add b 1))");
    let e = expr_of("P(name=\"x\", hp=0x1_0)");
    let ExprKind::Call { args, .. } = &e.kind else {
        panic!()
    };
    assert_eq!(args[0].name.as_deref(), Some("name"));
    assert!(matches!(args[1].value.kind, ExprKind::Lit(Lit::Int(16))));
}

#[test]
fn literals() {
    assert!(matches!(
        expr_of("0b1010").kind,
        ExprKind::Lit(Lit::Int(10))
    ));
    assert!(matches!(
        expr_of("1_000_000").kind,
        ExprKind::Lit(Lit::Int(1000000))
    ));
    assert!(matches!(expr_of("1.5e3").kind, ExprKind::Lit(Lit::Float(f)) if f == 1500.0));
    assert!(
        matches!(&expr_of(r#""a\n\t\\\"\u{1F600}\0""#).kind, ExprKind::Lit(Lit::Str(s)) if s == "a\n\t\\\"\u{1F600}\0")
    );
    assert!(matches!(
        expr_of(r"'\n'").kind,
        ExprKind::Lit(Lit::Char('\n'))
    ));
    assert!(matches!(expr_of("'ệ'").kind, ExprKind::Lit(Lit::Char('ệ'))));
    assert!(matches!(&expr_of("tên_biến").kind, ExprKind::Name(n) if n == "tên_biến"));
    assert!(matches!(&expr_of("(1,)").kind, ExprKind::Tuple(v) if v.len() == 1));
    assert!(matches!(&expr_of("()").kind, ExprKind::Tuple(v) if v.is_empty()));
    assert!(matches!(&expr_of("[1,\n        2,\n]").kind, ExprKind::List(v) if v.len() == 2));
}

#[test]
fn fstrings() {
    let src = "fn main():\n    print(f\"a {{b}} {x + 1}: {p.name}!\")\n";
    let m = ok(src);
    let StmtKind::Expr(call) = &body(&m)[0].kind else {
        panic!()
    };
    let ExprKind::Call { args, .. } = &call.kind else {
        panic!()
    };
    let ExprKind::FStr(parts) = &args[0].value.kind else {
        panic!()
    };
    assert_eq!(parts.len(), 5);
    assert!(matches!(&parts[0], FPart::Lit(s) if s == "a {b} "));
    let FPart::Expr(e) = &parts[1] else { panic!() };
    assert_eq!(sx(e), "(Add x 1)");
    // absolute span of `x + 1`
    assert_eq!(&src[e.span.lo as usize..e.span.hi as usize], "x + 1");
    assert!(matches!(&parts[2], FPart::Lit(s) if s == ": "));
    let FPart::Expr(e) = &parts[3] else { panic!() };
    assert_eq!(&src[e.span.lo as usize..e.span.hi as usize], "p.name");
    assert!(matches!(&parts[4], FPart::Lit(s) if s == "!"));
    // error inside {} points into the string
    let e = errs("fn main():\n    print(f\"{x +}\")\n");
    assert_eq!(e[0].0, 2);
    // nested format specs (2026-12-04, approved) are accepted now
    ok("fn main():\n    print(f\"{x:{w}}\")\n");
    has(&errs("fn main():\n    print(f\"{x\")\n"), 2, "thiếu `}`");
    has(&errs("fn main():\n    print(f\"{:>5}\")\n"), 2, "trống");
}

#[test]
fn lambdas() {
    let m = ok("fn main():\n    let f = fn(x): x * 2\n    let g = fn(a, b: int):\n        return a + b\n    h(fn(s):\n        s.go()\n        if s:\n            s.x()\n    , 1)\n    print(1)\n");
    let s = body(&m);
    assert_eq!(s.len(), 4);
    let StmtKind::Expr(call) = &s[2].kind else {
        panic!()
    };
    let ExprKind::Call { args, .. } = &call.kind else {
        panic!()
    };
    assert_eq!(args.len(), 2);
    let ExprKind::Lambda { body, .. } = &args[0].value.kind else {
        panic!()
    };
    assert_eq!(body.stmts.len(), 2);
    // body closed by `)` on the same line as the last statement
    ok("fn main():\n    h(fn(s):\n        s.go())\n    print(1)\n");
}

#[test]
fn fn_types() {
    let m = ok("fn map[T, U](xs: list[T], f: fn(T) -> U, g: fn(int, str), n: int) -> list[U]:\n    return []\n");
    let ps = &first_fn(&m).params;
    let Some(TypeExpr::Fn { params, ret, .. }) = &ps[1].ty else {
        panic!("{:?}", ps[1].ty)
    };
    assert_eq!(params.len(), 1);
    assert!(ret.is_some());
    let Some(TypeExpr::Fn { params, ret, .. }) = &ps[2].ty else {
        panic!()
    };
    assert_eq!(params.len(), 2);
    assert!(ret.is_none());
    assert!(matches!(&ps[3].ty, Some(TypeExpr::Named { .. })));
}

#[test]
fn send_closure_types_and_generic_trait_syntax() {
    let m = ok(
        "fn a(f: owned fn(int) -> int + Send, g: fn(int)) -> fn() + Send:
    return f
",
    );
    let ps = &first_fn(&m).params;
    assert!(matches!(&ps[0].ty, Some(TypeExpr::Fn { send: true, .. })));
    assert!(matches!(&ps[1].ty, Some(TypeExpr::Fn { send: false, .. })));
    assert!(matches!(
        &first_fn(&m).ret,
        Some(TypeExpr::Fn { send: true, .. })
    ));
    // `+ Send` binds to the nearest `fn`; parentheses move it outward
    let m = ok("fn a() -> fn() -> fn() + Send:
    return 1
");
    let Some(TypeExpr::Fn { send, ret, .. }) = &first_fn(&m).ret else {
        panic!()
    };
    assert!(!send);
    assert!(matches!(
        ret.as_deref(),
        Some(TypeExpr::Fn { send: true, .. })
    ));
    let m = ok("trait From[T]:
    fn from(x: T) -> Self

impl From[int] for M:
    fn from(x: int) -> M:
        return M()

fn f[U: From[int]](n: int) -> U:
    return U.from(n)
");
    let ItemKind::Trait(t) = &m.items[0].kind else {
        panic!()
    };
    assert_eq!(t.generics.len(), 1);
    let ItemKind::Impl(i) = &m.items[1].kind else {
        panic!()
    };
    assert!(matches!(&i.trait_, Some(TypeExpr::Named { args, .. }) if args.len() == 1));
}

// ------------------------------------------------------------ errors

fn has(e: &[(usize, String, String)], line: usize, needle: &str) {
    assert!(
        e.iter()
            .any(|(l, m, h)| *l == line && (m.contains(needle) || h.contains(needle))),
        "no error at line {line} containing {needle:?}: {e:#?}"
    );
}

#[test]
fn err_tab() {
    has(&errs("fn main():\n\tprint(1)\n"), 2, "4 dấu cách");
}
#[test]
fn err_bad_indent() {
    has(
        &errs("fn main():\n    if x:\n      print(1)\n"),
        3,
        "bội số của 4",
    );
    let e = errs("fn main():\n        if x:\n            a()\n    b()\n");
    has(&e, 4, "không khớp");
    assert_eq!(e.len(), 1, "no cascade");
    has(
        &errs("fn main():\n    a()\n        b()\n"),
        3,
        "thụt lề không mong đợi",
    );
    has(&errs("fn main():\nprint(1)\n"), 2, "khối thụt lề");
}
#[test]
fn err_def_class() {
    let e = errs("def f(x: int):\n    pass\n\nclass Foo:\n    x: int\n");
    has(&e, 1, "dùng `fn`");
    has(&e, 4, "struct");
    has(&errs("async def f():\n    g()\n"), 1, "async fn");
}

#[test]
fn pass_and_if_expr_parse() {
    ok("fn f(x: int) -> int:\n    if x < 0:\n        pass\n    elif x == 0:\n        pass\n    else:\n        pass\n    while false:\n        pass\n    match x:\n        0 => pass\n        _ =>\n            pass\n    let y = 1 if x > 0 else 2 if x == 0 else 3\n    let d = {\"a\": 1} if x > 0 else {\"b\": 2}\n    return y\n");
}
#[test]
fn err_braces() {
    let e = errs("fn main() {\n    print(1)\n}\nfn g():\n    if x {\n        y()\n    }\n");
    has(&e, 1, "`:`");
    has(&e, 5, "thụt");
    assert_eq!(e.len(), 2, "closing braces should not add noise");
}
#[test]
fn err_semicolon() {
    has(
        &errs("fn main():\n    let x = 1;\n    print(x);\n"),
        2,
        "`;`",
    );
    has(
        &errs("fn main():\n    let x = 1;\n    print(x);\n"),
        3,
        "`;`",
    );
}
#[test]
fn err_let_mut() {
    has(&errs("fn main():\n    let mut x = 0\n"), 2, "dùng `var`");
}
#[test]
fn err_ampersand() {
    let e = errs("fn f(s: &str, t: &mut Player):\n    g(&x)\n");
    has(&e, 1, "inout");
    has(&e, 2, "&");
    assert_eq!(e.len(), 3);
}
#[test]
fn err_else_if() {
    has(
        &errs("fn main():\n    if a:\n        x()\n    else if b:\n        y()\n"),
        4,
        "elif",
    );
}
#[test]
fn err_rust_and_python_habits() {
    has(
        &errs("fn f() -> Vec<int>:\n    return []\n"),
        1,
        "list[int]",
    );
    has(
        &errs("fn f(x: Option<Vec<int>>):\n    return\n"),
        1,
        "ngoặc vuông",
    );
    has(&errs("fn f<'a>(x: str):\n    return\n"), 1, "lifetime");
    has(&errs("fn main():\n    let x = null\n"), 2, "None");
    has(
        &errs("fn main():\n    try:\n        f()\n    except E:\n        g()\n"),
        2,
        "Result",
    );
    has(&errs("fn main():\n    raise Error(\"x\")\n"), 2, "Err(");
    has(
        &errs("fn main():\n    println!(\"x\")\n    let v = vec![1]\n"),
        2,
        "macro",
    );
    has(
        &errs("fn main():\n    println!(\"x\")\n    let v = vec![1]\n"),
        3,
        "[...]",
    );
    has(&errs("fn main():\n    go f()\n"), 2, "goroutine");
    has(&errs("fn f(x):\n    return\n"), 1, "tham số `x` thiếu kiểu");
    has(&errs("print(1)\n"), 1, "fn main()");
    has(&errs("fn main():\n    if !x:\n        y()\n"), 2, "not");
    has(&errs("fn main():\n    print(\"abc)\n"), 2, "chưa đóng");
}
#[test]
fn err_recovery_reports_several() {
    let e = errs("fn a():\n    let mut x = 1\n    if x {\n        y()\n    }\n    z = 1;\nfn b(q):\n    def c():\n        pass\n");
    let lines: Vec<usize> = e.iter().map(|x| x.0).collect();
    for l in [2, 3, 6, 7, 8] {
        assert!(lines.contains(&l), "line {l} missing: {e:#?}");
    }
}

#[test]
fn no_panic_on_truncated_or_mangled_input() {
    let dir = concat!(env!("CARGO_MANIFEST_DIR"), "/../../examples");
    let mut corpus = vec![NEW_SYNTAX.to_string()];
    for e in std::fs::read_dir(dir).unwrap() {
        let p = e.unwrap().path();
        if p.extension().is_some_and(|x| x == "dg") {
            corpus.push(std::fs::read_to_string(&p).unwrap());
        }
    }
    ok(NEW_SYNTAX);
    for src in &corpus {
        // Every position for small files; ~600 evenly spread positions for big ones (quadratic cost).
        let step = (src.len() / 600).max(1);
        for (i, _) in src.char_indices().step_by(step) {
            let mut id = 0;
            let _ = parse_file(0, &src[..i], &mut id);
            // drop one char: unbalanced brackets, broken indentation, cut strings
            let mangled = format!(
                "{}{}",
                &src[..i],
                src[i..].chars().skip(1).collect::<String>()
            );
            let _ = parse_file(0, &mangled, &mut id);
        }
    }
}

/// Dict + f-string spec + triple strings + tuple fields, valid as a whole (also fuzz corpus).
const NEW_SYNTAX: &str = r#"fn main():
    var d = {"a": 1, "b": 2,}
    let e = {}
    let nested = {
        1: [1, 2],
        2: [{3: 4}],
    }
    let t = ((1, 2), 3)
    print(t.0.1, d["a"])
    print(f"{d["a"]:>5} {name + '!'} {x:08.3f} {{lit}} { {1: 2}[1]:^3}")
    let s = """dòng 1
    dòng "2"\t"""
    print(f"""a
{s:<4}""")
    h(fn(s):
        s.go({1: 2})
    )
"#;

fn let_value(m: &Module, i: usize) -> &Expr {
    match &body(m)[i].kind {
        StmtKind::Let { value, .. } => value,
        k => panic!("{k:?}"),
    }
}

#[test]
fn dicts() {
    let m = ok(NEW_SYNTAX);
    assert!(matches!(&let_value(&m, 0).kind, ExprKind::Dict(v) if v.len() == 2));
    assert!(matches!(&let_value(&m, 1).kind, ExprKind::Dict(v) if v.is_empty()));
    let ExprKind::Dict(v) = &let_value(&m, 2).kind else {
        panic!()
    };
    assert_eq!(v.len(), 2);
    assert!(matches!(&v[1].1.kind, ExprKind::List(l) if matches!(l[0].kind, ExprKind::Dict(_))));
    // `:` at end of line inside a dict is not a lambda block
    let m = ok("fn main():\n    let d = {\n        \"a\":\n            1,\n    }\n    print(d)\n");
    assert!(matches!(&let_value(&m, 0).kind, ExprKind::Dict(v) if v.len() == 1));
    assert_eq!(body(&m).len(), 2);
    // nor inside parens without a `fn(...)` header
    has(&errs("fn main():\n    f(a:\n        1)\n"), 2, "`:`");
    // dict as argument / return value / comparison operand
    ok("fn f() -> dict[str, int]:\n    g({})\n    if d == {}:\n        return {\"x\": 1}\n    for k in {1: 2}:\n        print(k)\n    return {}\n");
    // set literal: targeted error
    has(&errs("fn main():\n    let s = {1, 2}\n"), 2, "set literal");
}

#[test]
fn rust_braces_still_reported() {
    for (src, line) in [
        ("fn f() -> int {\n    return 1\n}\n", 1),
        ("fn f(x: int) {\n    return\n}\n", 1),
        (
            "fn f():\n    if x {\n        y()\n    } else {\n        z()\n    }\n",
            2,
        ),
        ("fn f():\n    unsafe {\n        y()\n    }\n", 2),
        ("fn f():\n    match x {\n        A => 1,\n    }\n", 2),
        ("fn f():\n    while x > 0 {\n        y()\n    }\n", 2),
        ("struct P {\n    x: int,\n}\n", 1),
    ] {
        let e = errs(src);
        has(&e, line, "thụt");
        assert!(e[0].1.contains("`{`"), "{src}: {e:#?}");
    }
}

#[test]
fn fstring_specs_and_nested_quotes() {
    let m = ok(NEW_SYNTAX);
    let StmtKind::Expr(call) = &body(&m)[5].kind else {
        panic!()
    };
    let ExprKind::Call { args, .. } = &call.kind else {
        panic!()
    };
    let ExprKind::FStr(parts) = &args[0].value.kind else {
        panic!()
    };
    let fmts: Vec<_> = parts
        .iter()
        .filter_map(|p| match p {
            FPart::Fmt {
                expr,
                spec,
                spec_span,
            } => Some((
                sx(expr),
                spec.clone(),
                &NEW_SYNTAX[spec_span.lo as usize..spec_span.hi as usize],
            )),
            _ => None,
        })
        .collect();
    assert_eq!(fmts.len(), 3);
    assert_eq!(
        (fmts[0].0.as_str(), fmts[0].1.as_str(), fmts[0].2),
        ("d[Str(\"a\")]", ">5", ">5")
    );
    assert_eq!(fmts[1].1, "08.3f");
    assert_eq!(fmts[2].1, "^3"); // `:` inside the nested dict is not the separator
    assert!(parts
        .iter()
        .any(|p| matches!(p, FPart::Expr(e) if sx(e) == "(Add name Char('!'))")));
    assert!(parts
        .iter()
        .any(|p| matches!(p, FPart::Lit(s) if s.contains("{lit}"))));
    // colon inside a quoted char is not a separator
    let e = expr_of("f\"{c == ':'}\"");
    assert!(matches!(&e.kind, ExprKind::FStr(p) if matches!(p[0], FPart::Expr(_))));
}

#[test]
fn triple_quoted_strings() {
    let m = ok(NEW_SYNTAX);
    let s = let_value(&m, 6);
    assert!(matches!(&s.kind, ExprKind::Lit(Lit::Str(v)) if v == "dòng 1\n    dòng \"2\"\t"));
    assert!(NEW_SYNTAX[s.span.lo as usize..s.span.hi as usize].starts_with("\"\"\"dòng 1"));
    assert!(NEW_SYNTAX[s.span.lo as usize..s.span.hi as usize].ends_with("\\t\"\"\""));
    let StmtKind::Expr(call) = &body(&m)[7].kind else {
        panic!()
    };
    let ExprKind::Call { args, .. } = &call.kind else {
        panic!()
    };
    let ExprKind::FStr(parts) = &args[0].value.kind else {
        panic!()
    };
    assert!(matches!(&parts[0], FPart::Lit(s) if s == "a\n"));
    assert!(matches!(&parts[1], FPart::Fmt { spec, .. } if spec == "<4"));
    // statements after a multi-line string keep normal indentation; CRLF normalised
    let m = ok("fn main():\r\n    let s = \"\"\"x\r\ny\"\"\"\r\n    print(s)\r\n");
    assert!(matches!(&let_value(&m, 0).kind, ExprKind::Lit(Lit::Str(v)) if v == "x\ny"));
    assert_eq!(body(&m).len(), 2);
    assert!(matches!(expr_of("\"\"\"\"\"\"").kind, ExprKind::Lit(Lit::Str(ref v)) if v.is_empty()));
    has(
        &errs("fn main():\n    let s = \"\"\"abc\n    print(s)\n"),
        2,
        "chưa đóng",
    );
}

#[test]
fn tuple_fields() {
    assert_eq!(sx(&expr_of("t.0.1")), "t.0.1");
    assert_eq!(sx(&expr_of("f().1")), "f().1");
    assert!(matches!(expr_of("0.5").kind, ExprKind::Lit(Lit::Float(f)) if f == 0.5));
    let m = ok(NEW_SYNTAX);
    let StmtKind::Expr(call) = &body(&m)[4].kind else {
        panic!()
    };
    let ExprKind::Call { args, .. } = &call.kind else {
        panic!()
    };
    assert_eq!(sx(&args[0].value), "t.0.1");
}

#[test]
fn c_binding_items() {
    let m = ok("\
@c_type(\"Color\")
struct Color:
    r: u8
@c_type(\"Mesh\")
@c_partial
struct Mesh:
    vertexCount: i32
@c_type(\"struct sqlite3\")
struct sqlite3
@extern(\"GetMonitorName\")
fn GetMonitorName(monitor: i32) -> ptr[u8]
const KEY_RIGHT: i32 = 262
const NEG: f32 = -3.5
const RAYWHITE: Color = Color(r=245)
fn main():
    let const = 1
    print(const)
");
    let ItemKind::Struct(s) = &m.items[0].kind else {
        panic!()
    };
    assert_eq!((s.name.as_str(), s.fields.len()), ("Color", 1));
    assert_eq!(m.items[0].attrs[0].name, "c_type");
    let names: Vec<_> = m.items[1].attrs.iter().map(|a| a.name.as_str()).collect();
    assert_eq!(names, ["c_type", "c_partial"]);
    let ItemKind::Struct(s) = &m.items[2].kind else {
        panic!()
    };
    assert!(s.name == "sqlite3" && s.fields.is_empty());
    let ItemKind::Fn(f) = &m.items[3].kind else {
        panic!()
    };
    assert!(f.body.is_none());
    let ItemKind::Const { name, ty, value } = &m.items[4].kind else {
        panic!()
    };
    assert_eq!(name, "KEY_RIGHT");
    assert!(matches!(ty, TypeExpr::Named { path, .. } if path[0] == "i32"));
    assert!(matches!(value.kind, ExprKind::Lit(Lit::Int(262))));
    let ItemKind::Const { value, .. } = &m.items[5].kind else {
        panic!()
    };
    assert!(matches!(value.kind, ExprKind::Unary(UnOp::Neg, _)));
    let ItemKind::Const { value, .. } = &m.items[6].kind else {
        panic!()
    };
    assert_eq!(sx(value), "Color(245)");
    let ItemKind::Fn(f) = &m.items[7].kind else {
        panic!()
    };
    assert_eq!(f.body.as_ref().unwrap().stmts.len(), 2);
    // `const` without a type is a parse error
    has(&errs("const X = 1\n"), 1, "`:`");
}

#[test]
fn array_type_len_arg() {
    let m = ok("fn f(a: array[f32, 4]):\n    print(1)\n");
    let TypeExpr::Named { path, args, .. } = first_fn(&m).params[0].ty.as_ref().unwrap() else {
        panic!()
    };
    assert_eq!(path, &["array"]);
    assert!(matches!(&args[0], TypeExpr::Named { .. }));
    assert!(matches!(&args[1], TypeExpr::Len { value: 4, .. }));
}

#[test]
fn trait_method_attrs_kept() {
    let m = ok(
        "trait T:\n    @safe\n    fn a(self) -> int:\n        return 1\n    fn b(self) -> int\n",
    );
    let ItemKind::Trait(t) = &m.items[0].kind else {
        panic!("not a trait")
    };
    assert_eq!(t.methods[0].attrs.len(), 1);
    assert_eq!(t.methods[0].attrs[0].name, "safe");
    assert!(t.methods[1].attrs.is_empty());
}

#[test]
fn ref_return_type() {
    let m = ok("fn first(xs: list[int]) -> ref int:\n    return xs[0]\n");
    assert!(first_fn(&m).ret_ref);
    let m = ok("fn first(xs: list[int]) -> int:\n    return xs[0]\n");
    assert!(!first_fn(&m).ret_ref);
}

#[test]
fn raw_strings() {
    let src =
        "fn main():\n    let a = r\"a\\nb\"\n    let b = r\"\"\"x\\\n\"y\"\"\"\n    let r = 1\n";
    let dbg = format!("{:?}", parse(src).unwrap());
    assert!(dbg.contains(r#"Str("a\\nb")"#), "{dbg}");
    assert!(dbg.contains(r#"Str("x\\\n\"y")"#), "{dbg}");
    let e = parse("fn main():\n    let a = rf\"x\"\n").unwrap_err();
    assert!(e.contains("chưa được hỗ trợ"), "{e}");
    assert!(parse("fn main():\n    let a = fr\"x\"\n").is_err());
}

#[test]
fn utf8_bom_at_start_is_skipped() {
    let plain = ok("fn main():\n    print(1)\n");
    let bom = ok("\u{feff}fn main():\n    print(1)\n");
    assert_eq!(plain.items.len(), bom.items.len());
    // only at offset 0: a BOM elsewhere is still an invalid character
    assert!(parse("fn main():\n    \u{feff}print(1)\n").is_err());
}

/// `cfn(..)` is a C function pointer type; plain `fn(..)` and an identifier named `cfn` stay what they were.
#[test]
fn cfn_types() {
    let m = ok(
        "fn f(a: cfn(int, str) -> bool, b: cfn(), c: fn(int)) -> cfn(int) -> int:\n    return a\n",
    );
    let f = first_fn(&m);
    let Some(TypeExpr::Fn { params, ret, c, .. }) = &f.params[0].ty else {
        panic!()
    };
    assert!(*c && params.len() == 2 && ret.is_some());
    assert!(
        matches!(&f.params[1].ty, Some(TypeExpr::Fn { c: true, params, .. }) if params.is_empty())
    );
    assert!(matches!(
        &f.params[2].ty,
        Some(TypeExpr::Fn { c: false, .. })
    ));
    assert!(matches!(&f.ret, Some(TypeExpr::Fn { c: true, .. })));
    // `cfn` not followed by `(` is an ordinary type name
    let m = ok("fn g(x: cfn):\n    pass\n");
    assert!(matches!(
        &first_fn(&m).params[0].ty,
        Some(TypeExpr::Named { .. })
    ));
}

#[test]
fn import_cpp_header_and_cpp_as_identifier() {
    let m = ok("import cpp \"x.hpp\" as x\n");
    let ItemKind::Import(i) = &m.items[0].kind else {
        panic!()
    };
    assert_eq!(
        (i.kind.clone(), i.path.clone(), i.alias.clone()),
        (
            ImportKind::Cpp,
            vec!["x.hpp".to_string()],
            Some("x".to_string())
        )
    );
    let m = ok("fn f() -> int:\n    let cpp = 1\n    return cpp\n");
    assert!(matches!(m.items[0].kind, ItemKind::Fn(_)));
}
