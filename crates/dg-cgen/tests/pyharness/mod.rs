//! Test harness: C source of a Python extension (`emit_c_python`) -> `.pyd`/`.so` with the pinned
//! zig (or gcc/cc off Windows) -> run a script with the host `python`. Everything returns `None`
//! (the test skips itself) when python or a C compiler is missing.
#![allow(dead_code)]

use std::path::{Path, PathBuf};
use std::process::Command;

pub fn python() -> Option<&'static str> {
    let found = ["python", "python3"].into_iter().find(|p| {
        Command::new(p)
            .args(["-c", "pass"])
            .output()
            .is_ok_and(|o| o.status.success())
    });
    if found.is_none() {
        eprintln!("SKIPPED: python is not installed");
    }
    found
}

fn zig() -> Option<PathBuf> {
    let home = std::env::var_os("USERPROFILE").or_else(|| std::env::var_os("HOME"))?;
    let tc = PathBuf::from(home).join(".dg").join("toolchain");
    let mut dirs: Vec<_> = std::fs::read_dir(tc)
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

/// Builds module `name` from `c_src` (with `-DDG_ALLOC_CHECK`) into `dir`; true on success.
pub fn build_module(dir: &Path, name: &str, c_src: &str) -> Option<bool> {
    let zig = zig();
    if zig.is_none() && cfg!(windows) {
        eprintln!("SKIPPED: zig is not installed");
        return None;
    }
    std::fs::create_dir_all(dir).unwrap();
    let src = dir.join(format!("{name}.c"));
    std::fs::write(&src, format!("#define DG_ALLOC_CHECK 1\n{c_src}")).unwrap();
    let ext = if cfg!(windows) { "pyd" } else { "so" };
    let out = dir.join(format!("{name}.{ext}"));
    let mut cmd = match &zig {
        Some(z) => {
            let mut c = Command::new(z);
            c.args(["cc", "-Wno-unused-command-line-argument"]);
            c
        }
        None => Command::new("cc"),
    };
    cmd.current_dir(dir).args([
        "-std=c11",
        "-fno-strict-aliasing",
        "-fwrapv",
        "-O1",
        "-shared",
    ]);
    if cfg!(windows) {
        let mut def = String::from("LIBRARY python3.dll\nEXPORTS\n");
        for f in dg_cgen::PY_FUNCS {
            def.push_str(&format!("{f}\n"));
        }
        for v in dg_cgen::PY_DATA {
            def.push_str(&format!("{v} DATA\n"));
        }
        std::fs::write(dir.join("python3.def"), def).unwrap();
        let m = if std::env::consts::ARCH == "aarch64" {
            "arm64"
        } else {
            "i386:x86-64"
        };
        let o = Command::new(zig.as_ref().unwrap())
            .current_dir(dir)
            .args(["dlltool", "-d", "python3.def", "-l", "python3.lib", "-m", m])
            .output()
            .unwrap();
        assert!(
            o.status.success(),
            "dlltool: {}",
            String::from_utf8_lossy(&o.stderr)
        );
    } else {
        cmd.arg("-fPIC");
        if cfg!(target_os = "macos") {
            cmd.args(["-Wl,-undefined,dynamic_lookup"]);
        }
    }
    cmd.arg(&src).arg("-o").arg(&out);
    if cfg!(windows) {
        cmd.arg("python3.lib");
    }
    let o = cmd.output().expect("run C compiler");
    assert!(
        o.status.success(),
        "C compile failed for {}:\n{}",
        src.display(),
        String::from_utf8_lossy(&o.stderr)
    );
    Some(true)
}

/// Runs `script` with the module directory `dir` as argv[1]; returns (exit ok, stdout, stderr).
pub fn run_script(py: &str, dir: &Path, script: &str) -> (bool, String, String) {
    let f = dir.join("script.py");
    std::fs::write(&f, script).unwrap();
    let o = Command::new(py)
        .args(["-I", "-X", "utf8"])
        .arg(&f)
        .arg(dir)
        .output()
        .unwrap();
    (
        o.status.success(),
        String::from_utf8_lossy(&o.stdout).replace("\r\n", "\n"),
        String::from_utf8_lossy(&o.stderr).replace("\r\n", "\n"),
    )
}

/// Dungeon source -> C text of the Python extension `module`.
pub fn emit_from_source(src: &str, module: &str) -> String {
    let mut sm = dg_ast::SourceMap::default();
    let id = sm.add("t.dg", src);
    let t = dg_front::TargetInfo {
        os: std::env::consts::OS.to_string(),
        arch: std::env::consts::ARCH.to_string(),
    };
    match dg_front::compile_python(&mut sm, id, &t, None) {
        Ok(out) => dg_cgen::emit_c_python(&out.program, module, false),
        Err(d) => panic!(
            "{}",
            d.iter()
                .map(|d| d.render(&sm))
                .collect::<Vec<_>>()
                .join("\n")
        ),
    }
}

/// Dungeon source -> error messages of `compile_python` (empty if it compiles).
pub fn front_errors(src: &str) -> String {
    let mut sm = dg_ast::SourceMap::default();
    let id = sm.add("t.dg", src);
    let t = dg_front::TargetInfo {
        os: std::env::consts::OS.to_string(),
        arch: std::env::consts::ARCH.to_string(),
    };
    match dg_front::compile_python(&mut sm, id, &t, None) {
        Ok(_) => String::new(),
        Err(d) => d
            .iter()
            .map(|d| d.render(&sm))
            .collect::<Vec<_>>()
            .join("\n"),
    }
}
