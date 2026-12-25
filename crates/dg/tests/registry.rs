//! Registry packages (`"@owner/name" = "^1.2"`), MVS, `dg update` and `dg audit`, against an
//! in-process HTTP server serving a fake index and tarballs (loopback http is accepted; never the
//! real registry). Each test has a private HOME, so the sealed cache is private too.

mod common;

use sha2::{Digest, Sha256};
use std::collections::HashMap;
use std::io::{Read, Write};
use std::net::TcpListener;
use std::path::PathBuf;
use std::process::{Command, Output};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

type Routes = Arc<Mutex<HashMap<String, Vec<u8>>>>;

/// Serves `routes` (path -> body, 404 otherwise) until dropped.
struct Fake {
    base: String,
    routes: Routes,
    stop: Arc<AtomicBool>,
}

impl Fake {
    fn start() -> Fake {
        let l = TcpListener::bind("127.0.0.1:0").unwrap();
        l.set_nonblocking(true).unwrap();
        let base = format!("http://{}/", l.local_addr().unwrap());
        let routes: Routes = Default::default();
        let stop = Arc::new(AtomicBool::new(false));
        let (r, s) = (routes.clone(), stop.clone());
        std::thread::spawn(move || {
            while !s.load(Ordering::Relaxed) {
                let Ok((mut c, _)) = l.accept() else {
                    std::thread::sleep(std::time::Duration::from_millis(5));
                    continue;
                };
                c.set_nonblocking(false).unwrap();
                let mut buf = [0u8; 4096];
                let n = c.read(&mut buf).unwrap_or(0);
                let req = String::from_utf8_lossy(&buf[..n]).to_string();
                let path = req.split_whitespace().nth(1).unwrap_or("/").to_string();
                let body = r.lock().unwrap().get(&path).cloned();
                let (code, body) = match body {
                    Some(b) => ("200 OK", b),
                    None => ("404 Not Found", vec![]),
                };
                let head = format!(
                    "HTTP/1.1 {code}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                    body.len()
                );
                let _ = c.write_all(head.as_bytes());
                let _ = c.write_all(&body);
            }
        });
        Fake { base, routes, stop }
    }

    fn put(&self, path: &str, body: impl Into<Vec<u8>>) {
        self.routes
            .lock()
            .unwrap()
            .insert(format!("/{path}"), body.into());
    }

    /// Publishes `owner/name` with `versions`: (version, deps, yanked). Tarballs are real; the index lists them.
    fn publish(&self, full: &str, versions: &[Ver]) {
        let short = full.rsplit('/').next().unwrap();
        let mut entries = vec![];
        for (v, deps, yanked) in versions {
            let dt: String = deps
                .iter()
                .map(|(n, r)| format!("\"{n}\" = \"{r}\"\n"))
                .collect();
            let toml = format!("[package]\nname = \"{short}\"\nversion = \"{v}\"\n[deps]\n{dt}");
            let lib = format!("fn ver() -> str:\n    return \"{v}\"\n");
            let tgz = tar_gz(
                &format!("{short}-{v}"),
                &[("dg.toml", &toml), ("src/lib.dg", &lib)],
            );
            let url = format!("{}t/{short}-{v}.tar.gz", self.base);
            let sha = hex(&Sha256::digest(&tgz));
            self.put(&format!("t/{short}-{v}.tar.gz"), tgz);
            let deps_json: Vec<String> = deps
                .iter()
                .map(|(n, r)| format!("\"{n}\":\"{r}\""))
                .collect();
            entries.push(format!(
                "{{\"version\":\"{v}\",\"url\":\"{url}\",\"sha256\":\"{sha}\",\"deps\":{{{}}},\"yanked\":{yanked}}}",
                deps_json.join(",")
            ));
        }
        self.put(
            &format!("index/{}.json", &full[1..]),
            format!("{{\"versions\":[{}]}}", entries.join(",")),
        );
    }
}

impl Drop for Fake {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
    }
}

fn hex(b: &[u8]) -> String {
    b.iter().map(|x| format!("{x:02x}")).collect()
}

