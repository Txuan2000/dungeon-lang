use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

const OLD_HASH: &str = "1111111111111111111111111111111111111111111111111111111111111111";
const HAS_A_SOLVER: bool = cfg!(any(
    all(windows, target_arch = "x86_64"),
    all(target_os = "linux", target_arch = "x86_64"),
    all(target_os = "linux", target_arch = "aarch64"),
    all(target_os = "macos", target_arch = "aarch64"),
));

struct Home {
    dir: PathBuf,
}

impl Home {
    fn new(name: &str) -> Home {
        let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join(format!("toolchain_cmds_{name}"));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(dir.join("home")).unwrap();
        fs::create_dir_all(dir.join("empty-path")).unwrap();
        Home { dir }
    }

    fn home(&self) -> PathBuf {
        self.dir.join("home")
    }

    fn toolchain(&self) -> PathBuf {
        self.home().join(".dg").join("toolchain")
    }

    fn dg_in(&self, cwd: &Path, args: &[&str]) -> Output {
        Command::new(env!("CARGO_BIN_EXE_dg"))
            .args(args)
            .current_dir(cwd)
            .env("USERPROFILE", self.home())
            .env("HOME", self.home())
            .env("PATH", self.dir.join("empty-path"))
            .output()
            .unwrap()
    }

    fn dg(&self, args: &[&str]) -> Output {
        self.dg_in(&self.dir, args)
    }
}

fn out(o: &Output) -> String {
    String::from_utf8_lossy(&o.stdout).replace("\r\n", "\n")
}

fn err(o: &Output) -> String {
    String::from_utf8_lossy(&o.stderr).replace("\r\n", "\n")
}

fn files(dir: &Path, names: &[&str]) {
    fs::create_dir_all(dir).unwrap();
    for n in names {
        fs::write(dir.join(n), b"data").unwrap();
    }
}

fn link(at: &Path, to: &Path) -> bool {
    #[cfg(windows)]
    {
        Command::new("cmd")
            .args(["/c", "mklink", "/J"])
            .arg(at)
            .arg(to)
            .output()
            .is_ok_and(|o| o.status.success())
    }
    #[cfg(unix)]
    {
        std::os::unix::fs::symlink(to, at).is_ok()
    }
}

fn leftovers(h: &Home) {
    let t = h.toolchain();
    files(&t.join("zig-0.1.0"), &["zig.exe", "zig"]);
    files(&t.join("cbmc"), &["cbmc.exe"]);
    files(&t.join(".tmp-zig-0.17.1-1-1"), &["archive"]);
    files(&t.join("bitwuzla").join(OLD_HASH), &["x"]);
    files(&t.join("bitwuzla").join("mine"), &["y"]);
}

#[test]
fn list_names_every_state() {
    let h = Home::new("list");
    leftovers(&h);
    let o = h.dg(&["toolchain", "list"]);
    assert!(o.status.success(), "{}", err(&o));
    let t = out(&o);
    let line = |s: &str| {
        t.lines()
            .find(|l| l.contains(s))
            .unwrap_or_else(|| panic!("{t}"))
            .to_string()
    };
    assert!(line("zig  ").contains("chưa cài"), "{t}");
    assert!(line("0.1.0").contains("không dùng nữa"));
    assert!(line("cbmc").contains("không do dg quản lý"));
    assert!(line(".tmp-zig").contains("không dùng nữa"));
    assert!(line("cũ 111111111111").contains("không dùng nữa"));
    assert!(line("bitwuzla/mine").contains("không do dg quản lý"));
    let solver = match HAS_A_SOLVER {
        true => "chưa cài",
        false => "không hỗ trợ máy này",
    };
    assert!(line("bitwuzla ").contains(solver), "{t}");
    assert!(t.contains("dg toolchain remove --unused"));
}

