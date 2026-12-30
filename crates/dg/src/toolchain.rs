//! The ONLY module allowed to touch the host: `Command`, `env::var*`, the home dir and the
//! network (DESIGN.md "Build (dg)", spec N2/N4/S10). Every child we spawn for a build runs
//! with `env_clear()`.

use crate::cdeps::{safe_rel, CEnv, Resolved};
use crate::Target;
use sha2::{Digest, Sha256};
use std::fs;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Mutex;
use std::time::Duration;

/// Unique per call, not just per process: parallel builds (threads of one process, e.g. `cargo test`)
/// must never share a temp file or directory.
pub fn uniq() -> String {
    static N: AtomicUsize = AtomicUsize::new(0);
    format!(
        "{}-{}",
        std::process::id(),
        N.fetch_add(1, Ordering::Relaxed)
    )
}

pub const ZIG_VERSION: &str = "0.17.1";
const DG_VERSION: &str = env!("CARGO_PKG_VERSION");

pub(crate) struct ZigDist {
    host: &'static str,
    url: &'static str,
    sha256: &'static str,
    pub(crate) exe_sha256: &'static str,
    pub(crate) tree_sha256: &'static str,
    size: u64,
}

// Official `shasum`/`size` from https://ziglang.org/download/index.json (release 2026-11-02).
const ZIG_DISTS: &[ZigDist] = &[
    ZigDist {
        host: "x86_64-windows",
        url: "https://ziglang.org/download/0.17.1/zig-x86_64-windows-0.17.1.zip",
        sha256: "b03f477a1943673e02aca0f570e8030dffd536ce1f45cbc4d3326ec31159562e",
        exe_sha256: "8d6f248cdb0fc2ecd5e17c5282ef3f8a4b614beac12e6d27d12462cde59fe56b",
        tree_sha256: "e3d21bdfcf5cf4b640e35d2d8c26e81139fba696852f0d3e640d22c1eb4d0565",
        size: 100343666,
    },
    ZigDist {
        host: "aarch64-windows",
        url: "https://ziglang.org/download/0.17.1/zig-aarch64-windows-0.17.1.zip",
        sha256: "4789895bdb1e312a2ea73b2a7c0a0cc8d2ab62ba6976e834a7c54cf443377c15",
        exe_sha256: "656322ca411d3003dce9225e20b934c83bb56b4746a567860a8f18e7c0f5adc3",
        tree_sha256: "f185345a54c50e049f4e3cbaddb50ef56cda33a54fcb2080bf8bc04249e5b217",
        size: 96063469,
    },
    ZigDist {
        host: "x86_64-linux",
        url: "https://ziglang.org/download/0.17.1/zig-x86_64-linux-0.17.1.tar.xz",
        sha256: "3581863e3cbcfd0fce0efc682ce7e9e93da96668a977791d356a26d2a7e9b17a",
        exe_sha256: "58959f01285c05a74276f09327b551d42ed6006bf325a78dc661a024e314987b",
        tree_sha256: "558d8c969f2aa08dd4d8b89cf0cc4392dc4e61b657783a0980b6d7fee5498d95",
        size: 57411036,
    },
    ZigDist {
        host: "aarch64-linux",
        url: "https://ziglang.org/download/0.17.1/zig-aarch64-linux-0.17.1.tar.xz",
        sha256: "a1546d5646eb184437918d6635ca6b762a0e889eac09cef720ee7a1ed3fe7795",
        exe_sha256: "e7eef14c4b674845fa65bbd6ad0dbf82037f6cb4364db7973ed23579a5fc26c0",
        tree_sha256: "9b7c57f3af7c241662ccf257fa79733b4f31e1a96e6f4bdac140bc77498271c6",
        size: 52977364,
    },
    ZigDist {
        host: "x86_64-macos",
        url: "https://ziglang.org/download/0.17.1/zig-x86_64-macos-0.17.1.tar.xz",
        sha256: "9af07b20319fbd0c92ee46ad23e81d6a782b1aaea2cfb8dcbff35f1d2c7ddbb7",
        exe_sha256: "f1790ce0249d3cf539e695fbda027bde282464e701429ff3ea8a5253dece3cf0",
        tree_sha256: "8d56daf87ad14157fae3b8f6d293f5a3fd12c92219a4901f7bbb3a49b84df852",
        size: 59496824,
    },
    ZigDist {
        host: "aarch64-macos",
        url: "https://ziglang.org/download/0.17.1/zig-aarch64-macos-0.17.1.tar.xz",
        sha256: "75f1bc7a1e9852f17ec9a0c1895f767c4ec56d46bc8a834920eece1d0359dd8d",
        exe_sha256: "bb6397b497438ce9e9d0d668fbfb42e777082f2b0af87ab06dec5ec928e19df5",
        tree_sha256: "ccb0ba7d52bb806d8a92ac258169d5a8cf74086d9754bfed9ee854df5a0361f9",
        size: 54001240,
    },
];

pub const SOLVER_VERSION: &str = "0.11.1";
pub const SOLVER_MEMORY_MB: u64 = 2048;
const LEAST_SOLVER_MEMORY_MB: u64 = 256;

pub(crate) struct SolverDist {
    host: &'static str,
    asset: &'static str,
    pub(crate) sha256: &'static str,
    pub(crate) exe_sha256: &'static str,
}

const SOLVER_DISTS: &[SolverDist] = &[
    SolverDist {
        host: "x86_64-windows",
        asset: "Win64-x86_64",
        sha256: "09f3ba3303907e3e2d9745de93f0f1539daf5dc4fb9d58acbf66698de000578e",
        exe_sha256: "50049456d9ca1350c69b3f52c55c04c220d0e3b4dfa4b5197693e76ed0b1690d",
    },
    SolverDist {
        host: "x86_64-linux",
        asset: "Linux-x86_64",
        sha256: "d826fd0ea337f30f988657b44ce3e4867fc81f093f54c8b92178093fad3b4cbb",
        exe_sha256: "050b8eaa325a867150b0f0a357aa8c18f38e6dc379862bcc9c05e1aa53cc7e33",
    },
    SolverDist {
        host: "aarch64-linux",
        asset: "Linux-arm64",
        sha256: "e44163ff95be98cbaf787990db9a38a7076e2b84dbdafda9007c366e6e031ddd",
        exe_sha256: "df678cff514ff8019211575a04834e72780c1ae52e09391a28194f65af1cf9ae",
    },
    SolverDist {
        host: "aarch64-macos",
        asset: "macOS-arm64",
        sha256: "3fd4d94b30c1bfd0b61a735519b1d4a10af9991c2270424f19d7240085eaf4de",
        exe_sha256: "5248dbff1b6fbd7a9742324f16ee1d38f5ed54632bc144596595bbb22d78bda3",
    },
];

pub fn has_solver() -> bool {
    SOLVER_DISTS.iter().any(|d| d.host == host_key())
}

pub(crate) fn solver_root() -> Result<PathBuf, String> {
    Ok(toolchain_root()?.join("bitwuzla"))
}

pub(crate) fn solver_exe(dir: &Path) -> PathBuf {
    dir.join("bin").join(match cfg!(windows) {
        true => "bitwuzla.exe",
        false => "bitwuzla",
    })
}

pub(crate) fn solver_dist() -> Option<&'static SolverDist> {
    SOLVER_DISTS.iter().find(|d| d.host == host_key())
}

pub fn ensure_solver() -> Result<PathBuf, String> {
    let dist = SOLVER_DISTS
        .iter()
        .find(|d| d.host == host_key())
        .ok_or_else(|| format!("`dg verify` chưa có bộ giải cho máy `{}`", host_key()))?;
    let url = format!(
        "https://github.com/bitwuzla/bitwuzla/releases/download/{SOLVER_VERSION}/Bitwuzla-{}-static.zip",
        dist.asset
    );
    let root = solver_root()?;
    let (dir, _) = fetch_archive(&root, &url, Some(dist.sha256), true, None)?;
    let exe = solver_exe(&dir);
    let actual = file_sha256(&exe)?;
    if actual != dist.exe_sha256 {
        return Err(format!(
            "bộ giải {} đã bị thay đổi hoặc hỏng (SHA-256 không khớp bản chính thức), dừng lại\n  mong đợi: {}\n  nhận được: {actual}\n  cài lại: xóa thư mục {} rồi chạy lại `dg verify`",
            exe.display(),
            dist.exe_sha256,
            dir.display()
        ));
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(&exe, fs::Permissions::from_mode(0o755))
            .map_err(|e| format!("không cho phép chạy được {}: {e}", exe.display()))?;
    }
    Ok(exe)
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SolverShare {
    pub at_once: usize,
    pub memory_mb: u64,
}

pub fn solver_share() -> SolverShare {
    let cpus = std::thread::available_parallelism().map_or(1, |n| n.get());
    share_of(free_memory_mb(), cpus)
}

fn share_of(free_mb: Option<u64>, cpus: usize) -> SolverShare {
    let usable = free_mb.map_or(SOLVER_MEMORY_MB, |mb| mb / 4 * 3);
    let fit = usize::try_from(usable / SOLVER_MEMORY_MB).unwrap_or(usize::MAX);
    SolverShare {
        at_once: fit.clamp(1, cpus.max(1)),
        memory_mb: usable.clamp(LEAST_SOLVER_MEMORY_MB, SOLVER_MEMORY_MB),
    }
}

#[cfg(windows)]
fn free_memory_mb() -> Option<u64> {
    #[repr(C)]
    struct Status {
        length: u32,
        load: u32,
        total_and_free: [u64; 7],
    }
    extern "system" {
        fn GlobalMemoryStatusEx(status: *mut Status) -> i32;
    }
    let mut status = Status {
        length: std::mem::size_of::<Status>() as u32,
        load: 0,
        total_and_free: [0; 7],
    };
    // SAFETY: `Status` has the layout of MEMORYSTATUSEX and `length` says so.
    let read = unsafe { GlobalMemoryStatusEx(&mut status) } != 0;
    let [_, free_physical, _, free_commit, ..] = status.total_and_free;
    read.then_some(free_physical.min(free_commit) >> 20)
}

#[cfg(target_os = "macos")]
fn free_memory_mb() -> Option<u64> {
    let out = Command::new("/usr/sbin/sysctl")
        .args(["-n", "hw.memsize"])
        .output()
        .ok()?;
    let total: u64 = String::from_utf8_lossy(&out.stdout).trim().parse().ok()?;
    Some((total >> 20) / 2)
}

#[cfg(target_os = "linux")]
fn free_memory_mb() -> Option<u64> {
    let host = free_in_meminfo(&fs::read_to_string("/proc/meminfo").ok()?)?;
    let own = fs::read_to_string("/proc/self/cgroup").unwrap_or_default();
    let container = free_in_cgroups(Path::new("/sys/fs/cgroup"), &own);
    Some(container.map_or(host, |mb| mb.min(host)))
}

#[cfg(not(any(windows, target_os = "macos", target_os = "linux")))]
fn free_memory_mb() -> Option<u64> {
    None
}

#[cfg(any(target_os = "linux", test))]
fn free_in_meminfo(text: &str) -> Option<u64> {
    let line = text.lines().find_map(|l| l.strip_prefix("MemAvailable:"))?;
    let kb: u64 = line.trim().strip_suffix("kB")?.trim().parse().ok()?;
    Some(kb >> 10)
}

#[cfg(any(target_os = "linux", test))]
fn free_in_cgroups(root: &Path, own: &str) -> Option<u64> {
    let own = own.lines().find_map(|l| l.strip_prefix("0::/"))?;
    let read = |dir: &Path, name: &str| fs::read_to_string(root.join(dir).join(name)).ok();
    let number = |text: String| text.trim().parse::<u64>().ok();
    let free = |dir: &Path| {
        let max = number(read(dir, "memory.max")?)?;
        let used = number(read(dir, "memory.current")?)?;
        let stat = read(dir, "memory.stat").unwrap_or_default();
        let cached = stat
            .lines()
            .find_map(|l| l.strip_prefix("inactive_file "))
            .and_then(|n| n.trim().parse().ok())
            .unwrap_or(0);
        Some(max.saturating_sub(used.saturating_sub(cached)) >> 20)
    };
    Path::new(own).ancestors().filter_map(free).min()
}

pub fn solve(exe: &Path, script: &str, timeout_ms: u64, memory_mb: u64) -> Result<String, String> {
    let broken = |e: std::io::Error| format!("không chạy được bộ giải {}: {e}", exe.display());
    let mut cmd = Command::new(exe);
    cmd.env_clear()
        .args(["-t", &timeout_ms.to_string()])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    #[cfg(all(target_os = "linux", target_pointer_width = "64"))]
    cap_address_space(&mut cmd, memory_mb);
    let mut child = spawn_built(&mut cmd).map_err(broken)?;
    #[cfg(windows)]
    let job = match memcap::apply(&child, memory_mb) {
        Ok(job) => job,
        Err(e) => {
            let _ = child.kill();
            return Err(e);
        }
    };
    let out = drain(child.stdout.take().unwrap());
    let err = drain(child.stderr.take().unwrap());
    let sent = match child.stdin.take() {
        Some(mut stdin) => stdin.write_all(script.as_bytes()),
        None => Ok(()),
    };
    #[cfg(not(target_os = "macos"))]
    let (status, over_memory) = (child.wait().map_err(broken)?, false);
    #[cfg(target_os = "macos")]
    let (status, over_memory) = wait_below(&mut child, memory_mb).map_err(broken)?;
    #[cfg(windows)]
    drop(job);
    let answer = out.join().unwrap_or_default().trim().to_string();
    let said = err.join().unwrap_or_default().trim().to_string();
    if ["sat", "unsat", "unknown"]
        .iter()
        .any(|a| answer.starts_with(a))
    {
        return Ok(answer);
    }
    if over_memory || ran_out_of_memory(&said, status) {
        return Ok(dg_verify::OUT_OF_MEMORY.into());
    }
    if said.contains("[error]") {
        return Err(format!("lỗi nội bộ của dg verify: bộ giải báo {said}"));
    }
    sent.or_else(|e| match status.success() {
        true => Err(broken(e)),
        false => Ok(()),
    })?;
    Ok("unknown".into())
}

fn ran_out_of_memory(said: &str, status: std::process::ExitStatus) -> bool {
    #[cfg(unix)]
    let killed = std::os::unix::process::ExitStatusExt::signal(&status) == Some(9);
    #[cfg(not(unix))]
    let killed = {
        const STACK_COULD_NOT_GROW: i32 = 0xC000_00FD_u32 as i32;
        status.code() == Some(STACK_COULD_NOT_GROW)
    };
    let said = said.to_lowercase();
    let signs = ["bad_alloc", "out of memory", "allocate memory"];
    !status.success() && (killed || signs.iter().any(|s| said.contains(s)))
}

#[cfg(target_os = "macos")]
fn wait_below(
    child: &mut std::process::Child,
    memory_mb: u64,
) -> std::io::Result<(std::process::ExitStatus, bool)> {
    loop {
        if let Some(status) = child.try_wait()? {
            return Ok((status, false));
        }
        if memory_of(child.id() as i32) > memory_mb << 20 {
            child.kill()?;
            return Ok((child.wait()?, true));
        }
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
}

fn drain(mut r: impl Read + Send + 'static) -> std::thread::JoinHandle<String> {
    std::thread::spawn(move || {
        let mut b = vec![];
        let _ = r.read_to_end(&mut b);
        String::from_utf8_lossy(&b).into_owned()
    })
}

pub(crate) const MARKER: &str = ".dg-sha256";
pub(crate) const ZIG_CHECKED: &str = ".dg-exe-ok";

pub(crate) fn search_path() -> std::ffi::OsString {
    std::env::var_os("PATH").unwrap_or_default()
}

pub(crate) fn free_bytes(dir: &Path) -> Option<u64> {
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        let out = Command::new("cmd")
            .raw_arg(format!("/c dir /-c \"{}\"", dir.display()))
            .output()
            .ok()?;
        let text = String::from_utf8_lossy(&out.stdout).into_owned();
        let line = text
            .lines()
            .rev()
            .find(|l| l.chars().any(|c| c.is_ascii_digit()))?;
        line.split(|c: char| !c.is_ascii_digit())
            .rfind(|s| !s.is_empty())?
            .parse()
            .ok()
    }
    #[cfg(not(windows))]
    {
        let out = Command::new("df").args(["-Pk"]).arg(dir).output().ok()?;
        let text = String::from_utf8_lossy(&out.stdout).into_owned();
        let kb: u64 = text
            .lines()
            .nth(1)?
            .split_whitespace()
            .nth(3)?
            .parse()
            .ok()?;
        kb.checked_mul(1024)
    }
}

pub(crate) fn user_dg_dir() -> Option<PathBuf> {
    #[allow(deprecated)]
    std::env::home_dir().map(|h| h.join(".dg"))
}

pub(crate) fn dg_home() -> Result<PathBuf, String> {
    static HOME: std::sync::OnceLock<Result<PathBuf, String>> = std::sync::OnceLock::new();
    HOME.get_or_init(|| {
        #[allow(deprecated)] // fixed on Windows since Rust 1.85; avoids a crate for one call
        let home = std::env::home_dir();
        home_or_temp(home, &std::env::temp_dir())
    })
    .clone()
}

fn home_or_temp(home: Option<PathBuf>, temp: &Path) -> Result<PathBuf, String> {
    if let Some(dir) = home.map(|h| h.join(".dg")).filter(|d| writable(d)) {
        return Ok(dir);
    }
    private_dir(temp).map_err(|e| {
        format!(
            "không có chỗ lưu cache: thư mục người dùng không ghi được, và {}: {e}\n  đặt biến {} tới một thư mục ghi được",
            temp.display(),
            if cfg!(windows) { "USERPROFILE" } else { "HOME" }
        )
    })
}

fn writable(dir: &Path) -> bool {
    let probe = dir.join(format!(".w-{}", std::process::id()));
    let ok = fs::create_dir_all(dir).is_ok() && fs::write(&probe, b"").is_ok();
    let _ = fs::remove_file(&probe);
    ok
}

#[cfg(unix)]
fn private_dir(temp: &Path) -> std::io::Result<PathBuf> {
    use std::os::unix::fs::{DirBuilderExt, MetadataExt};
    fs::create_dir_all(temp)?;
    let probe = temp.join(format!(".dg-{}-{}", std::process::id(), uniq()));
    let me = fs::File::create_new(&probe)?.metadata()?.uid();
    fs::remove_file(&probe)?;
    let dir = temp.join(format!("dg-{me}"));
    match fs::DirBuilder::new().mode(0o700).create(&dir) {
        Err(e) if e.kind() != std::io::ErrorKind::AlreadyExists => return Err(e),
        _ => {}
    }
    let found = fs::symlink_metadata(&dir)?;
    if !found.is_dir() || found.uid() != me || found.mode() & 0o077 != 0 {
        return Err(std::io::Error::other(format!(
            "{} không phải thư mục riêng của người dùng này",
            dir.display()
        )));
    }
    Ok(dir)
}

#[cfg(not(unix))]
fn private_dir(temp: &Path) -> std::io::Result<PathBuf> {
    let dir = temp.join("dg-cache");
    fs::create_dir_all(&dir)?;
    Ok(dir)
}

pub(crate) fn host_key() -> String {
    format!("{}-{}", std::env::consts::ARCH, std::env::consts::OS)
}

pub fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

pub(crate) fn zig_exe(dir: &Path) -> PathBuf {
    dir.join(if cfg!(windows) { "zig.exe" } else { "zig" })
}

pub(crate) fn toolchain_root() -> Result<PathBuf, String> {
    Ok(dg_home()?.join("toolchain"))
}

pub(crate) fn zig_dist() -> Result<(&'static ZigDist, PathBuf), String> {
    let dist = ZIG_DISTS
        .iter()
        .find(|d| d.host == host_key())
        .ok_or_else(|| format!("chưa có zig ghim sẵn cho máy host `{}`", host_key()))?;
    let dir = dg_home()?
        .join("toolchain")
        .join(format!("zig-{ZIG_VERSION}"));
    Ok((dist, dir))
}

pub(crate) fn zig_installed(dist: &ZigDist, d: &Path) -> bool {
    fs::read_to_string(d.join(MARKER)).is_ok_and(|m| m.trim() == dist.sha256)
        && zig_exe(d).is_file()
}

pub(crate) fn file_sha256(p: &Path) -> Result<String, String> {
    let io = |e: std::io::Error| format!("không đọc được {}: {e}", p.display());
    let mut f = fs::File::open(p).map_err(io)?;
    let mut h = Sha256::new();
    let mut buf = vec![0u8; 1 << 20];
    loop {
        let n = f.read(&mut buf).map_err(io)?;
        if n == 0 {
            break;
        }
        h.update(&buf[..n]);
    }
    Ok(hex(&h.finalize()))
}

fn zig_checked_stamp(want: &str, exe: &Path) -> Option<String> {
    let m = fs::metadata(exe).ok()?;
    let t = m.modified().ok()?.duration_since(std::time::UNIX_EPOCH);
    Some(format!("{want} {} {}", m.len(), t.ok()?.as_nanos()))
}

pub(crate) fn check_zig_exe(want: &str, dir: &Path) -> Result<(), String> {
    let exe = zig_exe(dir);
    let stamp_file = dir.join(ZIG_CHECKED);
    let stamp = zig_checked_stamp(want, &exe);
    if stamp.is_some() && fs::read_to_string(&stamp_file).ok() == stamp {
        return Ok(());
    }
    let actual = file_sha256(&exe)?;
    if actual != want {
        return Err(format!(
            "file zig trong {} đã bị thay đổi hoặc hỏng (SHA-256 không khớp bản chính thức), dừng lại\n  mong đợi: {want}\n  nhận được: {actual}\n  cài lại: xóa thư mục đó rồi chạy `dg toolchain install`",
            dir.display()
        ));
    }
    if let Some(s) = stamp {
        let _ = fs::write(&stamp_file, s);
    }
    Ok(())
}

fn verified_zig(dist: &ZigDist, dir: &Path) -> Result<PathBuf, String> {
    static CHECKED: std::sync::OnceLock<Result<(), String>> = std::sync::OnceLock::new();
    CHECKED
        .get_or_init(|| check_zig_exe(dist.exe_sha256, dir))
        .clone()?;
    Ok(zig_exe(dir))
}

/// The pinned zig; `download = false` (LSP) never touches the network.
pub fn find_zig(download: bool) -> Result<PathBuf, String> {
    if download {
        return ensure_zig();
    }
    let (dist, dir) = zig_dist()?;
    if zig_installed(dist, &dir) {
        verified_zig(dist, &dir)
    } else {
        Err("chưa cài zig; chạy `dg toolchain install` hoặc `dg build` một lần".into())
    }
}

/// Returns the pinned zig binary, downloading + verifying + installing it on first use.
pub fn ensure_zig() -> Result<PathBuf, String> {
    let (dist, dir) = zig_dist()?;
    let root = dir.parent().unwrap_or(&dir).to_path_buf();
    if zig_installed(dist, &dir) {
        return verified_zig(dist, &dir);
    }
    let io = |what: &str, e: std::io::Error| format!("{what}: {e}");
    fs::create_dir_all(&root).map_err(|e| io("không tạo được ~/.dg/toolchain", e))?;
    let tmp = root.join(format!(".tmp-zig-{ZIG_VERSION}-{}", uniq()));
    let _ = fs::remove_dir_all(&tmp);
    fs::create_dir_all(&tmp).map_err(|e| io("không tạo được thư mục tạm", e))?;
    let res = install(dist, &tmp, &dir);
    let _ = fs::remove_dir_all(&tmp);
    res?;
    if !zig_installed(dist, &dir) {
        return Err(format!(
            "cài zig xong nhưng không thấy {}",
            zig_exe(&dir).display()
        ));
    }
    verified_zig(dist, &dir)
}

fn install(dist: &ZigDist, tmp: &Path, dir: &Path) -> Result<(), String> {
    eprintln!(
        "đang tải zig {ZIG_VERSION} ({} MB)...",
        dist.size / 1_000_000
    );
    let archive = tmp.join("archive");
    let parts = dir.with_file_name(format!(".tmp-parts-{}", dist.sha256));
    let actual = download(dist.url, &archive, Some(dist.size), true, Some(&parts))?;
    // S10: verify BEFORE extracting anything.
    if actual != dist.sha256 {
        let _ = fs::remove_dir_all(&parts);
        return Err(format!(
            "SHA-256 của zig không khớp, dừng lại (có thể file bị giả mạo)\n  mong đợi: {}\n  nhận được: {actual}",
            dist.sha256
        ));
    }
    eprintln!("đã kiểm tra SHA-256, đang giải nén...");
    let out = tmp.join("x");
    let f = fs::File::open(&archive).map_err(|e| e.to_string())?;
    if dist.url.ends_with(".zip") {
        zip::ZipArchive::new(f)
            .and_then(|mut z| z.extract(&out))
            .map_err(|e| format!("giải nén zig thất bại: {e}"))?;
    } else {
        // shortcut: xz is decoded to a temp .tar file first (~300 MB disk), stream it if that hurts.
        let tar_path = tmp.join("archive.tar");
        let mut tar_file = fs::File::create(&tar_path).map_err(|e| e.to_string())?;
        lzma_rs::xz_decompress(&mut std::io::BufReader::new(f), &mut tar_file)
            .map_err(|e| format!("giải nén xz thất bại: {e:?}"))?;
        drop(tar_file);
        let tf = fs::File::open(&tar_path).map_err(|e| e.to_string())?;
        tar::Archive::new(tf)
            .unpack(&out)
            .map_err(|e| format!("giải nén tar thất bại: {e}"))?;
    }
    // Archives contain exactly one top-level dir `zig-<host>-<ver>/`.
    let inner = fs::read_dir(&out)
        .map_err(|e| e.to_string())?
        .filter_map(|e| e.ok())
        .find(|e| e.path().is_dir())
        .ok_or("file nén zig không có thư mục gốc")?
        .path();
    fs::write(inner.join(MARKER), dist.sha256).map_err(|e| e.to_string())?;
    // Another dg process (parallel builds/tests on first use) may have installed it meanwhile and be
    // using it: never delete a valid install, only a stale/partial one without a valid marker.
    // shortcut: check-then-remove still races if two installs finish in the same instant; add a lock file if seen.
    if zig_installed(dist, dir) {
        eprintln!(
            "zig {ZIG_VERSION} đã được tiến trình khác cài vào {}",
            dir.display()
        );
        let _ = fs::remove_dir_all(&parts);
        return Ok(());
    }
    let _ = fs::remove_dir_all(dir);
    if let Err(e) = rename_when_free(&inner, dir) {
        // Another dg process may have finished first; ensure_zig re-checks the marker.
        if !dir.join(MARKER).is_file() {
            return Err(format!("không đổi tên được thư mục zig: {e}"));
        }
    }
    let _ = fs::remove_dir_all(&parts);
    eprintln!("đã cài zig {ZIG_VERSION} vào {}", dir.display());
    Ok(())
}

const SILENT_SERVER: Duration = Duration::from_secs(60);

fn http_agent(https_only: bool, status_as_error: bool, silence: Duration) -> ureq::Agent {
    ureq::Agent::config_builder()
        .https_only(https_only)
        .http_status_as_error(status_as_error)
        .timeout_resolve(Some(silence))
        .timeout_connect(Some(silence))
        .timeout_send_request(Some(silence))
        .timeout_recv_response(Some(silence))
        .timeout_per_read(Some(silence))
        .max_idle_connections_per_host(CONNECTIONS)
        .build()
        .into()
}

const WAIT_FOR_SCANNERS: Duration = Duration::from_secs(120);

fn rename_when_free(made: &Path, dir: &Path) -> std::io::Result<()> {
    const ACCESS_DENIED: i32 = 5;
    const SHARING_VIOLATION: i32 = 32;
    let started = std::time::Instant::now();
    let mut pause = Duration::from_millis(50);
    loop {
        let e = match fs::rename(made, dir) {
            Err(e) if cfg!(windows) && !dir.exists() => e,
            done => return done,
        };
        if !matches!(e.raw_os_error(), Some(ACCESS_DENIED | SHARING_VIOLATION)) {
            return Err(e);
        }
        if started.elapsed() > WAIT_FOR_SCANNERS {
            let why = "một chương trình khác, thường là phần mềm diệt virus, vẫn đang mở file bên trong; đợi nó quét xong rồi chạy lại lệnh này";
            return Err(std::io::Error::new(e.kind(), format!("{e}\n  {why}")));
        }
        if pause == Duration::from_millis(800) {
            eprintln!(
                "đang đợi phần mềm khác (thường là diệt virus) đóng các file vừa giải nén..."
            );
        }
        std::thread::sleep(pause);
        pause = (pause * 2).min(Duration::from_secs(1));
    }
}

fn put_in_place(made: &Path, dir: &Path, complete: &dyn Fn() -> bool) -> Result<(), String> {
    if complete() || fs::rename(made, dir).is_ok() || complete() {
        return Ok(());
    }
    let _ = fs::remove_dir_all(dir);
    match rename_when_free(made, dir) {
        Err(e) if !complete() => Err(format!("không đổi tên được {}: {e}", made.display())),
        _ => Ok(()),
    }
}

const MAX_DOWNLOAD: u64 = 1 << 30;
const MAX_UNPACKED: u64 = 4 << 30;

fn copy_within(r: &mut dyn Read, w: &mut dyn Write, room: &mut u64) -> Result<(), String> {
    let got = std::io::copy(&mut r.take(*room + 1), w).map_err(|e| e.to_string())?;
    if got > *room {
        return Err("nội dung lớn hơn mức cho phép".into());
    }
    *room -= got;
    Ok(())
}

struct Failed {
    passing: bool,
    why: String,
}

impl Failed {
    fn for_good(why: String) -> Failed {
        Failed {
            passing: false,
            why,
        }
    }
}

fn is_passing(e: &ureq::Error) -> bool {
    use ureq::Error::*;
    match e {
        Io(e) => e.kind() != std::io::ErrorKind::TimedOut,
        HostNotFound | ConnectionFailed => true,
        StatusCode(code) => *code >= 500 || *code == 429,
        _ => false,
    }
}

const PART: u64 = 2 << 20;
const CONNECTIONS: usize = 8;

type Reply = ureq::http::Response<ureq::Body>;

struct Progress {
    total: Option<u64>,
    seen: Mutex<(u64, u64)>,
}

impl Progress {
    fn new(total: Option<u64>) -> Progress {
        Progress {
            total,
            seen: Mutex::new((0, 0)),
        }
    }

    fn add(&self, bytes: u64) {
        let mut seen = self.seen.lock().unwrap_or_else(|e| e.into_inner());
        seen.0 += bytes;
        let percent = self.total.map_or(0, |total| seen.0 * 100 / total.max(1));
        if percent >= seen.1 + 10 {
            seen.1 = percent - percent % 10;
            eprintln!("  {}%", seen.1);
        }
    }
}

fn not_written(e: std::io::Error) -> Failed {
    Failed {
        passing: e.kind() == std::io::ErrorKind::NotFound,
        why: format!("không ghi được file tạm: {e}"),
    }
}

struct Source<'a> {
    agent: ureq::Agent,
    url: &'a str,
}

