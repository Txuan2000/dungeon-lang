//! Features the Cranelift debug backend used to hand back to the C backend: escaping closures,
//! C callbacks with structs by value (and their panics), programs with c-deps, `dg test`.
//! Every program runs through both backends; stdout, stderr and exit code must be identical
//! and the clif run must not fall back. Skipped without zig.

use std::path::{Path, PathBuf};
use std::process::Command;

const NOTE: &str = "ghi chú: backend clif chưa hỗ trợ";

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

fn root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
}

type Out = (String, String, Option<i32>);

fn is_progress(line: &str) -> bool {
    line.starts_with("đang biên dịch")
        || line.starts_with("đang tải")
        || (line.starts_with("tải ") && line.contains("; thử lại sau "))
        || (line.starts_with("  ") && line.ends_with('%'))
}

#[test]
fn a_retried_download_is_progress_and_a_failed_one_is_not() {
    let failed = "tải https://sqlite.org/2026/sqlite-amalgamation-3540100.zip thất bại: io: failed to lookup address information: nodename nor servname provided, or not known";
    assert!(is_progress(&format!("{failed}; thử lại sau 1 giây")));
    assert!(!is_progress(failed));
}

fn dg(cwd: &Path, args: &[&str], extra: &[&str]) -> Out {
    let o = Command::new(env!("CARGO_BIN_EXE_dg"))
        .current_dir(cwd)
        .args(args)
        .args(extra)
        .output()
        .expect("run dg");
    (
        String::from_utf8_lossy(&o.stdout).into_owned(),
        String::from_utf8_lossy(&o.stderr).into_owned(),
        o.status.code(),
    )
}

/// `dg <args> --backend c|clif` in `cwd`: both must agree and clif must not fall back.
fn same(cwd: &Path, args: &[&str], what: &str) -> Out {
    let strip = |mut o: Out| {
        o.1 =
            o.1.lines()
                .filter(|l| !is_progress(l))
                .map(|l| format!("{l}\n"))
                .collect();
        o
    };
    let c = strip(dg(cwd, args, &["--backend", "c"]));
    let k = strip(dg(cwd, args, &["--backend", "clif"]));
    assert!(!k.1.contains(NOTE), "{what}: clif fell back: {}", k.1);
    assert_eq!(c, k, "{what}: backends differ");
    k
}

