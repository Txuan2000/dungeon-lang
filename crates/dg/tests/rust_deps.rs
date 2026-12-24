mod common;

use std::path::Path;
use std::process::{Command, Output};

const FILES: [(&str, &str); 4] = [
    ("src/main.dg", include_str!("fixtures/rust/src/main.dg")),
    (
        "shapes/Cargo.toml",
        include_str!("fixtures/rust/shapes/Cargo.toml"),
    ),
    (
        "shapes/Cargo.lock",
        include_str!("fixtures/rust/shapes/Cargo.lock"),
    ),
    (
        "shapes/src/lib.rs",
        include_str!("fixtures/rust/shapes/src/lib.rs"),
    ),
];

fn project(name: &str, manifest_tail: &str) -> common::TmpDir {
    let d = common::TmpDir::new(&std::env::temp_dir(), "rustdep_", name);
    for (path, text) in FILES {
        std::fs::create_dir_all(d.join(path).parent().unwrap()).unwrap();
        std::fs::write(d.join(path), text).unwrap();
    }
    let head = "[package]\nname = \"app\"\n[c-deps.shapes]\npath = \"shapes\"\ncargo = true\n";
    std::fs::write(d.join("dg.toml"), format!("{head}{manifest_tail}")).unwrap();
    d
}

fn dg(dir: &Path, args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_dg"))
        .args(args)
        .current_dir(dir)
        .output()
        .unwrap()
}

fn text(b: &[u8]) -> String {
    String::from_utf8_lossy(b).replace("\r\n", "\n")
}

fn runs_everywhere(dir: &Path) {
    for backend in [&[][..], &["--release"], &["--backend", "c"]] {
        let o = dg(dir, &[&["run"], backend].concat());
        let err = text(&o.stderr);
        let missing = err.contains("rustup target add") || err.contains("cargo install cbindgen");
        if missing && std::env::var("DG_TEST_RUST").is_err() {
            eprintln!("SKIPPED rust_deps: {err}");
            return;
        }
        assert!(o.status.success(), "{backend:?}: {err}");
        let want = include_str!("fixtures/rust/expected.out").replace("\r\n", "\n");
        assert_eq!(text(&o.stdout), want, "{backend:?}");
    }
}

#[test]
fn a_crate_with_its_own_header() {
    let tail = "include = [\".\"]\n[permissions.shapes]\nrun = [\"cargo\"]\n";
    let d = project("header", tail);
    let header = include_str!("fixtures/rust/shapes.h");
    std::fs::write(d.join("shapes/shapes.h"), header).unwrap();
    runs_everywhere(&d);
}

#[test]
fn cbindgen_writes_the_header() {
    let tail = "[permissions.shapes]\nrun = [\"cargo\", \"cbindgen\"]\n";
    runs_everywhere(&project("cbindgen", tail));
}

#[test]
fn cargo_needs_a_grant() {
    let d = project("no_table", "");
    let err = text(&dg(&d, &["build"]).stderr);
    assert!(err.contains("[permissions.shapes]"), "{err}");
    let d = project("no_cargo", "[permissions.shapes]\nread = [\"src\"]\n");
    let err = text(&dg(&d, &["build"]).stderr);
    assert!(err.contains("toàn quyền của bạn"), "{err}");
    assert!(!d.join("build/rust").exists());
}