#[test]
fn remove_unused_keeps_what_dg_does_not_own() {
    let h = Home::new("unused");
    leftovers(&h);
    let t = h.toolchain();
    let o = h.dg(&["toolchain", "remove", "--unused"]);
    assert!(o.status.success(), "{}", err(&o));
    let text = out(&o);
    assert!(text.contains("đã gỡ zig 0.1.0"), "{text}");
    assert!(text.contains("đã giải phóng"), "{text}");
    assert!(text.contains("bỏ qua .tmp-zig-0.17.1-1-1"), "{text}");
    assert!(!t.join("zig-0.1.0").exists());
    assert!(!t.join("bitwuzla").join(OLD_HASH).exists());
    assert!(t.join("cbmc").join("cbmc.exe").is_file());
    assert!(t.join("bitwuzla").join("mine").join("y").is_file());
    assert!(t.join(".tmp-zig-0.17.1-1-1").is_dir());
    let again = h.dg(&["toolchain", "remove", "--unused"]);
    assert!(out(&again).contains("bỏ qua"), "{}", out(&again));
}

#[test]
fn remove_refuses_unmanaged_names_and_links() {
    let h = Home::new("links");
    leftovers(&h);
    let t = h.toolchain();
    let outside = h.dir.join("outside");
    files(&outside, &["precious"]);
    let made = link(&t.join("zig-0.2.0"), &outside);

    for bad in ["cbmc", "..", "zig-0.1.0", "all"] {
        let o = h.dg(&["toolchain", "remove", bad]);
        assert!(!o.status.success(), "{bad}");
    }
    assert!(t.join("cbmc").join("cbmc.exe").is_file());
    assert!(t.join("zig-0.1.0").is_dir());

    let o = h.dg(&["toolchain", "remove", "--unused"]);
    assert!(o.status.success(), "{}", err(&o));
    assert!(outside.join("precious").is_file());
    if made {
        assert!(fs::symlink_metadata(t.join("zig-0.2.0")).is_ok());
        let list = out(&h.dg(&["toolchain", "list"]));
        let row = list.lines().find(|l| l.contains("zig-0.2.0")).unwrap();
        assert!(row.contains("không do dg quản lý"), "{list}");
    }
}

#[test]
fn remove_a_component_frees_it_and_nothing_else() {
    let h = Home::new("zig");
    let t = h.toolchain();
    let zig = t.join("zig-0.17.1");
    files(&zig, &["zig.exe", "zig"]);
    files(&t.join("cbmc"), &["c"]);
    let o = h.dg(&["toolchain", "remove", "zig"]);
    assert!(o.status.success(), "{}", err(&o));
    assert!(out(&o).contains("đã gỡ zig 0.17.1"), "{}", out(&o));
    assert!(!zig.exists());
    assert!(t.join("cbmc").is_dir());
    let again = h.dg(&["toolchain", "remove", "zig"]);
    assert!(again.status.success());
    assert!(out(&again).contains("chưa cài"));
    let leftover: Vec<_> = fs::read_dir(&t)
        .unwrap()
        .flatten()
        .filter(|e| e.file_name().to_string_lossy().starts_with(".tmp-rm-"))
        .collect();
    assert!(leftover.is_empty());
}

#[test]
fn verify_with_nothing_installed_is_fine_and_a_broken_copy_fails() {
    let h = Home::new("verify");
    let o = h.dg(&["toolchain", "verify"]);
    assert!(o.status.success(), "{}", err(&o));
    assert!(out(&o).contains("chưa cài"));
    let o = h.dg(&["toolchain", "verify", "zig"]);
    assert!(o.status.success());
    assert!(out(&o).contains("zig 0.17.1: chưa cài"));

    let zig = h.toolchain().join("zig-0.17.1");
    files(&zig, &["zig.exe", "zig", ".dg-sha256"]);
    let o = h.dg(&["toolchain", "verify"]);
    assert_eq!(o.status.code(), Some(1), "{}", out(&o));
    let t = out(&o);
    assert!(
        t.contains("HỎNG")
            && t.contains("dg toolchain remove zig")
            && t.contains("dg toolchain install zig"),
        "{t}"
    );
    assert!(zig.join("zig.exe").is_file());

    let o = h.dg(&["toolchain", "verify", "somefile.sig"]);
    assert!(!o.status.success());
    assert!(
        err(&o).contains("somefile.sig") || err(&o).contains("không đọc được"),
        "{}",
        err(&o)
    );
}

