//! Panic backtrace (DESIGN.md "backtrace"): debug builds print the chain of active Dungeon functions
//! after the `  tại <loc>` line; the C backend, the Cranelift backend and JS print byte-identical
//! text; `--release` prints none (zero cost). Needs zig (skipped when not installed); JS needs node.
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::Mutex;

/// Builds of different programs share content-addressed cache files; one build at a time.
static SERIAL: Mutex<()> = Mutex::new(());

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
    Command::new("node").arg("--version").output().is_ok()
}

/// Writes `src` as `<name>.dng` in the test tmp dir; returns its directory and file name.
fn prog(name: &str, src: &str) -> (PathBuf, String) {
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join("backtrace");
    std::fs::create_dir_all(&dir).unwrap();
    let file = format!("{name}.dng");
    std::fs::write(dir.join(&file), src).unwrap();
    (dir, file)
}

/// stderr (LF) and exit code of `dng run <args> <file>`.
fn run(dir: &Path, file: &str, args: &[&str]) -> (String, Option<i32>) {
    let _g = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
    let o = Command::new(env!("CARGO_BIN_EXE_dng"))
        .current_dir(dir)
        .arg("run")
        .args(args)
        .arg(file)
        .output()
        .unwrap();
    (
        String::from_utf8_lossy(&o.stderr).replace("\r\n", "\n"),
        o.status.code(),
    )
}

/// Every debug backend must print exactly `want` (and exit 101).
fn check(name: &str, src: &str, want: &str, js: bool) {
    if !zig_installed() {
        return;
    }
    let (dir, file) = prog(name, src);
    let mut runs = vec![
        ("c", run(&dir, &file, &["--backend", "c"])),
        ("clif", run(&dir, &file, &["--backend", "clif"])),
    ];
    if js && node_installed() {
        runs.push(("js", run(&dir, &file, &["--target", "js"])));
    }
    for (b, (err, code)) in runs {
        assert_eq!(code, Some(101), "{name} [{b}]: {err}");
        assert_eq!(err, want, "{name} [{b}]");
    }
}

#[test]
fn nested_calls() {
    check(
        "bt_nested",
        "fn chia(a: int, b: int) -> int:\n    return a / b\n\nfn mid(n: int) -> int:\n    let r = chia(n, 0)\n    return r + 1\n\nfn main():\n    print(mid(7))\n",
        "panic: chia cho 0\n  tại bt_nested.dng:2:12\n  trong chia (bt_nested.dng:2)\n  gọi từ mid (bt_nested.dng:5)\n  gọi từ main (bt_nested.dng:9)\n",
        true,
    );
}

#[test]
fn recursion_is_collapsed() {
    check(
        "bt_recursion",
        "fn deep(n: int) -> int:\n    if n == 0:\n        return 10 / n\n    return deep(n - 1) + 1\n\nfn main():\n    print(deep(30))\n",
        "panic: chia cho 0\n  tại bt_recursion.dng:3:16\n  trong deep (bt_recursion.dng:3)\n  gọi từ deep (bt_recursion.dng:4)\n  … lặp lại thêm 29 lần\n  gọi từ main (bt_recursion.dng:7)\n",
        true,
    );
}

/// 10000 frames: the ring keeps the last 64, the rest is counted; C, clif and JS (which would
/// overflow its own stack, so C/clif only) agree.
#[test]
fn deep_recursion_depth_is_capped() {
    check(
        "bt_deep",
        "fn deep(n: int) -> int:\n    if n == 0:\n        return 10 / n\n    return deep(n - 1) + 1\n\nfn main():\n    print(deep(10000))\n",
        "panic: chia cho 0\n  tại bt_deep.dng:3:16\n  trong deep (bt_deep.dng:3)\n  gọi từ deep (bt_deep.dng:4)\n  … lặp lại thêm 62 lần\n  … 9938 khung nữa\n",
        false,
    );
}

/// More distinct frames than the 20-line cap: `a0` calls `a1` ... (a chain of 25 functions).
#[test]
fn many_distinct_frames_are_capped() {
    let mut src = String::new();
    for i in (0..25).rev() {
        if i == 24 {
            src.push_str(&format!("fn a{i}(n: int) -> int:\n    return 10 / n\n\n"));
        } else {
            src.push_str(&format!(
                "fn a{i}(n: int) -> int:\n    return a{}(n) + 1\n\n",
                i + 1
            ));
        }
    }
    src.push_str("fn main():\n    print(a0(0))\n");
    let mut want =
        String::from("panic: chia cho 0\n  tại bt_chain.dng:2:12\n  trong a24 (bt_chain.dng:2)\n");
    for i in (5..24).rev() {
        let line = (24 - i) * 3 + 2;
        want.push_str(&format!("  gọi từ a{i} (bt_chain.dng:{line})\n"));
    }
    want.push_str("  … 6 khung nữa\n");
    check("bt_chain", &src, &want, true);
}

#[test]
fn panic_inside_closure() {
    check(
        "bt_closure",
        "fn main():\n    let f = fn(x: int) -> int:\n        return 5 / x\n    print(f(0))\n",
        "panic: chia cho 0\n  tại bt_closure.dng:3:16\n  trong main.lambda0 (bt_closure.dng:3)\n  gọi từ main (bt_closure.dng:4)\n",
        true,
    );
}

/// Early returns, `?`, a loop with `break` and returns out of a loop all pop their frame: the later
/// panic shows only `main`, never a stale frame.
#[test]
fn early_return_and_try_pop_frames() {
    let src = "fn pick(x: int) -> int:\n    if x > 0:\n        return x\n    return 0\n\nfn try_it(r: Result[int, str]) -> Result[int, str]:\n    let v = r?\n    return Ok(v + 1)\n\nfn find() -> int:\n    var i = 0\n    while i < 10:\n        if i == 3:\n            return i\n        i += 1\n    return -1\n\nfn first_break() -> int:\n    var i = 0\n    while true:\n        i += 1\n        if i == 4:\n            break\n    return i\n\nfn main():\n    let a = pick(2) + pick(-1)\n    let b = try_it(Err(\"x\"))\n    let c = try_it(Ok(1))\n    let d = find() + first_break()\n    print(10 / (a - 2))\n";
    check(
        "bt_early",
        src,
        "panic: chia cho 0\n  tại bt_early.dng:31:11\n  trong main (bt_early.dng:31)\n",
        true,
    );
}

#[test]
fn panic_in_spawned_thread() {
    check(
        "bt_thread",
        "import std.thread\n\nfn work(n: int) -> int:\n    return 10 / n\n\nfn main():\n    thread.scope(fn(s):\n        s.spawn(fn():\n            print(work(0))\n        )\n    )\n",
        "panic: chia cho 0\n  tại bt_thread.dng:4:12\n  trong work (bt_thread.dng:4)\n  gọi từ main.lambda0.lambda0 (bt_thread.dng:9)\n",
        false,
    );
}

/// `--release` has no shadow stack: the panic prints the message and the location only.
#[test]
fn release_prints_no_backtrace() {
    if !zig_installed() {
        return;
    }
    let (dir, file) = prog(
        "bt_release",
        "fn chia(a: int, b: int) -> int:\n    return a / b\n\nfn main():\n    print(chia(8, 0))\n",
    );
    let (err, code) = run(&dir, &file, &["--release"]);
    assert_eq!(code, Some(101), "{err}");
    assert_eq!(err, "panic: chia cho 0\n  tại bt_release.dng:2:12\n");
}
