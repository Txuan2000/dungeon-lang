//! `dg.toml` (`[package]`, `[c-deps]`), `dg.lock` and the `import c` header callback
//! (DESIGN.md "Giai đoạn 3 — FFI C"). Downloading, building and translate-c go through
//! `toolchain.rs`; this module only reads/writes project files.

use crate::pkg::{self, Package};
use crate::rust_crate::{self, Crates, RustDep};
use crate::rust_dep;
use crate::script;
use crate::toolchain;
use crate::Target;
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, HashSet};
use std::fs;
use std::path::{Component, Path, PathBuf};
use toml::{Table, Value};

pub struct Manifest {
    pub name: String,
    pub version: Option<String>,
    /// `[deps]`: Dungeon packages (path or git), resolved by `pkg.rs`.
    pub deps: Vec<PkgDep>,
    /// `[registry] index = "https://…/"`: base URL of the package index (default: the Dungeon registry).
    pub registry_index: Option<String>,
    pub c_deps: Vec<CDep>,
    /// Target os the manifest was read for (passed to build scripts).
    pub os: String,
    /// `[build] script = "gen.dg"`: project-level script, permissions in `[permissions.build]`.
    pub build_script: Option<String>,
    /// `[build] verify = true`: `dg build` runs the proofs of `dg verify` first.
    pub verify: bool,
    /// `[permissions.<c-dep name | build>]` (S11): what that dep's script may do.
    pub permissions: BTreeMap<String, Perms>,
    pub host_deps: HostDeps,
    /// `timeout` / `memory` of `[permissions.<name>]` (S11), by script name.
    pub limits: BTreeMap<String, toolchain::Limits>,
    /// `run = ["git"]` of `[permissions.<name>]` (S11): bare command names `build.run` may start.
    pub runs: BTreeMap<String, Vec<String>>,
    pub rust_deps: Vec<RustDep>,
}

impl Manifest {
    pub fn crates(&self, root: &Path) -> Crates {
        Crates {
            deps: self.rust_deps.clone(),
            root: root.to_path_buf(),
        }
    }
}

/// One `[deps]` entry.
#[derive(Debug, Clone, PartialEq)]
pub struct PkgDep {
    /// `@owner/name` for a registry package, else the package name.
    pub name: String,
    pub source: PkgSource,
}

#[derive(Debug, Clone, PartialEq)]
pub enum PkgSource {
    /// Relative to the dir of the dg.toml that declares it.
    Path(String),
    /// `git` + `tag` → the host's tag archive `url`; `sha256` optionally pins it in dg.toml.
    Git { url: String, sha256: Option<String> },
    /// `"@owner/name" = "^1.2"`: a version requirement, resolved by MVS against the registry index.
    Registry { req: String },
}

/// What a build script may touch; paths are relative to the dep root.
#[derive(Debug, Default, PartialEq, Clone)]
pub struct Perms {
    pub read: Vec<String>,
    pub write: Vec<String>,
    pub env: Vec<String>,
}

/// `[host-deps]`: headers/libs of the HOST system. Using it ends cross-compiling (spec §11).
#[derive(Debug, Default, PartialEq, Clone)]
pub struct HostDeps {
    pub system: Vec<String>,
    pub include: Vec<String>,
    pub libs: Vec<String>,
    pub lib_dirs: Vec<String>,
    pub frameworks: Vec<String>,
    pub python: Option<String>,
}

const MACOS_SDKS: &[&str] = &[
    "/Library/Developer/CommandLineTools/SDKs/MacOSX.sdk",
    "/Applications/Xcode.app/Contents/Developer/Platforms/MacOSX.platform/Developer/SDKs/MacOSX.sdk",
];

fn framework_dir(sdk: &str) -> String {
    format!("{sdk}/System/Library/Frameworks")
}

impl HostDeps {
    pub fn sdk(&self) -> Option<&'static str> {
        let mut installed = MACOS_SDKS.iter().copied().filter(|p| Path::new(p).is_dir());
        installed.next().filter(|_| !self.frameworks.is_empty())
    }

    pub fn compile_flags(&self) -> Vec<String> {
        let mut flags: Vec<String> = self
            .include
            .iter()
            .flat_map(|dir| ["-idirafter".into(), dir.clone()])
            .collect();
        if let Some(sdk) = self.sdk() {
            flags.extend(["-idirafter".into(), format!("{sdk}/usr/include")]);
            flags.extend(["-iframework".into(), framework_dir(sdk)]);
        }
        flags
    }

    pub fn is_empty(&self) -> bool {
        *self == HostDeps::default()
    }
}

/// `system = [...]` names → libraries to link (headers come from the host's default dirs).
const SYSTEM_LIBS: &[(&str, &[&str])] = &[
    ("x11", &["X11"]),
    ("xrandr", &["Xrandr"]),
    ("xi", &["Xi"]),
    ("xinerama", &["Xinerama"]),
    ("xcursor", &["Xcursor"]),
    ("gl", &["GL"]),
    ("m", &["m"]),
    ("dl", &["dl"]),
    ("pthread", &["pthread"]),
    ("rt", &["rt"]),
];

#[derive(Debug, PartialEq, Clone)]
pub enum Source {
    Url { url: String, sha256: Option<String> },
    Path(String),
}

#[derive(Debug, Clone)]
pub struct CDep {
    pub name: String,
    pub source: Source,
    pub include: Vec<String>,
    pub host_flags: Vec<String>,
    pub sources: Vec<String>,
    pub defines: Vec<String>,
    pub libs: Vec<String>,
    /// `script = "gen.dg"` (relative to the dep root): run by dg before the dep is compiled.
    pub script: Option<String>,
    pub cargo: bool,
}

impl CDep {
    pub fn runs_code(&self) -> bool {
        self.script.is_some() || self.cargo
    }

    pub fn grant(&self) -> &str {
        self.name.split('/').next().unwrap_or(&self.name)
    }

    fn same_archive(&self, o: &CDep) -> bool {
        matches!((&self.source, &o.source), (Source::Url { url: a, .. }, Source::Url { url: b, .. }) if a == b)
    }

    fn same_build(&self, o: &CDep) -> bool {
        let key = |d: &CDep| {
            let lists = [&d.include, &d.sources, &d.defines, &d.libs].map(Vec::clone);
            (d.source.clone(), lists, d.script.clone(), d.cargo)
        };
        key(self) == key(o)
    }
}

const OSES: [&str; 4] = ["linux", "windows", "macos", "wasi"];

pub fn valid_name(s: &str) -> bool {
    !s.is_empty()
        && s.chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-')
}

/// Relative path that cannot leave its root: only normal components (and `.`).
pub fn safe_rel(s: &str) -> bool {
    !s.is_empty()
        && Path::new(s)
            .components()
            .all(|c| matches!(c, Component::Normal(_) | Component::CurDir))
}

fn c_ident(s: &str) -> bool {
    s.chars()
        .next()
        .is_some_and(|c| c.is_ascii_alphabetic() || c == '_')
        && s.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
}

/// `NAME` or `NAME=VALUE`; VALUE is a plain token (no spaces/quotes), S11.
fn valid_define(s: &str) -> bool {
    let (name, value) = s.split_once('=').unwrap_or((s, "x"));
    c_ident(name)
        && !value.is_empty()
        && value
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || "_.+-".contains(c))
}

fn valid_lib(s: &str) -> bool {
    s.chars().next().is_some_and(|c| c.is_ascii_alphanumeric())
        && s.chars()
            .all(|c| c.is_ascii_alphanumeric() || "_.+-".contains(c))
}

fn unknown(key: &str, ctx: &str, allowed: &str) -> String {
    format!("dg.toml: khóa `{key}` không hợp lệ trong {ctx} (chỉ cho phép: {allowed})")
}

fn table<'a>(v: &'a Value, ctx: &str) -> Result<&'a Table, String> {
    v.as_table()
        .ok_or_else(|| format!("dg.toml: {ctx} phải là một bảng"))
}

fn string(v: &Value, ctx: &str) -> Result<String, String> {
    v.as_str()
        .map(str::to_string)
        .ok_or_else(|| format!("dg.toml: `{ctx}` phải là chuỗi"))
}

/// Reads dg.toml for target os `os` (the per-os sub-tables of other oses are validated, not merged).
pub fn parse_manifest(text: &str, os: &str) -> Result<Manifest, String> {
    parse_inner(text, os, false)
}

/// The dg.toml of a dependency package: it cannot grant itself `[permissions]` (the root project
/// does, S11) and cannot use `[host-deps]`; its scripts are checked by `pkg.rs` instead.
pub fn parse_package_manifest(text: &str, os: &str) -> Result<Manifest, String> {
    parse_inner(text, os, true)
}

