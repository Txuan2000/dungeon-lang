//! `[deps]` packages (path and git): nested modules, transitive deps, conflicts, S11 permissions,
//! the sealed cache, reproducible builds, S6 per-package `unsafe:` counts and `dg lsp` (offline).
//! Native steps are skipped without zig. No test touches the network: git packages come from a
//! cache pre-seeded under a private HOME (the download path has unit tests in src/pkg.rs).

mod common;

use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::io::{BufRead, BufReader, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};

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

/// Fresh dir `<temp>/pkg_<name>_<pid>`, unsealed and removed when dropped.
fn sandbox(name: &str) -> common::TmpDir {
    common::TmpDir::new(&std::env::temp_dir(), "pkg_", name)
}

fn put(root: &Path, files: &[(&str, &str)]) {
    for (p, c) in files {
        let f = root.join(p);
        std::fs::create_dir_all(f.parent().unwrap()).unwrap();
        std::fs::write(f, c).unwrap();
    }
}

fn dg_in(cwd: &Path, args: &[&str], envs: &[(&str, &Path)]) -> Output {
    let mut c = Command::new(env!("CARGO_BIN_EXE_dg"));
    c.args(args).current_dir(cwd);
    for (k, v) in envs {
        c.env(k, v);
    }
    c.output().unwrap()
}

fn dg(cwd: &Path, args: &[&str]) -> Output {
    dg_in(cwd, args, &[])
}

fn out(o: &Output) -> String {
    format!(
        "{}{}",
        String::from_utf8_lossy(&o.stdout),
        String::from_utf8_lossy(&o.stderr)
    )
    .replace("\r\n", "\n")
}

const APP_TOML: &str = "[package]\nname = \"app\"\nversion = \"0.1.0\"\n";

/// app -> util (path) -> mathx (path, transitive); util has a nested module `util.parse`.
fn tree(root: &Path, main: &str) {
    put(
        root,
        &[
            (
                "app/dg.toml",
                &format!("{APP_TOML}[deps]\nutil = {{ path = \"../util\" }}\n"),
            ),
            ("app/src/main.dg", main),
            (
                "util/dg.toml",
                "[package]\nname = \"util\"\nversion = \"1.0.0\"\n[deps]\nmathx = { path = \"../mathx\" }\n",
            ),
            (
                "util/src/lib.dg",
                "import mathx\nimport util.parse\n\nfn answer() -> int:\n    return mathx.double(parse.base())\n\nfn boom(xs: list[int]) -> int:\n    return xs[5]\n",
            ),
            (
                "util/src/parse.dg",
                "fn base() -> int:\n    return 21\n",
            ),
            ("mathx/dg.toml", "[package]\nname = \"mathx\"\n"),
            (
                "mathx/src/lib.dg",
                "fn double(x: int) -> int:\n    return x * 2\n",
            ),
        ],
    );
}

const MAIN: &str = "import util\nimport util.parse\n\nfn main():\n    print(util.answer())\n    print(parse.base())\n";

#[test]
fn path_deps_nested_and_transitive() {
    let d = sandbox("path");
    tree(&d, MAIN);
    let app = d.join("app");
    let o = dg(&app, &["check"]);
    assert!(o.status.success(), "{}", out(&o));
    assert!(!app.join("util").exists() && !app.join("src/util").exists());
    if !zig_installed() {
        return;
    }
    let o = dg(&app, &["run"]);
    assert!(o.status.success(), "{}", out(&o));
    assert_eq!(
        String::from_utf8_lossy(&o.stdout).replace("\r\n", "\n"),
        "42\n21\n"
    );
}

#[test]
fn missing_dep_module_is_a_clear_error() {
    let d = sandbox("missing");
    tree(&d, "import util.nope\n\nfn main():\n    print(1)\n");
    let o = dg(&d.join("app"), &["check"]);
    assert!(!o.status.success());
    assert!(out(&o).contains("util/src/nope.dg"), "{}", out(&o));
}

#[test]
fn module_name_clash_with_a_package_is_an_error() {
    let d = sandbox("clash");
    tree(&d, MAIN);
    put(&d, &[("app/src/util.dg", "fn x() -> int:\n    return 1\n")]);
    let o = dg(&d.join("app"), &["check"]);
    assert!(!o.status.success());
    assert!(out(&o).contains("trùng tên với gói"), "{}", out(&o));
}

