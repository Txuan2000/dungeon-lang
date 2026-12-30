use crate::cdeps::{PkgSource, Source};
use crate::toolchain;
use sha2::{Digest, Sha256};
use std::ffi::{OsStr, OsString};
use std::fs;
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::time::{Duration, SystemTime};

const COMPONENTS: [&str; 2] = ["zig", "bitwuzla"];
const FRESH: Duration = Duration::from_secs(3600);
const LOW_DISK: u64 = 2_000_000_000;
const ZIG_NEEDS: &str = "build, run, test, import c/cpp";
const SOLVER_NEEDS: &str = "dg verify";

pub fn is_component(s: &str) -> bool {
    COMPONENTS.contains(&s)
}

fn is_link(md: &fs::Metadata) -> bool {
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        if md.file_attributes() & 0x400 != 0 {
            return true;
        }
    }
    md.file_type().is_symlink()
}

fn is_real_dir(p: &Path) -> bool {
    fs::symlink_metadata(p).is_ok_and(|m| m.is_dir() && !is_link(&m))
}

fn size_of(p: &Path) -> u64 {
    let Ok(md) = fs::symlink_metadata(p) else {
        return 0;
    };
    if is_link(&md) {
        return 0;
    }
    if !md.is_dir() {
        return md.len();
    }
    let mut total = 0;
    let mut stack = vec![p.to_path_buf()];
    while let Some(d) = stack.pop() {
        let Ok(rd) = fs::read_dir(&d) else { continue };
        for e in rd.flatten() {
            let Ok(md) = e.metadata() else { continue };
            if is_link(&md) {
                continue;
            }
            if md.is_dir() {
                stack.push(e.path());
            } else {
                total += md.len();
            }
        }
    }
    total
}

fn newest_change(p: &Path) -> Option<SystemTime> {
    let mut newest = fs::symlink_metadata(p).ok()?.modified().ok()?;
    let mut stack = vec![p.to_path_buf()];
    while let Some(d) = stack.pop() {
        let Ok(rd) = fs::read_dir(&d) else { continue };
        for e in rd.flatten() {
            let Ok(md) = e.metadata() else { continue };
            if let Ok(t) = md.modified() {
                newest = newest.max(t);
            }
            if md.is_dir() && !is_link(&md) {
                stack.push(e.path());
            }
        }
    }
    Some(newest)
}

fn human(bytes: u64) -> String {
    let mb = bytes as f64 / 1_000_000.0;
    if mb >= 1000.0 {
        format!("{:.1} GB", mb / 1000.0)
    } else {
        format!("{mb:.1} MB")
    }
}

fn is_zig_name(n: &str) -> bool {
    n.strip_prefix("zig-").is_some_and(|v| {
        v.starts_with(|c: char| c.is_ascii_digit())
            && v.chars()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '+'))
    })
}

fn is_hash_name(n: &str) -> bool {
    n.len() == 64
        && n.bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

fn is_tmp_name(n: &str) -> bool {
    n.strip_prefix(".tmp-").is_some_and(|r| {
        !r.is_empty()
            && r.chars()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_' | '+'))
    })
}

#[derive(Clone, Copy, PartialEq, Debug)]
enum Scope {
    Toolchain,
    Solver,
}

fn managed(scope: Scope, name: &str) -> bool {
    match scope {
        Scope::Toolchain => is_zig_name(name) || is_tmp_name(name),
        Scope::Solver => is_hash_name(name) || is_tmp_name(name),
    }
}

fn stamp() -> u128 {
    SystemTime::now()
        .duration_since(SystemTime::UNIX_EPOCH)
        .map_or(0, |d| d.as_nanos())
}

fn remove_child(root: &Path, scope: Scope, name: &OsStr) -> Result<u64, String> {
    let n = name.to_str().filter(|n| managed(scope, n)).ok_or_else(|| {
        format!(
            "từ chối: `{}` không phải thứ dg tự tạo",
            name.to_string_lossy()
        )
    })?;
    if !is_real_dir(root) {
        return Err(format!(
            "từ chối: {} không phải thư mục thật (liên kết hoặc không tồn tại)",
            root.display()
        ));
    }
    let path = root.join(n);
    let md = fs::symlink_metadata(&path)
        .map_err(|e| format!("không đọc được {}: {e}", path.display()))?;
    if is_link(&md) || !md.is_dir() {
        return Err(format!(
            "từ chối: {} là liên kết hoặc không phải thư mục, dg không đụng tới",
            path.display()
        ));
    }
    let size = size_of(&path);
    let gone = root.join(format!(".tmp-rm-{}-{}", std::process::id(), stamp()));
    fs::rename(&path, &gone).map_err(|e| {
        format!(
            "không gỡ được {}: {e}\n  có thể đang được dùng; đóng chương trình đang chạy zig/bitwuzla rồi thử lại",
            path.display()
        )
    })?;
    fs::remove_dir_all(&gone).map_err(|e| {
        format!(
            "đã đổi tên {} thành {} nhưng chưa xóa hết: {e}\n  chạy lại `dg toolchain remove --unused` để dọn",
            path.display(),
            gone.display()
        )
    })?;
    Ok(size)
}

#[derive(Clone, Debug, PartialEq)]
enum State {
    Installed,
    Missing,
    Broken(String),
    Unused,
    Unmanaged,
    Unsupported,
}

impl State {
    fn text(&self) -> &'static str {
        match self {
            State::Installed => "đã cài",
            State::Missing => "chưa cài",
            State::Broken(_) => "hỏng",
            State::Unused => "không dùng nữa",
            State::Unmanaged => "không do dg quản lý",
            State::Unsupported => "không hỗ trợ máy này",
        }
    }
}