fn parse_inner(text: &str, os: &str, is_dep: bool) -> Result<Manifest, String> {
    let t: Table = text.parse().map_err(|e| format!("dg.toml: {e}"))?;
    let (mut name, mut version) = (None, None);
    let mut deps = vec![];
    let mut registry_index = None;
    let mut c_deps = vec![];
    let mut rust_deps: Vec<RustDep> = vec![];
    let (mut build_script, mut permissions, mut host_deps) =
        (None, BTreeMap::new(), HostDeps::default());
    let mut limits = BTreeMap::new();
    let mut runs = BTreeMap::new();
    let mut verify = false;
    for (k, v) in &t {
        match k.as_str() {
            "package" => {
                for (k, v) in table(v, "[package]")? {
                    let s = string(v, &format!("package.{k}"))?;
                    match k.as_str() {
                        "name" => name = Some(s),
                        "version" => version = Some(s),
                        _ => return Err(unknown(k, "[package]", "name, version")),
                    }
                }
            }
            "deps" => {
                for (dep, v) in table(v, "[deps]")? {
                    deps.push(parse_pkg_dep(dep, v)?);
                }
            }
            "registry" if is_dep => {
                return Err("dg.toml: gói phụ thuộc không được có [registry] (chỉ project gốc chọn index)".into())
            }
            "registry" => {
                for (k, v) in table(v, "[registry]")? {
                    match k.as_str() {
                        "index" => registry_index = Some(string(v, "registry.index")?),
                        _ => return Err(unknown(k, "[registry]", "index")),
                    }
                }
            }
            "c-deps" => {
                for (dep, v) in table(v, "[c-deps]")? {
                    c_deps.push(parse_cdep(dep, table(v, &format!("[c-deps.{dep}]"))?, os)?);
                }
            }
            "rust-deps" if is_dep => {
                return Err("dg.toml: gói phụ thuộc chưa dùng được [rust-deps]; khai báo crate đó ở project gốc".into())
            }
            "rust-deps" => {
                for (dep, v) in table(v, "[rust-deps]")? {
                    rust_deps.push(RustDep::read(dep, v)?);
                }
            }
            "build" => {
                for (k, v) in table(v, "[build]")? {
                    match k.as_str() {
                        "script" => build_script = Some(script_path(v, "build.script")?),
                        "verify" => {
                            verify = v
                                .as_bool()
                                .ok_or("dg.toml: `build.verify` phải là true hoặc false")?
                        }
                        _ => return Err(unknown(k, "[build]", "script, verify")),
                    }
                }
            }
            "permissions" if is_dep => {}
            "host-deps" if is_dep => {
                return Err("dg.toml: gói phụ thuộc không được có [host-deps]: thư viện của máy làm mất khả năng build chéo, chỉ project gốc được chọn".into())
            }
            "permissions" => {
                for (dep, v) in table(v, "[permissions]")? {
                    let (p, l, r) = parse_perms(dep, v)?;
                    runs.insert(dep.clone(), r);
                    permissions.insert(dep.clone(), p);
                    limits.insert(dep.clone(), l);
                }
            }
            "host-deps" => {
                let t = table(v, "[host-deps]")?;
                if t.is_empty() {
                    return Err(unknown(
                        "(rỗng)",
                        "dg.toml",
                        "[host-deps] cần ít nhất một khóa: system, include, libs, lib_dirs, frameworks, python",
                    ));
                }
                host_deps = parse_host_deps(t, os)?
            }
            _ => {
                return Err(unknown(
                    k,
                    "dg.toml",
                    "package, deps, registry, c-deps, rust-deps, build, permissions, host-deps",
                ))
            }
        }
    }
    let name = name.ok_or("dg.toml: thiếu `name` trong [package]")?;
    if !valid_name(&name) {
        return Err(format!(
            "dg.toml: tên gói `{name}` không hợp lệ (chỉ dùng chữ, số, `_`, `-`)"
        ));
    }
    if is_dep {
        return Ok(Manifest {
            name,
            version,
            deps,
            registry_index,
            c_deps,
            os: os.to_string(),
            build_script,
            verify,
            permissions,
            host_deps,
            limits,
            runs,
            rust_deps,
        });
    }
    // S11: a script needs an explicit grant, and a grant needs a script.
    let mut scripts: Vec<&str> = c_deps
        .iter()
        .filter(|d| d.runs_code())
        .map(|d| d.name.as_str())
        .collect();
    if build_script.is_some() {
        if c_deps.iter().any(|d| d.name == "build") {
            return Err("dg.toml: tên c-dep `build` dành riêng cho [build]".into());
        }
        scripts.push("build");
    }
    for n in &scripts {
        if !permissions.contains_key(*n) {
            return Err(format!(
                "dg.toml: `{n}` có script nhưng thiếu [permissions.{n}]: gói chạy script lúc build phải được cấp quyền (S11)"
            ));
        }
    }
    let named = |n: &str| {
        let other = deps.iter().any(|d| d.name == n) || c_deps.iter().any(|d| d.name == n);
        other || scripts.contains(&n)
    };
    if let Some(d) = rust_deps.iter().find(|d| named(&d.name)) {
        return Err(format!(
            "dg.toml: `{}` trong [rust-deps] trùng tên với một mục của [deps], [c-deps] hoặc với [build], nên [permissions] sẽ cấp quyền cho cả hai; giữ một chỗ",
            d.name
        ));
    }
    scripts.extend(rust_deps.iter().map(|d| d.name.as_str()));
    if let Some(n) = permissions
        .keys()
        .find(|k| !scripts.contains(&k.as_str()) && deps.is_empty())
    {
        return Err(format!(
            "dg.toml: [permissions.{n}] không ứng với c-dep nào có `script` hay `cargo`, crate nào trong [rust-deps] (hoặc [build])"
        ));
    }
    let m = Manifest {
        name,
        version,
        deps,
        registry_index,
        c_deps,
        os: os.to_string(),
        build_script,
        verify,
        permissions,
        host_deps,
        limits,
        runs,
        rust_deps,
    };
    rust_crate::check_grants(&m)?;
    Ok(m)
}

fn script_path(v: &Value, ctx: &str) -> Result<String, String> {
    let s = string(v, ctx)?;
    if !safe_rel(&s) || !crate::source::is_source(&s) {
        return Err(format!(
            "dg.toml: `{ctx}` phải là đường dẫn tương đối tới file .dg, không chứa `..`"
        ));
    }
    Ok(s)
}

fn str_list(v: &Value, ctx: &str, ok: fn(&str) -> bool, what: &str) -> Result<Vec<String>, String> {
    let arr = v
        .as_array()
        .ok_or_else(|| format!("dg.toml: {ctx} phải là danh sách chuỗi"))?;
    arr.iter()
        .map(|i| match i.as_str() {
            Some(s) if ok(s) => Ok(s.to_string()),
            Some(s) => Err(format!(
                "dg.toml: {ctx} có giá trị không hợp lệ `{s}` ({what})"
            )),
            None => Err(format!("dg.toml: {ctx} phải là danh sách chuỗi")),
        })
        .collect()
}

type Parsed = (Perms, toolchain::Limits, Vec<String>);

fn parse_perms(dep: &str, v: &Value) -> Result<Parsed, String> {
    let ctx = format!("[permissions.{dep}]");
    let mut p = Perms::default();
    let mut run = vec![];
    let mut l = toolchain::Limits {
        timeout_s: DEFAULT_TIMEOUT_S,
        memory_mb: DEFAULT_MEMORY_MB,
    };
    for (k, v) in table(v, &ctx)? {
        let c = format!("{ctx}: `{k}`");
        match k.as_str() {
            "read" => p.read = str_list(v, &c, safe_rel, "đường dẫn tương đối, không `..`")?,
            "write" => p.write = str_list(v, &c, safe_rel, "đường dẫn tương đối, không `..`")?,
            "env" => p.env = str_list(v, &c, c_ident, "tên biến môi trường")?,
            "run" => {
                run = str_list(
                    v,
                    &c,
                    valid_lib,
                    "tên lệnh trần như `git`, không có đường dẫn",
                )?
            }
            "timeout" => l.timeout_s = limit(v, &c, "giây")?,
            "memory" => l.memory_mb = limit(v, &c, "MB")?,
            _ => return Err(unknown(k, &ctx, "read, write, env, run, timeout, memory")),
        }
    }
    Ok((p, l, run))
}

/// Default limits of a build script process; `[permissions.x] timeout = <s>`, `memory = <MB>` override.
const DEFAULT_TIMEOUT_S: u64 = 60;
const DEFAULT_MEMORY_MB: u64 = 1024;

fn limit(v: &Value, ctx: &str, unit: &str) -> Result<u64, String> {
    match v.as_integer() {
        Some(n) if (1..=1_000_000).contains(&n) => Ok(n as u64),
        _ => Err(format!("dg.toml: {ctx} phải là số nguyên dương ({unit})")),
    }
}

/// A host path: absolute, no control characters.
fn host_path(s: &str) -> bool {
    (s.starts_with('/') || Path::new(s).is_absolute()) && !s.chars().any(char::is_control)
}

fn parse_host_deps(t: &Table, os: &str) -> Result<HostDeps, String> {
    let mut h = HostDeps::default();
    // `[host-deps.linux]` etc.: validated always, merged only for the target os (like c-deps).
    let (common, per_os): (Vec<_>, Vec<_>) =
        t.iter().partition(|(k, _)| !OSES.contains(&k.as_str()));
    for (k, v) in common.into_iter().chain(per_os) {
        let c = format!("[host-deps]: `{k}`");
        match k.as_str() {
            o if OSES.contains(&o) => {
                let sub = parse_host_deps(table(v, &format!("[host-deps.{o}]"))?, "")?;
                if o == os {
                    h.system.extend(sub.system);
                    h.include.extend(sub.include);
                    h.libs.extend(sub.libs);
                    h.lib_dirs.extend(sub.lib_dirs);
                    h.frameworks.extend(sub.frameworks);
                    h.python = sub.python.or(h.python);
                }
            }
            "system" => {
                let names: Vec<_> = SYSTEM_LIBS.iter().map(|(n, _)| *n).collect();
                h.system = str_list(v, &c, |s| SYSTEM_LIBS.iter().any(|(n, _)| *n == s), "")
                    .map_err(|e| format!("{e}; tên hợp lệ: {}", names.join(", ")))?
            }
            "include" => h.include = str_list(v, &c, host_path, "đường dẫn tuyệt đối của host")?,
            "lib_dirs" => h.lib_dirs = str_list(v, &c, host_path, "đường dẫn tuyệt đối của host")?,
            "libs" => h.libs = str_list(v, &c, valid_lib, "chỉ tên thư viện, vd. `X11`")?,
            "frameworks" => {
                h.frameworks = str_list(v, &c, valid_lib, "chỉ tên framework, vd. `Cocoa`")?
            }
            "python" => {
                let p = string(v, "host-deps.python")?;
                let bare =
                    !p.is_empty() && p.chars().all(|c| c.is_ascii_alphanumeric() || c == '.');
                if !bare && !host_path(&p) {
                    return Err(format!(
                        "dg.toml: {c} phải là tên lệnh (vd. \"python3\") hoặc đường dẫn tuyệt đối tới trình thông dịch"
                    ));
                }
                h.python = Some(p)
            }
            _ => {
                return Err(unknown(
                    k,
                    "[host-deps]",
                    "system, include, libs, lib_dirs, frameworks, python",
                ))
            }
        }
    }
    Ok(h)
}

/// Build/run/test for `target`: `[host-deps]` ties the project to the machine running dg.
/// Warns once per build; refuses a target other than `host`.
pub fn check_host_deps(m: &Manifest, target: &str, host: &str) -> Result<(), String> {
    if m.host_deps.is_empty() {
        return Ok(());
    }
    if target != host {
        return Err(format!(
            "project dùng [host-deps]: không còn cross-compile được (target `{target}` khác host `{host}`)"
        ));
    }
    if !m.host_deps.frameworks.is_empty() && m.host_deps.sdk().is_none() {
        return Err(
            "[host-deps]: `frameworks` cần SDK của macOS; cài bằng `xcode-select --install`".into(),
        );
    }
    eprintln!("cảnh báo: project dùng [host-deps]: không còn cross-compile được");
    if m.host_deps.python.is_some() {
        eprintln!("cảnh báo: project gọi Python: mã Python và thư viện C của nó nằm ngoài bảo đảm an toàn bộ nhớ của Dungeon");
    }
    Ok(())
}

pub fn is_registry_name(name: &str) -> bool {
    name.strip_prefix('@')
        .and_then(|full| full.split_once('/'))
        .is_some_and(|(owner, n)| valid_name(owner) && valid_name(n) && n != "src")
}

