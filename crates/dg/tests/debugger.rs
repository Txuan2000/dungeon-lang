use std::path::Path;
use std::process::Command;

const SRC: &str = "fn area(width: int, height: int) -> int:
    let total = width * height
    return total + 1

fn main():
    print(area(3, 4))
";

fn zig_installed() -> bool {
    std::env::home_dir().is_some_and(|h| std::fs::read_dir(h.join(".dg").join("toolchain")).is_ok())
}

fn gdb_installed() -> bool {
    Command::new("gdb").arg("--version").output().is_ok()
}

fn contains(file: &Path, text: &str) -> bool {
    let bytes = std::fs::read(file).unwrap();
    bytes.windows(text.len()).any(|w| w == text.as_bytes())
}

#[test]
fn a_debugger_sees_dungeon_lines_and_variables() {
    if !zig_installed() {
        return;
    }
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join("debugger");
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("area.dg"), SRC).unwrap();
    let exe = dir.join(format!("area{}", std::env::consts::EXE_SUFFIX));
    let build = Command::new(env!("CARGO_BIN_EXE_dg"))
        .current_dir(&dir)
        .args(["build", "-g", "area.dg", "-o"])
        .arg(&exe)
        .output()
        .unwrap();
    let errors = String::from_utf8_lossy(&build.stderr);
    assert!(build.status.success(), "{errors}");
    let ran = Command::new(&exe).output().unwrap();
    assert_eq!(String::from_utf8_lossy(&ran.stdout).trim(), "13");

    if cfg!(windows) {
        let symbols = exe.with_extension("pdb");
        assert!(contains(&symbols, "area.dg"));
        assert!(contains(&symbols, "l5_total"));
    }
    if cfg!(target_os = "linux") && gdb_installed() {
        let said = gdb(
            &exe,
            &["break area.dg:3", "run", "info locals", "backtrace"],
        );
        assert!(said.contains("l5_total = 12"), "{said}");
        assert!(said.contains("area.dg:3"), "{said}");
        assert!(said.contains("area.dg:6"), "{said}");
    }
}

const LINES_WITH_CODE_ON_EVERY_CPU: [u32; 5] = [11, 17, 18, 21, 23];

const OPTIMIZED_SRC: &str = "struct Shape:
    width: int
    names: list[str]

enum Move:
    Stop
    Walk(int)

fn steps(shape: Shape, depth: int, last: Move) -> int:
    if depth == 0:
        return shape.width
    let next = Move.Walk(depth - 1)
    match next:
        Stop =>
            return 0
        Walk(rest) =>
            let below = steps(shape, rest, next)
            return below + depth

