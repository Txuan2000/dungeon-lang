#[test]
fn a_breakpoint_on_the_first_statement_is_not_the_function_entry() {
    let src = "fn twice(x: int) -> int:\n    return x * 2\n\nfn main():\n    let k = twice(2)\n    let f = fn(y: int) -> int: y * k\n    print(f(3))\n";
    let mut sm = dg_ast::SourceMap::default();
    let id = sm.add("t.dg", src);
    let t = dg_front::TargetInfo {
        os: std::env::consts::OS.to_string(),
        arch: std::env::consts::ARCH.to_string(),
    };
    let out = dg_front::compile(&mut sm, id, &t, None).unwrap_or_else(|_| panic!("compile"));
    let c = dg_cgen::emit_c_with_lines(&out.program, "/src", false);
    let lines: Vec<&str> = c.lines().collect();
    let entry_line = |function: &str| {
        let enter = format!("    DG_BT_ENTER(\"{function}\");");
        let at = lines.iter().position(|l| *l == enter).expect(function);
        lines[at - 1].to_string()
    };
    assert_eq!(entry_line("twice"), "#line 1 \"/src/t.dg\"");
    assert_eq!(entry_line("main"), "#line 4 \"/src/t.dg\"");
    assert_eq!(entry_line("main.lambda0"), "#line 6 \"/src/t.dg\"");
}

#[test]
fn bounds_checks_of_one_statement_run_from_left_to_right() {
    let src = "fn joined(xs: list[str], i: int, j: int) -> str:\n    return xs[i] + xs[j]\n\nfn main():\n    var ys = [1, 2]\n    let big = 9223372036854775807\n    ys[ys.len() - 1] = big + ys.len()\n    print(joined([\"a\"], 1, 3), ys)\n";
    let mut sm = dg_ast::SourceMap::default();
    let id = sm.add("t.dg", src);
    let t = dg_front::TargetInfo {
        os: std::env::consts::OS.to_string(),
        arch: std::env::consts::ARCH.to_string(),
    };
    let out = dg_front::compile(&mut sm, id, &t, None).unwrap_or_else(|_| panic!("compile"));
    let c = dg_cgen::emit_c(&out.program);
    let join = c
        .lines()
        .find(|l| l.contains("dg_str_concat(") && l.contains("t.dg:2:"))
        .expect("joined");
    let (checks, call) = join.split_once("dg_str_concat(").unwrap();
    assert_eq!(checks.matches("(void)&").count(), 2, "{join}");
    let operands = call.rsplit_once(", \"t.dg:2:").unwrap().0;
    let (left, right) = operands.split_once("], ").unwrap();
    let place = |operand: &str| {
        checks
            .find(&format!("(void)&{operand}"))
            .expect("checked first")
    };
    assert!(place(&format!("{left}]")) < place(right), "{join}");
    let store = c
        .lines()
        .find(|l| l.contains("dg_idx(") && l.contains("t.dg:7:"))
        .expect("store");
    let (value, target) = store
        .rsplit_once("; ")
        .unwrap()
        .0
        .rsplit_once("; ")
        .unwrap();
    assert!(value.contains("__typeof__("), "{store}");
    assert!(target.contains("dg_idx("), "{store}");
}