fn parse_pkg_dep(name: &str, v: &Value) -> Result<PkgDep, String> {
    let ctx = format!("[deps.{name}]");
    if name.starts_with('@') {
        let req = v.as_str().filter(|_| is_registry_name(name));
        let Some(req) = req else {
            return Err(format!(
                "dg.toml: {ctx}: gói registry viết `\"@chủ/tên\" = \"^1.2\"` (chủ, tên: chữ, số, `_`, `-`)"
            ));
        };
        crate::registry::parse_req(req).map_err(|e| format!("dg.toml: {ctx}: {e}"))?;
        return Ok(PkgDep {
            name: name.to_string(),
            source: PkgSource::Registry {
                req: req.to_string(),
            },
        });
    }
    if !valid_name(name) || name == "src" {
        return Err(format!(
            "dg.toml: tên gói `{name}` không hợp lệ trong [deps]"
        ));
    }
    let Some(t) = v.as_table() else {
        return Err(format!(
            "dg.toml: {ctx}: gói từ registry phải có tên \"@chủ/tên\" (registry chưa có gói không namespace); \
             còn lại chỉ hỗ trợ `{{ path = \"...\" }}`, `{{ git = \"https://...\", tag = \"...\" }}` hoặc `{{ url = \"https://....tar.gz\" }}`"
        ));
    };
    let (mut path, mut git, mut tag, mut url, mut sha) = (None, None, None, None, None);
    for (k, v) in t {
        let s = string(v, &format!("deps.{name}.{k}"))?;
        match k.as_str() {
            "path" => path = Some(s),
            "git" => git = Some(s),
            "tag" => tag = Some(s),
            "url" => url = Some(s),
            "sha256" => sha = Some(s.to_lowercase()),
            _ => return Err(unknown(k, &ctx, "path, git, tag, url, sha256")),
        }
    }
    if sha.as_ref().is_some_and(|s| !is_sha256(s)) {
        return Err(format!("dg.toml: {ctx}: `sha256` phải là 64 ký tự hex"));
    }
    let source = match (path, git, tag, url) {
        (Some(p), None, None, None) if sha.is_none() => {
            if p.is_empty() || p.starts_with(['/', '\\']) || Path::new(&p).is_absolute() {
                return Err(format!(
                    "dg.toml: {ctx}: `path` phải là đường dẫn tương đối (vd. \"../util\")"
                ));
            }
            PkgSource::Path(p)
        }
        (None, None, None, Some(url)) => {
            if !url.starts_with("https://") || !(url.ends_with(".tar.gz") || url.ends_with(".tgz"))
            {
                return Err(format!(
                    "dg.toml: {ctx}: `url` phải là địa chỉ https:// của file .tar.gz hoặc .tgz"
                ));
            }
            PkgSource::Git { url, sha256: sha }
        }
        (None, Some(g), Some(t), None) => {
            let url = git_archive(&g, &t).ok_or_else(|| {
                format!(
                    "dg.toml: {ctx}: `git` chỉ hỗ trợ https://(github.com|gitlab.com|codeberg.org|git.sr.ht)/<chủ>/<repo> (nơi khác dùng `url`) và `tag` chỉ gồm chữ, số, `.`, `_`, `-`"
                )
            })?;
            PkgSource::Git { url, sha256: sha }
        }
        _ => {
            return Err(format!(
                "dg.toml: {ctx}: cần đúng một trong `path`, `git` + `tag` hoặc `url`"
            ))
        }
    };
    Ok(PkgDep {
        name: name.to_string(),
        source,
    })
}

fn parse_cdep(name: &str, t: &Table, os: &str) -> Result<CDep, String> {
    let ctx = format!("[c-deps.{name}]");
    if !valid_name(name) {
        return Err(format!("dg.toml: tên c-dep `{name}` không hợp lệ"));
    }
    let mut d = empty_dep(name);
    let (mut url, mut sha, mut path, mut git, mut tag) = (None, None, None, None, None);
    // Common keys first, then the os sub-tables, so their lists append after the common ones.
    let (common, per_os): (Vec<_>, Vec<_>) =
        t.iter().partition(|(k, _)| !OSES.contains(&k.as_str()));
    for (k, v) in common.into_iter().chain(per_os) {
        match k.as_str() {
            "url" => url = Some(string(v, &format!("c-deps.{name}.url"))?),
            "sha256" => sha = Some(string(v, &format!("c-deps.{name}.sha256"))?.to_lowercase()),
            "path" => path = Some(string(v, &format!("c-deps.{name}.path"))?),
            "git" => git = Some(string(v, &format!("c-deps.{name}.git"))?),
            "tag" => tag = Some(string(v, &format!("c-deps.{name}.tag"))?),
            "script" => d.script = Some(script_path(v, &format!("c-deps.{name}.script"))?),
            "cargo" => {
                d.cargo = v
                    .as_bool()
                    .ok_or_else(|| format!("dg.toml: {ctx}: `cargo` phải là true hoặc false"))?
            }
            o if OSES.contains(&o) => {
                let sub_ctx = format!("[c-deps.{name}.{o}]");
                let mut sub = empty_dep(name);
                for (k, v) in table(v, &sub_ctx)? {
                    add_list(&mut sub, k, v, &sub_ctx)?;
                }
                if o == os {
                    d.include.extend(sub.include);
                    d.sources.extend(sub.sources);
                    d.defines.extend(sub.defines);
                    d.libs.extend(sub.libs);
                }
            }
            _ => add_list(&mut d, k, v, &ctx)?,
        }
    }
    if d.cargo {
        let libs = crate::rust_dep::system_libs(os);
        d.libs.extend(libs.iter().map(|l| l.to_string()));
    }
    let url = match (url, git, tag) {
        (u, None, None) => u,
        (None, Some(g), Some(t)) => Some(git_archive(&g, &t).ok_or_else(|| {
            format!(
                "dg.toml: {ctx}: `git` chỉ hỗ trợ https://(github.com|gitlab.com|codeberg.org|git.sr.ht)/<chủ>/<repo> (nơi khác dùng `url`) và `tag` chỉ gồm chữ, số, `.`, `_`, `-`"
            )
        })?),
        _ => {
            return Err(format!(
                "dg.toml: {ctx}: `git` cần đi kèm `tag` và không dùng cùng `url`"
            ))
        }
    };
    d.source = match (url, path) {
        (Some(url), None) => {
            let path_part = url.split(['?', '#']).next().unwrap_or("");
            if !url.starts_with("https://") {
                return Err(format!("dg.toml: {ctx}: `url` phải dùng https://"));
            }
            if ![".tar.gz", ".tgz", ".zip"]
                .iter()
                .any(|e| path_part.ends_with(e))
            {
                return Err(format!(
                    "dg.toml: {ctx}: `url` phải trỏ tới file .tar.gz, .tgz hoặc .zip"
                ));
            }
            if let Some(s) = &sha {
                if !is_sha256(s) {
                    return Err(format!("dg.toml: {ctx}: `sha256` phải là 64 ký tự hex"));
                }
            }
            Source::Url { url, sha256: sha }
        }
        (None, Some(p)) => {
            if sha.is_some() {
                return Err(format!("dg.toml: {ctx}: `sha256` chỉ dùng với `url`"));
            }
            if !safe_rel(&p) {
                return Err(format!(
                    "dg.toml: {ctx}: `path` phải là đường dẫn tương đối nằm trong project"
                ));
            }
            Source::Path(p)
        }
        _ => {
            return Err(format!(
                "dg.toml: {ctx}: cần đúng một trong `url` hoặc `path`"
            ))
        }
    };
    Ok(d)
}

/// `git = "https://<host>/o/r"` + `tag = "x"` → the host's tag tarball URL. Hosts: github.com,
/// gitlab.com, codeberg.org, git.sr.ht (owner `~user`); any other host → None.
fn git_archive(git: &str, tag: &str) -> Option<String> {
    let rest = git.strip_prefix("https://")?;
    let (host, repo) = rest.split_once('/')?;
    let repo = repo.trim_end_matches('/').trim_end_matches(".git");
    let token = |s: &str| {
        !s.is_empty()
            && !s.starts_with('.')
            && s.chars()
                .all(|c| c.is_ascii_alphanumeric() || "._-".contains(c))
    };
    let (owner, name) = repo.split_once('/')?;
    let o = if host == "git.sr.ht" {
        owner.strip_prefix('~')?
    } else {
        owner
    };
    if !(token(o) && token(name) && token(tag) && !tag.contains("..")) {
        return None;
    }
    Some(match host {
        "github.com" => format!("https://{host}/{owner}/{name}/archive/refs/tags/{tag}.tar.gz"),
        "gitlab.com" => {
            format!("https://{host}/{owner}/{name}/-/archive/{tag}/{name}-{tag}.tar.gz")
        }
        "codeberg.org" | "git.sr.ht" => {
            format!("https://{host}/{owner}/{name}/archive/{tag}.tar.gz")
        }
        _ => return None,
    })
}

fn empty_dep(name: &str) -> CDep {
    CDep {
        name: name.to_string(),
        source: Source::Path(String::new()),
        include: vec![],
        host_flags: vec![],
        sources: vec![],
        defines: vec![],
        libs: vec![],
        script: None,
        cargo: false,
    }
}

fn add_list(d: &mut CDep, key: &str, v: &Value, ctx: &str) -> Result<(), String> {
    let (list, check, what): (&mut Vec<String>, fn(&str) -> bool, &str) =
        match key {
            "include" => (
                &mut d.include,
                safe_rel,
                "đường dẫn tương đối không chứa `..`",
            ),
            "sources" => (
                &mut d.sources,
                safe_rel,
                "đường dẫn tương đối không chứa `..`",
            ),
            "defines" => (&mut d.defines, valid_define, "NAME hoặc NAME=VALUE"),
            "libs" => (&mut d.libs, valid_lib, "chỉ tên thư viện, vd. `gdi32`"),
            _ => return Err(unknown(
                key,
                ctx,
                "url, sha256, git, tag, path, script, cargo, include, sources, defines, libs, linux, windows, macos, wasi",
            )),
        };
    let arr = v
        .as_array()
        .ok_or_else(|| format!("dg.toml: {ctx}: `{key}` phải là danh sách chuỗi"))?;
    for item in arr {
        let s = item
            .as_str()
            .ok_or_else(|| format!("dg.toml: {ctx}: `{key}` phải là danh sách chuỗi"))?;
        if !check(s) {
            return Err(format!(
                "dg.toml: {ctx}: `{key}` có giá trị không hợp lệ `{s}` ({what})"
            ));
        }
        list.push(s.to_string());
    }
    Ok(())
}

/// dg.lock: c-dep name → (url, sha256).
pub type Lock = BTreeMap<String, (String, String)>;

pub fn is_sha256(s: &str) -> bool {
    s.len() == 64 && s.bytes().all(|b| b.is_ascii_hexdigit())
}

pub fn parse_lock(text: &str) -> Result<Lock, String> {
    parse_lock_section(text, "c-deps")
}

/// One section of dg.lock: `c-deps` (C sources) or `deps` (Dungeon packages), same entry shape.
pub fn parse_lock_section(text: &str, section: &str) -> Result<Lock, String> {
    let t: Table = text.parse().map_err(|e| format!("dg.lock: {e}"))?;
    let mut lock = Lock::new();
    let Some(deps) = t.get(section) else {
        return Ok(lock);
    };
    let bad = || "dg.lock bị hỏng; xóa file và build lại để tạo lại".to_string();
    for (name, v) in deps.as_table().ok_or_else(bad)? {
        let field = |k: &str| v.get(k).and_then(Value::as_str).map(str::to_string);
        let (Some(url), Some(sha)) = (field("url"), field("sha256")) else {
            return Err(bad());
        };
        if !is_sha256(&sha) {
            return Err(bad());
        }
        lock.insert(name.clone(), (url, sha));
    }
    Ok(lock)
}

#[cfg(test)]
pub fn render_lock(lock: &Lock) -> String {
    render_locks(lock, &Lock::new())
}

/// dg.lock text: `[c-deps.*]` then `[deps.*]`, each sorted by name.
pub fn render_locks(c_deps: &Lock, deps: &Lock) -> String {
    render_locks_v(c_deps, deps, &BTreeMap::new())
}