struct Entry {
    label: String,
    version: String,
    state: State,
    size: u64,
    needs: &'static str,
    root: PathBuf,
    scope: Scope,
    name: Option<OsString>,
}

fn children(dir: &Path) -> Vec<(OsString, fs::Metadata)> {
    let mut v: Vec<_> = fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|e| Some((e.file_name(), fs::symlink_metadata(e.path()).ok()?)))
        .collect();
    v.sort_by(|a, b| a.0.cmp(&b.0));
    v
}

fn first_line(s: &str) -> String {
    s.lines().next().unwrap_or("").to_string()
}

fn classify(out: &mut Vec<Entry>, root: &Path, scope: Scope, skip: Option<&OsStr>, prefix: &str) {
    for (name, md) in children(root) {
        if Some(name.as_os_str()) == skip || (scope == Scope::Toolchain && name == "bitwuzla") {
            continue;
        }
        let text = name.to_string_lossy().into_owned();
        let real = md.is_dir() && !is_link(&md);
        let old = real
            && match scope {
                Scope::Toolchain => is_zig_name(&text),
                Scope::Solver => is_hash_name(&text),
            };
        let (label, version, state) = if old && scope == Scope::Toolchain {
            ("zig".to_string(), text[4..].to_string(), State::Unused)
        } else if old {
            (
                "bitwuzla".to_string(),
                format!("cũ {}", &text[..12]),
                State::Unused,
            )
        } else if real && is_tmp_name(&text) {
            (format!("{prefix}{text}"), "-".to_string(), State::Unused)
        } else {
            (format!("{prefix}{text}"), "-".to_string(), State::Unmanaged)
        };
        out.push(Entry {
            label,
            version,
            size: size_of(&root.join(&name)),
            needs: "",
            root: root.to_path_buf(),
            scope,
            name: (state == State::Unused).then_some(name),
            state,
        });
    }
}

