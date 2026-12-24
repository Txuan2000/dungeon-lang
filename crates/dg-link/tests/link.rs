//! Links tiny freestanding objects built with the pinned zig (skipped when it is not installed)
//! and, when WSL is usable on a Windows host (or natively on Linux), runs the result.

use dg_link::{link_static_x86_64, Input};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

fn zig() -> Option<PathBuf> {
    #[allow(deprecated)]
    let home = std::env::home_dir()?;
    let exe = if cfg!(windows) { "zig.exe" } else { "zig" };
    std::fs::read_dir(home.join(".dg").join("toolchain"))
        .ok()?
        .flatten()
        .map(|e| e.path().join(exe))
        .find(|p| p.exists())
}

fn cc(zig: &Path, dir: &Path, name: &str, src: &str) -> Vec<u8> {
    let c = dir.join(format!("{name}.c"));
    let o = dir.join(format!("{name}.o"));
    std::fs::write(&c, src).unwrap();
    let cache = zig
        .parent()
        .unwrap()
        .parent()
        .unwrap()
        .parent()
        .unwrap()
        .join("cache/zig");
    let st = Command::new(zig)
        .env("ZIG_GLOBAL_CACHE_DIR", &cache)
        .env("ZIG_LOCAL_CACHE_DIR", &cache)
        .args([
            "cc",
            "-c",
            "-O1",
            "-ffreestanding",
            "-fno-pic",
            "-fno-stack-protector",
        ])
        .args([
            "-fno-sanitize=undefined",
            "-nostdlib",
            "-target",
            "x86_64-linux-musl",
        ])
        .arg("-o")
        .arg(&o)
        .arg(&c)
        .stdin(Stdio::null())
        .status()
        .unwrap();
    assert!(st.success(), "zig cc {name}");
    std::fs::read(o).unwrap()
}

/// Minimal `ar` archive (GNU names < 16 chars, no symbol table: dg-link does not need one).
fn ar(members: &[(&str, &[u8])]) -> Vec<u8> {
    let mut v = b"!<arch>\n".to_vec();
    for (n, d) in members {
        v.extend(
            format!(
                "{:<16}{:<12}{:<6}{:<6}{:<8}{:<10}`\n",
                format!("{n}/"),
                0,
                0,
                0,
                100644,
                d.len()
            )
            .bytes(),
        );
        v.extend_from_slice(d);
        if d.len() % 2 == 1 {
            v.push(b'\n');
        }
    }
    v
}

fn run(exe: &[u8], dir: &Path) -> Option<i32> {
    if !cfg!(any(windows, target_os = "linux")) {
        return None;
    }
    let p = dir.join("t.out");
    std::fs::write(&p, exe).unwrap();
    // wsl.exe without an installed distro (GitHub's Windows runners) prints its error on stdout and
    // exits -1: probe once.
    static WSL: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    if cfg!(windows)
        && !*WSL.get_or_init(|| {
            std::env::var_os("DG_TEST_WSL").is_some()
                && Command::new("wsl.exe")
                    .args(["-e", "true"])
                    .stdin(Stdio::null())
                    .output()
                    .is_ok_and(|o| o.status.success())
        })
    {
        return None;
    }
    let mut c;
    if cfg!(windows) {
        let s = p.to_string_lossy().replace('\\', "/");
        let (d, rest) = s.split_once(':')?;
        c = Command::new("wsl.exe");
        c.args(["-e", &format!("/mnt/{}{rest}", d.to_lowercase())]);
    } else {
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o755)).unwrap();
        }
        c = Command::new(&p);
    }
    let o = c.stdin(Stdio::null()).output().ok()?;
    // wsl.exe itself failing (not installed) reports a code with an error on stdout/stderr
    if cfg!(windows) && !o.stderr.is_empty() {
        return None;
    }
    o.status.code()
}

