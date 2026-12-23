//! Differential test of the hidden `--release --backend llvm` (windows-x64 only): every `tests/run`
//! and `tests/panic` program is run through the release C build and the LLVM IR build; stdout,
//! stderr and the exit code must match byte for byte (a program the llvm backend does not support
//! falls back to C and counts as "fell back"). Skipped when the zig toolchain is not installed or
//! the host is not windows-x64.

use std::path::{Path, PathBuf};
use std::process::Command;

const NOTE: &str = "ghi chú: backend llvm chưa hỗ trợ";
/// Ratchet: programs allowed to fall back to the C backend; lower it when more are supported.
const MAX_FALLBACKS: usize = 0;

struct Run {
    out: Vec<u8>,
    err: String,
    code: Option<i32>,
}

fn root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
}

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

fn dng_run(file: &Path, llvm: bool) -> Run {
    let mut c = Command::new(env!("CARGO_BIN_EXE_dng"));
    c.current_dir(root()).args([
        "run",
        "--release",
        "--backend",
        if llvm { "llvm" } else { "c" },
    ]);
    let o = c.arg(file).output().expect("run dng");
    Run {
        out: o.stdout,
        err: String::from_utf8_lossy(&o.stderr).into_owned(),
        code: o.status.code(),
    }
}

/// stderr without the fallback note line; whether it was there.
fn strip_note(err: &str) -> (String, bool) {
    let mut fell = false;
    let kept: Vec<&str> = err
        .split_inclusive('\n')
        .filter(|l| {
            let n = l.starts_with(NOTE);
            fell |= n;
            !n
        })
        .collect();
    (kept.concat(), fell)
}

fn programs() -> Vec<PathBuf> {
    let mut v = vec![];
    for d in ["tests/run", "tests/panic"] {
        for e in std::fs::read_dir(root().join(d))
            .expect("test dir")
            .flatten()
        {
            if e.path().extension().is_some_and(|x| x == "dng") {
                v.push(e.path());
            }
        }
    }
    v.sort();
    v
}

#[test]
fn llvm_matches_c_release() {
    if !cfg!(all(windows, target_arch = "x86_64")) || !zig_installed() {
        eprintln!("SKIPPED: needs windows-x64 host + zig");
        return;
    }
    // Warm the translate-c cache first: on a fresh machine (CI) the first `import c` program prints a
    // one-time "đang chuẩn bị translate-c lần đầu" line on whichever backend runs it first.
    for f in programs() {
        if std::fs::read_to_string(&f).is_ok_and(|s| s.contains("import c")) {
            let _ = dng_run(&f, false);
        }
    }
    let (mut same, mut fell, mut diff) = (0, 0, vec![]);
    let mut reasons = std::collections::BTreeMap::<String, usize>::new();
    for f in programs() {
        let c = dng_run(&f, false);
        let k = dng_run(&f, true);
        let (kerr, fallback) = strip_note(&k.err);
        if fallback {
            fell += 1;
            if let Some(l) = k.err.lines().find(|l| l.starts_with(NOTE)) {
                *reasons.entry(l.to_string()).or_default() += 1;
            }
        }
        if c.out == k.out && c.err == kerr && c.code == k.code {
            if !fallback {
                same += 1;
            }
        } else {
            diff.push(format!(
                "{}: exit {:?} vs {:?}\n--- C stderr\n{}\n--- llvm stderr\n{}",
                f.display(),
                c.code,
                k.code,
                c.err,
                kerr
            ));
        }
    }
    eprintln!(
        "llvm differential (windows-x64 release): identical {same}, fell back {fell}, differed {}",
        diff.len()
    );
    for (r, n) in &reasons {
        eprintln!("  {n} x {r}");
    }
    assert!(diff.is_empty(), "backends differ:\n{}", diff.join("\n"));
    assert!(same > 0, "the llvm backend built nothing");
    assert!(
        fell == MAX_FALLBACKS,
        "{fell} programs fell back to C (limit {MAX_FALLBACKS}): {reasons:?}"
    );
}