impl Source<'_> {
    fn failed(&self, e: ureq::Error) -> Failed {
        Failed {
            passing: is_passing(&e),
            why: format!("tải {} thất bại: {e}", self.url),
        }
    }

    fn cut(&self, e: impl std::fmt::Display, passing: bool) -> Failed {
        Failed {
            passing,
            why: format!("lỗi khi tải {}: {e}", self.url),
        }
    }

    fn whole(&self) -> Result<Reply, Failed> {
        self.agent.get(self.url).call().map_err(|e| self.failed(e))
    }

    fn range(&self, from: u64, to: u64, tag: Option<&str>) -> Result<Reply, ureq::Error> {
        let mut ask = self
            .agent
            .get(self.url)
            .header("Accept-Encoding", "identity");
        if let Some(tag) = tag {
            ask = ask.header("If-Range", tag);
        }
        ask.header("Range", format!("bytes={from}-{to}")).call()
    }
}

fn header<'r>(reply: &'r Reply, name: &str) -> Option<&'r str> {
    reply.headers().get(name)?.to_str().ok()
}

fn total_when_part(reply: &Reply, from: u64, asked_to: u64) -> Option<u64> {
    if reply.status().as_u16() != 206 || header(reply, "content-encoding").is_some() {
        return None;
    }
    let (range, total) = header(reply, "content-range")?
        .strip_prefix("bytes ")?
        .split_once('/')?;
    let (start, end) = range.split_once('-')?;
    let total: u64 = total.parse().ok()?;
    let whole_part =
        start.parse() == Ok(from) && end.parse() == Ok(asked_to.min(total.checked_sub(1)?));
    whole_part.then_some(total)
}

struct Parts<'a> {
    source: &'a Source<'a>,
    dir: &'a Path,
    total: u64,
    tag: Option<String>,
    progress: Progress,
}

impl Parts<'_> {
    fn count(&self) -> u64 {
        self.total.div_ceil(PART)
    }

    fn size(&self, n: u64) -> u64 {
        PART.min(self.total - n * PART)
    }

    fn file(&self, n: u64) -> PathBuf {
        self.dir.join(n.to_string())
    }

    fn have(&self, n: u64) -> bool {
        fs::metadata(self.file(n)).is_ok_and(|m| m.is_file() && m.len() == self.size(n))
    }

    fn save(&self, n: u64, reply: Reply) -> Result<(), Failed> {
        let fresh = self.dir.join(format!("{n}.{}", uniq()));
        let mut file = fs::File::create(&fresh).map_err(not_written)?;
        let mut body = reply.into_body().into_reader().take(self.size(n) + 1);
        let copied = std::io::copy(&mut body, &mut file);
        drop(file);
        let saved = match copied {
            Ok(got) if got == self.size(n) => {
                let moved = fs::rename(&fresh, self.file(n));
                moved.or_else(|_| rename_when_free(&fresh, &self.file(n)))
            }
            Ok(got) => Err(std::io::Error::other(format!("đứt sau {got} byte"))),
            Err(e) => Err(e),
        };
        if let Err(e) = saved {
            let _ = fs::remove_file(&fresh);
            if !self.have(n) {
                return Err(self
                    .source
                    .cut(&e, e.kind() != std::io::ErrorKind::TimedOut));
            }
        }
        self.progress.add(self.size(n));
        Ok(())
    }

    fn fetch(&self, n: u64) -> Result<(), Failed> {
        let (from, to) = (n * PART, n * PART + self.size(n) - 1);
        let reply = self.source.range(from, to, self.tag.as_deref());
        let reply = reply.map_err(|e| self.source.failed(e))?;
        if total_when_part(&reply, from, to) != Some(self.total) {
            return Err(self.source.cut("máy chủ đổi file giữa lúc tải", true));
        }
        self.save(n, reply)
    }

    fn fetch_all(&self, first: Reply) -> Result<(), Failed> {
        let (here, mut missing): (Vec<u64>, Vec<u64>) =
            (0..self.count()).rev().partition(|n| self.have(*n));
        if !here.is_empty() {
            eprintln!("  tải tiếp, đã có {}/{} phần", here.len(), self.count());
            self.progress.add(here.iter().map(|n| self.size(*n)).sum());
        }
        let workers = missing.len().min(CONNECTIONS);
        let mut first = (missing.pop_if(|n| *n == 0)).map(|_| first);
        let left = Mutex::new(missing);
        let next = || left.lock().unwrap_or_else(|e| e.into_inner()).pop();
        let work = |first: Option<Reply>| {
            let mut n = 0;
            let mut done = first.map(|reply| self.save(n, reply));
            loop {
                if let Some(Err(e)) = done {
                    left.lock().unwrap_or_else(|e| e.into_inner()).push(n);
                    return Some(e);
                }
                n = next()?;
                done = Some(self.fetch(n));
            }
        };
        let failures: Vec<Failed> = std::thread::scope(|s| {
            let started: Vec<_> = (0..workers)
                .map(|_| {
                    let reply = first.take();
                    s.spawn(|| work(reply))
                })
                .collect();
            started
                .into_iter()
                .filter_map(|t| t.join().unwrap_or_else(|p| std::panic::resume_unwind(p)))
                .collect()
        });
        if left
            .into_inner()
            .unwrap_or_else(|e| e.into_inner())
            .is_empty()
        {
            return Ok(());
        }
        let worst = failures.into_iter().min_by_key(|e| e.passing);
        Err(worst.unwrap_or_else(|| self.source.cut("thiếu dữ liệu", true)))
    }

    fn join_into(&self, dest: &Path) -> Result<String, Failed> {
        let mut out = fs::File::create(dest).map_err(not_written)?;
        let mut hasher = Sha256::new();
        for n in 0..self.count() {
            let part = fs::read(self.file(n)).map_err(not_written)?;
            hasher.update(&part);
            out.write_all(&part).map_err(not_written)?;
        }
        Ok(hex(&hasher.finalize()))
    }
}

fn kept_parts(dir: &Path) -> usize {
    fs::read_dir(dir).map_or(0, |files| {
        let names = files.flatten().map(|f| f.file_name());
        names.filter(|n| !n.to_string_lossy().contains('.')).count()
    })
}

/// Streams `url` (https only) into `dest`; returns the SHA-256 hex of the bytes. Large files come in
/// parts over several connections. `keep` holds the finished parts for the next try, and is only for a
/// file whose hash the caller knows and checks.
fn download(
    url: &str,
    dest: &Path,
    size: Option<u64>,
    https_only: bool,
    keep: Option<&Path>,
) -> Result<String, String> {
    let private = dest.with_extension("parts");
    let dir = keep.unwrap_or(&private);
    let source = Source {
        agent: http_agent(https_only, true, SILENT_SERVER),
        url,
    };
    let mut pauses = [1, 3].iter();
    loop {
        if keep.is_none() {
            let _ = fs::remove_dir_all(dir);
        }
        let before = kept_parts(dir);
        let e = match download_once(&source, dest, size, dir, keep.is_some()) {
            Err(e) => e,
            Ok(hash) => {
                let _ = fs::remove_dir_all(&private);
                return Ok(hash);
            }
        };
        if keep.is_some() && kept_parts(dir) > before {
            pauses = [1, 3].iter();
        } else if !e.passing {
            return Err(e.why);
        }
        let Some(pause) = pauses.next() else {
            return Err(e.why);
        };
        eprintln!("{}; thử lại sau {pause} giây", e.why);
        std::thread::sleep(Duration::from_secs(*pause));
    }
}

fn download_once(
    source: &Source,
    dest: &Path,
    size: Option<u64>,
    dir: &Path,
    pinned: bool,
) -> Result<String, Failed> {
    let reply = match source.range(0, PART - 1, None) {
        Err(ureq::Error::StatusCode(416)) => source.whole()?,
        reply => reply.map_err(|e| source.failed(e))?,
    };
    if reply.status().as_u16() != 206 {
        return stream(source, reply, dest, size);
    }
    let tag = header(&reply, "etag").filter(|t| !t.starts_with("W/"));
    let tag = tag.map(String::from);
    match total_when_part(&reply, 0, PART - 1) {
        Some(total) if total > MAX_DOWNLOAD => Err(too_big(source.url)),
        Some(total) if pinned || tag.is_some() || total <= PART => {
            fs::create_dir_all(dir).map_err(not_written)?;
            let parts = Parts {
                source,
                dir,
                total,
                tag,
                progress: Progress::new(Some(total)),
            };
            parts.fetch_all(reply)?;
            parts.join_into(dest)
        }
        _ => stream(source, source.whole()?, dest, size),
    }
}

fn too_big(url: &str) -> Failed {
    let limit = MAX_DOWNLOAD >> 20;
    Failed::for_good(format!("{url} lớn hơn {limit} MiB, dừng lại"))
}

fn stream(
    source: &Source,
    mut reply: Reply,
    dest: &Path,
    size: Option<u64>,
) -> Result<String, Failed> {
    let progress = Progress::new(size.or_else(|| reply.body().content_length()));
    let mut reader = reply.body_mut().as_reader();
    let mut file = fs::File::create(dest).map_err(not_written)?;
    let mut hasher = Sha256::new();
    let (mut buf, mut got) = (vec![0u8; 1 << 16], 0u64);
    loop {
        let n = reader
            .read(&mut buf)
            .map_err(|e| source.cut(&e, e.kind() != std::io::ErrorKind::TimedOut))?;
        if n == 0 {
            return Ok(hex(&hasher.finalize()));
        }
        got += n as u64;
        if got > MAX_DOWNLOAD {
            return Err(too_big(source.url));
        }
        hasher.update(&buf[..n]);
        file.write_all(&buf[..n]).map_err(not_written)?;
        progress.add(n as u64);
    }
}

/// `~/.dg/cache/src/<sha256>`: extracted c-dep sources (may not exist yet).
pub fn src_cache_dir(sha256: &str) -> Result<PathBuf, String> {
    Ok(cache_root()?.join("src").join(sha256))
}

/// `~/.dg/cache/pkg/<sha256>`: extracted Dungeon package (may not exist yet).
pub fn pkg_cache_dir(sha256: &str) -> Result<PathBuf, String> {
    Ok(cache_root()?.join("pkg").join(sha256))
}

/// Downloads a c-dep archive, checks it against `expected` BEFORE extracting (S10), and
/// extracts it (single top-level dir stripped). Returns (source dir, actual sha256).
pub fn fetch_source(url: &str, expected: Option<&str>) -> Result<(PathBuf, String), String> {
    let root = cache_root()?.join("src");
    fetch_archive(&root, url, expected, true, None)
}

pub fn keep_files(name: &str, files: &[(&str, &str)]) -> Result<(PathBuf, String), String> {
    let mut h = Sha256::new();
    for (file, text) in files {
        h.update(file);
        h.update([0]);
        h.update(text);
        h.update([0]);
    }
    let id = hex(&h.finalize());
    let dir = cache_root()?.join(format!("{name}-{}", &id[..16]));
    fs::create_dir_all(&dir).map_err(|e| format!("không tạo được {}: {e}", dir.display()))?;
    for (file, text) in files {
        let path = dir.join(file);
        if fs::read(&path).ok().as_deref() != Some(text.as_bytes()) {
            write_atomic(&path, text.as_bytes())?;
        }
    }
    Ok((dir, id))
}

