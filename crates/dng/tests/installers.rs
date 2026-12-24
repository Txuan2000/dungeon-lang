//! scripts/install.sh and scripts/install.ps1 against a LOCAL fake npm registry (a plain-http server in a
//! thread of this test; never the real registry). The sh tests use a fake shell-script "binary" (they test the
//! download / integrity / SHA256SUMS / verify-and-delete plumbing); the ps1 tests (Windows only) use the
//! freshly built `dng.exe` with a junk signature, i.e. the verify-failure path. The success paths with a
//! really signed package need DNG_TEST_REAL_TARBALLS=<dir with the dungeon2k-dng-*.tgz from npm pack>.

use base64::Engine;
use sha2::{Digest, Sha256, Sha512};
use std::io::{Read, Write};
use std::net::TcpListener;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

/// Unique temp dir, removed on drop (only if it is really ours: inside temp_dir and carrying the prefix).
struct Tmp(PathBuf);
impl Tmp {
    fn new(tag: &str) -> Tmp {
        let p =
            std::env::temp_dir().join(format!("dng-installers-test-{}-{tag}", std::process::id()));
        std::fs::create_dir_all(&p).unwrap();
        Tmp(p)
    }
}
impl Drop for Tmp {
    fn drop(&mut self) {
        let name = self.0.file_name().unwrap().to_string_lossy().into_owned();
        if self.0.starts_with(std::env::temp_dir()) && name.starts_with("dng-installers-test-") {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }
}

fn tgz(files: &[(&str, &[u8])]) -> Vec<u8> {
    let mut b = tar::Builder::new(flate2::write::GzEncoder::new(vec![], Default::default()));
    for (n, d) in files {
        let mut h = tar::Header::new_gnu();
        h.set_size(d.len() as u64);
        h.set_mode(0o644);
        b.append_data(&mut h, format!("package/{n}"), *d).unwrap();
    }
    b.into_inner().unwrap().finish().unwrap()
}

fn sha256(d: &[u8]) -> String {
    Sha256::digest(d)
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

fn integrity(d: &[u8]) -> String {
    format!(
        "sha512-{}",
        base64::engine::general_purpose::STANDARD.encode(Sha512::digest(d))
    )
}

/// Package tarball with a correct SHA256SUMS (`corrupt_sums` breaks the entry of the binary).
fn package(exe: &str, bin: &[u8], sig: &[u8], corrupt_sums: bool) -> Vec<u8> {
    let bin_sum = if corrupt_sums {
        "0".repeat(64)
    } else {
        sha256(bin)
    };
    let sums = format!("{bin_sum}  {exe}\n{}  {exe}.sig\n", sha256(sig));
    tgz(&[
        (exe, bin),
        (&format!("{exe}.sig"), sig),
        ("SHA256SUMS", sums.as_bytes()),
    ])
}

/// Serves `/@dungeon2k/dng-<plat>/<ver>` (metadata JSON) and `/pkg.tgz`; returns the base URL.
fn registry(tarball: Vec<u8>, integrity: String) -> String {
    let l = TcpListener::bind("127.0.0.1:0").unwrap();
    let base = format!("http://{}", l.local_addr().unwrap());
    let meta = format!(
        r#"{{"name":"x","version":"0.1.0-alpha.1","dist":{{"tarball":"{base}/pkg.tgz","integrity":"{integrity}"}}}}"#
    );
    std::thread::spawn(move || {
        for mut s in l.incoming().flatten() {
            let mut buf = [0u8; 4096];
            let n = s.read(&mut buf).unwrap_or(0);
            let req = String::from_utf8_lossy(&buf[..n]).into_owned();
            let path = req.split_whitespace().nth(1).unwrap_or("");
            let (ctype, body): (&str, &[u8]) = if path == "/pkg.tgz" {
                ("application/octet-stream", &tarball)
            } else if path.starts_with("/@dungeon2k/dng-") {
                ("application/json", meta.as_bytes())
            } else {
                let _ = s.write_all(
                    b"HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
                );
                continue;
            };
            let head = format!(
                "HTTP/1.1 200 OK\r\nContent-Type: {ctype}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                body.len()
            );
            let _ = s.write_all(head.as_bytes()).and_then(|_| s.write_all(body));
        }
    });
    base
}

fn fwd(p: &Path) -> String {
    p.to_string_lossy().replace('\\', "/")
}

/// None when this host has no `sh` (the test then does nothing).
fn run_sh(base: &str, dir: &Path, plat: &str) -> Option<Output> {
    let script = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../scripts/install.sh");
    Command::new("sh")
        .arg(fwd(&script))
        .env("DNG_REGISTRY", base)
        .env("DNG_PLATFORM", plat)
        .env("DNG_INSTALL_DIR", fwd(dir))
        .env("DNG_VERSION", "0.1.0-alpha.1")
        .output()
        .ok()
}

fn text(o: &Output) -> String {
    format!(
        "{}{}",
        String::from_utf8_lossy(&o.stdout),
        String::from_utf8_lossy(&o.stderr)
    )
}

const FAKE_OK: &[u8] = b"#!/bin/sh\n[ \"$1\" = toolchain ] && exit 0\necho 'dng 0.0.0 (fake)'\n";
const FAKE_BAD: &[u8] = b"#!/bin/sh\n[ \"$1\" = toolchain ] && exit 1\necho 'dng 0.0.0 (fake)'\n";

fn leftovers(dir: &Path) -> Vec<String> {
    let mut v: Vec<String> = std::fs::read_dir(dir)
        .unwrap()
        .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
        .collect();
    v.sort();
    v
}

#[test]
fn sh_installs_and_verifies() {
    let t = Tmp::new("sh-ok");
    let pkg = package("dng", FAKE_OK, b"sig", false);
    let base = registry(pkg.clone(), integrity(&pkg));
    let Some(o) = run_sh(&base, &t.0, "linux-x64") else {
        return;
    };
    assert!(o.status.success(), "{}", text(&o));
    assert_eq!(leftovers(&t.0), ["dng", "dng.sig"], "{}", text(&o));
    assert_eq!(std::fs::read(t.0.join("dng")).unwrap(), FAKE_OK);
    assert!(text(&o).contains("PATH"), "{}", text(&o));
}

#[test]
fn sh_rejects_integrity_mismatch() {
    let t = Tmp::new("sh-integrity");
    let pkg = package("dng", FAKE_OK, b"sig", false);
    let base = registry(pkg, integrity(b"something else"));
    let Some(o) = run_sh(&base, &t.0, "linux-x64") else {
        return;
    };
    assert!(!o.status.success());
    assert!(text(&o).contains("integrity mismatch"), "{}", text(&o));
    assert!(leftovers(&t.0).is_empty());
}

#[test]
fn sh_rejects_sha256sums_mismatch() {
    let t = Tmp::new("sh-sums");
    let pkg = package("dng", FAKE_OK, b"sig", true);
    let base = registry(pkg.clone(), integrity(&pkg));
    let Some(o) = run_sh(&base, &t.0, "linux-x64") else {
        return;
    };
    assert!(!o.status.success());
    assert!(text(&o).contains("SHA256SUMS mismatch"), "{}", text(&o));
    assert!(leftovers(&t.0).is_empty());
}

#[test]
fn sh_verify_failure_deletes_new_binary_and_keeps_old_install() {
    let t = Tmp::new("sh-verify");
    std::fs::write(t.0.join("dng"), b"old good install").unwrap();
    let pkg = package("dng", FAKE_BAD, b"sig", false);
    let base = registry(pkg.clone(), integrity(&pkg));
    let Some(o) = run_sh(&base, &t.0, "linux-x64") else {
        return;
    };
    assert!(!o.status.success());
    assert!(
        text(&o).contains("failed 'dng toolchain verify'"),
        "{}",
        text(&o)
    );
    assert_eq!(leftovers(&t.0), ["dng"], "{}", text(&o));
    assert_eq!(std::fs::read(t.0.join("dng")).unwrap(), b"old good install");
}

/// Success path with the really signed linux-x64 package from `npm pack`; only runs on a Linux host.
#[cfg(target_os = "linux")]
#[test]
fn sh_installs_real_signed_package_when_available() {
    let Some(pkg) = real_tarball("dng-linux-x64") else {
        return;
    };
    let t = Tmp::new("sh-real");
    let base = registry(pkg.clone(), integrity(&pkg));
    let Some(o) = run_sh(&base, &t.0, "linux-x64") else {
        return;
    };
    assert!(o.status.success(), "{}", text(&o));
    assert_eq!(leftovers(&t.0), ["dng", "dng.sig"], "{}", text(&o));
    let v = Command::new(t.0.join("dng"))
        .arg("--version")
        .output()
        .unwrap();
    assert!(String::from_utf8_lossy(&v.stdout).starts_with("dng "));
}

/// The signed tarball `dungeon2k-<name>-*.tgz` from DNG_TEST_REAL_TARBALLS (see the module doc), if set.
#[allow(dead_code)]
fn real_tarball(name: &str) -> Option<Vec<u8>> {
    let Ok(dir) = std::env::var("DNG_TEST_REAL_TARBALLS") else {
        eprintln!("DNG_TEST_REAL_TARBALLS not set: skipping the signed-package install");
        return None;
    };
    let prefix = format!("dungeon2k-{name}-");
    let p = std::fs::read_dir(dir)
        .unwrap()
        .map(|e| e.unwrap().path())
        .find(|p| {
            p.file_name()
                .unwrap()
                .to_string_lossy()
                .starts_with(&prefix)
        })
        .unwrap_or_else(|| panic!("no {prefix}*.tgz in DNG_TEST_REAL_TARBALLS"));
    Some(std::fs::read(p).unwrap())
}

#[cfg(all(windows, target_arch = "x86_64"))]
fn run_ps1(base: &str, dir: &Path) -> Output {
    let script = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../scripts/install.ps1")
        .canonicalize()
        .unwrap();
    Command::new("powershell.exe")
        .args(["-NoProfile", "-ExecutionPolicy", "Bypass", "-File"])
        .arg(script)
        .env("DNG_REGISTRY", base)
        .env("DNG_INSTALL_DIR", dir)
        .env("DNG_VERSION", "0.1.0-alpha.1")
        .output()
        .unwrap()
}

#[cfg(all(windows, target_arch = "x86_64"))]
#[test]
fn ps1_rejects_integrity_mismatch() {
    let t = Tmp::new("ps-integrity");
    let pkg = package("dng.exe", b"MZ", b"sig", false);
    let base = registry(pkg, integrity(b"something else"));
    let o = run_ps1(&base, &t.0);
    assert!(!o.status.success());
    assert!(text(&o).contains("integrity mismatch"), "{}", text(&o));
    assert!(leftovers(&t.0).is_empty());
}

#[cfg(all(windows, target_arch = "x86_64"))]
#[test]
fn ps1_rejects_sha256sums_mismatch() {
    let t = Tmp::new("ps-sums");
    let pkg = package("dng.exe", b"MZ", b"sig", true);
    let base = registry(pkg.clone(), integrity(&pkg));
    let o = run_ps1(&base, &t.0);
    assert!(!o.status.success());
    assert!(text(&o).contains("SHA256SUMS mismatch"), "{}", text(&o));
    assert!(leftovers(&t.0).is_empty());
}

#[cfg(all(windows, target_arch = "x86_64"))]
#[test]
fn ps1_verify_failure_deletes_new_binary_and_keeps_old_install() {
    let t = Tmp::new("ps-verify");
    std::fs::write(t.0.join("dng.exe"), b"old good install").unwrap();
    // the debug dng.exe is not signed with the release key: its junk .sig must fail `toolchain verify`
    let exe = std::fs::read(env!("CARGO_BIN_EXE_dng")).unwrap();
    let pkg = package("dng.exe", &exe, &[7u8; 64], false);
    let base = registry(pkg.clone(), integrity(&pkg));
    let o = run_ps1(&base, &t.0);
    assert!(!o.status.success());
    assert!(
        text(&o).contains("failed 'dng toolchain verify'"),
        "{}",
        text(&o)
    );
    assert_eq!(leftovers(&t.0), ["dng.exe"], "{}", text(&o));
    assert_eq!(
        std::fs::read(t.0.join("dng.exe")).unwrap(),
        b"old good install"
    );
}

/// Success path with the really signed win32-x64 package from `npm pack` (see the module doc).
#[cfg(all(windows, target_arch = "x86_64"))]
#[test]
fn ps1_installs_real_signed_package_when_available() {
    let Some(pkg) = real_tarball("dng-win32-x64") else {
        return;
    };
    let t = Tmp::new("ps-real");
    let base = registry(pkg.clone(), integrity(&pkg));
    let o = run_ps1(&base, &t.0);
    assert!(o.status.success(), "{}", text(&o));
    assert_eq!(leftovers(&t.0), ["dng.exe", "dng.exe.sig"], "{}", text(&o));
    let v = Command::new(t.0.join("dng.exe"))
        .arg("--version")
        .output()
        .unwrap();
    assert!(String::from_utf8_lossy(&v.stdout).starts_with("dng "));
}
