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
        let gdb = Command::new("gdb")
            .args(["-batch", "-nx", "-ex", "break area.dg:3", "-ex", "run"])
            .args(["-ex", "info locals", "-ex", "backtrace"])
            .arg(&exe)
            .output()
            .unwrap();
        let said = String::from_utf8_lossy(&gdb.stdout);
        assert!(said.contains("l5_total = 12"), "{said}");
        assert!(said.contains("area.dg:3"), "{said}");
        assert!(said.contains("area.dg:6"), "{said}");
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
