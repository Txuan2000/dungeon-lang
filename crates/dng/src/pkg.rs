//! Dungeon packages: `[deps]` of dng.toml (path and git), transitive resolution, the sealed
//! cache `~/.dng/cache/pkg/<sha256>/` and the module mapping (DESIGN.md "Gói Dungeon (5.4)").
//!
//! A package is a directory with its own `dng.toml` (`[package] name` = the key in `[deps]`) and
//! `src/`. Its modules live in the one global module namespace: `import util` is
//! `<pkg>/src/lib.dg`, `import util.parse` is `<pkg>/src/parse.dg`; inside a package, siblings
//! are imported by the same full name (`import util.parse`).

use crate::cdeps::{self, Lock, Manifest, PkgDep, PkgSource};
use crate::registry::{self, Locked};
use crate::script;
use crate::toolchain;
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, VecDeque};
use std::fs;
use std::path::{Path, PathBuf};

/// Hash of the extracted tree, written into the cache dir when it is sealed.
pub const MARKER: &str = ".dng-tree-sha256";

/// A resolved package: where its sources are.
#[derive(Debug, Clone)]
pub struct Package {
    pub name: String,
    /// Read by the registry step (lock/audit).
    #[allow(dead_code)]
    pub version: Option<String>,
    pub dir: PathBuf,
}

/// Where a package comes from; two requests for one name must agree on it.
#[derive(PartialEq)]
enum Origin {
    Path(PathBuf),
    Url(String),
    /// `@owner/name` from the registry (the import name is the part after `/`).
    Registry(String),
}

/// How much of dng.lock a resolution may reuse (`dng update`).
#[derive(Clone, Copy, PartialEq)]
pub enum Unlock<'a> {
    /// Plain build: locked versions stay.
    None,
    /// `dng update`: every registry package is re-resolved, newest satisfying version.
    All,
    /// `dng update @o/n`: only that package (others stay locked).
    One(&'a str),
}

/// `import util[.a.b]` for package `pkg`: (name shown in diagnostics and panic locations, file).
/// The shown name is `<pkg>/src/<path inside the package>`, never a cache or checkout path.
pub fn module_file(pkg: &Package, rest: &[&str]) -> (String, PathBuf) {
    let module = if rest.is_empty() {
        "lib".to_string()
    } else {
        rest.join("/")
    };
    let src = pkg.dir.join("src");
    let rel = crate::source::file_name(&src, &module);
    (format!("{}/src/{rel}", pkg.name), src.join(rel))
}

/// SHA-256 over every file (sorted by `/`-separated relative path), ignoring the marker.
pub fn tree_hash(dir: &Path) -> Result<String, String> {
    fn walk(base: &Path, dir: &Path, out: &mut Vec<(String, PathBuf)>) -> std::io::Result<()> {
        for e in fs::read_dir(dir)? {
            let p = e?.path();
            if p.is_dir() {
                walk(base, &p, out)?;
            } else {
                let rel = p.strip_prefix(base).unwrap_or(&p);
                let rel: Vec<_> = rel
                    .components()
                    .map(|c| c.as_os_str().to_string_lossy())
                    .collect();
                out.push((rel.join("/"), p));
            }
        }
        Ok(())
    }
    let mut files = vec![];
    walk(dir, dir, &mut files).map_err(|e| format!("không đọc được {}: {e}", dir.display()))?;
    files.retain(|(rel, _)| rel != MARKER);
    files.sort();
    let mut h = Sha256::new();
    for (rel, p) in files {
        let data = fs::read(&p).map_err(|e| format!("không đọc được {}: {e}", p.display()))?;
        h.update(rel.as_bytes());
        h.update([0]);
        h.update((data.len() as u64).to_le_bytes());
        h.update(data);
    }
    Ok(toolchain::hex(&h.finalize()))
}

/// Writes the hash marker and makes the tree read-only (files everywhere; dirs too on unix).
pub fn seal(dir: &Path) -> Result<(), String> {
    fn lock(dir: &Path) -> std::io::Result<()> {
        for e in fs::read_dir(dir)? {
            let p = e?.path();
            if p.is_dir() {
                lock(&p)?;
            } else {
                let mut perm = fs::metadata(&p)?.permissions();
                perm.set_readonly(true);
                fs::set_permissions(&p, perm)?;
            }
        }
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            fs::set_permissions(dir, fs::Permissions::from_mode(0o555))?;
        }
        Ok(())
    }
    let hash = tree_hash(dir)?;
    fs::write(dir.join(MARKER), hash).map_err(|e| format!("không ghi được dấu hash gói: {e}"))?;
    lock(dir).map_err(|e| format!("không đặt được chế độ chỉ đọc cho gói: {e}"))
}

