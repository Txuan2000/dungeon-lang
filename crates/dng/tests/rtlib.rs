//! Windows-x64 C-backend builds link the precompiled runtime (`~/.dng/cache/rt/<..>/libdngrt.a`) instead of
//! compiling `dng_rt.h` into every program: two different programs must reuse one library, and their
//! executables must still run. Skipped without zig and off Windows (other targets keep the old path).
#![cfg(windows)]
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::process::Command;

fn rt_dir() -> Option<PathBuf> {
    #[allow(deprecated)]
    let home = std::env::home_dir()?.join(".dng");
    home.join("toolchain")
        .exists()
        .then(|| home.join("cache").join("rt"))
}

/// name -> modification time of every `libdngrt.a`.
fn libs(dir: &Path) -> BTreeMap<String, std::time::SystemTime> {
    let mut m = BTreeMap::new();
    for e in std::fs::read_dir(dir).into_iter().flatten().flatten() {
        if let Ok(t) = std::fs::metadata(e.path().join("libdngrt.a")).and_then(|m| m.modified()) {
            m.insert(e.file_name().to_string_lossy().into_owned(), t);
        }
    }
    m
}

fn build_and_run(name: &str, src: &str, release: bool) -> String {
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join(format!("rtlib_{name}"));
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("p.dng"), src).unwrap();
    let mut args = vec!["build", "p.dng", "-o", "p.exe"];
    args.push(if release { "--release" } else { "--backend" });
    if !release {
        args.push("c");
    }
    let o = Command::new(env!("CARGO_BIN_EXE_dng"))
        .current_dir(&dir)
        .args(args)
        .output()
        .unwrap();
    assert!(o.status.success(), "{}", String::from_utf8_lossy(&o.stderr));
    let o = Command::new(dir.join("p.exe")).output().unwrap();
    String::from_utf8_lossy(&o.stdout).replace("\r\n", "\n")
}

#[test]
fn two_programs_share_one_runtime_library() {
    let Some(rt) = rt_dir() else { return };
    for release in [false, true] {
        let a = build_and_run("a", "fn main():\n    print(f\"{6 * 7}\")\n", release);
        assert_eq!(a, "42\n");
        let before = libs(&rt);
        assert!(!before.is_empty(), "no runtime library was built");
        let b = build_and_run(
            "b",
            "fn f(n: int) -> int:\n    if n < 2:\n        return n\n    return f(n - 1) + f(n - 2)\n\nfn main():\n    let s = f\"{f(10)}\"\n    print(s)\n",
            release,
        );
        assert_eq!(b, "55\n");
        assert_eq!(
            libs(&rt),
            before,
            "the second program rebuilt or added a library"
        );
    }
}
