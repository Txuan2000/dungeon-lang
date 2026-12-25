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

const WASM_FILES: [(&str, &str); 3] = [
    (
        "shapes/shapes.h",
        "typedef struct { double x, y; } Point;\nPoint shapes_mid(Point a, Point b);\nint shapes_distinct(int upto);\nlong long shapes_total(int upto);\n",
    ),
    (
        "shapes/src/lib.rs",
        "#[repr(C)]\npub struct Point { pub x: f64, pub y: f64 }\n#[no_mangle]\npub extern \"C\" fn shapes_mid(a: Point, b: Point) -> Point { Point { x: (a.x + b.x) / 2.0, y: (a.y + b.y) / 2.0 } }\n#[no_mangle]\npub extern \"C\" fn shapes_distinct(upto: i32) -> i32 { (0..upto).map(|v| v % 3).collect::<std::collections::HashSet<_>>().len() as i32 }\n#[no_mangle]\npub extern \"C\" fn shapes_total(upto: i32) -> i64 { (1..=upto as i64).collect::<Vec<_>>().iter().sum() }\n",
    ),
    (
        "src/main.dg",
        "import rust \"shapes\" as rs\n\n@safe\nfn main():\n    unsafe:\n        let mid = rs.shapes_mid(rs.Point(x=0.0, y=2.0), rs.Point(x=4.0, y=4.0))\n        print(mid.x, mid.y)\n        print(rs.shapes_distinct(10), rs.shapes_total(3))\n",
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
fn a_crate_runs_on_wasm32() {
    let tail = "include = [\".\"]\n[permissions.shapes]\nrun = [\"cargo\"]\n";
    let d = project("wasm", tail);
    for (path, text) in WASM_FILES {
        std::fs::write(d.join(path), text).unwrap();
    }
    let o = dg(&d, &["build", "--target", "wasm32", "-o", "app.wasm"]);
    let err = text(&o.stderr);
    if err.contains("rustup target add") && std::env::var("DG_TEST_RUST").is_err() {
        eprintln!("SKIPPED rust_deps: {err}");
        return;
    }
    assert!(o.status.success(), "{err}");
    let host = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tests/wasi.js");
    let Ok(o) = Command::new("node")
        .arg("--no-warnings")
        .arg(host)
        .arg("app.wasm")
        .current_dir(&*d)
        .output()
    else {
        eprintln!("SKIPPED rust_deps: node not found");
        return;
    };
    assert_eq!(text(&o.stdout), "2.0 3.0\n3 6\n", "{}", text(&o.stderr));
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
