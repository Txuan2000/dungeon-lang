//! `dng add` for Dungeon packages: `@owner/name[@req]`, `name --path DIR`, `name --git URL --tag T`.
//! dng.toml is edited as text (one inserted line) so comments, order and line endings survive.
use crate::{cdeps, pkg, registry};
use std::path::Path;

const USAGE: &str = "cách dùng: dng add @chủ/tên[@phiên-bản] | dng add <tên> --path DIR | dng add <tên> --git URL --tag TAG [--index URL]";

/// Does this `dng add` invocation target a Dungeon package (rather than the built-in C catalog)?
pub fn is_package_spec(args: &[String]) -> bool {
    args.len() != 1 || args[0].starts_with(['@', '-'])
}

pub fn run(args: &[String]) -> Result<(), String> {
    let (mut spec, mut path, mut git, mut tag, mut index) = (None, None, None, None, None);
    let mut it = args.iter();
    while let Some(a) = it.next() {
        let slot = match a.as_str() {
            "--path" => &mut path,
            "--git" => &mut git,
            "--tag" => &mut tag,
            "--index" => &mut index,
            _ if !a.starts_with("--") && spec.is_none() => {
                spec = Some(a.clone());
                continue;
            }
            _ => return Err(USAGE.into()),
        };
        *slot = Some(
            it.next()
                .ok_or_else(|| format!("`{a}` cần một giá trị"))?
                .clone(),
        );
    }
    let spec = spec.ok_or(USAGE)?;
    let (name, line, req) = match (&path, &git, &tag) {
        (None, None, None) => {
            let (name, req) = match spec[1..].split_once('@') {
                Some((n, r)) => (format!("@{n}"), Some(r.to_string())),
                None => (spec.clone(), None),
            };
            if !name.starts_with('@') {
                return Err(format!(
                    "`{name}`: gói registry phải có tên `@chủ/tên`; gói path/git cần `--path` hoặc `--git`+`--tag`"
                ));
            }
            (name, String::new(), Some(req))
        }
        (Some(p), None, None) => (
            spec.clone(),
            format!("{spec} = {{ path = {} }}", quote(p)),
            None,
        ),
        (None, Some(g), Some(t)) => (
            spec.clone(),
            format!("{spec} = {{ git = {}, tag = {} }}", quote(g), quote(t)),
            None,
        ),
        _ => return Err(USAGE.into()),
    };
    let text = std::fs::read_to_string("dng.toml").map_err(|_| {
        "không thấy dng.toml trong thư mục hiện tại (tạo project bằng `dng new`)".to_string()
    })?;
    let os = crate::host_target()?.os;
    let mut m = cdeps::parse_manifest(&text, os)?;
    if index.is_some() {
        m.registry_index = index.clone();
    }
    if m.deps.iter().any(|d| d.name == name) {
        return Err(format!(
            "dng.toml đã có `{name}` trong [deps]; sửa trực tiếp hoặc dùng `dng update {name}`"
        ));
    }
    let line = match req {
        Some(req) => {
            let req = match req {
                Some(r) if r.starts_with(|c: char| c.is_ascii_digit()) => format!("^{r}"),
                Some(r) => r,
                None => latest(&m, &name)?,
            };
            format!("{} = {}", quote(&name), quote(&req))
        }
        None => line,
    };
    let new = insert_dep(&text, &line);
    let mut m = cdeps::parse_manifest(&new, os)?;
    m.registry_index = index.or(m.registry_index);
    let root = std::path::absolute(Path::new(".")).map_err(|e| e.to_string())?;
    // Unlock::One: newest satisfying registry version, and no package script runs (adding is not building).
    pkg::resolve_with(&m, &root, false, pkg::Unlock::One(&name))?;
    std::fs::write("dng.toml", new).map_err(|e| format!("không ghi được dng.toml: {e}"))?;
    println!("đã thêm `{name}` vào [deps] của dng.toml và cập nhật dng.lock");
    Ok(())
}

fn quote(s: &str) -> String {
    let mut o = String::from("\"");
    for c in s.chars() {
        if c == '\\' || c == '"' {
            o.push('\\');
        }
        o.push(c);
    }
    o.push('"');
    o
}

/// `^X.Y` of the newest non-yanked version in the index.
fn latest(m: &cdeps::Manifest, name: &str) -> Result<String, String> {
    let v = registry::Index::new(m, false)?
        .versions(name)?
        .into_iter()
        .filter(|v| !v.yanked)
        .map(|v| v.version)
        .max()
        .ok_or_else(|| format!("gói `{name}` không có phiên bản nào chưa bị yanked"))?;
    Ok(format!("^{}.{}", v.0, v.1))
}

/// Inserts `line` as the last entry of `[deps]` (creating the table at the end if missing).
fn insert_dep(text: &str, line: &str) -> String {
    let eol = if text.contains("\r\n") { "\r\n" } else { "\n" };
    let lines: Vec<&str> = text.split_inclusive('\n').collect();
    let header = |l: &&str| {
        l.trim() == "[deps]" || l.trim().starts_with("[deps] ") || l.trim().starts_with("[deps]#")
    };
    let Some(h) = lines.iter().position(header) else {
        let mut s = text.to_string();
        if !s.is_empty() && !s.ends_with('\n') {
            s.push_str(eol);
        }
        if !s.is_empty() {
            s.push_str(eol);
        }
        return format!("{s}[deps]{eol}{line}{eol}");
    };
    // end of the section: before the next table header, then back over trailing blank lines
    let mut end = lines[h + 1..]
        .iter()
        .position(|l| l.trim_start().starts_with('['))
        .map_or(lines.len(), |p| h + 1 + p);
    while end > h + 1 && lines[end - 1].trim().is_empty() {
        end -= 1;
    }
    let mut out: String = lines[..end].concat();
    if !out.ends_with('\n') {
        out.push_str(eol);
    }
    out.push_str(line);
    out.push_str(eol);
    out.push_str(&lines[end..].concat());
    out
}

#[cfg(test)]
mod tests {
    use super::insert_dep;

    #[test]
    fn inserts_after_last_entry_and_keeps_the_rest() {
        let t = "# top\n[package]\nname = \"a\"\n\n[deps]\n# c\nx = { path = \"../x\" } # k\n\n[c-deps.raylib]\nurl = \"u\"\n";
        let want = "# top\n[package]\nname = \"a\"\n\n[deps]\n# c\nx = { path = \"../x\" } # k\nY = 1\n\n[c-deps.raylib]\nurl = \"u\"\n";
        assert_eq!(insert_dep(t, "Y = 1"), want);
        assert_eq!(
            insert_dep("[package]\nname = \"a\"", "Y = 1"),
            "[package]\nname = \"a\"\n\n[deps]\nY = 1\n"
        );
        assert_eq!(insert_dep("[deps]\r\n", "Y = 1"), "[deps]\r\nY = 1\r\n");
    }
}
