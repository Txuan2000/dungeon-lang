//! The package registry, consumer side (DESIGN.md "Gói Dungeon (5.4)"): version requirements,
//! the static index, Minimal Version Selection and `dg audit`. No project code runs here.

use crate::cdeps::{self, Manifest};
use crate::toolchain;
use serde_json::Value;
use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::Path;

pub const DEFAULT_INDEX: &str =
    "https://raw.githubusercontent.com/Txuan2000/dungeon-registry/main/";

/// `major.minor.patch` (no pre-release or build part).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub struct Version(pub u64, pub u64, pub u64);

impl std::fmt::Display for Version {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        write!(f, "{}.{}.{}", self.0, self.1, self.2)
    }
}

/// 1 to 3 numeric parts; also returns how many were given.
fn parts(s: &str) -> Result<(Version, usize), String> {
    let bad = || format!("phiên bản `{s}` không hợp lệ (dạng 1.2.3)");
    let n: Vec<u64> = s
        .split('.')
        .map(|p| p.parse::<u64>().map_err(|_| bad()))
        .collect::<Result<_, _>>()?;
    if n.is_empty() || n.len() > 3 || s.split('.').any(|p| p.starts_with('+')) {
        return Err(bad());
    }
    let g = |i| n.get(i).copied().unwrap_or(0);
    Ok((Version(g(0), g(1), g(2)), n.len()))
}

pub fn parse_version(s: &str) -> Result<Version, String> {
    match parts(s)? {
        (v, 3) => Ok(v),
        _ => Err(format!("phiên bản `{s}` không hợp lệ (dạng 1.2.3)")),
    }
}

/// Comparators joined by `,`, all must hold: `^1.2` / `1.2` (caret), `~1.2`, `=1.2.3`, `>=1.2, <2`.
#[derive(Debug, Clone, PartialEq)]
pub struct Req(Vec<(Version, Option<Version>)>); // [lower, upper) per comparator, upper None = open

fn bump(v: Version, n: usize, caret: bool) -> Version {
    // caret: first non-zero part (or the last given) is the breaking one; tilde: minor if given
    let Version(a, b, c) = v;
    if caret {
        if a > 0 || n == 1 {
            Version(a + 1, 0, 0)
        } else if b > 0 || n == 2 {
            Version(0, b + 1, 0)
        } else {
            Version(0, 0, c + 1)
        }
    } else if n == 1 {
        Version(a + 1, 0, 0)
    } else {
        Version(a, b + 1, 0)
    }
}

pub fn parse_req(s: &str) -> Result<Req, String> {
    let mut out = vec![];
    for c in s.split(',') {
        let c = c.trim();
        let bad =
            || format!("yêu cầu phiên bản `{s}` không hợp lệ (vd. ^1.2, 1.2, >=1.2, <2, =1.2.3)");
        let (op, rest) = match c.find(|ch: char| ch.is_ascii_digit()) {
            Some(i) => (c[..i].trim(), &c[i..]),
            None => return Err(bad()),
        };
        let (v, n) = parts(rest)?;
        out.push(match op {
            "" | "^" => (v, Some(bump(v, n, true))),
            "~" => (v, Some(bump(v, n, false))),
            "=" if n == 3 => (v, Some(Version(v.0, v.1, v.2 + 1))),
            "=" => (v, Some(bump(v, n, false))),
            ">=" => (v, None),
            ">" => (
                match n {
                    3 => Version(v.0, v.1, v.2 + 1),
                    2 => Version(v.0, v.1 + 1, 0),
                    _ => Version(v.0 + 1, 0, 0),
                },
                None,
            ),
            "<" => (Version(0, 0, 0), Some(v)),
            "<=" => (
                Version(0, 0, 0),
                Some(match n {
                    3 => Version(v.0, v.1, v.2 + 1),
                    2 => Version(v.0, v.1 + 1, 0),
                    _ => Version(v.0 + 1, 0, 0),
                }),
            ),
            _ => return Err(bad()),
        });
    }
    Ok(Req(out))
}

impl Req {
    pub fn matches(&self, v: Version) -> bool {
        self.0
            .iter()
            .all(|(lo, hi)| v >= *lo && hi.is_none_or(|h| v < h))
    }
}

/// One published version in `index/<owner>/<name>.json`.
#[derive(Debug, Clone)]
pub struct IndexVersion {
    pub version: Version,
    pub url: String,
    pub sha256: String,
    pub deps: BTreeMap<String, String>,
    pub yanked: bool,
}

/// Where the index lives: `base` ends with `/`; `offline` forbids any network access.
pub struct Index {
    base: String,
    offline: bool,
    cache: std::cell::RefCell<BTreeMap<String, Vec<IndexVersion>>>,
}