fn scan() -> Result<Vec<Entry>, String> {
    let root = toolchain::toolchain_root()?;
    let mut out = vec![];
    let mut skip_zig = None;
    match toolchain::zig_dist() {
        Err(_) => out.push(Entry {
            label: "zig".into(),
            version: toolchain::ZIG_VERSION.into(),
            state: State::Unsupported,
            size: 0,
            needs: ZIG_NEEDS,
            root: root.clone(),
            scope: Scope::Toolchain,
            name: None,
        }),
        Ok((dist, dir)) => {
            skip_zig = dir.file_name().map(OsStr::to_os_string);
            let state = match fs::symlink_metadata(&dir) {
                Err(_) => State::Missing,
                Ok(m) if is_link(&m) || !m.is_dir() => {
                    State::Broken("không phải thư mục thật".into())
                }
                Ok(_) if !toolchain::zig_installed(dist, &dir) => {
                    State::Broken("thiếu file zig hoặc dấu cài đặt".into())
                }
                Ok(_) => match toolchain::check_zig_exe(dist.exe_sha256, &dir) {
                    Ok(()) => State::Installed,
                    Err(e) => State::Broken(first_line(&e)),
                },
            };
            out.push(Entry {
                label: "zig".into(),
                version: toolchain::ZIG_VERSION.into(),
                size: size_of(&dir),
                state,
                needs: ZIG_NEEDS,
                root: root.clone(),
                scope: Scope::Toolchain,
                name: None,
            });
        }
    }
    classify(&mut out, &root, Scope::Toolchain, skip_zig.as_deref(), "");

    let sroot = toolchain::solver_root()?;
    let mut solver = Entry {
        label: "bitwuzla".into(),
        version: toolchain::SOLVER_VERSION.into(),
        state: State::Missing,
        size: 0,
        needs: SOLVER_NEEDS,
        root: sroot.clone(),
        scope: Scope::Solver,
        name: None,
    };
    let mut current = None;
    match fs::symlink_metadata(&sroot) {
        Err(_) => {
            if toolchain::solver_dist().is_none() {
                solver.state = State::Unsupported;
            }
        }
        Ok(m) if is_link(&m) || !m.is_dir() => {
            solver.state = State::Broken("không phải thư mục thật".into());
        }
        Ok(_) => match toolchain::solver_dist() {
            None => solver.state = State::Unsupported,
            Some(d) => {
                let dir = sroot.join(d.sha256);
                current = Some(OsString::from(d.sha256));
                if fs::symlink_metadata(&dir).is_ok() {
                    solver.size = size_of(&dir);
                    solver.state = if is_real_dir(&dir) && toolchain::solver_exe(&dir).is_file() {
                        State::Installed
                    } else {
                        State::Broken("thiếu file bitwuzla".into())
                    };
                }
            }
        },
    }
    let scan_inside = is_real_dir(&sroot);
    out.push(solver);
    if scan_inside {
        classify(
            &mut out,
            &sroot,
            Scope::Solver,
            current.as_deref(),
            "bitwuzla/",
        );
    }
    Ok(out)
}

pub fn list(args: &[String]) -> Result<(), String> {
    if !args.is_empty() {
        return Err("cách dùng: dg toolchain list".into());
    }
    let entries = scan()?;
    println!(
        "{:<30} {:<14} {:<22} {:>10}  cần cho",
        "thành phần", "phiên bản", "trạng thái", "dung lượng"
    );
    let mut unused = 0;
    let mut total = 0;
    for e in &entries {
        let size = if e.size > 0 {
            human(e.size)
        } else {
            "-".into()
        };
        let mut state = e.state.text().to_string();
        if let State::Broken(why) = &e.state {
            state = format!("hỏng ({why})");
        }
        println!(
            "{:<30} {:<14} {:<22} {:>10}  {}",
            e.label, e.version, state, size, e.needs
        );
        total += e.size;
        if e.state == State::Unused {
            unused += e.size;
        }
    }
    println!(
        "tổng: {}  (thư mục {})",
        human(total),
        toolchain::toolchain_root()?.display()
    );
    if unused > 0 {
        println!(
            "dọn bản cũ và file tạm ({}): dg toolchain remove --unused",
            human(unused)
        );
    }
    Ok(())
}

pub fn install_components(args: &[String]) -> Result<(), String> {
    let (zig, solver) = match args {
        [] => (true, false),
        [n] if n == "zig" => (true, false),
        [n] if n == "bitwuzla" => (false, true),
        [n] if n == "all" => (true, true),
        _ => return Err("cách dùng: dg toolchain install [zig|bitwuzla|all]".into()),
    };
    if zig {
        println!("{}", toolchain::ensure_zig()?.display());
    }
    if solver {
        if toolchain::has_solver() {
            println!("{}", toolchain::ensure_solver()?.display());
        } else if args.first().is_some_and(|a| a == "all") {
            eprintln!("bitwuzla chưa có bản cho máy này, bỏ qua (dg verify không dùng được ở đây)");
        } else {
            toolchain::ensure_solver()?;
        }
    }
    Ok(())
}

