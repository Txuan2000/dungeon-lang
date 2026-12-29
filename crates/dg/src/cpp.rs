use crate::cdeps::{c_type_bits, is_c_name, CEnv};
use crate::{toolchain, Target};
use dg_cbind::cpp::{generate, CppBinding, CppOpts, CHECK_ALL};
use sha2::{Digest, Sha256};
use std::collections::{BTreeSet, HashMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};

const WRAPPER: &str = "wrapper.cpp";

struct Ready {
    made: CppBinding,
    dir: PathBuf,
}

#[derive(Default)]
struct Seen {
    files: Vec<(PathBuf, String)>,
    absent: Vec<PathBuf>,
    error: Option<String>,
}

pub fn binding(
    env: &CEnv,
    target: &Target,
    header: &str,
    download: bool,
) -> Result<dg_cbind::Binding, String> {
    let zig = toolchain::find_zig(download)?;
    let mut binding = ready(&zig, env, target, header)?.made.binding;
    for s in &mut binding.skipped {
        s.name = s.name.rsplit("::").next().unwrap_or(&s.name).to_string();
    }
    Ok(binding)
}

pub fn add_wrappers(
    env: &mut CEnv,
    objects: &mut Vec<PathBuf>,
    program: &dg_ir::Program,
    target: &Target,
    release: bool,
) -> Result<(), String> {
    let used: BTreeSet<String> = program
        .funcs
        .iter()
        .filter_map(|f| f.extern_c.as_deref())
        .map(|symbol| format!("-D{symbol}_used"))
        .collect();
    let mut dirs = vec![];
    for header in program
        .c_headers
        .iter()
        .filter_map(|h| h.strip_suffix(".dg.h"))
    {
        let zig = toolchain::find_zig(true)?;
        let Ready { made, dir } = ready(&zig, env, target, header)?;
        let own: Vec<String> = used
            .iter()
            .filter(|u| made.wrapper.contains(&u[2..]))
            .cloned()
            .collect();
        objects.push(used_functions(&zig, env, target, &dir, &own, release)?);
        dirs.push(dir);
    }
    if !dirs.is_empty() && !env.libs.iter().any(|l| l == "c++") {
        env.libs.push("c++".to_string());
    }
    env.include.extend(dirs);
    Ok(())
}

fn ready(zig: &Path, env: &CEnv, target: &Target, header: &str) -> Result<Ready, String> {
    if !is_c_name(header) {
        return Err(format!("tên header C++ không hợp lệ: `{header}`"));
    }
    let candidates = env.include.iter().map(|i| i.join(header));
    let Some(found) = candidates.into_iter().find(|p| p.is_file()) else {
        return Err(format!(
            "không tìm thấy `{header}` trong thư mục của file chính hay `include` của `[c-deps]`"
        ));
    };
    let place = place_of(env, target, header, &found);
    let dir = toolchain::cache_root()?.join("cpp").join(&place[..32]);
    let (seen, ast) = declarations(zig, env, target, header, &dir)?;
    if let Some(why) = seen.error {
        return Err(format!(
            "clang không đọc được header C++ `{header}`:\n{why}"
        ));
    }
    let mut key = place;
    for (_, content) in &seen.files {
        key.push_str(content);
    }
    let (c_long_bits, ptr_bits) = c_type_bits(target);
    let mut rejected = HashMap::new();
    loop {
        let made = generate(
            &ast,
            &CppOpts {
                header,
                c_long_bits,
                ptr_bits,
                rejected: &rejected,
            },
        )?;
        let known = rejected.len();
        match accept(zig, env, target, header, &made, &key)? {
            Ok(dir) => return Ok(Ready { made, dir }),
            Err(why) => {
                let mut refused = refused_functions(&why, &made.functions_at);
                if refused.keys().any(|name| name.starts_with("::")) {
                    refused.retain(|name, _| name.starts_with("::"));
                }
                rejected.extend(refused);
            }
        }
        if rejected.len() == known {
            return Err(format!(
                "không biên dịch được lớp bọc của header C++ `{header}`"
            ));
        }
    }
}

