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

const RUN_ON_A_C_THREAD: &str = r#"#include "lib.h"
#ifdef _WIN32
#include <windows.h>
static DWORD WINAPI body(LPVOID f) { ((int32_t (*)(int32_t))f)(7); return 0; }
void on_c_thread(int32_t (*f)(int32_t)) {
    HANDLE t = CreateThread(NULL, 0, body, (LPVOID)f, 0, NULL);
    WaitForSingleObject(t, INFINITE);
}
#else
#include <pthread.h>
static void* body(void* f) { ((int32_t (*)(int32_t))f)(7); return 0; }
void on_c_thread(int32_t (*f)(int32_t)) {
    pthread_t t;
    if (pthread_create(&t, 0, body, (void*)f) == 0) pthread_join(t, 0);
}
#endif
"#;

fn callback_on_a_c_thread(name: &str, body: &str) -> Output {
    let main = format!(
        "import c \"lib.h\"\nimport std.net\nimport std.os\n\nfn body(n: i32) -> i32:\n    {body}\n    return n\n\n@safe\nfn start():\n    unsafe:\n        on_c_thread(body)\n\nfn main():\n    start()\n    print(\"done\")\n"
    );
    let dir = project(
        name,
        &[
            ("dg.toml", &manifest("")),
            ("src/main.dg", &main),
            (
                "csrc/lib.h",
                "#pragma once\n#include <stdint.h>\nvoid on_c_thread(int32_t (*f)(int32_t));\n",
            ),
            ("csrc/lib.c", RUN_ON_A_C_THREAD),
        ],
    );
    dg(&dir, &["run"])
}

#[test]
fn a_callback_on_a_thread_of_c_stays_off_the_event_loop() {
    for (k, call) in [
        "let l = net.listen(\"127.0.0.1:0\")",
        "let u = net.udp_bind(\"127.0.0.1:0\")",
        "let c = net.tls_config(\"\", \"\")",
    ]
    .into_iter()
    .enumerate()
    {
        let o = callback_on_a_c_thread(&format!("c-thread-{k}"), call);
        let err = text(&o.stderr);
        assert_eq!(
            o.status.code(),
            Some(101),
            "{call}: {}{err}",
            text(&o.stdout)
        );
        assert!(
            err.contains("executor chỉ chạy trên thread của `main`"),
            "{call}: {err}"
        );
    }
    let o = callback_on_a_c_thread("c-thread-plain", "print(n, net.local_ips().len() >= 0)");
    assert!(o.status.success(), "{}{}", text(&o.stdout), text(&o.stderr));
    assert_eq!(text(&o.stdout), "7 true\ndone\n");
}

fn gaps(name: &str, header: &str, main: &str) -> PathBuf {
    let m = manifest("");
    project(
        name,
        &[
            ("dg.toml", &m),
            ("src/main.dg", main),
            ("csrc/lib.h", header),
            (
                "csrc/lib.c",
                "#include \"lib.h\"\nint value(void) { return 7; }\n",
            ),
        ],
    )
}

#[test]
fn unusable_c_names_are_announced_by_build_check_and_verify() {
    let dir = gaps(
        "gaps-note",
        "int value(void);\nlong double precise(long double x);\n#define TWICE(x) ((x) * 2)\n",
        MAIN,
    );
    let note = "ghi chú: \"lib.h\" có 2 khai báo C không dùng được hoặc chỉ dùng được một phần (TWICE, precise)";
    for args in [&["check"][..], &["build"], &["verify"]] {
        let err = text(&dg(&dir, args).stderr);
        let sorted = err.replace("(precise, TWICE)", "(TWICE, precise)");
        assert!(sorted.contains(note), "{args:?}: {err}");
        assert!(err.contains("`dg bindgen lib.h`"), "{args:?}: {err}");
    }
    let o = dg(&dir, &["run"]);
    assert_eq!(text(&o.stdout), "7\n");
    assert!(!text(&o.stderr).contains("khai báo C không dùng được"));
    let listed = text(&dg(&dir, &["bindgen", "lib.h"]).stdout);
    assert!(
        listed.contains("# bỏ qua: precise — `long double`"),
        "{listed}"
    );
    assert!(listed.contains("int TWICE_int(int x)"), "{listed}");
}