/// Same for a Dungeon package, into `~/.dg/cache/pkg/<sha256>`; the tree is sealed (hash marker +
/// read-only) before it appears in the cache.
pub fn fetch_package(url: &str, expected: Option<&str>) -> Result<(PathBuf, String), String> {
    let root = cache_root()?.join("pkg");
    fetch_archive(
        &root,
        url,
        expected,
        !is_loopback(url),
        Some(crate::pkg::seal),
    )
}

/// Plain http is accepted only for a server on this machine (tests, local mirrors).
pub fn is_loopback(url: &str) -> bool {
    ["http://127.0.0.1", "http://localhost", "http://[::1]"]
        .iter()
        .any(|p| {
            url.strip_prefix(p)
                .is_some_and(|r| r.is_empty() || r.starts_with([':', '/']))
        })
}

/// GET a small text file (registry index, advisories); `None` on HTTP 404. https only (loopback excepted).
pub fn http_get_text(url: &str) -> Result<Option<String>, String> {
    let agent = http_agent(!is_loopback(url), false, SILENT_SERVER);
    let mut resp = agent
        .get(url)
        .call()
        .map_err(|e| format!("tải {url} thất bại: {e}"))?;
    match resp.status().as_u16() {
        404 => Ok(None),
        200 => resp
            .body_mut()
            .with_config()
            .limit(16 << 20)
            .read_to_string()
            .map(Some)
            .map_err(|e| format!("lỗi khi tải {url}: {e}")),
        c => Err(format!("tải {url} thất bại: HTTP {c}")),
    }
}

/// `~/.dg/cache/<sub>` (registry advisories for `dg audit --offline`); not created here.
pub fn cache_dir(sub: &str) -> Result<PathBuf, String> {
    Ok(cache_root()?.join(sub))
}

pub fn cache_root() -> Result<PathBuf, String> {
    let root = dg_home()?.join("cache");
    crate::cache::hold(&root);
    Ok(root)
}

type Seal = fn(&Path) -> Result<(), String>;

/// `https_only` is false only in unit tests (in-process HTTP server). `seal` runs on the extracted
/// tree before it is moved to `<root>/<sha256>`.
pub(crate) fn fetch_archive(
    root: &Path,
    url: &str,
    expected: Option<&str>,
    https_only: bool,
    seal: Option<Seal>,
) -> Result<(PathBuf, String), String> {
    if let Some(sha) = expected {
        let dir = root.join(sha);
        if dir.is_dir() {
            return Ok((dir, sha.to_string()));
        }
    }
    let tmp = root.join(format!(".tmp-{}", uniq()));
    let _ = fs::remove_dir_all(&tmp);
    fs::create_dir_all(&tmp).map_err(|e| format!("không tạo được {}: {e}", tmp.display()))?;
    let res = (|| {
        eprintln!("đang tải {url}...");
        let archive = tmp.join("archive");
        let keep = expected.map(|sha| root.join(format!(".tmp-parts-{sha}")));
        let actual = download(url, &archive, None, https_only, keep.as_deref())?;
        let forget_parts = || keep.as_ref().map(fs::remove_dir_all);
        if let Some(e) = expected.filter(|e| *e != actual) {
            forget_parts();
            return Err(format!(
                "SHA-256 của {url} không khớp, dừng lại (có thể file bị giả mạo)
  mong đợi: {e}
  nhận được: {actual}"
            ));
        }
        let dest = root.join(&actual);
        if !dest.is_dir() {
            let x = tmp.join("x");
            extract(&archive, url, &x, MAX_UNPACKED)?;
            let mut top = fs::read_dir(&x)
                .map_err(|e| e.to_string())?
                .filter_map(|e| e.ok());
            let inner = match (top.next(), top.next()) {
                (Some(only), None) if only.path().is_dir() => only.path(),
                _ => x,
            };
            // move first, then seal: on unix moving a read-only (0555) dir to another parent is
            // refused (its `..` entry must be rewritten); a concurrent process that won the rename
            // has already sealed its copy.
            match rename_when_free(&inner, &dest) {
                Ok(()) => {
                    if let Some(seal) = seal {
                        seal(&dest)?;
                    }
                }
                Err(e) if !dest.is_dir() => {
                    return Err(format!("không đổi tên được thư mục nguồn: {e}"));
                }
                Err(_) => {}
            }
        }
        forget_parts();
        Ok((dest, actual))
    })();
    let _ = fs::remove_dir_all(&tmp);
    res
}

/// Extracts .tar.gz/.tgz/.zip into `out`, refusing any entry that could land outside it
/// (`..`, absolute paths, symlinks/hardlinks/devices).
fn extract(archive: &Path, url: &str, out: &Path, mut room: u64) -> Result<(), String> {
    let f = fs::File::open(archive).map_err(|e| e.to_string())?;
    let unsafe_entry = |name: &str| format!("file nén chứa mục không an toàn `{name}`, dừng lại");
    let io = |e: std::io::Error| format!("giải nén thất bại: {e}");
    let mut write = |rel: &Path, r: &mut dyn Read| -> Result<(), String> {
        let p = out.join(rel);
        if let Some(parent) = p.parent() {
            fs::create_dir_all(parent).map_err(io)?;
        }
        let mut f = fs::File::create(&p).map_err(io)?;
        copy_within(r, &mut f, &mut room).map_err(|e| format!("giải nén thất bại: {e}"))
    };
    if url.split(['?', '#']).next().unwrap_or("").ends_with(".zip") {
        let zerr = |e: zip::result::ZipError| format!("giải nén zip thất bại: {e}");
        let mut z = zip::ZipArchive::new(f).map_err(zerr)?;
        for i in 0..z.len() {
            let mut e = z.by_index(i).map_err(zerr)?;
            let name = e.name().map_err(zerr)?.into_owned();
            if !safe_rel(&name) || e.is_symlink() {
                return Err(unsafe_entry(&name));
            }
            if e.is_dir() {
                fs::create_dir_all(out.join(&name)).map_err(io)?;
            } else {
                write(Path::new(&name), &mut e)?;
            }
        }
        return Ok(());
    }
    let mut a = tar::Archive::new(flate2::read::GzDecoder::new(f));
    for e in a.entries().map_err(io)? {
        let mut e = e.map_err(io)?;
        let kind = e.header().entry_type();
        if kind.is_pax_global_extensions() {
            continue; // GitHub archives carry the commit id here
        }
        let path = e.path().map_err(io)?.into_owned();
        let name = path.to_string_lossy().into_owned();
        if !safe_rel(&name) {
            return Err(unsafe_entry(&name));
        }
        if kind.is_dir() {
            fs::create_dir_all(out.join(&path)).map_err(io)?;
        } else if kind.is_file() || kind.is_contiguous() {
            write(&path, &mut e)?;
        } else {
            return Err(unsafe_entry(&name));
        }
    }
    Ok(())
}

/// Compiles every c-dep source to a cached object (in parallel); returns all object paths.
pub fn build_objects(
    deps: &[Resolved],
    target: &Target,
    release: bool,
) -> Result<Vec<PathBuf>, String> {
    let jobs: Vec<_> = deps
        .iter()
        .flat_map(|r| r.dep.sources.iter().map(move |s| (r, s)))
        .collect();
    let mut objs = vec![];
    for r in deps.iter().filter(|r| r.dep.cargo) {
        objs.push(crate::rust_dep::staticlib(r, target, release)?);
    }
    if jobs.is_empty() {
        return Ok(objs);
    }
    let zig = ensure_zig()?;
    let obj_dir = object_dir()?;
    let mut todo = vec![];
    for (r, src) in jobs {
        let content = fs::read(r.root.join(src))
            .map_err(|e| format!("c-dep `{}`: không đọc được `{src}`: {e}", r.dep.name))?;
        let mut h = Sha256::new();
        let release_s = release.to_string();
        // "h1": objects are built with the S16 flags (PIC for the linux -pie link).
        let head = [
            DG_VERSION,
            ZIG_VERSION,
            "h2",
            target.triple,
            &release_s,
            &r.id,
            src,
        ];
        let flags = r
            .dep
            .defines
            .iter()
            .chain(&r.dep.include)
            .chain(&r.dep.host_flags)
            .map(String::as_str);
        for part in head.into_iter().chain(["--"]).chain(flags) {
            h.update(part);
            h.update([0]);
        }
        h.update(&content);
        let obj = obj_dir.join(format!("{}.o", &hex(&h.finalize())[..32]));
        if !is_whole_object(&obj) {
            todo.push((r, src, obj.clone()));
        }
        objs.push(obj);
    }
    if !todo.is_empty() {
        eprintln!("đang biên dịch {} file C/C++ của c-deps...", todo.len());
    }
    let next = AtomicUsize::new(0);
    let errors = Mutex::new(vec![]);
    let threads = std::thread::available_parallelism().map_or(4, |n| n.get());
    std::thread::scope(|s| {
        for _ in 0..threads.min(todo.len()) {
            s.spawn(|| {
                while let Some((r, src, obj)) = todo.get(next.fetch_add(1, Ordering::Relaxed)) {
                    if let Err(e) = compile_obj(&zig, r, src, obj, target, release) {
                        errors.lock().unwrap().push(e);
                    }
                }
            });
        }
    });
    let errors = errors.into_inner().unwrap();
    if !errors.is_empty() {
        return Err(errors.join("\n"));
    }
    Ok(objs)
}

pub fn object_dir() -> Result<PathBuf, String> {
    let dir = cache_root()?.join("obj");
    fs::create_dir_all(&dir).map_err(|e| format!("không tạo được {}: {e}", dir.display()))?;
    Ok(dir)
}

pub fn write_atomic(path: &Path, data: &[u8]) -> Result<(), String> {
    let tmp = path.with_extension(format!("{}.tmp", uniq()));
    fs::write(&tmp, data)
        .and_then(|_| fs::rename(&tmp, path))
        .map_err(|e| format!("không ghi được {}: {e}", path.display()))
}

fn compile_obj(
    zig: &Path,
    r: &Resolved,
    src: &str,
    obj: &Path,
    target: &Target,
    release: bool,
) -> Result<(), String> {
    let tmp = obj.with_extension(format!("{}.tmp", uniq()));
    let mut cmd = zig_command(zig)?;
    // cwd-relative names (N3). Third-party C often has benign UB that zig cc's debug UBSan traps on.
    cmd.current_dir(&r.root).args([
        if crate::cdeps::is_cpp(src) {
            "c++"
        } else {
            "cc"
        },
        "-c",
        if release { "-O2" } else { "-O0" },
        "-fno-sanitize=undefined",
        "-target",
        target.triple,
    ]);
    cmd.args(hardening(target, false));
    if crate::cdeps::is_cpp(src) && target.triple.starts_with("wasm32") {
        cmd.arg("-fno-exceptions");
    }
    cmd.args(&r.dep.host_flags);
    cmd.args(r.dep.include.iter().map(|i| format!("-I{i}")));
    cmd.args(r.dep.defines.iter().map(|d| format!("-D{d}")));
    cmd.arg("-o").arg(&tmp).arg(src);
    let out = cmd
        .stdin(Stdio::null())
        .output()
        .map_err(|e| format!("không chạy được zig ({}): {e}", zig.display()))?;
    if !out.status.success() {
        let _ = fs::remove_file(&tmp);
        let stderr = String::from_utf8_lossy(&out.stderr);
        let why = match stderr.contains("exceptions disabled") {
            true => "\ncách sửa: target wasm32 biên dịch C++ không có ngoại lệ, nên mã dùng `throw`/`try`/`catch` không dịch được; bỏ ngoại lệ khỏi thư viện (trả mã lỗi) hoặc build cho target native",
            false => "",
        };
        return Err(format!(
            "c-dep `{}`: biên dịch `{src}` thất bại ({}):\n{}{stderr}{why}",
            r.dep.name,
            target.triple,
            String::from_utf8_lossy(&out.stdout),
        ));
    }
    fs::rename(&tmp, obj).map_err(|e| format!("không ghi được {}: {e}", obj.display()))
}

/// `zig translate-c` of `#include "<header>"` (or of an empty header: the baseline), cached by
/// hash(zig, target, include dirs, defines, header name, `content_key`). `content_key` must
/// cover the contents of the header and of every project sub-header it pulls in.
pub fn translate_c(
    zig: &Path,
    target: &Target,
    env: &CEnv,
    header: Option<&str>,
    content_key: &str,
    extra: &str,
) -> Result<String, String> {
    unless_the_tool_failed(|| {
        read_header(zig, target, env, header, content_key, extra, "translate-c")
    })
}

pub fn record_layouts(
    zig: &Path,
    target: &Target,
    env: &CEnv,
    header: &str,
    content_key: &str,
    extra: &str,
) -> Result<String, String> {
    unless_the_tool_failed(|| read_header(zig, target, env, Some(header), content_key, extra, "cc"))
}

fn unless_the_tool_failed(
    mut read: impl FnMut() -> Result<String, String>,
) -> Result<String, String> {
    for _ in 0..2 {
        match read() {
            Err(why) if crate::cpp::errors_in_source(&why).is_none() => {}
            answer => return answer,
        }
    }
    read()
}

fn read_header(
    zig: &Path,
    target: &Target,
    env: &CEnv,
    header: Option<&str>,
    content_key: &str,
    extra: &str,
    tool: &str,
) -> Result<String, String> {
    let mut h = Sha256::new();
    if tool != "translate-c" {
        h.update(tool);
    }
    h.update(extra);
    h.update(format!(
        "{ZIG_VERSION}\0{}\0{}\0",
        target.triple,
        header.unwrap_or("")
    ));
    for i in &env.include {
        h.update(i.to_string_lossy().as_bytes());
        h.update([0]);
    }
    for d in &env.defines {
        h.update(d);
        h.update([1]);
    }
    h.update(content_key);
    let key = hex(&h.finalize());
    let cache = cache_root()?;
    let dir = cache.join("cbind").join(&key[..32]);
    let out_file = dir.join("out.zig");
    if let Ok(s) = fs::read_to_string(&out_file) {
        return Ok(s);
    }
    let rejected = dir.join("rejected.txt");
    if let Ok(why) = fs::read_to_string(&rejected) {
        return Err(why);
    }
    let own = dir.join(uniq());
    fs::create_dir_all(&own).map_err(|e| format!("không tạo được {}: {e}", own.display()))?;
    let include = header.map_or(String::new(), |hd| format!("#include \"{hd}\"\n"));
    let wrapper = include + extra;
    fs::write(own.join("wrapper.h"), wrapper)
        .map_err(|e| format!("không ghi được wrapper.h: {e}"))?;
    let marker = cache.join(format!("translate-c-{ZIG_VERSION}.ok"));
    if !marker.is_file() {
        eprintln!("đang chuẩn bị translate-c lần đầu (khoảng 1 phút)...");
    }
    let mut cmd = zig_command(zig)?;
    cmd.current_dir(&own)
        .args([tool, "-lc", "-target", target.triple]);
    if tool == "cc" {
        let now = std::time::UNIX_EPOCH
            .elapsed()
            .unwrap_or_default()
            .as_nanos();
        let past_the_zig_cache = format!("-DDG_READ={now}");
        cmd.args(["-w", "-c", "-xc", "-o", "layouts.o", &past_the_zig_cache])
            .args([
                "-Xclang",
                "-fdump-record-layouts-complete",
                "-ferror-limit=0",
            ]);
    }
    cmd.args(env.include_args());
    cmd.args(env.defines.iter().map(|d| format!("-D{d}")));
    let raw = own.join("out.tmp");
    let raw_file =
        fs::File::create(&raw).map_err(|e| format!("không ghi được {}: {e}", raw.display()))?;
    let run = cmd
        .arg("wrapper.h")
        .stdin(Stdio::null())
        .stdout(raw_file)
        .output();
    let text = fs::read_to_string(&raw);
    if tool == "translate-c" && matches!(&run, Ok(o) if o.status.success()) && text.is_ok() {
        let _ = fs::rename(&raw, &out_file);
    }
    let _ = fs::remove_dir_all(&own);
    let out = run.map_err(|e| format!("không chạy được zig ({}): {e}", zig.display()))?;
    if tool == "cc" {
        let refused = String::from_utf8_lossy(&out.stderr);
        if out.status.success() || only_const_members_refused(&refused) {
            let layouts = text.map_err(|e| format!("không đọc được kết quả của clang: {e}"))?;
            let answer = format!("{layouts}{refused}");
            write_atomic(&out_file, answer.as_bytes())?;
            return Ok(answer);
        }
    }
    if !out.status.success() {
        let why = String::from_utf8_lossy(&out.stderr);
        if !extra.is_empty() && why.contains("wrapper.h:") {
            let _ = fs::write(&rejected, why.as_bytes());
        }
        return Err(format!(
            "không dịch được header C `{}`:\n{}",
            header.unwrap_or("<rỗng>"),
            why.trim_end()
        ));
    }
    let _ = fs::write(&marker, "");
    text.map_err(|e| format!("không đọc được kết quả của translate-c: {e}"))
}

fn only_const_members_refused(clang: &str) -> bool {
    let mut errors = clang.lines().filter(|l| l.contains("error: ")).peekable();
    errors.peek().is_some() && errors.all(|l| l.contains("const-qualified"))
}

pub fn zig_command(zig: &Path) -> Result<Command, String> {
    let cache = cache_root()?.join("zig");
    let tmp = cache.join("tmp");
    fs::create_dir_all(&tmp).map_err(|e| format!("không tạo được {}: {e}", tmp.display()))?;
    let mut cmd = Command::new(zig);
    cmd.env_clear()
        .env("ZIG_GLOBAL_CACHE_DIR", &cache)
        .env("ZIG_LOCAL_CACHE_DIR", &cache)
        .env("TMP", &tmp)
        .env("TEMP", &tmp);
    Ok(cmd)
}

/// Compiles one C translation unit and links it with the c-dep `objects` and `env.libs` into an
/// executable for `target` with the pinned `zig cc`. The single place that links.
pub fn compile_c(
    c_src: &str,
    out_exe: &Path,
    target: &Target,
    release: bool,
    env: &CEnv,
    objects: &[PathBuf],
) -> Result<(), String> {
    link_c(
        c_src,
        out_exe,
        target,
        release,
        env,
        objects,
        Output::Program,
    )
}

pub fn compile_c_for_debugger(
    c_src: &str,
    out_exe: &Path,
    target: &Target,
    release: bool,
    env: &CEnv,
    objects: &[PathBuf],
) -> Result<(), String> {
    let kind = Output::DebuggableProgram;
    link_c(c_src, out_exe, target, release, env, objects, kind)
}

/// Like `compile_c` but links a CPython extension module (shared library, stable ABI). Python
/// symbols stay undefined (resolved by the interpreter); on Windows they resolve through an
/// import library for `python3.dll` made here with `zig dlltool` from `dg_cgen::PY_FUNCS`.
pub fn compile_python(
    c_src: &str,
    out: &Path,
    target: &Target,
    release: bool,
    env: &CEnv,
    objects: &[PathBuf],
) -> Result<(), String> {
    link_c(
        c_src,
        out,
        target,
        release,
        env,
        objects,
        Output::PythonModule,
    )
}

pub fn cache_clif_object(bytes: &[u8]) -> Result<PathBuf, String> {
    let dir = cache_root()?.join("clif");
    fs::create_dir_all(&dir).map_err(|e| format!("không tạo được {}: {e}", dir.display()))?;
    let path = dir.join(format!("{}.user.o", &hex(&Sha256::digest(bytes))[..32]));
    if !is_whole_object(&path) {
        let tmp = dir.join(format!("{}.user.tmp", uniq()));
        fs::write(&tmp, bytes)
            .and_then(|()| fs::rename(&tmp, &path))
            .map_err(|e| format!("không ghi được {}: {e}", path.display()))?;
    }
    Ok(path)
}

/// Import library source for `python3.dll`: exactly the symbols the glue uses.
fn python3_def() -> String {
    let mut d = String::from("LIBRARY python3.dll\nEXPORTS\n");
    for f in dg_cgen::PY_FUNCS {
        d.push_str(&format!("{f}\n"));
    }
    for v in dg_cgen::PY_DATA {
        d.push_str(&format!("{v} DATA\n"));
    }
    d
}

#[derive(Clone, Copy, PartialEq)]
pub enum Output {
    Program,
    DebuggableProgram,
    PythonModule,
}

fn triple_for(kind: Output, target: &Target) -> String {
    let must_load_into_a_glibc_interpreter = kind == Output::PythonModule && target.os == "linux";
    if must_load_into_a_glibc_interpreter {
        format!("{}-linux-gnu", target.arch)
    } else {
        target.triple.to_string()
    }
}

