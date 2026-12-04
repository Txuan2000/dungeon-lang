use dng_ast::SourceMap;

fn analyze(src: &str) -> dng_front::Analysis {
    let mut source_map = SourceMap::default();
    let file = source_map.add("hover.dng", src);
    dng_front::analyze(
        &mut source_map,
        file,
        &dng_front::TargetInfo {
            os: "linux".to_string(),
            arch: "x86_64".to_string(),
        },
        None,
    )
}

fn has_hover(
    src: &str,
    analysis: &dng_front::Analysis,
    source_text: &str,
    hover_text: &str,
) -> bool {
    analysis.hovers.iter().any(|hover| {
        &src[hover.span.lo as usize..hover.span.hi as usize] == source_text
            && hover.text.contains(hover_text)
    })
}

#[test]
fn collects_struct_enum_and_local_hovers() {
    let src = include_str!("../../../examples/03_struct_enum_match.dng");
    let analysis = analyze(src);

    assert!(has_hover(src, &analysis, "hero", "Player"));
    assert!(has_hover(
        src,
        &analysis,
        "apply",
        "fn apply(p: inout Player, cmd: Command) -> bool"
    ));
    assert!(has_hover(src, &analysis, "Heal", "Heal(int)"));
    assert!(analysis.hovers.iter().any(|hover| {
        &src[hover.span.lo as usize..hover.span.hi as usize] == "p.hp"
            && hover.text.contains("field hp: int")
    }));
}

#[test]
fn instantiated_generic_hover_shows_type_arguments() {
    let src = include_str!("../../../examples/06_generics_traits.dng");
    let analysis = analyze(src);

    assert!(has_hover(src, &analysis, "largest", "Shape"));
}

#[test]
fn variant_in_match_pattern() {
    let src = "enum Command:\n    Heal(int)\n    Quit\n\nfn run(c: Command) -> int:\n    match c:\n        Heal(n) => return n\n        Command.Quit => return 0\n\nfn main():\n    print(run(Quit))\n";
    let analysis = analyze(src);
    assert!(has_hover(src, &analysis, "Heal", "Command.Heal(int)"));
    assert!(has_hover(src, &analysis, "Command.Quit", "Command.Quit"));
}

#[test]
fn lambda_parameter_hover() {
    let src = "fn apply(f: fn(int) -> int, x: int) -> int:
    return f(x)

fn main():
    print(apply(fn(n): n + 1, 2))
";
    let analysis = analyze(src);
    assert!(has_hover(src, &analysis, "n", "n: int"));
}