#[test]
fn a_header_without_gaps_prints_no_note() {
    let dir = simple("gaps-none", "int value(void) { return 1; }\n", "");
    let err = text(&dg(&dir, &["check"]).stderr);
    assert!(!err.contains("ghi chú"), "{err}");
}

#[test]
fn a_function_without_c_code_names_the_function_and_the_fix() {
    let dir = gaps(
        "gaps-link",
        "int value(void);\nint missing_part(void);\n",
        "import c \"lib.h\" as l\n\n@safe\nfn main():\n    unsafe:\n        print(l.missing_part())\n",
    );
    for args in [
        &["build"][..],
        &["build", "--release"],
        &["build", "--backend", "c"],
    ] {
        let o = dg(&dir, args);
        let err = text(&o.stderr);
        assert!(!o.status.success());
        assert!(
            err.contains("không tìm thấy mã của `missing_part`"),
            "{err}"
        );
        assert!(
            err.contains("`sources`") && !err.contains("lỗi nội bộ"),
            "{err}"
        );
    }
}

#[test]
fn a_file_under_src_uses_the_c_deps_of_its_project() {
    let m = manifest("");
    let entry = "import c \"lib.h\" as l\nimport c \"near.h\" as n\nimport tests.libs.files\n\n@test\n@safe\nfn same():\n    unsafe:\n        assert_eq(l.value(), 7)\n        assert_eq(n.near(), 3)\n\nfn main():\n    print(files.twice())\n";
    let module = "import c \"lib.h\" as l\n\n@safe\nfn twice() -> int:\n    unsafe:\n        return l.value().to_int() * 2\n\n@test\nfn same():\n    assert_eq(twice(), 14)\n";
    let dir = project(
        "file-in-project",
        &[
            ("dg.toml", &m),
            ("src/main.dg", MAIN),
            ("src/near.h", "static inline int near(void) { return 3; }\n"),
            ("src/other.dg", entry),
            ("src/tests/libs/files.dg", module),
            ("csrc/lib.h", HEADER),
            ("csrc/lib.c", "int value(void) { return 7; }\n"),
        ],
    );
    for (from, file) in [(&dir, "src/other.dg"), (&dir.join("src"), "other.dg")] {
        let o = dg(from, &["test", file]);
        let all = "test same ... ok\ntest tests.libs.files.same ... ok\nkết quả: 2 đạt, 0 lỗi\n";
        assert_eq!(text(&o.stdout), all, "{}", text(&o.stderr));
        let o = dg(from, &["test", file, "libs.files"]);
        assert!(text(&o.stdout).ends_with("kết quả: 1 đạt, 0 lỗi\n"));
        let o = dg(from, &["run", file]);
        assert_eq!(text(&o.stdout), "14\n", "{}", text(&o.stderr));
        assert!(dg(from, &["check", file]).status.success());
        let exe = format!("other{}", std::env::consts::EXE_SUFFIX);
        let built = fs::read_dir(from.join("build")).unwrap().flatten();
        assert!(built.into_iter().any(|d| d.path().join(&exe).is_file()));
    }
    assert_eq!(run_ok(&dir), "7");
}

#[test]
fn a_file_outside_src_does_not_read_the_project() {
    let m = manifest("");
    let dir = project(
        "file-outside-src",
        &[
            ("dg.toml", &m),
            ("alone.dg", "fn main():\n    print(1)\n"),
            ("needs.dg", MAIN),
            ("csrc/lib.h", HEADER),
        ],
    );
    let o = dg(&dir, &["run", "alone.dg"]);
    assert_eq!(text(&o.stdout), "1\n", "{}", text(&o.stderr));
    let err = text(&dg(&dir, &["check", "needs.dg"]).stderr);
    assert!(err.contains("nằm ngoài `src/` của project"), "{err}");
}
