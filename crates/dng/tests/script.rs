//! S11 build scripts + `[host-deps]` end to end. Builds need zig (installed on first use, like
//! the other toolchain tests); the error-path tests stop before any compile.
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

fn dng(dir: &Path, args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_dng"))
        .args(args)
        .current_dir(dir)
        .output()
        .unwrap()
}

fn text(b: &[u8]) -> String {
    String::from_utf8_lossy(b).replace('\r', "")
}

fn project(name: &str, files: &[(&str, &str)]) -> PathBuf {
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join(format!("script-{name}"));
    let _ = fs::remove_dir_all(&dir);
    for (path, body) in files {
        let p = dir.join(path);
        fs::create_dir_all(p.parent().unwrap()).unwrap();
        fs::write(p, body).unwrap();
    }
    dir
}

const MAIN: &str = r#"import c "answer.h" as a

@safe
fn answer() -> int:
    unsafe:
        return a.answer().to_int()

fn main():
    print(answer())
"#;

const USER_C: &str = "#include \"answer.h\"\nint answer(void) { return answer_value; }\n";

fn manifest(perms: &str) -> String {
    format!(
        "[package]\nname = \"gen_demo\"\nversion = \"0.1.0\"\n\n[c-deps.gen]\npath = \"csrc\"\n\
         include = [\"gen\"]\nsources = [\"user.c\", \"gen/answer.c\"]\nscript = \"gen.dng\"\n\n\
         [permissions.gen]\n{perms}\n"
    )
}

fn scripted(name: &str, perms: &str, script: &str) -> PathBuf {
    project(
        name,
        &[
            ("dng.toml", &manifest(perms)),
            ("src/main.dng", MAIN),
            ("csrc/user.c", USER_C),
            ("csrc/in/value.txt", "42\n"),
            ("csrc/gen.dng", script),
            ("secret.txt", "top secret"),
        ],
    )
}

const GOOD: &str = r##"import build

fn main():
    let value = build.read_text("in/value.txt").trim()
    let os = build.env("TARGET_OS")
    let names = build.list_dir("in")
    build.write_text("gen/answer.h", f"extern const int answer_value;\nint answer(void);\n#define ANSWER_OS \"{os}\"\n")
    build.write_text("gen/answer.c", f"#include \"answer.h\"\nconst int answer_value = {value};\n")
    print(f"files: {names.len()} args: {build.args().len()}")
"##;

#[test]
fn script_generates_header_and_source() {
    let dir = scripted(
        "good",
        "read = [\"in\"]\nwrite = [\"gen\"]\nenv = [\"TARGET_OS\"]",
        GOOD,
    );
    let out = dng(&dir, &["run"]);
    let (so, se) = (text(&out.stdout), text(&out.stderr));
    assert!(out.status.success(), "{so}{se}");
    assert_eq!(so.trim(), "42", "{se}");
    assert!(se.contains("files: 1 args: 1"), "{se}");
    let header = fs::read_to_string(dir.join("csrc/gen/answer.h")).unwrap();
    assert!(header.contains("#define ANSWER_OS \""), "{header}");
}

fn denied(name: &str, script: &str, what: &str) {
    let dir = scripted(
        name,
        "read = [\"in\"]\nwrite = [\"gen\"]\nenv = [\"TARGET_OS\"]",
        script,
    );
    let out = dng(&dir, &["build"]);
    let se = text(&out.stderr);
    assert!(!out.status.success(), "{name}: should fail\n{se}");
    assert!(se.contains("quyền bị từ chối"), "{name}: {se}");
    assert!(se.contains(what), "{name}: {se}");
}

#[test]
fn script_denied_operations() {
    let w = |call: &str| format!("import build\n\nfn main():\n    {call}\n");
    denied(
        "deny-write",
        &w("build.write_text(\"in/value.txt\", \"1\")"),
        "ghi",
    );
    denied(
        "deny-read-escape",
        &w("print(build.read_text(\"../../secret.txt\"))"),
        "thoát khỏi",
    );
    denied(
        "deny-read-abs",
        &w("print(build.read_text(\"/etc/passwd\"))"),
        "tương đối",
    );
    denied(
        "deny-env",
        &w("print(build.env(\"HOME\"))"),
        "biến môi trường",
    );
    denied("deny-list", &w("print(build.list_dir(\".\"))"), "liệt kê");
    assert_eq!(
        fs::read_to_string(
            Path::new(env!("CARGO_TARGET_TMPDIR")).join("script-deny-write/csrc/in/value.txt")
        )
        .unwrap(),
        "42\n"
    );
}

