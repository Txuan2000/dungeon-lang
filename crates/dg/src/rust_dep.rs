use crate::cdeps::{CDep, Manifest, Resolved};
use crate::{toolchain, Target};
use sha2::{Digest, Sha256};
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

const TRIPLES: [(&str, &str); 10] = [
    ("windows-x64", "x86_64-pc-windows-gnu"),
    ("windows-arm64", "aarch64-pc-windows-gnullvm"),
    ("wasm32", "wasm32-wasip1"),
    ("linux-x64", "x86_64-unknown-linux-musl"),
    ("linux-arm64", "aarch64-unknown-linux-musl"),
    ("linux-riscv64", "riscv64gc-unknown-linux-musl"),
    ("linux-x64-gnu", "x86_64-unknown-linux-gnu"),
    ("linux-arm64-gnu", "aarch64-unknown-linux-gnu"),
    ("macos-x64", "x86_64-apple-darwin"),
    ("macos-arm64", "aarch64-apple-darwin"),
];

pub fn system_libs(os: &str) -> &'static [&'static str] {
    match os {
        "windows" => &[
            "unwind",
            "kernel32",
            "ntdll",
            "userenv",
            "ws2_32",
            "dbghelp",
            "bcrypt",
            "advapi32",
            "api-ms-win-core-synch-l1-2-0",
        ],
        "linux" => &["unwind", "pthread", "dl", "m"],
        _ => &[],
    }
}

pub fn triple(target: &Target) -> Option<&'static str> {
    let found = TRIPLES.iter().find(|(name, _)| *name == target.name);
    found.map(|(_, triple)| *triple)
}

fn granted(m: &Manifest, dep: &CDep, tool: &str) -> bool {
    m.runs
        .get(dep.grant())
        .is_some_and(|run| run.iter().any(|r| r == tool))
}

pub fn check_grant(m: &Manifest, dep: &CDep) -> Result<(), String> {
    if granted(m, dep, "cargo") {
        return Ok(());
    }
    Err(format!(
        "c-dep `{}`: cargo chạy `build.rs` và macro của crate với toàn quyền của bạn, nên phải cho phép rõ: thêm `run = [\"cargo\"]` vào [permissions.{}] (S11)",
        dep.name,
        dep.grant()
    ))
}

fn header_name(dep: &CDep) -> String {
    let own = dep.name.rsplit('/').next().unwrap_or(&dep.name);
    format!("{own}.h")
}

pub fn header_dir(root: &Path, dep: &CDep) -> PathBuf {
    root.join("build").join("rust").join(&dep.name)
}

pub fn write_header(m: &Manifest, root: &Path, dep: &CDep, dir: &Path) -> Result<(), String> {
    let name = header_name(dep);
    if dep
        .include
        .iter()
        .any(|i| dir.join(i).join(&name).is_file())
    {
        return Ok(());
    }
    if !granted(m, dep, "cbindgen") {
        return Err(format!(
            "c-dep `{}`: không thấy `{name}` trong `include`; hãy kèm header đó, hoặc cho phép sinh nó bằng `run = [\"cargo\", \"cbindgen\"]` trong [permissions.{}]",
            dep.name,
            dep.grant()
        ));
    }
    let out = header_dir(root, dep);
    fs::create_dir_all(&out).map_err(|e| format!("không tạo được {}: {e}", out.display()))?;
    let mut cmd = toolchain::host_tool("cbindgen");
    cmd.args(["--lang", "c", "--output"])
        .arg(out.join(&name))
        .current_dir(dir);
    run(cmd, dep, "cbindgen", "cài bằng `cargo install cbindgen`")
}

pub fn staticlib(r: &Resolved, target: &Target, release: bool) -> Result<PathBuf, String> {
    let dep = &r.dep;
    let triple = triple(target).ok_or_else(|| {
        let name = target.name;
        format!(
            "c-dep `{}`: crate Rust chưa build được cho `{name}`",
            dep.name
        )
    })?;
    let mut cmd = toolchain::host_tool("cargo");
    cmd.args(["rustc", "--lib", "--crate-type", "staticlib", "--locked"])
        .args(["--quiet", "--message-format", "json-render-diagnostics"])
        .args(["--target", triple, "--target-dir"])
        .arg(&r.build_dir)
        .current_dir(&r.root);
    if release {
        cmd.arg("--release");
    }
    let hint = format!("cần cargo và `rustup target add {triple}`; crate phải có Cargo.lock");
    let text = output(cmd, dep, "cargo", &hint)?;
    kept_library(&text)?
        .ok_or_else(|| format!("c-dep `{}`: cargo không tạo ra thư viện tĩnh", dep.name))
}

pub fn kept_library(cargo: &str) -> Result<Option<PathBuf>, String> {
    let built = cargo
        .lines()
        .filter_map(|l| serde_json::from_str::<serde_json::Value>(l).ok())
        .filter(|v| v["reason"] == "compiler-artifact")
        .filter_map(|v| v["filenames"].as_array().cloned())
        .next_back()
        .and_then(|files| {
            let paths = files.iter().filter_map(|f| f.as_str());
            paths
                .map(PathBuf::from)
                .find(|p| p.extension().is_some_and(|e| e == "a"))
        });
    let Some(built) = built else { return Ok(None) };
    let bytes = fs::read(&built).map_err(|e| format!("{}: {e}", built.display()))?;
    let hash = &toolchain::hex(&Sha256::digest(&bytes))[..32];
    let kept = toolchain::object_dir()?.join(format!("{hash}.a"));
    if !kept.is_file() {
        toolchain::write_atomic(&kept, &bytes)?;
    }
    Ok(Some(kept))
}

fn run(cmd: Command, dep: &CDep, tool: &str, hint: &str) -> Result<(), String> {
    output(cmd, dep, tool, hint).map(|_| ())
}

fn output(mut cmd: Command, dep: &CDep, tool: &str, hint: &str) -> Result<String, String> {
    let out = cmd
        .stdin(Stdio::null())
        .output()
        .map_err(|e| format!("c-dep `{}`: không chạy được {tool}: {e} ({hint})", dep.name))?;
    if out.status.success() {
        return Ok(String::from_utf8_lossy(&out.stdout).into_owned());
    }
    let why = String::from_utf8_lossy(&out.stderr);
    Err(format!(
        "c-dep `{}`: {tool} thất bại ({hint}):\n{}",
        dep.name,
        why.trim_end()
    ))
}

#[cfg(test)]
mod tests {
    #[test]
    fn every_target_with_c_can_build_a_rust_crate() {
        let known = |name| super::TRIPLES.iter().any(|(t, _)| *t == name);
        let missing: Vec<_> = crate::TARGETS
            .iter()
            .map(|t| t.name)
            .filter(|name| !known(*name))
            .collect();
        assert_eq!(missing, ["js"]);
    }
}
