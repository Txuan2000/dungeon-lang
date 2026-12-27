//! F7 (`[c-deps]`) cases that need the real toolchain (zig, installed on first use): per-OS tables, rebuild when
//! the C source changes, C compile errors, cross targets (ELF/PE headers), a url dep served from the sealed cache.
//! The big feature matrix of `import c` (F6) is `tests/ffi/04_cases`; manifest parsing is unit-tested in `cdeps.rs`.
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

fn dg(dir: &Path, args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_dg"))
        .args(args)
        .current_dir(dir)
        .output()
        .unwrap()
}

fn text(b: &[u8]) -> String {
    String::from_utf8_lossy(b).replace('\r', "")
}

fn project(name: &str, files: &[(&str, &str)]) -> PathBuf {
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join(format!("cdeps-{name}"));
    let _ = fs::remove_dir_all(&dir);
    for (path, body) in files {
        let p = dir.join(path);
        fs::create_dir_all(p.parent().unwrap()).unwrap();
        fs::write(p, body).unwrap();
    }
    dir
}

const HEADER: &str = "int value(void);\n";
const MAIN: &str = "import c \"lib.h\" as l\n\n@safe\nfn value() -> int:\n    unsafe:\n        return l.value().to_int()\n\nfn main():\n    print(value())\n";

fn manifest(extra: &str) -> String {
    format!("[package]\nname = \"cd\"\nversion = \"0.1.0\"\n\n[c-deps.lib]\npath = \"csrc\"\ninclude = [\".\"]\nsources = [\"lib.c\"]\n{extra}")
}

fn simple(name: &str, c: &str, extra: &str) -> PathBuf {
    let m = manifest(extra);
    project(
        name,
        &[
            ("dg.toml", &m),
            ("src/main.dg", MAIN),
            ("csrc/lib.h", HEADER),
            ("csrc/lib.c", c),
        ],
    )
}

fn run_ok(dir: &Path) -> String {
    let o = dg(dir, &["run"]);
    assert!(o.status.success(), "{}{}", text(&o.stdout), text(&o.stderr));
    text(&o.stdout).trim().to_string()
}

#[test]
fn per_os_tables_pick_the_host_values() {
    let extra = "defines = [\"V=1\"]\n[c-deps.lib.windows]\ndefines = [\"W=10\"]\n[c-deps.lib.linux]\ndefines = [\"W=20\"]\n[c-deps.lib.macos]\ndefines = [\"W=30\"]\n";
    let c = "#ifndef W\n#define W 0\n#endif\nint value(void) { return V * 1000 + W; }\n";
    let dir = simple("per-os", c, extra);
    let want = if cfg!(windows) {
        "1010"
    } else if cfg!(target_os = "macos") {
        "1030"
    } else {
        "1020"
    };
    assert_eq!(run_ok(&dir), want);
}

#[test]
fn changing_the_c_source_rebuilds_the_object() {
    let dir = simple("rebuild", "int value(void) { return 1; }\n", "");
    assert_eq!(run_ok(&dir), "1");
    assert_eq!(run_ok(&dir), "1", "second run uses the cached object");
    fs::write(dir.join("csrc/lib.c"), "int value(void) { return 2; }\n").unwrap();
    assert_eq!(run_ok(&dir), "2", "a stale object was reused");
}

#[test]
fn changing_a_header_included_by_the_header_rebuilds() {
    let m = manifest("");
    let inline = |v: i32| format!("static inline int value(void) {{ return {v}; }}\n");
    let dir = project(
        "subheader",
        &[
            ("dg.toml", &m),
            ("src/main.dg", MAIN),
            ("csrc/lib.h", "#include \"deep/a.h\"\n"),
            ("csrc/deep/a.h", "#include \"b.h\"\n"),
            ("csrc/deep/b.h", &inline(1)),
            ("csrc/lib.c", "int unused;\n"),
        ],
    );
    let release = || {
        let o = dg(&dir, &["run", "--release"]);
        assert!(o.status.success(), "{}", text(&o.stderr));
        text(&o.stdout).trim().to_string()
    };
    assert_eq!((run_ok(&dir), release()), ("1".into(), "1".into()));
    fs::write(dir.join("csrc/deep/b.h"), inline(2)).unwrap();
    assert_eq!((run_ok(&dir), release()), ("2".into(), "2".into()));
}

#[test]
fn a_c_compile_error_is_reported_not_swallowed() {
    let dir = simple("cerror", "int value(void) { return missing_symbol; }\n", "");
    let o = dg(&dir, &["build"]);
    let se = text(&o.stderr);
    assert!(!o.status.success());
    assert!(se.contains("missing_symbol"), "{se}");
}