fn place_of(env: &CEnv, target: &Target, header: &str, found: &Path) -> String {
    let mut h = Sha256::new();
    let fixed = [
        env!("CARGO_PKG_VERSION"),
        toolchain::ZIG_VERSION,
        target.triple,
        header,
        &found.to_string_lossy(),
    ];
    let flags = env.include_args().into_iter().chain(env.defines.clone());
    for part in fixed.map(String::from).into_iter().chain(flags) {
        h.update(part);
        h.update([0]);
    }
    toolchain::hex(&h.finalize())
}

impl Seen {
    fn is_current(&self) -> bool {
        self.absent.iter().all(|p| !p.is_file())
            && self
                .files
                .iter()
                .all(|(p, sha)| toolchain::file_sha256(p).is_ok_and(|now| now == *sha))
    }
}

fn mentioned(line: &str) -> Vec<(String, bool)> {
    let line = line.trim_start();
    let directive = line
        .strip_prefix('#')
        .and_then(|l| l.trim_start().strip_prefix("include"));
    let probes = line.split("__has_include").skip(1);
    directive
        .into_iter()
        .chain(probes.filter_map(|l| l.trim_start().strip_prefix('(')))
        .filter_map(|l| {
            let l = l.trim_start();
            let (end, quoted) = match l.chars().next()? {
                '"' => ('"', true),
                '<' => ('>', false),
                _ => return None,
            };
            let (name, _) = l[1..].split_once(end)?;
            Some((name.to_string(), quoted))
        })
        .collect()
}

fn opened(clang: &str) -> Vec<PathBuf> {
    clang
        .lines()
        .filter_map(|l| {
            l.trim_start_matches('.')
                .strip_prefix(' ')
                .filter(|_| l.starts_with('.'))
        })
        .filter_map(|p| serde_json::from_str(&format!("\"{p}\"")).ok())
        .collect()
}

pub(crate) fn errors_in_source(clang: &str) -> Option<String> {
    let errors: Vec<&str> = clang
        .lines()
        .filter(|l| !l.contains("error: failed to rename"))
        .filter(|l| {
            l.split_once("error: ").is_some_and(|(at, _)| {
                let at = at.trim_end().trim_end_matches("fatal").trim_end();
                at.strip_suffix(':')
                    .is_some_and(|at| at.ends_with(|c: char| c.is_ascii_digit()))
            })
        })
        .collect();
    (!errors.is_empty()).then(|| errors.join("\n"))
}

fn clang(zig: &Path, env: &CEnv, target: &Target, dir: &Path) -> Result<Command, String> {
    let mut cmd = toolchain::zig_command(zig)?;
    cmd.current_dir(dir)
        .args(["c++", "-w", "-ferror-limit=0", "-target", target.triple])
        .stdin(Stdio::null());
    if target.triple.starts_with("wasm32") {
        cmd.arg("-fno-exceptions");
    }
    cmd.args(env.include_args());
    cmd.args(env.defines.iter().map(|d| format!("-D{d}")));
    Ok(cmd)
}

fn run(mut cmd: Command) -> Result<Output, String> {
    cmd.output()
        .map_err(|e| format!("không chạy được trình biên dịch C++: {e}"))
}

fn declarations(
    zig: &Path,
    env: &CEnv,
    target: &Target,
    header: &str,
    dir: &Path,
) -> Result<(Seen, String), String> {
    let kept = dir.join("ast.json");
    if let Ok(text) = fs::read_to_string(&kept) {
        if let Some((first, ast)) = text.split_once('\n') {
            if let Ok((files, absent, error)) = serde_json::from_str(first) {
                let seen = Seen {
                    files,
                    absent,
                    error,
                };
                if seen.is_current() {
                    return Ok((seen, ast.to_string()));
                }
            }
        }
    }
    let work = dir.join(toolchain::uniq());
    let written = |e: std::io::Error| format!("không ghi được {}: {e}", work.display());
    fs::create_dir_all(&work).map_err(written)?;
    let read = fs::write(work.join("read.cpp"), format!("#include \"{header}\"\n"))
        .map_err(written)
        .and_then(|()| read_ast(zig, env, target, &work));
    let _ = fs::remove_dir_all(&work);
    let (seen, ast) = read?;
    let first = serde_json::to_string(&(&seen.files, &seen.absent, &seen.error))
        .map_err(|e| e.to_string())?;
    toolchain::write_atomic(&kept, format!("{first}\n{ast}").as_bytes())?;
    Ok((seen, ast))
}

