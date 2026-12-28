//! CLI-level checks that need no zig: `--target js` and `emit-c --release`.
use std::process::Command;

fn dg(args: &[&str]) -> std::process::Output {
    let root = concat!(env!("CARGO_MANIFEST_DIR"), "/../..");
    Command::new(env!("CARGO_BIN_EXE_dg"))
        .args(args)
        .current_dir(root)
        .output()
        .unwrap()
}

#[test]
fn targets_lists_js() {
    assert!(String::from_utf8_lossy(&dg(&["targets"]).stdout).contains("\njs "));
}

#[test]
fn the_binary_carries_the_version_that_self_update_looks_for() {
    let version = env!("CARGO_PKG_VERSION");
    let shown = dg(&["--version"]).stdout;
    assert!(String::from_utf8_lossy(&shown).starts_with(&format!("dg {version} (zig ")));
    let mark = format!("dg-release={version};");
    let bytes = std::fs::read(env!("CARGO_BIN_EXE_dg")).unwrap();
    assert!(bytes.windows(mark.len()).any(|w| w == mark.as_bytes()));
}

#[test]
fn run_target_js() {
    if Command::new("node").arg("--version").output().is_err() {
        return;
    }
    let out = dg(&["run", "--target", "js", "tests/run/13_question_operator.dg"]);
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert_eq!(String::from_utf8_lossy(&out.stdout).trim(), "import std.fs");
}

#[test]
fn emit_c_release_is_optimized() {
    let f = "tests/run/33_dungeon_sim.dg";
    let (d, r) = (dg(&["emit-c", f]), dg(&["emit-c", f, "--release"]));
    assert!(d.status.success() && r.status.success());
    assert_ne!(d.stdout, r.stdout);
}

#[test]
fn emit_c_closed_pipe_exits_cleanly() {
    use std::process::{Command, Stdio};
    let mut c = Command::new(env!("CARGO_BIN_EXE_dg"))
        .args(["emit-c", "tests/run/33_dungeon_sim.dg"])
        .current_dir(concat!(env!("CARGO_MANIFEST_DIR"), "/../.."))
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    drop(c.stdout.take()); // reader goes away at once, like `| head -0`
    let out = c.wait_with_output().unwrap();
    assert!(!String::from_utf8_lossy(&out.stderr).contains("panicked"));
    assert_ne!(out.status.code(), Some(101));
}

fn json_of(args: &[&str]) -> (i32, serde_json::Value) {
    let out = dg(args);
    let text = String::from_utf8_lossy(&out.stdout);
    let value = serde_json::from_str(&text).unwrap_or_else(|e| panic!("{e}: {text}"));
    (out.status.code().unwrap(), value)
}

#[test]
fn check_prints_diagnostics_as_json() {
    let (code, bad) = json_of(&["check", "--json", "tests/fail/01_use_after_move.dg"]);
    assert_eq!(
        (code, &bad["schema"], &bad["ok"]),
        (1, &1.into(), &false.into())
    );
    let first = &bad["diagnostics"][0];
    assert_eq!(first["severity"], "error");
    assert_eq!(first["file"], "tests/fail/01_use_after_move.dg");
    let (line, start) = (&first["line"], &first["range"]["start"]);
    assert_eq!(line.as_u64().unwrap(), start["line"].as_u64().unwrap() + 1);
    let column = first["column"].as_u64().unwrap();
    assert_eq!(column, start["character"].as_u64().unwrap() + 1);
    for part in [first, &first["notes"][0]] {
        assert!(!part["message"].as_str().unwrap().is_empty());
    }

    let (code, good) = json_of(&["check", "tests/run/c21_html.dg", "--json"]);
    let clean = serde_json::json!({ "schema": 1, "ok": true, "diagnostics": [] });
    assert_eq!((code, good), (0, clean));
    assert!(!dg(&["build", "--json", "tests/run/c21_html.dg"])
        .status
        .success());
}

#[test]
fn symbols_are_lsp_document_symbols() {
    let (code, out) = json_of(&["symbols", "crates/dg-front/std/html.dg", "--json"]);
    assert_eq!((code, &out["schema"]), (0, &1.into()));
    let symbols: Vec<lsp_types::DocumentSymbol> =
        serde_json::from_value(out["symbols"].clone()).unwrap();
    let html = &symbols[0];
    assert_eq!(
        (html.name.as_str(), html.kind),
        ("Html", lsp_types::SymbolKind::STRUCT)
    );
    assert_eq!(html.children.as_ref().unwrap()[0].name, "markup");
    assert!(symbols.iter().any(|s| s.name == "safe_url"));
}

#[test]
fn every_command_explains_itself() {
    let usage = String::from_utf8(dg(&["--help"]).stdout).unwrap();
    let commands: Vec<&str> = usage
        .lines()
        .filter_map(|l| l.strip_prefix("  dg ")?.split_whitespace().next())
        .filter(|c| !c.starts_with('-'))
        .collect();
    assert!(commands.contains(&"new") && commands.contains(&"add"));
    for cmd in commands {
        for flag in ["--help", "-h"] {
            let out = dg(&[cmd, flag]);
            let text = String::from_utf8_lossy(&out.stdout);
            assert!(out.status.success(), "dg {cmd} {flag}");
            assert!(text.contains(&format!("  dg {cmd}")), "dg {cmd} {flag}");
        }
    }
    let add = String::from_utf8(dg(&["add", "--help"]).stdout).unwrap();
    for form in ["@chủ/tên", "--path", "--git"] {
        assert!(add.contains(form), "{form}");
    }
    assert_eq!(dg(&["no-such-command", "--help"]).status.code(), Some(2));
}

#[test]
fn new_does_not_take_a_flag_for_a_name() {
    let dir = std::env::temp_dir().join(format!("dg-new-flag-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    for flag in ["--help", "--force"] {
        Command::new(env!("CARGO_BIN_EXE_dg"))
            .args(["new", flag])
            .current_dir(&dir)
            .output()
            .unwrap();
        assert!(!dir.join(flag).exists(), "{flag}");
    }
    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn thread_error_names_the_target() {
    let file = std::env::temp_dir().join(format!("dg-thread-{}.dg", std::process::id()));
    std::fs::write(&file, "import std.thread\n\nfn main():\n    print(1)\n").unwrap();
    for target in ["js", "wasm32"] {
        let out = dg(&["check", file.to_str().unwrap(), "--target", target]);
        let text = String::from_utf8_lossy(&out.stderr);
        assert!(
            text.contains(&format!("`std.thread` không có trên {target}")),
            "{text}"
        );
    }
    std::fs::remove_file(&file).unwrap();
}