fn tar_gz(top: &str, files: &[(&str, &str)]) -> Vec<u8> {
    let mut b = tar::Builder::new(flate2::write::GzEncoder::new(
        vec![],
        flate2::Compression::fast(),
    ));
    for (p, c) in files {
        let mut h = tar::Header::new_gnu();
        h.set_size(c.len() as u64);
        h.set_mode(0o644);
        h.set_cksum();
        b.append_data(&mut h, format!("{top}/{p}"), c.as_bytes())
            .unwrap();
    }
    b.into_inner().unwrap().finish().unwrap()
}

struct Proj {
    app: PathBuf,
    home: PathBuf,
    _tmp: common::TmpDir, // dropped last: unseals and removes the private HOME
}

impl Proj {
    /// `deps`: lines of the `[deps]` table.
    fn new(name: &str, index: &str, deps: &str) -> Proj {
        let d = common::TmpDir::new(&std::env::temp_dir(), "reg_", name);
        let app = d.join("app");
        std::fs::create_dir_all(app.join("src")).unwrap();
        std::fs::write(
            app.join("dg.toml"),
            format!("[package]\nname = \"app\"\nversion = \"0.1.0\"\n[registry]\nindex = \"{index}\"\n[deps]\n{deps}"),
        )
        .unwrap();
        std::fs::write(app.join("src/main.dg"), "fn main():\n    print(1)\n").unwrap();
        Proj {
            app,
            home: d.join("home"),
            _tmp: d,
        }
    }

    fn dg(&self, args: &[&str]) -> Output {
        Command::new(env!("CARGO_BIN_EXE_dg"))
            .args(args)
            .current_dir(&self.app)
            .env("USERPROFILE", &self.home)
            .env("HOME", &self.home)
            .output()
            .unwrap()
    }

    fn lock(&self) -> String {
        std::fs::read_to_string(self.app.join("dg.lock")).unwrap_or_default()
    }
}

fn out(o: &Output) -> String {
    format!(
        "{}{}",
        String::from_utf8_lossy(&o.stdout),
        String::from_utf8_lossy(&o.stderr)
    )
    .replace("\r\n", "\n")
}

type Ver<'a> = (&'a str, &'a [(&'a str, &'a str)], bool);
const NONE: &[(&str, &str)] = &[];

#[test]
fn mvs_picks_minimal_versions_across_a_diamond_and_locks_them() {
    let f = Fake::start();
    f.publish(
        "@acme/base",
        &[
            ("1.0.0", NONE, false),
            ("1.2.0", NONE, false),
            ("1.3.0", NONE, false),
        ],
    );
    f.publish("@acme/left", &[("1.0.0", &[("@acme/base", "^1.0")], false)]);
    f.publish(
        "@acme/right",
        &[("1.0.0", &[("@acme/base", ">=1.1, <2")], false)],
    );
    let p = Proj::new(
        "diamond",
        &f.base,
        "\"@acme/left\" = \"^1\"\n\"@acme/right\" = \"1.0\"\n",
    );
    std::fs::write(
        p.app.join("src/main.dg"),
        "import left\nimport right\nimport base\n\nfn main():\n    print(base.ver())\n",
    )
    .unwrap();
    let o = p.dg(&["check"]);
    assert!(o.status.success(), "{}", out(&o));
    let lock = p.lock();
    // base: lowest satisfying both (>=1.0 via left, >=1.1 via right) is 1.2.0 (1.1.0 does not exist)
    assert!(
        lock.contains("[deps.\"@acme/base\"]\nversion = \"1.2.0\""),
        "{lock}"
    );
    assert!(
        lock.contains("[deps.\"@acme/left\"]\nversion = \"1.0.0\""),
        "{lock}"
    );
    assert!(lock.contains("sha256 = "), "{lock}");
}

#[test]
fn conflicting_requirements_name_both_requirers() {
    let f = Fake::start();
    f.publish(
        "@acme/base",
        &[("1.0.0", NONE, false), ("2.0.0", NONE, false)],
    );
    f.publish("@acme/left", &[("1.0.0", &[("@acme/base", "^1.0")], false)]);
    f.publish(
        "@acme/right",
        &[("1.0.0", &[("@acme/base", "^2.0")], false)],
    );
    let p = Proj::new(
        "conflict",
        &f.base,
        "\"@acme/left\" = \"^1\"\n\"@acme/right\" = \"^1\"\n",
    );
    let o = p.dg(&["check"]);
    assert!(!o.status.success());
    let t = out(&o);
    assert!(t.contains("xung đột phiên bản của `@acme/base`"), "{t}");
    assert!(
        t.contains("@acme/left 1.0.0") && t.contains("@acme/right 1.0.0"),
        "{t}"
    );
    assert!(!p.app.join("dg.lock").exists(), "no lock on failure");
}

