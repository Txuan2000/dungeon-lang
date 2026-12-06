//! Corpus test: every `tests/run/*.dng` and `tests/panic/*.dng` is compiled, optimized, validated,
//! emitted to C before and after optimization, and both executables must behave identically.
//! Skipped (with a note) when the pinned zig is missing. Files that need a C-header callback
//! (`import c`) fail to compile without one and are skipped and listed.
use dng_front::TargetInfo;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::Mutex;

fn zig() -> Option<PathBuf> {
    let home = std::env::var_os("USERPROFILE").or_else(|| std::env::var_os("HOME"))?;
    let mut dirs: Vec<_> = std::fs::read_dir(PathBuf::from(home).join(".dng/toolchain"))
        .ok()?
        .flatten()
        .map(|e| e.path())
        .collect();
    dirs.sort();
    dirs.iter()
        .rev()
        .flat_map(|d| ["zig.exe", "zig"].map(|e| d.join(e)))
        .find(|p| p.is_file())
}

#[derive(PartialEq, Debug)]
struct Out {
    stdout: Vec<u8>,
    stderr: Vec<u8>,
    code: Option<i32>,
}

fn build_run(zig: &Path, dir: &Path, name: &str, c: &str, cwd: &Path) -> Out {
    let src = dir.join(format!("{name}.c"));
    let exe = dir.join(format!("{name}.exe"));
    std::fs::write(&src, c).unwrap();
    let mut cmd = Command::new(zig);
    cmd.args(["cc", "-Wno-unused-command-line-argument"])
        .args(["-std=c11", "-fwrapv", "-fno-strict-aliasing", "-O0"])
        .arg(&src)
        .arg("-o")
        .arg(&exe);
    // same rule as toolchain::link_c: std.net needs WinSock on Windows
    if cfg!(windows) && c.contains("#define DNG_NET 1") {
        cmd.arg("-lws2_32");
    }
    let o = cmd.output().expect("run zig");
    assert!(
        o.status.success(),
        "C compile failed for {name}:\n{}",
        String::from_utf8_lossy(&o.stderr)
    );
    let o = Command::new(&exe)
        .current_dir(cwd)
        .stdin(Stdio::null())
        .output()
        .unwrap();
    Out {
        stdout: o.stdout,
        stderr: o.stderr,
        code: o.status.code(),
    }
}

#[test]
fn corpus_behaves_identically() {
    let Some(zig) = zig() else {
        eprintln!("NOTE: pinned zig not found under ~/.dng/toolchain; corpus test skipped");
        return;
    };
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let tmp = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join("opt-corpus");
    std::fs::create_dir_all(&tmp).unwrap();
    let mut files = vec![];
    for d in ["tests/run", "tests/panic"] {
        let mut v: Vec<_> = std::fs::read_dir(root.join(d))
            .unwrap()
            .flatten()
            .map(|e| e.path())
            .filter(|p| p.extension().is_some_and(|e| e == "dng"))
            .collect();
        v.sort();
        files.extend(v);
    }
    let skipped = Mutex::new(vec![]);
    let passed = Mutex::new(vec![]);
    let failed = Mutex::new(vec![]);
    let total = Mutex::new(dng_opt::Stats::default());
    let next = Mutex::new(files.iter());
    std::thread::scope(|s| {
        for _ in 0..4 {
            s.spawn(|| loop {
                let Some(path) = next.lock().unwrap().next() else {
                    return;
                };
                let name = path.file_stem().unwrap().to_str().unwrap().to_string();
                let mut sm = dng_ast::SourceMap::default();
                let src = std::fs::read_to_string(path).unwrap();
                let id = sm.add(path.display().to_string(), src);
                let target = TargetInfo {
                    os: "windows".into(),
                    arch: "x86_64".into(),
                };
                let mut prog = match dng_front::compile(&mut sm, id, &target, None) {
                    Ok(o) => o.program,
                    Err(_) => {
                        skipped.lock().unwrap().push(name);
                        continue;
                    }
                };
                // same pipeline as `dng build`: async fns become state machines before opt/cgen
                dng_ir::asynclower::lower(&mut prog);
                let c0 = dng_cgen::emit_c(&prog);
                let st = dng_opt::optimize_stats(&mut prog);
                if let Err(e) = dng_ir::validate::validate(&prog) {
                    failed
                        .lock()
                        .unwrap()
                        .push(format!("{name}: invalid IR: {e:?}"));
                    continue;
                }
                let c1 = dng_cgen::emit_c(&prog);
                let a = build_run(&zig, &tmp, &format!("{name}_orig"), &c0, &root);
                let b = build_run(&zig, &tmp, &format!("{name}_opt"), &c1, &root);
                if a == b {
                    passed.lock().unwrap().push(name);
                    let mut t = total.lock().unwrap();
                    t.folded += st.folded;
                    t.branch_stmts += st.branch_stmts;
                    t.dead_stmts += st.dead_stmts;
                    t.unused_stmts += st.unused_stmts;
                    t.propagated += st.propagated;
                } else {
                    failed
                        .lock()
                        .unwrap()
                        .push(format!("{name}: output differs"));
                }
            });
        }
    });
    let (skipped, passed, failed, total) = (
        skipped.into_inner().unwrap(),
        passed.into_inner().unwrap(),
        failed.into_inner().unwrap(),
        total.into_inner().unwrap(),
    );
    eprintln!(
        "corpus: {} passed, {} skipped {:?}, {} failed\nstats: {:?} (statements removed: {})",
        passed.len(),
        skipped.len(),
        skipped,
        failed.len(),
        total,
        total.removed()
    );
    assert!(failed.is_empty(), "{failed:#?}");
    assert!(!passed.is_empty(), "no corpus file compiled");
}
