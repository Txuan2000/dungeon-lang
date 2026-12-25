use std::path::{Path, PathBuf};
use std::process::Command;

fn zig() -> Option<PathBuf> {
    #[allow(deprecated)]
    let home = std::env::home_dir()?;
    let tools = std::fs::read_dir(home.join(".dg").join("toolchain")).ok()?;
    tools
        .flatten()
        .flat_map(|d| ["zig.exe", "zig"].map(|n| d.path().join(n)))
        .filter(|p| p.is_file())
        .max()
}

const SRC: &str = "import std.os
import std.task

struct Row:
    cells: list[int]

fn sink(rows: list[Row]) -> int:
    return rows.len()

async fn child(n: int) -> int:
    return n

async fn grow(what: str):
    var xs = [1]
    var d = {1: 1}
    var s = \"0123456789abcdef\"
    let rows = [Row(cells=[1, 2, 3])]
    var i = 0
    while what == \"push\":
        xs.push(1) # push
    while what == \"extend\":
        xs.extend([1]) # extend
    while what == \"insert\":
        xs.insert(0, 1) # insert
    while what == \"dict\":
        i += 1
        d[i] = i # dict
    while what == \"concat\":
        s = s + s # concat
    while what == \"format\":
        s = f\"{i}\" # format
    while what == \"clone\":
        let copy = rows # clone
        i += sink(copy)
    while what == \"chars\":
        i += s.chars().len() # chars
    while what == \"split\":
        i += s.split(\"5\").len() # split
    while what == \"rc\":
        i += rc(5).get() # rc
    while what == \"literal\":
        i += [1, 2, 3].len() # literal
    while what == \"task\":
        i += await child(1) # task

async fn main():
    await grow(os.args()[0])
";

#[test]
fn running_out_of_memory_names_the_line() {
    let Some(zig) = zig() else { return };
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join("oom_location");
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("oom.dg"), SRC).unwrap();
    let o = Command::new(env!("CARGO_BIN_EXE_dg"))
        .current_dir(&dir)
        .args(["emit-c", "oom.dg"])
        .output()
        .unwrap();
    assert!(o.status.success(), "{}", String::from_utf8_lossy(&o.stderr));
    let mut c = b"#define DG_ALLOC_BUDGET 200000\n".to_vec();
    c.extend_from_slice(&o.stdout);
    std::fs::write(dir.join("oom.c"), c).unwrap();
    let exe = dir.join(format!("oom{}", std::env::consts::EXE_SUFFIX));
    let cc = Command::new(zig)
        .current_dir(&dir)
        .args(["cc", "-std=c11", "-O1", "-fno-strict-aliasing", "-fwrapv"])
        .args(["oom.c", "-o"])
        .arg(&exe)
        .output()
        .unwrap();
    assert!(
        cc.status.success(),
        "{}",
        String::from_utf8_lossy(&cc.stderr)
    );
    let cases = SRC
        .lines()
        .enumerate()
        .filter_map(|(i, l)| Some((i + 1, l.split_once(" # ")?.1)));
    let mut seen = 0;
    for (line, what) in cases {
        let r = Command::new(&exe).arg(what).output().unwrap();
        let err = String::from_utf8_lossy(&r.stderr);
        assert_eq!(r.status.code(), Some(101), "{what}: {err}");
        assert!(err.contains("panic: hết bộ nhớ"), "{what}: {err}");
        assert!(err.contains(&format!("oom.dg:{line}")), "{what}: {err}");
        seen += 1;
    }
    assert_eq!(seen, 12);
}