fn read_ast(
    zig: &Path,
    env: &CEnv,
    target: &Target,
    work: &Path,
) -> Result<(Seen, String), String> {
    let mut cmd = clang(zig, env, target, work)?;
    cmd.args(["-E", "-H", "read.cpp", "-o", "read.i"]);
    let out = run(cmd)?;
    let said = String::from_utf8_lossy(&out.stderr);
    let (mut seen, system) = headers_of(zig, &env.include, &opened(&said))?;
    if !out.status.success() {
        seen.error = Some(errors_in_source(&said).ok_or_else(|| said.trim_end().to_string())?);
        return Ok((seen, String::new()));
    }
    let prelude: String = system.iter().map(|s| format!("#include <{s}>\n")).collect();
    let at = work.join("system.hpp");
    fs::write(&at, prelude).map_err(|e| format!("không ghi được {}: {e}", at.display()))?;
    let mut cmd = clang(zig, env, target, work)?;
    cmd.args(["-x", "c++-header", "system.hpp", "-o", "system.pch"]);
    let out = run(cmd)?;
    if !out.status.success() {
        return Err(String::from_utf8_lossy(&out.stderr).trim_end().to_string());
    }
    let mut cmd = clang(zig, env, target, work)?;
    cmd.args(["-include-pch", "system.pch", "-fsyntax-only"])
        .args(["-Xclang", "-ast-dump=json", "read.cpp"]);
    let out = run(cmd)?;
    let why = String::from_utf8_lossy(&out.stderr);
    seen.error = errors_in_source(&why);
    if seen.error.is_some() {
        return Ok((seen, String::new()));
    }
    String::from_utf8(out.stdout)
        .ok()
        .filter(|s| s.starts_with('{'))
        .map(|ast| (seen, ast))
        .ok_or_else(|| why.trim_end().to_string())
}

fn headers_of(
    zig: &Path,
    include: &[PathBuf],
    opened: &[PathBuf],
) -> Result<(Seen, Vec<String>), String> {
    let whole = |p: &Path| fs::canonicalize(p).unwrap_or_else(|_| p.to_path_buf());
    let lib = whole(zig.parent().unwrap_or(zig));
    let (system, own): (Vec<PathBuf>, Vec<PathBuf>) = opened
        .iter()
        .map(|p| whole(p))
        .partition(|p| p.starts_with(&lib));
    let system: Vec<String> = system
        .iter()
        .map(|p| p.to_string_lossy().replace('\\', "/"))
        .collect();
    let (mut seen, mut known) = (Seen::default(), HashSet::new());
    let mut wanted = vec![];
    for p in own {
        if !known.insert(p.clone()) {
            continue;
        }
        let text = fs::read(&p).map_err(|e| format!("không đọc được {}: {e}", p.display()))?;
        let beside = p.parent().unwrap_or(Path::new(""));
        for (name, quoted) in String::from_utf8_lossy(&text).lines().flat_map(mentioned) {
            let places = std::iter::once(beside)
                .filter(|_| quoted)
                .chain(include.iter().map(PathBuf::as_path));
            let mut found = false;
            for at in places.map(|d| d.join(&name)) {
                found = at.is_file();
                if found {
                    break;
                }
                if !seen.absent.contains(&at) {
                    seen.absent.push(at);
                }
            }
            let end = format!("/{name}");
            if !found && !wanted.contains(&name) && system.iter().any(|s| s.ends_with(&end)) {
                wanted.push(name);
            }
        }
        seen.files.push((p, toolchain::hex(&Sha256::digest(&text))));
    }
    Ok((seen, wanted))
}

