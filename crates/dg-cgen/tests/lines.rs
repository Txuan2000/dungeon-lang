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
