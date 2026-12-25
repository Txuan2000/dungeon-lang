#[allow(dead_code)]
#[path = "common/backends.rs"]
mod backends;

use std::path::{Path, PathBuf};
use std::process::Command;

const FALLBACK_NOTE: &str = "ghi chú: backend";
const LIST_OWNED_BY_MAIN: &str = "dg: live allocations after callback panic: 1";

const SOURCE: &str = include_str!("fixtures/callback_ownership.dg");

const PANICKING_MODES: [(&str, &str); 9] = [
    ("0", "plain"),
    ("1", "owned heap string of element 101"),
    ("2", "swallow item number 2"),
    ("3", "deep"),
    ("4", "swallow item number 7"),
    ("5", "chỉ số ngoài phạm vi: 1000 (độ dài 13)"),
    ("6", "chia cho 0"),
    ("7", "khóa không tồn tại: \"missing\""),
    ("8", "moved field"),
];

fn build(dir: &Path, name: &str, flags: &[&str]) -> PathBuf {
    let exe = dir.join(format!("{name}{}", std::env::consts::EXE_SUFFIX));
    let built = Command::new(env!("CARGO_BIN_EXE_dg"))
        .current_dir(dir)
        .args(["build", "own.dg", "--alloc-check", "-o"])
        .arg(&exe)
        .args(flags)
        .output()
        .unwrap();
    let notes = String::from_utf8_lossy(&built.stderr);
    assert!(built.status.success(), "{name}: {notes}");
    assert!(!notes.contains(FALLBACK_NOTE), "{name} fell back: {notes}");
    exe
}

fn unix_lines(bytes: &[u8]) -> String {
    String::from_utf8_lossy(bytes).replace("\r\n", "\n")
}

fn run(exe: &Path, mode: &str) -> (Option<i32>, String, String) {
    let done = Command::new(exe).arg(mode).output().unwrap();
    (
        done.status.code(),
        unix_lines(&done.stdout),
        unix_lines(&done.stderr),
    )
}

#[test]
fn a_panic_caught_in_a_callback_frees_every_owned_value_once() {
    if !cfg!(all(
        target_arch = "x86_64",
        any(windows, target_os = "linux")
    )) || !backends::zig_installed()
    {
        eprintln!("SKIPPED: needs an x64 host + zig");
        return;
    }
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join("callback_ownership");
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("own.dg"), SOURCE).unwrap();
    let c = build(&dir, "c", &["--backend", "c"]);
    let clif = build(&dir, "clif", &["--backend", "clif"]);
    let release: &[&str] = if cfg!(windows) {
        &["--release", "--backend", "llvm"]
    } else {
        &["--release", "--backend", "c"]
    };
    let release = build(&dir, "release", release);
    for (mode, message) in PANICKING_MODES {
        let reference = run(&c, mode);
        assert_eq!(run(&clif, mode), reference, "mode {mode}");
        for exe in [&clif, &release] {
            let (code, out, err) = run(exe, mode);
            let what = format!("mode {mode} of {}: {err}", exe.display());
            assert_eq!(code, Some(101), "{what}");
            assert_eq!(out, reference.1, "{what}");
            assert!(err.contains(&format!("panic: {message}\n")), "{what}");
            assert!(err.contains(LIST_OWNED_BY_MAIN), "{what}");
        }
    }
    for exe in [&c, &clif, &release] {
        let (code, out, err) = run(exe, "9");
        assert_eq!((code, err.as_str()), (Some(0), ""), "{}", exe.display());
        assert!(out.ends_with("[1, 3, 5, 7, 9, 109]\n"), "{out}");
    }
}

const PYTHON_MODULE: &str = include_str!("fixtures/python_owned.dg");

const PYTHON_SCRIPT: &str = r#"
import sys
sys.path.insert(0, sys.argv[1])
import own as m
base = m._dg_live_allocs()
print(m.rename({"name": "an", "tags": ["x", "y"], "score": None}, "!"))
print(m.pair("héllo", 2.5, True), m.total([1, 2, 3]), m.quiet())
print(m.index({"a": ["b", "c"], "d": []}))
for i in range(2000):
    for mode in range(5):
        try:
            m.fail(["owned" * 9, "b"], mode)
            raise SystemExit("no panic")
        except RuntimeError as e:
            if i == 0:
                print(e)
print("growth", m._dg_live_allocs() - base)
"#;

#[test]
fn a_debug_python_module_matches_the_c_backend_and_frees_what_a_panic_left() {
    let python = ["python", "python3"].into_iter().find(|p| {
        Command::new(p)
            .args(["-c", "pass"])
            .output()
            .is_ok_and(|o| o.status.success())
    });
    let (Some(python), true) = (python, backends::zig_installed()) else {
        eprintln!("SKIPPED: needs python + zig");
        return;
    };
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join("python_ownership");
    let extension = if cfg!(windows) { "pyd" } else { "so" };
    let outputs = ["c", "clif"].map(|backend| {
        let module_dir = dir.join(backend);
        std::fs::create_dir_all(&module_dir).unwrap();
        std::fs::write(module_dir.join("own.dg"), PYTHON_MODULE).unwrap();
        std::fs::write(module_dir.join("script.py"), PYTHON_SCRIPT).unwrap();
        let built = Command::new(env!("CARGO_BIN_EXE_dg"))
            .current_dir(&module_dir)
            .args(["build", "--python", "own.dg", "--alloc-check"])
            .args(["--backend", backend, "-o"])
            .arg(format!("own.{extension}"))
            .output()
            .unwrap();
        let notes = unix_lines(&built.stderr);
        assert!(built.status.success(), "{notes}");
        assert!(!notes.contains(FALLBACK_NOTE), "{notes}");
        let ran = Command::new(python)
            .args(["-I", "-X", "utf8", "script.py", "."])
            .current_dir(&module_dir)
            .output()
            .unwrap();
        let errors = unix_lines(&ran.stderr);
        assert!(ran.status.success(), "{backend}: {errors}");
        unix_lines(&ran.stdout)
    });
    assert_eq!(outputs[0], outputs[1]);
    assert!(outputs[1].ends_with("growth 0\n"), "{}", outputs[1]);
}