fn accept(
    zig: &Path,
    env: &CEnv,
    target: &Target,
    header: &str,
    made: &CppBinding,
    key: &str,
) -> Result<Result<PathBuf, String>, String> {
    let mut h = Sha256::new();
    for part in [key, &made.c_header, &made.wrapper] {
        h.update(part);
        h.update([0]);
    }
    let id = toolchain::hex(&h.finalize())[..32].to_string();
    let dir = toolchain::cache_root()?.join("cpp").join(id);
    let (accepted, refused) = (dir.join("accepted"), dir.join("refused"));
    if accepted.is_file() {
        return Ok(Ok(dir));
    }
    let known = fs::read_to_string(&refused).ok();
    let why = match known {
        Some(why) => why,
        None => {
            let c_header = dir.join(format!("{header}.dg.h"));
            let parent = c_header.parent().unwrap_or(&dir);
            fs::create_dir_all(parent)
                .map_err(|e| format!("không tạo được {}: {e}", parent.display()))?;
            toolchain::write_atomic(&c_header, made.c_header.as_bytes())?;
            toolchain::write_atomic(&dir.join(WRAPPER), made.wrapper.as_bytes())?;
            let tried = dir.join(format!("{}.tmp", toolchain::uniq()));
            let all = [format!("-D{CHECK_ALL}")];
            let answer = compile(zig, env, target, &dir, &all, false, &tried)?;
            let _ = fs::remove_file(&tried);
            let Err(why) = answer else {
                toolchain::write_atomic(&accepted, b"")?;
                return Ok(Ok(dir));
            };
            if errors_in_source(&why).is_some() {
                toolchain::write_atomic(&refused, why.as_bytes())?;
            }
            why
        }
    };
    if refused_functions(&why, &made.functions_at).is_empty() {
        return Err(format!(
            "clang từ chối lớp bọc của header C++ `{header}`:\n{}",
            why.trim_end()
        ));
    }
    Ok(Err(why))
}

fn used_functions(
    zig: &Path,
    env: &CEnv,
    target: &Target,
    dir: &Path,
    used: &[String],
    release: bool,
) -> Result<PathBuf, String> {
    let id = toolchain::hex(&Sha256::digest(format!("{release} {}", used.join(" "))));
    let object = dir.join(format!("{}.o", &id[..32]));
    if toolchain::is_whole_object(&object) {
        return Ok(object);
    }
    let tmp = dir.join(format!("{}.tmp", toolchain::uniq()));
    compile(zig, env, target, dir, used, release, &tmp)??;
    fs::rename(&tmp, &object).map_err(|e| format!("không ghi được {}: {e}", object.display()))?;
    Ok(object)
}

fn compile(
    zig: &Path,
    env: &CEnv,
    target: &Target,
    dir: &Path,
    which: &[String],
    release: bool,
    object: &Path,
) -> Result<Result<(), String>, String> {
    let mut cmd = clang(zig, env, target, dir)?;
    cmd.args(["-c", if release { "-O2" } else { "-O0" }])
        .arg("-fno-sanitize=undefined")
        .args(toolchain::hardening(target, false))
        .args(which)
        .args(["-I.", WRAPPER, "-o"])
        .arg(object);
    let out = run(cmd)?;
    if out.status.success() {
        return Ok(Ok(()));
    }
    let _ = fs::remove_file(object);
    Ok(Err(String::from_utf8_lossy(&out.stderr).into_owned()))
}