/// S10 on every build: the cached tree still hashes to what was recorded when it was sealed.
fn verify(dir: &Path, name: &str) -> Result<(), String> {
    let want = fs::read_to_string(dir.join(MARKER)).unwrap_or_default();
    if want.trim() != tree_hash(dir)? {
        return Err(format!(
            "gói `{name}` trong cache bị sửa hoặc hỏng ({}), dừng lại; xóa thư mục đó rồi build lại để tải lại",
            dir.display()
        ));
    }
    Ok(())
}

/// Resolves `[deps]` (and theirs, transitively). `offline` (LSP, S15): never downloads, never runs a
/// script, never writes dng.lock; a git package must already be cached. The result is in discovery order.
pub fn resolve(m: &Manifest, root: &Path, offline: bool) -> Result<Vec<Package>, String> {
    resolve_with(m, root, offline, Unlock::None)
}

/// Registry deps that `dng.toml` of a cached package declares (`name -> req`); anything else is an error.
fn registry_deps(pm: &Manifest) -> Result<BTreeMap<String, String>, String> {
    pm.deps
        .iter()
        .map(|d| match &d.source {
            PkgSource::Registry { req } => Ok((d.name.clone(), req.clone())),
            _ => Err(format!(
                "gói `{}` từ registry khai báo `{}` bằng path/git: gói registry chỉ được phụ thuộc gói registry",
                pm.name, d.name
            )),
        })
        .collect()
}

