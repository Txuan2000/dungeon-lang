//! Differential test of the hidden `--backend clif`: every `tests/run` and `tests/panic` program
//! is run through the C backend and the Cranelift backend; stdout, stderr and the exit code must
//! match byte for byte (a program the clif backend does not support falls back to C and counts
//! as "fell back"). Skipped when the zig toolchain is not installed.

use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::Mutex;

const NOTE: &str = "ghi chú: backend clif chưa hỗ trợ";
/// Ratchet (was 15 of 73 before closures, threads and C FFI were supported, 4 before escaping
/// closures and Windows C callbacks); lower it when more programs are supported.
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
    std::fs::read_dir(home.join(".dg").join("toolchain"))
        .map(|d| {
            d.flatten()
                .any(|e| e.file_name().to_string_lossy().starts_with("zig-"))
        })
        .unwrap_or(false)
}

fn dg_run(file: &Path, clif: bool) -> Run {
    let mut c = Command::new(env!("CARGO_BIN_EXE_dg"));
    // `c` forces the C backend now that Cranelift is the debug default.
    c.current_dir(root())
        .args(["run", "--backend", if clif { "clif" } else { "c" }]);
    let o = c.arg(file).output().expect("run dg");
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
            if e.path().extension().is_some_and(|x| x == "dg") {
                v.push(e.path());
            }
        }
    }
    v.sort();
    v
}

fn run_on_both_backends() -> Vec<(PathBuf, Run, Run)> {
    let queue = Mutex::new(programs().into_iter());
    let done = Mutex::new(vec![]);
    let threads = std::thread::available_parallelism().map_or(1, |n| n.get().min(8));
    std::thread::scope(|s| {
        for _ in 0..threads {
            s.spawn(|| loop {
                let Some(f) = queue.lock().unwrap().next() else {
                    break;
                };
                let (c, k) = (dg_run(&f, false), dg_run(&f, true));
                done.lock().unwrap().push((f, c, k));
            });
        }
    });
    let mut done = done.into_inner().unwrap();
    done.sort_by(|a, b| a.0.cmp(&b.0));
    done
}

#[test]
fn host_backends_agree() {
    if !zig_installed() {
        eprintln!("SKIPPED: zig toolchain not installed");
        return;
    }
    // Warm the translate-c cache first: on a fresh machine (CI) the first `import c` program prints a
    // one-time "đang chuẩn bị translate-c lần đầu" line on whichever backend runs it first.
    for f in programs() {
        if std::fs::read_to_string(&f)
            .is_ok_and(|s| s.contains("import c") || s.contains("import std.fetch"))
        {
            let _ = dg_run(&f, false);
        }
    }
    let (mut same, mut fell, mut diff) = (0, 0, vec![]);
    let mut reasons = std::collections::BTreeMap::<String, usize>::new();
    for (f, c, k) in run_on_both_backends() {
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
                "{}: exit {:?} vs {:?}\n--- C stderr\n{}\n--- clif stderr\n{}",
                f.display(),
                c.code,
                k.code,
                c.err,
                kerr
            ));
        }
    }
    eprintln!(
        "clif differential (host): identical {same}, fell back {fell}, differed {}",
        diff.len()
    );
    for (r, n) in &reasons {
        eprintln!("  {n} x {r}");
    }
    assert!(diff.is_empty(), "backends differ:\n{}", diff.join("\n"));
    assert!(same > 0, "the clif backend built nothing");
    // Before closures/threads/C FFI were supported: 58 identical, 15 fell back.
    assert!(
        fell == MAX_FALLBACKS,
        "{fell} programs fell back to C (limit {MAX_FALLBACKS}): {reasons:?}"
    );
}

/// `wsl.exe` path of a Windows path (`D:\a\b` -> `/mnt/d/a/b`).
fn wsl_path(p: &Path) -> String {
    let s = p.to_string_lossy().replace('\\', "/");
    let s = s.trim_start_matches("//?/");
    match s.split_once(':') {
        Some((d, rest)) => format!("/mnt/{}{rest}", d.to_lowercase()),
        None => s.to_string(),
    }
}

#[test]
fn linux_backends_agree_under_wsl() {
    if !cfg!(windows) || !zig_installed() {
        eprintln!("SKIPPED: needs Windows host + zig");
        return;
    }
    if std::env::var_os("DG_TEST_WSL").is_none()
        || !Command::new("wsl.exe")
            .args(["-e", "true"])
            .output()
            .map(|o| o.status.success())
            .unwrap_or(false)
    {
        eprintln!("SKIPPED: DG_TEST_WSL not set or wsl.exe not usable");
        return;
    }
    let tmp = std::env::temp_dir().join(format!("dg-clif-linux-test-{}", std::process::id()));
    std::fs::create_dir_all(&tmp).unwrap();
    let (mut same, mut fell, mut zig_link, mut diff) = (0, 0, 0, vec![]);
    for f in programs() {
        let mut res = vec![];
        let mut flags = (false, false);
        for (i, clif) in [false, true].into_iter().enumerate() {
            let exe = tmp.join(format!("t{i}"));
            let mut c = Command::new(env!("CARGO_BIN_EXE_dg"));
            c.current_dir(root())
                .args(["build", "--target", "linux-x64"])
                .args(["--backend", if clif { "clif" } else { "c" }]);
            let b = c.arg(&f).arg("-o").arg(&exe).output().unwrap();
            let err = String::from_utf8_lossy(&b.stderr);
            assert!(b.status.success(), "{}: {err}", f.display());
            if clif {
                flags = (err.contains(NOTE), err.contains("linker riêng"));
            }
            let r = Command::new("wsl.exe")
                .args(["-e", &wsl_path(&exe)])
                .stdin(std::process::Stdio::null())
                .output()
                .unwrap();
            res.push((r.stdout, r.stderr, r.status.code()));
        }
        fell += flags.0 as usize;
        zig_link += flags.1 as usize;
        if res[0] != res[1] {
            diff.push(format!(
                "{}: exit {:?} vs {:?}",
                f.display(),
                res[0].2,
                res[1].2
            ));
        } else if !flags.0 && !flags.1 {
            same += 1;
        }
    }
    let _ = std::fs::remove_dir_all(&tmp);
    eprintln!(
        "clif differential (linux-x64 own linker under WSL): identical {same}, fell back to C {fell}, linker fell back to zig {zig_link}, differed {}",
        diff.len()
    );
    assert!(
        diff.is_empty(),
        "backends differ:
{}",
        diff.join(
            "
"
        )
    );
    assert!(zig_link == 0, "own linker failed on {zig_link} programs");
    assert!(same > 0, "the clif backend built nothing");
}
