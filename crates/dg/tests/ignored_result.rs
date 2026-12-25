use std::process::Command;

#[test]
fn an_ignored_result_is_a_warning_not_an_error() {
    let dir = std::path::Path::new(env!("CARGO_TARGET_TMPDIR")).join("ignored_result");
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(
        dir.join("a.dg"),
        "import std.fs\n\nfn main():\n    fs.remove(\"x\")\n    let _ = fs.remove(\"x\")\n",
    )
    .unwrap();
    let out = Command::new(env!("CARGO_BIN_EXE_dg"))
        .args(["check", "a.dg"])
        .current_dir(&dir)
        .output()
        .unwrap();
    let text =
        String::from_utf8_lossy(&out.stderr).to_string() + &String::from_utf8_lossy(&out.stdout);
    assert!(out.status.success(), "{text}");
    assert_eq!(text.matches("bị bỏ qua").count(), 1, "{text}");
    assert!(text.contains("a.dg:4:5"), "{text}");
}
