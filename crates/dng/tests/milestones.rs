//! Phase 3 milestone ("một game nhỏ dùng raylib", windows-x64 and Linux x64) and the BOM guard. Needs zig and the raylib source in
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

/// The target this host can build AND run: windows-x64 on Windows; on Linux x64 the glibc target against the host's
/// X11/GL headers (`[host-deps]` makes that build non-cross-compilable). `None` elsewhere.
fn host_target() -> Option<&'static str> {
    if cfg!(windows) {
        Some("windows-x64")
    } else if cfg!(all(target_os = "linux", target_arch = "x86_64"))
        && Path::new("/usr/include/X11/Xlib.h").exists()
        && Path::new("/usr/include/GL/gl.h").exists()
    {
        Some("linux-x64-gnu")
    } else {
        None
    }
}

fn build_game(exe: &Path, target: &str) {
    let o = Command::new(env!("CARGO_BIN_EXE_dng"))
        .args(["build", "--target", target, "-o"])
        .arg(exe)
        .current_dir(root().join("examples/raylib_game"))
        .output()
        .unwrap();
    assert!(o.status.success(), "{}", String::from_utf8_lossy(&o.stderr));
    assert!(exe.exists());
}

#[test]
fn raylib_game_builds_on_this_host() {
    if let Some(why) = skip_reason() {
        println!("SKIP raylib_game_builds_on_this_host: {why}");
        return;
    }
    let Some(target) = host_target() else {
        println!("SKIP raylib_game_builds_on_this_host: no buildable target (needs Windows, or Linux x64 with X11/GL headers)");
        return;
    };
    build_game(
        &Path::new(env!("CARGO_TARGET_TMPDIR")).join(format!("raylib_game_build_{target}")),
        target,
    );
}

/// Opt-in (opens a window; Linux needs a display, WSLg works): `DNG_TEST_GUI=1 cargo test -p dng --test milestones`.
/// `DNG_DEMO_FRAMES` leaves after N frames; `DNG_DEMO_KEYS` scripts the arrow keys (one letter per frame at a fixed
/// 1/60 s step) so movement, the walls and the coin collision are checked without a person at the keyboard.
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
    let Some(target) = host_target() else {
        println!("SKIP raylib_game_runs_headless_frames: no runnable target on this host");
        return;
    };
    let exe = Path::new(env!("CARGO_TARGET_TMPDIR")).join(format!("raylib_game_run_{target}"));
    build_game(&exe, target);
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
    let play = |keys: &str| -> String {
        let o = Command::new(&exe)
            .env("DNG_DEMO_KEYS", keys)
            .output()
            .unwrap();
        assert_eq!(o.status.code(), Some(0), "{keys}");
        String::from_utf8_lossy(&o.stdout)
            .lines()
            .find(|l| l.starts_with("score="))
            .unwrap_or("no result line")
            .to_string()
    };
    assert_eq!(
        play(&"L".repeat(300)),
        "score=0 hp=5 px=0 py=210",
        "left wall"
    );
    assert_eq!(
        play(&"U".repeat(300)),
        "score=0 hp=5 px=390 py=0",
        "top wall"
    );
    assert_eq!(
        play(&".".repeat(10)),
        "score=0 hp=5 px=390 py=210",
        "no keys, no movement"
    );
    // 31 frames down (3 px each) and 25 left reach the coin at (320, 330) before any monster does
    let to_coin = format!("{}{}", "D".repeat(31), "L".repeat(25));
    assert_eq!(play(&to_coin), "score=10 hp=5 px=315 py=303", "coin");
}

/// git must keep the BOM of the BOM test program (`.gitattributes` has only text normalization).
#[test]
fn bom_program_still_has_bom() {
    let b = std::fs::read(root().join("tests/run/96_utf8_bom.dng")).unwrap();
    assert!(b.starts_with(&[0xEF, 0xBB, 0xBF]));
}
