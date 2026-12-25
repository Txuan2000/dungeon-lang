//! "Học Dungeon trong 30 phút" and `dg doc`: the tutorial's code is real (every ```dg block is a
//! verbatim excerpt of an `examples/hoc` program), the examples are the corpus programs, and the
//! generated std reference matches its golden file. Running needs zig (skipped when not installed).
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

fn root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
}

fn dg(args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_dg"))
        .args(args)
        .current_dir(root())
        .output()
        .unwrap()
}

fn text(p: &Path) -> String {
    std::fs::read_to_string(p)
        .unwrap_or_else(|e| panic!("{}: {e}", p.display()))
        .replace("\r\n", "\n")
}

fn stdout(o: &Output) -> String {
    String::from_utf8_lossy(&o.stdout).replace("\r\n", "\n")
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

/// Single-file examples (not the module project), sorted.
fn examples() -> Vec<PathBuf> {
    let mut v: Vec<PathBuf> = std::fs::read_dir(root().join("examples/hoc"))
        .unwrap()
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.extension().is_some_and(|e| e == "dg"))
        .collect();
    v.sort();
    v
}

#[test]
fn doc_math_matches_golden() {
    let out = Path::new(env!("CARGO_TARGET_TMPDIR")).join("doc_out");
    let o = dg(&["doc", "--out", out.to_str().unwrap()]);
    assert!(o.status.success(), "{}", String::from_utf8_lossy(&o.stderr));
    assert_eq!(
        text(&out.join("math.md")),
        text(&root().join("tests/doc/math.md"))
    );
    let index = text(&out.join("index.md"));
    for m in [
        "prelude", "fs", "io", "os", "path", "time", "json", "math", "random", "crypto", "thread",
    ] {
        assert!(out.join(format!("{m}.md")).is_file(), "thiếu {m}.md");
        assert!(index.contains(&format!("({m}.md)")), "index thiếu {m}");
    }
    // helpers marked `## @internal` and `*_raw` shims stay out of the reference
    assert!(!text(&out.join("path.md")).contains("root_len"));
    assert!(!text(&out.join("fs.md")).contains("read_file_raw"));
}

#[test]
fn tutorial_code_blocks_are_excerpts_of_examples() {
    let mut sources: Vec<String> = examples().iter().map(|p| text(p)).collect();
    for f in ["main.dg", "geometry.dg"] {
        sources.push(text(&root().join("examples/hoc/09_modules").join(f)));
    }
    let mut checked = 0;
    for entry in std::fs::read_dir(root().join("docs/hoc-dungeon")).unwrap() {
        let p = entry.unwrap().path();
        if p.extension().is_none_or(|e| e != "md") {
            continue;
        }
        let md = text(&p);
        let mut rest = md.as_str();
        while let Some(i) = rest.find("```dg\n") {
            let body = &rest[i + 7..];
            let end = body.find("```").expect("khối mã không đóng");
            let block = body[..end].trim_end();
            assert!(
                sources.iter().any(|s| s.contains(block)),
                "{}: khối mã không phải nguyên văn của examples/hoc:\n{block}",
                p.display()
            );
            checked += 1;
            rest = &body[end + 3..];
        }
    }
    assert!(checked >= 20, "chỉ kiểm {checked} khối");
}

#[test]
fn examples_are_in_the_corpus_with_expected_output() {
    for p in examples() {
        let name = p.file_name().unwrap().to_str().unwrap().to_string();
        let stem = name.trim_end_matches(".dg");
        if stem.starts_with("13_") {
            // `dg test` program: expected output is checked in `testing_example`
            assert!(p.with_extension("out").is_file());
            continue;
        }
        let dir = if stem.starts_with("11_") {
            "tests/stdin"
        } else {
            "tests/run"
        };
        let copy = root().join(dir).join(format!("hoc_{name}"));
        assert_eq!(text(&p), text(&copy), "{name}: bản trong {dir} lệch");
        let out = p.with_extension("out");
        assert_eq!(
            text(&out),
            text(&copy.with_extension("out")),
            "{stem}.out lệch"
        );
        if dir == "tests/stdin" {
            assert_eq!(
                text(&p.with_extension("in")),
                text(&copy.with_extension("in"))
            );
        }
    }
}