fn link_c(
    c_src: &str,
    out_exe: &Path,
    target: &Target,
    release: bool,
    env: &CEnv,
    objects: &[PathBuf],
    kind: Output,
) -> Result<(), String> {
    let python = kind == Output::PythonModule;
    let debuggable = kind == Output::DebuggableProgram;
    let zig = ensure_zig()?;
    let triple = triple_for(kind, target);
    let triple = triple.as_str();
    let mut h = Sha256::new();
    h.update(format!("{ZIG_VERSION}\0{triple}\0{release}\0{python}\0"));
    if debuggable {
        h.update(out_exe.to_string_lossy().as_bytes());
    }
    for p in env.include.iter().chain(objects) {
        h.update(p.to_string_lossy().as_bytes());
        h.update([0]);
    }
    for arg in env.link_args() {
        h.update(arg);
        h.update([1]);
    }
    h.update(c_src);
    let key = hex(&h.finalize());
    let cache_dir = cache_root()?.join("build").join(&key[..32]);
    fs::create_dir_all(&cache_dir)
        .map_err(|e| format!("không tạo được {}: {e}", cache_dir.display()))?;
    // The first build of this input works in the cache dir (zig's cache stays warm); a concurrent build of the
    // very same input (parallel tests, two terminals) works in its own subdir with the same relative file
    // names, so the output stays byte-identical (N3), and removes that subdir afterwards.
    let lock = cache_dir.join("build.lock");
    let owned = take_lock(&lock);
    let dir = if owned {
        cache_dir.clone()
    } else {
        cache_dir.join(format!("w{}", uniq()))
    };
    let res = (|| -> Result<(), String> {
        fs::create_dir_all(&dir).map_err(|e| format!("không tạo được {}: {e}", dir.display()))?;
        fs::write(dir.join("main.c"), c_src).map_err(|e| format!("không ghi được main.c: {e}"))?;
        let tmp_out = match out_exe.file_name().and_then(|n| n.to_str()) {
            Some(name) if debuggable => name,
            _ => "out.bin",
        };
        let _ = fs::remove_file(dir.join(tmp_out));
        let mut cmd = zig_command(&zig)?;
        // cwd-relative names so no absolute path ends up in the binary (N3).
        cmd.current_dir(&dir)
            .args(["cc", "-std=c11", "-fno-strict-aliasing", "-fwrapv"]);
        // -s in debug too: zig's libc objects carry DWARF with absolute ~/.dg paths and the Windows
        // PDB gets a fresh GUID per link, both of which break N3. Debug the C via `dg emit-c` instead.
        // Debug keeps zig's default UBSan; its source locations would embed the absolute zig lib
        // include path, so keep only the file name.
        cmd.args([
            if release { "-O3" } else { "-O0" },
            if debuggable { "-g" } else { "-s" },
            "-fsanitize-undefined-strip-path-components=-1",
        ]);
        if target.os == "windows" {
            cmd.arg("-Wl,-Brepro"); // PE TimeDateStamp from content hash, not the clock (zig only does this for release)
        }
        for flag in hardening(target, true) {
            match (python, *flag) {
                (true, "-pie") => {}
                (true, "-fPIE") => {
                    cmd.arg("-fPIC");
                }
                _ => {
                    cmd.arg(flag);
                }
            }
        }
        if python {
            cmd.arg("-shared");
            match target.os {
                "windows" => {
                    fs::write(dir.join("python3.def"), python3_def())
                        .map_err(|e| format!("không ghi được python3.def: {e}"))?;
                    let m = if target.arch == "aarch64" {
                        "arm64"
                    } else {
                        "i386:x86-64"
                    };
                    let mut dll = zig_command(&zig)?;
                    let o = dll
                        .current_dir(&dir)
                        .args(["dlltool", "-d", "python3.def", "-l", "python3.lib", "-m", m])
                        .stdin(Stdio::null())
                        .output()
                        .map_err(|e| format!("không chạy được zig dlltool: {e}"))?;
                    if !o.status.success() {
                        return Err(format!(
                            "zig dlltool thất bại ({}).\n{}{}",
                            target.triple,
                            String::from_utf8_lossy(&o.stdout),
                            String::from_utf8_lossy(&o.stderr)
                        ));
                    }
                }
                "macos" => {
                    cmd.args(["-fPIC", "-fvisibility=hidden"]);
                    cmd.arg("-Wl,-undefined,dynamic_lookup");
                }
                _ => {
                    cmd.args(["-fPIC", "-fvisibility=hidden"]);
                }
            }
        }
        cmd.args(env.include_args());
        if triple.contains("-linux-gnu") {
            cmd.arg("-pthread"); // glibc < 2.34 keeps pthread_* in libpthread; the thread runtime needs it
        }
        cmd.args(["-target", triple, "-o", tmp_out, "main.c"]);
        if python && target.os == "windows" {
            cmd.arg("python3.lib");
        }
        cmd.args(objects);
        cmd.args(env.link_args());
        if target.os == "windows" && c_src.contains("#define DG_NET 1") {
            cmd.arg("-lws2_32"); // std.net: WinSock
        }
        if needs_libdl(target, c_src) {
            cmd.arg("-ldl"); // std.net TLS loads libssl at run time
        }
        let out = cmd
            .stdin(Stdio::null())
            .output()
            .map_err(|e| format!("không chạy được zig ({}): {e}", zig.display()))?;
        if !out.status.success() {
            if let Some(why) = missing_c_code(&String::from_utf8_lossy(&out.stderr)) {
                return Err(why);
            }
        }
        if !out.status.success() && !objects.is_empty() {
            return Err(format!(
                "build/link với c-deps thất bại ({}); kiểm tra `libs` trong dg.toml.\n{}{}",
                triple,
                String::from_utf8_lossy(&out.stdout),
                String::from_utf8_lossy(&out.stderr)
            ));
        }
        if !out.status.success() {
            return Err(format!(
            "mã C sinh ra không biên dịch được bằng zig cc ({}).\n\
             Đây là lỗi nội bộ (bug) của dg, không phải lỗi trong code của bạn — hãy báo lại kèm file {}.\n{}{}",
            target.triple,
            dir.join("main.c").display(),
            String::from_utf8_lossy(&out.stdout),
            String::from_utf8_lossy(&out.stderr)
        ));
        }
        if let Some(parent) = out_exe.parent().filter(|p| !p.as_os_str().is_empty()) {
            fs::create_dir_all(parent)
                .map_err(|e| format!("không tạo được {}: {e}", parent.display()))?;
        }
        copy_exe(&dir.join(tmp_out), out_exe)?;
        let symbols = Path::new(tmp_out).with_extension("pdb");
        if debuggable && dir.join(&symbols).is_file() {
            copy_exe(&dir.join(&symbols), &out_exe.with_extension("pdb"))?;
        }
        Ok(())
    })();
    if owned {
        let _ = fs::remove_file(&lock);
    } else if dir.starts_with(&cache_dir) && dir != cache_dir {
        let _ = fs::remove_dir_all(&dir);
    }
    res
}

/// Creates `lock` exclusively; a lock older than 10 minutes is left over from a killed build and is taken over.
fn take_lock(lock: &Path) -> bool {
    let create = || {
        fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(lock)
            .is_ok()
    };
    if create() {
        return true;
    }
    let stale = fs::metadata(lock)
        .and_then(|m| m.modified())
        .ok()
        .and_then(|t| t.elapsed().ok())
        .is_some_and(|age| age.as_secs() > 600);
    stale && fs::remove_file(lock).is_ok() && create()
}

#[cfg(unix)]
fn replace_with(dst: &Path, fill: impl FnOnce(&Path) -> std::io::Result<()>) -> Result<(), String> {
    let failed = |e: std::io::Error| format!("không ghi được {}: {e}", dst.display());
    if dst.exists() && !dst.is_file() {
        return fill(dst).map_err(failed);
    }
    let mut fresh = dst.as_os_str().to_owned();
    fresh.push(format!(".{}.tmp", std::process::id()));
    let fresh = Path::new(&fresh);
    let moved = fill(fresh).and_then(|_| fs::rename(fresh, dst));
    if moved.is_err() {
        let _ = fs::remove_file(fresh);
    }
    moved.map_err(failed)
}

#[cfg(unix)]
fn copy_exe(src: &Path, dst: &Path) -> Result<(), String> {
    replace_with(dst, |fresh| fs::copy(src, fresh).map(|_| ()))
}

#[cfg(unix)]
fn write_exe(exe: &[u8], dst: &Path) -> Result<(), String> {
    use std::os::unix::fs::OpenOptionsExt;
    replace_with(dst, |fresh| {
        let mut to_new_file = fs::OpenOptions::new();
        to_new_file.write(true).create(true).truncate(true);
        to_new_file.mode(0o755).open(fresh)?.write_all(exe)
    })
}

#[cfg(not(unix))]
fn write_exe(exe: &[u8], dst: &Path) -> Result<(), String> {
    fs::write(dst, exe).map_err(|e| format!("không ghi được {}: {e}", dst.display()))
}

/// Copies a freshly linked exe to its final path. ERROR_SHARING_VIOLATION (32): another `dg run` of the
/// same program may still be executing or scanning the previous exe at that path (two test processes
/// building `build/windows-x64/<name>.exe` at once did exactly that), so wait for it like `own_link_pe`.
/// ERROR_USER_MAPPED_FILE (1224): the previous exe is still running (its image is mapped); same wait.
#[cfg(windows)]
fn copy_exe(src: &Path, dst: &Path) -> Result<(), String> {
    let mut tries = 0;
    loop {
        match fs::copy(src, dst) {
            Ok(_) => return Ok(()),
            Err(e) if matches!(e.raw_os_error(), Some(32 | 1224)) && tries < 50 => {
                tries += 1;
                std::thread::sleep(std::time::Duration::from_millis(100));
            }
            Err(e) => return Err(format!("không ghi được {}: {e}", dst.display())),
        }
    }
}

/// Cranelift debug backend (`--backend clif`): `helper_c` (runtime + per-type helpers + wrappers)
/// is compiled by zig once per distinct content into `~/.dg/cache/clif/<hash>.o`; the user
/// object comes from `dg-clif`; zig only links the two.
pub const HELPER_FAILED: &str = "biên dịch đơn vị helper";

/// Hashes C header inputs for helper compilation without leaking absolute project dir paths into
/// the cache key (N3). When `headers` is empty (`import c` not used), no header inputs apply.
fn hash_c_headers(h: &mut Sha256, env: &CEnv, headers: &[String]) -> Result<(), String> {
    if headers.is_empty() {
        return Ok(());
    }
    for d in &env.defines {
        h.update(d.as_bytes());
        h.update([0]);
    }
    for hd in headers {
        h.update(hd.as_bytes());
        h.update([1]);
        for path in env
            .include
            .iter()
            .map(|i| i.join(hd))
            .filter(|p| p.is_file())
        {
            h.update(crate::cdeps::project_headers(&path, &env.include)?.2);
            h.update([2]);
        }
    }
    Ok(())
}

pub fn is_whole_object(path: &Path) -> bool {
    let mut start = [0; 16];
    fs::File::open(path)
        .and_then(|mut f| f.read_exact(&mut start))
        .is_ok()
        && start != [0; 16]
}

pub fn separate_runtime(target: &Target) -> bool {
    target.os == "windows" && target.arch == "x86_64"
}

pub fn link_clif(
    user_obj: &[u8],
    units: &dg_cgen::HelperUnits,
    out_exe: &Path,
    target: &Target,
    env: &CEnv,
    headers: &[String],
    objects: &[PathBuf],
) -> Result<(), String> {
    let zig = ensure_zig()?;
    let dir = cache_root()?.join("clif");
    fs::create_dir_all(&dir).map_err(|e| format!("không tạo được {}: {e}", dir.display()))?;
    let run = |mut cmd: Command, what: &str| -> Result<(), String> {
        let out = cmd
            .stdin(Stdio::null())
            .output()
            .map_err(|e| format!("không chạy được zig ({}): {e}", zig.display()))?;
        if out.status.success() {
            return Ok(());
        }
        if let Some(why) = missing_c_code(&String::from_utf8_lossy(&out.stderr)) {
            return Err(why);
        }
        Err(format!(
            "{what} thất bại ({}); đây là lỗi nội bộ của backend clif.
{}{}",
            target.triple,
            String::from_utf8_lossy(&out.stdout),
            String::from_utf8_lossy(&out.stderr)
        ))
    };
    let compile =
        |src: &str, headers: &[String], extra: &[&str]| -> Result<(String, PathBuf), String> {
            let mut h = Sha256::new();
            h.update(format!("{DG_VERSION}\0{ZIG_VERSION}\0{}\0", target.triple));
            for e in extra {
                h.update(e);
            }
            h.update(src);
            hash_c_headers(&mut h, env, headers)?;
            let key = hex(&h.finalize())[..32].to_string();
            let obj = dir.join(format!("{key}.o"));
            if is_whole_object(&obj) {
                return Ok((key, obj));
            }
            let wd = WorkDir::new(&dir)?;
            fs::write(wd.dir.join(format!("{key}.c")), src)
                .map_err(|e| format!("không ghi được {key}.c: {e}"))?;
            let tmp = format!("{key}.tmp{}.o", uniq());
            let mut cmd = zig_command(&zig)?;
            cmd.current_dir(&wd.dir)
                .args(["cc", "-std=c11", "-fno-strict-aliasing", "-fwrapv", "-O0"])
                .args(["-fno-sanitize=undefined", "-c", "-target", target.triple])
                .args(extra)
                .args(hardening(target, false));
            if !headers.is_empty() {
                cmd.args(env.include_args());
            }
            cmd.args(["-o", &tmp, &format!("{key}.c")]);
            run(cmd, HELPER_FAILED)?;
            if let Err(e) = fs::rename(wd.dir.join(&tmp), &obj) {
                let _ = fs::remove_file(wd.dir.join(&tmp));
                if !is_whole_object(&obj) {
                    return Err(format!("không ghi được {}: {e}", obj.display()));
                }
            }
            Ok((key, obj))
        };
    let helper_c = &units.helper;
    let (key, helper_o) = compile(helper_c, headers, &[])?;
    let mut objects = objects.to_vec();
    if let Some(src) = &units.separate_runtime {
        objects.push(compile(src, &[], &["-ffunction-sections", "-fdata-sections"])?.1);
    }
    let objects = &objects[..];
    // No env switch here: builds must not depend on the host environment (N2); a linker error
    // already falls back to the zig link below.
    // System libraries (`libs`) need zig's library search; c-dep objects go through `dg-link`.
    if matches!(target.name, "linux-x64" | "linux-arm64") && env.libs.is_empty() {
        // The helper object is the same -fPIE one the zig link uses (only PC32/PLT32/GOTPCREL
        // relocations, which dg-link supports), so the cache is shared.
        match own_link(
            &zig,
            target.triple,
            Some(&helper_o),
            user_obj,
            objects,
            out_exe,
        ) {
            Ok(()) => return Ok(()),
            Err(e) => eprintln!("ghi chú: linker riêng không link được ({e}), dùng zig để link"),
        }
    }
    if target.os == "windows" && target.arch == "x86_64" && env.libs.is_empty() {
        let net = helper_c.contains("#define DG_NET 1"); // std.net: WinSock
        match own_link_pe(
            &zig,
            target.triple,
            Some(&helper_o),
            user_obj,
            objects,
            WindowsImage {
                net,
                python_module: None,
            },
            out_exe,
        ) {
            Ok(()) => return Ok(()),
            Err(e) => eprintln!("ghi chú: linker riêng không link được ({e}), dùng zig để link"),
        }
    }
    let mut h = Sha256::new();
    h.update(&key);
    h.update(user_obj);
    for p in objects {
        h.update(p.to_string_lossy().as_bytes()); // content-addressed names (build_objects)
        h.update([0]);
    }
    for arg in env.link_args() {
        h.update(arg);
        h.update([1]);
    }
    let lk = hex(&h.finalize())[..32].to_string();
    let ldir = cache_root()?.join("build").join(format!("clif-{lk}"));
    fs::create_dir_all(&ldir).map_err(|e| format!("không tạo được {}: {e}", ldir.display()))?;
    let wd = WorkDir::new(&ldir)?;
    fs::write(wd.dir.join("user.o"), user_obj)
        .map_err(|e| format!("không ghi được user.o: {e}"))?;
    let mut cmd = zig_command(&zig)?;
    cmd.current_dir(&wd.dir)
        .args(["cc", "-O0", "-s", "-target", target.triple]);
    if target.os == "windows" {
        cmd.arg("-Wl,-Brepro");
    }
    if target.triple.contains("-linux-gnu") {
        cmd.arg("-pthread");
    }
    cmd.args(hardening(target, true))
        .args(["-o", "out.bin", "user.o"])
        .arg(&helper_o)
        .args(objects);
    cmd.args(env.link_args());
    if target.os == "windows" && helper_c.contains("#define DG_NET 1") {
        cmd.arg("-lws2_32"); // std.net: WinSock
    }
    if needs_libdl(target, helper_c) {
        cmd.arg("-ldl"); // std.net TLS loads libssl at run time
    }
    run(cmd, "link")?;
    if let Some(parent) = out_exe.parent().filter(|p| !p.as_os_str().is_empty()) {
        fs::create_dir_all(parent)
            .map_err(|e| format!("không tạo được {}: {e}", parent.display()))?;
    }
    copy_exe(&wd.dir.join("out.bin"), out_exe)?;
    Ok(())
}

fn missing_c_code(linker_output: &str) -> Option<String> {
    let mut names: Vec<&str> = vec![];
    for line in linker_output.lines() {
        let Some((_, name)) = line.split_once("undefined symbol: ") else {
            continue;
        };
        let name = name.split_whitespace().next()?;
        let mach_o = line.starts_with("error: undefined symbol: _");
        let name = if mach_o { &name[1..] } else { name };
        if name.starts_with("dg_") {
            return None;
        }
        if !names.contains(&name) {
            names.push(name);
        }
    }
    if names.is_empty() {
        return None;
    }
    let list: Vec<String> = names.iter().map(|n| format!("`{n}`")).collect();
    Some(format!(
        "không tìm thấy mã của {}: header C có khai báo nhưng không có file nguồn hay thư viện nào chứa nó.\n\
         \x20  = cách sửa: thêm file `.c` hoặc `.cpp` định nghĩa nó vào `sources` của `[c-deps]`, hoặc tên thư viện vào `libs`; hàm viết bằng C++ phải nằm trong `extern \"C\"`\n{}",
        list.join(", "),
        linker_output.trim_end()
    ))
}

fn run_for_llvm(mut cmd: Command, what: &str, triple: &str) -> Result<(), String> {
    let out = cmd
        .stdin(Stdio::null())
        .output()
        .map_err(|e| format!("không chạy được zig: {e}"))?;
    if out.status.success() {
        return Ok(());
    }
    if let Some(why) = missing_c_code(&String::from_utf8_lossy(&out.stderr)) {
        return Err(why);
    }
    Err(format!(
        "{what} thất bại ({triple}); đây là lỗi nội bộ của backend llvm.\n{}{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    ))
}

fn llvm_dir() -> Result<PathBuf, String> {
    let dir = cache_root()?.join("llvm");
    fs::create_dir_all(&dir).map_err(|e| format!("không tạo được {}: {e}", dir.display()))?;
    Ok(dir)
}

#[derive(Clone, Copy)]
pub struct Incremental<'a> {
    pub program: &'a dg_ir::Program,
    pub lines_per_part: usize,
}

pub struct LlvmUnit<'a> {
    pub user_ll: &'a str,
    pub helper_c: &'a str,
    pub headers: &'a [String],
    pub kind: Output,
    pub incremental: Option<Incremental<'a>>,
}

#[derive(Clone, Copy, Debug)]
enum Emit {
    Object,
    Bitcode,
    Text,
}

struct LlvmCompiler {
    zig: PathBuf,
    dir: PathBuf,
    triple: String,
    position: Option<&'static str>,
}

impl LlvmCompiler {
    fn new(kind: Output, target: &Target) -> Result<Self, String> {
        Ok(LlvmCompiler {
            zig: ensure_zig()?,
            dir: llvm_dir()?,
            triple: triple_for(kind, target),
            position: match (target.os, kind) {
                ("windows", _) => None,
                (_, Output::PythonModule) => Some("-fPIC"),
                ("linux", _) => Some("-fPIE"),
                _ => None,
            },
        })
    }

    fn compile(
        &self,
        src: &str,
        ext: &str,
        flags: &[&str],
        inputs: &Sha256,
        emit: Emit,
    ) -> Result<PathBuf, String> {
        let triple = &self.triple;
        let mut h = inputs.clone();
        h.update(format!(
            "llvm-unit\0{DG_VERSION}\0{ZIG_VERSION}\0{triple}\0{ext}\0{emit:?}\0"
        ));
        h.update(src);
        let key = hex(&h.finalize())[..32].to_string();
        let obj = self.dir.join(format!("{key}.o"));
        if is_whole_object(&obj) {
            return Ok(obj);
        }
        let wd = WorkDir::new(&self.dir)?;
        let name = format!("{key}.{ext}");
        fs::write(wd.dir.join(&name), src).map_err(|e| format!("không ghi được {name}: {e}"))?;
        let tmp = format!("{key}.tmp{}.o", uniq());
        let mut cmd = zig_command(&self.zig)?;
        cmd.current_dir(&wd.dir)
            .args(["cc", "-O3", "-target", triple])
            .args(match emit {
                Emit::Object => &["-c"][..],
                Emit::Bitcode => &["-c", "-emit-llvm"],
                Emit::Text => &["-S", "-emit-llvm"],
            })
            .args(flags)
            .args(["-o", &tmp, &name]);
        run_for_llvm(cmd, HELPER_FAILED, triple)?;
        if let Err(e) = fs::rename(wd.dir.join(&tmp), &obj) {
            let _ = fs::remove_file(wd.dir.join(&tmp));
            if !is_whole_object(&obj) {
                return Err(format!("không ghi được {}: {e}", obj.display()));
            }
        }
        Ok(obj)
    }

