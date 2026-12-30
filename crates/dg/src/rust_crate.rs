use crate::cdeps::{safe_rel, valid_name, CEnv, Manifest};
use crate::{rust_dep, toolchain, Target};
use dg_cbind::rust::{generate, RustBinding, RustOpts, BRIDGE};
use dg_front::RUST_BINDING;
use sha2::{Digest, Sha256};
use std::collections::{BTreeSet, HashMap};
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::OnceLock;
use toml::{Table, Value};

#[derive(Debug, Clone, PartialEq)]
pub struct RustDep {
    pub name: String,
    pub spec: Table,
}

#[derive(Debug, Clone, Default)]
pub struct Crates {
    pub deps: Vec<RustDep>,
    pub root: PathBuf,
}

const LOCK: &str = "rust.lock";

static RUSTC: OnceLock<String> = OnceLock::new();
static SETTLED: OnceLock<PathBuf> = OnceLock::new();

const PROJECT: &str = r#"
[package]
name = "dg-bridge"
version = "0.0.0"
edition = "2021"
publish = false
[workspace]
[lib]
crate-type = ["staticlib"]
[profile.dev]
debug = false
[profile.dev.package."*"]
opt-level = 2
"#;

impl RustDep {
    pub fn read(name: &str, v: &Value) -> Result<RustDep, String> {
        let ctx = format!("dg.toml: [rust-deps.{name}]");
        if !valid_name(name) {
            return Err(format!("{ctx}: tên crate không hợp lệ"));
        }
        let mut spec = Table::new();
        match v {
            Value::String(_) => {
                spec.insert("version".into(), v.clone());
            }
            Value::Table(t) => spec = t.clone(),
            _ => return Err(format!("{ctx} phải là phiên bản hoặc một bảng")),
        }
        for (k, v) in &spec {
            let fine = match k.as_str() {
                "version" => v.is_str(),
                "path" => v.as_str().is_some_and(safe_rel),
                "default-features" => v.is_bool(),
                "features" => v.as_array().is_some_and(|a| a.iter().all(Value::is_str)),
                _ => false,
            };
            if !fine {
                return Err(format!(
                    "{ctx}: khóa `{k}` không hợp lệ (chỉ cho phép: version = \"...\", path tương đối không chứa `..`, features = [...], default-features = true/false)"
                ));
            }
        }
        if !spec.contains_key("version") && !spec.contains_key("path") {
            return Err(format!("{ctx}: cần `version` hoặc `path`"));
        }
        Ok(RustDep {
            name: name.to_string(),
            spec,
        })
    }

    fn is_local(&self) -> bool {
        self.spec.contains_key("path")
    }

    fn feature(&self) -> String {
        format!("use_{}", self.name)
    }

    fn module(&self) -> String {
        format!("dg_{}", self.name.replace('-', "_"))
    }
}

pub fn check_grants(m: &Manifest) -> Result<(), String> {
    for d in &m.rust_deps {
        let run = m.runs.get(&d.name);
        if !run.is_some_and(|run| run.iter().any(|r| r == "cargo")) {
            return Err(format!(
                "dg.toml: [rust-deps] `{0}`: cargo chạy `build.rs` và macro của crate với toàn quyền của bạn, nên phải cho phép rõ: thêm `run = [\"cargo\"]` vào [permissions.{0}] (S11)",
                d.name
            ));
        }
    }
    Ok(())
}

struct Bridge<'a> {
    local: bool,
    root: &'a Path,
    dir: PathBuf,
    triple: &'static str,
    rustc: String,
    _alone: fs::File,
}

struct Ready {
    made: RustBinding,
    key: String,
}

fn sha(parts: &[&[u8]]) -> String {
    let mut h = Sha256::new();
    for p in parts {
        h.update((p.len() as u64).to_le_bytes());
        h.update(p);
    }
    toolchain::hex(&h.finalize())[..32].to_string()
}

fn put(path: &Path, text: &str) -> Result<(), String> {
    if fs::read(path).is_ok_and(|now| now == text.as_bytes()) {
        return Ok(());
    }
    toolchain::write_atomic(path, text.as_bytes())
}

impl Crates {
    pub fn direct(&self, header: &str) -> Option<&RustDep> {
        let name = header.strip_suffix(RUST_BINDING)?;
        self.deps.iter().find(|d| d.name == name)
    }