#[test]
fn examples_are_formatted() {
    for p in examples() {
        let o = dg(&["fmt", "--check", p.to_str().unwrap()]);
        assert!(o.status.success(), "{}: cần `dg fmt`", p.display());
    }
}

#[test]
fn examples_type_check() {
    if !zig_installed() {
        return; // `import c` needs zig to translate the header
    }
    for p in examples() {
        if p.to_str().unwrap().contains("13_testing") {
            continue; // no `main`: covered by `testing_example`
        }
        let o = dg(&["check", p.to_str().unwrap()]);
        assert!(
            o.status.success(),
            "{}: {}",
            p.display(),
            String::from_utf8_lossy(&o.stderr)
        );
    }
}

#[test]
fn testing_example() {
    if !zig_installed() {
        return;
    }
    let o = dg(&["test", "examples/hoc/13_testing.dg"]);
    assert!(o.status.success());
    assert_eq!(
        stdout(&o),
        text(&root().join("examples/hoc/13_testing.out"))
    );
}

#[test]
fn modules_example() {
    if !zig_installed() {
        return;
    }
    let o = Command::new(env!("CARGO_BIN_EXE_dg"))
        .current_dir(root().join("examples/hoc/09_modules"))
        .args(["run", "main.dg"])
        .output()
        .unwrap();
    assert!(o.status.success(), "{}", String::from_utf8_lossy(&o.stderr));
    assert_eq!(stdout(&o), "7\n0\n");
}

#[test]
fn python_example_builds() {
    if !zig_installed() {
        return;
    }
    // the module name comes from the file name, hence the copy called fast_sum.dg
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join("hoc_py");
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::copy(
        root().join("examples/hoc/15_python.dg"),
        dir.join("fast_sum.dg"),
    )
    .unwrap();
    let o = Command::new(env!("CARGO_BIN_EXE_dg"))
        .current_dir(&dir)
        .args(["build", "--python", "fast_sum.dg", "-o", "fast_sum.pyd"])
        .output()
        .unwrap();
    assert!(o.status.success(), "{}", String::from_utf8_lossy(&o.stderr));
}

#[test]
fn a_python_module_exports_only_its_entry_on_every_target() {
    if !zig_installed() {
        return;
    }
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join("python_llvm");
    std::fs::create_dir_all(&dir).unwrap();
    let source = root().join("tests/python/fast_sum.dg");
    std::fs::copy(source, dir.join("fast_sum.dg")).unwrap();
    let targets = [
        "windows-x64",
        "windows-arm64",
        "linux-x64",
        "linux-arm64",
        "macos-arm64",
    ];
    let release: &[&str] = &["--release", "--backend", "llvm"];
    let debug: &[&str] = &["--backend", "clif"];
    for (flags, target) in [release, debug]
        .into_iter()
        .flat_map(|flags| targets.map(|target| (flags, target)))
    {
        let build = Command::new(env!("CARGO_BIN_EXE_dg"))
            .current_dir(&dir)
            .args(["build", "--python"])
            .args(flags)
            .args(["fast_sum.dg", "--target", target, "-o", target])
            .output()
            .unwrap();
        let said = String::from_utf8_lossy(&build.stderr);
        assert!(build.status.success(), "{target} {flags:?}: {said}");
        assert!(!said.contains("ghi chú"), "{target} {flags:?}: {said}");
        let module = std::fs::read(dir.join(target)).unwrap();
        let holds = |name: &[u8]| module.windows(name.len()).any(|w| w == name);
        assert!(holds(b"PyInit_fast_sum\0"), "{target} {flags:?}");
        for internal in ["dg_u", "dg_w_", "dg_clifcb", "dg_helper_pyinit"] {
            let private_names_stay_in_the_file = target.starts_with("macos");
            assert!(
                private_names_stay_in_the_file || !holds(internal.as_bytes()),
                "{target} {flags:?}: {internal} is visible"
            );
        }
    }
}
