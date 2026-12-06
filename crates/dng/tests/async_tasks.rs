//! End-to-end (needs zig, skipped otherwise): 10 000 tasks sleeping at the same time run on one
//! thread in bounded memory and about one sleep's time (no thread per task, no busy waiting), on
//! the Cranelift debug build, the C debug build and the release build.
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::Instant;

const SRC: &str = "import std.task

async fn nap(i: int) -> int:
    await task.sleep_ms(100 + i % 50)
    return i % 7

async fn main():
    let hs = await task.group(fn(g):
        var hs: list[task.Task[int]] = []
        for i in range(0, 10000):
            hs.push(g.spawn(nap(i)))
        return hs
    )
    var sum = 0
    for h in hs:
        sum += await h
    print(sum)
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

/// Peak resident memory of a finished child, in bytes (None: not measurable on this system).
#[cfg(windows)]
fn peak_memory(child: &std::process::Child) -> Option<u64> {
    use std::os::windows::io::AsRawHandle;
    #[repr(C)]
    struct Counters {
        cb: u32,
        page_faults: u32,
        peak_working_set: usize,
        rest: [usize; 7],
    }
    extern "system" {
        fn K32GetProcessMemoryInfo(h: *mut std::ffi::c_void, c: *mut Counters, cb: u32) -> i32;
    }
    let mut c = Counters {
        cb: std::mem::size_of::<Counters>() as u32,
        page_faults: 0,
        peak_working_set: 0,
        rest: [0; 7],
    };
    // SAFETY: the handle is the live child handle; `c` is a correctly sized PROCESS_MEMORY_COUNTERS.
    let ok = unsafe { K32GetProcessMemoryInfo(child.as_raw_handle().cast(), &mut c, c.cb) };
    (ok != 0).then_some(c.peak_working_set as u64)
}

/// Waits for the child; (exited with code 0, peak resident memory in bytes of that child alone).
#[cfg(all(unix, target_pointer_width = "64"))]
fn wait_peak(child: &mut std::process::Child) -> (bool, Option<u64>) {
    #[repr(C)]
    struct Rusage {
        times: [i64; 4],
        maxrss: i64, // KiB on Linux, bytes on macOS
        rest: [i64; 13],
    }
    extern "C" {
        fn wait4(pid: i32, status: *mut i32, options: i32, r: *mut Rusage) -> i32;
    }
    let mut r = Rusage {
        times: [0; 4],
        maxrss: 0,
        rest: [0; 13],
    };
    let mut st = 0i32;
    // SAFETY: waits for our own live child with a correctly sized, zeroed rusage; `st` is a valid out pointer.
    // (RUSAGE_CHILDREN would also count earlier children, e.g. the compiler that built the program.)
    let rc = unsafe { wait4(child.id() as i32, &mut st, 0, &mut r) };
    assert!(rc == child.id() as i32, "wait4 failed");
    let unit = if cfg!(target_os = "macos") { 1 } else { 1024 };
    (st == 0, Some(r.maxrss as u64 * unit)) // st == 0: exited normally with code 0
}

#[cfg(windows)]
fn wait_peak(child: &mut std::process::Child) -> (bool, Option<u64>) {
    let ok = child.wait().unwrap().success();
    (ok, peak_memory(child))
}

#[cfg(not(any(windows, all(unix, target_pointer_width = "64"))))]
fn wait_peak(child: &mut std::process::Child) -> (bool, Option<u64>) {
    (child.wait().unwrap().success(), None)
}

fn build(dir: &Path, release: bool, backend: &str) -> PathBuf {
    let exe = dir.join(format!(
        "many_{}_{backend}{}",
        if release { "rel" } else { "dbg" },
        std::env::consts::EXE_SUFFIX
    ));
    let mut c = Command::new(env!("CARGO_BIN_EXE_dng"));
    c.current_dir(dir)
        .args(["build", "many.dng", "--backend", backend, "-o"])
        .arg(&exe);
    if release {
        c.arg("--release");
    }
    let o = c.output().unwrap();
    assert!(o.status.success(), "{}", String::from_utf8_lossy(&o.stderr));
    exe
}

#[test]
fn ten_thousand_sleeping_tasks_run_in_bounded_memory_and_time() {
    if !zig_installed() {
        return;
    }
    let dir: PathBuf = Path::new(env!("CARGO_TARGET_TMPDIR")).join("async_many");
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("many.dng"), SRC).unwrap();
    for (release, backend) in [(false, "clif"), (false, "c"), (true, "c")] {
        let exe = build(&dir, release, backend);
        let t = Instant::now();
        let mut child = Command::new(&exe)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        let mut out = String::new();
        std::io::Read::read_to_string(child.stdout.as_mut().unwrap(), &mut out).unwrap();
        let (ok, peak) = wait_peak(&mut child);
        let took = t.elapsed();
        assert!(ok, "{exe:?}");
        assert_eq!(out.replace("\r\n", "\n"), "29994\n", "{exe:?}");
        // all sleeps (100..150 ms) overlap: far below 10 000 sequential sleeps
        assert!(took.as_secs() < 10, "{exe:?} took {took:?}");
        if let Some(peak) = peak {
            // about a kilobyte per task; a thread per task would be hundreds of MB
            assert!(peak < 100 << 20, "{exe:?} peak memory {} MiB", peak >> 20);
        }
    }
}