/// `version` of registry entries in `[deps.*]` (name → version).
pub fn parse_lock_versions(text: &str) -> Result<BTreeMap<String, String>, String> {
    let t: Table = text.parse().map_err(|e| format!("dg.lock: {e}"))?;
    let mut out = BTreeMap::new();
    for (name, v) in t
        .get("deps")
        .and_then(Value::as_table)
        .into_iter()
        .flatten()
    {
        if let Some(ver) = v.get("version").and_then(Value::as_str) {
            out.insert(name.clone(), ver.to_string());
        }
    }
    Ok(out)
}

/// Like `render_locks`, with a `version` line for the `[deps.*]` entries listed in `versions`.
pub fn render_locks_v(c_deps: &Lock, deps: &Lock, versions: &BTreeMap<String, String>) -> String {
    let mut s = String::from("# dg.lock — sinh tự động bởi dg, đừng sửa tay.\n");
    for (section, lock) in [("c-deps", c_deps), ("deps", deps)] {
        for (name, (url, sha)) in lock {
            let key = if name.contains('/') {
                format!("\"{name}\"")
            } else {
                name.clone()
            };
            s += &format!("\n[{section}.{key}]\n");
            if let Some(v) = versions.get(name).filter(|_| section == "deps") {
                s += &format!("version = {}\n", Value::from(v.as_str()));
            }
            s += &format!(
                "url = {}\nsha256 = {}\n",
                Value::from(url.as_str()),
                Value::from(sha.as_str())
            );
        }
    }
    s
}

/// Records a url dep with a known hash in `<root>/dg.lock` (`dg add`); no download.
pub fn lock_dep(root: &Path, dep: &CDep) -> Result<(), String> {
    let Source::Url {
        url,
        sha256: Some(sha),
    } = &dep.source
    else {
        return Ok(());
    };
    let path = root.join("dg.lock");
    let text = fs::read_to_string(&path).unwrap_or_default();
    let mut lock = parse_lock(&text)?;
    lock.insert(dep.name.clone(), (url.clone(), sha.clone()));
    fs::write(
        &path,
        render_locks(&lock, &parse_lock_section(&text, "deps")?),
    )
    .map_err(|e| format!("không ghi được dg.lock: {e}"))
}

/// `dg add`: built-in c-deps, as the exact dg.toml text appended (name, table).
pub const CATALOG: &[(&str, &str)] = &[
    (
        "raylib",
        r#"# raylib 5.5, bản desktop (GLFW). Đã build và chạy thật trên windows-x64 và linux-x64-gnu (X11); trên macOS mới kiểm tới bước mở cửa sổ.
[c-deps.raylib]
url = "https://github.com/raysan5/raylib/archive/refs/tags/5.5.tar.gz"
sha256 = "aea98ecf5bc5c5e0b789a76de0083a21a70457050ea4cc2aec7566935f5e258e"
include = ["src", "src/external/glfw/include"]
sources = [
    "src/rcore.c",
    "src/rshapes.c",
    "src/rtextures.c",
    "src/rtext.c",
    "src/rmodels.c",
    "src/raudio.c",
    "src/utils.c",
]
defines = ["PLATFORM_DESKTOP", "GRAPHICS_API_OPENGL_33", "_GNU_SOURCE", "GL_SILENCE_DEPRECATION=199309L"]

[c-deps.raylib.windows]
sources = ["src/rglfw.c"]
libs = ["opengl32", "gdi32", "winmm"]

# Linux (X11): rglfw.c dùng header X11/GL của máy host nên cần `[host-deps]` và target glibc:
#   dg build --target linux-x64-gnu     (chạy trên chính máy Linux đó, vd. WSL; không cross-compile được)
# Đường dẫn dưới đây là của Debian/Ubuntu x64; Fedora/Arch (`/usr/lib64`, `/usr/lib`) phải sửa `lib_dirs`.
[c-deps.raylib.linux]
sources = ["src/rglfw.c"]
defines = ["_GLFW_X11"]

[host-deps.linux]
system = ["x11", "xrandr", "xi", "xinerama", "xcursor", "gl", "m", "dl", "pthread", "rt"]
include = ["/usr/include"]
lib_dirs = ["/usr/lib/x86_64-linux-gnu"]

[c-deps.raylib.macos]
sources = [
    "src/external/glfw/src/context.c",
    "src/external/glfw/src/init.c",
    "src/external/glfw/src/input.c",
    "src/external/glfw/src/monitor.c",
    "src/external/glfw/src/platform.c",
    "src/external/glfw/src/vulkan.c",
    "src/external/glfw/src/window.c",
    "src/external/glfw/src/cocoa_init.m",
    "src/external/glfw/src/cocoa_joystick.m",
    "src/external/glfw/src/cocoa_monitor.m",
    "src/external/glfw/src/cocoa_time.c",
    "src/external/glfw/src/cocoa_window.m",
    "src/external/glfw/src/posix_module.c",
    "src/external/glfw/src/posix_thread.c",
    "src/external/glfw/src/nsgl_context.m",
    "src/external/glfw/src/egl_context.c",
    "src/external/glfw/src/osmesa_context.c",
    "src/external/glfw/src/null_init.c",
    "src/external/glfw/src/null_joystick.c",
    "src/external/glfw/src/null_monitor.c",
    "src/external/glfw/src/null_window.c",
]
defines = ["_GLFW_COCOA"]

[host-deps.macos]
frameworks = ["Cocoa", "IOKit", "CoreFoundation", "CoreVideo", "OpenGL"]
"#,
    ),
    (
        "sqlite",
        r#"# SQLite 3.54.1 (amalgamation). import c "sqlite3.h"
[c-deps.sqlite]
url = "https://sqlite.org/2026/sqlite-amalgamation-3540100.zip"
sha256 = "0a9c8e34352dad46006aa82836d5383bff9dc6bc9ce5a60553c05aa30e6ad1f9"
include = ["."]
sources = ["sqlite3.c"]
defines = ["SQLITE_OMIT_LOAD_EXTENSION", "SQLITE_ENABLE_FTS5"]
"#,
    ),
];

/// The hash a url dep must have: manifest wins, else the lock entry for the same url.
fn expected_sha(
    dep: &CDep,
    url: &str,
    manifest_sha: &Option<String>,
    lock: &Lock,
) -> Option<String> {
    manifest_sha.clone().or_else(|| {
        lock.get(&dep.name)
            .filter(|(u, _)| u == url)
            .map(|(_, s)| s.clone())
    })
}

/// A c-dep with its source tree on disk.
pub struct Resolved {
    pub dep: CDep,
    pub root: PathBuf,
    /// Archive sha256 (url deps) or a hash of every file under the dir (path deps); part of object keys.
    pub id: String,
    pub build_dir: PathBuf,
}

fn is_duplicate<'a>(mut have: impl Iterator<Item = &'a CDep>, dep: &CDep) -> Result<bool, String> {
    let Some(same) = have.find(|d| d.same_archive(dep)) else {
        return Ok(false);
    };
    if same.same_build(dep) {
        return Ok(true);
    }
    Err(format!(
        "c-dep `{}` và `{}` dùng cùng một nguồn nhưng cấu hình khác nhau (sources, include, defines, libs, script): \
         mỗi thư viện C chỉ được biên dịch một lần, hãy khai báo giống nhau",
        same.name, dep.name
    ))
}

/// Makes every c-dep's sources available: downloads (S10: verify, lock, TOFU) unless `offline`,
/// where a url dep must already be in the cache. Updates `<root>/dg.lock` when not offline.
pub fn resolve(
    m: &Manifest,
    root: &Path,
    pkgs: &[Package],
    offline: bool,
) -> Result<Vec<Resolved>, String> {
    let lock_path = root.join("dg.lock");
    let old_text = fs::read_to_string(&lock_path).unwrap_or_default();
    let old = parse_lock(&old_text)?;
    let mut lock = Lock::new();
    let mut out: Vec<Resolved> = vec![];
    if let (Some(s), false) = (&m.build_script, offline) {
        script::run(&script::Job::new("build", "build", s, root, m)?)?;
    }
    let own = m.c_deps.iter().map(|d| (root, d));
    let of_pkgs = pkgs
        .iter()
        .flat_map(|p| p.c_deps.iter().map(|d| (p.dir.as_path(), d)));
    for (base, dep) in own.chain(of_pkgs) {
        if is_duplicate(out.iter().map(|r| &r.dep), dep)? {
            continue;
        }
        let (dir, id) = match &dep.source {
            Source::Path(p) => {
                let dir = base.join(p);
                if !dir.is_dir() {
                    return Err(format!("c-dep `{}`: không thấy thư mục `{p}`", dep.name));
                }
                if !offline {
                    run_dep_script(m, dep, &dir)?; // before hashing: its outputs are part of the key
                }
                let id = if dep.cargo && dep.sources.is_empty() {
                    String::new()
                } else {
                    hash_c_tree(&dir)?
                };
                (dir, id)
            }
            Source::Url { url, sha256 } => {
                let expected = expected_sha(dep, url, sha256, &old);
                if offline {
                    let sha = expected.ok_or_else(|| {
                        format!("c-dep `{}` chưa được tải; chạy `dg build` trước", dep.name)
                    })?;
                    let dir = toolchain::src_cache_dir(&sha)?;
                    if !dir.is_dir() {
                        return Err(format!(
                            "c-dep `{}` chưa được tải; chạy `dg build` trước",
                            dep.name
                        ));
                    }
                    (dir, sha)
                } else {
                    if expected.is_none() {
                        eprintln!(
                            "cảnh báo: c-dep `{}` không có sha256 trong dg.toml hay dg.lock; \
                             tin lần đầu (TOFU) và ghi hash vào dg.lock",
                            dep.name
                        );
                    }
                    let (dir, sha) = toolchain::fetch_source(url, expected.as_deref())?;
                    lock.insert(dep.name.clone(), (url.clone(), sha.clone()));
                    (dir, sha)
                }
            }
        };
        // A script on a url dep writes into a per-project copy of the sources (never the shared
        // source cache); the id covers the script and everything it generated.
        let (dir, id) = match (&dep.script, &dep.source) {
            (Some(s), Source::Url { .. }) => {
                let staged = root.join("build").join("c-deps").join(format!(
                    "{}-{}",
                    dep.name,
                    &id[..id.len().min(12)]
                ));
                if !offline {
                    stage_tree(&dir, &staged)?;
                    run_dep_script(m, dep, &staged)?;
                }
                if staged.is_dir() {
                    let src = fs::read(staged.join(s)).unwrap_or_default();
                    let tree = hash_c_tree(&staged)?;
                    let id = toolchain::hex(&Sha256::digest(
                        [id.as_bytes(), &[0], &src, &[0], tree.as_bytes()].concat(),
                    ));
                    (staged, id)
                } else {
                    (dir, id) // offline (LSP) and not built yet: the pristine archive
                }
            }
            _ => (dir, id),
        };
        let mut dep = dep.clone();
        if dep.cargo {
            if !offline {
                rust_dep::check_grant(m, &dep)?;
                rust_dep::write_header(m, root, &dep, &dir)?;
            }
            let made = rust_dep::header_dir(root, &dep);
            dep.include.push(made.to_string_lossy().into_owned());
        }
        out.push(Resolved {
            dep,
            root: dir,
            id,
            build_dir: root.join("build").join("rust").join("target"),
        });
    }
    if !offline && lock != old {
        let pkgs = parse_lock_section(&old_text, "deps")?; // owned by pkg.rs: keep
        fs::write(&lock_path, render_locks(&lock, &pkgs))
            .map_err(|e| format!("không ghi được dg.lock: {e}"))?;
    }
    Ok(out)
}

