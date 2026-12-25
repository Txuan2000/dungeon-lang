use dg_parse::parse_file;

const PARSER_STACK: usize = 64 << 20;

fn errors(src: String) -> Vec<String> {
    let parse = move || match parse_file(0, &src, &mut 0) {
        Ok(_) => vec![],
        Err(diags) => diags.into_iter().map(|d| d.msg).collect(),
    };
    let parser = std::thread::Builder::new().stack_size(PARSER_STACK);
    parser.spawn(parse).unwrap().join().unwrap()
}

fn shapes(n: usize) -> Vec<(&'static str, String)> {
    let expr = |e: String| format!("fn main():\n    print({e})\n");
    let around =
        |open: &str, mid: &str, close: &str| format!("{}{mid}{}", open.repeat(n), close.repeat(n));
    let blocks: String = (1..=n).map(|i| "    ".repeat(i) + "if true:\n").collect();
    vec![
        ("parens", expr(around("(", "1", ")"))),
        ("lists", expr(around("[", "1", "]"))),
        ("calls", expr(around("f(", "1", ")"))),
        ("minus", expr(around("-", "1", ""))),
        ("not", expr(around("not ", "true", ""))),
        ("lambdas", expr(around("fn(s): ", "1", ""))),
        ("ternaries", expr(around("0 if a else ", "1", ""))),
        ("sum", expr(around("1 + ", "1", ""))),
        ("ands", expr(around("a and ", "a", ""))),
        ("ors", expr(around("a or ", "a", ""))),
        ("fields", expr(around("", "a", ".b"))),
        ("tries", expr(around("", "a", "?"))),
        ("awaits", expr(format!("await a{}", "?".repeat(n)))),
        (
            "types",
            format!("fn f(x: {}):\n    pass\n", around("list[", "int", "]")),
        ),
        (
            "patterns",
            format!(
                "fn f():\n    match x:\n        {} => pass\n",
                around("Some(", "y", ")")
            ),
        ),
        (
            "elifs",
            format!(
                "fn f():\n    if a:\n        pass\n{}",
                "    elif a:\n        pass\n".repeat(n)
            ),
        ),
        (
            "blocks",
            format!("fn f():\n{blocks}{}pass\n", "    ".repeat(n + 1)),
        ),
        ("fuzz", "\tfn(s):".repeat(n)),
    ]
}

#[test]
fn deep_code_is_one_error_instead_of_a_stack_overflow() {
    for (name, src) in shapes(20_000) {
        if name == "blocks" || name == "fuzz" {
            continue;
        }
        let errs = errors(src);
        assert_eq!(errs.len(), 1, "{name}: {:?}", errs.first());
        assert!(errs[0].contains("quá 500 tầng"), "{name}: {errs:?}");
    }
    for (name, src) in shapes(1_500) {
        assert!(!errors(src).is_empty(), "{name}");
    }
}

#[test]
fn code_below_the_limit_parses() {
    for (name, src) in shapes(480) {
        if name != "fuzz" {
            assert_eq!(errors(src), [""; 0], "{name}");
        }
    }
}

#[test]
fn long_flat_code_is_not_nesting() {
    let items = "a.b + 1, ".repeat(20_000);
    let lines = "    x = a + b * c\n".repeat(20_000);
    let src = format!("fn main():\n    let l = [{items}]\n{lines}");
    assert_eq!(errors(src), [""; 0]);
}