pub(crate) fn tree_manifest(
    dir: &Path,
    skip: &[&str],
) -> Result<Vec<(String, u64, String)>, String> {
    let mut files = vec![];
    let mut stack = vec![(dir.to_path_buf(), String::new())];
    while let Some((d, rel)) = stack.pop() {
        let rd = fs::read_dir(&d).map_err(|e| format!("không đọc được {}: {e}", d.display()))?;
        for e in rd {
            let e = e.map_err(|e| format!("không đọc được {}: {e}", d.display()))?;
            let name = e.file_name().to_string_lossy().into_owned();
            let path = format!("{rel}{name}");
            let md = e
                .metadata()
                .map_err(|e| format!("không đọc được {}: {e}", e_path(&d, &name)))?;
            if is_link(&md) {
                return Err(format!("{path} là liên kết, không có trong bản chính thức"));
            }
            if md.is_dir() {
                stack.push((e.path(), format!("{path}/")));
            } else if md.is_file() {
                if rel.is_empty() && skip.contains(&name.as_str()) {
                    continue;
                }
                files.push((path, md.len(), toolchain::file_sha256(&e.path())?));
            } else {
                return Err(format!("{path} không phải file thường"));
            }
        }
    }
    files.sort_by(|a, b| a.0.as_bytes().cmp(b.0.as_bytes()));
    Ok(files)
}

fn e_path(d: &Path, name: &str) -> String {
    d.join(name).display().to_string()
}

pub(crate) fn tree_sha256(dir: &Path, skip: &[&str]) -> Result<String, String> {
    let mut h = Sha256::new();
    for (path, size, sha) in tree_manifest(dir, skip)? {
        h.update(format!("{path}\0{size}\0{sha}\n"));
    }
    Ok(toolchain::hex(&h.finalize()))
}

enum Check {
    Missing,
    Good,
    Bad(Vec<String>),
}

fn check_zig() -> Result<(PathBuf, Check), String> {
    let (dist, dir) = toolchain::zig_dist()?;
    match fs::symlink_metadata(&dir) {
        Err(_) => return Ok((dir, Check::Missing)),
        Ok(m) if is_link(&m) || !m.is_dir() => {
            let why = format!("{} không phải thư mục thật", dir.display());
            return Ok((dir, Check::Bad(vec![why])));
        }
        Ok(_) => {}
    }
    let mut why = vec![];
    if !toolchain::zig_installed(dist, &dir) {
        why.push("thiếu file zig hoặc dấu cài đặt .dg-sha256".to_string());
    }
    match toolchain::file_sha256(&toolchain::zig_exe(&dir)) {
        Ok(h) if h == dist.exe_sha256 => {}
        Ok(_) => why.push("file chạy zig không khớp SHA-256 bản chính thức".into()),
        Err(e) => why.push(e),
    }
    let skip = [toolchain::MARKER, toolchain::ZIG_CHECKED];
    match tree_sha256(&dir, &skip) {
        Ok(h) if h == dist.tree_sha256 => {}
        Ok(h) => why.push(format!(
            "nội dung thư mục không khớp bản chính thức\n    mong đợi: {}\n    nhận được: {h}",
            dist.tree_sha256
        )),
        Err(e) => why.push(e),
    }
    let check = if why.is_empty() {
        Check::Good
    } else {
        Check::Bad(why)
    };
    Ok((dir, check))
}

fn check_solver() -> Option<(PathBuf, Check)> {
    let dist = toolchain::solver_dist()?;
    let dir = toolchain::solver_root().ok()?.join(dist.sha256);
    let exe = toolchain::solver_exe(&dir);
    if fs::symlink_metadata(&dir).is_err() {
        return Some((dir, Check::Missing));
    }
    let why = if !is_real_dir(&dir) {
        Some(format!("{} không phải thư mục thật", dir.display()))
    } else {
        match toolchain::file_sha256(&exe) {
            Ok(h) if h == dist.exe_sha256 => None,
            Ok(_) => Some("file chạy bitwuzla không khớp SHA-256 bản chính thức".into()),
            Err(e) => Some(e),
        }
    };
    Some((dir, why.map_or(Check::Good, |w| Check::Bad(vec![w]))))
}

