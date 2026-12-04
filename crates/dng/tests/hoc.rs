//! "Học Dungeon trong 30 phút" and `dng doc`: the tutorial's code is real (every ```dng block is a
//! verbatim excerpt of an `examples/hoc` program), the examples are the corpus programs, and the
//! generated std reference matches its golden file. Running needs zig (skipped when not installed).
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

fn root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
}

fn dng(args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_dng"))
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
    std::fs::read_dir(home.join(".dng").join("toolchain"))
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
        .filter(|p| p.extension().is_some_and(|e| e == "dng"))
        .collect();
    v.sort();
    v
}

#[test]
fn doc_math_matches_golden() {
    let out = Path::new(env!("CARGO_TARGET_TMPDIR")).join("doc_out");
    let o = dng(&["doc", "--out", out.to_str().unwrap()]);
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
    for f in ["main.dng", "geometry.dng"] {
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
        while let Some(i) = rest.find("```dng\n") {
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
        let stem = name.trim_end_matches(".dng");
        if stem.starts_with("13_") {
            // `dng test` program: expected output is checked in `testing_example`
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
        let o = dng(&["fmt", "--check", p.to_str().unwrap()]);
        assert!(o.status.success(), "{}: cần `dng fmt`", p.display());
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
        let o = dng(&["check", p.to_str().unwrap()]);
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
    let o = dng(&["test", "examples/hoc/13_testing.dng"]);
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
    let o = Command::new(env!("CARGO_BIN_EXE_dng"))
        .current_dir(root().join("examples/hoc/09_modules"))
        .args(["run", "main.dng"])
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
    // the module name comes from the file name, hence the copy called fast_sum.dng
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join("hoc_py");
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::copy(
        root().join("examples/hoc/15_python.dng"),
        dir.join("fast_sum.dng"),
    )
    .unwrap();
    let o = Command::new(env!("CARGO_BIN_EXE_dng"))
        .current_dir(&dir)
        .args(["build", "--python", "fast_sum.dng", "-o", "fast_sum.pyd"])
        .output()
        .unwrap();
    assert!(o.status.success(), "{}", String::from_utf8_lossy(&o.stderr));
}