#[test]
fn script_needs_permissions_and_restricted_source() {
    // S11: no [permissions.gen] -> rejected before anything runs.
    let dir = scripted("noperm", "", GOOD);
    let m = fs::read_to_string(dir.join("dng.toml")).unwrap();
    fs::write(
        dir.join("dng.toml"),
        m.replace("[permissions.gen]", "[permissions.other]"),
    )
    .unwrap();
    let out = dng(&dir, &["check"]);
    let se = text(&out.stderr);
    assert!(!out.status.success());
    assert!(se.contains("thiếu [permissions.gen]"), "{se}");

    for (i, bad) in [
        "import std.fs\n\nfn main():\n    pass\n",
        "import c \"stdio.h\"\n\nfn main():\n    pass\n",
        "import build\n\nfn main():\n    unsafe:\n        pass\n",
    ]
    .iter()
    .enumerate()
    {
        let dir = scripted(&format!("restricted{i}"), "read = [\"in\"]", bad);
        let out = dng(&dir, &["check"]);
        let se = text(&out.stderr);
        assert!(!out.status.success());
        assert!(se.contains("hạn chế"), "{bad}: {se}");
    }
}

#[test]
fn script_refuses_symlink_in_granted_dir() {
    let dir = scripted(
        "symlink",
        "read = [\"in\"]\nwrite = [\"gen\"]\nenv = [\"TARGET_OS\"]",
        GOOD,
    );
    let link = dir.join("csrc/in/link");
    #[cfg(unix)]
    std::os::unix::fs::symlink(dir.join("secret.txt"), &link).unwrap();
    #[cfg(windows)]
    if std::os::windows::fs::symlink_file(dir.join("secret.txt"), &link).is_err() {
        return; // no symlink privilege on this machine
    }
    let out = dng(&dir, &["check"]);
    assert!(!out.status.success());
    assert!(
        text(&out.stderr).contains("symlink"),
        "{}",
        text(&out.stderr)
    );
}

fn host_project(name: &str, host_deps: &str) -> PathBuf {
    project(
        name,
        &[
            (
                "dng.toml",
                &format!(
                    "[package]\nname = \"hd\"\nversion = \"0.1.0\"\n\n[c-deps.fake]\npath = \"csrc\"\n\
                     sources = [\"fake.c\"]\n\n[host-deps]\n{host_deps}\n"
                ),
            ),
            (
                "src/main.dng",
                "import c \"fake_host.h\" as f\n\n@safe\nfn v() -> int:\n    unsafe:\n        return f.fake_answer().to_int()\n\nfn main():\n    print(v())\n",
            ),
            ("csrc/fake.c", "int fake_answer(void) { return 7; }\n"),
            ("hostinc/fake_host.h", "int fake_answer(void);\n"),
        ],
    )
}

#[test]
fn host_deps_error_paths_and_fake_include() {
    let dir = host_project("hd", "");
    let abs = fs::canonicalize(dir.join("hostinc")).unwrap();
    let abs = abs
        .display()
        .to_string()
        .trim_start_matches(r"\\?\")
        .replace('\\', "/");
    let m = fs::read_to_string(dir.join("dng.toml")).unwrap();
    let with = |hd: &str| m.replace("[host-deps]\n", &format!("[host-deps]\n{hd}\n"));

    // not cross-compilable: another target is refused with a clear error
    fs::write(
        dir.join("dng.toml"),
        with(&format!("include = [\"{abs}\"]")),
    )
    .unwrap();
    let out = dng(&dir, &["build", "--target", "wasm32"]);
    let se = text(&out.stderr);
    assert!(!out.status.success());
    assert!(se.contains("không còn cross-compile được"), "{se}");

    // invalid values
    for bad in [
        "include = [\"relative/dir\"]",
        "system = [\"nonsense\"]",
        "libs = [\"-lx\"]",
        "other = []",
    ] {
        fs::write(dir.join("dng.toml"), with(bad)).unwrap();
        let out = dng(&dir, &["check"]);
        assert!(!out.status.success(), "{bad}");
        assert!(text(&out.stderr).contains("host-deps"), "{bad}");
    }

    // host target: warns once, the host header dir is used for `import c`
    fs::write(
        dir.join("dng.toml"),
        with(&format!("include = [\"{abs}\"]")),
    )
    .unwrap();
    let out = dng(&dir, &["run"]);
    let (so, se) = (text(&out.stdout), text(&out.stderr));
    assert!(out.status.success(), "{so}{se}");
    assert_eq!(so.trim(), "7");
    assert_eq!(
        se.matches("project dùng [host-deps]: không còn cross-compile được")
            .count(),
        1,
        "{se}"
    );
}
