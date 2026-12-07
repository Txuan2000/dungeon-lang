//! tests/run and tests/panic compiled to JS and executed with `node` (skipped without node).

use dng_ast::SourceMap;
use dng_front::TargetInfo;
use std::path::{Path, PathBuf};
use std::process::Command;

fn root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
}

fn have_node() -> bool {
    let ok = Command::new("node").arg("--version").output().is_ok();
    if !ok {
        println!("node không có trên PATH: bỏ qua test");
    }
    ok
}

/// Compile a `.dng` file for the JS target; `Err(Skip)` when it needs FFI / threads.
enum Built {
    Js(String),
    Skip(String),
}

fn build(path: &Path) -> Result<Built, String> {
    let src = std::fs::read_to_string(path).unwrap().replace('\r', "");
    let mut sm = SourceMap::default();
    let id = sm.add(path.display().to_string(), src.clone());
    let target = TargetInfo {
        os: "none".into(),
        arch: "wasm32".into(),
    };
    match dng_front::compile(&mut sm, id, &target, None) {
        Ok(out) => match dng_jsgen::emit_js(&out.program) {
            Ok(js) => Ok(Built::Js(js)),
            Err(e) => Ok(Built::Skip(e)),
        },
        Err(d) if src.contains("import c ") || src.contains("std.thread") => {
            Ok(Built::Skip(d[0].msg.clone()))
        }
        Err(d) => Err(format!("lỗi biên dịch: {}", d[0].msg)),
    }
}

fn run_node(js: &str, tag: &str) -> std::process::Output {
    let file = std::env::temp_dir().join(format!("dng_jsgen_{}_{tag}.js", std::process::id()));
    std::fs::write(&file, js).unwrap();
    let out = Command::new("node")
        .arg(&file)
        .current_dir(root())
        .output()
        .unwrap();
    let _ = std::fs::remove_file(&file);
    out
}

fn files(dir: &str) -> Vec<PathBuf> {
    let mut v: Vec<PathBuf> = std::fs::read_dir(root().join(dir))
        .unwrap()
        .map(|e| e.unwrap().path())
        .filter(|p| p.extension().is_some_and(|e| e == "dng"))
        .collect();
    v.sort();
    v
}

#[test]
fn run_corpus() {
    if !have_node() {
        return;
    }
    let (mut pass, mut skipped, mut failed) = (0, vec![], vec![]);
    for p in files("tests/run") {
        let name = p.file_name().unwrap().to_string_lossy().to_string();
        match build(&p) {
            Err(e) => failed.push(format!("{name}: {e}")),
            Ok(Built::Skip(why)) => skipped.push(format!("{name} ({why})")),
            Ok(Built::Js(js)) => {
                let want = std::fs::read_to_string(p.with_extension("out"))
                    .unwrap()
                    .replace('\r', "");
                let out = run_node(&js, &name);
                let got = String::from_utf8_lossy(&out.stdout).replace('\r', "");
                if got == want && out.status.success() {
                    pass += 1;
                } else {
                    failed.push(format!(
                        "{name}: exit {:?}\n--- got\n{got}\n--- want\n{want}\n--- stderr\n{}",
                        out.status.code(),
                        String::from_utf8_lossy(&out.stderr)
                    ));
                }
            }
        }
    }
    println!("tests/run: {pass} passed, {} skipped:", skipped.len());
    for s in &skipped {
        println!("  skipped {s}");
    }
    assert!(failed.is_empty(), "{}", failed.join("\n\n"));
}

#[test]
fn panic_corpus() {
    if !have_node() {
        return;
    }
    let (mut pass, mut skipped, mut failed) = (0, vec![], vec![]);
    for p in files("tests/panic") {
        let name = p.file_name().unwrap().to_string_lossy().to_string();
        let src = std::fs::read_to_string(&p).unwrap().replace('\r', "");
        let want = src
            .lines()
            .find_map(|l| l.strip_prefix("# expect-panic:"))
            .map(|s| s.trim().to_string())
            .unwrap_or_default();
        match build(&p) {
            Err(e) => failed.push(format!("{name}: {e}")),
            Ok(Built::Skip(why)) => skipped.push(format!("{name} ({why})")),
            Ok(Built::Js(js)) => {
                let out = run_node(&js, &name);
                let err = String::from_utf8_lossy(&out.stderr).to_string();
                if out.status.code() == Some(101) && err.contains(&want) {
                    pass += 1;
                } else {
                    failed.push(format!(
                        "{name}: exit {:?}, stderr: {err}",
                        out.status.code()
                    ));
                }
            }
        }
    }
    println!("tests/panic: {pass} passed, {} skipped:", skipped.len());
    for s in &skipped {
        println!("  skipped {s}");
    }
    assert!(failed.is_empty(), "{}", failed.join("\n\n"));
}

#[test]
fn no_eval() {
    let p = root().join("tests/run/01_arithmetic.dng");
    let Ok(Built::Js(js)) = build(&p) else {
        panic!("01_arithmetic must compile to JS");
    };
    assert!(!js.contains("eval(") && !js.contains("Function("));
    assert!(js.starts_with("\"use strict\";"));
}