    fn cargo_toml(&self) -> String {
        let mut deps = Table::new();
        let mut features = Table::new();
        for d in &self.deps {
            let mut spec = d.spec.clone();
            if let Some(p) = spec.get("path").and_then(Value::as_str) {
                let at = self.root.join(p).to_string_lossy().replace('\\', "/");
                spec.insert("path".into(), Value::String(at));
            }
            deps.insert(d.name.clone(), Value::Table(spec));
            features.insert(d.feature(), Value::Array(vec![]));
        }
        let mut all: Table = toml::from_str(PROJECT).unwrap_or_default();
        all.insert("dependencies".into(), Value::Table(deps));
        all.insert("features".into(), Value::Table(features));
        all.to_string()
    }

    fn dir(&self) -> Result<PathBuf, String> {
        let id = sha(&[
            env!("CARGO_PKG_VERSION").as_bytes(),
            self.cargo_toml().as_bytes(),
        ]);
        Ok(toolchain::cache_root()?.join("rust").join(id))
    }

    fn open(&self, target: &Target) -> Result<Bridge<'_>, String> {
        let triple = rust_dep::triple(target)
            .ok_or_else(|| format!("crate Rust chưa build được cho `{}`", target.name))?;
        let dir = self.dir()?;
        let src = dir.join("src");
        fs::create_dir_all(&src).map_err(|e| format!("không tạo được {}: {e}", src.display()))?;
        let alone = fs::File::create(dir.join("alone"))
            .and_then(|f| f.lock().map(|()| f))
            .map_err(|e| format!("không khoá được {}: {e}", dir.display()))?;
        mark_as_used(&dir);
        put(&dir.join("Cargo.toml"), &self.cargo_toml())?;
        put(&src.join("bridge.rs"), BRIDGE)?;
        let mods = self.deps.iter().map(|d| {
            format!(
                "#[cfg(feature = \"{}\")]\nmod {};\n",
                d.feature(),
                d.module()
            )
        });
        let lib = format!(
            "#![allow(warnings)]\nmod bridge;\n{}",
            mods.collect::<String>()
        );
        put(&src.join("lib.rs"), &lib)?;
        let bridge = Bridge {
            local: self.deps.iter().any(RustDep::is_local),
            root: &self.root,
            dir,
            triple,
            rustc: rustc_version()?,
            _alone: alone,
        };
        bridge.settle_versions()?;
        Ok(bridge)
    }
}

fn rustc_version() -> Result<String, String> {
    if let Some(known) = RUSTC.get() {
        return Ok(known.clone());
    }
    let mut cmd = toolchain::host_tool("rustc");
    cmd.arg("-vV");
    let told = said(cmd, "rustc", "cài Rust từ https://rustup.rs")?;
    Ok(RUSTC.get_or_init(|| told).clone())
}

fn mark_as_used(dir: &Path) {
    let mark = dir.join("used");
    let _ = fs::write(&mark, "");
    let _ = fs::remove_file(&mark);
}

fn said(mut cmd: Command, tool: &str, hint: &str) -> Result<String, String> {
    let out = cmd
        .stdin(Stdio::null())
        .output()
        .map_err(|e| format!("không chạy được {tool}: {e} ({hint})"))?;
    if out.status.success() {
        return Ok(String::from_utf8_lossy(&out.stdout).into_owned());
    }
    let why = String::from_utf8_lossy(&out.stderr);
    Err(format!("{tool} thất bại ({hint}):\n{}", why.trim_end()))
}