#[cfg(unix)]
fn make_writable(file: &Path) -> std::io::Result<()> {
    use std::os::unix::fs::PermissionsExt;
    let mode = fs::metadata(file)?.permissions().mode();
    fs::set_permissions(file, fs::Permissions::from_mode(mode | 0o200))
}

#[cfg(not(unix))]
fn make_writable(file: &Path) -> std::io::Result<()> {
    let mut perm = fs::metadata(file)?.permissions();
    #[allow(clippy::permissions_set_readonly_false)]
    perm.set_readonly(false);
    fs::set_permissions(file, perm)
}

pub fn stage_tree(src: &Path, dst: &Path) -> Result<(), String> {
    fn copy(src: &Path, dst: &Path) -> std::io::Result<()> {
        fs::create_dir_all(dst)?;
        for e in fs::read_dir(src)? {
            let e = e?;
            let to = dst.join(e.file_name());
            if e.file_type()?.is_dir() {
                copy(&e.path(), &to)?;
            } else {
                fs::copy(e.path(), &to)?;
                make_writable(&to)?;
            }
        }
        Ok(())
    }
    let _ = fs::remove_dir_all(dst);
    copy(src, dst).map_err(|e| {
        format!(
            "không chép được {} sang {}: {e}",
            src.display(),
            dst.display()
        )
    })
}

/// Runs the dep's `script` (if any) with its `[permissions.<dep>]` grant.
fn run_dep_script(m: &Manifest, dep: &CDep, dir: &Path) -> Result<(), String> {
    match &dep.script {
        Some(s) => script::run(&script::Job::new(&dep.name, dep.grant(), s, dir, m)?),
        None => Ok(()),
    }
}

/// What `import c` sees and what the final link needs.
pub struct CEnv {
    pub include: Vec<PathBuf>,
    pub defines: Vec<String>,
    pub libs: Vec<String>,
    /// `-L` dirs, only from `[host-deps]`.
    pub lib_dirs: Vec<PathBuf>,
    /// The `[host-deps]` entries of `include` (flagged `-idirafter`).
    pub host_include: Vec<PathBuf>,
    pub frameworks: Vec<String>,
    pub python: Option<String>,
    pub rust: Crates,
}

pub use dg_front::{CPP_BINDING, RUST_BINDING};

pub fn is_cpp(source: &str) -> bool {
    [".cpp", ".cc", ".cxx"].iter().any(|e| source.ends_with(e))
}

impl CEnv {
    /// `base`: dir of the main file (single-file mode) or the project root.
    pub fn new(base: &Path, deps: &[Resolved]) -> CEnv {
        let mut env = CEnv {
            include: vec![base.to_path_buf()],
            defines: vec![],
            libs: vec![],
            lib_dirs: vec![],
            host_include: vec![],
            frameworks: vec![],
            python: None,
            rust: Crates::default(),
        };
        for r in deps {
            env.include
                .extend(r.dep.include.iter().map(|i| r.root.join(i)));
            env.defines.extend(r.dep.defines.iter().cloned());
            env.libs.extend(r.dep.libs.iter().cloned());
        }
        if deps.iter().any(|r| r.dep.sources.iter().any(|s| is_cpp(s))) {
            env.libs.push("c++".to_string());
        }
        env
    }

    /// `-I` flags; the `[host-deps]` dirs as `-idirafter` (after zig's own libc headers).
    pub fn include_args(&self) -> Vec<String> {
        let mut a = vec![];
        for i in &self.include {
            if self.host_include.contains(i) {
                a.extend(["-idirafter".to_string(), i.display().to_string()]);
            } else {
                a.push(format!("-I{}", i.display()));
            }
        }
        a
    }

    pub fn link_args(&self) -> Vec<String> {
        let dirs = self.lib_dirs.iter().map(|d| format!("-L{}", d.display()));
        let libs = self.libs.iter().map(|l| format!("-l{l}"));
        dirs.chain(libs)
            .chain(self.frameworks.iter().cloned())
            .collect()
    }

    /// Adds the host's headers and libraries from `[host-deps]` (spec §11).
    pub fn with_host(mut self, h: &HostDeps) -> CEnv {
        self.add_host(h);
        self
    }

    pub fn add_host(&mut self, h: &HostDeps) {
        for i in h.include.iter().map(PathBuf::from) {
            if !self.include.contains(&i) {
                self.include.push(i.clone());
                self.host_include.push(i);
            }
        }
        self.lib_dirs.extend(h.lib_dirs.iter().map(PathBuf::from));
        if let Some(sdk) = h.sdk() {
            self.lib_dirs.push(Path::new(sdk).join("usr/lib"));
            self.frameworks.push(format!("-F{}", framework_dir(sdk)));
            for name in &h.frameworks {
                self.frameworks.extend(["-framework".into(), name.clone()]);
            }
        }
        self.libs.extend(h.libs.iter().cloned());
        for s in &h.system {
            let libs = SYSTEM_LIBS
                .iter()
                .find(|(n, _)| n == s)
                .map_or(&[][..], |(_, l)| l);
            self.libs.extend(libs.iter().map(|l| l.to_string()));
        }
    }
}

pub fn is_c_name(header: &str) -> bool {
    safe_rel(header)
        && header
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || "_-./".contains(c))
}

pub fn c_type_bits(target: &Target) -> (u32, u32) {
    let long = if matches!(target.os, "windows" | "wasi") {
        32
    } else {
        64
    };
    (long, if target.arch == "wasm32" { 32 } else { 64 })
}

/// `import c "<header>"`: translate-c the header and the empty baseline, then dg-cbind.
/// `download`: allowed to install zig (false in the LSP).
pub fn binding(
    env: &CEnv,
    target: &Target,
    header: &str,
    download: bool,
) -> Result<dg_cbind::Binding, String> {
    if let Some(dep) = env.rust.direct(header) {
        return rust_crate::binding(env, target, dep, download);
    }
    if let Some(name) = header.strip_suffix(RUST_BINDING) {
        return binding(env, target, &format!("{name}.h"), download);
    }
    if let Some(header) = header.strip_suffix(CPP_BINDING) {
        return crate::cpp::binding(env, target, header, download);
    }
    if !is_c_name(header) {
        return Err(format!("tên header C không hợp lệ: `{header}`"));
    }
    let zig = toolchain::find_zig(download)?;
    // A header found in the project/c-dep include dirs: bind only what its own files declare.
    let found = env
        .include
        .iter()
        .map(|i| i.join(header))
        .find(|p| p.is_file());
    let (only, statics, key) = match found {
        Some(p) => {
            let (idents, statics, key) = project_headers(&p, &env.include)?;
            (Some(idents), Some(statics), key)
        }
        None => (None, None, String::new()),
    };
    let zig_src = toolchain::translate_c(&zig, target, env, Some(header), &key, "")
        .map_err(|why| explain_cpp(header, why))?;
    let typed = ask(&zig, target, env, header, &key, {
        dg_cbind::brace_macros(&zig_src, only.as_ref())
            .iter()
            .map(|m| dg_cbind::typed_declaration(m))
            .collect()
    });
    let zig_src = typed.map_or_else(
        || zig_src.clone(),
        |t| dg_cbind::fill_brace_macros(&zig_src, &t),
    );
    let baseline = toolchain::translate_c(&zig, target, env, None, "", "")?;
    let (c_long_bits, ptr_bits) = c_type_bits(target);
    let opts = dg_cbind::Opts {
        header,
        c_long_bits,
        ptr_bits,
        only: only.as_ref(),
        static_fns: statics.as_ref(),
        answers: None,
        layouts: None,
    };
    let mut first = dg_cbind::generate(&zig_src, &baseline, &opts);
    let lines = first.layouts.concat();
    let layouts = match lines.is_empty() {
        true => None,
        false => match toolchain::record_layouts(&zig, target, env, header, &key, &lines) {
            Err(why) if crate::cpp::errors_in_source(&why).is_none() => return Err(why),
            read => Some(read.unwrap_or_default()),
        },
    };
    let opts = dg_cbind::Opts {
        layouts: layouts.as_deref(),
        ..opts
    };
    if layouts.is_some() {
        first = dg_cbind::generate(&zig_src, &baseline, &opts);
    }
    if first.questions.is_empty() {
        return Ok(first);
    }
    let answers = ask(&zig, target, env, header, &key, first.questions).unwrap_or_default();
    let opts = dg_cbind::Opts {
        answers: Some(&answers),
        ..opts
    };
    Ok(dg_cbind::generate(&zig_src, &baseline, &opts))
}

pub fn for_front_end(env: &CEnv, header: &str, b: dg_cbind::Binding) -> dg_front::CBinding {
    let reasons = b.skipped.into_iter().map(|s| (s.name, (s.why, s.fix)));
    let direct = env.rust.direct(header).is_some();
    let old = header.strip_suffix(RUST_BINDING).filter(|_| !direct);
    dg_front::CBinding {
        source: b.dg_src,
        skipped: reasons.rev().collect(),
        header: old.map(|name| format!("{name}.h")),
        foreign: direct,
    }
}

pub fn unusable_names_note(env: &CEnv, header: &str, b: &dg_cbind::Binding) -> Option<String> {
    let (header, language) = match header.strip_suffix(CPP_BINDING) {
        Some(header) => (header, "C++"),
        None => (header, "C"),
    };
    let asked = match language == "C++" && !is_cpp_header(header) {
        true => format!("{header}{CPP_BINDING}"),
        false => header.to_string(),
    };
    let of_the_system = !env.include.iter().any(|i| i.join(header).is_file());
    let names: Vec<&str> = b
        .skipped
        .iter()
        .filter(|s| s.noted)
        .map(|s| s.name.as_str())
        .collect();
    if names.is_empty() || of_the_system {
        return None;
    }
    let shown = names[..names.len().min(5)].join(", ");
    let more = if names.len() > 5 { ", ..." } else { "" };
    Some(format!(
        "ghi chú: \"{header}\" có {} khai báo {language} không dùng được hoặc chỉ dùng được một phần ({shown}{more}); nguyên nhân và cách làm: `dg bindgen {asked}`",
        names.len()
    ))
}

fn ask(
    zig: &Path,
    target: &Target,
    env: &CEnv,
    header: &str,
    key: &str,
    mut lines: Vec<String>,
) -> Option<String> {
    while !lines.is_empty() {
        let why = match toolchain::translate_c(zig, target, env, Some(header), key, &lines.concat())
        {
            Ok(text) => return Some(text),
            Err(why) => why,
        };
        let before = lines.len();
        let mut line = 1;
        lines.retain(|_| {
            line += 1;
            !why.contains(&format!("wrapper.h:{line}:"))
        });
        for optional in [
            dg_cbind::asks_about_a_member,
            dg_cbind::asks_about_a_macro,
            dg_cbind::asks_about_volatile,
        ] {
            if lines.len() == before {
                lines.retain(|l| !optional(l));
            }
        }
        if lines.len() == before {
            break;
        }
    }
    None
}