/// Same as `resolve`; a non-`None` `unlock` is `dng update`: registry packages are re-selected and no
/// package script runs (updating is not building).
pub fn resolve_with(
    m: &Manifest,
    root: &Path,
    offline: bool,
    unlock: Unlock,
) -> Result<Vec<Package>, String> {
    let lock_path = root.join("dng.lock");
    let text = fs::read_to_string(&lock_path).unwrap_or_default();
    let old = cdeps::parse_lock_section(&text, "deps")?;
    let old_versions = cdeps::parse_lock_versions(&text)?;
    let mut versions: BTreeMap<String, String> = BTreeMap::new();
    let mut regreqs = vec![];
    let run_scripts = !offline && unlock == Unlock::None;
    let mut lock = Lock::new();
    let mut out: Vec<(Package, Origin)> = vec![];
    // (dep, dir of the declaring package, declared by a cached (git) package, declarer's name)
    let mut todo: VecDeque<(PkgDep, PathBuf, bool, String)> = m
        .deps
        .iter()
        .map(|d| (d.clone(), root.to_path_buf(), false, "project".to_string()))
        .collect();
    while let Some((dep, base, base_cached, by)) = todo.pop_front() {
        let (dir, origin) = match &dep.source {
            PkgSource::Registry { req } => {
                if base_cached {
                    return Err(format!(
                        "gói `{by}` (từ git) khai báo `{}` từ registry: gói từ git chỉ được phụ thuộc gói git",
                        dep.name
                    ));
                }
                regreqs.push((dep.name.clone(), registry::parse_req(req)?, req.clone(), by));
                continue;
            }
            PkgSource::Path(p) => {
                if base_cached {
                    return Err(format!(
                        "gói `{by}` (từ git) khai báo `{}` bằng `path`: gói từ git chỉ được phụ thuộc gói git",
                        dep.name
                    ));
                }
                let dir = base.join(p);
                if !dir.join("dng.toml").is_file() {
                    return Err(format!(
                        "gói `{}`: không thấy dng.toml trong `{p}` (khai báo bởi {by})",
                        dep.name
                    ));
                }
                let canon = fs::canonicalize(&dir)
                    .map_err(|e| format!("gói `{}`: {}: {e}", dep.name, dir.display()))?;
                (dir, Origin::Path(canon))
            }
            PkgSource::Git { url, sha256 } => {
                let expected = sha256.clone().or_else(|| {
                    old.get(&dep.name)
                        .filter(|(u, _)| u == url)
                        .map(|(_, s)| s.clone())
                });
                let (dir, sha) = if offline {
                    let not_cached =
                        || format!("gói `{}` chưa được tải; chạy `dng build` trước", dep.name);
                    let sha = expected.ok_or_else(not_cached)?;
                    let dir = toolchain::pkg_cache_dir(&sha)?;
                    if !dir.is_dir() {
                        return Err(not_cached());
                    }
                    verify(&dir, &dep.name)?; // the LSP must not trust a cache tree edited after sealing (R-12)
                    (dir, sha)
                } else {
                    if expected.is_none() {
                        eprintln!(
                            "cảnh báo: gói `{}` không có sha256 trong dng.toml hay dng.lock; \
                             tin lần đầu (TOFU) và ghi hash vào dng.lock",
                            dep.name
                        );
                    }
                    let r = toolchain::fetch_package(url, expected.as_deref())?;
                    verify(&r.0, &dep.name)?;
                    r
                };
                lock.insert(dep.name.clone(), (url.clone(), sha));
                (dir, Origin::Url(url.clone()))
            }
        };
        if let Some((_, o)) = out.iter().find(|(p, _)| p.name == dep.name) {
            if *o != origin {
                return Err(format!(
                    "gói `{}` được yêu cầu từ hai nguồn khác nhau (một bởi {by}); \
                     chưa có giải phiên bản (MVS), hãy dùng đúng một nguồn/phiên bản",
                    dep.name
                ));
            }
            continue;
        }
        let toml = fs::read_to_string(dir.join("dng.toml"))
            .map_err(|e| format!("gói `{}`: không đọc được dng.toml: {e}", dep.name))?;
        let pm = cdeps::parse_package_manifest(&toml, &m.os)
            .map_err(|e| format!("gói `{}`: {e}", dep.name))?;
        if pm.name != dep.name {
            return Err(format!(
                "gói `{}`: dng.toml của gói đặt tên `{}`, phải trùng khóa trong [deps]",
                dep.name, pm.name
            ));
        }
        let cached = matches!(origin, Origin::Url(_));
        check_scripts(m, &pm, &dir, cached, !run_scripts)?;
        todo.extend(
            pm.deps
                .iter()
                .map(|d| (d.clone(), dir.clone(), cached, pm.name.clone())),
        );
        out.push((
            Package {
                name: pm.name,
                version: pm.version,
                dir,
            },
            origin,
        ));
    }
    if !regreqs.is_empty() {
        let index = registry::Index::new(m, offline)?;
        let locked: BTreeMap<String, Locked> = old
            .iter()
            .filter(|(n, _)| n.starts_with('@') && !matches!(unlock, Unlock::All))
            .filter(|(n, _)| !matches!(unlock, Unlock::One(u) if u == n.as_str()))
            .filter_map(|(n, (u, s))| {
                let v = registry::parse_version(old_versions.get(n)?).ok()?;
                Some((n.clone(), (v, u.clone(), s.clone())))
            })
            .collect();
        let from_cache = |_: &str, l: &Locked| {
            let toml =
                fs::read_to_string(toolchain::pkg_cache_dir(&l.2).ok()?.join("dng.toml")).ok()?;
            registry_deps(&cdeps::parse_package_manifest(&toml, &m.os).ok()?).ok()
        };
        let latest = |n: &str| match unlock {
            Unlock::All => true,
            Unlock::One(u) => u == n,
            Unlock::None => false,
        };
        let chosen = registry::mvs(&regreqs, &index, &locked, &from_cache, &latest)?;
        for (name, c) in chosen {
            let (dir, sha) = if offline {
                let dir = toolchain::pkg_cache_dir(&c.sha256)?;
                if !dir.is_dir() {
                    return Err(format!(
                        "gói `{name}` chưa được tải; chạy `dng build` trước"
                    ));
                }
                (dir, c.sha256.clone())
            } else {
                toolchain::fetch_package(&c.url, Some(&c.sha256))?
            };
            verify(&dir, &name)?;
            let toml = fs::read_to_string(dir.join("dng.toml"))
                .map_err(|e| format!("gói `{name}`: không đọc được dng.toml: {e}"))?;
            let pm = cdeps::parse_package_manifest(&toml, &m.os)
                .map_err(|e| format!("gói `{name}`: {e}"))?;
            let short = name.rsplit('/').next().unwrap_or(&name);
            if pm.name != short {
                return Err(format!(
                    "gói `{name}`: dng.toml của gói đặt tên `{}`, phải là `{short}`",
                    pm.name
                ));
            }
            if registry_deps(&pm)? != c.deps {
                return Err(format!(
                    "gói `{name}` {}: [deps] trong dng.toml của gói khác với index registry",
                    c.version
                ));
            }
            let origin = Origin::Registry(name.clone());
            if let Some((_, o)) = out.iter().find(|(p, _)| p.name == short) {
                if *o != origin {
                    return Err(format!(
                        "gói `{name}` trùng tên module `{short}` với một gói khác trong [deps]"
                    ));
                }
            }
            check_scripts(m, &pm, &dir, true, !run_scripts)?;
            lock.insert(name.clone(), (c.url.clone(), sha));
            versions.insert(name.clone(), c.version.to_string());
            out.push((
                Package {
                    name: pm.name,
                    version: pm.version,
                    dir,
                },
                origin,
            ));
        }
    }
    if !offline && (lock != old || versions != old_versions) {
        let c = cdeps::parse_lock(&text)?; // owned by cdeps.rs: keep
        fs::write(&lock_path, cdeps::render_locks_v(&c, &lock, &versions))
            .map_err(|e| format!("không ghi được dng.lock: {e}"))?;
    }
    Ok(out.into_iter().map(|(p, _)| p).collect())
}

