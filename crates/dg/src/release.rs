//! Release signing + `self-update` pure logic (spec S14): semver compare, npm `dist.integrity`
//! (sha512, base64), tar member extraction and Ed25519 verification. No network/process here;
//! those live in `toolchain.rs`.
//!
//! Release key: the real public key is embedded below (done 2026-12-04). The secret key lives
//! outside the repo (maintainer: `%USERPROFILE%\.dng-release-key\dng-release.key`; back it up —
//! without it no further update can be signed). To rotate: `dg toolchain keygen <dir>`, paste
//! `<dir>/dng-release.pub` into `PUBLIC_KEY_HEX`, rebuild; releases signed with the old key stop
//! verifying for new builds. `npm/pack.sh` signs with `DG_SIGNING_KEY=<path to the secret key>`.
//! Never commit the secret key. The TEST key (tests/fixtures) must never sign releases.

use base64::Engine;
use ed25519_dalek::{Signature, Signer, SigningKey, Verifier, VerifyingKey};
use sha2::{Digest, Sha512};
use std::cmp::Ordering;
use std::path::{Path, PathBuf};

/// Release public key (generated 2026-12-04 with `dg toolchain keygen`; the secret key is kept
/// outside the repo by the maintainer). Tests use the separate TEST key in tests/fixtures.
pub const PUBLIC_KEY_HEX: &str = "ae38597ee03e296a9ecf17e218eb4e8293a29c0d70c32983200bf59735610d15";

/// Name of the binary inside the platform package (`package/<name>`).
pub fn bin_name() -> &'static str {
    if cfg!(windows) {
        "dg.exe"
    } else {
        "dg"
    }
}

/// npm platform suffix of this host (`@dungeon2k/dng-<plat>`).
pub fn platform() -> Result<&'static str, String> {
    match (std::env::consts::OS, std::env::consts::ARCH) {
        ("windows", "x86_64") => Ok("win32-x64"),
        ("linux", "x86_64") => Ok("linux-x64"),
        (os, arch) => Err(format!("chưa có bản phát hành dg cho {arch}-{os}")),
    }
}

type Pre = Vec<String>;

fn parse_ver(v: &str) -> Result<([u64; 3], Pre), String> {
    let bad = || format!("version không hợp lệ: `{v}`");
    let core = v.split('+').next().unwrap_or("");
    let (nums, pre) = match core.split_once('-') {
        Some((n, p)) => (n, p.split('.').map(String::from).collect()),
        None => (core, vec![]),
    };
    let mut out = [0u64; 3];
    let mut it = nums.split('.');
    for o in &mut out {
        *o = it.next().and_then(|s| s.parse().ok()).ok_or_else(bad)?;
    }
    if it.next().is_some() || pre.iter().any(|p: &String| p.is_empty()) {
        return Err(bad());
    }
    Ok((out, pre))
}

fn cmp_pre(a: &Pre, b: &Pre) -> Ordering {
    match (a.is_empty(), b.is_empty()) {
        (true, true) => return Ordering::Equal,
        (true, false) => return Ordering::Greater, // release > prerelease
        (false, true) => return Ordering::Less,
        _ => {}
    }
    for (x, y) in a.iter().zip(b) {
        let o = match (x.parse::<u64>(), y.parse::<u64>()) {
            (Ok(x), Ok(y)) => x.cmp(&y),
            (Ok(_), Err(_)) => Ordering::Less,
            (Err(_), Ok(_)) => Ordering::Greater,
            _ => x.cmp(y),
        };
        if o != Ordering::Equal {
            return o;
        }
    }
    a.len().cmp(&b.len())
}

/// True when `new` is strictly newer than `cur` (semver 2.0 precedence).
pub fn is_newer(new: &str, cur: &str) -> Result<bool, String> {
    let (n, np) = parse_ver(new)?;
    let (c, cp) = parse_ver(cur)?;
    Ok(n.cmp(&c).then_with(|| cmp_pre(&np, &cp)) == Ordering::Greater)
}

/// Checks `bytes` against an npm `dist.integrity` string (`sha512-<base64>`).
pub fn check_integrity(bytes: &[u8], integrity: &str) -> Result<(), String> {
    let b64 = integrity
        .strip_prefix("sha512-")
        .ok_or("dist.integrity không phải sha512")?;
    let want = base64::engine::general_purpose::STANDARD
        .decode(b64)
        .map_err(|_| "dist.integrity không phải base64 hợp lệ")?;
    if want.as_slice() != Sha512::digest(bytes).as_slice() {
        return Err("checksum SHA-512 của gói không khớp dist.integrity, dừng lại".into());
    }
    Ok(())
}

/// Reads `package/<name>` from a gzip tar.
pub fn extract_member(tgz: &[u8], name: &str) -> Result<Vec<u8>, String> {
    let want = format!("package/{name}");
    let mut ar = tar::Archive::new(flate2::read::GzDecoder::new(tgz));
    let bad = |e: std::io::Error| format!("gói tar hỏng: {e}");
    for e in ar.entries().map_err(bad)? {
        let mut e = e.map_err(bad)?;
        if e.path().map_err(bad)?.to_str() == Some(want.as_str()) {
            let mut buf = Vec::new();
            std::io::Read::read_to_end(&mut e, &mut buf).map_err(bad)?;
            return Ok(buf);
        }
    }
    Err(format!("gói không có `{want}`"))
}

