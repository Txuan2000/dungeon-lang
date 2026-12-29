use crate::cdeps::{self, Manifest, PkgSource, Source};
use crate::{registry, submit, toolchain};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::fs;
use std::path::Path;

const USAGE: &str =
    "cách dùng: dg publish @chủ/tên --url https://.../tên-1.2.0.tar.gz [--submit | --index URL]";
const EXTRA: [&str; 3] = ["readme", "license", "changelog"];

pub fn run(args: &[String]) -> Result<(), String> {
    let (mut full, mut url, mut index) = (None, None, None);
    let mut sends = false;
    let mut it = args.iter();
    while let Some(a) = it.next() {
        match a.as_str() {
            "--url" => url = it.next().cloned(),
            "--submit" => sends = true,
            "--index" => index = it.next().cloned(),
            n if n.starts_with('@') && full.is_none() => full = Some(n.to_string()),
            _ => return Err(USAGE.into()),
        }
    }
    let (full, url) = (full.ok_or(USAGE)?, url.ok_or(USAGE)?);
    let text =
        fs::read_to_string("dg.toml").map_err(|_| "không thấy dg.toml trong thư mục hiện tại")?;
    let os = crate::host_target()?.os;
    let mut m = cdeps::parse_package_manifest(&text, os)
        .map_err(|e| format!("{e}\n(gói khác sẽ đọc dg.toml này như một gói phụ thuộc)"))?;
    m.registry_index = index.or(m.registry_index);
    let (version, deps) = check(&m, &full, &url)?;
    let top = format!("{}-{version}", m.name);
    let release = match sends {
        true if m.registry_index.is_some() => {
            return Err(
                "`--submit` chỉ gửi tới registry mặc định, không dùng cùng index khác".into(),
            )
        }
        true => Some(submit::release_of(&url, &format!("{top}.tar.gz"))?),
        false => None,
    };
    let known = registry::Index::new(&m, false)?.published(&full)?;
    let mut list = known.unwrap_or_else(|| json!({ "versions": [] }));
    let versions = list["versions"]
        .as_array_mut()
        .ok_or("index thiếu mảng `versions`")?;
    if versions.iter().any(|v| v["version"] == version.as_str()) {
        return Err(format!(
            "`{full}` {version} đã có trong registry; phiên bản đã đăng không sửa được, hãy tăng `version` trong dg.toml"
        ));
    }

    let files = package_files(&m, Path::new("."))?;
    let tgz = pack(Path::new("."), &top, &files)?;
    let sha = toolchain::hex(&Sha256::digest(&tgz));
    versions.push(json!({
        "version": version, "url": url, "sha256": sha, "deps": deps, "yanked": false,
    }));
    let out = Path::new("build").join("publish");
    let entry = out.join("index").join(format!("{}.json", &full[1..]));
    let write = |path: &Path, data: &[u8]| {
        fs::create_dir_all(path.parent().unwrap_or(path))
            .and_then(|_| fs::write(path, data))
            .map_err(|e| format!("không ghi được {}: {e}", path.display()))
    };
    let tarball = out.join(format!("{top}.tar.gz"));
    write(&tarball, &tgz)?;
    let shown = serde_json::to_string_pretty(&list).map_err(|e| e.to_string())?;
    let entry_text = format!("{shown}\n").into_bytes();
    write(&entry, &entry_text)?;
    println!("{} file trong gói:", files.len());
    for f in &files {
        println!("  {f}");
    }
    println!("{} ({} byte, sha256 {sha})", tarball.display(), tgz.len());
    println!("{}", entry.display());
    if let Some(release) = release {
        let package = submit::Package {
            full: &full,
            version: &version,
            sha256: &sha,
            tarball: &tarball,
            entry: &entry_text,
        };
        println!("đang tải lên {url} và mở pull request vào registry...");
        println!("{}", submit::submit(&package, &release, &toolchain::gh)?);
        return Ok(());
    }
    println!("chưa đăng gì lên mạng. Chạy lại với `--submit` để tự làm hai bước sau, hoặc tự làm:");
    println!("  1. tải file .tar.gz lên đúng địa chỉ {url}");
    println!(
        "  2. mở pull request thêm file index vào repo registry, cùng đường dẫn index/{}.json",
        &full[1..]
    );
    Ok(())
}