pub fn index_base(m: &Manifest) -> Result<String, String> {
    let mut b = m
        .registry_index
        .clone()
        .unwrap_or_else(|| DEFAULT_INDEX.to_string());
    if !b.starts_with("https://") && !toolchain::is_loopback(&b) {
        return Err(format!("[registry] index `{b}` phải là địa chỉ https://"));
    }
    if !b.ends_with('/') {
        b.push('/');
    }
    Ok(b)
}

impl Index {
    pub fn new(m: &Manifest, offline: bool) -> Result<Index, String> {
        Ok(Index {
            base: index_base(m)?,
            offline,
            cache: Default::default(),
        })
    }

    pub fn published(&self, name: &str) -> Result<Option<Value>, String> {
        let url = self.url_of(name);
        let Some(text) = toolchain::http_get_text(&url)? else {
            return Ok(None);
        };
        parse_index(name, &text).map_err(|e| format!("{url}: {e}"))?;
        serde_json::from_str(&text)
            .map(Some)
            .map_err(|e| format!("{url}: {e}"))
    }

    fn url_of(&self, name: &str) -> String {
        format!("{}index/{}.json", self.base, &name[1..])
    }

    pub fn versions(&self, name: &str) -> Result<Vec<IndexVersion>, String> {
        if let Some(v) = self.cache.borrow().get(name) {
            return Ok(v.clone());
        }
        if self.offline {
            return Err(format!(
                "gói `{name}` chưa được tải; chạy `dg build` trước (cần mạng để tra index)"
            ));
        }
        let url = self.url_of(name);
        let text = toolchain::http_get_text(&url)?
            .ok_or_else(|| format!("gói `{name}` không có trong registry ({url})"))?;
        let v = parse_index(name, &text).map_err(|e| format!("{url}: {e}"))?;
        self.cache.borrow_mut().insert(name.to_string(), v.clone());
        Ok(v)
    }
}

pub fn parse_index(name: &str, text: &str) -> Result<Vec<IndexVersion>, String> {
    let j: Value = serde_json::from_str(text).map_err(|e| format!("index không phải JSON: {e}"))?;
    let list = j["versions"]
        .as_array()
        .ok_or("index thiếu mảng `versions`")?;
    let mut out = vec![];
    for e in list {
        let s = |k: &str| e[k].as_str().map(str::to_string);
        let ver = s("version").ok_or("một mục thiếu `version`")?;
        let version = parse_version(&ver).map_err(|m| format!("gói `{name}`: {m}"))?;
        let (Some(url), Some(sha256)) = (s("url"), s("sha256")) else {
            return Err(format!("gói `{name}` {ver}: thiếu `url` hoặc `sha256`"));
        };
        if !crate::cdeps::is_sha256(&sha256) {
            return Err(format!("gói `{name}` {ver}: `sha256` phải là 64 ký tự hex"));
        }
        let mut deps = BTreeMap::new();
        for (k, v) in e["deps"].as_object().into_iter().flatten() {
            let req = v.as_str().ok_or("`deps` phải ánh xạ tên → chuỗi")?;
            if !crate::cdeps::is_registry_name(k) {
                return Err(format!(
                    "gói `{name}` {ver}: tên gói phụ thuộc `{k}` không hợp lệ"
                ));
            }
            parse_req(req).map_err(|m| format!("gói `{name}` {ver}: {m}"))?;
            deps.insert(k.clone(), req.to_string());
        }
        out.push(IndexVersion {
            version,
            url,
            sha256: sha256.to_lowercase(),
            deps,
            yanked: e["yanked"].as_bool().unwrap_or(false),
        });
    }
    Ok(out)
}

/// A package picked by MVS.
#[derive(Debug, Clone, PartialEq)]
pub struct Chosen {
    pub version: Version,
    pub url: String,
    pub sha256: String,
    pub deps: BTreeMap<String, String>,
}

/// What dg.lock already pins for a registry package: (version, url, sha256).
pub type Locked = (Version, String, String);

/// Deps of a locked version, from the cached tarball.
pub type LockedDeps<'a> = dyn Fn(&str, &Locked) -> Option<BTreeMap<String, String>> + 'a;