#[test]
fn same_name_from_two_sources_is_an_error() {
    let d = sandbox("conflict");
    tree(&d, MAIN);
    // app also wants its own `mathx`, a different directory than util's
    put(
        &d,
        &[
            (
                "app/dg.toml",
                &format!(
                    "{APP_TOML}[deps]\nmathx = {{ path = \"../mathx2\" }}\nutil = {{ path = \"../util\" }}\n"
                ),
            ),
            ("mathx2/dg.toml", "[package]\nname = \"mathx\"\n"),
            (
                "mathx2/src/lib.dg",
                "fn double(x: int) -> int:\n    return x + x\n",
            ),
        ],
    );
    let o = dg(&d.join("app"), &["check"]);
    assert!(!o.status.success());
    let t = out(&o);
    assert!(
        t.contains("`mathx`") && t.contains("hai nguồn khác nhau"),
        "{t}"
    );
}

#[test]
fn package_name_must_match_the_deps_key() {
    let d = sandbox("rename");
    tree(&d, MAIN);
    put(&d, &[("mathx/dg.toml", "[package]\nname = \"other\"\n")]);
    let o = dg(&d.join("app"), &["check"]);
    assert!(!o.status.success());
    assert!(out(&o).contains("phải trùng khóa"), "{}", out(&o));
}

#[test]
fn dep_build_script_needs_a_grant_in_the_root() {
    let d = sandbox("perm");
    tree(&d, MAIN);
    put(
        &d,
        &[
            (
                "util/dg.toml",
                "[package]\nname = \"util\"\n[deps]\nmathx = { path = \"../mathx\" }\n[build]\nscript = \"gen.dg\"\n",
            ),
            ("util/gen.dg", "fn main():\n    print(1)\n"),
        ],
    );
    let app = d.join("app");
    let o = dg(&app, &["check"]);
    assert!(!o.status.success());
    assert!(out(&o).contains("thiếu [permissions.util]"), "{}", out(&o));
    // a package cannot grant itself
    put(
        &d,
        &[(
            "util/dg.toml",
            "[package]\nname = \"util\"\n[build]\nscript = \"gen.dg\"\n[permissions.build]\nread = [\".\"]\n",
        )],
    );
    let o = dg(&app, &["check"]);
    assert!(!o.status.success());
    assert!(
        out(&o).contains("không được có [permissions]"),
        "{}",
        out(&o)
    );
    // a grant for a plain package is surplus
    tree(&d, MAIN);
    put(
        &d,
        &[(
            "app/dg.toml",
            &format!("{APP_TOML}[deps]\nutil = {{ path = \"../util\" }}\n[permissions.util]\nread = [\".\"]\n"),
        )],
    );
    let o = dg(&app, &["check"]);
    assert!(!o.status.success());
    assert!(out(&o).contains("thừa quyền"), "{}", out(&o));
}

#[test]
fn a_transitive_package_builds_its_own_c_sources() {
    if !zig_installed() {
        return;
    }
    let d = sandbox("cdeps");
    tree(&d, MAIN);
    put(
        &d,
        &[
            (
                "mathx/dg.toml",
                "[package]\nname = \"mathx\"\n[c-deps.twice]\npath = \"c\"\nsources = [\"twice.c\"]\ninclude = [\".\"]\n",
            ),
            ("mathx/c/twice.h", "int twice(int x);\n"),
            (
                "mathx/c/twice.c",
                "#include \"twice.h\"\nint twice(int x) { return x + x; }\n",
            ),
            (
                "mathx/src/lib.dg",
                "import c \"twice.h\" as c\n\n@safe\nfn double(x: int) -> int:\n    unsafe:\n        return c.twice(x.to_i32()).to_int()\n",
            ),
        ],
    );
    let o = dg(&d.join("app"), &["run"]);
    assert!(o.status.success(), "{}", out(&o));
    assert!(out(&o).contains("42"), "{}", out(&o));
}

#[test]
fn registry_style_dep_is_an_error() {
    let d = sandbox("registry");
    put(
        &d,
        &[
            ("dg.toml", &format!("{APP_TOML}[deps]\njson = \"1.2\"\n")),
            ("src/main.dg", "fn main():\n    print(1)\n"),
        ],
    );
    let o = dg(&d, &["check"]);
    assert!(!o.status.success());
    assert!(out(&o).contains("registry chưa có"), "{}", out(&o));
}

