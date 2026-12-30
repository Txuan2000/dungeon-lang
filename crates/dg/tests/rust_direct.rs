use std::path::{Path, PathBuf};
use std::process::{Command, Output};
use std::sync::OnceLock;

fn fixture() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/rust_direct")
}

fn copy(from: &Path, to: &Path) {
    std::fs::create_dir_all(to).unwrap();
    for e in std::fs::read_dir(from).unwrap().flatten() {
        let to = to.join(e.file_name());
        match e.path().is_dir() {
            true => copy(&e.path(), &to),
            false => drop(std::fs::copy(e.path(), to).unwrap()),
        }
    }
}

fn project(name: &str) -> PathBuf {
    let d = Path::new(env!("CARGO_TARGET_TMPDIR")).join(format!("rust_direct_{name}"));
    let _ = std::fs::remove_dir_all(&d);
    copy(&fixture(), &d);
    d
}

fn dg(dir: &Path, args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_dg"))
        .args(args)
        .current_dir(dir)
        .output()
        .unwrap()
}

fn text(b: &[u8]) -> String {
    String::from_utf8_lossy(b).replace("\r\n", "\n")
}

fn shared() -> Option<&'static Path> {
    static MADE: OnceLock<Option<PathBuf>> = OnceLock::new();
    let made = MADE.get_or_init(|| {
        let d = project("shared");
        let err = text(&dg(&d, &["check"]).stderr);
        if err.contains("rustup target add") && std::env::var("DG_TEST_RUST").is_err() {
            eprintln!("SKIPPED rust_direct: {err}");
            return None;
        }
        assert!(d.join("rust.lock").is_file(), "{err}");
        Some(d)
    });
    made.as_deref()
}

fn says(name: &str, body: &str) -> Option<String> {
    let dir = shared()?;
    let file = format!("src/{name}.dg");
    let head = "import rust \"kit\"\nimport std.task\nimport std.thread\n\n";
    std::fs::write(dir.join(&file), format!("{head}{body}")).unwrap();
    let out = format!("build/{name}.exe");
    let o = dg(dir, &["build", &file, "-o", &out]);
    if !o.status.success() {
        return Some(text(&o.stderr));
    }
    let o = Command::new(dir.join(out)).output().unwrap();
    Some(format!(
        "exit {:?}\n{}{}",
        o.status.code(),
        text(&o.stdout),
        text(&o.stderr)
    ))
}

#[test]
fn every_kind_of_value_crosses_on_every_backend() {
    if shared().is_none() {
        return;
    }
    let d = project("all");
    let want = text(&std::fs::read(fixture().join("expected.out")).unwrap());
    let backends = [
        &["--alloc-check"][..],
        &["--release"],
        &["--backend", "c"],
        &["--release", "--backend", "c"],
    ];
    for backend in backends {
        let o = dg(&d, &[&["run"], backend].concat());
        let err = text(&o.stderr);
        assert_eq!(text(&o.stdout), want, "{backend:?}: {err}");
        assert_eq!(o.status.code(), Some(0), "{backend:?}: {err}");
    }
}

#[test]
fn a_dead_or_foreign_object_stops_the_program() {
    let cases = [
        (
            "closed",
            "fn main():\n    let p = kit.Point.new(1.0, 2.0)\n    p.close()\n    print(p.x())\n",
            "đã đóng",
        ),
        (
            "moved",
            "fn main():\n    let p = kit.Point.new(1.0, 2.0)\n    print(p.into_sum())\n    print(p.into_sum())\n",
            "đã được chuyển đi",
        ),
        (
            "mixed",
            "fn main():\n    let p = kit.Point(dgrs_id=kit.Counted.new(1).dgrs_id)\n    print(p.x())\n",
            "khác kiểu",
        ),
        (
            "elsewhere",
            "fn main():\n    let p = kit.Point.new(1.0, 2.0)\n    print(thread.scope(fn(s): s.spawn(fn(): p.x()).join()))\n",
            "thuộc thread khác",
        ),
        (
            "twice",
            "fn main():\n    let p = kit.Point.new(1.0, 2.0)\n    p.add(p)\n",
            "trong cùng lời gọi",
        ),
        (
            "panics",
            "fn main():\n    print(kit.explode(\"hỏng rồi\"))\n",
            "mã Rust panic: hỏng rồi",
        ),
        (
            "negative",
            "fn main():\n    print(kit.sizes([-1]))\n",
            "Rust cần số không âm, nhận -1",
        ),
        (
            "too_few",
            "fn main():\n    print(kit.four([1]))\n",
            "sai độ dài",
        ),
    ];
    for (name, body, want) in cases {
        let Some(said) = says(name, body) else { return };
        assert!(said.starts_with("exit Some(101)"), "{name}: {said}");
        assert!(said.contains(want), "{name}: {said}");
    }
}

