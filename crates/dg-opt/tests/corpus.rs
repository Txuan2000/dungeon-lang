//! Corpus test: every `tests/run/*.dg` and `tests/panic/*.dg` is compiled, optimized, validated,
//! emitted to C before and after optimization, and both executables must behave identically.
//! Skipped (with a note) when the pinned zig is missing. Files that need a C-header callback
//! (`import c`) fail to compile without one and are skipped and listed.
use dg_front::TargetInfo;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::Mutex;

fn zig() -> Option<PathBuf> {
    let home = std::env::var_os("USERPROFILE").or_else(|| std::env::var_os("HOME"))?;
    let mut dirs: Vec<_> = std::fs::read_dir(PathBuf::from(home).join(".dg/toolchain"))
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

fn tls_library_stubs(c: &str) -> String {
    let names: std::collections::BTreeSet<&str> = c
        .split("dgm_")
        .skip(1)
        .map(|rest| {
            let end = rest.find(|ch: char| !ch.is_ascii_alphanumeric() && ch != '_');
            &rest[..end.unwrap_or(rest.len())]
        })
        .collect();
    names
        .iter()
        .map(|n| format!("void dgm_{n}(void) {{ __builtin_trap(); }}\n"))
        .collect()
}

fn compile_c(zig: &Path, dir: &Path, name: &str, c: &str, target: Option<&str>) -> PathBuf {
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
    if cfg!(windows) && target.is_none() && c.contains("#define DG_NET 1") {
        cmd.arg("-lws2_32");
    }
    if let Some(target) = target {
        cmd.args(["-target", target]);
    }
    if cfg!(target_os = "macos") || target.is_some_and(|t| t.contains("macos")) {
        let stubs = dir.join(format!("{name}_tls.c"));
        std::fs::write(&stubs, tls_library_stubs(c)).unwrap();
        cmd.arg(stubs);
    }
    let o = cmd.output().expect("run zig");
    assert!(
        o.status.success(),
        "C compile failed for {name}:\n{}",
        String::from_utf8_lossy(&o.stderr)
    );
    exe
}

fn build_run(zig: &Path, dir: &Path, name: &str, c: &str, cwd: &Path) -> Out {
    let exe = compile_c(zig, dir, name, c, None);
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
fn network_programs_link_for_macos() {
    let Some(zig) = zig() else {
        eprintln!("NOTE: pinned zig not found under ~/.dg/toolchain; link test skipped");
        return;
    };
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tests/run/a61_http_drain.dg");
    let mut sm = dg_ast::SourceMap::default();
    let id = sm.add("server.dg", std::fs::read_to_string(path).unwrap());
    let target = TargetInfo {
        os: "macos".into(),
        arch: "aarch64".into(),
    };
    let Ok(out) = dg_front::compile(&mut sm, id, &target, None) else {
        panic!("a61_http_drain.dg does not compile");
    };
    let mut prog = out.program;
    dg_ir::asynclower::lower(&mut prog);
    let c = dg_cgen::emit_c(&prog);
    let dir = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join("opt-macos");
    std::fs::create_dir_all(&dir).unwrap();
    compile_c(&zig, &dir, "server", &c, Some("aarch64-macos"));
}

#[test]
fn corpus_behaves_identically() {
    let Some(zig) = zig() else {
        eprintln!("NOTE: pinned zig not found under ~/.dg/toolchain; corpus test skipped");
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
            .filter(|p| p.extension().is_some_and(|e| e == "dg"))
            .collect();
        v.sort();
        files.extend(v);
    }
    let skipped = Mutex::new(vec![]);
    let passed = Mutex::new(vec![]);
    let failed = Mutex::new(vec![]);
    let total = Mutex::new(dg_opt::Stats::default());
    let next = Mutex::new(files.iter());
    std::thread::scope(|s| {
        for _ in 0..4 {
            s.spawn(|| loop {
                let Some(path) = next.lock().unwrap().next() else {
                    return;
                };
                let name = path.file_stem().unwrap().to_str().unwrap().to_string();
                let mut sm = dg_ast::SourceMap::default();
                let src = std::fs::read_to_string(path).unwrap();
                let id = sm.add(path.display().to_string(), src);
                let target = TargetInfo {
                    os: "windows".into(),
                    arch: "x86_64".into(),
                };
                let mut prog = match dg_front::compile(&mut sm, id, &target, None) {
                    Ok(o) => o.program,
                    Err(_) => {
                        skipped.lock().unwrap().push(name);
                        continue;
                    }
                };
                // same pipeline as `dg build`: async fns become state machines before opt/cgen
                dg_ir::asynclower::lower(&mut prog);
                let c0 = dg_cgen::emit_c(&prog);
                let st = dg_opt::optimize_stats(&mut prog);
                if let Err(e) = dg_ir::validate::validate(&prog) {
                    failed
                        .lock()
                        .unwrap()
                        .push(format!("{name}: invalid IR: {e:?}"));
                    continue;
                }
                let c1 = dg_cgen::emit_c(&prog);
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