fn unhex(s: &str) -> Option<Vec<u8>> {
    let s = s.trim();
    if !s.len().is_multiple_of(2) || !s.is_ascii() {
        return None;
    }
    (0..s.len())
        .step_by(2)
        .map(|i| u8::from_str_radix(&s[i..i + 2], 16).ok())
        .collect()
}

fn hex(b: &[u8]) -> String {
    b.iter().map(|b| format!("{b:02x}")).collect()
}

/// Verifies a raw 64-byte Ed25519 signature over `data`.
pub fn verify_with(data: &[u8], sig: &[u8], pub_hex: &str) -> Result<(), String> {
    let key: [u8; 32] = unhex(pub_hex)
        .and_then(|b| b.try_into().ok())
        .ok_or("khóa công khai phải là 32 byte hex")?;
    let key =
        VerifyingKey::from_bytes(&key).map_err(|e| format!("khóa công khai không hợp lệ: {e}"))?;
    let sig = Signature::from_slice(sig).map_err(|_| "chữ ký phải dài đúng 64 byte")?;
    key.verify(data, &sig)
        .map_err(|_| "chữ ký số không hợp lệ, dừng lại (file có thể bị giả mạo)".to_string())
}

pub fn verify(data: &[u8], sig: &[u8]) -> Result<(), String> {
    verify_with(data, sig, PUBLIC_KEY_HEX)
}

/// Whole-package check used by self-update: integrity first, then signature. Returns the binary.
pub fn open_package(tgz: &[u8], integrity: &str, pub_hex: &str) -> Result<Vec<u8>, String> {
    check_integrity(tgz, integrity)?;
    let bin = extract_member(tgz, bin_name())?;
    let sig = extract_member(tgz, &format!("{}.sig", bin_name()))?;
    verify_with(&bin, &sig, pub_hex)?;
    Ok(bin)
}

const MARK_START: &str = "dg-release=";
const MARK: &str = concat!("dg-release=", env!("CARGO_PKG_VERSION"), ";");

#[inline(never)]
pub fn version() -> &'static str {
    let mark = std::hint::black_box(MARK);
    mark.trim_start_matches(MARK_START).trim_end_matches(';')
}

pub fn version_mark(version: &str) -> String {
    format!("{MARK_START}{version};")
}

pub fn check_version(bin: &[u8], version: &str) -> Result<(), String> {
    let mark = version_mark(version);
    if bin.windows(mark.len()).any(|w| w == mark.as_bytes()) {
        return Ok(());
    }
    Err(format!(
        "file tải về có chữ ký thật nhưng không phải bản {version}, dừng lại (registry có thể đang đưa bản cũ)"
    ))
}

fn sig_path(file: &Path) -> PathBuf {
    let mut s = file.as_os_str().to_owned();
    s.push(".sig");
    s.into()
}

fn io(what: &str, p: &Path, e: std::io::Error) -> String {
    format!("{what} `{}`: {e}", p.display())
}

pub fn keygen(dir: &Path) -> Result<(), String> {
    use std::io::Write;
    std::fs::create_dir_all(dir).map_err(|e| io("không tạo được", dir, e))?;
    let (kp, pp) = (dir.join("dng-release.key"), dir.join("dng-release.pub"));
    let mut seed = [0u8; 32];
    rand_core::RngCore::fill_bytes(&mut rand_core::OsRng, &mut seed);
    let sk = SigningKey::from_bytes(&seed);
    let mut o = std::fs::OpenOptions::new();
    o.write(true).create_new(true); // never overwrite an existing key
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut o, 0o600);
    o.open(&kp)
        .and_then(|mut f| f.write_all(&sk.to_bytes()))
        .map_err(|e| io("không ghi được khóa bí mật", &kp, e))?;
    let h = hex(&sk.verifying_key().to_bytes());
    std::fs::write(&pp, format!("{h}\n")).map_err(|e| io("không ghi được", &pp, e))?;
    println!(
        "khóa bí mật: {}\nkhóa công khai: {}\n{h}",
        kp.display(),
        pp.display()
    );
    Ok(())
}

pub fn sign_file(file: &Path, key: &Path) -> Result<(), String> {
    let seed = std::fs::read(key).map_err(|e| io("không đọc được khóa", key, e))?;
    let seed: [u8; 32] = seed
        .try_into()
        .map_err(|_| "khóa bí mật phải dài đúng 32 byte")?;
    let data = std::fs::read(file).map_err(|e| io("không đọc được", file, e))?;
    let sig = SigningKey::from_bytes(&seed).sign(&data);
    let sp = sig_path(file);
    std::fs::write(&sp, sig.to_bytes()).map_err(|e| io("không ghi được", &sp, e))
}

