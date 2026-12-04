//! S11 leftovers: `import std.build`, sibling script modules, url deps with scripts writing to a
//! per-project dir, script time/memory limits. Builds need zig (installed on first use).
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
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join(format!("s11-{name}"));
    let _ = fs::remove_dir_all(&dir);
    for (path, body) in files {
        let p = dir.join(path);
        fs::create_dir_all(p.parent().unwrap()).unwrap();
        fs::write(p, body).unwrap();
    }
    dir
}

const MAIN: &str = "import c \"answer.h\" as a\n\n@safe\nfn answer() -> int:\n    unsafe:\n        return a.answer().to_int()\n\nfn main():\n    print(answer())\n";
const USER_C: &str = "#include \"answer.h\"\nint answer(void) { return answer_value; }\n";
const HEADER: &str = "extern const int answer_value;\\nint answer(void);\\n";

fn manifest(perms: &str) -> String {
    format!(
        "[package]\nname = \"gen_demo\"\nversion = \"0.1.0\"\n\n[c-deps.gen]\npath = \"csrc\"\n\
         include = [\"gen\"]\nsources = [\"user.c\", \"gen/answer.c\"]\nscript = \"gen.dng\"\n\n\
         [permissions.gen]\n{perms}\n"
    )
}

fn scripted(name: &str, perms: &str, files: &[(&str, &str)]) -> PathBuf {
    let m = manifest(perms);
    let mut all = vec![
        ("dng.toml", m.as_str()),
        ("src/main.dng", MAIN),
        ("csrc/user.c", USER_C),
    ];
    all.extend_from_slice(files);
    project(name, &all)
}

const WRITE_PERMS: &str = "write = [\"gen\"]";

fn answer_c(v: &str) -> String {
    format!("#include \\\"answer.h\\\"\\nconst int answer_value = {v};\\n")
}

#[test]
fn std_build_and_sibling_modules() {
    let script = format!(
        "import std.build\nimport helper\nimport util.nums as n\n\nfn main():\n    build.write_text(\"gen/answer.h\", helper.header())\n    build.write_text(\"gen/answer.c\", f\"{}\")\n",
        answer_c("{n.value()}")
    );
    let helper = format!(
        "import std.build\nimport util.nums\n\nfn header() -> str:\n    return \"{HEADER}\"\n"
    );
    let dir = scripted(
        "sibling",
        WRITE_PERMS,
        &[
            ("csrc/gen.dng", &script),
            ("csrc/helper.dng", &helper),
            ("csrc/util/nums.dng", "fn value() -> int:\n    return 42\n"),
        ],
    );
    let out = dng(&dir, &["run"]);
    let (so, se) = (text(&out.stdout), text(&out.stderr));
    assert!(out.status.success(), "{so}{se}");
    assert_eq!(so.trim(), "42", "{se}");
}

#[test]
fn legacy_import_build_still_works() {
    let script = format!(
        "import build\n\nfn main():\n    build.write_text(\"gen/answer.h\", \"{HEADER}\")\n    build.write_text(\"gen/answer.c\", \"{}\")\n",
        answer_c("7")
    );
    let dir = scripted("legacy", WRITE_PERMS, &[("csrc/gen.dng", &script)]);
    let out = dng(&dir, &["run"]);
    assert_eq!(text(&out.stdout).trim(), "7", "{}", text(&out.stderr));
}

#[test]
fn sibling_modules_stay_restricted() {
    let main = "import std.build\nimport helper\n\nfn main():\n    pass\n";
    for (i, (helper, want)) in [
        ("import c \"stdio.h\"\n\nfn f():\n    pass\n", "hạn chế"),
        ("import std.fs\n\nfn f():\n    pass\n", "hạn chế"),
        (
            "import other\n\nfn f():\n    pass\n",
            "không đọc được module `other`",
        ),
        ("fn f():\n    unsafe:\n        pass\n", "hạn chế"),
    ]
    .into_iter()
    .enumerate()
    {
        let dir = scripted(
            &format!("sib-bad{i}"),
            WRITE_PERMS,
            &[("csrc/gen.dng", main), ("csrc/helper.dng", helper)],
        );
        let out = dng(&dir, &["check"]);
        let se = text(&out.stderr);
        assert!(!out.status.success(), "{helper}");
        assert!(se.contains(want), "{helper}: {se}");
    }
    // a sibling cannot reach above the script dir
    let dir = scripted(
        "sib-up",
        WRITE_PERMS,
        &[
            (
                "csrc/gen.dng",
                "import std.build\nimport ..x\n\nfn main():\n    pass\n",
            ),
            ("secret.dng", "fn f():\n    pass\n"),
        ],
    );
    let out = dng(&dir, &["check"]);
    assert!(!out.status.success());
    assert!(
        text(&out.stderr).contains("hạn chế"),
        "{}",
        text(&out.stderr)
    );
}