fn refused_functions(
    clang: &str,
    functions_at: &HashMap<usize, String>,
) -> HashMap<String, String> {
    let mut all = HashMap::new();
    let mut error = "";
    for line in clang.lines() {
        if let Some((_, why)) = line.split_once("error: ") {
            error = why;
        }
        let at = line
            .split_once(&format!("{WRAPPER}:"))
            .and_then(|(_, rest)| rest.split(':').next())
            .and_then(|n| n.parse().ok());
        if let Some(name) = at.and_then(|n: usize| functions_at.get(&n)) {
            all.entry(name.clone()).or_insert_with(|| error.to_string());
        }
    }
    all
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn header_names_are_read_from_includes_and_probes() {
        let one = |name: &str, quoted| vec![(name.to_string(), quoted)];
        assert_eq!(mentioned("#include <map>"), one("map", false));
        assert_eq!(mentioned(" # include \"a/b.h\" "), one("a/b.h", true));
        assert_eq!(
            mentioned("#if __has_include( <opt.h>)"),
            one("opt.h", false)
        );
        assert!(mentioned("#include MACRO").is_empty());
        assert!(mentioned("#define include").is_empty());
    }

    #[test]
    fn opened_headers_are_read_from_clang() {
        let said = ". C:\\\\a b\\\\x.hpp\n.. /usr/y.h\nx.hpp:1:2: error: no\n";
        assert_eq!(
            opened(said),
            [PathBuf::from("C:\\a b\\x.hpp"), "/usr/y.h".into()]
        );
    }

    #[test]
    fn only_errors_about_the_source_are_remembered() {
        let said = "x.hpp:3:10: fatal error: 'a.h' file not found\nerror: OutOfMemory\n";
        assert_eq!(errors_in_source(said).unwrap().lines().count(), 1);
        assert_eq!(
            errors_in_source("read.cpp:1:1: error: failed to rename x: FileNotFound"),
            None
        );
    }

    #[test]
    fn every_opened_header_counts_even_one_included_through_a_macro() {
        let dir = std::env::temp_dir().join(format!("dg-opened-{}", toolchain::uniq()));
        let (zig, own) = (dir.join("zig"), dir.join("own"));
        fs::create_dir_all(zig.join("include")).unwrap();
        fs::create_dir_all(&own).unwrap();
        fs::write(zig.join("include/string"), "").unwrap();
        fs::write(own.join("hidden.hpp"), "").unwrap();
        let text = "#include HIDDEN\n#include <string>\n#include <arm_neon.h>\n";
        fs::write(own.join("x.hpp"), text).unwrap();
        let all = [
            own.join("x.hpp"),
            own.join("hidden.hpp"),
            zig.join("include/string"),
        ];
        let (seen, system) =
            headers_of(&zig.join("zig.exe"), std::slice::from_ref(&own), &all).unwrap();
        assert_eq!(seen.files.len(), 2);
        assert_eq!(system, ["string"]);
        assert!(seen.absent.contains(&own.join("arm_neon.h")));
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_changed_or_new_header_makes_the_kept_answer_stale() {
        let dir = std::env::temp_dir().join(format!("dg-seen-{}", toolchain::uniq()));
        fs::create_dir_all(&dir).unwrap();
        let (used, missing) = (dir.join("used.hpp"), dir.join("missing.hpp"));
        fs::write(&used, "1").unwrap();
        let seen = Seen {
            files: vec![(used.clone(), toolchain::file_sha256(&used).unwrap())],
            absent: vec![missing.clone()],
            error: None,
        };
        assert!(seen.is_current());
        fs::write(&missing, "").unwrap();
        assert!(!seen.is_current());
        fs::remove_file(&missing).unwrap();
        fs::write(&used, "2").unwrap();
        assert!(!seen.is_current());
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_function_the_compiler_refuses_is_found_from_the_error_or_its_note() {
        let at = HashMap::from([(7, "make".to_string()), (9, "size".to_string())]);
        let said = "memory:12:3: error: call to deleted constructor\nwrapper.cpp:9:2: note: in instantiation of\n";
        let refused = refused_functions(said, &at);
        assert_eq!(refused.len(), 1);
        assert_eq!(refused["size"], "call to deleted constructor");
        assert!(refused_functions("shapes.hpp:1:1: error: no", &at).is_empty());
    }
}
