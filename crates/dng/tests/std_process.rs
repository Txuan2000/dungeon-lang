//! std.process on the C, Cranelift and JS backends through `dng run`: the shared programs in
//! tests/run give the same output everywhere, non-UTF-8 child output is replaced with U+FFFD, and on
//! Windows `.bat` / `.cmd` are refused. Native backends are skipped without zig, JS and the node
//! based cases without node.

use std::path::{Path, PathBuf};
use std::process::Command;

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

fn node_installed() -> bool {
    Command::new("node")
        .arg("--version")
        .output()
        .is_ok_and(|o| o.status.success())
}

fn backends() -> Vec<&'static str> {
    let mut v = vec![];
    if zig_installed() {
        v.extend(["c", "clif"]);
    }
    if node_installed() {
        v.push("js");
    }
    v
}

fn root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
}

fn run(backend: &str, file: &Path) -> (String, String, Option<i32>) {
    let mut c = Command::new(env!("CARGO_BIN_EXE_dng"));
    c.arg("run");
    if backend == "js" {
        c.args(["--target", "js"]);
    } else {
        c.args(["--backend", backend]);
    }
    let o = c.arg(file).output().expect("run dng");
    (
        String::from_utf8_lossy(&o.stdout).replace("\r\n", "\n"),
        String::from_utf8_lossy(&o.stderr).into_owned(),
        o.status.code(),
    )
}

fn program(name: &str, src: &str) -> PathBuf {
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join("std-process");
    std::fs::create_dir_all(&dir).unwrap();
    let f = dir.join(format!("{name}.dng"));
    std::fs::write(&f, src).unwrap();
    f
}

#[test]
fn shared_programs_match_their_expected_output_on_every_backend() {
    for name in ["std_process", "std_process_timeout"] {
        let file = root().join(format!("tests/run/{name}.dng"));
        let want = std::fs::read_to_string(file.with_extension("out"))
            .unwrap()
            .replace("\r\n", "\n");
        for b in backends() {
            let (out, err, code) = run(b, &file);
            assert_eq!(code, Some(0), "{name} on {b}: {err}");
            assert_eq!(out, want, "{name} on {b}");
        }
    }
}

#[test]
fn invalid_utf8_output_is_replaced() {
    if !node_installed() {
        return;
    }
    let file = program(
        "utf8",
        r#"import std.process

fn main():
    let js = "process.stdout.write(Buffer.from([0x61,0xff,0xc3,0x28,0xe2,0x82])); process.stderr.write(Buffer.from([0xf0,0x9f,0x99]))"
    match process.run("node", ["-e", js]):
        Ok(o) =>
            print(o.code, o.stdout.len(), o.stderr.len(), o.stdout == "a\u{FFFD}\u{FFFD}(\u{FFFD}", o.stderr == "\u{FFFD}")
        Err(e) =>
            print("error")
"#,
    );
    for b in backends() {
        let (out, err, code) = run(b, &file);
        assert_eq!(code, Some(0), "{b}: {err}");
        assert_eq!(out, "0 11 3 true true\n", "{b}");
    }
}

#[cfg(windows)]
#[test]
fn bat_and_cmd_are_refused_on_windows() {
    let file = program(
        "batcmd",
        r#"import std.process

fn main():
    for name in ["tool.cmd", "tool.bat", ".\\TOOL.CMD", "tool.cmd.", "tool.cmd "]:
        match process.run(name, []):
            Ok(o) =>
                print(name, "ran?")
            Err(e) =>
                match e:
                    process.Error.Other(m) =>
                        print(name, m.contains("cmd.exe"))
                    _ =>
                        print(name, "another error")
"#,
    );
    let want = "tool.cmd true\ntool.bat true\n.\\TOOL.CMD true\ntool.cmd. true\ntool.cmd  true\n";
    for b in backends() {
        let (out, err, code) = run(b, &file);
        assert_eq!(code, Some(0), "{b}: {err}");
        assert_eq!(out, want, "{b}");
    }
}