pub fn verify(args: &[String]) -> Result<ExitCode, String> {
    let names: Vec<&str> = if args.is_empty() {
        COMPONENTS.to_vec()
    } else {
        args.iter().map(String::as_str).collect()
    };
    let explicit = !args.is_empty();
    let (mut any, mut broken) = (false, false);
    for name in names {
        let (version, found) = match name {
            "zig" => (toolchain::ZIG_VERSION, Some(check_zig()?)),
            _ => (toolchain::SOLVER_VERSION, check_solver()),
        };
        let Some((dir, check)) = found else {
            if explicit {
                println!("{name}: chưa có bản cho máy này, không có gì để kiểm tra");
            }
            continue;
        };
        match check {
            Check::Missing => {
                if explicit {
                    println!("{name} {version}: chưa cài, không có gì để kiểm tra");
                }
            }
            Check::Good => {
                any = true;
                println!("{name} {version}: nguyên vẹn ({})", dir.display());
            }
            Check::Bad(why) => {
                any = true;
                broken = true;
                println!("{name} {version}: HỎNG ({})", dir.display());
                for w in why {
                    println!("  - {w}");
                }
                println!("  sửa: dg toolchain remove {name}  rồi  dg toolchain install {name}");
            }
        }
    }
    if !any && !explicit {
        println!("chưa cài thành phần nào để kiểm tra (zig, bitwuzla tự tải khi cần)");
    }
    Ok(if broken {
        ExitCode::from(1)
    } else {
        ExitCode::SUCCESS
    })
}

fn report_removed(label: &str, freed: u64, total: &mut u64) {
    *total += freed;
    println!("đã gỡ {label} ({})", human(freed));
}

fn remove_component(name: &str) -> Result<u64, String> {
    if name == "zig" {
        let (_, dir) = toolchain::zig_dist()?;
        let Some(leaf) = dir.file_name() else {
            return Err("không xác định được thư mục zig".into());
        };
        if fs::symlink_metadata(&dir).is_err() {
            println!("zig chưa cài, không có gì để gỡ");
            return Ok(0);
        }
        let freed = remove_child(&toolchain::toolchain_root()?, Scope::Toolchain, leaf)?;
        println!("đã gỡ zig {} ({})", toolchain::ZIG_VERSION, human(freed));
        return Ok(freed);
    }
    let Some(dist) = toolchain::solver_dist() else {
        return Err("bitwuzla chưa có bản cho máy này".into());
    };
    let root = toolchain::solver_root()?;
    if fs::symlink_metadata(root.join(dist.sha256)).is_err() {
        println!("bitwuzla chưa cài, không có gì để gỡ");
        return Ok(0);
    }
    let freed = remove_child(&root, Scope::Solver, OsStr::new(dist.sha256))?;
    if is_real_dir(&root) && fs::read_dir(&root).is_ok_and(|mut d| d.next().is_none()) {
        let _ = fs::remove_dir(&root);
    }
    println!(
        "đã gỡ bitwuzla {} ({})",
        toolchain::SOLVER_VERSION,
        human(freed)
    );
    Ok(freed)
}

fn remove_unused(min_age: Duration) -> Result<ExitCode, String> {
    let mut total = 0;
    let mut failed = false;
    let mut found = false;
    for e in scan()? {
        let Some(name) = e.name.filter(|_| e.state == State::Unused) else {
            continue;
        };
        found = true;
        let leaf = name.to_string_lossy();
        let path = e.root.join(&name);
        let in_progress = is_tmp_name(&leaf)
            && !leaf.starts_with(".tmp-rm-")
            && newest_change(&path).is_some_and(|t| t.elapsed().is_ok_and(|a| a < min_age));
        if in_progress {
            println!("bỏ qua {leaf}: mới thay đổi, có thể đang cài dở (thử lại sau)");
            continue;
        }
        match remove_child(&e.root, e.scope, &name) {
            Ok(freed) => report_removed(&format!("{} {}", e.label, e.version), freed, &mut total),
            Err(err) => {
                failed = true;
                eprintln!("lỗi: {err}");
            }
        }
    }
    if !found {
        println!("không có gì để dọn");
    } else {
        println!("đã giải phóng {}", human(total));
    }
    Ok(if failed {
        ExitCode::from(1)
    } else {
        ExitCode::SUCCESS
    })
}

pub fn remove(args: &[String]) -> Result<ExitCode, String> {
    match args {
        [n] if n == "--unused" => remove_unused(FRESH),
        [n] if is_component(n) => {
            let freed = remove_component(n)?;
            if freed > 0 {
                println!("đã giải phóng {}", human(freed));
            }
            Ok(ExitCode::SUCCESS)
        }
        _ => Err("cách dùng: dg toolchain remove <zig|bitwuzla> | --unused\n  thư mục khác trong ~/.dg/toolchain không do dg quản lý nên dg không bao giờ xóa".into()),
    }
}

