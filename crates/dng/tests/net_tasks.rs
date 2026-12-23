//! End-to-end (needs zig, skipped otherwise): an echo server written in Dungeon serves 1000
//! simultaneously open loopback connections on ONE thread (spec 5.5 milestone). The clients are
//! plain std::net sockets of this test, all connected before the first byte is sent, so the server can
//! only answer them by multiplexing. Cranelift debug build and C release build.
use std::io::{Read, Write};
use std::net::TcpStream;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

const CONNS: usize = 1000;

const SRC: &str = "import std.task
import std.net
import std.fs

async fn echo(s: net.Stream) -> int:
    var total = 0
    while true:
        match await s.read(256):
            Ok(data) =>
                if data == \"\":
                    break
                match await s.write(data):
                    Ok(n) => total += n
                    Err(e) => break
            Err(e) => break
    s.close()
    return total

async fn main():
    match net.listen(\"127.0.0.1:0\"):
        Err(e) => print(f\"listen: {e.text()}\")
        Ok(l) =>
            let w = fs.write_text(\"addr.tmp\", l.local_addr())
            let r = fs.rename(\"addr.tmp\", \"addr.txt\")
            var hs: list[task.Task[int]] = []
            for i in range(0, 1000):
                match await l.accept():
                    Ok(s) => hs.push(echo(s))
                    Err(e) => print(f\"accept: {e.text()}\")
            var total = 0
            for h in hs:
                total += await h
            print(f\"served {hs.len()} connections, {total} bytes\")
            l.close()
";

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

/// Soft limit of open files (unix); the server and this test each need about CONNS + a few.
#[cfg(any(target_os = "linux", target_os = "macos"))]
fn fd_limit() -> u64 {
    #[repr(C)]
    struct Rlimit {
        cur: u64,
        max: u64,
    }
    extern "C" {
        fn getrlimit(res: i32, r: *mut Rlimit) -> i32;
    }
    let res = if cfg!(target_os = "linux") { 7 } else { 8 }; // RLIMIT_NOFILE
    let mut r = Rlimit { cur: 0, max: 0 };
    // SAFETY: valid resource id and a correctly sized out struct.
    if unsafe { getrlimit(res, &mut r) } == 0 {
        r.cur
    } else {
        0
    }
}

#[cfg(not(any(target_os = "linux", target_os = "macos")))]
fn fd_limit() -> u64 {
    u64::MAX
}

fn build(dir: &Path, release: bool, backend: &str) -> PathBuf {
    let exe = dir.join(format!(
        "echo_{}_{backend}{}",
        if release { "rel" } else { "dbg" },
        std::env::consts::EXE_SUFFIX
    ));
    let mut c = Command::new(env!("CARGO_BIN_EXE_dng"));
    c.current_dir(dir)
        .args(["build", "echo.dng", "--backend", backend, "-o"])
        .arg(&exe);
    if release {
        c.arg("--release");
    }
    let o = c.output().unwrap();
    assert!(o.status.success(), "{}", String::from_utf8_lossy(&o.stderr));
    exe
}

/// Number of OS threads of a process (Linux only).
#[cfg(target_os = "linux")]
fn threads_of(pid: u32) -> Option<usize> {
    std::fs::read_dir(format!("/proc/{pid}/task"))
        .ok()
        .map(|d| d.count())
}

#[cfg(not(target_os = "linux"))]
fn threads_of(_pid: u32) -> Option<usize> {
    None
}

fn wait_exit(child: &mut Child, limit: Duration) -> bool {
    let t = Instant::now();
    while t.elapsed() < limit {
        if child.try_wait().unwrap().is_some() {
            return true;
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    false
}

fn run_once(dir: &Path, exe: &Path) {
    let _ = std::fs::remove_file(dir.join("addr.txt"));
    let mut child = Command::new(exe)
        .current_dir(dir)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        drive(dir, &mut child);
    }));
    if result.is_err() {
        let _ = child.kill();
        let _ = child.wait();
        panic!("echo server test failed for {exe:?}");
    }
}

fn drive(dir: &Path, child: &mut Child) {
    let t = Instant::now();
    let addr = loop {
        if let Ok(a) = std::fs::read_to_string(dir.join("addr.txt")) {
            break a;
        }
        assert!(
            t.elapsed().as_secs() < 20,
            "server did not publish its address"
        );
        assert!(child.try_wait().unwrap().is_none(), "server exited early");
        std::thread::sleep(Duration::from_millis(10));
    };
    let mut socks: Vec<TcpStream> = Vec::with_capacity(CONNS);
    for _ in 0..CONNS {
        let s = TcpStream::connect(addr.trim()).expect("connect to the echo server");
        s.set_read_timeout(Some(Duration::from_secs(20))).unwrap();
        socks.push(s);
    }
    // every connection is open now; talk on all of them, then read all the echoes
    let msgs: Vec<String> = (0..CONNS).map(|i| format!("ping {i}\n")).collect();
    for (s, m) in socks.iter_mut().zip(&msgs) {
        s.write_all(m.as_bytes()).unwrap();
    }
    for (s, m) in socks.iter_mut().zip(&msgs) {
        let mut buf = vec![0u8; m.len()];
        s.read_exact(&mut buf).unwrap();
        assert_eq!(buf, m.as_bytes());
    }
    if let Some(n) = threads_of(child.id()) {
        assert_eq!(n, 1, "the server must serve everything on one thread");
    }
    drop(socks);
    assert!(
        wait_exit(child, Duration::from_secs(20)),
        "server did not finish"
    );
    let mut out = String::new();
    child
        .stdout
        .take()
        .unwrap()
        .read_to_string(&mut out)
        .unwrap();
    let bytes: usize = msgs.iter().map(String::len).sum();
    assert_eq!(
        out.replace("\r\n", "\n"),
        format!("served {CONNS} connections, {bytes} bytes\n")
    );
    assert!(child.wait().unwrap().success());
}

#[test]
fn echo_server_serves_1000_open_connections_on_one_thread() {
    if !zig_installed() {
        return;
    }
    if fd_limit() < (CONNS as u64) + 64 {
        eprintln!(
            "skip: open-file limit {} is too low for {CONNS} sockets",
            fd_limit()
        );
        return;
    }
    let dir: PathBuf = Path::new(env!("CARGO_TARGET_TMPDIR")).join("net_echo_1000");
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("echo.dng"), SRC).unwrap();
    for (release, backend) in [(false, "clif"), (true, "c")] {
        let exe = build(&dir, release, backend);
        run_once(&dir, &exe);
    }
}

/// Server for the cost measurement: same echo server, `conns` connections.
fn src_for(conns: usize) -> String {
    SRC.replace("range(0, 1000)", &format!("range(0, {conns})"))
}

/// `idle` quiet connections plus one active one doing `rounds` echo round trips; returns the time of the
/// round trips, or None when the OS refuses that many sockets.
fn round_trips(dir: &Path, idle: usize, rounds: usize) -> Option<Duration> {
    std::fs::create_dir_all(dir).unwrap();
    std::fs::write(dir.join("echo.dng"), src_for(idle + 1)).unwrap();
    let exe = build(dir, true, "c");
    let _ = std::fs::remove_file(dir.join("addr.txt"));
    let mut child = Command::new(&exe)
        .current_dir(dir)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    let t = Instant::now();
    let addr = loop {
        if let Ok(a) = std::fs::read_to_string(dir.join("addr.txt")) {
            break a;
        }
        assert!(
            t.elapsed().as_secs() < 20,
            "server did not publish its address"
        );
        std::thread::sleep(Duration::from_millis(10));
    };
    let mut socks = Vec::with_capacity(idle + 1);
    for _ in 0..=idle {
        match TcpStream::connect(addr.trim()) {
            Ok(s) => socks.push(s),
            Err(e) => {
                eprintln!("SKIPPED: cannot open {} sockets: {e}", idle + 1);
                let _ = child.kill();
                let _ = child.wait();
                return None;
            }
        }
    }
    let mut a = socks.pop().unwrap();
    a.set_nodelay(true).unwrap();
    a.set_read_timeout(Some(Duration::from_secs(20))).unwrap();
    let start = Instant::now();
    let mut buf = [0u8; 5];
    for _ in 0..rounds {
        a.write_all(b"ping\n").unwrap();
        a.read_exact(&mut buf).unwrap();
    }
    let took = start.elapsed();
    drop(a);
    drop(socks);
    assert!(
        wait_exit(&mut child, Duration::from_secs(30)),
        "server did not finish"
    );
    Some(took)
}

#[test]
fn per_turn_cost_does_not_grow_with_idle_sockets() {
    if !zig_installed() {
        return;
    }
    let base = Path::new(env!("CARGO_TARGET_TMPDIR"));
    let rounds = 3000;
    let Some(few) = round_trips(&base.join("net_cost_10"), 10, rounds) else {
        return;
    };
    let Some(many) = round_trips(&base.join("net_cost_2000"), 2000, rounds) else {
        return;
    };
    eprintln!("{rounds} round trips: 10 idle = {few:?}, 2000 idle = {many:?}");
    // a scan of every socket per turn made this ratio grow with the idle count; allow generous noise
    assert!(
        many < few * 3 + Duration::from_millis(500),
        "cost grows with idle sockets: {few:?} vs {many:?}"
    );
}
