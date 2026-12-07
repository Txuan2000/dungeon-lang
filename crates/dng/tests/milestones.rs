//! Phase 3 milestone ("một game nhỏ dùng raylib") and the BOM guard. Needs zig and the raylib source in
//! `~/.dng/cache/src` (never downloads: a missing cache skips with a printed reason).
use std::path::{Path, PathBuf};
use std::process::Command;

fn root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
}

/// `Some(skip reason)` when the offline prerequisites are missing.
fn skip_reason() -> Option<String> {
    #[allow(deprecated)]
    let home = std::env::home_dir()?.join(".dng");
    let zig = std::fs::read_dir(home.join("toolchain"))
        .map(|d| {
            d.flatten()
                .any(|e| e.file_name().to_string_lossy().starts_with("zig-"))
        })
        .unwrap_or(false);
    if !zig {
        return Some("zig is not installed".into());
    }
    let lock = std::fs::read_to_string(root().join("examples/raylib_game/dng.lock")).unwrap();
    let sha = lock
        .lines()
        .find_map(|l| l.strip_prefix("sha256 = \""))
        .and_then(|l| l.strip_suffix('"'))
        .expect("sha256 in dng.lock");
    if !home.join("cache/src").join(sha).is_dir() {
        return Some(format!("raylib source {sha} is not in ~/.dng/cache/src"));
    }
    None
}

fn build_game(exe: &Path) {
    let o = Command::new(env!("CARGO_BIN_EXE_dng"))
        .args(["build", "--target", "windows-x64", "-o"])
        .arg(exe)
        .current_dir(root().join("examples/raylib_game"))
        .output()
        .unwrap();
    assert!(o.status.success(), "{}", String::from_utf8_lossy(&o.stderr));
    assert!(exe.exists());
}

#[test]
fn raylib_game_builds_for_windows() {
    if let Some(why) = skip_reason() {
        println!("SKIP raylib_game_builds_for_windows: {why}");
        return;
    }
    build_game(&Path::new(env!("CARGO_TARGET_TMPDIR")).join("raylib_game_build.exe"));
}

/// Opt-in: opens a window briefly. `DNG_TEST_GUI=1 cargo test -p dng --test milestones`.
#[test]
fn raylib_game_runs_headless_frames() {
    if std::env::var("DNG_TEST_GUI").as_deref() != Ok("1") {
        println!("SKIP raylib_game_runs_headless_frames: set DNG_TEST_GUI=1 (opens a window)");
        return;
    }
    if let Some(why) = skip_reason() {
        println!("SKIP raylib_game_runs_headless_frames: {why}");
        return;
    }
    if !cfg!(windows) {
        println!(
            "SKIP raylib_game_runs_headless_frames: the windows-x64 build runs on Windows only"
        );
        return;
    }
    let exe = Path::new(env!("CARGO_TARGET_TMPDIR")).join("raylib_game_run.exe");
    build_game(&exe);
    let o = Command::new(&exe)
        .env("DNG_DEMO_FRAMES", "120")
        .output()
        .unwrap();
    assert_eq!(
        o.status.code(),
        Some(0),
        "{}",
        String::from_utf8_lossy(&o.stderr)
    );
}

/// git must keep the BOM of the BOM test program (`.gitattributes` has only text normalization).
#[test]
fn bom_program_still_has_bom() {
    let b = std::fs::read(root().join("tests/run/96_utf8_bom.dng")).unwrap();
    assert!(b.starts_with(&[0xEF, 0xBB, 0xBF]));
}