fn check(m: &Manifest, full: &str, url: &str) -> Result<(String, Value), String> {
    let short = full
        .split_once('/')
        .map(|(owner, n)| (cdeps::valid_name(&owner[1..]), n));
    if short != Some((true, m.name.as_str())) {
        return Err(format!(
            "`{full}` phải có dạng `@chủ/{}`: phần sau `/` trùng `[package] name` trong dg.toml",
            m.name
        ));
    }
    if !url.starts_with("https://") || !url.ends_with(".tar.gz") {
        return Err(format!(
            "`--url` phải là địa chỉ https:// của file .tar.gz, nhận `{url}`"
        ));
    }
    let version = m
        .version
        .clone()
        .ok_or("dg.toml thiếu `version` trong [package]")?;
    registry::parse_version(&version)?;
    let mut deps = serde_json::Map::new();
    for d in &m.deps {
        let PkgSource::Registry { req } = &d.source else {
            return Err(format!(
                "gói registry chỉ được phụ thuộc gói registry, nhưng `{}` khai báo bằng path/git/url",
                d.name
            ));
        };
        deps.insert(d.name.clone(), json!(req));
    }
    Ok((version, Value::Object(deps)))
}

fn package_files(m: &Manifest, root: &Path) -> Result<Vec<String>, String> {
    let mut out = vec!["dg.toml".to_string()];
    let sources = walk(root, "src")?;
    if !sources.iter().any(|f| crate::source::is_source(f)) {
        return Err("thư mục `src/` không có file .dg nào".into());
    }
    out.extend(sources);
    out.extend(m.build_script.clone());
    for d in &m.c_deps {
        if let Source::Path(p) = &d.source {
            out.extend(walk(root, p)?);
        }
    }
    for e in fs::read_dir(root).map_err(|e| e.to_string())?.flatten() {
        let name = e.file_name().to_string_lossy().into_owned();
        let known = EXTRA.iter().any(|x| name.to_lowercase().starts_with(x));
        if known && e.path().is_file() {
            out.push(name);
        }
    }
    out.sort();
    out.dedup();
    Ok(out)
}

fn walk(root: &Path, rel: &str) -> Result<Vec<String>, String> {
    let mut out = vec![];
    let dir = root.join(rel);
    let entries = fs::read_dir(&dir).map_err(|e| format!("không đọc được `{rel}`: {e}"))?;
    for e in entries.flatten() {
        let name = e.file_name().to_string_lossy().into_owned();
        let path = format!("{}/{name}", rel.trim_end_matches('/'));
        let kind = e.file_type().map_err(|e| format!("{path}: {e}"))?;
        if kind.is_symlink() {
            return Err(format!("`{path}` là symlink: gói không chứa symlink được"));
        }
        if name.starts_with('.') {
            continue;
        }
        if kind.is_dir() {
            out.extend(walk(root, &path)?);
        } else {
            out.push(path);
        }
    }
    Ok(out)
}

fn pack(root: &Path, top: &str, files: &[String]) -> Result<Vec<u8>, String> {
    let gz = flate2::write::GzEncoder::new(vec![], flate2::Compression::best());
    let mut tar = tar::Builder::new(gz);
    for f in files {
        let data = fs::read(root.join(f)).map_err(|e| format!("không đọc được `{f}`: {e}"))?;
        let mut h = tar::Header::new_gnu();
        h.set_size(data.len() as u64);
        h.set_mode(0o644);
        h.set_mtime(0);
        h.set_cksum();
        tar.append_data(&mut h, format!("{top}/{f}"), &data[..])
            .map_err(|e| format!("không đóng gói được `{f}`: {e}"))?;
    }
    let gz = tar.into_inner().map_err(|e| e.to_string())?;
    gz.finish().map_err(|e| e.to_string())
}