#[test]
fn yanked_versions_are_skipped() {
    let f = Fake::start();
    f.publish(
        "@acme/base",
        &[
            ("1.0.0", NONE, false),
            ("1.1.0", NONE, true),
            ("1.2.0", NONE, false),
        ],
    );
    let p = Proj::new("yank", &f.base, "\"@acme/base\" = \"^1.1\"\n");
    let o = p.dg(&["check"]);
    assert!(o.status.success(), "{}", out(&o));
    assert!(p.lock().contains("version = \"1.2.0\""), "{}", p.lock());
}

#[test]
fn sha_mismatch_is_a_hard_error() {
    let f = Fake::start();
    f.publish("@acme/base", &[("1.0.0", NONE, false)]);
    let key = "/index/acme/base.json".to_string();
    let idx = String::from_utf8(f.routes.lock().unwrap()[&key].clone()).unwrap();
    let sha = idx.split("\"sha256\":\"").nth(1).unwrap()[..64].to_string();
    f.put("index/acme/base.json", idx.replace(&sha, &"0".repeat(64)));
    let p = Proj::new("sha", &f.base, "\"@acme/base\" = \"1.0\"\n");
    let o = p.dg(&["check"]);
    assert!(!o.status.success());
    assert!(out(&o).contains("không khớp"), "{}", out(&o));
    assert!(!p.app.join("dg.lock").exists());
}

#[test]
fn lock_and_cache_work_offline_and_builds_never_bump() {
    let f = Fake::start();
    f.publish("@acme/base", &[("1.0.0", NONE, false)]);
    let p = Proj::new("offline", &f.base, "\"@acme/base\" = \"^1.0\"\n");
    assert!(p.dg(&["check"]).status.success());
    let lock = p.lock();
    // a newer version appears: a plain build keeps the lock
    f.publish(
        "@acme/base",
        &[("1.0.0", NONE, false), ("1.5.0", NONE, false)],
    );
    assert!(p.dg(&["check"]).status.success());
    assert_eq!(p.lock(), lock);
    // server gone: still builds from lock + cache
    drop(f);
    let o = p.dg(&["check"]);
    assert!(o.status.success(), "{}", out(&o));
    assert_eq!(p.lock(), lock);
}

#[test]
fn update_bumps_to_the_newest_satisfying_version() {
    let f = Fake::start();
    f.publish("@acme/base", &[("1.0.0", NONE, false)]);
    let p = Proj::new("update", &f.base, "\"@acme/base\" = \"^1.0\"\n");
    assert!(p.dg(&["check"]).status.success());
    f.publish(
        "@acme/base",
        &[
            ("1.0.0", NONE, false),
            ("1.3.0", NONE, false),
            ("2.0.0", NONE, false),
        ],
    );
    let o = p.dg(&["update", "@acme/nope"]);
    assert!(!o.status.success());
    let o = p.dg(&["update", "@acme/base"]);
    assert!(o.status.success(), "{}", out(&o));
    assert!(
        out(&o).contains("cập nhật @acme/base: 1.0.0 -> 1.3.0"),
        "{}",
        out(&o)
    );
    assert!(p.lock().contains("version = \"1.3.0\""), "{}", p.lock());
    let o = p.dg(&["update"]);
    assert!(out(&o).contains("không có gì để cập nhật"), "{}", out(&o));
}

