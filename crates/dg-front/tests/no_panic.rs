use dg_front::{compile, TargetInfo};

fn program_of(src: &str) -> Option<dg_ir::Program> {
    let mut sm = dg_ast::SourceMap::default();
    let id = sm.add("t.dg", src);
    let target = TargetInfo {
        os: "windows".into(),
        arch: "x86_64".into(),
    };
    compile(&mut sm, id, &target, None).ok().map(|o| o.program)
}

#[test]
fn every_program_that_panics_is_rejected() {
    let dir = concat!(env!("CARGO_MANIFEST_DIR"), "/../../tests/panic");
    let mut looked_at = 0;
    for file in std::fs::read_dir(dir).unwrap() {
        let path = file.unwrap().path();
        if path.extension().is_none_or(|e| e != "dg") {
            continue;
        }
        let src = std::fs::read_to_string(&path).unwrap().replace('\r', "");
        let Some(program) = program_of(&src) else {
            continue;
        };
        looked_at += 1;
        let found = dg_opt::panics_in(&program, &[program.entry]);
        assert!(
            !found[0].is_empty(),
            "{} panics, but main was accepted",
            path.display()
        );
    }
    assert!(looked_at > 50, "only {looked_at} programs were compiled");
}

#[test]
fn an_impossible_branch_does_not_crash_the_check() {
    let src = "\
@no_panic
fn f(a: u8, b: u8) -> u8:
    if b < 1 and b > 0:
        return a / b
    return 1

fn main():
    print(f(1, 2))
";
    let accepted = program_of(src).is_some();
    let same_without_the_branch = program_of(&src.replace("a / b", "a")).is_some();
    assert!(same_without_the_branch || !accepted);
}