fn find_in_path(name: &str, path: &OsStr) -> Option<PathBuf> {
    let names: Vec<String> = if cfg!(windows) {
        ["exe", "cmd", "bat", "com"]
            .iter()
            .map(|e| format!("{name}.{e}"))
            .collect()
    } else {
        vec![name.to_string()]
    };
    for dir in std::env::split_paths(path) {
        if !dir.is_absolute() {
            continue;
        }
        for n in &names {
            let p = dir.join(n);
            let Ok(md) = fs::metadata(&p) else { continue };
            if !md.is_file() || md.len() == 0 {
                continue;
            }
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                if md.permissions().mode() & 0o111 == 0 {
                    continue;
                }
            }
            return Some(p);
        }
    }
    None
}

#[derive(Default)]
struct Report {
    problems: u32,
}

impl Report {
    fn ok(&self, msg: impl std::fmt::Display) {
        println!("  [ok]  {msg}");
    }
    fn skip(&self, msg: impl std::fmt::Display) {
        println!("  [--]  {msg}");
    }
    fn warn(&self, msg: impl std::fmt::Display) {
        println!("  [!!]  {msg}");
    }
    fn bad(&mut self, msg: impl std::fmt::Display) {
        self.problems += 1;
        println!("  [lỗi] {msg}");
    }
}

fn doctor_tools(r: &Report) {
    let path = toolchain::search_path();
    let python: &[&str] = if cfg!(windows) {
        &["python", "py"]
    } else {
        &["python3", "python"]
    };
    let tools: [(&str, &[&str], &str, &str); 5] = [
        (
            "git",
            &["git"],
            "dg add --git, gói từ git",
            "https://git-scm.com",
        ),
        (
            "gh",
            &["gh"],
            "dg publish --submit",
            "https://cli.github.com",
        ),
        (
            "node",
            &["node"],
            "dg run --target js",
            "https://nodejs.org",
        ),
        (
            "python",
            python,
            "dg build --python, C dep dùng script python",
            "https://www.python.org",
        ),
        (
            "gdb/lldb",
            &["gdb", "lldb"],
            "gỡ lỗi chương trình build bằng -g",
            "cài gdb hoặc lldb (hoặc Visual Studio trên Windows)",
        ),
    ];
    for (label, names, used, how) in tools {
        match names.iter().find_map(|n| find_in_path(n, &path)) {
            Some(p) => r.ok(format!("{label}: {} (dùng cho {used})", p.display())),
            None => r.skip(format!(
                "{label}: không thấy trong PATH; dùng cho {used}; lấy tại {how}"
            )),
        }
    }
}

fn doctor_project(r: &mut Report) {
    let Ok(cwd) = std::env::current_dir() else {
        return;
    };
    let Some(root) = cwd.ancestors().find(|d| d.join("dg.toml").is_file()) else {
        r.skip("không ở trong project (không thấy dg.toml)");
        return;
    };
    let text = match fs::read_to_string(root.join("dg.toml")) {
        Ok(t) => t,
        Err(e) => {
            return r.bad(format!(
                "không đọc được {}: {e}",
                root.join("dg.toml").display()
            ))
        }
    };
    let os = match crate::host_target() {
        Ok(t) => t.os,
        Err(e) => return r.bad(e),
    };
    match crate::cdeps::parse_manifest(&text, os) {
        Err(e) => r.bad(format!("dg.toml không hợp lệ: {}", first_line(&e))),
        Ok(m) => {
            r.ok(format!("dg.toml hợp lệ ({})", root.display()));
            let downloads = m
                .deps
                .iter()
                .any(|d| !matches!(d.source, PkgSource::Path(_)))
                || m.c_deps
                    .iter()
                    .any(|d| !matches!(d.source, Source::Path(_)));
            if !downloads {
                r.ok("không có dependency tải từ mạng, không cần dg.lock");
            } else if root.join("dg.lock").is_file() {
                r.ok("dg.lock có");
            } else {
                r.warn("có dependency nhưng thiếu dg.lock: chạy `dg install` hoặc `dg build`");
            }
        }
    }
}