#[test]
fn doctor_exit_codes() {
    let h = Home::new("doctor");
    let o = h.dg(&["doctor"]);
    assert!(o.status.success(), "{}{}", out(&o), err(&o));
    let t = out(&o);
    assert!(t.contains("chưa cài, tự tải khi cần"), "{t}");
    assert!(!t.contains("[lỗi]"), "{t}");

    files(&h.toolchain().join("zig-0.17.1"), &["zig.exe", "zig"]);
    let o = h.dg(&["doctor"]);
    assert_eq!(o.status.code(), Some(1));
    assert!(out(&o).contains("dg toolchain remove zig"), "{}", out(&o));
    fs::remove_dir_all(h.toolchain().join("zig-0.17.1")).unwrap();

    let project = h.dir.join("proj");
    fs::create_dir_all(&project).unwrap();
    fs::write(
        project.join("dg.toml"),
        "[package\nname = \"secret-token\"\n",
    )
    .unwrap();
    let o = h.dg_in(&project, &["doctor"]);
    assert_eq!(o.status.code(), Some(1));
    assert!(!out(&o).contains("secret-token"), "{}", out(&o));
    fs::write(project.join("dg.toml"), "[package]\nname = \"p\"\n").unwrap();
    let o = h.dg_in(&project, &["doctor"]);
    assert!(o.status.success(), "{}", out(&o));
    assert!(out(&o).contains("dg.toml hợp lệ"));

    let wants_lock = |dep: &str| {
        let text = format!("[package]\nname = \"p\"\n[c-deps.x]\n{dep}\n");
        fs::write(project.join("dg.toml"), text).unwrap();
        out(&h.dg_in(&project, &["doctor"])).contains("thiếu dg.lock")
    };
    assert!(!wants_lock("path = \"c\""));
    assert!(wants_lock("url = \"https://example.com/x.tar.gz\""));
}

#[test]
fn doctor_reports_an_unwritable_home() {
    let h = Home::new("nohome");
    let file = h.dir.join("not-a-dir");
    fs::write(&file, b"x").unwrap();
    let o = Command::new(env!("CARGO_BIN_EXE_dg"))
        .arg("doctor")
        .current_dir(&h.dir)
        .env("USERPROFILE", &file)
        .env("HOME", &file)
        .env("PATH", h.dir.join("empty-path"))
        .output()
        .unwrap();
    assert_eq!(o.status.code(), Some(1), "{}", out(&o));
    assert!(out(&o).contains("không ghi được"));
}

#[test]
fn check_downloads_nothing() {
    let h = Home::new("check");
    fs::write(h.dir.join("a.dg"), "fn main():\n    print(1)\n").unwrap();
    let o = h.dg(&["check", "a.dg"]);
    assert!(o.status.success(), "{}{}", out(&o), err(&o));
    assert!(!h.toolchain().exists());
}

#[test]
fn install_takes_no_names() {
    let h = Home::new("install");
    let o = h.dg(&["install", "raylib"]);
    assert_eq!(o.status.code(), Some(1));
    assert!(err(&o).contains("dg add raylib"), "{}", err(&o));
    assert!(!h.toolchain().exists());
}

#[test]
fn update_without_a_project_points_to_self_update() {
    let h = Home::new("update");
    let o = h.dg(&["update"]);
    assert_eq!(o.status.code(), Some(1));
    assert!(err(&o).contains("dg self-update"), "{}", err(&o));
}