impl Bridge<'_> {
    fn cargo(&self, what: &str) -> Command {
        let mut cmd = toolchain::host_tool("cargo");
        cmd.arg(what)
            .args(["--quiet", "--color", "never"])
            .args(["--target", self.triple, "--target-dir"])
            .arg(self.dir.join("target"))
            .current_dir(&self.dir);
        cmd
    }

    fn said(&self, cmd: Command, what: &str) -> Result<String, String> {
        said(cmd, "cargo", "cài Rust từ https://rustup.rs").map_err(|why| {
            let missing = why.contains("target may not be installed");
            let hint = format!("\ncách sửa: `rustup target add {}`", self.triple);
            format!("{what}: {why}{}", if missing { &hint } else { "" })
        })
    }

    fn settle_versions(&self) -> Result<(), String> {
        let own = self.dir.join("Cargo.lock");
        let given = fs::read_to_string(self.root.join(LOCK)).map(|t| t.replace("\r\n", "\n"));
        let settled = self.dir.join("settled");
        let checked = !self.local || SETTLED.get() == Some(&self.dir);
        match &given {
            Ok(lock) if checked && fs::read(&settled).is_ok_and(|s| s == lock.as_bytes()) => {
                return put(&own, lock);
            }
            Ok(lock) => put(&own, lock)?,
            Err(_) => drop(fs::remove_file(&own)),
        }
        let mut cmd = toolchain::host_tool("cargo");
        cmd.args(["update", "--workspace", "--quiet"])
            .current_dir(&self.dir);
        self.said(cmd, "không chọn được phiên bản cho [rust-deps]")?;
        let now = fs::read_to_string(&own).map_err(|e| format!("{}: {e}", own.display()))?;
        if !given.is_ok_and(|old| old == now) {
            let kept = self.root.join(LOCK);
            toolchain::write_atomic(&kept, now.as_bytes())?;
            eprintln!(
                "ghi chú: đã ghi phiên bản các crate Rust vào {}",
                kept.display()
            );
        }
        toolchain::write_atomic(&settled, now.as_bytes())?;
        let _ = SETTLED.set(self.dir.clone());
        Ok(())
    }

    fn lock(&self) -> Vec<u8> {
        fs::read(self.dir.join("Cargo.lock")).unwrap_or_default()
    }

    fn chosen(&self, dep: &RustDep) -> String {
        let lock: Table =
            toml::from_str(&String::from_utf8_lossy(&self.lock())).unwrap_or_default();
        let all = lock.get("package").and_then(Value::as_array);
        let mut all = all.into_iter().flatten();
        let own = all.find(|p| p["name"].as_str() == Some("dg-bridge"));
        let deps = own.and_then(|p| p.get("dependencies")?.as_array());
        let mut deps = deps.into_iter().flatten().filter_map(Value::as_str);
        let version = deps.find_map(|d| d.strip_prefix(&dep.name)?.strip_prefix(' '));
        match version.and_then(|v| v.split(' ').next()) {
            Some(version) => format!("{}@{version}", dep.name),
            None => dep.name.clone(),
        }
    }

    fn described(&self, dep: &RustDep) -> Result<String, String> {
        let id = sha(&[&self.lock(), self.rustc.as_bytes(), self.triple.as_bytes()]);
        let kept = self
            .dir
            .join("docs")
            .join(id)
            .join(format!("{}.json", dep.name));
        if !dep.is_local() {
            if let Ok(text) = fs::read_to_string(&kept) {
                return Ok(text);
            }
        }
        let docs = self.dir.join("target").join(self.triple).join("doc");
        let mut cmd = self.cargo("rustdoc");
        cmd.args([
            "--package",
            &self.chosen(dep),
            "--lib",
            "--message-format",
            "json-render-diagnostics",
        ])
        .args(["--", "-Zunstable-options", "--output-format", "json"])
        .env("RUSTC_BOOTSTRAP", "1");
        let told = self.said(cmd, &format!("không đọc được crate `{}`", dep.name))?;
        let lib = told
            .lines()
            .filter_map(|l| serde_json::from_str::<serde_json::Value>(l).ok())
            .filter(|v| v["reason"] == "compiler-artifact")
            .filter_map(|v| v["target"]["name"].as_str().map(str::to_string))
            .next_back()
            .unwrap_or_else(|| dep.name.clone())
            .replace('-', "_");
        let text = fs::read_to_string(docs.join(format!("{lib}.json")))
            .map_err(|e| format!("rustdoc không mô tả crate `{}`: {e}", dep.name))?;
        let folder = kept.parent().unwrap_or(&self.dir);
        fs::create_dir_all(folder).map_err(|e| format!("{}: {e}", folder.display()))?;
        toolchain::write_atomic(&kept, text.as_bytes())?;
        Ok(text)
    }

    fn ready(&self, dep: &RustDep) -> Result<Ready, String> {
        let docs = self.described(dep)?;
        let place = sha(&[
            docs.as_bytes(),
            &self.lock(),
            self.rustc.as_bytes(),
            self.triple.as_bytes(),
            BRIDGE.as_bytes(),
        ]);
        let mut rejected = HashMap::new();
        loop {
            let opts = RustOpts {
                rejected: &rejected,
            };
            let made = generate(&docs, &opts)?;
            let key = sha(&[
                place.as_bytes(),
                made.bridge.as_bytes(),
                made.c_header.as_bytes(),
            ]);
            let refused = self.refused(dep, &made, &key)?;
            if refused.is_empty() {
                return Ok(Ready { made, key });
            }
            rejected.extend(refused);
        }
    }

    fn refused(
        &self,
        dep: &RustDep,
        made: &RustBinding,
        key: &str,
    ) -> Result<HashMap<String, String>, String> {
        let kept = self.dir.join("checked").join(format!("{key}.json"));
        let known = fs::read(&kept).ok();
        if let Some(all) = known.and_then(|t| serde_json::from_slice(&t).ok()) {
            return Ok(all);
        }
        let file = format!("{}.rs", dep.module());
        put(&self.dir.join("src").join(&file), &made.bridge)?;
        let mut cmd = self.cargo("check");
        cmd.args(["--features", &dep.feature(), "--message-format", "json"])
            .stdin(Stdio::null());
        let out = cmd
            .output()
            .map_err(|e| format!("không chạy được cargo: {e}"))?;
        let mut refused = HashMap::new();
        let mut others = vec![];
        for v in String::from_utf8_lossy(&out.stdout)
            .lines()
            .filter_map(|l| serde_json::from_str::<serde_json::Value>(l).ok())
            .filter(|v| v["message"]["level"] == "error")
        {
            let spans = v["message"]["spans"]
                .as_array()
                .cloned()
                .unwrap_or_default();
            let line = spans
                .iter()
                .filter(|s| s["file_name"].as_str().is_some_and(|f| f.ends_with(&file)))
                .find_map(|s| s["line_start"].as_u64());
            let name = made
                .functions_at
                .iter()
                .find(|(at, _)| Some(*at as u64) == line);
            match name {
                Some((_, name)) => {
                    let why = v["message"]["message"].as_str().unwrap_or("").to_string();
                    refused.entry(name.clone()).or_insert(why);
                }
                None => others.push(v["message"]["rendered"].as_str().unwrap_or("").to_string()),
            }
        }
        if !out.status.success() && refused.is_empty() {
            let said = String::from_utf8_lossy(&out.stderr);
            return Err(format!(
                "cargo không biên dịch được phần gọi crate `{}`:\n{}{}",
                dep.name,
                others.concat(),
                said.trim_end()
            ));
        }
        let folder = kept.parent().unwrap_or(&self.dir);
        fs::create_dir_all(folder).map_err(|e| format!("{}: {e}", folder.display()))?;
        let text = serde_json::to_vec(&refused).map_err(|e| e.to_string())?;
        toolchain::write_atomic(&kept, &text)?;
        Ok(refused)
    }
}

