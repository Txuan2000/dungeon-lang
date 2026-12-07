//! End-to-end (needs zig, skipped otherwise): `std.thread` threads feed futures that async tasks are
//! awaiting (`await rx.recv()`), 200 rounds x 4 concurrent threads x 4 suspended consumers. The threads'
//! wake-ups reach the executor through the remote wake list (no executor state is touched from a thread),
//! so every value must arrive, the totals must be right and the run must finish quickly. Cranelift debug,
//! C debug and C release builds.
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::Instant;

const SRC: &str = "import std.task
import std.thread

fn work(seed: int) -> int:
    var x = seed
    for _ in range(300):
        x = (x * 1103515245 + 12345) % 2147483648
    return seed

async fn consumer(rx: thread.Receiver[int]) -> int:
    let v = await rx.recv()
    await task.sleep_ms(0)
    return v

async fn main():
    var total = 0
    for round in range(200):
        let (t0, r0) = thread.channel[int]()
        let (t1, r1) = thread.channel[int]()
        let (t2, r2) = thread.channel[int]()
        let (t3, r3) = thread.channel[int]()
        let c0 = consumer(r0)
        let c1 = consumer(r1)
        let c2 = consumer(r2)
        let c3 = consumer(r3)
        let base = round * 4
        thread.scope(fn(s):
            s.spawn(fn(): t0.send(work(base + 1)))
            s.spawn(fn(): t1.send(work(base + 2)))
            s.spawn(fn(): t2.send(work(base + 3)))
            s.spawn(fn(): t3.send(work(base + 4)))
        )
        total += await c0 + await c1 + await c2 + await c3
    print(total)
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

fn build(dir: &Path, release: bool, backend: &str) -> PathBuf {
    let exe = dir.join(format!(
        "feed_{}_{backend}{}",
        if release { "rel" } else { "dbg" },
        std::env::consts::EXE_SUFFIX
    ));
    let mut c = Command::new(env!("CARGO_BIN_EXE_dng"));
    c.current_dir(dir)
        .args(["build", "feed.dng", "--backend", backend, "-o"])
        .arg(&exe);
    if release {
        c.arg("--release");
    }
    let o = c.output().unwrap();
    assert!(o.status.success(), "{}", String::from_utf8_lossy(&o.stderr));
    exe
}

#[test]
fn threads_feeding_awaited_futures_deliver_every_value() {
    if !zig_installed() {
        return;
    }
    let dir: PathBuf = Path::new(env!("CARGO_TARGET_TMPDIR")).join("async_threads");
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("feed.dng"), SRC).unwrap();
    // sum over rounds r of (4r+1) + (4r+2) + (4r+3) + (4r+4) = 16r + 10
    let want = (0..200).map(|r| 16 * r + 10).sum::<i64>();
    for (release, backend) in [(false, "clif"), (false, "c"), (true, "c")] {
        let exe = build(&dir, release, backend);
        let t = Instant::now();
        let o = Command::new(&exe).stdin(Stdio::null()).output().unwrap();
        let took = t.elapsed();
        assert!(
            o.status.success(),
            "{exe:?}: {}",
            String::from_utf8_lossy(&o.stderr)
        );
        let out = String::from_utf8_lossy(&o.stdout).replace("\r\n", "\n");
        assert_eq!(out, format!("{want}\n"), "{exe:?}");
        assert!(took.as_secs() < 10, "{exe:?} took {took:?}");
    }
}
