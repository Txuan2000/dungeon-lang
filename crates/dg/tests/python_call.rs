mod common;

use std::path::Path;
use std::process::{Command, Output};

const MAIN: &str = include_str!("fixtures/python/src/main.dg");

fn interpreter() -> String {
    let default = if cfg!(windows) { "python" } else { "python3" };
    std::env::var("DG_PYTHON").unwrap_or(default.into())
}

fn project(name: &str, host_deps: &str, main: &str) -> common::TmpDir {
    let d = common::TmpDir::new(&std::env::temp_dir(), "pycall_", name);
    std::fs::create_dir_all(d.join("src")).unwrap();
    let toml = format!("[package]\nname = \"app\"\nversion = \"0.1.0\"\n{host_deps}");
    std::fs::write(d.join("dg.toml"), toml).unwrap();
    std::fs::write(d.join("src/main.dg"), main).unwrap();
    let helper = include_str!("fixtures/python/src/helper.py");
    std::fs::write(d.join("src/helper.py"), helper).unwrap();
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

#[test]
fn values_errors_and_threads_cross_the_boundary() {
    let host = format!("[host-deps]\npython = \"{}\"\n", interpreter());
    let d = project("values", &host, MAIN);
    for backend in [&[][..], &["--release"], &["--backend", "c"]] {
        let o = dg(&d, &[&["run"], backend].concat());
        let err = text(&o.stderr);
        let missing = err.contains("[host-deps] python:");
        if missing && std::env::var("DG_PYTHON").is_err() {
            eprintln!("SKIPPED python_call: {err}");
            return;
        }
        assert!(o.status.success(), "{backend:?}: {err}");
        let want = include_str!("fixtures/python/expected.out").replace("\r\n", "\n");
        assert_eq!(text(&o.stdout), want, "{backend:?}");
        assert!(err.contains("ngoài bảo đảm an toàn"), "{err}");
    }
    let o = dg(&d, &["build", "--deny-unsafe"]);
    assert!(!o.status.success(), "{}", text(&o.stderr));
}

#[test]
fn python_needs_host_deps_and_a_native_target() {
    let d = project("denied", "", MAIN);
    let o = dg(&d, &["check"]);
    let err = text(&o.stderr);
    assert!(!o.status.success() && err.contains("[host-deps]"), "{err}");

    let only_std = "import std.python\n\nfn main():\n    print(python.Value.Nil)\n";
    let d = project("std_only", "", only_std);
    let err = text(&dg(&d, &["check"]).stderr);
    assert!(err.contains("[host-deps]"), "{err}");

    let host = "[host-deps]\npython = \"./python\"\n";
    let d = project("relative", host, MAIN);
    let err = text(&dg(&d, &["check"]).stderr);
    assert!(err.contains("đường dẫn tuyệt đối"), "{err}");

    let host = "[host-deps]\npython = \"python3\"\n";
    let d = project("js", host, MAIN);
    let o = dg(&d, &["build", "--target", "js"]);
    assert!(!o.status.success(), "{}", text(&o.stderr));
}