fn shown_in_editor(dir: &Path, dep: &RustDep) -> PathBuf {
    dir.join("shown").join(format!("{}.json", dep.name))
}

type Shown = (String, Vec<(String, String, String)>);

pub fn binding(
    env: &CEnv,
    target: &Target,
    dep: &RustDep,
    download: bool,
) -> Result<dg_cbind::Binding, String> {
    let shown = shown_in_editor(&env.rust.dir()?, dep);
    if !download {
        let kept = fs::read(&shown).ok();
        let kept: Option<Shown> = kept.and_then(|t| serde_json::from_slice(&t).ok());
        let (dg_src, skipped) = kept.ok_or_else(|| {
            format!(
                "crate `{}` chưa được đọc: chạy `dg check` một lần",
                dep.name
            )
        })?;
        return Ok(dg_cbind::rust::kept(dg_src, skipped));
    }
    let made = env.rust.open(target)?.ready(dep)?.made.binding;
    let skipped = made.skipped.iter();
    let skipped = skipped.map(|s| (s.name.clone(), s.why.clone(), s.fix.clone()));
    let text: Shown = (made.dg_src.clone(), skipped.collect());
    let text = serde_json::to_string(&text).map_err(|e| e.to_string())?;
    let folder = shown.parent().unwrap_or(&shown);
    fs::create_dir_all(folder).map_err(|e| format!("{}: {e}", folder.display()))?;
    put(&shown, &text)?;
    Ok(made)
}

