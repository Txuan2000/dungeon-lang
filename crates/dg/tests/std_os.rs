//! std.os / std.io / std.fs end to end through `dg run` on the C, Cranelift and JS backends:
//! program arguments (UTF-8, quoting), exit codes, piped stdin, and fs operations on non-ASCII
//! paths in a temp dir. The native backends are skipped without zig, JS without node.

use std::io::{BufRead, BufReader, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::Duration;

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

/// `c`, `clif` or `js` that can run here.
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

fn temp(name: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("dg-stdos-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    d
}

fn run(backend: &str, file: &Path, args: &[&str], stdin: &str) -> (String, String, Option<i32>) {
    let mut c = Command::new(env!("CARGO_BIN_EXE_dg"));
    c.arg("run");
    if backend == "js" {
        c.args(["--target", "js"]);
    } else {
        c.args(["--backend", backend]);
    }
    c.arg(file).arg("--").args(args);
    let mut child = c
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("run dg");
    child
        .stdin
        .take()
        .unwrap()
        .write_all(stdin.as_bytes())
        .unwrap();
    let o = child.wait_with_output().unwrap();
    (
        String::from_utf8_lossy(&o.stdout).replace("\r\n", "\n"),
        String::from_utf8_lossy(&o.stderr).into_owned(),
        o.status.code(),
    )
}

#[test]
fn args_and_exit_code() {
    let dir = temp("args");
    let file = dir.join("args.dg");
    std::fs::write(
        &file,
        "import std.os\n\nfn main():\n    for a in os.args():\n        print(f\"[{a}]\")\n    print(\"before exit\")\n    os.exit(7)\n    print(\"unreachable\")\n",
    )
    .unwrap();
    let args = [
        "a",
        "b c",
        "tiếng Việt ñ",
        "",
        "say \"hi\"",
        "C:\\dir\\",
        "-x",
    ];
    let want = "[a]\n[b c]\n[tiếng Việt ñ]\n[]\n[say \"hi\"]\n[C:\\dir\\]\n[-x]\nbefore exit\n";
    for b in backends() {
        let (out, err, code) = run(b, &file, &args, "");
        assert_eq!(out, want, "{b}: {err}");
        assert_eq!(code, Some(7), "{b}");
    }
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn stdin_lines_and_eof() {
    let dir = temp("stdin");
    let file = dir.join("echo.dg");
    std::fs::write(
        &file,
        "import std.io\n\nfn main():\n    while true:\n        match io.read_line():\n            Some(l) => print(f\"<{l}>\")\n            None => break\n    print(io.read_all().len())\n",
    )
    .unwrap();
    for b in backends() {
        let (out, err, code) = run(b, &file, &[], "một\r\n\nhai\nba");
        assert_eq!(out, "<một>\n<>\n<hai>\n<ba>\n0\n", "{b}: {err}");
        assert_eq!(code, Some(0), "{b}");
        let (out, _, _) = run(b, &file, &[], "");
        assert_eq!(out, "0\n", "{b}");
    }
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn fs_on_non_ascii_paths() {
    let dir = temp("fs-thư-mục-ñ");
    let file = dir.join("fs.dg");
    std::fs::write(
        &file,
        r#"import std.fs
import std.os
import std.path

fn ok(r: Result[(), fs.Error]) -> bool:
    match r:
        Ok(v) => return true
        Err(e) => return false

fn main():
    let root = os.args()[0]
    let sub = path.join(root, "con-đường/ư")
    let f = path.join(sub, "tệp-ö.txt")
    print(ok(fs.create_dir_all(sub)), fs.is_dir(sub))
    print(ok(fs.write_text(f, "Xin chào")), ok(fs.append_text(f, " thế giới")))
    match fs.read_text(f):
        Ok(s) => print(s)
        Err(e) => print("read error")
    let g = path.join(root, "đổi-tên.txt")
    print(ok(fs.rename(f, g)), fs.exists(f), fs.exists(g))
    match fs.list_dir(root):
        Ok(xs) => print(xs)
        Err(e) => print("list error")
    print(ok(fs.remove(g)), ok(fs.remove(g)), ok(fs.remove(sub)))
"#,
    )
    .unwrap();
    let work = dir.join("việc-ä");
    let want = "true true\ntrue true\nXin chào thế giới\ntrue false true\n[\"con-đường\", \"đổi-tên.txt\"]\ntrue false true\n";
    for b in backends() {
        let _ = std::fs::remove_dir_all(&work);
        std::fs::create_dir_all(&work).unwrap();
        let (out, err, code) = run(b, &file, &[work.to_str().unwrap()], "");
        assert_eq!(out, want, "{b}: {err}");
        assert_eq!(code, Some(0), "{b}");
        // what the program left behind, seen by Rust's own (wide) file API
        assert!(work.join("con-đường").is_dir(), "{b}");
        assert!(!work.join("con-đường/ư").exists(), "{b}");
        assert!(!work.join("đổi-tên.txt").exists(), "{b}");
    }
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn io_flush_unblocks_stdio_pipe() {
    let dir = temp("flush");
    let file = dir.join("rpc.dg");
    std::fs::write(
        &file,
        "import std.io\n\nfn main():\n    io.write(\"ready\\n\")\n    io.flush()\n    match io.read_line():\n        Some(line) => print(f\"got:{line}\")\n        None => print(\"eof\")\n",
    )
    .unwrap();
    for b in backends() {
        let mut c = Command::new(env!("CARGO_BIN_EXE_dg"));
        c.arg("run");
        if b == "js" {
            c.args(["--target", "js"]);
        } else {
            c.args(["--backend", b]);
        }
        c.arg(&file);
        let mut child = c
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .expect("run dg");
        let mut stdin = child.stdin.take().unwrap();
        let stdout = child.stdout.take().unwrap();
        let (tx, rx) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            let mut r = BufReader::new(stdout);
            let mut line = String::new();
            let _ = r.read_line(&mut line);
            let _ = tx.send((line, r));
        });
        let (first, mut reader) = rx
            .recv_timeout(Duration::from_secs(30))
            .unwrap_or_else(|e| {
                let _ = child.kill();
                panic!("{b}: timed out waiting for flushed line before stdin: {e}");
            });
        assert_eq!(first.replace("\r\n", "\n"), "ready\n", "{b}");
        stdin.write_all(b"ping\n").unwrap();
        stdin.flush().unwrap();
        drop(stdin);
        let mut second = String::new();
        reader.read_line(&mut second).unwrap();
        let st = child.wait().unwrap();
        assert_eq!(second.replace("\r\n", "\n"), "got:ping\n", "{b}");
        assert_eq!(st.code(), Some(0), "{b}");
    }
    let _ = std::fs::remove_dir_all(&dir);
}

#[cfg(windows)]
fn link_dir(target: &Path, link: &Path) {
    let o = Command::new("cmd")
        .args(["/c", "mklink", "/J"])
        .arg(link.to_string_lossy().replace('/', "\\"))
        .arg(target.to_string_lossy().replace('/', "\\"))
        .output()
        .unwrap();
    assert!(o.status.success(), "{}", String::from_utf8_lossy(&o.stderr));
}

#[cfg(unix)]
fn link_dir(target: &Path, link: &Path) {
    std::os::unix::fs::symlink(target, link).unwrap();
}

#[test]
fn remove_all_never_follows_a_link() {
    let dir = temp("rmall");
    std::fs::write(
        dir.join("rm.dg"),
        r#"
import std.fs

fn main():
    for p in ["tree", "top/", "top"]:
        match fs.walk(p):
            Ok(ps) => print(p, fs.is_link("tree/link"), ps.len())
            Err(_) => print(p, "không liệt kê được")
        match fs.remove_all(p):
            Ok(_) => print("xóa", fs.exists(p))
            Err(fs.Error.NotFound(_)) => print("không thấy")
            Err(fs.Error.Io(m)) => print(m)
"#,
    )
    .unwrap();
    for b in ["clif", "c"] {
        let work = dir.join(b);
        let keep = work.join("outside/keep.txt");
        std::fs::create_dir_all(work.join("outside")).unwrap();
        std::fs::write(&keep, "keep").unwrap();
        std::fs::create_dir_all(work.join("tree/in")).unwrap();
        let mut deep = work.join("tree").canonicalize().unwrap();
        for _ in 0..12 {
            deep.push("a-directory-with-a-long-name");
        }
        std::fs::create_dir_all(&deep).unwrap();
        std::fs::write(deep.join("f.txt"), "x").unwrap();
        link_dir(&work.join("outside"), &work.join("tree/link"));
        link_dir(&work.join("outside"), &work.join("tree/in/link"));
        link_dir(&work.join("outside"), &work.join("top"));
        let exe = work.join(format!("rm{}", std::env::consts::EXE_SUFFIX));
        let o = Command::new(env!("CARGO_BIN_EXE_dg"))
            .args(["build", "--backend", b, "-o"])
            .arg(&exe)
            .arg(dir.join("rm.dg"))
            .current_dir(&work)
            .output()
            .unwrap();
        assert!(o.status.success(), "{}", String::from_utf8_lossy(&o.stderr));
        let o = Command::new(&exe).current_dir(&work).output().unwrap();
        let out = String::from_utf8_lossy(&o.stdout).replace("\r\n", "\n");
        assert!(keep.is_file(), "{b}: followed a link\n{out}");
        assert!(!work.join("tree").exists(), "{b}: {out}");
        assert!(!work.join("top").exists(), "{b}: {out}");
        assert!(
            out.ends_with("top không liệt kê được\nkhông thấy\n"),
            "{b}: {out}"
        );
    }
    let _ = std::fs::remove_dir_all(&dir);
}

#[cfg(unix)]
#[test]
fn outside_text_that_is_not_utf8_is_replaced() {
    use std::ffi::OsStr;
    use std::os::unix::ffi::OsStrExt;
    let src = r#"
import std.fs
import std.os

fn show(what: str, s: str):
    print(what, s, s.chars().len())

fn main():
    for a in os.args():
        show("arg", a)
    show("env", os.env("DG_BAD").unwrap_or("?"))
    for name in fs.list_dir("d").unwrap_or([]):
        show("list", name)
    for e in fs.entries("d").unwrap_or([]):
        show("entry", e.name)
"#;
    let dir = temp("not-utf8");
    let file = dir.join("p.dg");
    std::fs::write(&file, src).unwrap();
    std::fs::create_dir(dir.join("d")).unwrap();
    let bad = OsStr::from_bytes(b"ab\xf0\x9f");
    let named = std::fs::write(dir.join("d").join(bad), "").is_ok();
    assert!(named || cfg!(target_os = "macos"));
    let mut want = "arg ab\u{fffd}\u{fffd} 4\nenv ab\u{fffd}\u{fffd} 4\n".to_string();
    if named {
        want.push_str("list ab\u{fffd}\u{fffd} 4\nentry ab\u{fffd}\u{fffd} 4\n");
    }
    for backend in backends().into_iter().filter(|b| *b != "js") {
        let exe = dir.join(backend);
        let built = Command::new(env!("CARGO_BIN_EXE_dg"))
            .args(["build", "--backend", backend])
            .arg(&file)
            .arg("-o")
            .arg(&exe)
            .output()
            .unwrap();
        assert!(built.status.success(), "{built:?}");
        let out = Command::new(&exe)
            .arg(bad)
            .env("DG_BAD", bad)
            .current_dir(&dir)
            .output()
            .unwrap();
        assert_eq!(String::from_utf8_lossy(&out.stdout), want, "{backend}");
    }
    let _ = std::fs::remove_dir_all(&dir);
}
