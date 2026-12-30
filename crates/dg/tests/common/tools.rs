#![allow(dead_code)]
use std::path::PathBuf;
use std::process::Command;

pub fn skipped_without(what: &str) {
    eprintln!("SKIPPED: {what} is not installed");
}

pub fn zig() -> Option<PathBuf> {
    #[allow(deprecated)]
    let home = std::env::home_dir().unwrap_or_default();
    let tools = std::fs::read_dir(home.join(".dg").join("toolchain"));
    let zig = tools
        .into_iter()
        .flatten()
        .flatten()
        .filter(|d| d.file_name().to_string_lossy().starts_with("zig-"))
        .flat_map(|d| ["zig.exe", "zig"].map(|n| d.path().join(n)))
        .filter(|p| p.is_file())
        .max();
    if zig.is_none() {
        skipped_without("zig");
    }
    zig
}

pub fn zig_installed() -> bool {
    zig().is_some()
}

fn runs(program: &str) -> bool {
    let found = Command::new(program)
        .arg("--version")
        .output()
        .is_ok_and(|o| o.status.success());
    if !found {
        skipped_without(program);
    }
    found
}

pub fn node_installed() -> bool {
    runs("node")
}

pub fn gdb_installed() -> bool {
    runs("gdb")
}
