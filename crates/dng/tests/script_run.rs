//! `build.run` (S11) end to end: a build script may start only the commands listed in
//! `[permissions.<x>] run`. Needs zig for the cases that compile a script. The command is `dng`
//! itself (found through a granted PATH), so no external program is assumed.
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

fn text(b: &[u8]) -> String {
    String::from_utf8_lossy(b).replace('\r', "")
}

/// Writes a project whose build script is `script` and runs `dng build` in it with `dng` on PATH.
fn build(name: &str, perms: &str, script: &str) -> Output {
    let dir: PathBuf = Path::new(env!("CARGO_TARGET_TMPDIR")).join(format!("script-run-{name}"));
    let files = [
        (
            "dng.toml",
            format!(
                "[package]\nname = \"r\"\nversion = \"0.1.0\"\n\n[build]\nscript = \"build.dng\"\n\n[permissions.build]\n{perms}\n"
            ),
        ),
        ("build.dng", script.to_string()),
        ("src/main.dng", "fn main():\n    print(1)\n".to_string()),
    ];
    for (p, body) in files {
        let p = dir.join(p);
        fs::create_dir_all(p.parent().unwrap()).unwrap();
        fs::write(p, body).unwrap();
    }
    let bin = Path::new(env!("CARGO_BIN_EXE_dng"));
    let sep = if cfg!(windows) { ";" } else { ":" };
    let path = format!(
        "{}{sep}{}",
        bin.parent().unwrap().display(),
        std::env::var("PATH").unwrap_or_default()
    );
    Command::new(bin)
        .arg("build")
        .env("PATH", path)
        .current_dir(&dir)
        .output()
        .unwrap()
}

#[test]
fn run_listed_command_returns_exit_code() {
    let script = "import std.build\n\nfn main():\n    let ok = build.run(\"dng\", [\"--version\"])\n    let bad = build.run(\"dng\", [\"no-such-subcommand\"])\n    print(f\"codes {ok} {bad != 0}\")\n";
    let out = build("ok", "run = [\"dng\"]\nenv = [\"PATH\"]", script);
    let se = text(&out.stderr);
    assert!(out.status.success(), "{se}");
    assert!(se.contains("codes 0 true"), "{se}");
    // the child's stdout is passed through to stderr like the script's prints
    assert!(se.contains("dng "), "{se}");
}

#[test]
fn run_unlisted_command_is_denied() {
    let script = "import std.build\n\nfn main():\n    build.run(\"git\", [\"--version\"])\n";
    for (name, perms) in [
        ("deny-none", "env = [\"PATH\"]"),
        ("deny-other", "run = [\"dng\"]\nenv = [\"PATH\"]"),
    ] {
        let out = build(name, perms, script);
        let se = text(&out.stderr);
        assert!(!out.status.success(), "{name}: {se}");
        assert!(se.contains("quyền bị từ chối: chạy `git`"), "{name}: {se}");
    }
    // a path never matches a bare-name grant
    let path_script = "import std.build\n\nfn main():\n    build.run(\"./dng\", [\"--version\"])\n";
    let out = build(
        "deny-path",
        "run = [\"dng\"]\nenv = [\"PATH\"]",
        path_script,
    );
    assert!(text(&out.stderr).contains("quyền bị từ chối: chạy `./dng`"));
}

#[test]
fn run_key_validation_error_is_clear() {
    let script = "import std.build\n\nfn main():\n    print(1)\n";
    let out = build("badkey", "run = [\"/usr/bin/git\"]", script);
    let se = text(&out.stderr);
    assert!(!out.status.success());
    assert!(
        se.contains("`run`") && se.contains("không hợp lệ") && se.contains("/usr/bin/git"),
        "{se}"
    );
}