    fn helper(
        &self,
        unit: &LlvmUnit,
        target: &Target,
        env: &CEnv,
        emit: Emit,
    ) -> Result<PathBuf, String> {
        let mut inputs = Sha256::new();
        hash_c_headers(&mut inputs, env, unit.headers)?;
        let mut flags = vec![
            "-std=c11",
            "-fno-strict-aliasing",
            "-fwrapv",
            "-fno-sanitize=undefined",
        ];
        flags.extend(hardening(target, false).iter().filter(|f| **f != "-fPIE"));
        flags.extend(self.position);
        let include = if unit.headers.is_empty() {
            vec![]
        } else {
            env.include_args()
        };
        flags.extend(include.iter().map(String::as_str));
        inputs.update(self.position.unwrap_or_default());
        let symbols = if unit.kind == Output::DebuggableProgram {
            "-g"
        } else {
            "-g0"
        };
        inputs.update(symbols);
        flags.push(symbols);
        if let Emit::Text = emit {
            flags.extend(["-Xclang", "-disable-llvm-passes"]);
        }
        self.compile(unit.helper_c, "c", &flags, &inputs, emit)
    }

    fn ir(&self, src: &str, inputs: &Sha256, extra: &[&str]) -> Result<PathBuf, String> {
        let mut inputs = inputs.clone();
        inputs.update("sections-gc");
        inputs.update(self.position.unwrap_or_default());
        let mut flags = vec![
            "-Wno-override-module",
            "-ffunction-sections",
            "-fdata-sections",
        ];
        flags.extend(extra);
        flags.extend(self.position);
        self.compile(src, "ll", &flags, &inputs, Emit::Object)
            .map_err(|e| e.replacen(HELPER_FAILED, "biên dịch LLVM IR", 1))
    }
}

fn llvm_object(unit: &LlvmUnit, target: &Target, env: &CEnv) -> Result<PathBuf, String> {
    let llvm = LlvmCompiler::new(unit.kind, target)?;
    let helper = llvm.helper(unit, target, env, Emit::Bitcode)?;
    // The helper bitcode is merged into the user module before optimization
    // (`-mlink-builtin-bitcode`, so the wrappers still inline) and emitted as ONE native object.
    let path = helper.to_string_lossy();
    let mut inputs = Sha256::new();
    inputs.update(
        helper
            .file_name()
            .unwrap_or_default()
            .to_string_lossy()
            .as_bytes(),
    );
    let merge = ["-Xclang", "-mlink-builtin-bitcode", "-Xclang", &path];
    llvm.ir(unit.user_ll, &inputs, &merge)
}

const PART_MEMORY_MB: u64 = 700;
const DATA_AND_ONE_PART: usize = 2;

fn llvm_parts(
    unit: &LlvmUnit,
    split: Incremental,
    target: &Target,
    env: &CEnv,
) -> Result<Option<Vec<PathBuf>>, String> {
    let llvm = LlvmCompiler::new(unit.kind, target)?;
    let helper = llvm.helper(unit, target, env, Emit::Text)?;
    let text = fs::read_to_string(&helper)
        .map_err(|e| format!("không đọc được {}: {e}", helper.display()))?
        .replace("\r\n", "\n");
    let parts =
        match dg_llvm::split::split(unit.user_ll, &text, split.program, split.lines_per_part) {
            Ok(parts) if parts.len() <= DATA_AND_ONE_PART => return Ok(None),
            Ok(parts) => parts,
            Err(why) => {
                eprintln!("ghi chú: không chia khối được ({why}), dịch cả chương trình một lần");
                return Ok(None);
            }
        };
    let cpus = std::thread::available_parallelism().map_or(1, |n| n.get());
    let fit = free_memory_mb().map_or(2, |mb| mb / 4 * 3 / PART_MEMORY_MB);
    let at_once = usize::try_from(fit)
        .unwrap_or(cpus)
        .clamp(1, cpus.div_ceil(2));
    let next = std::sync::atomic::AtomicUsize::new(0);
    let built: Vec<_> = parts.iter().map(|_| std::sync::OnceLock::new()).collect();
    std::thread::scope(|s| {
        for _ in 0..at_once.min(parts.len()) {
            s.spawn(|| loop {
                let i = next.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                let Some(part) = parts.get(i) else { break };
                let _ = built[i].set(llvm.ir(part, &Sha256::new(), &[]));
            });
        }
    });
    let objects: Result<Vec<_>, _> = built.into_iter().filter_map(|b| b.into_inner()).collect();
    objects.map(Some)
}

pub fn link_llvm_python(
    unit: &LlvmUnit,
    module: &str,
    out: &Path,
    target: &Target,
    env: &CEnv,
    objects: &[PathBuf],
) -> Result<(), String> {
    let program = llvm_object(unit, target, env)?;
    if target.os == "windows" && env.libs.is_empty() {
        let net = unit.helper_c.contains("#define DG_NET 1");
        let linked = fs::read(&program)
            .map_err(|e| format!("không đọc được {}: {e}", program.display()))
            .and_then(|user| {
                let zig = ensure_zig()?;
                let image = WindowsImage {
                    net,
                    python_module: Some(module),
                };
                own_link_pe(&zig, target.triple, None, &user, objects, image, out)
            });
        match linked {
            Ok(()) => return Ok(()),
            Err(e) => eprintln!("ghi chú: linker riêng không link được ({e}), dùng zig để link"),
        }
    }
    let mut objects = objects.to_vec();
    objects.push(program);
    let features: String = unit
        .helper_c
        .lines()
        .filter(|l| l.starts_with("#define DG_") && l.ends_with(" 1"))
        .map(|l| format!("{l}\n"))
        .collect();
    compile_python(&features, out, target, true, env, &objects)
}

pub fn link_llvm(
    unit: &LlvmUnit,
    out_exe: &Path,
    target: &Target,
    env: &CEnv,
    objects: &[PathBuf],
) -> Result<(), String> {
    let parts = match unit.incremental {
        Some(split) => llvm_parts(unit, split, target, env)?,
        None => None,
    };
    let mut all = match parts {
        Some(parts) => parts,
        None => vec![llvm_object(unit, target, env)?],
    };
    all.extend_from_slice(objects);
    let program = all.remove(0);
    let objects = &all[..];
    let debuggable = unit.kind == Output::DebuggableProgram;
    let helper_c = unit.helper_c;
    let zig = ensure_zig()?;
    let dir = llvm_dir()?;
    let net = helper_c.contains("#define DG_NET 1"); // std.net: WinSock
    if debuggable && target.os == "windows" {
        return link_debuggable_pe(&zig, &dir, &program, objects, env, target, net, out_exe);
    }
    let own_linkable = matches!(
        target.name,
        "windows-x64" | "windows-arm64" | "linux-x64" | "linux-arm64"
    ) && env.libs.is_empty();
    if own_linkable && !debuggable {
        let linked = fs::read(&program)
            .map_err(|e| format!("không đọc được {}: {e}", program.display()))
            .and_then(|data| match target.os {
                "windows" => own_link_pe(
                    &zig,
                    target.triple,
                    None,
                    &data,
                    objects,
                    WindowsImage {
                        net,
                        python_module: None,
                    },
                    out_exe,
                ),
                _ => own_link(&zig, target.triple, None, &data, objects, out_exe),
            });
        match linked {
            Ok(()) => return Ok(()),
            Err(e) => eprintln!("ghi chú: linker riêng không link được ({e}), dùng zig để link"),
        }
    }
    let work = dir.join(format!("link{}", uniq()));
    fs::create_dir_all(&work).map_err(|e| format!("không tạo được {}: {e}", work.display()))?;
    let linked = (|| {
        let mut cmd = zig_command(&zig)?;
        let symbols = if debuggable { "-g" } else { "-s" };
        cmd.current_dir(&work)
            .args(["cc", "-O3", symbols, "-target", target.triple]);
        match target.os {
            "windows" => cmd.args(["-Wl,-Brepro", "-Wl,--gc-sections"]),
            "linux" => cmd.arg("-Wl,--gc-sections"),
            _ => cmd.arg("-Wl,-dead_strip"),
        };
        if target.triple.contains("-linux-gnu") {
            cmd.arg("-pthread");
        }
        cmd.args(hardening(target, true))
            .args(["-o", "out.bin"])
            .arg(&program)
            .args(objects)
            .args(env.link_args());
        if target.os == "windows" && net {
            cmd.arg("-lws2_32");
        }
        if needs_libdl(target, helper_c) {
            cmd.arg("-ldl"); // std.net TLS loads libssl at run time
        }
        run_for_llvm(cmd, "link", target.triple)?;
        if let Some(parent) = out_exe.parent().filter(|p| !p.as_os_str().is_empty()) {
            fs::create_dir_all(parent)
                .map_err(|e| format!("không tạo được {}: {e}", parent.display()))?;
        }
        copy_exe(&work.join("out.bin"), out_exe)
    })();
    let _ = fs::remove_dir_all(&work);
    linked
}

#[allow(clippy::too_many_arguments)]
fn link_debuggable_pe(
    zig: &Path,
    cache: &Path,
    program: &Path,
    objects: &[PathBuf],
    env: &CEnv,
    target: &Target,
    net: bool,
    out_exe: &Path,
) -> Result<(), String> {
    let name = out_exe
        .file_name()
        .ok_or_else(|| format!("đường dẫn đầu ra không hợp lệ: {}", out_exe.display()))?;
    let work = cache.join(format!("link{}", uniq()));
    fs::create_dir_all(&work).map_err(|e| format!("không tạo được {}: {e}", work.display()))?;
    let res = (|| {
        let mut cmd = zig_command(zig)?;
        cmd.current_dir(&work)
            .args(["cc", "-O3", "-g", "-target", target.triple, "-Wl,-Brepro"])
            .args(hardening(target, true))
            .arg("-o")
            .arg(name)
            .arg(program)
            .args(objects)
            .args(env.link_args());
        if net {
            cmd.arg("-lws2_32");
        }
        let out = cmd
            .stdin(Stdio::null())
            .output()
            .map_err(|e| format!("không chạy được zig ({}): {e}", zig.display()))?;
        if !out.status.success() {
            return Err(format!(
                "link bản có thông tin gỡ lỗi thất bại ({}).\n{}{}",
                target.triple,
                String::from_utf8_lossy(&out.stdout),
                String::from_utf8_lossy(&out.stderr)
            ));
        }
        if let Some(parent) = out_exe.parent().filter(|p| !p.as_os_str().is_empty()) {
            fs::create_dir_all(parent)
                .map_err(|e| format!("không tạo được {}: {e}", parent.display()))?;
        }
        copy_exe(&work.join(name), out_exe)?;
        copy_exe(
            &work.join(name).with_extension("pdb"),
            &out_exe.with_extension("pdb"),
        )
    })();
    let _ = fs::remove_dir_all(&work);
    res
}

/// Where a build of a cache dir's input runs: the cache dir itself for the first build (zig's cache stays
/// warm), or a private subdir with the same relative file names (byte-identical output, N3) while another
/// dg process builds in that dir. Dropping it releases the lock or removes the subdir.
struct WorkDir {
    dir: PathBuf,
    cache: PathBuf,
    owned: bool,
}

impl WorkDir {
    fn new(cache: &Path) -> Result<WorkDir, String> {
        let owned = take_lock(&cache.join("build.lock"));
        let dir = if owned {
            cache.to_path_buf()
        } else {
            cache.join(format!("w{}", uniq()))
        };
        fs::create_dir_all(&dir).map_err(|e| format!("không tạo được {}: {e}", dir.display()))?;
        Ok(WorkDir {
            dir,
            cache: cache.to_path_buf(),
            owned,
        })
    }
}

impl Drop for WorkDir {
    fn drop(&mut self) {
        if self.owned {
            let _ = fs::remove_file(self.cache.join("build.lock"));
        } else if self.dir.starts_with(&self.cache) && self.dir != self.cache {
            let _ = fs::remove_dir_all(&self.dir);
        }
    }
}

/// musl's static libc pieces for a Linux target, copied once per zig version out of zig's own cache:
/// `zig build-exe --verbose-link` of a trivial program prints the exact crt1.o / libc.a /
/// libzigc.a / libcompiler_rt.a it links.
fn libc_dir(zig: &Path, triple: &str) -> Result<PathBuf, String> {
    const FILES: [&str; 4] = ["rcrt1.o", "libc.a", "libzigc.a", "libcompiler_rt.a"];
    let clif = cache_root()?.join("clif");
    let dir = clif.join(format!("libc-pie-{ZIG_VERSION}-{triple}"));
    if FILES.iter().all(|f| dir.join(f).exists()) {
        return Ok(dir);
    }
    let tmp = clif.join(format!("libc.tmp{}", uniq()));
    fs::create_dir_all(&tmp).map_err(|e| format!("không tạo được {}: {e}", tmp.display()))?;
    fs::write(tmp.join("t.c"), "int main(void){return 0;}\n").map_err(|e| e.to_string())?;
    let out = zig_command(zig)?
        .current_dir(&tmp)
        .args([
            "build-exe",
            "t.c",
            "-lc",
            "-target",
            triple,
            "-static",
            "-fPIE",
        ])
        .args(["-O", "ReleaseFast", "--verbose-link", "-femit-bin=t.out"])
        .stdin(Stdio::null())
        .output()
        .map_err(|e| format!("không chạy được zig: {e}"))?;
    let text =
        String::from_utf8_lossy(&out.stdout).to_string() + &String::from_utf8_lossy(&out.stderr);
    let res = (|| {
        if !out.status.success() {
            return Err(format!("zig build-exe thất bại: {text}"));
        }
        // the link of t.out itself: with a cold zig cache, sub-compilations print their own ld.lld lines first
        let line = text
            .lines()
            .find(|l| l.contains("ld.lld") && l.contains("t.out"))
            .ok_or("không thấy dòng ld.lld của t.out")?;
        for f in FILES {
            let p = line
                .split_whitespace()
                .find(|t| t.ends_with(f))
                .ok_or(format!("zig không link {f}"))?;
            fs::copy(tmp.join(p), tmp.join(f)).map_err(|e| format!("không chép {p}: {e}"))?;
        }
        let _ = fs::remove_file(tmp.join("t.c"));
        let _ = fs::remove_file(tmp.join("t.out"));
        put_in_place(&tmp, &dir, &|| FILES.iter().all(|f| dir.join(f).exists()))
    })();
    let _ = fs::remove_dir_all(&tmp);
    res.map(|()| dir)
}

/// Links user object + helper object + musl with `dg-link` into `out_exe` (static-PIE ET_DYN).
fn own_link(
    zig: &Path,
    triple: &str,
    helper_o: Option<&Path>,
    user_obj: &[u8],
    objects: &[PathBuf],
    out_exe: &Path,
) -> Result<(), String> {
    let dir = libc_dir(zig, triple)?;
    let rd = |p: &Path, name: &str| {
        fs::read(p)
            .map(|data| dg_link::Input {
                name: name.into(),
                data,
            })
            .map_err(|e| format!("không đọc được {}: {e}", p.display()))
    };
    let mut inputs = vec![
        rd(&dir.join("rcrt1.o"), "rcrt1.o")?,
        dg_link::Input {
            name: "user.o".into(),
            data: user_obj.to_vec(),
        },
    ];
    if let Some(helper) = helper_o {
        inputs.push(rd(helper, "helper.o")?);
    }
    for (i, o) in objects.iter().enumerate() {
        inputs.push(rd(o, &format!("cdep{i}.o"))?);
    }
    for f in ["libc.a", "libzigc.a", "libcompiler_rt.a"] {
        inputs.push(rd(&dir.join(f), f)?);
    }
    let release = helper_o.is_none();
    let exe = if release {
        dg_link::link_stripped_static_pie(&inputs, "_start")?
    } else {
        dg_link::link_static_pie(&inputs, "_start")?
    };
    if let Some(parent) = out_exe.parent().filter(|p| !p.as_os_str().is_empty()) {
        fs::create_dir_all(parent)
            .map_err(|e| format!("không tạo được {}: {e}", parent.display()))?;
    }
    write_exe(&exe, out_exe)
}

fn needs_libdl(target: &Target, c_src: &str) -> bool {
    let loads = ["#define DG_NET 1", "#define DG_PY 1"];
    target.os == "linux" && target.triple.contains("gnu") && loads.iter().any(|d| c_src.contains(d))
}

struct WindowsImage<'a> {
    net: bool,
    python_module: Option<&'a str>,
}

fn files_to_link(lld_link: &str) -> Vec<&str> {
    let words = lld_link.split_whitespace().skip(1);
    words
        .map(|word| word.trim_matches('"'))
        .filter(|word| !word.starts_with('-'))
        .filter(|word| {
            let extension = Path::new(word).extension().and_then(|e| e.to_str());
            matches!(extension, Some("o" | "obj" | "a" | "lib"))
        })
        .collect()
}

fn win_crt_dir(zig: &Path, triple: &str, image: &WindowsImage) -> Result<PathBuf, String> {
    let (net, dll) = (image.net, image.python_module.is_some());
    let clif = cache_root()?.join("clif");
    let dir = clif.join(format!(
        "win-{ZIG_VERSION}-{triple}-{}{}",
        if dll { "dll-" } else { "" },
        if net { "net" } else { "plain" }
    ));
    if dir.join("done").exists() {
        return Ok(dir);
    }
    let tmp = clif.join(format!("crt.tmp{}", uniq()));
    fs::create_dir_all(&tmp).map_err(|e| format!("không tạo được {}: {e}", tmp.display()))?;
    let res = (|| {
        fs::write(tmp.join("t.c"), "int main(void){return 0;}\n").map_err(|e| e.to_string())?;
        let run = |args: &[&str]| -> Result<String, String> {
            let out = zig_command(zig)?
                .current_dir(&tmp)
                .args(["cc", "-target", triple, "-Wl,-Brepro"])
                .args(args)
                .stdin(Stdio::null())
                .output()
                .map_err(|e| format!("không chạy được zig: {e}"))?;
            let text = String::from_utf8_lossy(&out.stdout).to_string()
                + &String::from_utf8_lossy(&out.stderr);
            if out.status.success() {
                Ok(text)
            } else {
                Err(format!("zig cc thất bại: {text}"))
            }
        };
        run(&["-c", "-o", "t.o", "t.c"])?;
        let mut args = vec!["-v", "-o", "t.exe", "t.o"];
        if net {
            args.push("-lws2_32");
        }
        if dll {
            args.push("-shared");
        }
        let text = run(&args)?;
        let line = text
            .lines()
            .find(|l| l.starts_with("lld-link"))
            .ok_or("không thấy dòng lld-link")?;
        let mut n = 0;
        for p in files_to_link(line) {
            let p = tmp.join(p);
            if !p.is_file() {
                continue;
            }
            let name = p.file_name().map(|s| s.to_string_lossy().to_string());
            let name = name.unwrap_or_default();
            // the program's own object marks where user inputs go
            let stored = if name == "t.o" {
                "t.o".to_string()
            } else {
                format!("{n:02}-{name}")
            };
            n += 1;
            if stored != name {
                fs::copy(&p, tmp.join(&stored))
                    .map_err(|e| format!("không chép {}: {e}", p.display()))?;
            }
        }
        let only_our_own_object = n < 2;
        if only_our_own_object {
            return Err("lld-link không có input".into());
        }
        let _ = fs::remove_file(tmp.join("t.c"));
        let _ = fs::remove_file(tmp.join("t.exe"));
        let _ = fs::remove_file(tmp.join("t.pdb"));
        fs::write(tmp.join("done"), "").map_err(|e| e.to_string())?;
        put_in_place(&tmp, &dir, &|| dir.join("done").exists())
    })();
    let _ = fs::remove_dir_all(&tmp);
    res.map(|()| dir)
}