pub fn verify_file(file: &Path) -> Result<(), String> {
    let data = std::fs::read(file).map_err(|e| io("không đọc được", file, e))?;
    let sp = sig_path(file);
    let sig = std::fs::read(&sp).map_err(|e| io("không đọc được", &sp, e))?;
    verify(&data, &sig)
}

#[cfg(test)]
pub mod tests {
    use super::*;

    /// Secret seed of the TEST key (never signs real releases).
    pub const TEST_SEED: &[u8] = include_bytes!("../tests/fixtures/test-only-release.key");

    pub fn sign_bytes(seed: &[u8], data: &[u8]) -> Vec<u8> {
        let seed: [u8; 32] = seed.try_into().unwrap();
        SigningKey::from_bytes(&seed).sign(data).to_bytes().to_vec()
    }

    pub fn pub_hex(seed: &[u8]) -> String {
        let seed: [u8; 32] = seed.try_into().unwrap();
        hex(&SigningKey::from_bytes(&seed).verifying_key().to_bytes())
    }

    pub fn tgz(files: &[(&str, &[u8])]) -> Vec<u8> {
        let mut b = tar::Builder::new(flate2::write::GzEncoder::new(vec![], Default::default()));
        for (n, d) in files {
            let mut h = tar::Header::new_gnu();
            h.set_size(d.len() as u64);
            h.set_mode(0o644);
            b.append_data(&mut h, format!("package/{n}"), *d).unwrap();
        }
        b.into_inner().unwrap().finish().unwrap()
    }

    pub fn integrity(b: &[u8]) -> String {
        format!(
            "sha512-{}",
            base64::engine::general_purpose::STANDARD.encode(Sha512::digest(b))
        )
    }

    /// The TEST key's secret is in the repo, so it must never be the embedded release key.
    #[test]
    fn embedded_key_is_not_the_test_key() {
        assert_ne!(PUBLIC_KEY_HEX, pub_hex(TEST_SEED));
    }

    #[test]
    fn semver() {
        for (a, b) in [
            ("0.2.0", "0.1.9"),
            ("1.0.0", "1.0.0-rc.1"),
            ("1.0.0-rc.2", "1.0.0-rc.1"),
            ("1.0.0-rc.10", "1.0.0-rc.9"),
            ("1.0.0-alpha.1", "1.0.0-alpha"),
            ("1.0.0-a", "1.0.0-1"),
        ] {
            assert!(is_newer(a, b).unwrap(), "{a} > {b}");
            assert!(!is_newer(b, a).unwrap(), "{b} !> {a}");
        }
        assert!(!is_newer("1.2.3", "1.2.3+build").unwrap());
        assert!(is_newer("x", "1.0.0").is_err());
        assert!(is_newer("1.0", "1.0.0").is_err());
    }

    #[test]
    fn integrity_and_sig() {
        let data = b"binary";
        assert!(check_integrity(data, &integrity(data)).is_ok());
        assert!(check_integrity(b"other", &integrity(data)).is_err());
        assert!(check_integrity(data, "sha1-abc").is_err());
        let (sig, key) = (sign_bytes(TEST_SEED, data), pub_hex(TEST_SEED));
        assert!(verify_with(data, &sig, &key).is_ok());
        assert!(verify_with(b"tampered", &sig, &key).is_err());
        assert!(verify_with(data, &sig[..63], &key).is_err());
        assert!(verify_with(data, &sign_bytes(&[7; 32], data), &key).is_err());
        // a TEST-key signature must not pass the embedded release key
        assert!(verify(data, &sig).is_err());
    }

    #[test]
    fn package_extract() {
        let bin = b"BIN";
        let sig = sign_bytes(TEST_SEED, bin);
        let ok = tgz(&[(bin_name(), bin), (&format!("{}.sig", bin_name()), &sig)]);
        assert_eq!(
            open_package(&ok, &integrity(&ok), &pub_hex(TEST_SEED)).unwrap(),
            bin
        );
        let nosig = tgz(&[(bin_name(), bin)]);
        assert!(open_package(&nosig, &integrity(&nosig), &pub_hex(TEST_SEED)).is_err());
        assert!(open_package(&ok, &integrity(&nosig), &pub_hex(TEST_SEED)).is_err());
    }

    #[test]
    fn keygen_sign_verify_roundtrip() {
        let d = std::env::temp_dir().join(format!("dg-keygen-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        keygen(&d).unwrap();
        assert!(keygen(&d).is_err(), "must not overwrite");
        let f = d.join("f.bin");
        std::fs::write(&f, b"hello").unwrap();
        sign_file(&f, &d.join("dng-release.key")).unwrap();
        let h = std::fs::read_to_string(d.join("dng-release.pub")).unwrap();
        let sig = std::fs::read(sig_path(&f)).unwrap();
        assert!(verify_with(b"hello", &sig, &h).is_ok());
        assert!(verify_file(&f).is_err(), "embedded test key is different");
        let _ = std::fs::remove_dir_all(&d);
    }
}