#[test]
fn audit_reports_matching_advisories_only() {
    let f = Fake::start();
    f.publish("@acme/base", &[("1.0.0", NONE, false)]);
    f.publish("@acme/other", &[("2.0.0", NONE, false)]);
    f.put(
        "advisories/acme/base.json",
        r#"{"advisories":[
          {"id":"DG-2026-0001","summary":"đọc ngoài biên","severity":"high","affected":["<1.2.0"],"fixed":"1.2.0"},
          {"id":"DG-2026-0002","summary":"không liên quan","severity":"low","affected":[">=2.0.0"]}]}"#,
    );
    let p = Proj::new(
        "audit",
        &f.base,
        "\"@acme/base\" = \"^1\"\n\"@acme/other\" = \"^2\"\n",
    );
    assert!(p.dg(&["check"]).status.success());
    let o = p.dg(&["audit"]);
    assert_eq!(o.status.code(), Some(1), "{}", out(&o));
    let t = out(&o);
    assert_eq!(t.matches("DG-2026-").count(), 1, "{t}");
    assert!(
        t.contains("DG-2026-0001 [high] @acme/base 1.0.0: đọc ngoài biên (sửa ở: 1.2.0)"),
        "{t}"
    );
    // offline: the advisories fetched above are cached
    drop(f);
    let o = p.dg(&["audit", "--offline"]);
    assert_eq!(o.status.code(), Some(1), "{}", out(&o));
    assert_eq!(out(&o).matches("DG-2026-").count(), 1);
}

#[test]
fn audit_is_clean_without_advisories() {
    let f = Fake::start();
    f.publish("@acme/base", &[("1.0.0", NONE, false)]);
    let p = Proj::new("audit_clean", &f.base, "\"@acme/base\" = \"^1\"\n");
    assert!(p.dg(&["check"]).status.success());
    let o = p.dg(&["audit"]);
    assert!(o.status.success(), "{}", out(&o));
    assert!(
        out(&o).contains("không có lỗ hổng (1 gói đã kiểm)"),
        "{}",
        out(&o)
    );
    // --index overrides dg.toml
    let o = p.dg(&["audit", "--index", &f.base]);
    assert!(o.status.success(), "{}", out(&o));
}

// ---- dg add ----

#[test]
fn add_registry_package_writes_caret_and_locks_newest() {
    let f = Fake::start();
    f.publish(
        "@acme/base",
        &[
            ("1.0.0", NONE, false),
            ("1.2.5", NONE, false),
            ("1.3.0", NONE, true),
        ],
    );
    f.publish("@acme/other", &[("0.4.1", NONE, false)]);
    let p = Proj::new("add_reg", &f.base, "");
    let before = format!(
        "# my app\n[package]\nname = \"app\"\nversion = \"0.1.0\"\n\n[registry]\nindex = \"{}\"\n\n[deps]\n# pinned\n\n[c-deps]\n",
        f.base
    );
    std::fs::write(p.app.join("dg.toml"), &before).unwrap();
    let o = p.dg(&["add", "@acme/base"]);
    assert!(o.status.success(), "{}", out(&o));
    let toml = std::fs::read_to_string(p.app.join("dg.toml")).unwrap();
    assert_eq!(
        toml,
        before.replace("# pinned\n", "# pinned\n\"@acme/base\" = \"^1.2\"\n")
    );
    assert!(
        p.lock()
            .contains("[deps.\"@acme/base\"]\nversion = \"1.2.5\""),
        "{}",
        p.lock()
    );
    // explicit requirement
    let o = p.dg(&["add", "@acme/other@0.4"]);
    assert!(o.status.success(), "{}", out(&o));
    let toml2 = std::fs::read_to_string(p.app.join("dg.toml")).unwrap();
    assert_eq!(
        toml2,
        toml.replace("^1.2\"\n", "^1.2\"\n\"@acme/other\" = \"^0.4\"\n")
    );
    // duplicate: refused, files untouched
    let lock = p.lock();
    let o = p.dg(&["add", "@acme/base"]);
    assert!(!o.status.success());
    assert!(
        out(&o).contains("đã có `@acme/base` trong [deps]"),
        "{}",
        out(&o)
    );
    assert_eq!(
        std::fs::read_to_string(p.app.join("dg.toml")).unwrap(),
        toml2
    );
    assert_eq!(p.lock(), lock);
    // unknown package: error, dg.toml untouched
    let o = p.dg(&["add", "@acme/nope"]);
    assert!(!o.status.success());
    assert_eq!(
        std::fs::read_to_string(p.app.join("dg.toml")).unwrap(),
        toml2
    );
}