/// Links user object + helper object + mingw CRT with `dg-link` into a PE `out_exe`.
fn own_link_pe(
    zig: &Path,
    triple: &str,
    helper_o: Option<&Path>,
    user_obj: &[u8],
    objects: &[PathBuf],
    image: WindowsImage,
    out_exe: &Path,
) -> Result<(), String> {
    let dir = win_crt_dir(zig, triple, &image)?;
    let rd = |p: &Path, name: &str| {
        fs::read(p)
            .map(|data| dg_link::Input {
                name: name.into(),
                data,
            })
            .map_err(|e| format!("không đọc được {}: {e}", p.display()))
    };
    let fname = |p: &Path| {
        p.file_name()
            .map(|n| n.to_string_lossy().to_string())
            .unwrap_or_default()
    };
    let mut files: Vec<PathBuf> = fs::read_dir(&dir)
        .map_err(|e| e.to_string())?
        .filter_map(|e| e.ok().map(|e| e.path()))
        .filter(|p| fname(p) == "t.o" || fname(p).starts_with(|c: char| c.is_ascii_digit()))
        .collect();
    files.sort(); // `NN-` prefixes = link order; `t.o` sorts after digits, so place it by hand
    let (own, libs): (Vec<_>, Vec<_>) = files
        .into_iter()
        .partition(|p| p.file_name().is_some_and(|n| n == "t.o"));
    debug_assert!(own.len() == 1);
    let mut inputs = vec![];
    let mut rest = libs.into_iter().peekable();
    // leading objects (crt2.exe.o ...) first, then the program, then the archives
    while let Some(p) = rest.next_if(|p| p.extension().is_some_and(|e| e == "o" || e == "obj")) {
        inputs.push(rd(&p, &fname(&p))?);
    }
    inputs.push(dg_link::Input {
        name: "user.o".into(),
        data: user_obj.to_vec(),
    });
    if let Some(h) = helper_o {
        inputs.push(rd(h, "helper.o")?);
    }
    for (i, o) in objects.iter().enumerate() {
        inputs.push(rd(o, &format!("cdep{i}.o"))?);
    }
    for p in rest {
        inputs.push(rd(&p, &fname(&p))?);
    }
    let exe = match image.python_module {
        None => dg_link::link_pe(&inputs, "mainCRTStartup", &[])?,
        Some(module) => {
            let interpreter = dg_link::ImportLib {
                dll: "python3.dll".into(),
                symbols: dg_cgen::PY_FUNCS.iter().map(|s| s.to_string()).collect(),
                data: dg_cgen::PY_DATA.iter().map(|s| s.to_string()).collect(),
            };
            let dll = dg_link::Dll {
                name: &format!("{module}.pyd"),
                exports: &[&format!("PyInit_{module}")],
            };
            dg_link::link_dll(&inputs, "DllMainCRTStartup", &[interpreter], dll)?
        }
    };
    if let Some(parent) = out_exe.parent().filter(|p| !p.as_os_str().is_empty()) {
        fs::create_dir_all(parent)
            .map_err(|e| format!("không tạo được {}: {e}", parent.display()))?;
    }
    // ERROR_SHARING_VIOLATION (32): the previous exe at this path may still be closing or being
    // scanned; give it a moment (the zig path gets this delay for free). 1224 (ERROR_USER_MAPPED_FILE):
    // that exe is still running; wait the same way instead of falling back to zig.
    let mut tries = 0;
    loop {
        match fs::write(out_exe, &exe) {
            Ok(()) => return Ok(()),
            Err(e) if matches!(e.raw_os_error(), Some(32 | 1224)) && tries < 50 => {
                tries += 1;
                std::thread::sleep(std::time::Duration::from_millis(100));
            }
            Err(e) => return Err(format!("không ghi được {}: {e}", out_exe.display())),
        }
    }
}

/// S16 flags, debug and release alike. With musl, `-fPIE -pie` gives a static-pie (ET_DYN, no
/// PT_INTERP). macOS is PIE by default; wasm has no such features.
pub fn hardening(target: &Target, link: bool) -> &'static [&'static str] {
    match (target.os, link) {
        ("linux", true) => &[
            "-fPIE",
            "-pie",
            "-Wl,-z,relro,-z,now",
            "-Wl,-z,noexecstack",
            "-fstack-protector-strong",
        ],
        ("linux", false) => &["-fPIE", "-fstack-protector-strong"],
        ("windows", true) => &[
            "-Wl,--dynamicbase,--nxcompat,--high-entropy-va",
            "-fstack-protector-strong",
        ],
        ("windows" | "macos", _) => &["-fstack-protector-strong"],
        _ => &[],
    }
}

/// Scratch dir of a build script (its generated sources and executable), keyed by `key`.
pub fn script_dir(key: &str) -> Result<PathBuf, String> {
    let dir = cache_root()?.join("script").join(&key[..32]);
    fs::create_dir_all(&dir).map_err(|e| format!("không tạo được {}: {e}", dir.display()))?;
    Ok(dir)
}

/// Limits of a build script process (S11): `0` = unlimited.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Limits {
    pub timeout_s: u64,
    pub memory_mb: u64,
}

pub struct ScriptRun {
    pub code: i32,
    pub out: String,
    pub err: String,
    pub timed_out: bool,
}

#[cfg(unix)]
mod script_group {
    use std::sync::atomic::{AtomicI32, Ordering::SeqCst};

    const SIGKILL: i32 = 9;
    const STOP_SIGNALS: [i32; 3] = [1, 2, 15];
    const DEFAULT: usize = 0;
    const IGNORE: usize = 1;
    const NONE: i32 = 0;
    const STARTING: i32 = -1;
    const STOPPED: i32 = -100;

    static GROUP: AtomicI32 = AtomicI32::new(NONE);

    extern "C" {
        fn kill(pid: i32, sig: i32) -> i32;
        fn raise(sig: i32) -> i32;
        fn signal(sig: i32, handler: usize) -> usize;
    }

    extern "C" fn stop(sig: i32) {
        let group = match GROUP.compare_exchange(STARTING, STOPPED - sig, SeqCst, SeqCst) {
            Ok(_) => return,
            Err(group) => group,
        };
        // SAFETY: `kill`, `signal` and `raise` are async-signal-safe and touch no memory of ours.
        unsafe {
            if group > NONE {
                kill(-group, SIGKILL);
            }
            signal(sig, DEFAULT);
            raise(sig);
        }
    }

    pub struct ScriptGroup {
        old: [usize; 3],
        leader: i32,
    }

    impl ScriptGroup {
        pub fn starting() -> ScriptGroup {
            GROUP.store(STARTING, SeqCst);
            let old = STOP_SIGNALS.map(|sig| {
                // SAFETY: `stop` is a static function that is safe to run in a signal handler.
                let old = unsafe { signal(sig, stop as extern "C" fn(i32) as usize) };
                if old == IGNORE {
                    // SAFETY: puts back the disposition read just above.
                    unsafe { signal(sig, IGNORE) };
                }
                old
            });
            ScriptGroup { old, leader: NONE }
        }

        pub fn started(&mut self, pid: u32) {
            self.leader = pid as i32;
            let was = GROUP.swap(self.leader, SeqCst);
            if was <= STOPPED {
                stop(STOPPED - was);
            }
        }

        pub fn kill(&self) {
            if self.leader > NONE {
                // SAFETY: `kill` touches no memory of ours; the group is the one this script leads.
                unsafe { kill(-self.leader, SIGKILL) };
            }
        }
    }

    impl Drop for ScriptGroup {
        fn drop(&mut self) {
            self.kill();
            let was = GROUP.swap(NONE, SeqCst);
            if was <= STOPPED {
                stop(STOPPED - was);
            }
            for (sig, old) in STOP_SIGNALS.into_iter().zip(self.old) {
                // SAFETY: puts back the handler that was there before the script.
                unsafe { signal(sig, old) };
            }
        }
    }
}

#[cfg(target_os = "macos")]
fn memory_of(pid: i32) -> u64 {
    #[repr(C)]
    #[derive(Default)]
    struct Usage {
        uuid: [u8; 16],
        times_and_wakeups: [u64; 5],
        wired: u64,
        resident: u64,
        footprint: u64,
        start_and_exit: [u64; 2],
    }
    extern "C" {
        fn proc_pid_rusage(pid: i32, flavor: i32, usage: *mut Usage) -> i32;
    }
    let mut usage = Usage::default();
    // SAFETY: `Usage` has the layout of `rusage_info_v0`, which flavor 0 fills.
    let read = unsafe { proc_pid_rusage(pid, 0, &mut usage) } == 0;
    if read {
        usage.footprint
    } else {
        0
    }
}

#[cfg(target_os = "macos")]
fn group_memory(pgid: u32) -> u64 {
    const PROC_PGRP_ONLY: u32 = 2;
    extern "C" {
        fn proc_listpids(kind: u32, info: u32, buffer: *mut i32, bytes: i32) -> i32;
    }
    let mut pids = [0i32; 256];
    let bytes = std::mem::size_of_val(&pids) as i32;
    // SAFETY: the kernel writes at most `bytes` bytes into `pids`.
    let written = unsafe { proc_listpids(PROC_PGRP_ONLY, pgid, pids.as_mut_ptr(), bytes) };
    let count = (written.max(0) as usize / 4).min(pids.len());
    let used = pids[..count].iter().map(|pid| memory_of(*pid));
    used.max().unwrap_or(0)
}

#[cfg(windows)]
mod memcap {
    use std::ffi::c_void;
    use std::os::windows::io::AsRawHandle;
    #[repr(C)]
    struct Basic {
        per_process_time: i64,
        per_job_time: i64,
        flags: u32,
        min_ws: usize,
        max_ws: usize,
        active: u32,
        affinity: usize,
        priority: u32,
        scheduling: u32,
    }
    #[repr(C)]
    struct Extended {
        basic: Basic,
        io: [u64; 6],
        process_memory: usize,
        job_memory: usize,
        peak_process: usize,
        peak_job: usize,
    }
    extern "system" {
        fn CreateJobObjectW(attr: *mut c_void, name: *const u16) -> *mut c_void;
        fn SetInformationJobObject(
            job: *mut c_void,
            class: i32,
            info: *mut c_void,
            len: u32,
        ) -> i32;
        fn AssignProcessToJobObject(job: *mut c_void, process: *mut c_void) -> i32;
        fn CloseHandle(h: *mut c_void) -> i32;
    }
    /// Keeps the job open; closing it kills whatever is still inside (KILL_ON_JOB_CLOSE).
    pub struct Job(*mut c_void);
    impl Drop for Job {
        fn drop(&mut self) {
            unsafe { CloseHandle(self.0) };
        }
    }
    pub fn apply(child: &std::process::Child, mb: u64) -> Result<Job, String> {
        unsafe {
            let job = CreateJobObjectW(std::ptr::null_mut(), std::ptr::null());
            if job.is_null() {
                return Err("không tạo được Job Object".into());
            }
            let job = Job(job);
            let mut e: Extended = std::mem::zeroed();
            const PROCESS_MEMORY: u32 = 0x100;
            const KILL_ON_JOB_CLOSE: u32 = 0x2000;
            e.basic.flags = KILL_ON_JOB_CLOSE | if mb > 0 { PROCESS_MEMORY } else { 0 };
            e.process_memory = (mb as usize).saturating_mul(1 << 20);
            let size = std::mem::size_of::<Extended>() as u32;
            if SetInformationJobObject(job.0, 9, (&raw mut e).cast(), size) == 0
                || AssignProcessToJobObject(job.0, child.as_raw_handle().cast()) == 0
            {
                return Err("không áp được giới hạn bộ nhớ (Job Object)".into());
            }
            Ok(job)
        }
    }
}

#[cfg(all(target_os = "linux", target_pointer_width = "64"))]
fn cap_address_space(cmd: &mut Command, mb: u64) {
    use std::os::unix::process::CommandExt;
    #[repr(C)]
    struct Rlimit {
        cur: u64,
        max: u64,
    }
    extern "C" {
        fn setrlimit(resource: i32, rlim: *const Rlimit) -> i32;
    }
    let bytes = mb.saturating_mul(1 << 20);
    // SAFETY: setrlimit is async-signal-safe and touches no memory of ours.
    unsafe {
        cmd.pre_exec(move || {
            let r = Rlimit {
                cur: bytes,
                max: bytes,
            };
            if setrlimit(9, &r) != 0 {
                return Err(std::io::Error::last_os_error());
            }
            Ok(())
        });
    }
}

fn spawn_built(cmd: &mut Command) -> std::io::Result<std::process::Child> {
    const TRIES: u32 = 50;
    for _ in 1..TRIES {
        match cmd.spawn() {
            Err(e) if e.kind() == std::io::ErrorKind::ExecutableFileBusy => {
                std::thread::sleep(std::time::Duration::from_millis(20));
            }
            done => return done,
        }
    }
    cmd.spawn()
}

/// Runs a build script executable (S11) under `limits`: cwd = `cwd`, stdin closed, empty
/// environment plus only the `granted` variables (`extra` values win over the host's). Past the
/// timeout the process and everything it started are killed (`timed_out`).
pub fn run_script_limited(
    exe: &Path,
    cwd: &Path,
    args: &[String],
    granted: &[String],
    extra: &[(&str, &str)],
    limits: Limits,
) -> Result<ScriptRun, String> {
    let mut cmd = Command::new(exe);
    cmd.env_clear().current_dir(cwd).args(args);
    for name in granted {
        let value = match extra.iter().find(|(k, _)| k == name) {
            Some((_, v)) => Some(std::ffi::OsString::from(v)),
            None => std::env::var_os(name),
        };
        if let Some(v) = value {
            cmd.env(name, v);
        }
    }
    #[cfg(all(target_os = "linux", target_pointer_width = "64"))]
    if limits.memory_mb > 0 {
        cap_address_space(&mut cmd, limits.memory_mb);
    }
    #[cfg(not(any(
        windows,
        target_os = "macos",
        all(target_os = "linux", target_pointer_width = "64")
    )))]
    if limits.memory_mb > 0 {
        eprintln!("cảnh báo: giới hạn bộ nhớ của script chưa hỗ trợ trên hệ này, bỏ qua");
    }
    cmd.stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    #[cfg(unix)]
    let mut group = {
        use std::os::unix::process::CommandExt;
        cmd.process_group(0);
        script_group::ScriptGroup::starting()
    };
    let mut child =
        spawn_built(&mut cmd).map_err(|e| format!("không chạy được {}: {e}", exe.display()))?;
    #[cfg(unix)]
    group.started(child.id());
    #[cfg(windows)]
    let job = match memcap::apply(&child, limits.memory_mb) {
        Ok(job) => job,
        Err(e) => {
            let _ = child.kill();
            return Err(e);
        }
    };
    let out = drain(child.stdout.take().unwrap());
    let err = drain(child.stderr.take().unwrap());
    let deadline = (limits.timeout_s > 0)
        .then(|| std::time::Instant::now() + std::time::Duration::from_secs(limits.timeout_s));
    let mut timed_out = false;
    #[cfg_attr(not(target_os = "macos"), allow(unused_mut))]
    let mut over_memory = false;
    let status = loop {
        #[cfg(target_os = "macos")]
        if limits.memory_mb > 0 && group_memory(child.id()) > limits.memory_mb << 20 {
            over_memory = true;
            group.kill();
        }
        match child.try_wait().map_err(|e| e.to_string())? {
            Some(s) => break s,
            None if deadline.is_some_and(|d| std::time::Instant::now() >= d) => {
                timed_out = true;
                #[cfg(unix)]
                group.kill();
                let _ = child.kill();
                break child.wait().map_err(|e| e.to_string())?;
            }
            None => std::thread::sleep(std::time::Duration::from_millis(10)),
        }
    };
    #[cfg(unix)]
    drop(group);
    #[cfg(windows)]
    drop(job);
    let mut err = err.join().unwrap_or_default();
    if over_memory {
        err.push_str("hết bộ nhớ\n");
    }
    Ok(ScriptRun {
        code: status.code().unwrap_or(1),
        out: out.join().unwrap_or_default(),
        err,
        timed_out,
    })
}

/// Unlimited `run_script_limited`. Returns (exit code, stdout, stderr).
#[cfg(test)]
pub fn run_script(
    exe: &Path,
    cwd: &Path,
    args: &[String],
    granted: &[String],
    extra: &[(&str, &str)],
) -> Result<(i32, String, String), String> {
    let r = run_script_limited(
        exe,
        cwd,
        args,
        granted,
        extra,
        Limits {
            timeout_s: 0,
            memory_mb: 0,
        },
    )?;
    Ok((r.code, r.out, r.err))
}

/// `dg test`: runs test number `index` of a test executable (stdout discarded, as cargo does).
/// Returns (passed, stderr).
pub fn run_test(path: &Path, index: usize) -> Result<(bool, String), String> {
    let out = Command::new(path)
        .arg(index.to_string())
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .output()
        .map_err(|e| format!("không chạy được {}: {e}", path.display()))?;
    let err = String::from_utf8_lossy(&out.stderr).into_owned();
    Ok((out.status.success(), err))
}

pub fn host_tool(name: &str) -> Command {
    Command::new(name)
}

fn leave_ctrl_c_to_child() {
    #[cfg(windows)]
    {
        extern "system" fn handled(event: u32) -> i32 {
            i32::from(event <= 1)
        }
        extern "system" {
            fn SetConsoleCtrlHandler(handler: extern "system" fn(u32) -> i32, add: i32) -> i32;
        }
        // SAFETY: `handled` is a static function that touches no shared state.
        unsafe { SetConsoleCtrlHandler(handled, 1) };
    }
    #[cfg(unix)]
    {
        extern "C" fn handled(_: i32) {}
        extern "C" {
            fn signal(sig: i32, handler: usize) -> usize;
        }
        // SAFETY: an empty handler is async-signal-safe; `exec` resets it to the default in the child.
        unsafe { signal(2, handled as extern "C" fn(i32) as usize) };
    }
}

pub fn gh(args: &[&str]) -> Result<String, String> {
    let out = Command::new("gh").args(args).output().map_err(|e| {
        format!("`--submit` cần GitHub CLI (`gh`): {e}\n  = cài tại https://cli.github.com rồi chạy `gh auth login`")
    })?;
    if !out.status.success() {
        let why = String::from_utf8_lossy(&out.stderr);
        let answer = String::from_utf8_lossy(&out.stdout);
        return Err(format!("gh: {} {}", why.trim(), answer.trim()));
    }
    Ok(String::from_utf8_lossy(&out.stdout).trim().to_string())
}

/// `dg run --target js`: runs the emitted file with `node` (stdio and env inherited, like `run_exe`).
pub fn run_node(js: &Path, args: &[String]) -> Result<i32, String> {
    leave_ctrl_c_to_child();
    let status = Command::new("node")
        .arg(js)
        .args(args)
        .status()
        .map_err(|e| match e.kind() {
            std::io::ErrorKind::NotFound => "không tìm thấy `node` trong PATH; cài Node.js để chạy đích js (hoặc dùng `dg build --target js`)".to_string(),
            _ => format!("không chạy được node: {e}"),
        })?;
    Ok(status.code().unwrap_or(1))
}

/// Runs the user's program with inherited stdio and environment (it is their program, not a
/// build step, so N2's env_clear does not apply). Returns its exit code.
pub fn run_exe(path: &Path, args: &[String]) -> Result<i32, String> {
    leave_ctrl_c_to_child();
    let status = Command::new(path)
        .args(args)
        .status()
        .map_err(|e| format!("không chạy được {}: {e}", path.display()))?;
    #[cfg(unix)]
    {
        use std::os::unix::process::ExitStatusExt;
        if let Some(sig) = status.signal() {
            return Ok(128 + sig);
        }
    }
    Ok(status.code().unwrap_or(1))
}

const REGISTRY: &str = "https://registry.npmjs.org";
const MAX_PKG: u64 = 200 * 1024 * 1024;

fn get_bytes(agent: &ureq::Agent, url: &str, limit: u64) -> Result<Vec<u8>, String> {
    let mut resp = agent
        .get(url)
        .call()
        .map_err(|e| format!("tải {url} thất bại: {e}"))?;
    resp.body_mut()
        .with_config()
        .limit(limit)
        .read_to_vec()
        .map_err(|e| format!("lỗi khi tải {url}: {e}"))
}

fn old_path(exe: &Path) -> PathBuf {
    let mut s = exe.as_os_str().to_owned();
    s.push(".old");
    s.into()
}

/// Removes the `<exe>.old` left by a Windows self-update (called at start-up, errors ignored).
pub fn cleanup_old_exe() {
    if cfg!(windows) {
        if let Ok(exe) = std::env::current_exe() {
            let _ = fs::remove_file(old_path(&exe));
        }
    }
}

/// `dg self-update [--check]` against the real npm registry (https only).
pub fn self_update(check_only: bool) -> Result<(), String> {
    let exe =
        std::env::current_exe().map_err(|e| format!("không xác định được dg đang chạy: {e}"))?;
    let key = crate::release::PUBLIC_KEY_HEX;
    self_update_from(REGISTRY, true, key, &exe, DG_VERSION, check_only)
}

