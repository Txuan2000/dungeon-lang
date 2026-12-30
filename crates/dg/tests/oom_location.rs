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

fn twice(start: fn(int) -> task.Task[int]) -> task.Task[int]:
    return start(1)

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
    while what == \"passed\":
        i += await twice(child) # passed

async fn main():
    await grow(os.args()[0])
";

type Files = Vec<(&'static str, Vec<u8>)>;

fn programs() -> Vec<(&'static str, Files)> {
    let mut sm = dg_ast::SourceMap::default();
    let id = sm.add("oom.dg", SRC);
    let (os, arch) = (std::env::consts::OS, std::env::consts::ARCH);
    let host = dg_front::TargetInfo {
        os: os.into(),
        arch: arch.into(),
    };
    let mut p = dg_front::compile(&mut sm, id, &host, None)
        .unwrap_or_else(|_| panic!("compile"))
        .program;
    dg_ir::asynclower::lower(&mut p);
    dg_opt::move_last_uses(&mut p);
    let limited = |c: String| format!("#define DG_ALLOC_BUDGET 200000\n{c}").into_bytes();
    let mut all = vec![("c", vec![("c.c", limited(dg_cgen::emit_c(&p)))])];
    let clif = match (os, arch) {
        ("windows", "x86_64") => Some(dg_clif::Target::WindowsX64),
        ("linux", "x86_64") => Some(dg_clif::Target::LinuxX64),
        ("linux", "aarch64") => Some(dg_clif::Target::LinuxArm64),
        _ => None,
    };
    if let Some(target) = clif {
        let c = dg_clif::compile(&p, target).unwrap();
        let helper = limited(dg_cgen::emit_helper_unit(&p, &c.wraps));
        all.push(("clif", vec![("clif.o", c.object), ("clif.c", helper)]));
    }
    let triple = match (os, arch) {
        ("windows", "x86_64") => "x86_64-unknown-windows-gnu",
        ("linux", "x86_64") => "x86_64-unknown-linux-gnu",
        ("linux", "aarch64") => "aarch64-unknown-linux-gnu",
        ("macos", "aarch64") => "arm64-apple-macosx",
        _ => return all,
    };
    dg_opt::optimize(&mut p);
    let target = dg_llvm::Target {
        triple,
        callers_widen_integers_below: 32,
        debug_format: dg_llvm::DebugFormat::Dwarf,
    };
    let c = dg_llvm::compile(&p, target).unwrap();
    let helper = limited(dg_cgen::emit_helper_unit_release(&p, &c.wraps));
    all.push(("llvm", vec![("llvm.ll", c.ir.into()), ("llvm.c", helper)]));
    all
}

#[test]
fn running_out_of_memory_names_the_line() {
    let Some(zig) = zig() else { return };
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join("oom_location");
    std::fs::create_dir_all(&dir).unwrap();
    for (backend, files) in programs() {
        let exe = dir.join(format!("{backend}{}", std::env::consts::EXE_SUFFIX));
        let mut cc = Command::new(&zig);
        cc.current_dir(&dir)
            .args(["cc", "-w", "-O1", "-fno-strict-aliasing", "-fwrapv"]);
        for (name, content) in files {
            std::fs::write(dir.join(name), content).unwrap();
            cc.arg(name);
        }
        let cc = cc.arg("-o").arg(&exe).output().unwrap();
        let why = String::from_utf8_lossy(&cc.stderr);
        assert!(cc.status.success(), "{backend}: {why}");
        let cases = SRC
            .lines()
            .enumerate()
            .filter_map(|(i, l)| Some((i + 1, l.split_once(" # ")?.1)));
        let mut seen = 0;
        for (line, what) in cases {
            let r = Command::new(&exe).arg(what).output().unwrap();
            let err = String::from_utf8_lossy(&r.stderr);
            assert_eq!(r.status.code(), Some(101), "{backend} {what}: {err}");
            let mut said = err.lines();
            assert_eq!(said.next(), Some("panic: hết bộ nhớ"), "{backend} {what}");
            let place = said.next().unwrap_or("");
            let expected = format!("  tại oom.dg:{line}:");
            assert!(place.starts_with(&expected), "{backend} {what}: {err}");
            seen += 1;
        }
        assert_eq!(seen, 13);
    }
}
