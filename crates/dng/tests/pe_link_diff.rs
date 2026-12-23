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
        eprintln!("SKIPPED: windows + zig toolchain needed");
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

/// The release LLVM path (`--release --backend llvm`) also links with the own PE linker: the
/// helper bitcode is merged into the user module and one native object is linked.
#[test]
fn llvm_release_own_pe_link_matches_c_release() {
    if !cfg!(all(windows, target_arch = "x86_64")) || !zig_installed() {
        eprintln!("SKIPPED: windows-x64 + zig toolchain needed");
        return;
    }
    // private cwd: `dng run` writes `build/windows-x64/<name>.exe` under it, and the other tests of this
    // file run the same programs at the same time from the repo root (same exe path = sharing violations)
    let cwd = std::env::temp_dir().join(format!("dng-llvm-rel-cwd-{}", std::process::id()));
    std::fs::create_dir_all(&cwd).unwrap();
    let run = |file: &Path, backend: &str| {
        let o = Command::new(env!("CARGO_BIN_EXE_dng"))
            .current_dir(&cwd)
            .args(["run", "--release", "--backend", backend])
            .arg(file)
            .output()
            .expect("run dng");
        (
            o.stdout,
            String::from_utf8_lossy(&o.stderr).into_owned(),
            o.status.code(),
        )
    };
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
        let c = run(f, "c");
        let k = run(f, "llvm");
        if k.1.contains(LINK_NOTE) {
            fell.push(f.display().to_string());
        }
        let kerr: String =
            k.1.split_inclusive('\n')
                .filter(|l| !l.starts_with(LINK_NOTE))
                .collect();
        if (&c.0, &c.1, c.2) != (&k.0, &kerr, k.2) {
            diff.push(format!(
                "{}: exit {:?} vs {:?}
--- c stderr
{}
--- llvm stderr
{}",
                f.display(),
                c.2,
                k.2,
                c.1,
                kerr
            ));
        }
    }
    assert!(diff.is_empty(), "llvm own-linked output differs: {diff:?}");
    assert!(
        fell.len() == MAX_LINK_FALLBACKS,
        "own PE linker fell back to zig for {fell:?}"
    );
}

/// Release PE from the own linker keeps the S16 hardening, has no symbol table and is
/// byte-identical across builds from different working directories.
#[test]
fn llvm_release_own_pe_hardened_stripped_reproducible() {
    if !cfg!(all(windows, target_arch = "x86_64")) || !zig_installed() {
        eprintln!("SKIPPED: windows-x64 + zig toolchain needed");
        return;
    }
    let src = root().join("bench/dictcount.dng");
    let tmp = std::env::temp_dir().join(format!("dng-rel-pe-{}", std::process::id()));
    let build = |cwd: &Path, out: &str| {
        std::fs::create_dir_all(cwd).unwrap();
        let o = Command::new(env!("CARGO_BIN_EXE_dng"))
            .current_dir(cwd)
            .args(["build", "--release", "--backend", "llvm", "-o", out])
            .arg(&src)
            .output()
            .expect("run dng");
        assert!(o.status.success(), "{}", String::from_utf8_lossy(&o.stderr));
        assert!(!String::from_utf8_lossy(&o.stderr).contains(LINK_NOTE));
        std::fs::read(cwd.join(out)).unwrap()
    };
    let a = build(&tmp.join("a"), "x.exe");
    let b = build(&tmp.join("b/c"), "x.exe");
    let _ = std::fs::remove_file(tmp.join("a/x.exe"));
    let _ = std::fs::remove_file(tmp.join("b/c/x.exe"));
    assert!(a == b, "release PE differs between working directories");
    // section GC in dng-link: zig/lld gives ~77 KB for this program, without GC the CRT archives made it 220 KB
    assert!(a.len() < 64 * 1024, "release exe is {} bytes", a.len());
    let le32 = |o: usize| u32::from_le_bytes(a[o..o + 4].try_into().unwrap());
    let pe = le32(0x3c) as usize;
    assert_eq!(&a[pe..pe + 4], b"PE\0\0");
    assert_eq!(le32(pe + 12), 0, "PointerToSymbolTable");
    assert_eq!(le32(pe + 16), 0, "NumberOfSymbols");
    let dllch = u16::from_le_bytes([a[pe + 24 + 70], a[pe + 24 + 71]]);
    assert_eq!(
        dllch & 0x160,
        0x160,
        "HIGH_ENTROPY_VA|DYNAMIC_BASE|NX_COMPAT"
    );
}

/// N3: debug Cranelift builds (for both linux-x64 and windows-x64) must be byte-identical even
/// when the identical source file lives in different absolute directories.
#[test]
fn debug_clif_reproducible_across_project_dirs() {
    if !zig_installed() {
        eprintln!("SKIPPED: zig toolchain needed");
        return;
    }
    let tmp = std::env::temp_dir().join(format!("dng-clif-repro-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&tmp);
    let src_text = "fn main():\n    let xs = [1, 2, 3]\n    print(xs.len())\n";
    let dir_a = tmp.join("alpha");
    let dir_b = tmp.join("beta/nested");
    std::fs::create_dir_all(&dir_a).unwrap();
    std::fs::create_dir_all(&dir_b).unwrap();
    let file_a = dir_a.join("h.dng");
    let file_b = dir_b.join("h.dng");
    std::fs::write(&file_a, src_text).unwrap();
    std::fs::write(&file_b, src_text).unwrap();

    for target in ["linux-x64", "windows-x64"] {
        let out_a = dir_a.join(format!("out-{target}"));
        let out_b = dir_b.join(format!("out-{target}"));
        for (cwd, f, out) in [(&dir_a, &file_a, &out_a), (&dir_b, &file_b, &out_b)] {
            let o = Command::new(env!("CARGO_BIN_EXE_dng"))
                .current_dir(cwd)
                .args(["build", "--backend", "clif", "--target", target, "-o"])
                .arg(out)
                .arg(f)
                .output()
                .expect("run dng");
            assert!(
                o.status.success(),
                "{target}: {}",
                String::from_utf8_lossy(&o.stderr)
            );
        }
        let a = std::fs::read(&out_a).unwrap();
        let b = std::fs::read(&out_b).unwrap();
        assert_eq!(a, b, "debug clif output differs across dirs for {target}");
    }
    let _ = std::fs::remove_dir_all(&tmp);
}