/// S14: version check -> download -> sha512 integrity -> Ed25519 signature -> replace `exe`.
/// Nothing is written unless every check passed. `https_only = false` is for tests only
/// (no env var or flag reaches it in release code).
fn self_update_from(
    base: &str,
    https_only: bool,
    pub_hex: &str,
    exe: &Path,
    current: &str,
    check_only: bool,
) -> Result<(), String> {
    let agent = http_agent(https_only, true, SILENT_SERVER);
    let url = format!(
        "{base}/@dungeon2k/dng-{}/latest",
        crate::release::platform()?
    );
    let meta: serde_json::Value = serde_json::from_slice(&get_bytes(&agent, &url, 1 << 20)?)
        .map_err(|e| format!("trả lời của registry không phải JSON: {e}"))?;
    let field = |v: Option<&serde_json::Value>, what: &str| {
        v.and_then(|v| v.as_str())
            .map(String::from)
            .ok_or(format!("registry thiếu `{what}`"))
    };
    let latest = field(meta.get("version"), "version")?;
    if !crate::release::is_newer(&latest, current)? {
        println!("dg {current} đã là bản mới nhất");
        return Ok(());
    }
    println!("có bản mới: {latest} (đang chạy {current})");
    if check_only {
        return Ok(());
    }
    let tarball = field(meta.pointer("/dist/tarball"), "dist.tarball")?;
    let integrity = field(meta.pointer("/dist/integrity"), "dist.integrity")?;
    eprintln!("đang tải {tarball}...");
    let tgz = get_bytes(&agent, &tarball, MAX_PKG)?;
    let bin = crate::release::open_package(&tgz, &integrity, pub_hex)?;
    crate::release::check_version(&bin, &latest)?;
    eprintln!("đã kiểm tra checksum và chữ ký số, đang thay binary...");
    replace_exe(exe, &bin).map_err(|e| format!("không thay được {}: {e}", exe.display()))?;
    println!("đã cập nhật dg lên {latest}");
    Ok(())
}

