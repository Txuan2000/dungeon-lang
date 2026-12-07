//! windows-x64 debug builds are linked by the own PE linker (`dng-link`). Every `tests/run` and
//! `tests/panic` program without `import c` is run through the C backend (zig link) and the
//! Cranelift backend (own link): stdout, stderr and the exit code must match, and the own linker
//! must never fall back to zig ("ghi chú: linker riêng không link được"). Windows only; skipped
//! when the zig toolchain is not installed.

use std::path::{Path, PathBuf};
use std::process::Command;

const LINK_NOTE: &str = "ghi chú: linker riêng không link được";
/// Ratchet: programs (without c-deps) whose own PE link fell back to zig.
const MAX_LINK_FALLBACKS: usize = 0;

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

fn dng_run(file: &Path, backend: &str) -> (Vec<u8>, String, Option<i32>) {
    let o = Command::new(env!("CARGO_BIN_EXE_dng"))
        .current_dir(root())
        .args(["run", "--backend", backend])
        .arg(file)
        .output()
        .expect("run dng");
    (
        o.stdout,
        String::from_utf8_lossy(&o.stderr).into_owned(),
        o.status.code(),
    )
}

#[test]
fn own_pe_link_matches_zig_link() {
    if !cfg!(windows) || !zig_installed() {
        eprintln!("skip: windows + zig toolchain needed");
        return;
    }
    let mut progs = vec![];
    for d in ["tests/run", "tests/panic"] {
        for e in std::fs::read_dir(root().join(d)).unwrap().flatten() {
            let p = e.path();
            let src = std::fs::read_to_string(&p).unwrap_or_default();
            if p.extension().is_some_and(|x| x == "dng") && !src.contains("import c") {
                progs.push(p);
            }
        }
    }
    progs.sort();
    let (mut fell, mut diff) = (vec![], vec![]);
    for f in &progs {
        let c = dng_run(f, "c");
        let k = dng_run(f, "clif");
        if k.1.contains(LINK_NOTE) {
            fell.push(f.display().to_string());
        }
        let kerr: String =
            k.1.split_inclusive('\n')
                .filter(|l| !l.starts_with(LINK_NOTE))
                .collect();
        if (c.0, c.1, c.2) != (k.0, kerr, k.2) {
            diff.push(f.display().to_string());
        }
    }
    eprintln!(
        "pe link: {} programs, linker fell back {}, differed {}",
        progs.len(),
        fell.len(),
        diff.len()
    );
    assert!(diff.is_empty(), "own-linked output differs: {diff:?}");
    assert!(
        fell.len() == MAX_LINK_FALLBACKS,
        "own PE linker fell back to zig for {fell:?}"
    );
}