/// Minimal Version Selection over ranges. Each round: collect the requirements of the roots and of
/// the currently chosen versions' deps (reachable only), give every package the LOWEST version that
/// satisfies all of them, repeat until nothing changes. A locked version that still satisfies is kept
/// (even if yanked or not minimal); `latest(name)` picks the highest instead (`dg update`).
/// `locked_deps` yields the deps of a locked version without the network (from the cached tarball).
pub fn mvs(
    roots: &[(String, Req, String, String)], // (name, req, req text, requirer)
    index: &Index,
    locked: &BTreeMap<String, Locked>,
    locked_deps: &LockedDeps<'_>,
    latest: &dyn Fn(&str) -> bool,
) -> Result<BTreeMap<String, Chosen>, String> {
    let mut sel: BTreeMap<String, Chosen> = BTreeMap::new();
    for _ in 0..64 {
        // name -> [(req, text, requirer)]
        let mut reqs = Reqmap::new();
        let mut queue: Vec<String> = vec![];
        fn add(reqs: &mut Reqmap, queue: &mut Vec<String>, n: &str, r: Req, t: &str, by: &str) {
            if !reqs.contains_key(n) {
                queue.push(n.to_string());
            }
            reqs.entry(n.to_string())
                .or_default()
                .push((r, t.to_string(), by.to_string()));
        }
        for (n, r, t, by) in roots {
            add(&mut reqs, &mut queue, n, r.clone(), t, by);
        }
        let mut qi = 0;
        while qi < queue.len() {
            let n = queue[qi].clone();
            qi += 1;
            if let Some(c) = sel.get(&n) {
                for (d, t) in &c.deps {
                    let r = parse_req(t)?;
                    add(
                        &mut reqs,
                        &mut queue,
                        d,
                        r,
                        t,
                        &format!("{n} {}", c.version),
                    );
                }
            }
        }
        let mut next = BTreeMap::new();
        for (n, rs) in &reqs {
            next.insert(
                n.clone(),
                choose(n, rs, index, locked, locked_deps, latest(n))?,
            );
        }
        if next == sel {
            return Ok(sel);
        }
        sel = next;
    }
    Err(
        "giải phiên bản (MVS) không hội tụ sau 64 vòng: đồ thị phụ thuộc có chu trình phiên bản"
            .into(),
    )
}

type Reqmap = BTreeMap<String, Vec<(Req, String, String)>>;
type Reqs = [(Req, String, String)];

fn choose(
    name: &str,
    rs: &Reqs,
    index: &Index,
    locked: &BTreeMap<String, Locked>,
    locked_deps: &LockedDeps<'_>,
    latest: bool,
) -> Result<Chosen, String> {
    let ok = |v: Version| rs.iter().all(|(r, _, _)| r.matches(v));
    if let Some(l) = locked.get(name).filter(|l| ok(l.0)) {
        let deps = match locked_deps(name, l) {
            Some(d) => d,
            None => index
                .versions(name)?
                .into_iter()
                .find(|v| v.version == l.0)
                .map(|v| v.deps)
                .ok_or_else(|| {
                    format!(
                        "gói `{name}` {}: dg.lock ghim phiên bản không còn trong index",
                        l.0
                    )
                })?,
        };
        return Ok(Chosen {
            version: l.0,
            url: l.1.clone(),
            sha256: l.2.clone(),
            deps,
        });
    }
    let all = index.versions(name)?;
    let mut live: Vec<_> = all.iter().filter(|v| !v.yanked && ok(v.version)).collect();
    live.sort_by_key(|a| a.version);
    let pick = if latest { live.last() } else { live.first() };
    match pick {
        Some(v) => Ok(Chosen {
            version: v.version,
            url: v.url.clone(),
            sha256: v.sha256.clone(),
            deps: v.deps.clone(),
        }),
        None => {
            let who: Vec<String> = rs
                .iter()
                .map(|(_, t, by)| format!("`{t}` (yêu cầu bởi {by})"))
                .collect();
            let have: Vec<String> = all
                .iter()
                .map(|v| format!("{}{}", v.version, if v.yanked { " [yanked]" } else { "" }))
                .collect();
            Err(format!(
                "xung đột phiên bản của `{name}`: không có phiên bản nào thỏa mãn đồng thời {}; \
                 index có: {}",
                who.join(" và "),
                have.join(", ")
            ))
        }
    }
}

// ---- dg audit ----

struct Advisory {
    id: String,
    summary: String,
    severity: String,
    affected: Vec<Req>,
    fixed: Option<String>,
    url: Option<String>,
}