fn main():
    let shape = Shape(width=3, names=[\"a\", \"b\"])
    print(steps(shape, 4, Move.Stop))
    let double = fn(x: int) -> int: x * 2
    print(double(shape.names.len()))
";

fn build_and_run(dir: &Path, exe: &Path, flags: &[&str]) -> String {
    let build = Command::new(env!("CARGO_BIN_EXE_dg"))
        .current_dir(dir)
        .args(["build", "steps.dg", "-o"])
        .arg(exe)
        .args(flags)
        .output()
        .unwrap();
    let errors = String::from_utf8_lossy(&build.stderr);
    assert!(build.status.success(), "{flags:?}: {errors}");
    assert!(!errors.contains("ghi chú"), "{flags:?}: {errors}");
    let ran = Command::new(exe).output().unwrap();
    assert!(ran.status.success(), "{flags:?}");
    String::from_utf8(ran.stdout).unwrap()
}

fn llvm_tool(name: &str) -> Option<Command> {
    [
        name.to_string(),
        format!("C:/Program Files/LLVM/bin/{name}.exe"),
    ]
    .into_iter()
    .find(|path| Command::new(path).arg("--version").output().is_ok())
    .map(Command::new)
}

#[test]
fn an_optimized_program_keeps_lines_names_and_types() {
    if !cfg!(windows) || !zig_installed() {
        return;
    }
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join("debugger_llvm");
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("steps.dg"), OPTIMIZED_SRC).unwrap();
    let exe = |name: &str| dir.join(format!("{name}.exe"));
    let plain = exe("plain");
    let expected = build_and_run(&dir, &plain, &["--release"]);
    assert_eq!(expected.replace('\r', ""), "13\n4\n");
    assert!(!plain.with_extension("pdb").exists());

    let through_c = exe("through_c");
    let flags = ["-g", "--release", "--backend", "c"];
    assert_eq!(build_and_run(&dir, &through_c, &flags), expected);
    assert!(contains(&through_c.with_extension("pdb"), "_below"));

    let debuggable = exe("debuggable");
    let flags = ["-g", "--release", "--backend", "llvm"];
    assert_eq!(build_and_run(&dir, &debuggable, &flags), expected);
    let symbols = debuggable.with_extension("pdb");
    for name in [
        "steps.dg",
        "below",
        "Shape",
        "width",
        "names",
        "Walk_0",
        "list[str]",
    ] {
        assert!(contains(&symbols, name), "{name}");
    }
    assert!(!contains(&symbols, "$t\0"));

    let Some(mut pdbutil) = llvm_tool("llvm-pdbutil") else {
        return;
    };
    let dump = pdbutil.args(["dump", "-l"]).arg(&symbols).output().unwrap();
    let said = String::from_utf8_lossy(&dump.stdout);
    let (_, tables) = said.split_once("steps.dg (").expect("line table");
    let table: Vec<&str> = tables
        .lines()
        .skip(1)
        .take_while(|l| l.is_empty() || l.starts_with(' '))
        .collect();
    let table = table.join("\n");
    for line in LINES_WITH_CODE_ON_EVERY_CPU {
        assert!(table.contains(&format!(" {line} 0000")), "{line}: {table}");
    }
}

fn gdb(exe: &Path, commands: &[&str]) -> String {
    let script = exe.with_extension("gdb");
    std::fs::write(&script, commands.join("\n")).unwrap();
    let mut gdb = Command::new("gdb");
    gdb.args(["-batch", "-nx", "-x"]).arg(&script);
    let said = gdb.arg(exe).output().unwrap();
    String::from_utf8_lossy(&said.stdout).into_owned()
}

#[test]
fn an_optimized_macos_program_keeps_lines_names_and_types() {
    if !cfg!(target_os = "macos") || !zig_installed() {
        return;
    }
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join("debugger_macos");
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("steps.dg"), OPTIMIZED_SRC).unwrap();
    let exe = dir.join("steps");
    let flags = ["-g", "--release", "--backend", "llvm"];
    assert_eq!(build_and_run(&dir, &exe, &flags), "13\n4\n");

    let mut lldb = Command::new("lldb");
    lldb.args(["--batch", "--no-lldbinit"]);
    for line in LINES_WITH_CODE_ON_EVERY_CPU {
        let lookup = format!("image lookup --file steps.dg --line {line}");
        lldb.args(["-o", &lookup]);
    }
    let said = lldb.args(["-o", "image lookup --type Shape"]).arg(&exe);
    let said = said.stdin(std::process::Stdio::null()).output().unwrap();
    let said = String::from_utf8_lossy(&said.stdout);
    for line in LINES_WITH_CODE_ON_EVERY_CPU {
        assert!(
            said.contains(&format!("found in steps.dg:{line}")),
            "{line}: {said}"
        );
    }
    assert!(said.contains("width") && said.contains("names"), "{said}");
}

#[test]
fn an_optimized_linux_program_keeps_lines_names_and_types() {
    if !zig_installed() || !gdb_installed() {
        eprintln!("SKIPPED: needs zig + gdb");
        return;
    }
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join("debugger_dwarf");
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("steps.dg"), OPTIMIZED_SRC).unwrap();
    let exe = dir.join("steps");
    let target = if cfg!(all(target_os = "linux", target_arch = "aarch64")) {
        "linux-arm64"
    } else {
        "linux-x64"
    };
    let build = Command::new(env!("CARGO_BIN_EXE_dg"))
        .current_dir(&dir)
        .args(["build", "steps.dg", "-g", "--release", "--backend", "llvm"])
        .args(["--target", target, "-o"])
        .arg(&exe)
        .output()
        .unwrap();
    let errors = String::from_utf8_lossy(&build.stderr);
    assert!(build.status.success(), "{errors}");
    assert!(!errors.contains("ghi chú"), "{errors}");

    for line in LINES_WITH_CODE_ON_EVERY_CPU {
        let said = gdb(&exe, &[&format!("info line steps.dg:{line}")]);
        assert!(said.contains("starts at address"), "{line}: {said}");
    }
    let said = gdb(&exe, &["ptype struct Shape"]);
    assert!(said.contains("width;") && said.contains("names;"), "{said}");

    if cfg!(target_os = "linux") {
        let said = gdb(&exe, &["break steps.dg:11", "run", "backtrace"]);
        assert!(said.contains("steps.dg:11"), "{said}");
        assert!(said.contains("steps.dg:21"), "{said}");
        let ran = Command::new(&exe).output().unwrap();
        assert_eq!(String::from_utf8_lossy(&ran.stdout), "13\n4\n");
    }
}

#[test]
fn debug_information_is_only_for_native_programs() {
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join("debugger_js");
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("area.dg"), SRC).unwrap();
    let build = Command::new(env!("CARGO_BIN_EXE_dg"))
        .current_dir(&dir)
        .args(["build", "-g", "--target", "js", "area.dg"])
        .output()
        .unwrap();
    assert!(!build.status.success());
    assert!(
        String::from_utf8_lossy(&build.stderr).contains("`-g` chỉ dùng cho chương trình native")
    );
}