/// S11: a package cannot run code at build time unless the ROOT project grants `[permissions.<pkg>]`.
/// Plain Dungeon packages need nothing. With a grant, a `[build] script` of a path package runs with
/// that grant (same sandbox as a c-dep script).
fn check_scripts(
    root: &Manifest,
    pm: &Manifest,
    dir: &Path,
    cached: bool,
    offline: bool,
) -> Result<(), String> {
    let name = &pm.name;
    let has_script = pm.build_script.is_some() || pm.c_deps.iter().any(|d| d.script.is_some());
    if has_script && !root.permissions.contains_key(name) {
        return Err(format!(
            "gói `{name}` chạy script lúc build nhưng project gốc thiếu [permissions.{name}] (S11); \
             nếu `{name}` là phụ thuộc gián tiếp, hãy khai báo nó cả trong [deps] của project gốc"
        ));
    }
    if root.permissions.contains_key(name) && !has_script {
        return Err(format!(
            "[permissions.{name}] không ứng với script nào của gói `{name}` (thừa quyền, S11)"
        ));
    }
    // shortcut: package [c-deps] (C sources inside a package) are not built yet; declare them in the root project.
    if !pm.c_deps.is_empty() {
        return Err(format!(
            "gói `{name}` có [c-deps]: chưa hỗ trợ, hãy khai báo c-deps ở project gốc"
        ));
    }
    if let Some(s) = &pm.build_script {
        // shortcut: scripts only for path packages (a git package is read-only in the cache); copy to a work dir when needed.
        if cached {
            return Err(format!(
                "gói `{name}` (từ git) có [build] script: chưa hỗ trợ chạy script của gói từ git"
            ));
        }
        if !offline {
            script::run(&script::Job::new(name, s, dir, root)?)?;
        }
    }
    Ok(())
}

/// LSP view (S15): packages of the project that contains `file`, never downloading or running anything.
pub fn offline_packages(file: &Path) -> Result<Vec<Package>, String> {
    let Some(root) = cdeps::project_root(file) else {
        return Ok(vec![]);
    };
    let text = fs::read_to_string(root.join("dng.toml")).map_err(|e| format!("dng.toml: {e}"))?;
    let m = cdeps::parse_manifest(&text, crate::host_target()?.os)?;
    resolve(&m, &root, true)
}