#[test]
fn a_missing_source_file_is_an_error() {
    let m = manifest("");
    let dir = project(
        "nosrc",
        &[
            ("dg.toml", &m),
            ("src/main.dg", MAIN),
            ("csrc/lib.h", HEADER),
        ],
    );
    let o = dg(&dir, &["build"]);
    assert!(!o.status.success());
    assert!(!text(&o.stderr).is_empty());
}

#[test]
fn a_missing_header_is_an_error() {
    let m = manifest("");
    let dir = project(
        "nohdr",
        &[
            ("dg.toml", &m),
            ("src/main.dg", MAIN),
            ("csrc/lib.c", "int value(void) { return 3; }\n"),
        ],
    );
    let o = dg(&dir, &["build"]);
    assert!(!o.status.success());
    assert!(text(&o.stderr).contains("lib.h"), "{}", text(&o.stderr));
}

/// The same project cross-compiled: the C dep is built for the target (zig), and the file says so.
#[test]
fn cross_targets_get_the_right_machine_code() {
    let dir = simple("cross", "int value(void) { return 5; }\n", "");
    let out = dir.join("out");
    fs::create_dir_all(&out).unwrap();
    for (target, check) in [
        ("linux-arm64", "elf:183"),
        ("linux-riscv64", "elf:243"),
        ("linux-x64", "elf:62"),
        ("windows-x64", "pe:x64"),
    ] {
        let exe = out.join(target);
        let o = dg(
            &dir,
            &["build", "--target", target, "-o", exe.to_str().unwrap()],
        );
        assert!(o.status.success(), "{target}: {}", text(&o.stderr));
        let b = fs::read(&exe).unwrap_or_else(|_| fs::read(exe.with_extension("exe")).unwrap());
        match check.split_once(':').unwrap() {
            ("elf", m) => {
                assert_eq!(&b[..4], b"\x7fELF", "{target}");
                assert_eq!(
                    u16::from_le_bytes([b[18], b[19]]).to_string(),
                    m,
                    "{target}"
                );
            }
            _ => {
                assert_eq!(&b[..2], b"MZ", "{target}");
                let pe = u32::from_le_bytes(b[0x3c..0x40].try_into().unwrap()) as usize;
                assert_eq!(&b[pe..pe + 4], b"PE\0\0", "{target}");
                assert_eq!(
                    u16::from_le_bytes([b[pe + 4], b[pe + 5]]),
                    0x8664,
                    "{target}"
                );
            }
        }
    }
}

/// A url dep: with the archive's tree already in the sealed cache (keyed by its SHA-256) nothing is downloaded.
#[test]
fn url_dep_is_served_from_the_sealed_cache() {
    // a hash per process: two runs sharing one home directory must not delete each other's tree
    let sha = format!(
        "{:064x}",
        0x5eed_0000_0000_0000_u64 + u64::from(std::process::id())
    );
    let sha = sha.as_str();
    #[allow(deprecated)]
    let Some(home) = std::env::home_dir() else {
        return;
    };
    let cache = home.join(".dg").join("cache").join("src").join(sha);
    struct Cleanup(PathBuf);
    impl Drop for Cleanup {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }
    let _cleanup = Cleanup(cache.clone());
    let _ = fs::remove_dir_all(&cache);
    fs::create_dir_all(&cache).unwrap();
    fs::write(cache.join("lib.h"), HEADER).unwrap();
    fs::write(cache.join("lib.c"), "int value(void) { return 77; }\n").unwrap();
    let m = format!("[package]\nname = \"cd\"\nversion = \"0.1.0\"\n\n[c-deps.lib]\nurl = \"https://example.invalid/lib.tar.gz\"\nsha256 = \"{sha}\"\ninclude = [\".\"]\nsources = [\"lib.c\"]\n");
    let dir = project("url", &[("dg.toml", &m), ("src/main.dg", MAIN)]);
    let got = run_ok(&dir);
    let lock = fs::read_to_string(dir.join("dg.lock")).unwrap_or_default();
    assert_eq!(got, "77");
    assert!(lock.contains(sha), "dg.lock records the hash: {lock}");
}

/// S10: a url dep without `sha256` and without a lock entry would be trust-on-first-use; with a wrong hash in the
/// manifest the cached tree of that hash is simply absent, so the build must fail rather than use another tree.
#[test]
fn url_dep_with_an_unknown_hash_is_not_built_from_anything_else() {
    let m = "[package]\nname = \"cd\"\nversion = \"0.1.0\"\n\n[c-deps.lib]\nurl = \"https://example.invalid/none.tar.gz\"\nsha256 = \"0000000000000000000000000000000000000000000000000000000000000001\"\ninclude = [\".\"]\nsources = [\"lib.c\"]\n";
    let dir = project("url-miss", &[("dg.toml", m), ("src/main.dg", MAIN)]);
    let o = dg(&dir, &["build"]);
    assert!(!o.status.success());
}