pub fn for_language(place: &str, header: &str) -> String {
    match header.ends_with(CPP_BINDING) {
        true => place
            .replace("`.c`", "`.cpp`")
            .replace("`import c`", "`import cpp`"),
        false => place.to_string(),
    }
}

pub fn is_cpp_header(header: &str) -> bool {
    [".hpp", ".hh", ".hxx", ".h++"]
        .iter()
        .any(|e| header.ends_with(e))
}

fn explain_cpp(header: &str, why: String) -> String {
    let cpp_file = is_cpp_header(header);
    let cpp_code = [
        "namespace",
        "class",
        "template",
        "using",
        "constexpr",
        "typename",
    ]
    .iter()
    .any(|w| why.contains(&format!("unknown type name '{w}'")))
        || CPP_HEADERS.iter().any(|h| {
            why.contains(&format!("'{h}' not found"))
                || why.contains(&format!("'{h}' file not found"))
        });
    if !cpp_file && !cpp_code {
        return why;
    }
    format!(
        "`{header}` là header C++: dùng `import cpp \"{header}\" as ten` thay cho `import c`.\nLỗi gốc: {why}"
    )
}

const CPP_HEADERS: [&str; 16] = [
    "string",
    "vector",
    "memory",
    "map",
    "iostream",
    "functional",
    "utility",
    "algorithm",
    "cstdint",
    "cstddef",
    "optional",
    "array",
    "type_traits",
    "unordered_map",
    "string_view",
    "cstring",
];

/// `header` and every `#include "..."` it pulls in (recursively) that resolves next to the
/// including file or in `include` dirs. Returns (identifiers in those files, hash of contents).
pub fn project_headers(
    header: &Path,
    include: &[PathBuf],
) -> Result<(HashSet<String>, HashSet<String>, String), String> {
    let mut seen = HashSet::new();
    let mut todo = vec![header.to_path_buf()];
    let (mut idents, mut statics, mut h) = (HashSet::new(), HashSet::new(), Sha256::new());
    while let Some(p) = todo.pop() {
        let canon = fs::canonicalize(&p).unwrap_or_else(|_| p.clone());
        if !seen.insert(canon) {
            continue;
        }
        let bytes = fs::read(&p).map_err(|e| format!("không đọc được {}: {e}", p.display()))?;
        h.update(&bytes);
        h.update([0]);
        let text = String::from_utf8_lossy(&bytes);
        let dir = p.parent().unwrap_or(Path::new(""));
        for line in text.lines() {
            let Some(rest) = line.trim_start().strip_prefix('#') else {
                continue;
            };
            let rest = rest.trim_start();
            if let Some(name) = rest.strip_prefix("define").and_then(|r| {
                r.split(|c: char| !(c.is_ascii_alphanumeric() || c == '_'))
                    .find(|w| !w.is_empty())
            }) {
                idents.insert(dg_cbind::defined_macro(name));
            }
            let Some(rest) = rest.strip_prefix("include") else {
                continue;
            };
            let Some(name) = rest
                .trim()
                .strip_prefix('"')
                .and_then(|r| r.split('"').next())
            else {
                continue; // <system> header
            };
            // `..` is allowed only while the resolved file stays inside an include root.
            let rel = Path::new(name).components().all(|c| {
                matches!(
                    c,
                    Component::Normal(_) | Component::CurDir | Component::ParentDir
                )
            });
            if rel {
                let next = std::iter::once(dir)
                    .chain(include.iter().map(PathBuf::as_path))
                    .map(|d| d.join(name))
                    .filter(|f| f.is_file())
                    .find(|f| {
                        safe_rel(name)
                            || fs::canonicalize(f).is_ok_and(|c| {
                                include
                                    .iter()
                                    .filter_map(|r| fs::canonicalize(r).ok())
                                    .any(|r| c.starts_with(r))
                            })
                    });
                todo.extend(next);
            }
        }
        c_idents(&text, &mut idents);
        static_fns(&text, &mut statics);
    }
    Ok((idents, statics, toolchain::hex(&h.finalize())))
}

fn static_fns(src: &str, out: &mut HashSet<String>) {
    let src = unconditional_text(&strip_c_comments(src));
    let mut rest = src.as_str();
    while let Some(i) = rest.find("static") {
        let (before, after) = rest.split_at(i);
        let after = &after[6..];
        let word_start = !before.ends_with(|c: char| c.is_ascii_alphanumeric() || c == '_');
        let word_end = !after.starts_with(|c: char| c.is_ascii_alphanumeric() || c == '_');
        if word_start && word_end {
            if let Some(name) = fn_name_after(after) {
                out.insert(name);
            }
        }
        rest = after;
    }
}

/// The function name in `<specifiers> name(` : the last identifier before the first `(` that does not belong to
/// `__attribute__((..))`/`__declspec(..)`; `None` for a variable (`;`, `{`, `=` first).
fn fn_name_after(decl: &str) -> Option<String> {
    let mut s = decl;
    loop {
        let end = s.find(['(', ';', '{', '='])?;
        if !s[end..].starts_with('(') {
            return None;
        }
        let name: String = s[..end]
            .trim_end()
            .chars()
            .rev()
            .take_while(|c| c.is_ascii_alphanumeric() || *c == '_')
            .collect::<Vec<_>>()
            .into_iter()
            .rev()
            .collect();
        if name == "__attribute__" || name == "__declspec" {
            // skip the balanced parentheses of the attribute
            let mut depth = 0;
            let mut stop = None;
            for (k, c) in s[end..].char_indices() {
                match c {
                    '(' => depth += 1,
                    ')' => {
                        depth -= 1;
                        if depth == 0 {
                            stop = Some(end + k + 1);
                            break;
                        }
                    }
                    _ => {}
                }
            }
            s = &s[stop?..];
            continue;
        }
        return (!name.is_empty()).then_some(name);
    }
}

fn unconditional_text(src: &str) -> String {
    let guard = src
        .lines()
        .find_map(|l| l.trim_start().strip_prefix('#'))
        .is_some_and(|d| {
            let d = d.trim_start();
            d.starts_with("ifndef") || d.starts_with("if ")
        });
    let (mut depth, mut out) = (0usize, String::new());
    for line in src.lines() {
        let dir = line.trim_start().strip_prefix('#').map(str::trim_start);
        match dir {
            Some(d) if d.starts_with("if") => depth += 1,
            Some(d) if d.starts_with("endif") => depth = depth.saturating_sub(1),
            _ => {}
        }
        if dir.is_none() && depth <= usize::from(guard) {
            out.push_str(line);
            out.push('\n');
        }
    }
    out
}

/// `src` without `/* .. */` and `// ..` comments (newlines kept).
fn strip_c_comments(src: &str) -> String {
    let mut out = String::with_capacity(src.len());
    let mut rest = src;
    while let Some(i) = rest.find('/') {
        out.push_str(&rest[..i]);
        let tail = &rest[i..];
        if let Some(body) = tail.strip_prefix("/*") {
            rest = body.find("*/").map_or("", |e| &body[e + 2..]);
        } else if tail.starts_with("//") {
            rest = tail.find('\n').map_or("", |e| &tail[e..]);
        } else {
            out.push('/');
            rest = &tail[1..];
        }
    }
    out.push_str(rest);
    out
}

/// Identifiers of C source text, skipping comments and string/char literals.
fn c_idents(src: &str, out: &mut HashSet<String>) {
    let b = src.as_bytes();
    let mut i = 0;
    while i < b.len() {
        let c = b[i];
        if b[i..].starts_with(b"//") {
            i += b[i..]
                .iter()
                .position(|&c| c == b'\n')
                .unwrap_or(b.len() - i);
        } else if b[i..].starts_with(b"/*") {
            i += b[i + 2..]
                .windows(2)
                .position(|w| w == b"*/")
                .map_or(b.len() - i, |p| p + 4);
        } else if c == b'"' || c == b'\'' {
            i += 1;
            while i < b.len() && b[i] != c && b[i] != b'\n' {
                i += if b[i] == b'\\' { 2 } else { 1 };
            }
            i += 1;
        } else if c.is_ascii_alphabetic() || c == b'_' {
            let start = i;
            while i < b.len() && (b[i].is_ascii_alphanumeric() || b[i] == b'_') {
                i += 1;
            }
            out.insert(src[start..i].to_string());
        } else if c.is_ascii_digit() {
            while i < b.len() && (b[i].is_ascii_alphanumeric() || b[i] == b'_' || b[i] == b'.') {
                i += 1; // `1e5f`, `0x1Fu` are not identifiers
            }
        } else {
            i += 1;
        }
    }
}

/// Hash of every file under `dir` (path deps have no archive hash; this keys their objects).
fn hash_c_tree(dir: &Path) -> Result<String, String> {
    fn walk(dir: &Path, files: &mut Vec<PathBuf>) -> std::io::Result<()> {
        for e in fs::read_dir(dir)? {
            let p = e?.path();
            if p.is_dir() {
                walk(&p, files)?;
            } else {
                files.push(p); // any file: .inc/.def/data files can be #included too
            }
        }
        Ok(())
    }
    let mut files = vec![];
    walk(dir, &mut files).map_err(|e| format!("không đọc được {}: {e}", dir.display()))?;
    files.sort();
    let mut h = Sha256::new();
    for f in files {
        h.update(
            f.strip_prefix(dir)
                .unwrap_or(&f)
                .to_string_lossy()
                .as_bytes(),
        );
        h.update([0]);
        h.update(fs::read(&f).map_err(|e| format!("không đọc được {}: {e}", f.display()))?);
    }
    Ok(toolchain::hex(&h.finalize()))
}

/// LSP view of `import c` for `file`: never downloads or builds; url deps must be cached.
pub fn offline_env(file: &Path, target: &Target) -> Result<CEnv, String> {
    let Some(root) = project_root(file) else {
        return Ok(CEnv::new(file.parent().unwrap_or(Path::new(".")), &[]));
    };
    let text = fs::read_to_string(root.join("dg.toml")).map_err(|e| format!("dg.toml: {e}"))?;
    let m = parse_manifest(&text, target.os)?;
    let pkgs = pkg::resolve(&m, &root, true).unwrap_or_default();
    let deps = resolve(&m, &root, &pkgs, true)?;
    let mut env = CEnv::new(&root, &deps);
    env.rust = m.crates(&root);
    Ok(env)
}

pub fn declares_python(file: &Path, os: &str) -> bool {
    project_root(file)
        .and_then(|root| fs::read_to_string(root.join("dg.toml")).ok())
        .and_then(|text| parse_manifest(&text, os).ok())
        .is_some_and(|m| m.host_deps.python.is_some())
}