/// Compile an inline program to JS and run it with node.
fn run_src(src: &str, tag: &str) -> std::process::Output {
    let p = std::env::temp_dir().join(format!("dng_jsgen_{}_{tag}.dng", std::process::id()));
    std::fs::write(&p, src).unwrap();
    let b = build(&p);
    let _ = std::fs::remove_file(&p);
    let js = match b {
        Ok(Built::Js(js)) => js,
        Ok(Built::Skip(e)) | Err(e) => panic!("{tag}: must compile to JS: {e}"),
    };
    run_node(&js, tag)
}

#[test]
fn i64_u64_to_f32_rounds_once() {
    if !have_node() {
        return;
    }
    // Each value is chosen so that going through f64 first rounds to the f32 tie point and then to even,
    // while the exact integer lies above (or below) it.
    let signed: [i64; 4] = [
        (1 << 60) + (1 << 36) + 1,
        -((1 << 60) + (1 << 36) + 1),
        (1 << 61) + (1 << 37) + 3,
        i64::MIN + 1,
    ];
    let unsigned: [u64; 2] = [(1 << 63) + (1 << 39) + (1 << 9), (1 << 62) + (1 << 38) + 5];
    assert_ne!(
        ((1i64 << 60) + (1 << 36) + 1) as f64 as f32,
        ((1i64 << 60) + (1 << 36) + 1) as f32
    );
    let (mut src, mut want) = (String::from("fn main():\n"), String::new());
    for v in signed {
        src += &format!("    let a: i64 = {v}\n    print(a.to_f32().to_i64())\n");
        want += &format!("{}\n", (v as f32) as i64);
    }
    for v in unsigned {
        src += &format!("    let a: u64 = {v}\n    print(a.to_f32().to_u64())\n");
        want += &format!("{}\n", (v as f32) as u64);
    }
    let out = run_src(&src, "i2f32");
    assert_eq!(
        String::from_utf8_lossy(&out.stdout).replace('\r', ""),
        want,
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
}

#[test]
fn read_file_errors_match_c_runtime() {
    if !have_node() {
        return;
    }
    let bad = std::env::temp_dir().join(format!("dng_jsgen_{}_badutf8.bin", std::process::id()));
    std::fs::write(&bad, [0x66, 0xff, 0x6f]).unwrap();
    let bad = bad.to_string_lossy().replace('\\', "/");
    // (path, line the C runtime prints; see dng_fs_read_file in dng_rt.h on Linux/glibc)
    let cases = [
        (
            "no-such-file.txt".to_string(),
            "NotFound no-such-file.txt".to_string(),
        ),
        ("".to_string(), "NotFound ".to_string()),
        ("tests".to_string(), "Io tests: lỗi đọc file".to_string()),
        // Windows reports ENOENT for a path through a file; only POSIX gives ENOTDIR
        #[cfg(unix)]
        (
            "Cargo.toml/x".to_string(),
            "Io Cargo.toml/x: Not a directory".to_string(),
        ),
        (bad.clone(), format!("Io {bad}: không phải UTF-8 hợp lệ")),
    ];
    let mut src = String::from(
        "import std.fs\n\nfn show(r: Result[str, fs.Error]):\n    match r:\n        Ok(t) => print(\"ok\")\n        Err(e) => describe(e)\n\nfn describe(e: fs.Error):\n    match e:\n        fs.Error.NotFound(m) => print(f\"NotFound {m}\")\n        fs.Error.Io(m) => print(f\"Io {m}\")\n\nfn main():\n",
    );
    let mut want = String::new();
    for (p, w) in &cases {
        src += &format!("    show(fs.read_text(\"{p}\"))\n");
        want += &format!("{w}\n");
    }
    let out = run_src(&src, "readerr");
    let _ = std::fs::remove_file(&bad);
    assert_eq!(
        String::from_utf8_lossy(&out.stdout).replace('\r', ""),
        want,
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
}

#[test]
fn deep_recursion_behaves_like_c_crash() {
    if !have_node() {
        return;
    }
    let src = "fn f(n: int) -> int:\n    return f(n + 1) + 1\n\nfn main():\n    print(\"before\")\n    print(f(0))\n";
    let out = run_src(src, "deeprec");
    let err = String::from_utf8_lossy(&out.stderr);
    assert_eq!(
        String::from_utf8_lossy(&out.stdout).replace('\r', ""),
        "before\n"
    );
    assert!(!err.contains("RangeError") && err.is_empty(), "{err}");
    assert!(!out.status.success());
    #[cfg(unix)]
    {
        use std::os::unix::process::ExitStatusExt;
        assert_eq!(out.status.signal(), Some(11));
    }
}

#[test]
fn deep_recursion_panics_like_native() {
    if !have_node() {
        return;
    }
    let src = "fn f(n: int) -> int:\n    return f(n + 1) + 1\n\nfn main():\n    print(\"before\")\n    print(f(0))\n";
    let out = run_src(src, "deeprec2");
    let err = String::from_utf8_lossy(&out.stderr).replace('\r', "");
    assert_eq!(
        String::from_utf8_lossy(&out.stdout).replace('\r', ""),
        "before\n"
    );
    assert_eq!(err, "panic: tràn ngăn xếp (đệ quy quá sâu)\n");
    assert_eq!(out.status.code(), Some(101));
}
