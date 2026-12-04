//! CLI-level checks that need no zig: `--target js` and `emit-c --release`.
use std::process::Command;

fn dng(args: &[&str]) -> std::process::Output {
    let root = concat!(env!("CARGO_MANIFEST_DIR"), "/../..");
    Command::new(env!("CARGO_BIN_EXE_dng"))
        .args(args)
        .current_dir(root)
        .output()
        .unwrap()
}

#[test]
fn targets_lists_js() {
    assert!(String::from_utf8_lossy(&dng(&["targets"]).stdout).contains("\njs "));
}

#[test]
fn run_target_js() {
    if Command::new("node").arg("--version").output().is_err() {
        return;
    }
    let out = dng(&[
        "run",
        "--target",
        "js",
        "tests/run/13_question_operator.dng",
    ]);
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert_eq!(String::from_utf8_lossy(&out.stdout).trim(), "import std.fs");
}

#[test]
fn emit_c_release_is_optimized() {
    let f = "tests/run/33_dungeon_sim.dng";
    let (d, r) = (dng(&["emit-c", f]), dng(&["emit-c", f, "--release"]));
    assert!(d.status.success() && r.status.success());
    assert_ne!(d.stdout, r.stdout);
}