// File-level so `#[path]` resolves against this file's directory on every OS.
#[cfg(test)]
#[path = "../tests/common/mod.rs"]
mod common;

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{Read, Write};
    use std::net::TcpListener;

    /// `<temp>/pkgunit_<name>_<pid>`, unsealed and removed when dropped.
    fn tmp(name: &str) -> common::TmpDir {
        common::TmpDir::new(&std::env::temp_dir(), "pkgunit_", name)
    }

    fn tar_gz(files: &[(&str, &str)]) -> Vec<u8> {
        let mut b = tar::Builder::new(flate2::write::GzEncoder::new(
            vec![],
            flate2::Compression::fast(),
        ));
        for (p, c) in files {
            let mut h = tar::Header::new_gnu();
            h.set_size(c.len() as u64);
            h.set_mode(0o644);
            h.set_cksum();
            b.append_data(&mut h, p, c.as_bytes()).unwrap();
        }
        b.into_inner().unwrap().finish().unwrap()
    }

    /// One-shot HTTP server answering a single GET with `body`.
    fn serve(body: Vec<u8>) -> String {
        let l = TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}/util-v1.tar.gz", l.local_addr().unwrap());
        std::thread::spawn(move || {
            if let Ok((mut s, _)) = l.accept() {
                let mut buf = [0u8; 2048];
                let _ = s.read(&mut buf);
                let head = format!(
                    "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                    body.len()
                );
                let _ = s.write_all(head.as_bytes());
                let _ = s.write_all(&body);
            }
        });
        url
    }

    const FILES: &[(&str, &str)] = &[
        ("util-1/dng.toml", "[package]\nname = \"util\"\n"),
        ("util-1/src/lib.dg", "fn one() -> int:\n    return 1\n"),
    ];

    #[test]
    fn git_archive_is_verified_sealed_and_cached() {
        let root = tmp("fetch");
        let body = tar_gz(FILES);
        let sha = toolchain::hex(&Sha256::digest(&body));
        let url = serve(body);
        let (dir, got) =
            toolchain::fetch_archive(&root, &url, Some(&sha), false, Some(seal)).unwrap();
        assert_eq!(got, sha);
        assert_eq!(dir, root.join(&sha));
        assert!(dir.join("src/lib.dg").is_file());
        assert!(fs::metadata(dir.join("src/lib.dg"))
            .unwrap()
            .permissions()
            .readonly());
        verify(&dir, "util").unwrap();
        // tampering is caught on the next build
        let f = dir.join("src/lib.dg");
        let mut perm = fs::metadata(&f).unwrap().permissions();
        #[allow(clippy::permissions_set_readonly_false)]
        perm.set_readonly(false);
        fs::set_permissions(&f, perm).unwrap();
        fs::write(&f, "fn one() -> int:\n    return 666\n").unwrap();
        assert!(verify(&dir, "util").unwrap_err().contains("bị sửa"));
    }

    #[test]
    fn lock_mismatch_is_a_hard_error() {
        let root = tmp("mismatch");
        let url = serve(tar_gz(FILES));
        let wrong = "0".repeat(64);
        let e = toolchain::fetch_archive(&root, &url, Some(&wrong), false, Some(seal)).unwrap_err();
        assert!(e.contains("không khớp"), "{e}");
        assert!(!root.join(&wrong).exists());
    }

    #[test]
    fn module_files_map_to_src() {
        let p = Package {
            name: "util".into(),
            version: None,
            dir: PathBuf::from("/x/util"),
        };
        assert_eq!(module_file(&p, &[]).0, "util/src/lib.dg");
        let (shown, path) = module_file(&p, &["a", "b"]);
        assert_eq!(shown, "util/src/a/b.dg");
        assert!(path.ends_with("src/a/b.dg"));
    }

    #[test]
    fn offline_resolve_rejects_a_tampered_git_cache() {
        let sha = format!("r12{}{}", std::process::id(), "0".repeat(40));
        let dir = toolchain::pkg_cache_dir(&sha).unwrap();
        let _ = fs::remove_dir_all(&dir);
        for (rel, body) in FILES {
            let f = dir.join(rel.strip_prefix("util-1/").unwrap());
            fs::create_dir_all(f.parent().unwrap()).unwrap();
            fs::write(f, body).unwrap();
        }
        seal(&dir).unwrap();
        let url = "https://github.com/o/util/archive/refs/tags/v1.tar.gz";
        let root = tmp("offline-r12");
        fs::write(
            root.join("dng.lock"),
            format!("[deps.util]\nurl = \"{url}\"\nsha256 = \"{sha}\"\n"),
        )
        .unwrap();
        let toml = "[package]\nname = \"app\"\n[deps]\nutil = { git = \"https://github.com/o/util\", tag = \"v1\" }\n";
        let m = cdeps::parse_manifest(toml, "linux").unwrap();
        assert!(resolve(&m, &root, true).is_ok());
        let f = dir.join("src/lib.dg");
        let mut perm = fs::metadata(&f).unwrap().permissions();
        #[allow(clippy::permissions_set_readonly_false)]
        perm.set_readonly(false);
        fs::set_permissions(&f, perm).unwrap();
        fs::write(&f, "fn one() -> int:\n    return 666\n").unwrap();
        let e = resolve(&m, &root, true).unwrap_err();
        let _ = fs::remove_dir_all(&dir); // best effort: sealed files are read-only on some hosts
        assert!(e.contains("bị sửa"), "{e}");
    }
}
