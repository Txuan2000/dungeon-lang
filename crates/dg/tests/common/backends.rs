use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::Mutex;

struct Run {
    out: Vec<u8>,
    err: String,
    code: Option<i32>,
}

pub fn root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
}

pub fn zig_installed() -> bool {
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

pub fn programs() -> Vec<PathBuf> {
    let mut v = vec![];
    for d in ["tests/run", "tests/panic"] {
        for e in std::fs::read_dir(root().join(d))
            .expect("test dir")
            .flatten()
        {
            if e.path().extension().is_some_and(|x| x == "dg") {
                v.push(e.path());
            }
        }
    }
    v.sort();
    v
}

fn dg_run(args: &[&str], file: &Path) -> Run {
    let o = Command::new(env!("CARGO_BIN_EXE_dg"))
        .current_dir(root())
        .args(args)
        .arg(file)
        .output()
        .expect("run dg");
    Run {
        out: o.stdout,
        err: String::from_utf8_lossy(&o.stderr).into_owned(),
        code: o.status.code(),
    }
}

fn prepare_translate_c(args: &[&str]) {
    for f in programs() {
        if std::fs::read_to_string(&f)
            .is_ok_and(|s| s.contains("import c") || s.contains("import std.fetch"))
        {
            let _ = dg_run(args, &f);
        }
    }
}

fn run_all_twice(reference: &[&str], tested: &[&str]) -> Vec<(PathBuf, Run, Run)> {
    let queue = Mutex::new(programs().into_iter());
    let done = Mutex::new(vec![]);
    let threads = std::thread::available_parallelism().map_or(1, |n| n.get().min(8));
    std::thread::scope(|s| {
        for _ in 0..threads {
            s.spawn(|| loop {
                let Some(f) = queue.lock().unwrap().next() else {
                    break;
                };
                let (a, b) = (dg_run(reference, &f), dg_run(tested, &f));
                done.lock().unwrap().push((f, a, b));
            });
        }
    });
    let mut done = done.into_inner().unwrap();
    done.sort_by(|a, b| a.0.cmp(&b.0));
    done
}

fn first_difference(a: &[u8], b: &[u8]) -> String {
    let (a, b) = (String::from_utf8_lossy(a), String::from_utf8_lossy(b));
    let (mut a, mut b) = (a.lines(), b.lines());
    loop {
        match (a.next(), b.next()) {
            (None, None) => return "stdout giống nhau theo từng dòng".into(),
            (x, y) if x != y => return format!("stdout: {x:?}\n    vs: {y:?}"),
            _ => {}
        }
    }
}

fn without_thread_timing(err: &str) -> Vec<String> {
    let frame = |l: &str| l.starts_with("  gọi từ ") || l.starts_with("  đợi bởi ");
    let stuck = err.contains("panic: bế tắc: ");
    err.lines()
        .filter(|l| !(frame(l) && l.contains(".lambda")))
        .filter(|l| !(stuck && l.starts_with("  tại ")))
        .map(|l| match l.strip_prefix("  đợi bởi ") {
            Some(waiting) => format!("  gọi từ {waiting}"),
            None => l.to_string(),
        })
        .collect()
}

#[test]
fn a_thread_that_ends_before_the_await_is_not_a_difference() {
    let at_once = "panic: x\n  trong pick (a.dg:4)\n  gọi từ on_thread (a.dg:32)\n  gọi từ main.lambda3 (a.dg:56)\n  gọi từ main (a.dg:56)\n";
    let later = "panic: x\n  trong pick (a.dg:4)\n  đợi bởi on_thread (a.dg:32)\n  đợi bởi main (a.dg:56)\n";
    assert_eq!(without_thread_timing(at_once), without_thread_timing(later));
    for wrong in [
        later.replace(":32", ":33"),
        later.replace("  trong pick (a.dg:4)\n", ""),
    ] {
        assert_ne!(
            without_thread_timing(&wrong),
            without_thread_timing(at_once)
        );
    }
}

#[test]
fn either_thread_may_be_the_one_that_notices_a_deadlock() {
    let by_worker = "panic: bế tắc: không còn task nào\n  tại a.dg:13:11\n";
    let by_main = "panic: bế tắc: không còn task nào\n  tại b.dg:84:48\n";
    assert_eq!(
        without_thread_timing(by_worker),
        without_thread_timing(by_main)
    );
    let other = |s: &str| without_thread_timing(&s.replace("bế tắc: ", ""));
    assert_ne!(other(by_worker), other(by_main));
}

pub fn assert_same_output(reference: &[&str], tested: &[&str]) {
    prepare_translate_c(reference);
    let runs = run_all_twice(reference, tested);
    assert!(!runs.is_empty(), "no programs in tests/run and tests/panic");
    let diff: Vec<String> = runs
        .iter()
        .filter(|(_, a, b)| a.out != b.out || without_thread_timing(&a.err) != without_thread_timing(&b.err) || a.code != b.code)
        .map(|(f, a, b)| {
            format!(
                "{}: exit {:?} vs {:?}\n{}\n--- {reference:?} stderr\n{}\n--- {tested:?} stderr\n{}",
                f.display(),
                a.code,
                b.code,
                first_difference(&a.out, &b.out),
                a.err,
                b.err
            )
        })
        .collect();
    assert!(
        diff.is_empty(),
        "{} of {} programs differ:\n{}",
        diff.len(),
        runs.len(),
        diff.join("\n")
    );
    eprintln!(
        "{tested:?} matches {reference:?} on {} programs",
        runs.len()
    );
}
