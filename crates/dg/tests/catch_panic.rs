use std::path::{Path, PathBuf};
use std::process::Command;

fn has_zig() -> bool {
    #[allow(deprecated)]
    let home = std::env::home_dir().unwrap_or_default();
    std::fs::read_dir(home.join(".dg").join("toolchain")).is_ok_and(|tools| {
        tools.flatten().any(|d| {
            ["zig.exe", "zig"]
                .iter()
                .any(|n| d.path().join(n).is_file())
        })
    })
}

const BACKENDS: [&[&str]; 3] = [&["--backend", "c"], &["--backend", "clif"], &["--release"]];

const MANY: &str = "import std.task

struct Row:
    name: str
    tags: list[str]

enum Kind:
    Plain(str)
    Full(Row)

fn pick(rows: owned list[Row], i: int) -> str:
    let first = rows[0].name + \"x\"
    return first + rows[i].name

async fn leaf(i: int, rows: owned list[Row]) -> str:
    if i % 2 == 0:
        await task.sleep_ms(0)
    return pick(rows, i)

async fn wait_long(s: owned str) -> str:
    await task.sleep_ms(3600000)
    return s

async fn body(i: int) -> str:
    let kind = Full(Row(name=f\"k{i}\", tags=[f\"t{i}\"]))
    let rows = [Row(name=f\"r{i}\", tags=[f\"a{i}\", \"b\"])]
    let shared = rc([f\"s{i}\"])
    let running = wait_long(f\"w{i}\")
    let (a, b) = (f\"a{i}\", [f\"b{i}\"])
    if i % 3 == 0:
        await task.group(fn(g):
            g.spawn(wait_long(a + \"1\"))
            g.spawn(task.sleep_ms(5000))
            g.spawn(leaf(4, rows))
        )
    if i % 3 == 1:
        shared.update(fn(xs: inout list[str]): xs.push(b[i + 5]))
    let got = await leaf(i % 5 + 1, rows)
    match kind:
        Plain(s) => return s + got
        Full(r) => return r.name + got + await running

async fn main():
    var caught = 0
    for i in range(2000):
        match await task.catch_panic(fn(): body(i)):
            Ok(s) => print(\"không panic\", s)
            Err(e) => caught += 1
    print(caught)
";

fn run_counting_memory(dir: &Path, name: &str, src: &Path, expected: &str) {
    for (i, backend) in BACKENDS.iter().enumerate() {
        let exe: PathBuf = dir.join(format!("{name}-{i}{}", std::env::consts::EXE_SUFFIX));
        let built = Command::new(env!("CARGO_BIN_EXE_dg"))
            .arg("build")
            .args(*backend)
            .arg("--alloc-check")
            .arg(src)
            .arg("-o")
            .arg(&exe)
            .output()
            .unwrap();
        assert!(
            built.status.success(),
            "{}",
            String::from_utf8_lossy(&built.stderr)
        );
        let out = Command::new(&exe).output().unwrap();
        let err = String::from_utf8_lossy(&out.stderr);
        let tail: String = err.lines().rev().take(8).collect::<Vec<_>>().join("\n");
        assert_eq!(out.status.code(), Some(0), "{name} {backend:?}: {tail}");
        assert!(
            !err.contains("live allocations"),
            "{name} {backend:?}: {tail}"
        );
        let text = String::from_utf8_lossy(&out.stdout).replace("\r\n", "\n");
        assert_eq!(text, expected, "{name} {backend:?}");
    }
}

#[test]
fn caught_panics_free_everything_the_stopped_work_owned() {
    if !has_zig() {
        eprintln!("skipped: no zig");
        return;
    }
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join("catch_panic");
    std::fs::create_dir_all(&dir).unwrap();
    let many = dir.join("many.dg");
    std::fs::write(&many, MANY).unwrap();
    run_counting_memory(&dir, "many", &many, "2000\n");
    let programs = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tests/run");
    for name in [
        "c49_task_catch_panic",
        "c50_http_catch_panics",
        "c51_catch_panic_edges",
        "c52_catch_panic_every_place",
    ] {
        let expected = std::fs::read_to_string(programs.join(format!("{name}.out"))).unwrap();
        let expected = expected.replace("\r\n", "\n");
        run_counting_memory(&dir, name, &programs.join(format!("{name}.dg")), &expected);
    }
}
