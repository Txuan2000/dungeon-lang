use std::path::{Path, PathBuf};
use std::process::Command;

const LINK_NOTE: &str = "ghi chú: linker riêng không link được";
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

#[test]
fn llvm_release_own_pe_hardened_stripped_reproducible() {
    if !cfg!(all(windows, target_arch = "x86_64")) || !zig_installed() {
        eprintln!("SKIPPED: windows-x64 + zig toolchain needed");
        return;
    }
    let src = root().join("bench/dictcount.dg");
    let tmp = std::path::Path::new(env!("CARGO_TARGET_TMPDIR")).join("rel-pe");
    let build = |cwd: &Path, out: &str| {
        std::fs::create_dir_all(cwd).unwrap();
        let o = Command::new(env!("CARGO_BIN_EXE_dg"))
            .current_dir(cwd)
            .args(["build", "--release", "--backend", "llvm", "-o", out])
            .arg(&src)
            .output()
            .expect("run dg");
        assert!(o.status.success(), "{}", String::from_utf8_lossy(&o.stderr));
        assert!(!String::from_utf8_lossy(&o.stderr).contains(LINK_NOTE));
        std::fs::read(cwd.join(out)).unwrap()
    };
    let a = build(&tmp.join("a"), "x.exe");
    let b = build(&tmp.join("b/c"), "x.exe");
    let _ = std::fs::remove_file(tmp.join("a/x.exe"));
    let _ = std::fs::remove_file(tmp.join("b/c/x.exe"));
    assert!(a == b, "release PE differs between working directories");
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

#[test]
fn llvm_release_for_other_targets_is_reproducible() {
    if !zig_installed() {
        eprintln!("SKIPPED: zig toolchain needed");
        return;
    }
    let src = root().join("bench/dictcount.dg");
    let tmp = Path::new(env!("CARGO_TARGET_TMPDIR")).join("rel-unix");
    for target in ["linux-x64", "linux-arm64", "macos-arm64", "windows-arm64"] {
        let build = |dir: &str| {
            let cwd = tmp.join(dir);
            std::fs::create_dir_all(&cwd).unwrap();
            let o = Command::new(env!("CARGO_BIN_EXE_dg"))
                .current_dir(&cwd)
                .args(["build", "--release", "--backend", "llvm"])
                .args(["--target", target, "-o", target])
                .arg(&src)
                .output()
                .expect("run dg");
            let messages = String::from_utf8_lossy(&o.stderr);
            assert!(o.status.success(), "{messages}");
            assert!(!messages.contains(LINK_NOTE), "{target}: {messages}");
            std::fs::read(cwd.join(target)).unwrap()
        };
        assert!(build("a") == build("b/c"), "{target}: output differs");
    }
}

#[test]
fn debug_clif_reproducible_across_project_dirs() {
    if !zig_installed() {
        eprintln!("SKIPPED: zig toolchain needed");
        return;
    }
    let tmp = std::env::temp_dir().join(format!("dg-clif-repro-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&tmp);
    let src_text = "fn main():\n    let xs = [1, 2, 3]\n    print(xs.len())\n";
    let dir_a = tmp.join("alpha");
    let dir_b = tmp.join("beta/nested");
    std::fs::create_dir_all(&dir_a).unwrap();
    std::fs::create_dir_all(&dir_b).unwrap();
    let file_a = dir_a.join("h.dg");
    let file_b = dir_b.join("h.dg");
    std::fs::write(&file_a, src_text).unwrap();
    std::fs::write(&file_b, src_text).unwrap();

    for target in ["linux-x64", "windows-x64"] {
        let out_a = dir_a.join(format!("out-{target}"));
        let out_b = dir_b.join(format!("out-{target}"));
        for (cwd, f, out) in [(&dir_a, &file_a, &out_a), (&dir_b, &file_b, &out_b)] {
            let o = Command::new(env!("CARGO_BIN_EXE_dg"))
                .current_dir(cwd)
                .args(["build", "--backend", "clif", "--target", target, "-o"])
                .arg(out)
                .arg(f)
                .output()
                .expect("run dg");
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
