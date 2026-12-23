//! `dng build/run/check` without a file find the nearest `dng.toml` upward (like cargo): the same
//! project built from the root or from a subdirectory gives byte-identical output, and an explicit
//! `.dng` file keeps the single-file behaviour. Native backends are skipped without zig.

use std::path::{Path, PathBuf};
use std::process::{Command, Output};

fn zig_installed() -> bool {
    #[allow(deprecated)]
    let Some(home) = std::env::home_dir() else {
        return false;
    };
    std::fs::read_dir(home.join(".dng").join("toolchain"))
        .map(|d| {
            d.flatten()
                .any(|e| e.file_name().to_string_lossy().starts_with("zig-"))
        })
        .unwrap_or(false)
}

fn node_installed() -> bool {
    Command::new("node")
        .arg("--version")
        .output()
        .is_ok_and(|o| o.status.success())
}

fn dng(cwd: &Path, args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_dng"))
        .args(args)
        .current_dir(cwd)
        .output()
        .unwrap()
}

fn project() -> PathBuf {
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join("project_root");
    std::fs::create_dir_all(dir.join("src/deep/er")).unwrap();
    std::fs::write(dir.join("dng.toml"), "[package]\nname = \"rootp\"\n").unwrap();
    std::fs::write(
        dir.join("src/main.dng"),
        "import util\n\nfn main():\n    print(util.answer())\n    let xs = [1]\n    print(xs[0])\n",
    )
    .unwrap();
    std::fs::write(
        dir.join("src/util.dng"),
        "fn answer() -> int:\n    return 42\n",
    )
    .unwrap();
    dir
}

fn stdout(o: &Output) -> String {
    assert!(o.status.success(), "{}", String::from_utf8_lossy(&o.stderr));
    String::from_utf8_lossy(&o.stdout).replace("\r\n", "\n")
}

#[test]
fn subdirectory_uses_nearest_dng_toml() {
    let root = project();
    let sub = root.join("src/deep/er");
    let out_dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join("project_root_out");
    std::fs::create_dir_all(&out_dir).unwrap();
    assert!(dng(&sub, &["check"]).status.success());
    let mut backends = vec![];
    if zig_installed() {
        backends.extend(["c", "clif"]);
    }
    if node_installed() {
        backends.push("js");
    }
    for b in backends {
        let flags: &[&str] = if b == "js" {
            &["--target", "js"]
        } else {
            &["--backend", b]
        };
        let ext = if b == "js" { "js" } else { "bin" };
        let (a, c) = (
            out_dir.join(format!("{b}_root.{ext}")),
            out_dir.join(format!("{b}_sub.{ext}")),
        );
        for (cwd, o) in [(&root, &a), (&sub, &c)] {
            let mut args = vec!["build"];
            args.extend(flags);
            args.extend(["-o", o.to_str().unwrap()]);
            let r = dng(cwd, &args);
            assert!(
                r.status.success(),
                "{b}: {}",
                String::from_utf8_lossy(&r.stderr)
            );
        }
        assert_eq!(
            std::fs::read(&a).unwrap(),
            std::fs::read(&c).unwrap(),
            "{b}: root and subdirectory builds differ"
        );
        let mut args = vec!["run"];
        args.extend(flags);
        assert_eq!(stdout(&dng(&sub, &args)), "42\n1\n", "{b}");
    }
}

#[test]
fn explicit_file_stays_single_file() {
    if !node_installed() {
        eprintln!("SKIPPED: node not installed");
        return;
    }
    let root = project();
    let sub = root.join("src");
    std::fs::write(sub.join("one.dng"), "fn main():\n    print(7)\n").unwrap();
    assert_eq!(
        stdout(&dng(&sub, &["run", "--target", "js", "one.dng"])),
        "7\n"
    );
}

#[test]
fn no_dng_toml_anywhere_is_an_error() {
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join("project_root_none");
    std::fs::create_dir_all(&dir).unwrap();
    let r = dng(&dir, &["check"]);
    assert!(!r.status.success());
    assert!(String::from_utf8_lossy(&r.stderr).contains("dng.toml"));
}