pub fn add_wrappers(
    env: &mut CEnv,
    objects: &mut Vec<PathBuf>,
    program: &dg_ir::Program,
    target: &Target,
    release: bool,
) -> Result<(), String> {
    let headers = program.c_headers.iter();
    let deps: Vec<RustDep> = headers
        .filter_map(|h| env.rust.direct(h))
        .cloned()
        .collect();
    if deps.is_empty() {
        return Ok(());
    }
    let crates = env.rust.clone();
    let bridge = crates.open(target)?;
    let called = program.funcs.iter().filter_map(|f| f.extern_c.as_deref());
    let called: BTreeSet<&str> = called.collect();
    let include = bridge.dir.join("include");
    let mut key = format!("{release}");
    let mut features = vec![];
    for dep in &deps {
        let ready = bridge.ready(dep)?;
        let only = ready.made.only(&called);
        key.push_str(&sha(&[ready.key.as_bytes(), only.as_bytes()]));
        put(
            &bridge.dir.join("src").join(format!("{}.rs", dep.module())),
            &only,
        )?;
        let header = include
            .join(&ready.key)
            .join(format!("{}{RUST_BINDING}", dep.name));
        let folder = header.parent().unwrap_or(&include);
        fs::create_dir_all(folder).map_err(|e| format!("{}: {e}", folder.display()))?;
        put(&header, &ready.made.c_header)?;
        env.include.push(folder.to_path_buf());
        features.push(dep.feature());
    }
    for lib in rust_dep::system_libs(target.os) {
        if !env.libs.iter().any(|l| l == lib) {
            env.libs.push(lib.to_string());
        }
    }
    let kept = bridge.dir.join("built").join(sha(&[key.as_bytes()]));
    let known = fs::read_to_string(&kept).ok().map(PathBuf::from);
    if let Some(lib) = known.filter(|p| !bridge.local && p.is_file()) {
        objects.push(lib);
        return Ok(());
    }
    let mut cmd = bridge.cargo("rustc");
    cmd.args(["--lib", "--crate-type", "staticlib"])
        .args(["--locked", "--message-format", "json-render-diagnostics"])
        .args(["--features", &features.join(",")]);
    if release {
        cmd.arg("--release");
    }
    let text = bridge.said(cmd, "không build được [rust-deps]")?;
    let lib = rust_dep::kept_library(&text)?.ok_or("cargo không tạo ra thư viện tĩnh")?;
    let folder = kept.parent().unwrap_or(&bridge.dir);
    fs::create_dir_all(folder).map_err(|e| format!("{}: {e}", folder.display()))?;
    toolchain::write_atomic(&kept, lib.to_string_lossy().as_bytes())?;
    objects.push(lib);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn using_a_project_makes_it_the_newest_in_the_cache() {
        let dir = std::env::temp_dir().join(format!("dg-used-{}", toolchain::uniq()));
        fs::create_dir_all(&dir).unwrap();
        let old = fs::metadata(&dir).unwrap().modified().unwrap();
        std::thread::sleep(std::time::Duration::from_millis(50));
        mark_as_used(&dir);
        let now = fs::metadata(&dir).unwrap().modified().unwrap();
        fs::remove_dir_all(&dir).unwrap();
        assert!(now > old);
    }

    fn dep(text: &str) -> Result<RustDep, String> {
        let t: Table = text.parse().unwrap();
        let (k, v) = t.iter().next().unwrap();
        RustDep::read(k, v)
    }

    #[test]
    fn a_dependency_is_a_version_or_a_table_of_known_keys() {
        assert_eq!(
            dep("regex = \"1\"").unwrap().spec["version"].as_str(),
            Some("1")
        );
        assert!(dep("a = { path = \"a\", features = [\"x\"], default-features = false }").is_ok());
        for bad in [
            "a = 1",
            "a = { features = [] }",
            "a = { git = \"https://h/a\" }",
            "a = { path = \"../a\" }",
            "a = { version = 1 }",
            "\"a b\" = \"1\"",
        ] {
            assert!(dep(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn nothing_from_the_manifest_escapes_its_field() {
        let crates = Crates {
            deps: vec![dep("a = \"1\\\"\\n[profile.dev]\\nx = \\\"\"").unwrap()],
            root: PathBuf::new(),
        };
        let made: Table = crates.cargo_toml().parse().unwrap();
        let version = made["dependencies"]["a"]["version"].as_str().unwrap();
        assert!(version.contains("[profile.dev]"));
        assert!(made["profile"]["dev"].get("x").is_none());
    }
}
