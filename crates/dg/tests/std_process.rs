//! std.process on the C, Cranelift and JS backends through `dg run`: the shared programs in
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
    std::fs::read_dir(home.join(".dg").join("toolchain"))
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
    let mut c = Command::new(env!("CARGO_BIN_EXE_dg"));
    c.arg("run");
    if backend == "js" {
        c.args(["--target", "js"]);
    } else {
        c.args(["--backend", backend]);
    }
    let o = c.arg(file).output().expect("run dg");
    (
        String::from_utf8_lossy(&o.stdout).replace("\r\n", "\n"),
        String::from_utf8_lossy(&o.stderr).into_owned(),
        o.status.code(),
    )
}

fn program(name: &str, src: &str) -> PathBuf {
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join("std-process");
    std::fs::create_dir_all(&dir).unwrap();
    let f = dir.join(format!("{name}.dg"));
    std::fs::write(&f, src).unwrap();
    f
}

#[test]
fn shared_programs_match_their_expected_output_on_every_backend() {
    for name in ["std_process", "std_process_timeout", "std_process_options"] {
        let file = root().join(format!("tests/run/{name}.dg"));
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

#[test]
fn a_timeout_kills_grandchildren_too() {
    let src = r#"
import std.fs
import std.os
import std.process
import std.time

fn main():
    let args = os.args()
    let me = os.exe_path()
    if args.len() == 2 and args[0] == "child":
        process.run(me, ["grandchild", args[1]])
        os.exit(0)
    if args.len() == 2:
        fs.write_text(args[1] + ".started", "")
        time.sleep_ms(3000)
        fs.write_text(args[1] + ".finished", "")
        os.exit(0)
    let mark = args[0]
    let result = process.run_timeout(me, ["child", mark], 1500)
    time.sleep_ms(3000)
    match result:
        Ok(_) => print("finished")
        Err(_) => print(fs.exists(mark + ".started"), fs.exists(mark + ".finished"))
"#;
    let file = program("tree", src);
    for b in backends().into_iter().filter(|b| *b != "js") {
        let mark = file.with_file_name(format!("mark_{b}"));
        for end in ["started", "finished"] {
            let _ = std::fs::remove_file(format!("{}.{end}", mark.display()));
        }
        let o = Command::new(env!("CARGO_BIN_EXE_dg"))
            .args(["run", "--backend", b])
            .arg(&file)
            .arg("--")
            .arg(&mark)
            .output()
            .unwrap();
        assert_eq!(
            String::from_utf8_lossy(&o.stdout).trim(),
            "true false",
            "{b}: {}",
            String::from_utf8_lossy(&o.stderr)
        );
    }
}

#[cfg(unix)]
#[test]
fn a_signal_reaches_a_child_with_a_timeout() {
    use std::time::{Duration, Instant};
    let src = r#"
import std.os
import std.process
import std.task

async fn stopped():
    await os.stop_signal()
    print("stopping")

fn main_run(mark: str):
    let script = "exec 2>/dev/null; trap 'echo x > \"$0.caught\"; exit 3' INT HUP; echo x > \"$0.ready\"; while :; do sleep 0.1; done"
    match process.run_timeout("sh", ["-c", script, mark], 20000):
        Ok(o) => print(o.code)
        Err(_) => print("error")

async fn main():
    let args = os.args()
    if args[0] == "graceful":
        let waiting = stopped()
        await task.sleep_ms(1)
        main_run(args[1])
        await waiting
    else:
        main_run(args[1])
"#;
    let file = program("ctrlc", src);
    for backend in backends().into_iter().filter(|b| *b != "js") {
        let exe = file.with_file_name(format!("ctrlc_{backend}"));
        let built = Command::new(env!("CARGO_BIN_EXE_dg"))
            .args(["build", "--backend", backend])
            .arg(&file)
            .arg("-o")
            .arg(&exe)
            .output()
            .unwrap();
        assert!(
            built.status.success(),
            "{}",
            String::from_utf8_lossy(&built.stderr)
        );
        for (mode, signal, want) in [("plain", "-HUP", ""), ("graceful", "-INT", "3\nstopping\n")] {
            let mark = file.with_file_name(format!("ctrlc_{backend}_{mode}"));
            let end = |suffix: &str| PathBuf::from(format!("{}.{suffix}", mark.display()));
            for suffix in ["ready", "caught"] {
                let _ = std::fs::remove_file(end(suffix));
            }
            let wait_for = |path: PathBuf, pid: u32| {
                let start = Instant::now();
                while !path.exists() {
                    assert!(
                        start.elapsed() < Duration::from_secs(15),
                        "{path:?}\n{}",
                        std::fs::read_to_string(format!("/proc/{pid}/status")).unwrap_or_default()
                    );
                    std::thread::sleep(Duration::from_millis(10));
                }
            };
            let child = Command::new(&exe)
                .arg(mode)
                .arg(&mark)
                .stdout(std::process::Stdio::piped())
                .spawn()
                .unwrap();
            wait_for(end("ready"), child.id());
            let sent = Command::new("kill")
                .args([signal, &child.id().to_string()])
                .status()
                .unwrap();
            assert!(sent.success());
            wait_for(end("caught"), child.id());
            let out = child.wait_with_output().unwrap();
            assert_eq!(
                String::from_utf8_lossy(&out.stdout),
                want,
                "{backend} {mode}"
            );
            assert_eq!(out.status.success(), mode == "graceful", "{backend}");
        }
    }
}

#[cfg(unix)]
#[test]
fn ending_the_program_ends_its_children_while_it_listens_for_ctrl_c() {
    use std::io::{BufRead, BufReader};
    use std::time::{Duration, Instant};
    let src = r#"
import std.io
import std.os
import std.process

async fn main():
    let waiting = os.interrupt()
    match process.start("sh", ["-c", "echo $$; exec sleep 60"], process.launch()):
        Err(_) => print("error")
        Ok(child) =>
            print((await child.out.read_line()).unwrap_or("error"))
            io.flush()
            await waiting
"#;
    let file = program("sigterm_children", src);
    for backend in backends().into_iter().filter(|b| *b != "js") {
        let exe = file.with_file_name(format!("sigterm_children_{backend}"));
        let built = Command::new(env!("CARGO_BIN_EXE_dg"))
            .args(["build", "--backend", backend])
            .arg(&file)
            .arg("-o")
            .arg(&exe)
            .output()
            .unwrap();
        assert!(built.status.success(), "{built:?}");
        let mut run = Command::new(&exe)
            .stdout(std::process::Stdio::piped())
            .spawn()
            .unwrap();
        let mut pid = String::new();
        BufReader::new(run.stdout.take().unwrap())
            .read_line(&mut pid)
            .unwrap();
        let pid = pid.trim();
        assert!(pid.parse::<u32>().is_ok(), "{pid:?}");
        let kill = |args: &[&str]| {
            let done = Command::new("kill").args(args).output().unwrap();
            done.status.success()
        };
        assert!(kill(&["-TERM", &run.id().to_string()]));
        assert!(!run.wait().unwrap().success());
        let start = Instant::now();
        while kill(&["-0", pid]) {
            if start.elapsed() > Duration::from_secs(10) {
                kill(&["-KILL", pid]);
                panic!("{backend}: the child outlived the program");
            }
            std::thread::sleep(Duration::from_millis(20));
        }
    }
}