#[test]
fn reproducible_with_a_dep_and_panic_location_is_package_relative() {
    if !zig_installed() {
        return;
    }
    let main = "import util\n\nfn main():\n    print(util.boom([1]))\n";
    let (a, b) = (sandbox("repro_a"), sandbox("repro_b"));
    tree(&a, main);
    tree(&b, main);
    let exe = if cfg!(windows) { "app.exe" } else { "app" };
    let build = |root: &Path, from: &str| {
        let o = dg(&root.join(from), &["build"]);
        assert!(o.status.success(), "{}", out(&o));
        let dir = root.join("app/build");
        let target = std::fs::read_dir(&dir)
            .unwrap()
            .next()
            .unwrap()
            .unwrap()
            .path();
        target.join(exe)
    };
    let first = std::fs::read(build(&a, "app")).unwrap();
    let again = std::fs::read(build(&a, "app")).unwrap();
    let sub = std::fs::read(build(&a, "app/src")).unwrap();
    let elsewhere = std::fs::read(build(&b, "app")).unwrap();
    assert!(first == again, "second build differs");
    assert!(first == sub, "build from a subdirectory differs");
    assert!(first == elsewhere, "build in another directory differs");
    let needle = b"util/src/lib.dg";
    assert!(first.windows(needle.len()).any(|w| w == needle));
    let tmp = a.to_string_lossy().replace('\\', "/");
    let tmp_b = tmp.as_bytes();
    assert!(
        !first.windows(tmp_b.len()).any(|w| w == tmp_b),
        "absolute path embedded"
    );
    // the panic names the package file
    let o = dg(&a.join("app"), &["run"]);
    assert!(!o.status.success());
    assert!(out(&o).contains("util/src/lib.dg:"), "{}", out(&o));
}

#[test]
fn unsafe_blocks_are_counted_per_package() {
    let d = sandbox("unsafe");
    tree(&d, MAIN);
    put(
        &d,
        &[(
            "mathx/src/lib.dg",
            "fn double(x: int) -> int:\n    return x * 2\n\n@safe\nfn raw() -> int:\n    unsafe:\n        let v = 1\n    return 0\n",
        )],
    );
    let app = d.join("app");
    if !zig_installed() {
        return;
    }
    let o = dg(&app, &["build"]);
    assert!(o.status.success(), "{}", out(&o));
    assert!(
        out(&o).contains("unsafe: 1 khối trong gói mathx"),
        "{}",
        out(&o)
    );
    let o = dg(&app, &["build", "--deny-unsafe"]);
    assert!(!o.status.success());
    assert!(out(&o).contains("mathx/src/lib.dg"), "{}", out(&o));
}

// ---- git packages: pre-seeded cache under a private HOME ----

const URL: &str = "https://github.com/acme/gutil/archive/refs/tags/v1.2.0.tar.gz";
const PKG_FILES: &[(&str, &str)] = &[
    (
        "dg.toml",
        "[package]\nname = \"gutil\"\nversion = \"1.2.0\"\n",
    ),
    ("src/lib.dg", "fn five() -> int:\n    return 5\n"),
];

/// Same algorithm as `pkg::tree_hash`.
fn tree_hash(files: &[(&str, &str)]) -> String {
    let mut f: Vec<_> = files.to_vec();
    f.sort();
    let mut h = Sha256::new();
    for (p, c) in f {
        h.update(p.as_bytes());
        h.update([0]);
        h.update((c.len() as u64).to_le_bytes());
        h.update(c.as_bytes());
    }
    h.finalize().iter().map(|b| format!("{b:02x}")).collect()
}

fn git_project(name: &str, seed: bool) -> (PathBuf, PathBuf, String, common::TmpDir) {
    let d = sandbox(name);
    let home = d.join("home");
    let sha = "ab".repeat(32);
    put(
        &d,
        &[
            (
                "app/dg.toml",
                &format!(
                    "{APP_TOML}[deps]\ngutil = {{ git = \"https://github.com/acme/gutil\", tag = \"v1.2.0\" }}\n"
                ),
            ),
            (
                "app/dg.lock",
                &format!("# x\n\n[deps.gutil]\nurl = \"{URL}\"\nsha256 = \"{sha}\"\n"),
            ),
            (
                "app/src/main.dg",
                "import gutil\n\nfn main():\n    print(gutil.five())\n",
            ),
        ],
    );
    if seed {
        let cache = home.join(".dg/cache/pkg").join(&sha);
        put(&cache, PKG_FILES);
        std::fs::write(cache.join(".dg-tree-sha256"), tree_hash(PKG_FILES)).unwrap();
    }
    (d.join("app"), home, sha, d)
}

