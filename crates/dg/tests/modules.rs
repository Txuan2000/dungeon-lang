//! User modules (`import util` -> `util.dg`): a two-module single-file program, a project
//! (`src/`), import cycles and missing files. Running needs zig (skipped when not installed).
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

fn zig_installed() -> bool {
    #[allow(deprecated)]
    let Some(home) = std::env::home_dir() else {
        return false;
    };
    std::fs::read_dir(home.join(".dg").join("toolchain"))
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

fn dg(dir: &Path, args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_dg"))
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
            ("main.dg", MAIN),
            ("util.dg", UTIL),
            ("game/world.dg", WORLD),
        ],
    );
    let o = dg(&d, &["run", "main.dg"]);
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
                "dg.toml",
                "[package]\nname = \"modproj\"\nversion = \"0.1.0\"\n",
            ),
            ("src/main.dg", MAIN),
            ("src/util.dg", UTIL),
            ("src/game/world.dg", WORLD),
        ],
    );
    let o = dg(&d, &["run"]);
    assert!(o.status.success(), "{}", String::from_utf8_lossy(&o.stderr));
    assert_eq!(stdout(&o), "9\n18\nblue\n");
}

#[test]
fn import_cycle_is_an_error() {
    let d = project(
        "cycle",
        &[
            ("main.dg", "import a\n\nfn main():\n    a.f()\n"),
            ("a.dg", "import b\n\nfn f():\n    b.g()\n"),
            ("b.dg", "import a\n\nfn g():\n    a.f()\n"),
        ],
    );
    let o = dg(&d, &["check", "main.dg"]);
    assert!(!o.status.success());
    assert!(String::from_utf8_lossy(&o.stderr).contains("vòng lặp import: a -> b -> a"));
}

#[test]
fn missing_module_is_an_error_on_the_import() {
    let d = project(
        "missing",
        &[("main.dg", "import nope\n\nfn main():\n    nope.f()\n")],
    );
    let o = dg(&d, &["check", "main.dg"]);
    assert!(!o.status.success());
    let err = String::from_utf8_lossy(&o.stderr);
    assert!(err.contains("không nạp được module `nope`"), "{err}");
    assert!(err.contains("main.dg:1:1"), "{err}");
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
                "sub/main.dg",
                "import util\n\nfn main():\n    print(util.f(0))\n",
            ),
            ("sub/util.dg", "fn f(n: int) -> int:\n    return 10 / n\n"),
        ],
    );
    for (flags, name) in [
        (&["--release"][..], "rel"),
        (&["--backend", "clif"][..], "dbg"),
    ] {
        let build = |cwd: &Path, file: &str, out: &str| {
            let mut args = vec!["build", "--target", "linux-x64", file, "-o", out];
            args.extend_from_slice(flags);
            let o = dg(cwd, &args);
            assert!(o.status.success(), "{}", String::from_utf8_lossy(&o.stderr));
            std::fs::read(cwd.join(out)).unwrap()
        };
        let a = build(&d, "sub/main.dg", &format!("a_{name}"));
        let b = build(&d.join("sub"), "main.dg", &format!("b_{name}"));
        let c = build(
            &d,
            &d.join("sub/main.dg").to_string_lossy(),
            &format!("c_{name}"),
        );
        assert!(a == b && a == c, "{name}: outputs differ");
        let has =
            |hay: &[u8], needle: &str| hay.windows(needle.len()).any(|w| w == needle.as_bytes());
        assert!(has(&a, "util.dg:2:"), "{name}");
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
            ("dg.toml", "[package]\nname = \"pp\"\nversion = \"0.1.0\"\n"),
            (
                "src/main.dg",
                "import util.parse\n\nfn main():\n    print(parse.f(0))\n",
            ),
            (
                "src/util/parse.dg",
                "fn f(n: int) -> int:\n    return 10 / n\n",
            ),
        ],
    );
    let o = dg(&d, &["run"]);
    let err = String::from_utf8_lossy(&o.stderr).replace("\r\n", "\n");
    assert!(err.contains("\n  tại src/util/parse.dg:2:12\n"), "{err}");
}

const SHAPE: &str = "trait Shape:
    fn area(self) -> int
    fn twice(self) -> int:
        return self.area() * 2

trait Scale[T]:
    fn scale(self, k: T) -> int
";
const BOX: &str = "struct Box[T]:
    v: T

struct Square:
    side: int
";
const TRAITS: &str = "import shape
import shapes

struct Point:
    x: int

impl shape.Shape for Point:
    fn area(self) -> int:
        return self.x

impl shape.Shape for shapes.Square:
    fn area(self) -> int:
        return self.side * self.side

impl shape.Shape for shapes.Box[T]:
    fn area(self) -> int:
        return 7

impl shape.Scale[int] for shapes.Square:
    fn scale(self, k: int) -> int:
        return self.side * k

impl shape.Shape for Option[T]:
    fn area(self) -> int:
        return 1

fn total[T: shape.Shape + shape.Scale[int]](x: T) -> int:
    return x.twice() + x.scale(10)

fn main():
    let s = shapes.Square(side=3)
    print(Point(x=4).twice(), s.area(), total(s))
    print(shapes.Box(v=\"a\").twice(), Some(1).twice())
";

#[test]
fn traits_and_types_from_other_modules() {
    let files = [("main.dg", TRAITS), ("shape.dg", SHAPE), ("shapes.dg", BOX)];
    let d = project("traits", &files);
    if zig_installed() {
        for args in [&["run", "main.dg"][..], &["run", "main.dg", "--release"]] {
            let o = dg(&d, args);
            assert!(o.status.success(), "{}", String::from_utf8_lossy(&o.stderr));
            assert_eq!(stdout(&o), "8 9 48\n14 2\n");
        }
    }
    let refused = |name: &str, extra: &str, want: &str| {
        let main = TRAITS.replace("fn main()", &format!("{extra}\nfn main()"));
        let d = project(
            name,
            &[("main.dg", &main), ("shape.dg", SHAPE), ("shapes.dg", BOX)],
        );
        let o = dg(&d, &["check", "main.dg"]);
        let text = String::from_utf8_lossy(&o.stderr).to_string();
        assert!(!o.status.success() && text.contains(want), "{text}");
    };
    refused(
        "own_method",
        "impl shapes.Square:\n    fn f(self) -> int:\n        return 1\n",
        "không thêm method riêng",
    );
    refused(
        "twice",
        "impl shape.Shape for shapes.Square:\n    fn area(self) -> int:\n        return 1\n",
        "đã được impl",
    );
}