#[test]
fn add_creates_deps_table_and_path_package() {
    let f = Fake::start();
    let p = Proj::new("add_path", &f.base, "");
    let before = format!(
        "[package]\nname = \"app\"\nversion = \"0.1.0\"\n[registry]\nindex = \"{}\"",
        f.base
    );
    std::fs::write(p.app.join("dg.toml"), &before).unwrap(); // no [deps], no final newline
    let util = p.app.parent().unwrap().join("util");
    std::fs::create_dir_all(util.join("src")).unwrap();
    std::fs::write(
        util.join("dg.toml"),
        "[package]\nname = \"util\"\nversion = \"0.1.0\"\n",
    )
    .unwrap();
    std::fs::write(util.join("src/lib.dg"), "fn one() -> int:\n    return 1\n").unwrap();
    let o = p.dg(&["add", "util", "--path", "../util"]);
    assert!(o.status.success(), "{}", out(&o));
    assert_eq!(
        std::fs::read_to_string(p.app.join("dg.toml")).unwrap(),
        format!("{before}\n\n[deps]\nutil = {{ path = \"../util\" }}\n")
    );
    std::fs::write(
        p.app.join("src/main.dg"),
        "import util\n\nfn main():\n    print(util.one())\n",
    )
    .unwrap();
    let o = p.dg(&["check"]);
    assert!(o.status.success(), "{}", out(&o));
    let o = p.dg(&["add", "util", "--path", "../util"]);
    assert!(!o.status.success());
    assert!(out(&o).contains("đã có `util`"), "{}", out(&o));
}

#[test]
fn publish_packs_a_package_that_the_registry_then_serves() {
    let reg = Fake::start();
    let p = Proj::new("publish", &reg.base, "");
    let files = [
        (
            "dg.toml",
            "[package]\nname = \"geo\"\nversion = \"0.2.0\"\n",
        ),
        (
            "src/lib.dg",
            "import geo.parts\n\nfn area(a: int) -> int:\n    return parts.twice(a)\n",
        ),
        (
            "src/parts.dg",
            "fn twice(a: int) -> int:\n    return a * 2\n",
        ),
        ("README.md", "geo\n"),
        (".env", "TOKEN=x\n"),
        ("notes.txt", "private\n"),
    ];
    for (f, text) in files {
        std::fs::write(p.app.join(f), text).unwrap();
    }
    std::fs::remove_file(p.app.join("src/main.dg")).unwrap();
    let url = "https://example.com/geo-0.2.0.tar.gz";
    let base = reg.base.clone();
    let publish = |name: &str| p.dg(&["publish", name, "--url", url, "--index", &base]);

    let o = publish("@acme/other");
    assert!(
        !o.status.success() && out(&o).contains("@chủ/geo"),
        "{}",
        out(&o)
    );
    let o = publish("@acme/geo");
    assert!(o.status.success(), "{}", out(&o));
    let dir = p.app.join("build/publish");
    let tgz = std::fs::read(dir.join("geo-0.2.0.tar.gz")).unwrap();
    let mut names: Vec<String> = tar::Archive::new(flate2::read::GzDecoder::new(&tgz[..]))
        .entries()
        .unwrap()
        .map(|e| e.unwrap().path().unwrap().to_string_lossy().into_owned())
        .collect();
    names.sort();
    let want = ["README.md", "dg.toml", "src/lib.dg", "src/parts.dg"];
    assert_eq!(names, want.map(|f| format!("geo-0.2.0/{f}")));
    assert!(publish("@acme/geo").status.success());
    assert_eq!(std::fs::read(dir.join("geo-0.2.0.tar.gz")).unwrap(), tgz);

    let index = std::fs::read_to_string(dir.join("index/acme/geo.json")).unwrap();
    let served = format!("{}t/geo-0.2.0.tar.gz", reg.base);
    reg.put("index/acme/geo.json", index.replace(url, &served));
    reg.put("t/geo-0.2.0.tar.gz", tgz);
    let o = publish("@acme/geo");
    assert!(
        !o.status.success() && out(&o).contains("đã có trong registry"),
        "{}",
        out(&o)
    );

    let user = Proj::new("publish_user", &reg.base, "\"@acme/geo\" = \"^0.2\"\n");
    let main = "import geo\n\nfn main():\n    print(geo.area(4))\n";
    std::fs::write(user.app.join("src/main.dg"), main).unwrap();
    let o = user.dg(&["check"]);
    assert!(o.status.success(), "{}", out(&o));
}