#[test]
fn git_dep_from_cache_verified_against_the_lock() {
    let (app, home, sha, _tmp) = git_project("git_ok", true);
    let envs = [("USERPROFILE", home.as_path()), ("HOME", home.as_path())];
    let o = dg_in(&app, &["check"], &envs);
    assert!(o.status.success(), "{}", out(&o));
    // dg.lock is kept as is (only git packages, unchanged)
    let lock = std::fs::read_to_string(app.join("dg.lock")).unwrap();
    assert!(lock.contains(&format!("sha256 = \"{sha}\"")), "{lock}");
    // a cache entry that no longer matches its sealed hash is a hard error
    put(
        &home.join(".dg/cache/pkg").join(&sha),
        &[("src/lib.dg", "fn five() -> int:\n    return 6\n")],
    );
    let o = dg_in(&app, &["check"], &envs);
    assert!(!o.status.success());
    assert!(out(&o).contains("bị sửa hoặc hỏng"), "{}", out(&o));
}

#[test]
fn git_dep_offline_lsp_never_downloads() {
    // not cached: the LSP must report it, not fetch it (a fetch would fail on https here anyway,
    // but the message proves the offline path ran)
    let (app, home, _, _tmp) = git_project("git_lsp", false);
    let file = app.join("src/main.dg");
    let src = std::fs::read_to_string(&file).unwrap();
    let diags = lsp_diagnostics(&app, &file, &src, &home);
    let msgs: Vec<String> = diags.iter().map(|d| d["message"].to_string()).collect();
    assert!(msgs.iter().any(|m| m.contains("chưa được tải")), "{msgs:?}");
}

// ---- LSP ----

fn send(w: &mut impl Write, v: Value) {
    let s = v.to_string();
    write!(w, "Content-Length: {}\r\n\r\n{s}", s.len()).unwrap();
    w.flush().unwrap();
}

fn read(r: &mut impl BufRead) -> Value {
    let mut len = 0;
    loop {
        let mut line = String::new();
        assert!(r.read_line(&mut line).unwrap() > 0, "server closed");
        match line.trim().strip_prefix("Content-Length: ") {
            Some(n) => len = n.parse().unwrap(),
            None if line.trim().is_empty() => break,
            None => {}
        }
    }
    let mut buf = vec![0; len];
    r.read_exact(&mut buf).unwrap();
    serde_json::from_slice(&buf).unwrap()
}

/// Opens `file` in `dg lsp` (cwd `cwd`, private HOME) and returns the first diagnostics.
fn lsp_diagnostics(cwd: &Path, file: &Path, src: &str, home: &Path) -> Vec<Value> {
    let uri = format!("file:///{}", file.to_string_lossy().replace('\\', "/"));
    let mut child = Command::new(env!("CARGO_BIN_EXE_dg"))
        .arg("lsp")
        .current_dir(cwd)
        .env("USERPROFILE", home)
        .env("HOME", home)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .expect("spawn dg lsp");
    let mut tx = child.stdin.take().unwrap();
    let mut rx = BufReader::new(child.stdout.take().unwrap());
    send(
        &mut tx,
        json!({"jsonrpc":"2.0","id":1,"method":"initialize","params":{"capabilities":{}}}),
    );
    assert_eq!(read(&mut rx)["id"], 1);
    send(
        &mut tx,
        json!({"jsonrpc":"2.0","method":"initialized","params":{}}),
    );
    send(
        &mut tx,
        json!({"jsonrpc":"2.0","method":"textDocument/didOpen","params":{"textDocument":{"uri":uri,"languageId":"dg","version":1,"text":src}}}),
    );
    let diags = loop {
        let m = read(&mut rx);
        if m["method"] == "textDocument/publishDiagnostics" {
            break m["params"]["diagnostics"].as_array().unwrap().clone();
        }
    };
    send(&mut tx, json!({"jsonrpc":"2.0","id":9,"method":"shutdown"}));
    read(&mut rx);
    send(&mut tx, json!({"jsonrpc":"2.0","method":"exit"}));
    assert!(child.wait().unwrap().success());
    diags
}

#[test]
fn lsp_resolves_path_deps_offline() {
    let d = sandbox("lsp");
    tree(&d, MAIN);
    let app = d.join("app");
    let file = app.join("src/main.dg");
    let errors = |src: &str| -> Vec<Value> {
        lsp_diagnostics(&app, &file, src, &d.join("home"))
            .into_iter()
            .filter(|x| x["severity"] == 1)
            .collect()
    };
    let good = errors(MAIN);
    assert!(good.is_empty(), "{good:?}");
    // the module really is loaded: a wrong member is reported
    let bad = errors("import util\n\nfn main():\n    print(util.nope())\n");
    assert!(!bad.is_empty());
}

