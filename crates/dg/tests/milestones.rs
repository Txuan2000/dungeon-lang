//! Phase 3 milestone ("một game nhỏ dùng raylib", windows-x64 and Linux x64) and the BOM guard. Needs zig and the raylib source in
//! `~/.dg/cache/src` (never downloads: a missing cache skips with a printed reason).
use std::path::{Path, PathBuf};
use std::process::Command;

fn root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
}

/// `Some(skip reason)` when the offline prerequisites are missing.
fn skip_reason(example: &str, may_download: bool) -> Option<String> {
    #[allow(deprecated)]
    let home = std::env::home_dir()?.join(".dg");
    let zig = std::fs::read_dir(home.join("toolchain"))
        .map(|d| {
            d.flatten()
                .any(|e| e.file_name().to_string_lossy().starts_with("zig-"))
        })
        .unwrap_or(false);
    if !zig {
        return Some("zig is not installed".into());
    }
    let lock = root().join("examples").join(example).join("dg.lock");
    if !lock.exists() {
        return None;
    }
    let lock = std::fs::read_to_string(lock).unwrap();
    let sha = lock
        .lines()
        .find_map(|l| l.strip_prefix("sha256 = \""))
        .and_then(|l| l.strip_suffix('"'))
        .expect("sha256 in dg.lock");
    if !may_download && !home.join("cache/src").join(sha).is_dir() {
        return Some(format!(
            "{example} C source {sha} is not in ~/.dg/cache/src"
        ));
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
        && Path::new("/usr/lib/x86_64-linux-gnu/libX11.so").exists() // the catalog's Debian/Ubuntu lib dir
        && [
            "X11/extensions/Xrandr.h",
            "X11/extensions/Xinerama.h",
            "X11/extensions/XInput2.h",
            "X11/Xcursor/Xcursor.h",
        ]
        .iter()
        .all(|h| Path::new("/usr/include").join(h).exists())
    {
        Some("linux-x64-gnu")
    } else if cfg!(target_os = "macos") {
        Some(if cfg!(target_arch = "aarch64") {
            "macos-arm64"
        } else {
            "macos-x64"
        })
    } else {
        None
    }
}

const PAINT: &str = r#"import c "raylib.h" as rl

fn main():
    unsafe:
        var image = rl.GenImageColor(8, 4, rl.Color(r=10, g=20, b=30, a=255))
        rl.ImageDrawRectangle(image, 2, 1, 3, 2, rl.Color(r=200, g=100, b=50, a=255))
        for y in range(4):
            var row = ""
            for x in range(8):
                row += "x" if rl.GetImageColor(image, x.to_i32(), y.to_i32()).r == 200 else "."
            print(row)
        rl.UnloadImage(image)
"#;

#[test]
fn raylib_paints_an_image_without_a_window() {
    let (Some(target), None) = (host_target(), skip_reason("raylib_game", false)) else {
        println!("SKIP raylib_paints_an_image_without_a_window: no raylib on this host");
        return;
    };
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join("raylib_paint");
    std::fs::create_dir_all(dir.join("src")).unwrap();
    for file in ["dg.toml", "dg.lock"] {
        std::fs::copy(
            root().join("examples/raylib_game").join(file),
            dir.join(file),
        )
        .unwrap();
    }
    std::fs::write(dir.join("src/main.dg"), PAINT).unwrap();
    for release in [None, Some("--release")] {
        let exe = dir.join(format!("paint{}", std::env::consts::EXE_SUFFIX));
        let built = Command::new(env!("CARGO_BIN_EXE_dg"))
            .args(["build", "--target", target, "-o"])
            .arg(&exe)
            .args(release)
            .current_dir(&dir)
            .output()
            .unwrap();
        let errors = String::from_utf8_lossy(&built.stderr).into_owned();
        assert!(built.status.success(), "{errors}");
        let out = Command::new(&exe).output().unwrap();
        assert_eq!(
            String::from_utf8_lossy(&out.stdout).replace("\r\n", "\n"),
            "........\n..xxx...\n..xxx...\n........\n",
            "{release:?}"
        );
    }
}

fn build_game(exe: &Path, target: &str) {
    let o = Command::new(env!("CARGO_BIN_EXE_dg"))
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
    if let Some(why) = skip_reason("raylib_game", false) {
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

/// Opt-in (opens a window; Linux needs a display, WSLg works): `DG_TEST_GUI=1 cargo test -p dg --test milestones`.
/// `DG_DEMO_FRAMES` leaves after N frames; `DG_DEMO_KEYS` scripts the arrow keys (one letter per frame at a fixed
/// 1/60 s step) so movement, the walls and the coin collision are checked without a person at the keyboard.
#[test]
fn raylib_game_runs_headless_frames() {
    if std::env::var("DG_TEST_GUI").as_deref() != Ok("1") {
        println!("SKIP raylib_game_runs_headless_frames: set DG_TEST_GUI=1 (opens a window)");
        return;
    }
    if let Some(why) = skip_reason("raylib_game", false) {
        println!("SKIP raylib_game_runs_headless_frames: {why}");
        return;
    }
    let Some(target) = host_target() else {
        println!("SKIP raylib_game_runs_headless_frames: no runnable target on this host");
        return;
    };
    if target.starts_with("macos") && std::env::var_os("CI").is_some() {
        println!("SKIP raylib_game_runs_headless_frames: the CI Macs have no GPU");
        return;
    }
    if target.starts_with("linux")
        && std::env::var_os("DISPLAY").is_none()
        && std::env::var_os("WAYLAND_DISPLAY").is_none()
    {
        println!("SKIP raylib_game_runs_headless_frames: no DISPLAY/WAYLAND_DISPLAY");
        return;
    }
    let exe = Path::new(env!("CARGO_TARGET_TMPDIR")).join(format!("raylib_game_run_{target}"));
    build_game(&exe, target);
    let o = Command::new(&exe)
        .env("DG_DEMO_FRAMES", "120")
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
            .env("DG_DEMO_KEYS", keys)
            .output()
            .unwrap();
        assert_eq!(o.status.code(), Some(0), "{keys}");
        String::from_utf8_lossy(&o.stdout)
            .lines()
            .find(|l| l.starts_with("score="))
            .unwrap_or("no result line")
            .to_string()
    };
    // Expected lines come from a model of `Game.update` (same rules, f32 steps of 3 px per frame) and were checked
    // against the real game on windows-x64 and linux-x64-gnu. Start: (390, 210), hp 5, 4 coins, 3 monsters.
    let rep = |c: &str, n: usize| c.repeat(n);
    let over = format!(
        "{}{}{}{}{}",
        rep("R", 19),
        rep("D", 11),
        rep("L", 2),
        rep("DL", 5),
        rep(".L.L.L", 45)
    );
    let win = format!(
        "{}{}{}{}{}",
        rep("D", 35),
        rep("L", 21),
        rep("R", 120),
        rep("U", 69),
        rep("L", 187)
    );
    let start = "score=0 hp=5 px=390 py=210 over=false won=false";
    // where exactly the last hit lands depends on f32 rounding, so game over is checked by state, not position
    let dead = play(&over);
    assert!(
        dead.starts_with("score=0 hp=0 ") && dead.ends_with("over=true won=false"),
        "game over: {dead}"
    );
    let won = "score=40 hp=4 px=126 py=108 over=false won=true";
    let cases: Vec<(&str, String, &str)> = vec![
        (
            "left wall",
            rep("L", 300),
            "score=0 hp=5 px=0 py=210 over=false won=false",
        ),
        (
            "top wall",
            rep("U", 300),
            "score=0 hp=5 px=390 py=0 over=false won=false",
        ),
        (
            "bottom wall",
            rep("D", 300),
            "score=0 hp=5 px=390 py=422 over=false won=false",
        ),
        // the right wall is also where monster 3 turns round: one hit on the way
        (
            "right wall",
            rep("R", 300),
            "score=0 hp=4 px=772 py=210 over=false won=false",
        ),
        ("no keys, no movement", rep(".", 10), start),
        ("R means nothing while playing", rep("r", 5), start),
        // 31 frames down (3 px each) and 25 left reach the coin at (320, 330) before any monster does
        (
            "coin",
            format!("{}{}", rep("D", 31), rep("L", 25)),
            "score=10 hp=5 px=315 py=303 over=false won=false",
        ),
        // standing in monster 2's lane: it crosses once and takes one hp, then 1 s of invulnerability
        (
            "monster hit",
            format!("{}{}", rep("D", 14), rep(".", 100)),
            "score=0 hp=4 px=390 py=252 over=false won=false",
        ),
        // following monster 2 closely: a hit every second until hp is 0; the keys after that do nothing
        ("game over", over.clone(), &dead),
        (
            "keys ignored after game over",
            format!("{over}{}", rep("U", 50)),
            &dead,
        ),
        ("R restarts after game over", format!("{over}r"), start),
        (
            "play again after restart",
            format!("{over}{}{}", rep("rL", 5), rep("L", 5)),
            "score=0 hp=5 px=360 py=210 over=false won=false",
        ),
        // all four coins (one monster hit on the way)
        ("win", win.clone(), won),
        (
            "keys ignored after winning",
            format!("{win}{}", rep("U", 40)),
            won,
        ),
        ("R restarts after winning", format!("{win}r"), start),
    ];
    for (name, keys, want) in cases {
        assert_eq!(play(&keys), want, "{name}");
    }
}

/// git must keep the BOM of the BOM test program (`.gitattributes` has only text normalization).
#[test]
fn bom_program_still_has_bom() {
    let b = std::fs::read(root().join("tests/run/96_utf8_bom.dg")).unwrap();
    assert!(b.starts_with(&[0xEF, 0xBB, 0xBF]));
}

#[test]
fn web_todo_sample_passes_its_own_tests() {
    if let Some(why) = skip_reason("web_todo", std::env::var_os("CI").is_some()) {
        println!("SKIP web_todo_sample_passes_its_own_tests: {why}");
        return;
    }
    let o = Command::new(env!("CARGO_BIN_EXE_dg"))
        .arg("test")
        .current_dir(root().join("examples/web_todo"))
        .output()
        .unwrap();
    let out = String::from_utf8_lossy(&o.stdout);
    assert!(
        o.status.success() && out.contains("6 đạt, 0 lỗi"),
        "{out}\n{}",
        String::from_utf8_lossy(&o.stderr)
    );
}

#[test]
fn game_server_sample_passes_its_own_tests() {
    let dir = root().join("examples/game_server");
    let dg = |args: &[&str]| {
        let o = Command::new(env!("CARGO_BIN_EXE_dg"))
            .args(args)
            .current_dir(&dir)
            .output()
            .unwrap();
        assert!(o.status.success(), "{}", String::from_utf8_lossy(&o.stderr));
        String::from_utf8_lossy(&o.stdout).to_string()
    };
    let out = dg(&["test"]);
    assert!(out.contains("6 đạt, 0 lỗi"), "{out}");
    dg(&["check", "bots.dg"]);
}