const MAIN: &str = r#"
static long sys(long n, long a) { long r; __asm__ volatile("syscall" : "=a"(r) : "a"(n), "D"(a) : "rcx", "r11", "memory"); return r; }
static int tab[4] = {1, 2, 3, 4};            /* .data, R_X86_64_32S / PC32 */
int zero[8];                                  /* .bss */
const char msg[] = "xyz";                     /* .rodata */
int shared __attribute__((weak)) = 100;       /* overridden by the strong one in other.o */
extern int other_val;
int other_fn(int);
extern int missing __attribute__((weak));     /* weak undefined = 0 */
int *tabp = &tab[2];                          /* R_X86_64_64 */
static void ctor(void) { zero[0] = 4; }
__attribute__((section(".init_array"), used)) void (*const ctor_p)(void) = ctor;
extern void (*__init_array_start[])(void), (*__init_array_end[])(void);
void _start(void) {
    for (void (**f)(void) = __init_array_start; f != __init_array_end; f++) (*f)();
    int r = tab[1] + *tabp + msg[0] - 'x' + other_fn(5) + shared + (&missing == 0) + zero[0] + other_val;
    sys(60, r);
}
"#;
// 2 + 3 + 0 + (5+1 via archive) + 7 (strong shared) + 1 + 4 + 9 = 32
const OTHER: &str = "int shared = 7; int other_val = 9; int helper(int);\nint other_fn(int x) { return helper(x); }\n";
const HELP: &str = "int helper(int x) { return x + 1; }\n";
const UNUSED: &str = "extern int nowhere(void); int unused(void) { return nowhere(); }\n";

fn inputs(z: &Path, dir: &Path) -> Vec<Input> {
    let lib = ar(&[
        ("help.o", &cc(z, dir, "help", HELP)),
        ("unused.o", &cc(z, dir, "unused", UNUSED)),
    ]);
    vec![
        Input {
            name: "main.o".into(),
            data: cc(z, dir, "main", MAIN),
        },
        Input {
            name: "other.o".into(),
            data: cc(z, dir, "other", OTHER),
        },
        Input {
            name: "libx.a".into(),
            data: lib,
        },
    ]
}

#[test]
fn links_and_runs() {
    let Some(z) = zig() else {
        return eprintln!("skip: no zig");
    };
    let dir = std::path::Path::new(env!("CARGO_TARGET_TMPDIR")).join("link-test");
    std::fs::create_dir_all(&dir).unwrap();
    let ins = inputs(&z, &dir);
    let exe = link_static_x86_64(&ins, "_start").unwrap();
    assert_eq!(&exe[..4], b"\x7fELF");
    assert_eq!(
        exe,
        link_static_x86_64(&ins, "_start").unwrap(),
        "deterministic"
    );
    match run(&exe, &dir) {
        Some(c) => assert_eq!(c, 32),
        None => eprintln!("skip run: no WSL / not runnable"),
    }
}

#[test]
fn reports_errors() {
    let Some(z) = zig() else {
        return eprintln!("skip: no zig");
    };
    let dir = std::path::Path::new(env!("CARGO_TARGET_TMPDIR")).join("link-test-err");
    std::fs::create_dir_all(&dir).unwrap();
    let main = cc(
        &z,
        &dir,
        "m",
        "int nowhere(void); void _start(void) { nowhere(); }\n",
    );
    let e = link_static_x86_64(
        &[Input {
            name: "m.o".into(),
            data: main,
        }],
        "_start",
    )
    .unwrap_err();
    assert!(e.contains("undefined symbol `nowhere`"), "{e}");
    let dup = cc(&z, &dir, "d", "void _start(void) {}\n");
    let e = link_static_x86_64(
        &[Input {
            name: "d.o".into(),
            data: dup.clone(),
        }],
        "nope",
    )
    .unwrap_err();
    assert!(e.contains("entry symbol `nope`"), "{e}");
    let e = link_static_x86_64(
        &[
            Input {
                name: "a.o".into(),
                data: dup.clone(),
            },
            Input {
                name: "b.o".into(),
                data: dup,
            },
        ],
        "_start",
    )
    .unwrap_err();
    assert!(e.contains("duplicate symbol"), "{e}");
    assert!(link_static_x86_64(
        &[Input {
            name: "x".into(),
            data: vec![1, 2, 3]
        }],
        "_start"
    )
    .is_err());
}