#[test]
fn a_caught_rust_panic_leaves_the_crate_usable() {
    let body = "async fn bad() -> int:\n    return kit.explode(\"x\")\n\nasync fn main():\n    for i in range(3):\n        match await task.catch_panic(fn(): bad()):\n            Ok(n) => print(n)\n            Err(e) => print(\"bắt được\")\n    print(kit.shout(\"a\"), kit.glue([\"b\"], [], []))\n";
    let Some(said) = says("caught", body) else {
        return;
    };
    let want = "exit Some(0)\nbắt được\nbắt được\nbắt được\nA b||\n";
    assert!(said.starts_with(want), "{said}");
}

#[test]
fn what_cannot_be_called_says_why() {
    let body = "fn main():\n    print(kit.raw(1), kit.later(), kit.call(1), kit.large(1), kit.kit, kit.nope())\n    print(kit.Counted.made(1), kit.Line(text=\"a\", at=1).len_with(2))\n";
    let Some(said) = says("reasons", body) else {
        return;
    };
    for want in [
        "`raw` của crate Rust \"kit\" không dùng được từ Dungeon: hàm `unsafe`",
        "`later` của crate Rust \"kit\" không dùng được từ Dungeon: hàm `async`",
        "`call` của crate Rust \"kit\" không dùng được từ Dungeon: nhận một closure",
        "`large` của crate Rust \"kit\" không dùng được từ Dungeon: kiểu `u128`",
        "`kit` của crate Rust \"kit\" không dùng được từ Dungeon: macro",
        "crate Rust \"kit\" không có `nope`",
        "`Counted.made` của crate Rust \"kit\"",
        "`Line.len_with` của crate Rust \"kit\"",
    ] {
        assert!(said.contains(want), "{want}\n{said}");
    }
}

#[test]
fn a_crate_is_code_that_deny_unsafe_refuses() {
    let Some(dir) = shared() else { return };
    let o = dg(dir, &["check", "--deny-unsafe"]);
    assert!(!o.status.success());
    assert!(text(&o.stderr).contains("src/main.dg:1:1"));
}

#[test]
fn the_locked_versions_and_the_grant_are_required() {
    let d = project("grants");
    let toml = std::fs::read_to_string(d.join("dg.toml")).unwrap();
    let without = |line: &str| {
        std::fs::write(d.join("dg.toml"), toml.replacen(line, "", 1)).unwrap();
        text(&dg(&d, &["check"]).stderr)
    };
    let err = without("run = [\"cargo\"]\n");
    assert!(err.contains("toàn quyền của bạn"), "{err}");
    let err = without("[permissions.kit]\nrun = [\"cargo\"]\n");
    assert!(err.contains("[permissions.kit]"), "{err}");
    assert!(!d.join("rust.lock").exists());
}

#[test]
fn a_missing_rust_target_says_how_to_add_it() {
    let installed = Command::new("rustup")
        .args(["target", "list", "--installed"])
        .output();
    let installed = installed.map(|o| text(&o.stdout)).unwrap_or_default();
    if installed.is_empty() {
        eprintln!("SKIPPED: rustup is not installed");
        return;
    }
    let all = [
        ("windows-arm64", "aarch64-pc-windows-gnullvm"),
        ("linux-arm64", "aarch64-unknown-linux-musl"),
        ("wasm32", "wasm32-wasip1"),
    ];
    let missing = |t: &&(&str, &str)| !installed.lines().any(|l| l == t.1);
    let Some((target, triple)) = all.iter().find(missing) else {
        return;
    };
    let d = project("no_target");
    let err = text(&dg(&d, &["check", "--target", target]).stderr);
    let want = format!("cách sửa: `rustup target add {triple}`");
    assert!(err.contains(&want), "{err}");
    assert!(!err.contains('\u{1b}'), "{err:?}");
}