/// Finds the project (dir with dg.toml) at or above `file`'s directory.
pub fn project_root(file: &Path) -> Option<PathBuf> {
    file.parent()?
        .ancestors()
        .find(|d| d.join("dg.toml").is_file())
        .map(Path::to_path_buf)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn one_c_archive_from_two_packages_is_built_once() {
        let dep = |name: &str, url: &str, define: &str| CDep {
            source: Source::Url {
                url: url.to_string(),
                sha256: None,
            },
            defines: vec![define.to_string()],
            ..empty_dep(name)
        };
        let have = [dep("a/z", "https://h/z.tgz", "X")];
        let check = |d: &CDep| is_duplicate(have.iter(), d);
        assert_eq!(check(&dep("b/z", "https://h/z.tgz", "X")), Ok(true));
        assert_eq!(check(&dep("b/z", "https://h/y.tgz", "Y")), Ok(false));
        let e = check(&dep("b/z", "https://h/z.tgz", "Y")).unwrap_err();
        assert!(e.contains("`a/z` và `b/z`"), "{e}");
        assert_eq!(have[0].grant(), "a");
    }

    const RAYLIB: &str = r#"
[package]
name = "g"
version = "0.1.0"

[c-deps.raylib]
url = "https://example.com/raylib.tar.gz"
include = ["src"]
sources = ["src/rcore.c"]
defines = ["PLATFORM_DESKTOP", "GL_SILENCE_DEPRECATION=199309L"]

[c-deps.raylib.windows]
sources = ["src/rglfw.c"]
libs = ["opengl32", "gdi32"]

[c-deps.raylib.linux]
sources = ["src/rglfw.c", "src/x.c"]
libs = ["X11"]

[c-deps.mylib]
path = "csrc"
include = ["."]
"#;

    #[test]
    fn manifest_os_merge() {
        let m = parse_manifest(RAYLIB, "windows").unwrap();
        assert_eq!(m.name, "g");
        let r = &m.c_deps.iter().find(|d| d.name == "raylib").unwrap();
        assert_eq!(r.sources, ["src/rcore.c", "src/rglfw.c"]);
        assert_eq!(r.libs, ["opengl32", "gdi32"]);
        assert_eq!(r.defines.len(), 2);
        let m = parse_manifest(RAYLIB, "linux").unwrap();
        let r = &m.c_deps.iter().find(|d| d.name == "raylib").unwrap();
        assert_eq!(r.sources, ["src/rcore.c", "src/rglfw.c", "src/x.c"]);
        assert_eq!(r.libs, ["X11"]);
        let m = parse_manifest(RAYLIB, "wasi").unwrap();
        let r = &m.c_deps.iter().find(|d| d.name == "raylib").unwrap();
        assert_eq!(r.sources, ["src/rcore.c"]);
        assert!(r.libs.is_empty());
        let my = m.c_deps.iter().find(|d| d.name == "mylib").unwrap();
        assert_eq!(my.source, Source::Path("csrc".into()));
    }

    #[test]
    fn manifest_rejects() {
        let base = "[package]\nname = \"g\"\n";
        let dep = |body: &str| parse_manifest(&format!("{base}[c-deps.x]\n{body}\n"), "linux");
        assert!(parse_manifest("[package]\nname = \"../evil\"\n", "linux").is_err());
        assert!(parse_manifest("[deps]\nname = \"x\"\n", "linux").is_err());
        assert!(parse_manifest(&format!("{base}edition = \"x\"\n"), "linux").is_err());
        assert!(parse_manifest(&format!("{base}[host-deps]\n"), "linux").is_err());
        assert!(dep("url = \"http://a/b.tar.gz\"").is_err());
        assert!(dep("url = \"https://a/b.exe\"").is_err());
        assert!(dep("git = \"https://a/b\"").is_err());
        assert!(dep("path = \"../up\"").is_err());
        assert!(dep("path = \"/abs\"").is_err());
        assert!(dep("path = \"a\"\nsources = [\"a/../../x.c\"]").is_err());
        assert!(dep("path = \"a\"\ndefines = [\"X Y\"]").is_err());
        assert!(dep("path = \"a\"\ndefines = [\"X=\\\"s\\\"\"]").is_err());
        assert!(dep("path = \"a\"\ndefines = [\"-O3\"]").is_err());
        assert!(dep("path = \"a\"\nlibs = [\"-lfoo\"]").is_err());
        assert!(dep("path = \"a\"\ncflags = [\"-O3\"]").is_err());
        assert!(dep("path = \"a\"\n[c-deps.x.windows]\nurl = \"https://a/b.zip\"").is_err());
        assert!(dep("path = \"a\"\n[c-deps.x.beos]\nlibs = []").is_err());
        assert!(dep("url = \"https://a/b.zip\"\npath = \"a\"").is_err());
        assert!(dep("url = \"https://a/b.zip\"\nsha256 = \"abc\"").is_err());
        assert!(dep("path = \"a\"\ndefines = [\"A=1\", \"_B\"]\nlibs = [\"gdi32\"]").is_ok());
        let ok = parse_manifest(
            "[package]\nname    = \"first_game\" # x\nversion = \"0.1.0\"\n[deps]\n",
            "linux",
        );
        assert_eq!(ok.unwrap().name, "first_game");
    }

    #[test]
    fn lock_sections_coexist() {
        let mut c = Lock::new();
        c.insert("sdl".into(), ("https://a/b.zip".into(), "1".repeat(64)));
        let mut p = Lock::new();
        p.insert("util".into(), ("https://c/d.tar.gz".into(), "2".repeat(64)));
        let text = render_locks(&c, &p);
        assert_eq!(parse_lock(&text).unwrap(), c);
        assert_eq!(parse_lock_section(&text, "deps").unwrap(), p);
    }

    #[test]
    fn manifest_deps() {
        let base = "[package]
name = \"g\"
[deps]
";
        let m = parse_manifest(
            &format!(
                "{base}a = {{ path = \"../a\" }}
b = {{ git = \"https://github.com/o/b\", tag = \"v1\" }}
"
            ),
            "linux",
        )
        .unwrap();
        assert_eq!(m.deps[0].source, PkgSource::Path("../a".into()));
        assert!(
            matches!(&m.deps[1].source, PkgSource::Git { url, .. } if url.ends_with("/b/archive/refs/tags/v1.tar.gz"))
        );
        for bad in [
            "a = \"1.0\"",
            "a = { path = \"/abs\" }",
            "a = { git = \"http://github.com/o/b\", tag = \"v1\" }",
            "a = { git = \"https://github.com/o/b\" }",
            "a = { path = \"x\", tag = \"v1\" }",
            "src = { path = \"x\" }",
        ] {
            assert!(
                parse_manifest(
                    &format!(
                        "{base}{bad}
"
                    ),
                    "linux"
                )
                .is_err(),
                "{bad}"
            );
        }
    }

    #[test]
    fn lock_roundtrip_and_expected() {
        let mut lock = Lock::new();
        lock.insert(
            "raylib".into(),
            ("https://a/b.tar.gz".into(), "ab".repeat(32)),
        );
        let back = parse_lock(&render_lock(&lock)).unwrap();
        assert_eq!(back, lock);
        assert!(parse_lock("[c-deps.x]\nurl = 1\n").is_err());
        for sha in ["", "../elsewhere", "C:/elsewhere", &"g".repeat(64)] {
            let text = format!("[deps.x]\nurl = \"https://a/b.zip\"\nsha256 = \"{sha}\"\n");
            assert!(parse_lock_section(&text, "deps").is_err(), "{sha}");
        }
        let m = parse_manifest(RAYLIB, "linux").unwrap();
        let d = &m.c_deps.iter().find(|d| d.name == "raylib").unwrap();
        assert_eq!(
            expected_sha(d, "https://a/b.tar.gz", &None, &lock),
            Some("ab".repeat(32))
        );
        // lock for another url does not count; manifest hash wins
        assert_eq!(expected_sha(d, "https://other.zip", &None, &lock), None);
        assert_eq!(
            expected_sha(d, "https://a/b.tar.gz", &Some("cd".into()), &lock),
            Some("cd".into())
        );
    }

    #[test]
    fn git_hosts() {
        let a = git_archive;
        assert_eq!(
            a("https://gitlab.com/o/r.git", "v1.2").unwrap(),
            "https://gitlab.com/o/r/-/archive/v1.2/r-v1.2.tar.gz"
        );
        assert_eq!(
            a("https://codeberg.org/o/r/", "1").unwrap(),
            "https://codeberg.org/o/r/archive/1.tar.gz"
        );
        assert_eq!(
            a("https://git.sr.ht/~o/r", "1").unwrap(),
            "https://git.sr.ht/~o/r/archive/1.tar.gz"
        );
        assert_eq!(
            a("https://github.com/o/r", "1").unwrap(),
            "https://github.com/o/r/archive/refs/tags/1.tar.gz"
        );
        assert!(a("https://git.sr.ht/o/r", "1").is_none()); // sr.ht owners start with ~
        assert!(a("https://github.com/~o/r", "1").is_none());
        assert!(a("https://bitbucket.org/o/r", "1").is_none());
        assert!(a("http://gitlab.com/o/r", "1").is_none());
        assert!(a("https://gitlab.com/o/r", "a/b").is_none());
        assert!(a("https://evil.com/github.com/o/r", "1").is_none());
    }

    #[test]
    fn git_source() {
        let dep = |body: &str| {
            parse_manifest(
                &format!("[package]\nname = \"g\"\n[c-deps.x]\n{body}\n"),
                "linux",
            )
            .map(|m| m.c_deps[0].source.clone())
        };
        assert_eq!(
            dep("git = \"https://github.com/raysan5/raylib\"\ntag = \"5.5\"").unwrap(),
            Source::Url {
                url: "https://github.com/raysan5/raylib/archive/refs/tags/5.5.tar.gz".into(),
                sha256: None
            }
        );
        assert!(dep("git = \"https://github.com/o/r.git\"\ntag = \"v1.0-rc_2\"").is_ok());
        // gitlab.com used to be rejected here; it is now a supported host (see git_hosts).
        assert!(dep("git = \"https://gitlab.com/o/r\"\ntag = \"v1\"").is_ok());
        assert!(dep("git = \"https://github.com/o/r\"").is_err());
        assert!(dep("git = \"https://github.com/o/r\"\ntag = \"../x\"").is_err());
        assert!(dep("git = \"https://github.com/o/../r\"\ntag = \"v1\"").is_err());
        assert!(
            dep("git = \"https://github.com/o/r\"\ntag = \"v1\"\nurl = \"https://a/b.zip\"")
                .is_err()
        );
    }

    #[test]
    fn project_header_idents() {
        let dir = std::env::temp_dir().join(format!("dg-hdr-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(dir.join("inc/sub")).unwrap();
        fs::write(
            dir.join("a.h"),
            "#include <stdio.h>\n#include \"sub/b.h\"\n#include \"../x.h\"\n// fake_fn\n\
             /* other_fn */ int a_fn(char *s); /* \"q\" */\n#define A_STR \"no_ident\"\n#define N 1e5f\n",
        )
        .unwrap();
        fs::write(
            dir.join("inc/sub/b.h"),
            "#include \"a.h\"\ntypedef struct B { int x; } B;\n",
        )
        .unwrap();
        // `../x.h` from the project root resolves outside every include root: not followed
        fs::write(
            dir.join("../dg-outside.h"),
            "int outside_fn(void);
",
        )
        .unwrap();
        fs::write(
            dir.join("inc/o.h"),
            "#include \"../../dg-outside.h\"
",
        )
        .unwrap();
        // `../c.h` from inc/sub stays inside `dir`: followed
        fs::write(
            dir.join("inc/sub/d.h"),
            "#include \"../c.h\"
",
        )
        .unwrap();
        fs::write(
            dir.join("inc/c.h"),
            "int c_fn(void);
",
        )
        .unwrap();
        let include = [dir.clone(), dir.join("inc")];
        let (ids, _, _) = project_headers(&dir.join("inc/sub/d.h"), &include).unwrap();
        assert!(ids.contains("c_fn"));
        let (ids, _, _) = project_headers(&dir.join("inc/o.h"), &include).unwrap();
        assert!(!ids.contains("outside_fn"));
        let _ = fs::remove_file(dir.join("../dg-outside.h"));
        let (ids, _, key) = project_headers(&dir.join("a.h"), &include).unwrap();
        for want in ["a_fn", "A_STR", "B", "x", "include", "stdio", "N"] {
            assert!(ids.contains(want), "{want}");
        }
        for not in ["fake_fn", "other_fn", "no_ident", "q", "e5f"] {
            assert!(!ids.contains(not), "{not}");
        }
        // editing a sub-header changes the translate-c cache key
        fs::write(dir.join("inc/sub/b.h"), "typedef struct B { int y; } B;\n").unwrap();
        assert_ne!(project_headers(&dir.join("a.h"), &include).unwrap().2, key);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn path_dep_hash_covers_every_file() {
        let dir = std::env::temp_dir().join(format!("dg_hash_{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(dir.join("sub")).unwrap();
        fs::write(dir.join("sub/table.inc"), "1\n").unwrap();
        let a = hash_c_tree(&dir).unwrap();
        fs::write(dir.join("sub/table.inc"), "2\n").unwrap();
        assert_ne!(hash_c_tree(&dir).unwrap(), a);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn paths() {
        assert!(safe_rel("src/x.c") && safe_rel(".") && safe_rel("./a"));
        assert!(!safe_rel("") && !safe_rel("..") && !safe_rel("a/../b") && !safe_rel("/etc"));
        #[cfg(windows)]
        assert!(!safe_rel("C:\\x") && !safe_rel("C:x") && !safe_rel("a\\..\\b"));
    }
}

#[cfg(test)]
mod script_tests {
    use super::*;

    const BASE: &str =
        "[package]\nname = \"g\"\n\n[c-deps.gen]\npath = \"c\"\nscript = \"gen.dg\"\n";

    #[test]
    fn script_needs_a_grant() {
        let e = parse_manifest(BASE, "linux").err().unwrap();
        assert!(e.contains("thiếu [permissions.gen]"), "{e}");
        let ok = format!(
            "{BASE}\n[permissions.gen]\nread = [\"src\"]\nwrite = [\"gen\"]\nenv = [\"TARGET_OS\"]\n"
        );
        let m = parse_manifest(&ok, "linux").unwrap();
        assert_eq!(m.c_deps[0].script.as_deref(), Some("gen.dg"));
        assert_eq!(m.permissions["gen"].write, ["gen"]);
        assert_eq!(m.os, "linux");
    }

    #[test]
    fn bad_grants_and_scripts() {
        let bad = |extra: &str| {
            parse_manifest(&format!("{BASE}\n[permissions.gen]\n{extra}\n"), "linux")
                .err()
                .unwrap_or_default()
        };
        assert!(bad("read = [\"../x\"]").contains("không hợp lệ"));
        assert!(bad("write = [\"/abs\"]").contains("không hợp lệ"));
        assert!(bad("env = [\"A-B\"]").contains("không hợp lệ"));
        assert!(bad("net = []").contains("không hợp lệ"));
        let e = parse_manifest(
            "[package]\nname = \"g\"\n[permissions.zzz]\nread = []\n",
            "linux",
        );
        assert!(e.err().unwrap().contains("[permissions.zzz]"));
        let e = parse_manifest(&BASE.replace("gen.dg", "../gen.dg"), "linux");
        assert!(e.err().unwrap().contains("script"));
    }

    #[test]
    fn build_verify_is_a_bool_and_off_by_default() {
        let read =
            |build: &str| parse_manifest(&format!("[package]\nname = \"a\"\n\n{build}"), "linux");
        assert!(!read("").unwrap().verify);
        assert!(!read("[build]\nverify = false\n").unwrap().verify);
        assert!(read("[build]\nverify = true\n").unwrap().verify);
        let why = read("[build]\nverify = \"yes\"\n").err().unwrap();
        assert!(why.contains("true hoặc false"), "{why}");
    }

    #[test]
    fn project_level_build_script() {
        let t = "[package]\nname = \"g\"\n[build]\nscript = \"tools/gen.dg\"\n";
        assert!(parse_manifest(t, "linux")
            .err()
            .unwrap()
            .contains("[permissions.build]"));
        let m = parse_manifest(
            &format!("{t}[permissions.build]\nwrite = [\"gen\"]\n"),
            "linux",
        )
        .unwrap();
        assert_eq!(m.build_script.as_deref(), Some("tools/gen.dg"));
    }

    #[test]
    fn host_deps_manifest_and_cross_check() {
        let t = "[package]\nname = \"g\"\n[host-deps]\nsystem = [\"x11\", \"gl\"]\ninclude = [\"/usr/include\"]\nlibs = [\"m\"]\nlib_dirs = [\"/usr/lib\"]\n";
        let m = parse_manifest(t, "linux").unwrap();
        let env = CEnv::new(Path::new("/p"), &[]).with_host(&m.host_deps);
        assert_eq!(env.libs, ["m", "X11", "GL"]);
        assert!(env.include.contains(&PathBuf::from("/usr/include")));
        assert_eq!(env.lib_dirs, [PathBuf::from("/usr/lib")]);
        assert!(check_host_deps(&m, "linux-x64", "linux-x64").is_ok());
        let e = check_host_deps(&m, "windows-x64", "linux-x64").unwrap_err();
        assert!(e.contains("không còn cross-compile được"), "{e}");
        let none = parse_manifest("[package]\nname = \"g\"\n", "linux").unwrap();
        assert!(check_host_deps(&none, "wasm32", "linux-x64").is_ok());
        assert!(parse_manifest(
            "[package]\nname = \"g\"\n[host-deps]\ninclude = [\"rel\"]\n",
            "linux"
        )
        .is_err());
        assert!(parse_manifest(
            "[package]\nname = \"g\"\n[host-deps]\nsystem = [\"nope\"]\n",
            "linux"
        )
        .is_err());
    }
}

#[cfg(test)]
mod l2b_tests {
    use super::*;

    #[test]
    fn host_deps_per_os_tables() {
        let t = "[package]\nname = \"g\"\n[host-deps]\nlibs = [\"m\"]\n[host-deps.linux]\nsystem = [\"x11\"]\ninclude = [\"/usr/include\"]\n[host-deps.windows]\nlibs = [\"ws2_32\"]\n";
        let l = parse_manifest(t, "linux").unwrap().host_deps;
        assert_eq!(
            (l.libs.as_slice(), l.system.as_slice()),
            (&["m".to_string()][..], &["x11".to_string()][..])
        );
        assert_eq!(l.include, ["/usr/include"]);
        let w = parse_manifest(t, "windows").unwrap().host_deps;
        assert_eq!(w.libs, ["m", "ws2_32"]);
        assert!(w.system.is_empty() && w.include.is_empty());
        // only another os's table: no host-deps at all here, but its content is still validated
        let only = "[package]\nname = \"g\"\n[host-deps.linux]\nsystem = [\"x11\"]\n";
        assert!(parse_manifest(only, "windows")
            .unwrap()
            .host_deps
            .is_empty());
        let bad = "[package]\nname = \"g\"\n[host-deps.linux]\nsystem = [\"nope\"]\n";
        assert!(parse_manifest(bad, "windows").is_err());
        let mac = "[package]\nname = \"g\"\n[host-deps.macos]\nframeworks = [\"Cocoa\"]\n";
        let m = parse_manifest(mac, "macos").unwrap();
        assert_eq!(m.host_deps.frameworks, ["Cocoa"]);
        assert_eq!(
            check_host_deps(&m, "macos-arm64", "macos-arm64").is_ok(),
            cfg!(target_os = "macos")
        );
        assert!(parse_manifest(&mac.replace("Cocoa", "-lCocoa"), "macos").is_err());
    }

    #[test]
    fn host_include_is_idirafter() {
        let h = HostDeps {
            include: vec!["/usr/include".into()],
            ..HostDeps::default()
        };
        let env = CEnv::new(Path::new("/p"), &[]).with_host(&h);
        let a = env.include_args();
        assert_eq!(a[a.len() - 2..], ["-idirafter", "/usr/include"]);
        assert!(a[0].starts_with("-I"));
    }

    #[test]
    fn script_limits_parse() {
        let t = |p: &str| {
            format!(
                "[package]\nname = \"g\"\n[build]\nscript = \"s.dg\"\n[permissions.build]\n{p}\n"
            )
        };
        let l = parse_manifest(&t(""), "linux").unwrap().limits["build"];
        assert_eq!((l.timeout_s, l.memory_mb), (60, 1024));
        let l = parse_manifest(&t("timeout = 5\nmemory = 128"), "linux")
            .unwrap()
            .limits["build"];
        assert_eq!((l.timeout_s, l.memory_mb), (5, 128));
        for bad in ["timeout = 0", "memory = \"1\"", "timeout = -3"] {
            assert!(parse_manifest(&t(bad), "linux").is_err(), "{bad}");
        }
    }
}

#[cfg(test)]
mod run_grant_tests {
    use super::*;

    const BASE: &str =
        "[package]\nname = \"g\"\n\n[c-deps.gen]\npath = \"c\"\nscript = \"gen.dg\"\n\n[permissions.gen]\n";

    #[test]
    fn run_grants_parse_and_validate() {
        let m = parse_manifest(&format!("{BASE}run = [\"git\", \"protoc\"]\n"), "linux").unwrap();
        assert_eq!(m.runs["gen"], ["git", "protoc"]);
        let none = parse_manifest(&format!("{BASE}read = []\n"), "linux").unwrap();
        assert!(none.runs["gen"].is_empty());
        let bad = |v: &str| {
            parse_manifest(&format!("{BASE}run = {v}\n"), "linux")
                .err()
                .unwrap_or_default()
        };
        for v in [
            "[\"/usr/bin/git\"]",
            "[\"bin/git\"]",
            "[\"..\"]",
            "[\"c:git\"]",
            "[\"git status\"]",
            "[\"\"]",
            "[\"-x\"]",
            "[\"git;ls\"]",
        ] {
            let e = bad(v);
            assert!(
                e.contains("`run`") && e.contains("không hợp lệ"),
                "{v}: {e}"
            );
        }
        for v in ["\"git\"", "[1]", "[[\"git\"]]"] {
            assert!(bad(v).contains("danh sách chuỗi"), "{v}: {}", bad(v));
        }
    }

    #[test]
    fn static_fns_finds_only_static_functions() {
        let mut out = HashSet::new();
        static_fns(
            "#ifndef T_H\n#define T_H\n#ifdef USE_STATIC\nstatic inline int cond(int x) { return x; }\n#else\ninline int cond(int x) { return x; }\n#endif\n/* static foo(int) is old */ static inline __attribute__((always_inline)) int att(int x) { return x; }\n// static nope(int)\nstatic inline int sq(int x) { return x; }\ninline int plain(int x);\nstatic int counter = 0;\nstatic const char *name(void);\nint static_like(void);\n#endif\n",
            &mut out,
        );
        let mut got: Vec<_> = out.into_iter().collect();
        got.sort();
        assert_eq!(got, ["att", "name", "sq"]);
    }
}