fn limited(name: &str, perms: &str, body: &str) -> Output {
    let script = format!("import std.build\n\nfn main():\n{body}");
    let dir = scripted(name, perms, &[("csrc/gen.dng", &script)]);
    dng(&dir, &["build"])
}

#[test]
fn script_time_limit_kills_with_clear_error() {
    let out = limited(
        "timeout",
        "write = [\"gen\"]\ntimeout = 1",
        "    var i = 0\n    while i >= 0:\n        i += 1\n        if i == 0:\n            print(i)\n",
    );
    let se = text(&out.stderr);
    assert!(!out.status.success(), "{se}");
    assert!(se.contains("vượt quá thời gian 1 giây"), "{se}");
    assert!(se.contains("[permissions.gen]"), "{se}");
}

#[test]
fn script_memory_limit_kills_with_clear_error() {
    let out = limited(
        "memory",
        "write = [\"gen\"]\nmemory = 64",
        "    var s = \"xxxxxxxxxx\"\n    var n = 0\n    while n < 40:\n        s = s + s\n        n += 1\n    print(s.len())\n",
    );
    let se = text(&out.stderr);
    assert!(!out.status.success(), "{se}");
    assert!(se.contains("vượt giới hạn bộ nhớ 64 MB"), "{se}");
}

#[test]
fn limits_must_be_positive_integers() {
    for bad in [
        "timeout = 0",
        "timeout = \"5\"",
        "memory = -1",
        "memory = 1.5",
    ] {
        let out = limited(
            "badlimit",
            &format!("write = [\"gen\"]\n{bad}"),
            "    pass\n",
        );
        let se = text(&out.stderr);
        assert!(!out.status.success(), "{bad}");
        assert!(se.contains("số nguyên dương"), "{bad}: {se}");
    }
    // a script under explicit limits is unaffected
    let body = format!(
        "    build.write_text(\"gen/answer.h\", \"{HEADER}\")\n    build.write_text(\"gen/answer.c\", \"{}\")\n",
        answer_c("1")
    );
    let out = limited(
        "okimit",
        "write = [\"gen\"]\ntimeout = 30\nmemory = 512",
        &body,
    );
    assert!(out.status.success(), "{}", text(&out.stderr));
}

/// A url dep whose script generates files: the shared source cache stays pristine, the output
/// goes to `<project>/build/c-deps/<dep>-<id>/`. The archive is pre-seeded in the cache under a
/// fake hash, so nothing is downloaded.
#[test]
#[allow(deprecated)]
fn url_dep_script_writes_to_project_not_shared_cache() {
    let sha = "5ec0ffee5ec0ffee5ec0ffee5ec0ffee5ec0ffee5ec0ffee5ec0ffee0000f11d";
    let cache = ["cache", "src", sha]
        .iter()
        .fold(std::env::home_dir().unwrap().join(".dng"), |p, c| p.join(c));
    let _ = fs::remove_dir_all(&cache);
    fs::create_dir_all(&cache).unwrap();
    fs::write(cache.join("user.c"), USER_C).unwrap();
    fs::write(
        cache.join("gen.dng"),
        format!(
            "import std.build\n\nfn main():\n    build.write_text(\"gen/answer.h\", \"{HEADER}\")\n    build.write_text(\"gen/answer.c\", \"{}\")\n",
            answer_c("5")
        ),
    )
    .unwrap();
    let m = format!(
        "[package]\nname = \"urlgen\"\nversion = \"0.1.0\"\n\n[c-deps.gen]\nurl = \"https://example.invalid/gen.tar.gz\"\nsha256 = \"{sha}\"\n\
         include = [\"gen\"]\nsources = [\"user.c\", \"gen/answer.c\"]\nscript = \"gen.dng\"\n\n[permissions.gen]\nwrite = [\"gen\"]\n"
    );
    let dir = project("urldep", &[("dng.toml", &m), ("src/main.dng", MAIN)]);
    let out = dng(&dir, &["run"]);
    let (so, se) = (text(&out.stdout), text(&out.stderr));
    let pristine = !cache.join("gen").exists();
    let staged: Vec<_> = fs::read_dir(dir.join("build/c-deps"))
        .map(|d| d.filter_map(|e| e.ok()).collect())
        .unwrap_or_default();
    let _ = fs::remove_dir_all(&cache);
    assert!(out.status.success(), "{so}{se}");
    assert_eq!(so.trim(), "5", "{se}");
    assert!(pristine, "the shared source cache was written to");
    assert_eq!(staged.len(), 1);
    assert!(staged[0].path().join("gen/answer.h").is_file());
}