fn parse_advisories(text: &str) -> Result<Vec<Advisory>, String> {
    let j: Value =
        serde_json::from_str(text).map_err(|e| format!("advisories không phải JSON: {e}"))?;
    let mut out = vec![];
    for a in j["advisories"]
        .as_array()
        .ok_or("thiếu mảng `advisories`")?
    {
        let s = |k: &str| a[k].as_str().map(str::to_string);
        let id = s("id").ok_or("một advisory thiếu `id`")?;
        let affected = a["affected"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(Value::as_str)
            .map(parse_req)
            .collect::<Result<_, _>>()
            .map_err(|e| format!("advisory {id}: {e}"))?;
        out.push(Advisory {
            summary: s("summary").unwrap_or_default(),
            severity: s("severity").unwrap_or_else(|| "unknown".into()),
            affected,
            fixed: s("fixed"),
            url: s("url"),
            id,
        });
    }
    Ok(out)
}

/// Advisory text for `rel` (`advisories/<owner>/<name>.json`): network (cached), or the cache offline.
fn advisory_text(base: &str, rel: &str, offline: bool) -> Result<Option<String>, String> {
    let file = toolchain::cache_dir("advisories")?.join(rel);
    if offline {
        return Ok(fs::read_to_string(&file).ok());
    }
    let text = toolchain::http_get_text(&format!("{base}advisories/{rel}"))?
        .unwrap_or_else(|| "{\"advisories\":[]}".to_string());
    if let Some(d) = file.parent() {
        let _ = fs::create_dir_all(d);
    }
    let _ = fs::write(&file, &text); // cache is best effort
    Ok(Some(text))
}

/// `dg audit`: reads dg.lock only (never builds, never runs scripts), prints matches, returns their number.
pub fn audit(root: &Path, m: &Manifest, offline: bool) -> Result<usize, String> {
    let text = fs::read_to_string(root.join("dg.lock")).unwrap_or_default();
    let locked = cdeps::parse_lock_section(&text, "deps")?;
    let versions = cdeps::parse_lock_versions(&text)?;
    let base = index_base(m)?;
    let (mut hits, mut checked) = (0, 0);
    let mut git_urls = BTreeSet::new();
    for (name, (url, _)) in &locked {
        let Some(rel) = name.strip_prefix('@') else {
            git_urls.insert(url.clone());
            checked += 1;
            continue;
        };
        let ver = versions
            .get(name)
            .ok_or_else(|| format!("dg.lock: `{name}` thiếu `version`; chạy `dg update`"))
            .and_then(|v| parse_version(v))?;
        checked += 1;
        let Some(t) = advisory_text(&base, &format!("{rel}.json"), offline)? else {
            eprintln!(
                "cảnh báo: chưa có advisories của `{name}` trong cache (bỏ --offline để tải)"
            );
            continue;
        };
        for a in parse_advisories(&t).map_err(|e| format!("advisories của `{name}`: {e}"))? {
            if a.affected.iter().any(|r| r.matches(ver)) {
                hits += 1;
                println!(
                    "{} [{}] {name} {ver}: {} (sửa ở: {})",
                    a.id,
                    a.severity,
                    a.summary,
                    a.fixed.as_deref().unwrap_or("chưa có bản sửa")
                );
            }
        }
    }
    if !git_urls.is_empty() {
        match advisory_text(&base, "git.json", offline)? {
            None => eprintln!(
                "cảnh báo: chưa có advisories của gói git trong cache (bỏ --offline để tải)"
            ),
            Some(t) => {
                for a in parse_advisories(&t).map_err(|e| format!("advisories git: {e}"))? {
                    if let Some(u) = a.url.as_ref().filter(|u| git_urls.contains(*u)) {
                        hits += 1;
                        println!("{} [{}] {u}: {}", a.id, a.severity, a.summary);
                    }
                }
            }
        }
    }
    if hits == 0 {
        println!("audit: không có lỗ hổng ({checked} gói đã kiểm)");
    } else {
        println!("audit: {hits} lỗ hổng trong {checked} gói");
    }
    Ok(hits)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn m(req: &str, v: &str) -> bool {
        parse_req(req).unwrap().matches(parse_version(v).unwrap())
    }

    #[test]
    fn index_dependency_names_are_checked() {
        let index = |dep: &str| {
            let sha = "a".repeat(64);
            parse_index(
                "@o/a",
                &format!(
                    r#"{{"versions":[{{"version":"1.0.0","url":"https://x/a.tar.gz","sha256":"{sha}","deps":{{"{dep}":"^1.0"}}}}]}}"#
                ),
            )
        };
        assert!(index("@o/b").is_ok());
        for bad in [
            "",
            "é",
            "b",
            "@o",
            "@o/",
            "@/b",
            "@o/../../b",
            "@o/b?x",
            "@o/src",
        ] {
            assert!(index(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn requirement_forms() {
        assert!(m("^1.2", "1.9.0") && !m("^1.2", "2.0.0") && !m("^1.2", "1.1.9"));
        assert!(m("1.2", "1.3.0") && !m("1.2", "2.0.0")); // bare = caret
        assert!(m("^0.2.3", "0.2.9") && !m("^0.2.3", "0.3.0"));
        assert!(m("=1.2.3", "1.2.3") && !m("=1.2.3", "1.2.4"));
        assert!(m(">=1.2, <2", "1.2.0") && !m(">=1.2, <2", "2.0.0"));
        assert!(m("~1.2.3", "1.2.9") && !m("~1.2.3", "1.3.0"));
        assert!(m(">1.2", "1.3.0") && !m(">1.2", "1.2.9"));
        assert!(
            parse_req("^x").is_err() && parse_req("").is_err() && parse_version("1.2").is_err()
        );
    }
}