fn scratch(name: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("dg-clif-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    d
}

#[test]
fn escaping_closures() {
    if !zig_installed() {
        eprintln!("SKIPPED: zig toolchain not installed");
        return;
    }
    let dir = scratch("clo");
    let src = r#"struct Job:
    name: str
    run: fn(int) -> str

fn labeler(prefix: str) -> fn(int) -> str:
    return fn(i: int): f"{prefix}-{i}"

fn twice(f: owned fn(int) -> int) -> fn(int) -> int:
    return fn(x: int): f(f(x))

fn call(f: fn(int) -> int, v: int) -> int:
    return f(v)

fn main():
    let jobs = [Job(name="a", run=labeler("x")), Job(name="b", run=labeler("longer prefix that is heap allocated"))]
    for i in range(0, jobs.len()):
        print(jobs[i].name, jobs[i].run(i * 10))
    let r = jobs[1].run
    print(r(7))
    let t = twice(fn(x: int): x * 3)
    print(t(2), call(t, 5))
    var fs: list[fn(int) -> int] = []
    for i in range(0, 4):
        fs.push(fn(x: int): x + i)
    var total = 0
    for i in range(0, fs.len()):
        total = total + fs[i](100)
    print(total)
    let words = ["alpha", "beta"]
    let joined = fn(sep: str): words[0] + sep + words[1]
    print(joined("+"), joined(" and "))
    print(f"{t == t}") if false else print("done")
"#;
    // keep the program plain: drop the line above that only exists to be conditional
    let src = src.replace(
        "    print(f\"{t == t}\") if false else print(\"done\")\n",
        "    print(\"done\")\n",
    );
    std::fs::write(dir.join("clo.dg"), src).unwrap();
    let (out, err, code) = same(&dir, &["run", "clo.dg"], "closures");
    assert_eq!(code, Some(0), "{err}");
    assert!(out.contains("done"), "{out}");
    let _ = std::fs::remove_dir_all(&dir);
}

const CB_H: &str = "typedef struct Pt { int a; double b; } Pt;
typedef struct Big { long long v[4]; } Big;
typedef Pt (*PtOp)(Pt, int);
typedef Big (*BigOp)(Big, int);
Pt run_pt(PtOp f, Pt p, int n);
Big run_big(BigOp f, Big b, int n);
";
const CB_C: &str = "#include \"cb.h\"
Pt run_pt(PtOp f, Pt p, int n) { for (int i = 0; i < n; i++) p = f(p, i); return p; }
Big run_big(BigOp f, Big b, int n) { for (int i = 0; i < n; i++) b = f(b, i); return b; }
";
const CB_TOML: &str = "[package]
name = \"cbstruct\"
version = \"0.1.0\"

[c-deps.cb]
path = \"csrc\"
include = [\".\"]
sources = [\"cb.c\"]
";

fn cb_project(name: &str, main: &str) -> PathBuf {
    let d = scratch(name);
    std::fs::create_dir_all(d.join("csrc")).unwrap();
    std::fs::create_dir_all(d.join("src")).unwrap();
    std::fs::write(d.join("dg.toml"), CB_TOML).unwrap();
    std::fs::write(d.join("csrc/cb.h"), CB_H).unwrap();
    std::fs::write(d.join("csrc/cb.c"), CB_C).unwrap();
    std::fs::write(d.join("src/main.dg"), main).unwrap();
    d
}

fn cb_main(boom: bool) -> String {
    let bomb = if boom {
        "    if k == 2:\n        panic(\"callback boom\")\n"
    } else {
        ""
    };
    format!(
        "import c \"cb.h\" as m

fn step(p: m.Pt, k: i32) -> m.Pt:
{bomb}    return m.Pt(a=p.a + k, b=p.b * 2.0)

fn big_step(b: m.Big, k: i32) -> m.Big:
{bomb}    return m.Big(v=[b.v[0] + 1, b.v[1] * 2, b.v[2] - k.to_i64(), b.v[3]])

@safe
fn run_pt(p: m.Pt) -> m.Pt:
    unsafe:
        return m.run_pt(step, p, 4)

@safe
fn run_big(b: m.Big) -> m.Big:
    unsafe:
        return m.run_big(big_step, b, 4)

fn main():
    let p = run_pt(m.Pt(a=1, b=0.5))
    print(p.a, p.b)
    let b = run_big(m.Big(v=[10, 20, 30, 40]))
    print(b.v[0], b.v[1], b.v[2], b.v[3])
"
    )
}

#[test]
fn c_callbacks_with_structs_and_panics() {
    if !zig_installed() {
        eprintln!("SKIPPED: zig toolchain not installed");
        return;
    }
    let ok = cb_project("cb-ok", &cb_main(false));
    let (out, err, code) = same(&ok, &["run"], "struct callbacks");
    assert_eq!(code, Some(0), "{err}");
    assert!(out.starts_with("7 8"), "{out}");
    let bad = cb_project("cb-boom", &cb_main(true));
    let (_, err, code) = same(&bad, &["run"], "callback panic");
    assert_eq!(code, Some(101), "{err}");
    assert!(err.contains("panic: callback boom"), "{err}");
    let _ = std::fs::remove_dir_all(ok);
    let _ = std::fs::remove_dir_all(bad);
}

const HOLDS_OPAQUE_C_STRUCTS: [&str; 2] = ["10_c_whole_structs", "11_c_accessors"];

#[test]
fn c_dep_projects() {
    if !zig_installed() {
        eprintln!("SKIPPED: zig toolchain not installed");
        return;
    }
    let mut n = 0;
    for e in std::fs::read_dir(root().join("tests/ffi"))
        .unwrap()
        .flatten()
    {
        if e.path().join("dg.toml").is_file() {
            let name = e.path().display().to_string();
            n += 1;
            if HOLDS_OPAQUE_C_STRUCTS.iter().any(|p| name.ends_with(p)) {
                let (c, k) = (
                    dg(&e.path(), &["run"], &["--backend", "c"]),
                    dg(&e.path(), &["run"], &["--backend", "clif"]),
                );
                let has_clif = !cfg!(all(windows, target_arch = "aarch64"));
                assert_eq!(k.1.contains(NOTE), has_clif, "{name}: {}", k.1);
                assert_eq!((c.0, c.2), (k.0, k.2), "{name}: {}", k.1);
                assert_eq!(k.2, Some(0), "{name}: {}", k.1);
                continue;
            }
            let (_, err, code) = same(&e.path(), &["run"], &name);
            assert_eq!(code, Some(0), "{name}: {err}");
        }
    }
    assert!(n >= 3, "ffi projects: {n}");
}

#[test]
fn test_mode() {
    if !zig_installed() {
        eprintln!("SKIPPED: zig toolchain not installed");
        return;
    }
    for (name, code) in [("pass", 0), ("mixed", 1)] {
        // relative to the repo root (the cwd of `same`): panic locations print the path as given
        let f = format!("tests/test_cmd/{name}.dg");
        let (out, err, c) = same(&root(), &["test", &f], name);
        assert_eq!(c, Some(code), "{name}: {err}");
        let want = std::fs::read_to_string(root().join(format!("tests/test_cmd/{name}.expected")))
            .unwrap()
            .replace("\r\n", "\n");
        assert_eq!(out.replace("\r\n", "\n"), want, "{name}");
    }
    // a filter and a panic with a message in a test
    let dir = scratch("tm");
    std::fs::write(
        dir.join("t.dg"),
        "@test\nfn a_ok():\n    assert(true)\n\n@test\nfn b_div():\n    let z = 0\n    print(10 / z)\n",
    )
    .unwrap();
    let (out, err, c) = same(&dir, &["test", "t.dg"], "test with a panic");
    assert_eq!(c, Some(1), "{err}");
    assert!(out.contains("panic: chia cho 0"), "{out}");
    let (out, _, c) = same(&dir, &["test", "t.dg", "a_"], "test filter");
    assert_eq!(c, Some(0));
    assert!(out.contains("1 đạt, 0 lỗi"), "{out}");
    let _ = std::fs::remove_dir_all(dir);
}

/// A frame of tens of kilobytes needs stack probing (Windows commits the stack page by page).
#[test]
fn large_stack_frame() {
    if !zig_installed() {
        eprintln!("SKIPPED: zig toolchain not installed");
        return;
    }
    let dir = scratch("frame");
    let mut src = String::from("fn main():\n");
    for i in 0..1500 {
        src += &format!("    let v{i}: i64 = {i}\n    print(\"n\", v{i} * 2)\n");
    }
    std::fs::write(dir.join("big.dg"), src).unwrap();
    let (out, err, code) = same(&dir, &["run", "big.dg"], "large frame");
    assert_eq!(code, Some(0), "{err}");
    assert_eq!(out.lines().count(), 1500);
    let _ = std::fs::remove_dir_all(dir);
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

/// linux-x64: c-dep objects go through the own static-PIE linker (no zig link note), callbacks
/// with structs and escaping closures run as under the C backend.
#[test]
fn linux_features_under_wsl() {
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
    let tmp = scratch("linux");
    let mut projects: Vec<(PathBuf, Vec<&str>)> = std::fs::read_dir(root().join("tests/ffi"))
        .unwrap()
        .flatten()
        .filter(|e| e.path().join("dg.toml").is_file())
        .filter(|e| {
            let name = e.path().display().to_string();
            !HOLDS_OPAQUE_C_STRUCTS.iter().any(|p| name.ends_with(p))
        })
        .map(|e| (e.path(), vec!["build"]))
        .collect();
    projects.push((cb_project("cb-linux-ok", &cb_main(false)), vec!["build"]));
    projects.push((cb_project("cb-linux-boom", &cb_main(true)), vec!["build"]));
    for (n, (dir, args)) in projects.iter().enumerate() {
        let mut res = vec![];
        for (i, backend) in ["c", "clif"].into_iter().enumerate() {
            let exe = tmp.join(format!("p{n}-{i}"));
            let exe_s = exe.to_str().unwrap();
            let o = dg(
                dir,
                args,
                &["--target", "linux-x64", "--backend", backend, "-o", exe_s],
            );
            assert_eq!(o.2, Some(0), "{}: {}", dir.display(), o.1);
            if backend == "clif" {
                assert!(!o.1.contains(NOTE), "{}: fell back: {}", dir.display(), o.1);
                assert!(
                    !o.1.contains("linker riêng"),
                    "{}: own linker failed: {}",
                    dir.display(),
                    o.1
                );
            }
            let r = Command::new("wsl.exe")
                .args(["-e", &wsl_path(&exe)])
                .stdin(std::process::Stdio::null())
                .output()
                .unwrap();
            res.push((r.stdout, r.stderr, r.status.code()));
        }
        assert_eq!(res[0], res[1], "{}: linux backends differ", dir.display());
    }
    let _ = std::fs::remove_dir_all(tmp);
}

#[test]
#[cfg_attr(
    all(windows, target_arch = "aarch64"),
    ignore = "windows-arm64 chưa có Cranelift"
)]
fn owning_callback_matches_c() {
    if !zig_installed() {
        eprintln!("SKIPPED: zig toolchain not installed");
        return;
    }
    let dir = scratch("cbown");
    let src = "import c \"stdlib.h\"\n\n@safe\nfn by_value(a: ptr[u8], b: ptr[u8]) -> i32:\n    let tag = f\"owned heap string, long enough {1 + 1}\"\n    unsafe:\n        let x = a.cast[i32]().read()\n        if x == 9:\n            panic(f\"boom {tag}\")\n    return 0\n\n@safe\nfn sort_i32(xs: inout list[i32]):\n    unsafe:\n        qsort(xs.as_ptr().cast[u8](), xs.len().to_u64(), 4, by_value)\n\nfn main():\n    var xs: list[i32] = [5, 3, 9, 1, 7]\n    sort_i32(xs)\n";
    std::fs::write(dir.join("o.dg"), src).unwrap();
    let (_, err, code) = same(&dir, &["run", "o.dg"], "owning callback");
    assert_eq!(code, Some(101), "{err}");
    let _ = std::fs::remove_dir_all(dir);
}