pub fn doctor(args: &[String]) -> ExitCode {
    if !args.is_empty() {
        eprintln!("lỗi: cách dùng: dg doctor");
        return ExitCode::from(1);
    }
    let mut r = Report::default();
    println!("dg doctor");
    println!("dg {}", crate::release::version());
    let host = toolchain::host_key();
    if toolchain::zig_dist().is_ok() {
        r.ok(format!("máy {host} được hỗ trợ"));
    } else {
        r.bad(format!(
            "máy {host} chưa được hỗ trợ (không có zig ghim sẵn)"
        ));
    }

    println!("thư mục dg:");
    match (toolchain::dg_home(), toolchain::user_dg_dir()) {
        (Ok(home), Some(want)) if home == want => {
            r.ok(format!("{} ghi được", home.display()));
            match toolchain::free_bytes(&home) {
                Some(f) if f < LOW_DISK => {
                    r.warn(format!("chỉ còn {} trống, zig cần khoảng 0.5 GB để cài", human(f)))
                }
                Some(f) => r.ok(format!("còn {} trống", human(f))),
                None => r.skip("không đọc được dung lượng trống"),
            }
        }
        (Ok(home), _) => r.bad(format!(
            "thư mục người dùng (~/.dg) không ghi được; dg đang dùng {}\n          đặt {} tới thư mục ghi được",
            home.display(),
            if cfg!(windows) { "USERPROFILE" } else { "HOME" }
        )),
        (Err(e), _) => r.bad(first_line(&e)),
    }

    println!("thành phần tải về:");
    match scan() {
        Err(e) => r.bad(first_line(&e)),
        Ok(entries) => {
            for e in &entries {
                if !is_component(&e.label) || e.name.is_some() {
                    continue;
                }
                let what = format!("{} {} (cần cho {})", e.label, e.version, e.needs);
                match &e.state {
                    State::Installed => r.ok(format!("{what}: đã cài, {}", human(e.size))),
                    State::Missing => r.skip(format!(
                        "{what}: chưa cài, tự tải khi cần (tải trước: dg toolchain install {})",
                        e.label
                    )),
                    State::Broken(why) => r.bad(format!(
                        "{what}: hỏng ({why})\n          sửa: dg toolchain remove {0} rồi dg toolchain install {0}",
                        e.label
                    )),
                    State::Unsupported if e.label == "zig" => {
                        r.bad(format!("{what}: máy này chưa được hỗ trợ"))
                    }
                    _ => r.skip(format!("{what}: chưa có bản cho máy này")),
                }
            }
            let unused: u64 = entries
                .iter()
                .filter(|e| e.state == State::Unused)
                .map(|e| e.size)
                .sum();
            if unused > 0 {
                r.skip(format!(
                    "có {} bản cũ hoặc file tạm: dg toolchain remove --unused",
                    human(unused)
                ));
            }
        }
    }

    println!("công cụ tùy chọn:");
    doctor_tools(&r);
    println!("project:");
    doctor_project(&mut r);

    if r.problems == 0 {
        println!("không có vấn đề gì");
        ExitCode::SUCCESS
    } else {
        println!("{} vấn đề cần xử lý", r.problems);
        ExitCode::from(1)
    }
}