#[test]
fn add_git_package_from_the_cache_and_lock() {
    // the lock + sealed cache already know the archive (no network), dg.toml does not list it yet
    let (app, home, sha, _tmp) = git_project("add_git", true);
    let before = APP_TOML.to_string();
    std::fs::write(app.join("dg.toml"), &before).unwrap();
    let envs = [("USERPROFILE", home.as_path()), ("HOME", home.as_path())];
    let o = dg_in(
        &app,
        &[
            "add",
            "gutil",
            "--git",
            "https://github.com/acme/gutil",
            "--tag",
            "v1.2.0",
        ],
        &envs,
    );
    assert!(o.status.success(), "{}", out(&o));
    assert_eq!(
        std::fs::read_to_string(app.join("dg.toml")).unwrap(),
        format!("{before}\n[deps]\ngutil = {{ git = \"https://github.com/acme/gutil\", tag = \"v1.2.0\" }}\n")
    );
    let lock = std::fs::read_to_string(app.join("dg.lock")).unwrap();
    assert!(lock.contains(&format!("sha256 = \"{sha}\"")), "{lock}");
    let o = dg_in(&app, &["check"], &envs);
    assert!(o.status.success(), "{}", out(&o));
    // git without a tag is a usage error and changes nothing
    let toml = std::fs::read_to_string(app.join("dg.toml")).unwrap();
    let o = dg_in(
        &app,
        &["add", "other", "--git", "https://github.com/acme/other"],
        &envs,
    );
    assert!(!o.status.success());
    assert_eq!(std::fs::read_to_string(app.join("dg.toml")).unwrap(), toml);
}

#[test]
fn a_cached_package_runs_its_script_in_a_project_copy() {
    if !zig_installed() {
        return;
    }
    let d = sandbox("git_script");
    let sha = format!("{}{:024x}", "cd".repeat(20), std::process::id());
    #[allow(deprecated)]
    let home = std::env::home_dir().unwrap();
    let cache = home.join(".dg/cache/pkg").join(&sha);
    let files: &[(&str, &str)] = &[
        (
            "dg.toml",
            "[package]\nname = \"gen\"\n[build]\nscript = \"gen.dg\"\n",
        ),
        (
            "gen.dg",
            "import std.build\n\nfn main():\n    build.write_text(\"src/lib.dg\", \"fn five() -> int:\\n    return 5\\n\")\n",
        ),
        ("src/lib.dg", "fn five() -> int:\n    return 0\n"),
    ];
    put(&cache, files);
    std::fs::write(cache.join(".dg-tree-sha256"), tree_hash(files)).unwrap();
    let toml = "[deps]\nuses = { path = \"../uses\" }\n";
    let url = "https://github.com/acme/gen/archive/refs/tags/v1.tar.gz";
    put(
        &d,
        &[
            ("app/dg.toml", &format!("{APP_TOML}{toml}")),
            (
                "app/dg.lock",
                &format!("[deps.gen]\nurl = \"{url}\"\nsha256 = \"{sha}\"\n"),
            ),
            (
                "app/src/main.dg",
                "import uses\n\nfn main():\n    print(uses.ten())\n",
            ),
            (
                "uses/dg.toml",
                "[package]\nname = \"uses\"\n[deps]\ngen = { git = \"https://github.com/acme/gen\", tag = \"v1\" }\n",
            ),
            (
                "uses/src/lib.dg",
                "import gen\n\nfn ten() -> int:\n    return gen.five() * 2\n",
            ),
        ],
    );
    let app = d.join("app");
    let denied = dg(&app, &["run"]);
    put(
        &d,
        &[(
            "app/dg.toml",
            &format!("{APP_TOML}{toml}[permissions.gen]\nwrite = [\"src\"]\n"),
        )],
    );
    let granted = dg(&app, &["run"]);
    let again = dg(&app, &["run"]);
    put(
        &d,
        &[(
            "app/dg.toml",
            &format!("{APP_TOML}{toml}[permissions.gen]\nwrite = [\"src\"]\n[permissions.nope]\nread = [\".\"]\n"),
        )],
    );
    let surplus = dg(&app, &["run"]);
    let sealed = std::fs::read_to_string(cache.join("src/lib.dg")).unwrap();
    let _ = std::fs::remove_dir_all(&cache);
    assert!(
        out(&denied).contains("thiếu [permissions.gen]"),
        "{}",
        out(&denied)
    );
    for o in [&granted, &again] {
        assert!(o.status.success(), "{}", out(o));
        assert!(out(o).contains("10"), "{}", out(o));
    }
    assert!(
        out(&surplus).contains("[permissions.nope]"),
        "{}",
        out(&surplus)
    );
    assert_eq!(sealed, files[2].1);
}
