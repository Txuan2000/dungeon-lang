//! User modules (`import util` -> `util.dng`): a two-module single-file program, a project
//! (`src/`), import cycles and missing files. Running needs zig (skipped when not installed).
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

fn zig_installed() -> bool {
    #[allow(deprecated)]
    let Some(home) = std::env::home_dir() else {
        return false;
    };
    std::fs::read_dir(home.join(".dng").join("toolchain"))
        .map(|d| {
            d.flatten()
                .any(|e| e.file_name().to_string_lossy().starts_with("zig-"))
        })
        .unwrap_or(false)
}

/// Fresh dir with the given (relative path, content) files.
fn project(name: &str, files: &[(&str, &str)]) -> PathBuf {
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join(format!("mod_{name}"));
    let _ = std::fs::remove_dir_all(&dir);
    for (p, c) in files {
        let f = dir.join(p);
        std::fs::create_dir_all(f.parent().unwrap()).unwrap();
        std::fs::write(f, c).unwrap();
    }
    dir
}

fn dng(dir: &Path, args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_dng"))
        .current_dir(dir)
        .args(args)
        .output()
        .unwrap()
}

fn stdout(o: &Output) -> String {
    String::from_utf8_lossy(&o.stdout).replace("\r\n", "\n")
}

const UTIL: &str = "struct Point:\n    x: int\n    y: int\n\nimpl Point:\n    fn norm1(self) -> int:\n        return self.x + self.y\n\nfn make(a: int) -> Point:\n    return Point(x=a, y=a * 2)\n";
const WORLD: &str = "import util\n\nenum Color:\n    Red\n    Blue\n\nfn area(p: util.Point) -> int:\n    return p.x * p.y\n";
const MAIN: &str = "import util\nimport game.world\n\nfn main():\n    let p = util.make(3)\n    print(p.norm1())\n    print(world.area(p))\n    let c = world.Color.Blue\n    match c:\n        world.Color.Red => print(\"red\")\n        world.Color.Blue => print(\"blue\")\n";

#[test]
fn single_file_two_modules() {
    if !zig_installed() {
        return;
    }
    let d = project(
        "single",
        &[
            ("main.dng", MAIN),
            ("util.dng", UTIL),
            ("game/world.dng", WORLD),
        ],
    );
    let o = dng(&d, &["run", "main.dng"]);
    assert!(o.status.success(), "{}", String::from_utf8_lossy(&o.stderr));
    assert_eq!(stdout(&o), "9\n18\nblue\n");
}

#[test]
fn project_mode_uses_src() {
    if !zig_installed() {
        return;
    }
    let d = project(
        "proj",
        &[
            (
                "dng.toml",
                "[package]\nname = \"modproj\"\nversion = \"0.1.0\"\n",
            ),
            ("src/main.dng", MAIN),
            ("src/util.dng", UTIL),
            ("src/game/world.dng", WORLD),
        ],
    );
    let o = dng(&d, &["run"]);
    assert!(o.status.success(), "{}", String::from_utf8_lossy(&o.stderr));
    assert_eq!(stdout(&o), "9\n18\nblue\n");
}

#[test]
fn import_cycle_is_an_error() {
    let d = project(
        "cycle",
        &[
            ("main.dng", "import a\n\nfn main():\n    a.f()\n"),
            ("a.dng", "import b\n\nfn f():\n    b.g()\n"),
            ("b.dng", "import a\n\nfn g():\n    a.f()\n"),
        ],
    );
    let o = dng(&d, &["check", "main.dng"]);
    assert!(!o.status.success());
    assert!(String::from_utf8_lossy(&o.stderr).contains("vòng lặp import: a -> b -> a"));
}

#[test]
fn missing_module_is_an_error_on_the_import() {
    let d = project(
        "missing",
        &[("main.dng", "import nope\n\nfn main():\n    nope.f()\n")],
    );
    let o = dng(&d, &["check", "main.dng"]);
    assert!(!o.status.success());
    let err = String::from_utf8_lossy(&o.stderr);
    assert!(err.contains("không nạp được module `nope`"), "{err}");
    assert!(err.contains("main.dng:1:1"), "{err}");
}

/// Panic locations embedded in generated code are normalized (relative to the main file's dir
/// or the project root), so a program built via two different paths/cwds is byte-identical.
#[test]
fn build_output_does_not_depend_on_how_the_path_is_typed() {
    if !zig_installed() {
        return;
    }
    let d = project(
        "repro",
        &[
            (
                "sub/main.dng",
                "import util\n\nfn main():\n    print(util.f(0))\n",
            ),
            ("sub/util.dng", "fn f(n: int) -> int:\n    return 10 / n\n"),
        ],
    );
    for (flags, name) in [
        (&["--release"][..], "rel"),
        (&["--backend", "clif"][..], "dbg"),
    ] {
        let build = |cwd: &Path, file: &str, out: &str| {
            let mut args = vec!["build", "--target", "linux-x64", file, "-o", out];
            args.extend_from_slice(flags);
            let o = dng(cwd, &args);
            assert!(o.status.success(), "{}", String::from_utf8_lossy(&o.stderr));
            std::fs::read(cwd.join(out)).unwrap()
        };
        let a = build(&d, "sub/main.dng", &format!("a_{name}"));
        let b = build(&d.join("sub"), "main.dng", &format!("b_{name}"));
        let c = build(
            &d,
            &d.join("sub/main.dng").to_string_lossy(),
            &format!("c_{name}"),
        );
        assert!(a == b && a == c, "{name}: outputs differ");
        let has =
            |hay: &[u8], needle: &str| hay.windows(needle.len()).any(|w| w == needle.as_bytes());
        assert!(has(&a, "util.dng:2:"), "{name}");
        assert!(!has(&a, "sub/"), "{name}: path leaked");
    }
}

#[test]
fn project_panic_location_is_project_relative() {
    if !zig_installed() {
        return;
    }
    let d = project(
        "projpanic",
        &[
            (
                "dng.toml",
                "[package]\nname = \"pp\"\nversion = \"0.1.0\"\n",
            ),
            (
                "src/main.dng",
                "import util.parse\n\nfn main():\n    print(parse.f(0))\n",
            ),
            (
                "src/util/parse.dng",
                "fn f(n: int) -> int:\n    return 10 / n\n",
            ),
        ],
    );
    let o = dng(&d, &["run"]);
    let err = String::from_utf8_lossy(&o.stderr).replace("\r\n", "\n");
    assert!(err.contains("\n  tại src/util/parse.dng:2:12\n"), "{err}");
}