pub fn install_project(args: &[String]) -> Result<(), String> {
    if let Some(name) = args.first() {
        return Err(if name.starts_with('-') {
            "cách dùng: dg install (không nhận tham số)".into()
        } else {
            format!("`dg install` không nhận tên; để thêm gói dùng `dg add {name}`")
        });
    }
    let zig = toolchain::ensure_zig()?;
    println!("zig {}: {}", toolchain::ZIG_VERSION, zig.display());
    crate::enter_project_root(&None)?;
    let Some(m) = crate::cwd_manifest(crate::host_target()?)? else {
        println!("không thấy dg.toml: chỉ cài zig (tạo project bằng `dg new`; cập nhật chính dg bằng `dg self-update`)");
        return Ok(());
    };
    let (pkgs, _, deps) = crate::deps_setup(Path::new("."), Some(&m))?;
    println!("gói Dungeon: {}, C dep: {}", pkgs.len(), deps.len());
    if m.verify {
        println!(
            "bitwuzla {}: {}",
            toolchain::SOLVER_VERSION,
            toolchain::ensure_solver()?.display()
        );
    }
    println!("xong: các lần build sau không cần tải gì thêm");
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tmp(tag: &str) -> PathBuf {
        let d =
            std::env::temp_dir().join(format!("dg-setup-{tag}-{}-{}", std::process::id(), stamp()));
        fs::create_dir_all(&d).unwrap();
        d
    }

    #[test]
    fn tree_hash_follows_the_documented_format() {
        let d = tmp("fmt");
        fs::write(d.join("a.txt"), b"hi").unwrap();
        fs::create_dir(d.join("sub")).unwrap();
        fs::write(d.join("sub").join("b"), b"").unwrap();
        fs::write(d.join(".dg-sha256"), b"marker").unwrap();
        let sha = |b: &[u8]| toolchain::hex(&Sha256::digest(b));
        let text = format!("a.txt\x002\x00{}\nsub/b\x000\x00{}\n", sha(b"hi"), sha(b""));
        assert_eq!(
            tree_sha256(&d, &[".dg-sha256"]).unwrap(),
            sha(text.as_bytes())
        );
        let _ = fs::remove_dir_all(&d);
    }

    #[test]
    fn tree_hash_sees_one_changed_byte_and_one_extra_file() {
        let d = tmp("diff");
        fs::write(d.join("a"), b"abc").unwrap();
        fs::write(d.join("b"), b"xyz").unwrap();
        let base = tree_sha256(&d, &[]).unwrap();
        fs::write(d.join("b"), b"xyZ").unwrap();
        let changed = tree_sha256(&d, &[]).unwrap();
        assert_ne!(base, changed);
        fs::write(d.join("b"), b"xyz").unwrap();
        assert_eq!(base, tree_sha256(&d, &[]).unwrap());
        fs::write(d.join("extra"), b"").unwrap();
        assert_ne!(base, tree_sha256(&d, &[]).unwrap());
        let _ = fs::remove_dir_all(&d);
    }

    #[test]
    fn managed_names_are_only_what_dg_creates() {
        assert!(is_zig_name("zig-0.17.1"));
        assert!(!is_zig_name("zig-backup"));
        assert!(!is_zig_name("zig-0.1/../x"));
        assert!(is_hash_name(&"a".repeat(64)));
        assert!(!is_hash_name(&"A".repeat(64)));
        assert!(is_tmp_name(".tmp-zig-0.17.1-1-2"));
        assert!(!is_tmp_name(".tmp-"));
        assert!(!managed(Scope::Toolchain, "cbmc"));
        assert!(!managed(Scope::Toolchain, "bitwuzla"));
        assert!(!managed(Scope::Toolchain, ".."));
    }

    #[test]
    fn remove_child_refuses_unmanaged_and_removes_managed() {
        let root = tmp("rm");
        fs::create_dir_all(root.join("cbmc")).unwrap();
        fs::create_dir_all(root.join("zig-0.1.0").join("lib")).unwrap();
        fs::write(root.join("zig-0.1.0").join("lib").join("f"), b"12345").unwrap();
        assert!(remove_child(&root, Scope::Toolchain, OsStr::new("cbmc")).is_err());
        assert!(remove_child(&root, Scope::Toolchain, OsStr::new("..")).is_err());
        assert!(root.join("cbmc").is_dir());
        assert_eq!(
            remove_child(&root, Scope::Toolchain, OsStr::new("zig-0.1.0")).unwrap(),
            5
        );
        assert!(!root.join("zig-0.1.0").exists());
        assert!(fs::read_dir(&root)
            .unwrap()
            .flatten()
            .all(|e| e.file_name() == "cbmc"));
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn path_search_skips_relative_entries() {
        let d = tmp("path");
        let name = if cfg!(windows) {
            "faketool.exe"
        } else {
            "faketool"
        };
        fs::write(d.join(name), b"x").unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            fs::set_permissions(d.join(name), fs::Permissions::from_mode(0o755)).unwrap();
        }
        let sep = if cfg!(windows) { ";" } else { ":" };
        let rel = OsString::from(format!(".{sep}"));
        assert!(find_in_path("faketool", &rel).is_none());
        let abs = std::env::join_paths([&d]).unwrap();
        assert!(find_in_path("faketool", &abs).is_some());
        let _ = fs::remove_dir_all(&d);
    }
}
