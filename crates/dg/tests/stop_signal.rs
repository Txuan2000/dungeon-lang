use std::fs;
use std::path::Path;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

const LIMIT: Duration = Duration::from_secs(15);

const MANIFEST: &str = "[package]\nname = \"stop\"\nversion = \"0.1.0\"\n\n[c-deps.ctl]\npath = \"csrc\"\ninclude = [\".\"]\nsources = [\"ctl.c\"]\n";

const C: &str = r#"
#ifdef _WIN32
#include <windows.h>
void ask_stop(void) {
    SetConsoleCtrlHandler(NULL, FALSE);
    GenerateConsoleCtrlEvent(CTRL_C_EVENT, 0);
}
#else
#include <signal.h>
#include <unistd.h>
void ask_stop(void) { kill(getpid(), SIGTERM); }
#endif
"#;

const MAIN: &str = r#"import c "ctl.h" as ctl
import std.http
import std.io
import std.os
import std.task
import std.time

@safe
fn ask_stop():
    unsafe:
        ctl.ask_stop()

async fn ask_later():
    await task.sleep_ms(50)
    ask_stop()

async fn waiter(name: str):
    await os.stop_signal()
    print(name)

async fn main():
    if os.args().len() == 0:
        let asking = ask_later()
        await task.group(fn(g):
            g.spawn(waiter("một"))
            g.spawn(waiter("hai"))
        )
        await os.stop_signal()
        print("dọn xong")
    elif os.args()[0] == "web":
        let asking = ask_later()
        print((await http.serve_threads(3, "127.0.0.1:0", fn(): http.app())).text())
    else:
        let first = waiter("lần đầu")
        ask_stop()
        await os.stop_signal()
        ask_stop()
        time.sleep_ms(20000)
        print("không được tới đây")
"#;

fn stoppable(exe: &Path, args: &[&str]) -> (String, bool) {
    let mut cmd = Command::new(exe);
    cmd.args(args);
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        cmd.creation_flags(CREATE_NO_WINDOW);
    }
    let start = Instant::now();
    let mut child = cmd.stdout(Stdio::piped()).spawn().unwrap();
    while child.try_wait().unwrap().is_none() && start.elapsed() < LIMIT {
        std::thread::sleep(Duration::from_millis(10));
    }
    let in_time = child.try_wait().unwrap().is_some();
    let _ = child.kill();
    let out = child.wait_with_output().unwrap();
    assert!(in_time, "không dừng: {out:?}");
    (
        String::from_utf8_lossy(&out.stdout).replace('\r', ""),
        out.status.success(),
    )
}

#[test]
fn first_signal_stops_gently_and_second_kills() {
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join("stop-signal");
    let _ = fs::remove_dir_all(&dir);
    for (path, body) in [
        ("dg.toml", MANIFEST),
        ("csrc/ctl.h", "void ask_stop(void);\n"),
        ("csrc/ctl.c", C),
        ("src/main.dg", MAIN),
    ] {
        let p = dir.join(path);
        fs::create_dir_all(p.parent().unwrap()).unwrap();
        fs::write(p, body).unwrap();
    }
    for release in [false, true] {
        let exe = dir.join(if release { "rel.exe" } else { "dbg.exe" });
        let mut build = Command::new(env!("CARGO_BIN_EXE_dg"));
        build.current_dir(&dir).arg("build");
        if release {
            build.arg("--release");
        }
        let built = build.arg("-o").arg(&exe).output().unwrap();
        assert!(
            built.status.success(),
            "{}",
            String::from_utf8_lossy(&built.stderr)
        );
        let (out, ok) = stoppable(&exe, &[]);
        let mut lines: Vec<&str> = out.lines().collect();
        assert_eq!(lines.pop(), Some("dọn xong"), "{out}");
        lines.sort_unstable();
        assert_eq!(lines, ["hai", "một"]);
        assert!(ok);

        let (out, ok) = stoppable(&exe, &["web"]);
        assert_eq!(out, "kết nối đã đóng\n");
        assert!(ok);

        let (out, ok) = stoppable(&exe, &["hai-lan"]);
        assert!(!ok, "{out}");
        assert!(!out.contains("không được tới đây"));
    }
}
