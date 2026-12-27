//! A panic in a child of `task.group` cancels the other children (end-to-end, needs zig, skipped
//! otherwise): they run no more code and their frames are dropped, so the values they own are freed.
//! The C runtime built with `DG_ALLOC_CHECK` reports the live allocations right after the
//! cancellation; the same program with empty (allocation-free) values in the siblings must report the
//! same number, i.e. nothing the cancelled tasks owned is still alive.
use std::path::{Path, PathBuf};
use std::process::Command;

fn zig() -> Option<PathBuf> {
    #[allow(deprecated)]
    let home = std::env::home_dir()?;
    let mut dirs: Vec<_> = std::fs::read_dir(home.join(".dg").join("toolchain"))
        .ok()?
        .flatten()
        .map(|e| e.path())
        .filter(|p| {
            p.file_name()
                .is_some_and(|n| n.to_string_lossy().starts_with("zig-"))
        })
        .collect();
    dirs.sort();
    let d = dirs.pop()?;
    ["zig.exe", "zig"]
        .iter()
        .map(|e| d.join(e))
        .find(|p| p.is_file())
}

/// `{N}` is the size of the values the siblings own (0: no allocation at all).
const SRC: &str = "import std.task

fn fill(n: int) -> list[str]:
    var xs: list[str] = []
    for i in range(0, n):
        xs.push(f\"item {i}\")
    return xs

async fn holder(n: int) -> int:
    let xs = fill(n)
    await task.sleep_ms(200)
    print(\"holder runs after the panic\")
    return xs.len()

async fn awaiting(n: int) -> int:
    let xs = fill(n)
    let r = await holder(n)
    print(\"awaiting runs after the panic\")
    return r + xs.len()

async fn nested(n: int) -> int:
    let xs = fill(n)
    await task.group(fn(g):
        g.spawn(holder(n))
        g.spawn(awaiting(n))
    )
    print(\"nested runs after the panic\")
    return xs.len()

async fn broken() -> int:
    await task.sleep_ms(20)
    panic(\"con bị lỗi giữa chừng\")

async fn main():
    let xs = fill({N})
    await task.group(fn(g):
        g.spawn(holder({N}))
        g.spawn(awaiting({N}))
        g.spawn(nested({N}))
        g.spawn(broken())
        g.spawn(holder({N}))
    )
    print(\"không bao giờ tới đây\")
";

/// The same shape but the panic comes from a grandchild of an inner group.
const SRC_DEEP: &str = "import std.task

fn fill(n: int) -> list[str]:
    var xs: list[str] = []
    for i in range(0, n):
        xs.push(f\"item {i}\")
    return xs

async fn holder(n: int) -> int:
    let xs = fill(n)
    await task.sleep_ms(200)
    print(\"holder runs after the panic\")
    return xs.len()

async fn broken() -> int:
    await task.sleep_ms(20)
    panic(\"con bị lỗi giữa chừng\")

async fn inner(n: int) -> int:
    let xs = fill(n)
    await task.group(fn(g):
        g.spawn(holder(n))
        g.spawn(broken())
    )
    return xs.len()

async fn main():
    await task.group(fn(g):
        g.spawn(holder({N}))
        g.spawn(inner({N}))
        g.spawn(holder({N}))
    )
";

const SRC_OPERANDS: &str = "import std.task

struct Pair:
    a: list[str]
    b: list[str]

fn fill(n: int) -> list[str]:
    var xs: list[str] = []
    for i in range(0, n):
        xs.push(f\"item {i}\")
    return xs

async fn late(n: int) -> list[str]:
    await task.sleep_ms(200)
    return fill(n)

fn both(a: owned list[str], b: owned list[str]) -> int:
    return a.len() + b.len()

async fn in_list(n: int) -> int:
    let xs = [fill(n), fill(n), await late(n)]
    return xs.len()

async fn in_struct(n: int) -> int:
    let p = Pair(a=fill(n), b=await late(n))
    return p.a.len()

async fn in_call(n: int) -> int:
    let moved = fill(n)
    return both(moved, await late(n))

async fn broken() -> int:
    await task.sleep_ms(20)
    panic(\"con bị lỗi giữa chừng\")

async fn main():
    await task.group(fn(g):
        g.spawn(in_list({N}))
        g.spawn(in_struct({N}))
        g.spawn(in_call({N}))
        g.spawn(broken())
    )
";

fn live_after_cancel(dir: &Path, name: &str, src: &str) -> i64 {
    let dg = dir.join(format!("{name}.dg"));
    std::fs::write(&dg, src).unwrap();
    let o = Command::new(env!("CARGO_BIN_EXE_dg"))
        .current_dir(dir)
        .arg("emit-c")
        .arg(&dg)
        .output()
        .unwrap();
    assert!(o.status.success(), "{}", String::from_utf8_lossy(&o.stderr));
    let c = dir.join(format!("{name}.c"));
    let mut text = b"#define DG_ALLOC_CHECK 1\n".to_vec();
    text.extend_from_slice(&o.stdout);
    std::fs::write(&c, text).unwrap();
    let exe = dir.join(format!("{name}{}", std::env::consts::EXE_SUFFIX));
    let cc = Command::new(zig().unwrap())
        .args(["cc", "-std=c11", "-O1", "-fno-strict-aliasing", "-fwrapv"])
        .args(["-fsanitize=undefined", "-fsanitize-undefined-trap-on-error"])
        .arg(&c)
        .arg("-o")
        .arg(&exe)
        .output()
        .unwrap();
    assert!(
        cc.status.success(),
        "{}",
        String::from_utf8_lossy(&cc.stderr)
    );
    let r = Command::new(&exe).output().unwrap();
    let (out, err) = (
        String::from_utf8_lossy(&r.stdout),
        String::from_utf8_lossy(&r.stderr),
    );
    assert_eq!(r.status.code(), Some(101), "{name}: {err}");
    assert_eq!(out, "", "{name}: no sibling may run after the panic");
    assert!(err.contains("panic: con bị lỗi giữa chừng"), "{err}");
    assert!(err.contains("tại "), "location kept: {err}");
    let line = err
        .lines()
        .find_map(|l| l.strip_prefix("dg: live allocations after cancel: "))
        .unwrap_or_else(|| panic!("{name}: no cancel report in {err}"));
    line.trim().parse().unwrap()
}

#[test]
fn cancelled_children_free_what_they_own() {
    if zig().is_none() {
        return;
    }
    let dir: PathBuf = Path::new(env!("CARGO_TARGET_TMPDIR")).join("async_cancel");
    std::fs::create_dir_all(&dir).unwrap();
    for (name, src) in [
        ("shape", SRC),
        ("deep", SRC_DEEP),
        ("operands", SRC_OPERANDS),
    ] {
        let big = live_after_cancel(&dir, &format!("{name}_big"), &src.replace("{N}", "40"));
        let none = live_after_cancel(&dir, &format!("{name}_none"), &src.replace("{N}", "0"));
        assert_eq!(big - none, 0, "{name}: cancelled frames leaked");
    }
}
