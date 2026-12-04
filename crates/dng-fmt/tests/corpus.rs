//! Every `.dng` in the repo: parseable → formats, idempotent (AST equality is checked inside
//! `format`); unparseable → `Err`, never a panic.
use std::path::{Path, PathBuf};

fn collect(dir: &Path, out: &mut Vec<PathBuf>) {
    let Ok(rd) = std::fs::read_dir(dir) else {
        return;
    };
    for e in rd.flatten() {
        let p = e.path();
        if p.is_dir() {
            collect(&p, out);
        } else if p.extension().is_some_and(|x| x == "dng") {
            out.push(p);
        }
    }
}

#[test]
fn corpus_formats_idempotently() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let mut files = vec![];
    for d in [
        "examples",
        "tests/run",
        "tests/fail",
        "crates/dng-front/std",
    ] {
        collect(&root.join(d), &mut files);
    }
    assert!(files.len() > 50, "found only {} files", files.len());
    let mut failures = vec![];
    for f in &files {
        let src = std::fs::read_to_string(f).unwrap();
        let parses = dng_parse::parse_file(0, &src, &mut 0).is_ok();
        match (dng_fmt::format(&src), parses) {
            (Ok(once), true) => match dng_fmt::format(&once) {
                Ok(twice) if twice == once => {
                    if std::env::var_os("DNG_FMT_CHURN").is_some()
                        && once != src.replace("\r\n", "\n")
                    {
                        let a: Vec<_> = src.lines().collect();
                        let b: Vec<_> = once.lines().collect();
                        let changed = b.iter().filter(|l| !a.contains(l)).count();
                        eprintln!(
                            "churn {}: {} lines -> {} lines, {} new/changed",
                            f.display(),
                            a.len(),
                            b.len(),
                            changed
                        );
                    }
                }
                Ok(_) => failures.push(format!("{}: not idempotent", f.display())),
                Err(e) => failures.push(format!("{}: second pass: {e}", f.display())),
            },
            (Err(e), true) => failures.push(format!("{}: {e}", f.display())),
            (Ok(_), false) => failures.push(format!("{}: unparseable but formatted", f.display())),
            (Err(_), false) => {}
        }
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}