fn replace_exe(exe: &Path, bin: &[u8]) -> std::io::Result<()> {
    if cfg!(windows) {
        // A running exe can be renamed but not overwritten; `<exe>.old` is deleted on the next start.
        let old = old_path(exe);
        let _ = fs::remove_file(&old);
        fs::rename(exe, &old)?;
        if let Err(e) = fs::write(exe, bin) {
            let _ = fs::remove_file(exe);
            let _ = fs::rename(&old, exe);
            return Err(e);
        }
        return Ok(());
    }
    let mut tmp = exe.as_os_str().to_owned();
    tmp.push(format!(".new{}", std::process::id()));
    let tmp = PathBuf::from(tmp);
    fs::write(&tmp, bin)?;
    #[cfg(unix)]
    fs::set_permissions(&tmp, std::os::unix::fs::PermissionsExt::from_mode(0o755))?;
    fs::rename(&tmp, exe).inspect_err(|_| {
        let _ = fs::remove_file(&tmp);
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_tool_failure_is_tried_again_and_a_source_error_is_not() {
        let answers = |all: &[Result<&str, &str>]| {
            let mut left = all.to_vec();
            let answer =
                unless_the_tool_failed(|| left.remove(0).map(String::from).map_err(String::from));
            (answer, left.len())
        };
        let tool = Err("error: failed to rename x: FileNotFound");
        let source = Err("wrapper.h:2:1: error: unknown type name 'x'");
        assert_eq!(answers(&[tool, Ok("a"), tool]), (Ok("a".into()), 1));
        assert_eq!(answers(&[source, Ok("a")]).1, 1);
        assert!(answers(&[tool, tool, tool]).0.is_err());
    }

    #[test]
    fn another_process_reading_the_same_header_does_not_change_the_result() {
        let zig = find_zig(true).unwrap();
        let target = crate::host_target().unwrap();
        let env = CEnv::new(Path::new("."), &[]);
        let name = format!("dg_shared_{}", std::process::id());
        let extra = format!("int {name}(void);\n");
        let read = || translate_c(&zig, target, &env, None, &name, &extra).unwrap();
        let alone = read();
        assert!(alone.contains(&name), "{alone}");
        let recent = |d: &Path| {
            let age = d.metadata().and_then(|m| m.modified()).ok()?.elapsed();
            Some(age.is_ok_and(|a| a.as_secs() < 120))
        };
        let dir = fs::read_dir(cache_root().unwrap().join("cbind"))
            .unwrap()
            .filter_map(|e| Some(e.ok()?.path()))
            .filter(|d| recent(d).unwrap_or(false))
            .find(|d| fs::read_to_string(d.join("out.zig")).is_ok_and(|t| t.contains(&name)))
            .unwrap();
        fs::remove_file(dir.join("out.zig")).unwrap();
        let done = std::sync::atomic::AtomicBool::new(false);
        let beside_another = std::thread::scope(|s| {
            s.spawn(|| {
                while !done.load(Ordering::Relaxed) {
                    let _ = fs::write(dir.join("wrapper.h"), "");
                    std::thread::sleep(Duration::from_millis(1));
                }
            });
            let text = std::panic::catch_unwind(std::panic::AssertUnwindSafe(read));
            done.store(true, Ordering::Relaxed);
            text
        });
        fs::remove_dir_all(&dir).unwrap();
        assert_eq!(beside_another.unwrap(), alone);
    }

    #[test]
    fn a_missing_c_definition_is_explained() {
        let lld = "lld-link: error: undefined symbol: sum2\n>>> referenced by a.o\n\nld.lld: error: undefined symbol: counter\nld.lld: error: undefined symbol: sum2\n";
        let why = missing_c_code(lld).unwrap();
        assert!(
            why.starts_with("không tìm thấy mã của `sum2`, `counter`:"),
            "{why}"
        );
        assert!(why.contains("`sources`") && why.contains("`libs`"), "{why}");
        assert!(missing_c_code("error: undefined symbol: dg_alloc\n").is_none());
        assert!(missing_c_code("error: undefined symbol: _dg_alloc\n").is_none());
        let mach_o = missing_c_code("error: undefined symbol: _sum2\n").unwrap();
        assert!(mach_o.contains("`sum2`"), "{mach_o}");
        assert!(missing_c_code("error: something else\n").is_none());
    }

    #[test]
    fn the_cache_is_never_a_folder_that_came_with_the_source() {
        let root = std::env::temp_dir().join(format!("dg-homes-{}", std::process::id()));
        let temp = root.join("temp");
        fs::create_dir_all(&root).unwrap();
        let blocked = root.join("file");
        fs::write(&blocked, "").unwrap();
        assert_eq!(
            home_or_temp(Some(root.clone()), &temp).unwrap(),
            root.join(".dg")
        );
        for home in [None, Some(blocked.clone())] {
            let dir = home_or_temp(home, &temp).unwrap();
            assert_eq!(dir.parent(), Some(temp.as_path()));
            assert!(dir.is_dir());
        }
        let err = home_or_temp(None, &blocked).unwrap_err();
        assert!(err.contains("HOME") || err.contains("USERPROFILE"), "{err}");
        fs::remove_dir_all(&root).unwrap();
    }

    #[cfg(unix)]
    #[test]
    fn a_temp_cache_someone_else_could_have_filled_is_refused() {
        use std::os::unix::fs::{symlink, PermissionsExt};
        let root = std::env::temp_dir().join(format!("dg-shared-{}", std::process::id()));
        fs::create_dir_all(&root).unwrap();
        let dir = private_dir(&root).unwrap();
        assert_eq!(private_dir(&root).unwrap(), dir);
        fs::set_permissions(&dir, fs::Permissions::from_mode(0o777)).unwrap();
        assert!(private_dir(&root).is_err());
        fs::remove_dir(&dir).unwrap();
        let other = root.join("other");
        fs::create_dir(&other).unwrap();
        symlink(&other, &dir).unwrap();
        assert!(private_dir(&root).is_err());
        fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn solvers_running_at_once_fit_in_the_free_memory() {
        let share = |free, cpus| {
            let s = share_of(free, cpus);
            (s.at_once, s.memory_mb)
        };
        assert_eq!(share(Some(8 << 10), 64), (3, 2048));
        assert_eq!(share(Some(1 << 20), 64), (64, 2048));
        assert_eq!(share(Some(1 << 20), 4), (4, 2048));
        assert_eq!(share(Some(2000), 64), (1, 1500));
        assert_eq!(share(Some(0), 64), (1, 256));
        assert_eq!(share(None, 64), (1, 2048));
        for free in (400..200_000).step_by(37) {
            for cpus in [1, 2, 12, 256] {
                let s = share_of(Some(free), cpus);
                assert!((1..=cpus).contains(&s.at_once));
                assert!(s.at_once as u64 * s.memory_mb <= free);
            }
        }
    }

    #[cfg(any(windows, target_os = "macos", target_os = "linux"))]
    #[test]
    fn free_memory_of_this_machine_is_known() {
        let mb = free_memory_mb().unwrap();
        assert!((64..1 << 30).contains(&mb), "{mb}");
    }

    #[test]
    fn a_container_limit_counts_before_the_memory_of_the_host() {
        let host = "MemTotal: 65536000 kB\nMemFree: 1024 kB\nMemAvailable:   20480000 kB\n";
        assert_eq!(free_in_meminfo(host), Some(20000));
        assert_eq!(free_in_meminfo("MemTotal: 1 kB\n"), None);

        let root = std::env::temp_dir().join(format!("dg-cgroup-{}", std::process::id()));
        let inner = root.join("a/b");
        fs::create_dir_all(&inner).unwrap();
        let set = |dir: &Path, name: &str, text: String| fs::write(dir.join(name), text).unwrap();
        set(&inner, "memory.max", "max\n".into());
        set(&inner, "memory.current", "5\n".into());
        assert_eq!(free_in_cgroups(&root, "0::/a/b\n"), None);
        set(
            &root.join("a"),
            "memory.max",
            format!("{}\n", 4096_u64 << 20),
        );
        set(
            &root.join("a"),
            "memory.current",
            format!("{}\n", 3000_u64 << 20),
        );
        assert_eq!(free_in_cgroups(&root, "0::/a/b\n"), Some(1096));
        let stat = format!("anon 7\ninactive_file {}\n", 1000_u64 << 20);
        set(&root.join("a"), "memory.stat", stat);
        assert_eq!(free_in_cgroups(&root, "1:cpu:/\n0::/a/b\n"), Some(2096));
        assert_eq!(free_in_cgroups(&root, "1:memory:/a\n"), None);
        fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn a_solver_over_its_memory_is_stopped_and_says_so() {
        let solver = match ensure_solver() {
            Err(e) if e.contains("chưa có bộ giải cho máy") => return,
            solver => solver.unwrap(),
        };
        let script = |bits: u32| {
            format!(
                "(set-logic QF_BV)(declare-const a (_ BitVec {bits}))(declare-const b (_ BitVec {bits}))\
                 (assert (= (bvmul a b) (bvadd (bvmul a a) (_ bv7 {bits}))))(assert (not (= a b)))(check-sat)"
            )
        };
        let least = LEAST_SOLVER_MEMORY_MB;
        assert_eq!(solve(&solver, &script(8), 60_000, least).unwrap(), "sat");
        for bits in [512, 1024, 2048] {
            let answer = solve(&solver, &script(bits), 60_000, least).unwrap();
            assert_eq!(answer, dg_verify::OUT_OF_MEMORY, "{bits}");
        }
    }

    #[cfg(unix)]
    #[test]
    fn a_rebuilt_exe_is_a_new_file_and_the_old_one_keeps_its_bytes() {
        let dir = std::env::temp_dir().join(format!("dg-copy-exe-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        let (src, dst) = (dir.join("src"), dir.join("dst"));
        let copy = |text: &str| {
            fs::write(&src, text).unwrap();
            copy_exe(&src, &dst).unwrap();
        };
        let write = |text: &str| write_exe(text.as_bytes(), &dst).unwrap();
        for put in [&copy as &dyn Fn(&str), &write] {
            put("one");
            let mut running = fs::File::open(&dst).unwrap();
            put("two");
            let mut old = String::new();
            running.read_to_string(&mut old).unwrap();
            assert_eq!(old, "one");
            assert_eq!(fs::read_to_string(&dst).unwrap(), "two");
        }
        assert!(fs::read_dir(&dir).unwrap().count() <= 2);
        fs::remove_file(&dst).unwrap();
        write("three");
        let mode = std::os::unix::fs::PermissionsExt::mode(&dst.metadata().unwrap().permissions());
        assert_eq!(mode & 0o700, 0o700);
        fs::remove_dir_all(&dir).unwrap();
    }

    fn tgz(entries: &[(&str, tar::EntryType)]) -> Vec<u8> {
        let gz = flate2::write::GzEncoder::new(vec![], Default::default());
        let mut b = tar::Builder::new(gz);
        for (name, kind) in entries {
            let mut h = tar::Header::new_gnu();
            // raw name bytes: `set_path` itself refuses `..`
            h.as_old_mut().name[..name.len()].copy_from_slice(name.as_bytes());
            h.set_entry_type(*kind);
            h.set_mode(0o644);
            let data: &[u8] = if kind.is_file() { b"hi" } else { b"" };
            if kind.is_symlink() {
                h.set_link_name("../../outside").unwrap();
            }
            h.set_size(data.len() as u64);
            h.set_cksum();
            b.append(&h, data).unwrap();
        }
        b.into_inner().unwrap().finish().unwrap()
    }

    fn zip_with(names: &[&str]) -> Vec<u8> {
        let mut z = zip::ZipWriter::new(std::io::Cursor::new(vec![]));
        let opts = zip::write::SimpleFileOptions::default()
            .compression_method(zip::CompressionMethod::Stored);
        for n in names {
            z.start_file(*n, opts).unwrap();
            z.write_all(b"hi").unwrap();
        }
        z.finish().unwrap().into_inner()
    }

    #[test]
    fn damaged_objects_are_not_reused() {
        let path = std::env::temp_dir().join(format!("dg-damaged-{}.o", uniq()));
        let bytes = [7; 64];
        assert_eq!(
            cache_clif_object(&bytes).map(|p| is_whole_object(&p)),
            Ok(true)
        );
        for (content, whole) in [
            (&[][..], false),
            (&[0; 64], false),
            (&[1; 8], false),
            (&bytes, true),
        ] {
            fs::write(&path, content).unwrap();
            assert_eq!(is_whole_object(&path), whole, "{content:?}");
        }
        let _ = fs::remove_file(&path);
        let cached = cache_clif_object(&bytes).unwrap();
        fs::write(&cached, []).unwrap();
        assert_eq!(cache_clif_object(&bytes).unwrap(), cached);
        assert_eq!(fs::read(&cached).unwrap(), bytes);
    }

    #[test]
    fn zig_exe_is_checked_against_the_pinned_hash() {
        let dir = std::env::temp_dir().join(format!("dg-zighash-{}", uniq()));
        fs::create_dir_all(&dir).unwrap();
        let exe = zig_exe(&dir);
        let stamp = dir.join(ZIG_CHECKED);
        fs::write(&exe, b"fake zig v1").unwrap();
        let want = file_sha256(&exe).unwrap();

        check_zig_exe(&want, &dir).unwrap();
        assert!(stamp.is_file());
        check_zig_exe(&want, &dir).unwrap();

        fs::write(&stamp, "partial").unwrap();
        check_zig_exe(&want, &dir).unwrap();
        assert_ne!(fs::read_to_string(&stamp).unwrap(), "partial");

        fs::write(&exe, b"fake zig v1 + payload").unwrap();
        let err = check_zig_exe(&want, &dir).unwrap_err();
        assert!(
            err.contains("đã bị thay đổi") && err.contains("dg toolchain install"),
            "{err}"
        );
        assert!(check_zig_exe(&want, &dir).is_err());

        fs::write(&exe, b"fake zig v1").unwrap();
        check_zig_exe(&want, &dir).unwrap();
        assert!(check_zig_exe(&"0".repeat(64), &dir).is_err());
        let _ = fs::remove_dir_all(&dir);
    }

    fn answer_in_turn(answers: &'static [&'static str]) -> (String, std::thread::JoinHandle<()>) {
        let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}/x", l.local_addr().unwrap());
        let server = std::thread::spawn(move || {
            for answer in answers {
                let (mut s, _) = l.accept().unwrap();
                let _ = s.read(&mut [0u8; 4096]).unwrap();
                s.write_all(answer.as_bytes()).unwrap();
            }
        });
        (url, server)
    }

    #[test]
    fn a_download_survives_a_network_that_blinks() {
        let dest = std::env::temp_dir().join(format!("dg-blink-{}", std::process::id()));
        let (url, server) = answer_in_turn(&[
            "HTTP/1.1 503 Busy\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
            "HTTP/1.1 200 OK\r\nContent-Length: 9\r\nConnection: close\r\n\r\nhalf",
            "HTTP/1.1 200 OK\r\nContent-Length: 5\r\nConnection: close\r\n\r\nwhole",
        ]);
        let hash = download(&url, &dest, None, false, None).unwrap();
        server.join().unwrap();
        assert_eq!(fs::read(&dest).unwrap(), b"whole");
        assert_eq!(hash, hex(&Sha256::digest(b"whole")));

        let (url, server) =
            answer_in_turn(&["HTTP/1.1 404 No\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"]);
        let err = download(&url, &dest, None, false, None).unwrap_err();
        server.join().unwrap();
        assert!(err.contains("404"), "{err}");
        let _ = fs::remove_file(&dest);
    }

    struct Mirror {
        file: Mutex<Vec<u8>>,
        tag: Mutex<Option<&'static str>>,
        asked: Mutex<Vec<String>>,
        cut_first: AtomicUsize,
        ranges: bool,
    }

    impl Mirror {
        fn new(bytes: usize, tag: Option<&'static str>, cut_first: usize, ranges: bool) -> Mirror {
            Mirror {
                file: Mutex::new((0..bytes).map(|i| (i * 31 % 251) as u8).collect()),
                tag: Mutex::new(tag),
                asked: Mutex::new(vec![]),
                cut_first: AtomicUsize::new(cut_first),
                ranges,
            }
        }

        fn serve(self) -> (String, std::sync::Arc<Mirror>) {
            let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
            let url = format!("http://{}/x", l.local_addr().unwrap());
            let mirror = std::sync::Arc::new(self);
            let served = mirror.clone();
            std::thread::spawn(move || {
                for client in l.incoming() {
                    let (mirror, client) = (served.clone(), client.unwrap());
                    std::thread::spawn(move || mirror.answer(client));
                }
            });
            (url, mirror)
        }

        fn answer(&self, mut client: std::net::TcpStream) {
            let mut ask = vec![0u8; 4096];
            let n = client.read(&mut ask).unwrap();
            let ask = String::from_utf8_lossy(&ask[..n]).to_lowercase();
            let of = |name: &str| {
                ask.lines()
                    .find_map(|l| l.strip_prefix(name))
                    .map(str::trim)
            };
            let (file, tag) = (self.file.lock().unwrap().clone(), *self.tag.lock().unwrap());
            let same = of("if-range:").is_none_or(|t| Some(t) == tag);
            let range = of("range: bytes=").filter(|_| self.ranges && same);
            self.asked
                .lock()
                .unwrap()
                .push(range.unwrap_or("all").into());
            let etag = tag.map_or(String::new(), |t| format!("ETag: {t}\r\n"));
            let (head, body) = match range.and_then(|r| r.split_once('-')) {
                Some((from, to)) => {
                    let from: usize = from.parse().unwrap();
                    let to = to.parse::<usize>().unwrap().min(file.len() - 1);
                    let head = format!(
                        "206 Partial Content\r\nContent-Range: bytes {from}-{to}/{}",
                        file.len()
                    );
                    (head, &file[from..=to])
                }
                None => ("200 OK".into(), &file[..]),
            };
            let head = format!(
                "HTTP/1.1 {head}\r\n{etag}Content-Length: {}\r\nConnection: close\r\n\r\n",
                body.len()
            );
            let _ = client.write_all(head.as_bytes());
            let cut = self
                .cut_first
                .try_update(Ordering::SeqCst, Ordering::SeqCst, |n| n.checked_sub(1))
                .is_ok();
            let _ = client.write_all(if cut { &body[..body.len() / 2] } else { body });
        }

        fn requests(&self) -> usize {
            std::mem::take(&mut *self.asked.lock().unwrap()).len()
        }
    }

    fn download_folder(name: &str) -> PathBuf {
        let root = std::env::temp_dir().join(format!("dg-parts-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(&root).unwrap();
        root
    }

    #[test]
    fn a_large_file_comes_in_parts_that_survive_cut_connections() {
        let root = download_folder("cut");
        let size = PART as usize * 5 + 77;
        let (url, mirror) = Mirror::new(size, Some("\"a\""), 3, true).serve();
        let file = mirror.file.lock().unwrap().clone();
        let dest = root.join("file");
        let hash = download(&url, &dest, None, false, None).unwrap();
        assert!(fs::read(&dest).unwrap() == file && hash == hex(&Sha256::digest(&file)));
        assert!(mirror.requests() >= 9);
        assert_eq!(fs::read_dir(&root).unwrap().count(), 1);

        let keep = root.join("keep");
        download(&url, &dest, None, false, Some(&keep)).unwrap();
        assert_eq!(mirror.requests(), 6);
        fs::remove_file(keep.join("3")).unwrap();
        fs::write(keep.join("1"), "short").unwrap();
        fs::remove_file(&dest).unwrap();
        assert_eq!(
            download(&url, &dest, None, false, Some(&keep)).unwrap(),
            hash
        );
        assert_eq!(mirror.requests(), 3);
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn two_versions_of_a_file_are_never_mixed() {
        let root = download_folder("mixed");
        let dest = root.join("file");
        let size = PART as usize * 2;
        let (url, mirror) = Mirror::new(size, None, 0, true).serve();
        download(&url, &dest, None, false, None).unwrap();
        assert_eq!(*mirror.asked.lock().unwrap(), ["0-2097151", "all"]);

        let (url, mirror) = Mirror::new(size, Some("\"a\""), 0, true).serve();
        let source = Source {
            agent: http_agent(false, true, SILENT_SERVER),
            url: &url,
        };
        let first = source.range(0, PART - 1, None).unwrap();
        *mirror.tag.lock().unwrap() = Some("\"b\"");
        let parts = Parts {
            source: &source,
            dir: &root,
            total: size as u64,
            tag: Some("\"a\"".into()),
            progress: Progress::new(None),
        };
        let e = parts.fetch_all(first).unwrap_err();
        assert!(e.passing && e.why.contains("đổi file"), "{}", e.why);
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn a_server_without_ranges_still_works() {
        let root = download_folder("plain");
        let (url, mirror) = Mirror::new(PART as usize * 3, Some("\"a\""), 0, false).serve();
        let keep = root.join("keep");
        let dest = root.join("file");
        download(&url, &dest, None, false, Some(&keep)).unwrap();
        assert!(fs::read(&dest).unwrap() == *mirror.file.lock().unwrap());
        assert_eq!(mirror.requests(), 1);
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn a_folder_waits_until_other_programs_close_its_files() {
        let root = std::env::temp_dir().join(format!("dg-held-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        let made = root.join("made");
        fs::create_dir_all(made.join("lib")).unwrap();
        fs::write(made.join("lib/scanned"), "x").unwrap();
        let held = fs::File::open(made.join("lib/scanned")).unwrap();
        assert_eq!(
            fs::rename(&made, root.join("probe")).is_err(),
            cfg!(windows)
        );
        if !cfg!(windows) {
            fs::rename(root.join("probe"), &made).unwrap();
        }
        let scanner = std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(1500));
            drop(held);
        });
        rename_when_free(&made, &root.join("kit")).unwrap();
        scanner.join().unwrap();
        assert!(root.join("kit/lib/scanned").is_file() && !made.exists());

        fs::create_dir_all(&made).unwrap();
        fs::write(made.join("new"), "").unwrap();
        let started = std::time::Instant::now();
        assert!(rename_when_free(&made, &root.join("kit")).is_err());
        assert!(started.elapsed() < Duration::from_secs(1));
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn builders_that_finish_together_share_one_copy() {
        let root = std::env::temp_dir().join(format!("dg-place-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        let dir = root.join("kit");
        let made = |n: usize| {
            let made = root.join(format!("tmp{n}"));
            fs::create_dir_all(&made).unwrap();
            fs::write(made.join("done"), "").unwrap();
            made
        };
        let complete = || dir.join("done").exists();

        let first_look = std::cell::Cell::new(true);
        let other_wins_after_the_first_look = || {
            if first_look.replace(false) {
                fs::rename(made(0), &dir).unwrap();
                return false;
            }
            complete()
        };
        put_in_place(&made(1), &dir, &other_wins_after_the_first_look).unwrap();
        assert!(complete());

        fs::remove_file(dir.join("done")).unwrap();
        fs::write(dir.join("half"), "").unwrap();
        put_in_place(&made(2), &dir, &complete).unwrap();
        assert!(complete() && !dir.join("half").exists());
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn extract_refuses_escapes() {
        use tar::EntryType::{Regular, Symlink};
        let dir = std::env::temp_dir().join(format!("dg-extract-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let run = |name: &str, bytes: Vec<u8>| {
            let a = dir.join(name);
            fs::write(&a, bytes).unwrap();
            let out = dir.join(format!("{name}.out"));
            extract(&a, &format!("https://x/{name}"), &out, 3).map(|_| out)
        };
        let ok = run("ok.tar.gz", tgz(&[("top/src/a.c", Regular)])).unwrap();
        assert_eq!(fs::read(ok.join("top/src/a.c")).unwrap(), b"hi");
        assert!(run("dd.tgz", tgz(&[("top/../../evil.c", Regular)])).is_err());
        assert!(run("abs.tgz", tgz(&[("/evil.c", Regular)])).is_err());
        assert!(run("ln.tgz", tgz(&[("top/l", Symlink)])).is_err());
        let ok = run("ok.zip", zip_with(&["top/a.h"])).unwrap();
        assert_eq!(fs::read(ok.join("top/a.h")).unwrap(), b"hi");
        assert!(run("dd.zip", zip_with(&["top/../../evil.c"])).is_err());
        assert!(run("abs.zip", zip_with(&["/evil.c"])).is_err());
        assert!(run("big.tgz", tgz(&[("top/a", Regular), ("top/b", Regular)])).is_err());
        assert!(run("big.zip", zip_with(&["top/a", "top/b"])).is_err());
        assert!(!dir.parent().unwrap().join("evil.c").exists());
        let _ = fs::remove_dir_all(&dir);
    }

    /// One-shot-per-connection HTTP server on loopback serving `body`; returns its URL and a stop flag.
    fn serve(body: Vec<u8>, hits: std::sync::Arc<std::sync::atomic::AtomicUsize>) -> String {
        use std::io::Read as _;
        let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}/lib.tar.gz", l.local_addr().unwrap());
        std::thread::spawn(move || {
            for c in l.incoming() {
                let Ok(mut c) = c else { return };
                let mut req = [0u8; 2048];
                let _ = c.read(&mut req);
                hits.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                let _ = write!(
                    c,
                    "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                    body.len()
                );
                let _ = c.write_all(&body);
            }
        });
        url
    }

    /// S10 on the real download path (plain http on loopback: the production callers pass `https_only = true`):
    /// a wrong hash stops before extraction and caches nothing; the right hash extracts once and is then served from
    /// the cache without touching the network.
    #[test]
    fn fetch_archive_checks_the_hash_before_extracting() {
        use std::sync::atomic::{AtomicUsize, Ordering};
        use std::sync::Arc;
        use tar::EntryType::Regular;
        let archive = tgz(&[("top/lib.c", Regular)]);
        let real = hex(&Sha256::digest(&archive));
        let hits = Arc::new(AtomicUsize::new(0));
        let url = serve(archive, hits.clone());
        let root = std::env::temp_dir().join(format!("dg-fetch-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(&root).unwrap();

        let wrong = "0".repeat(63) + "1";
        let e = fetch_archive(&root, &url, Some(&wrong), false, None).unwrap_err();
        assert!(
            e.contains("không khớp") && e.contains(&wrong) && e.contains(&real),
            "{e}"
        );
        assert_eq!(hits.load(Ordering::SeqCst), 1);
        let left: Vec<_> = fs::read_dir(&root).unwrap().flatten().collect();
        assert!(left.is_empty(), "a rejected download left {left:?}");

        // no expected hash yet (first use): the hash is reported, the tree lands under it
        let (dir, sha) = fetch_archive(&root, &url, None, false, None).unwrap();
        assert_eq!(sha, real);
        assert_eq!(fs::read(dir.join("lib.c")).unwrap(), b"hi");

        // with the hash known the sealed tree is used and the server is not asked again
        let before = hits.load(Ordering::SeqCst);
        let (again, _) = fetch_archive(&root, &url, Some(&real), false, None).unwrap();
        assert_eq!(again, dir);
        assert_eq!(hits.load(Ordering::SeqCst), before);

        // https_only (what the product uses) refuses the plain-http URL
        let other = std::env::temp_dir().join(format!("dg-fetch2-{}", std::process::id()));
        let _ = fs::remove_dir_all(&other);
        fs::create_dir_all(&other).unwrap();
        assert!(fetch_archive(&other, &url, Some(&real), true, None).is_err());
        let _ = fs::remove_dir_all(&root);
        let _ = fs::remove_dir_all(&other);
    }

    /// xorshift64: a fixed seed keeps a failure reproducible
    fn mutate(seed: &mut u64, src: &[u8]) -> Vec<u8> {
        let mut next = || {
            *seed ^= *seed << 13;
            *seed ^= *seed >> 7;
            *seed ^= *seed << 17;
            *seed
        };
        let mut b = src.to_vec();
        for _ in 0..1 + next() % 4 {
            let i = (next() % b.len().max(1) as u64) as usize;
            match next() % 4 {
                0 if i < b.len() => b[i] ^= 1 << (next() % 8),
                1 if i < b.len() => b[i] = next() as u8,
                2 => b.truncate(i),
                _ => b.insert(i.min(b.len()), next() as u8),
            }
        }
        b
    }

    /// R-11: the archive extractors take bytes from the network. Mutated tar.gz / zip archives must never panic
    /// and never write outside the target directory (the only entries beside it are the archive itself).
    #[test]
    fn extract_survives_mutated_archives() {
        use std::io::Read as _;
        use tar::EntryType::Regular;
        let base = std::env::temp_dir().join(format!("dg-fuzz-{}", std::process::id()));
        let _ = fs::remove_dir_all(&base);
        fs::create_dir_all(&base).unwrap();
        let mut raw_tar = vec![];
        flate2::read::GzDecoder::new(&tgz(&[("top/a.c", Regular), ("top/sub/b.h", Regular)])[..])
            .read_to_end(&mut raw_tar)
            .unwrap();
        let zip = zip_with(&["top/a.h", "top/dir/b.c"]);
        let mut seed = 0x9E37_79B9_7F4A_7C15u64;
        for i in 0..1500 {
            let (bytes, url) = if i % 2 == 0 {
                let mut gz = flate2::write::GzEncoder::new(vec![], Default::default());
                gz.write_all(&mutate(&mut seed, &raw_tar)).unwrap();
                (gz.finish().unwrap(), "https://x/a.tar.gz")
            } else {
                (mutate(&mut seed, &zip), "https://x/a.zip")
            };
            let work = base.join(i.to_string());
            fs::create_dir_all(&work).unwrap();
            fs::write(work.join("a"), &bytes).unwrap();
            let _ = extract(&work.join("a"), url, &work.join("out"), MAX_UNPACKED);
            let mut names: Vec<_> = fs::read_dir(&work)
                .unwrap()
                .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
                .collect();
            names.sort();
            assert!(
                names == ["a"] || names == ["a", "out"],
                "iteration {i}: {names:?}"
            );
            let _ = crate::release::extract_member(&bytes, "x");
        }
        assert_eq!(fs::read_dir(&base).unwrap().count(), 1500);
        let _ = fs::remove_dir_all(&base);
    }

    fn u16le(b: &[u8], at: usize) -> u16 {
        u16::from_le_bytes([b[at], b[at + 1]])
    }
    fn u32le(b: &[u8], at: usize) -> u32 {
        u32::from_le_bytes(b[at..at + 4].try_into().unwrap())
    }

    /// S16: the linked executables carry the hardening bits. Needs the pinned zig (skipped if absent).
    #[test]
    fn libraries_of_a_windows_link_are_found_on_every_host() {
        let on_linux = "lld-link -OUT:t.exe t.o /home/me/.cache/o/1/crt2.obj -DEBUG /home/me/.cache/o/2/libmingw32.lib";
        assert_eq!(
            files_to_link(on_linux),
            [
                "t.o",
                "/home/me/.cache/o/1/crt2.obj",
                "/home/me/.cache/o/2/libmingw32.lib"
            ]
        );
        let on_windows =
            r#"lld-link -OUT:t.exe t.o "C:\zig\o\1\crt2.obj" -PDB:t.pdb C:\zig\o\2\zigc.lib"#;
        assert_eq!(
            files_to_link(on_windows),
            ["t.o", r"C:\zig\o\1\crt2.obj", r"C:\zig\o\2\zigc.lib"]
        );
    }

    #[test]
    fn hardening_in_headers() {
        if find_zig(false).is_err() {
            eprintln!("bỏ qua: chưa cài zig");
            return;
        }
        let dir = std::env::temp_dir().join(format!("dg-harden-{}", std::process::id()));
        let env = CEnv::new(&dir, &[]);
        let src = "#include <string.h>\nint main(int c, char **v) { char b[8]; strcpy(b, c > 5 ? v[0] : \"x\"); return b[0] == 0; }\n";
        for (name, release) in [
            ("linux-x64", false),
            ("linux-arm64", true),
            ("windows-x64", false),
            ("windows-x64", true),
        ] {
            let t = crate::TARGETS.iter().find(|t| t.name == name).unwrap();
            let out = dir.join(format!("{name}-{release}"));
            compile_c(src, &out, t, release, &env, &[]).unwrap();
            let b = fs::read(&out).unwrap();
            if t.os == "linux" {
                assert_eq!(&b[..4], b"\x7fELF");
                assert_eq!(u16le(&b, 16), 3, "{name}: ET_DYN");
                let phoff = u32le(&b, 32) as usize;
                let (phsz, phnum) = (u16le(&b, 54) as usize, u16le(&b, 56) as usize);
                let ph: Vec<(u32, u32)> = (0..phnum)
                    .map(|i| (u32le(&b, phoff + i * phsz), u32le(&b, phoff + i * phsz + 4)))
                    .collect();
                assert!(ph.iter().any(|p| p.0 == 0x6474e552), "{name}: PT_GNU_RELRO");
                let stack = ph.iter().find(|p| p.0 == 0x6474e551).expect("PT_GNU_STACK");
                assert_eq!(stack.1 & 1, 0, "{name}: stack không được có X");
                assert!(
                    !ph.iter().any(|p| p.0 == 3),
                    "{name}: static-pie, không có PT_INTERP"
                );
            } else {
                let pe = u32le(&b, 0x3c) as usize;
                assert_eq!(&b[pe..pe + 4], b"PE\0\0");
                let dllch = u16le(&b, pe + 24 + 70);
                assert_eq!(
                    dllch & 0x160,
                    0x160,
                    "{name}: HIGH_ENTROPY_VA|DYNAMIC_BASE|NX_COMPAT"
                );
            }
        }
        let _ = fs::remove_dir_all(&dir);
    }

    /// glibc targets: dynamic PIE (PT_INTERP) with the same S16 hardening as musl; pinned glibc 2.31.
    #[test]
    fn gnu_targets_hardened_and_dynamic() {
        if find_zig(false).is_err() {
            eprintln!("bỏ qua: chưa cài zig");
            return;
        }
        let dir = std::env::temp_dir().join(format!("dg-gnu-{}", std::process::id()));
        let env = CEnv::new(&dir, &[]);
        let src = "#include <string.h>\nint main(int c, char **v) { char b[8]; strcpy(b, c > 5 ? v[0] : \"x\"); return b[0] == 0; }\n";
        for name in ["linux-x64-gnu", "linux-arm64-gnu"] {
            let t = crate::TARGETS.iter().find(|t| t.name == name).unwrap();
            assert!(t.triple.ends_with("-linux-gnu.2.31"), "{name}");
            let out = dir.join(name);
            compile_c(src, &out, t, false, &env, &[]).unwrap();
            let b = fs::read(&out).unwrap();
            assert_eq!(&b[..4], b"\x7fELF");
            assert_eq!(u16le(&b, 16), 3, "{name}: ET_DYN");
            let phoff = u32le(&b, 32) as usize;
            let (phsz, phnum) = (u16le(&b, 54) as usize, u16le(&b, 56) as usize);
            let ph: Vec<(u32, u32)> = (0..phnum)
                .map(|i| (u32le(&b, phoff + i * phsz), u32le(&b, phoff + i * phsz + 4)))
                .collect();
            assert!(ph.iter().any(|p| p.0 == 0x6474e552), "{name}: PT_GNU_RELRO");
            let stack = ph.iter().find(|p| p.0 == 0x6474e551).expect("PT_GNU_STACK");
            assert_eq!(stack.1 & 1, 0, "{name}: stack không được có X");
            assert!(ph.iter().any(|p| p.0 == 3), "{name}: dynamic, có PT_INTERP");
            assert!(
                b.windows(8).any(|w| w == b"libc.so."),
                "{name}: cần libc.so.6"
            );
        }
        let _ = fs::remove_dir_all(&dir);
    }
}

#[cfg(all(test, target_arch = "x86_64", any(windows, target_os = "linux")))]
mod selfupdate_tests {
    use super::*;
    use crate::release::bin_name;
    use crate::release::tests::{integrity, sign_bytes, tgz, TEST_SEED};
    use std::io::{BufRead, BufReader};
    use std::net::TcpListener;

    /// Plain-http fake registry: `.../latest` -> metadata JSON, anything else -> the tarball.
    fn serve(version: &str, integrity: &str, tgz: Vec<u8>) -> String {
        let l = TcpListener::bind("127.0.0.1:0").unwrap();
        let base = format!("http://{}", l.local_addr().unwrap());
        let meta = format!(
            r#"{{"version":"{version}","dist":{{"tarball":"{base}/pkg.tgz","integrity":"{integrity}"}}}}"#
        );
        std::thread::spawn(move || {
            for mut s in l.incoming().flatten() {
                let mut line = String::new();
                let mut r = BufReader::new(s.try_clone().unwrap());
                r.read_line(&mut line).unwrap();
                while r.read_line(&mut String::new()).is_ok_and(|n| n > 2) {}
                let body = if line.contains("/latest") {
                    meta.as_bytes().to_vec()
                } else {
                    tgz.clone()
                };
                let _ = write!(
                    s,
                    "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                    body.len()
                );
                let _ = s.write_all(&body);
            }
        });
        base
    }

    fn binary(version: &str) -> Vec<u8> {
        format!("\u{7f}ELF {} rest", crate::release::version_mark(version)).into_bytes()
    }

    fn pkg(bin: &[u8], seed: &[u8]) -> Vec<u8> {
        tgz(&[
            (bin_name(), bin),
            (&format!("{}.sig", bin_name()), &sign_bytes(seed, bin)),
        ])
    }

    fn run(
        name: &str,
        ver: &str,
        tgz: Vec<u8>,
        integ: Option<String>,
        check: bool,
    ) -> (Result<(), String>, Vec<u8>) {
        let d = std::env::temp_dir().join(format!("dg-su-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&d);
        fs::create_dir_all(&d).unwrap();
        let exe = d.join(bin_name());
        fs::write(&exe, b"OLD").unwrap();
        let integ = integ.unwrap_or_else(|| integrity(&tgz));
        let base = serve(ver, &integ, tgz);
        let key = crate::release::tests::pub_hex(TEST_SEED);
        let r = self_update_from(&base, false, &key, &exe, "0.1.0", check);
        let now = fs::read(&exe).unwrap();
        let _ = fs::remove_dir_all(&d);
        (r, now)
    }

    #[test]
    fn newer_signed_replaces() {
        let new = binary("0.2.0");
        let (r, now) = run("ok", "0.2.0", pkg(&new, TEST_SEED), None, false);
        r.unwrap();
        assert_eq!(now, new);
    }

    #[test]
    fn an_older_signed_binary_offered_as_new_is_refused() {
        for old in [
            binary("0.0.9"),
            binary("0.2.0-rc.1"),
            binary("10.2.0"),
            b"BEFORE MARKS".to_vec(),
        ] {
            let (r, now) = run("old", "0.2.0", pkg(&old, TEST_SEED), None, false);
            assert!(r.unwrap_err().contains("không phải bản 0.2.0"));
            assert_eq!(now, b"OLD");
        }
    }

    #[test]
    fn check_only_does_not_replace() {
        let (r, now) = run("chk", "0.2.0", pkg(b"NEW", TEST_SEED), None, true);
        r.unwrap();
        assert_eq!(now, b"OLD");
    }

    #[test]
    fn bad_signature_refused() {
        let (r, now) = run("sig", "0.2.0", pkg(b"NEW", &[7; 32]), None, false);
        assert!(r.unwrap_err().contains("chữ ký"));
        assert_eq!(now, b"OLD");
    }

    #[test]
    fn bad_integrity_refused() {
        let other = integrity(b"something else");
        let (r, now) = run("int", "0.2.0", pkg(b"NEW", TEST_SEED), Some(other), false);
        assert!(r.unwrap_err().contains("SHA-512"));
        assert_eq!(now, b"OLD");
    }

    #[test]
    fn same_version_is_up_to_date() {
        let (r, now) = run("same", "0.1.0", pkg(b"NEW", TEST_SEED), None, false);
        r.unwrap();
        assert_eq!(now, b"OLD");
    }

    #[test]
    fn a_server_that_goes_silent_is_an_error_not_a_hang() {
        for sent in ["", "HTTP/1.1 200 OK\r\nContent-Length: 100\r\n\r\nhalf"] {
            let l = TcpListener::bind("127.0.0.1:0").unwrap();
            let url = format!("http://{}/x", l.local_addr().unwrap());
            let (done, finished) = std::sync::mpsc::channel::<()>();
            let server = std::thread::spawn(move || {
                let (mut s, _) = l.accept().unwrap();
                s.write_all(sent.as_bytes()).unwrap();
                let _ = finished.recv();
            });
            let agent = http_agent(false, true, Duration::from_millis(300));
            let err = get_bytes(&agent, &url, 1000).unwrap_err();
            assert!(err.contains("timeout"), "{err}");
            drop(done);
            server.join().unwrap();
        }
    }

    #[test]
    fn real_registry_is_https_only() {
        assert!(REGISTRY.starts_with("https://"));
        let agent = http_agent(true, true, SILENT_SERVER);
        // refused before any connection is attempted
        let err = get_bytes(&agent, "http://127.0.0.1:1/x", 10).unwrap_err();
        assert!(err.to_lowercase().contains("http"), "{err}");
    }
}
