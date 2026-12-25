use std::path::Path;
use std::process::Command;

fn dg(dir: &Path, args: &[&str]) -> String {
    let o = Command::new(env!("CARGO_BIN_EXE_dg"))
        .args(args)
        .current_dir(dir)
        .output()
        .unwrap();
    format!(
        "{}{}",
        String::from_utf8_lossy(&o.stdout),
        String::from_utf8_lossy(&o.stderr)
    )
}

#[test]
fn dg_is_the_default_and_old_dng_files_still_load() {
    let root = Path::new(env!("CARGO_TARGET_TMPDIR")).join("source_ext");
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(&root).unwrap();
    dg(&root, &["new", "app"]);
    let app = root.join("app");
    assert!(app.join("src/main.dg").is_file());
    assert!(!app.join("src/main.dng").exists());

    std::fs::remove_file(app.join("src/main.dg")).unwrap();
    let main = "import old\nimport both\n\nfn main():\n    print(old.name(), both.name())\n\n@test\nfn t():\n    assert_eq(old.name(), \"old\")\n";
    std::fs::write(app.join("src/main.dng"), main).unwrap();
    let name = |n: &str| format!("fn name() -> str:\n    return \"{n}\"\n");
    std::fs::write(app.join("src/old.dng"), name("old")).unwrap();
    std::fs::write(app.join("src/both.dng"), name("cũ")).unwrap();
    std::fs::write(app.join("src/both.dg"), name("mới")).unwrap();
    assert_eq!(dg(&app, &["check"]), "");
    assert!(dg(&app, &["test", "src/main.dng"]).contains("1 đạt, 0 lỗi"));
    assert_eq!(dg(&app, &["fmt", "--check"]), "");

    std::fs::remove_file(app.join("src/old.dng")).unwrap();
    assert!(dg(&app, &["check"]).contains("old.dg`"));

    std::fs::rename(app.join("dg.toml"), app.join("dng.toml")).unwrap();
    assert!(dg(&app, &["check"]).contains("đổi dng.toml thành dg.toml"));
}
