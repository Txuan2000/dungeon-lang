//! Hardening features of dg-link: static PIE, RELRO, symbols/eh_frame/debug info, merged
//! strings, init/fini ordering, archive index, GOT relaxation. Needs the pinned zig (skipped when
//! absent); programs run under WSL on a Windows host (skipped when WSL is not usable).

use dg_link::{link_static, link_static_pie, link_stripped_static_pie, Input};
use std::io::ErrorKind;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::OnceLock;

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

fn zig_cmd(z: &Path) -> Command {
    let cache = z
        .parent()
        .unwrap()
        .parent()
        .unwrap()
        .parent()
        .unwrap()
        .join("cache/zig");
    let mut c = Command::new(z);
    c.env("ZIG_GLOBAL_CACHE_DIR", &cache)
        .env("ZIG_LOCAL_CACHE_DIR", &cache)
        .stdin(Stdio::null());
    c
}

fn tmp(name: &str) -> PathBuf {
    let d = std::path::Path::new(env!("CARGO_TARGET_TMPDIR")).join(format!("link-harden-{name}"));
    std::fs::create_dir_all(&d).unwrap();
    d
}

fn cc(z: &Path, dir: &Path, name: &str, src: &str, flags: &[&str]) -> Vec<u8> {
    let c = dir.join(format!("{name}.c"));
    let o = dir.join(format!("{name}.o"));
    std::fs::write(&c, src).unwrap();
    let st = zig_cmd(z)
        .args([
            "cc",
            "-c",
            "-fno-sanitize=undefined",
            "-target",
            "x86_64-linux-musl",
        ])
        .args(flags)
        .arg("-o")
        .arg(&o)
        .arg(&c)
        .status()
        .unwrap();
    assert!(st.success(), "zig cc {name}");
    std::fs::read(o).unwrap()
}

const FREE: [&str; 4] = ["-O1", "-ffreestanding", "-fno-stack-protector", "-nostdlib"];

fn inp(name: &str, data: Vec<u8>) -> Input {
    Input {
        name: name.into(),
        data,
    }
}

/// Runs `prog args` (on a Windows host through WSL). None = cannot run here.
fn host(prog: &str, args: &[&str]) -> Option<(Vec<u8>, Option<i32>)> {
    static WSL: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    if !cfg!(all(
        target_arch = "x86_64",
        any(windows, target_os = "linux")
    )) {
        return None;
    }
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
        c = Command::new("wsl.exe");
        c.arg("-e").arg(prog);
    } else {
        c = Command::new(prog);
    }
    c.args(args).stdin(Stdio::null());
    let mut busy_retries = 0;
    let o = loop {
        match c.output() {
            Ok(o) => break o,
            Err(e) if e.kind() == ErrorKind::NotFound => return None,
            Err(e) if e.kind() == ErrorKind::ExecutableFileBusy && busy_retries < 100 => {
                busy_retries += 1;
                std::thread::sleep(std::time::Duration::from_millis(20));
            }
            Err(e) => panic!("{prog}: {e}"),
        }
    };
    if cfg!(windows) && !o.stderr.is_empty() && o.status.code() != Some(0) && o.stdout.is_empty() {
        return None;
    }
    Some((o.stdout, o.status.code()))
}

fn wslp(p: &Path) -> String {
    let s = p.to_string_lossy().replace('\\', "/");
    match (cfg!(windows), s.split_once(':')) {
        (true, Some((d, rest))) => format!("/mnt/{}{rest}", d.to_lowercase()),
        _ => s,
    }
}

fn put(dir: &Path, name: &str, exe: &[u8]) -> PathBuf {
    let p = dir.join(name);
    std::fs::write(&p, exe).unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o755)).unwrap();
    }
    p
}

fn run(dir: &Path, name: &str, exe: &[u8]) -> Option<(Vec<u8>, Option<i32>)> {
    host(&wslp(&put(dir, name, exe)), &[])
}

fn tool(args: &[&str], file: &Path) -> Option<String> {
    let f = wslp(file);
    let mut a = args.to_vec();
    a.push(&f);
    let (o, c) = host(a[0], &a[1..])?;
    (c == Some(0)).then(|| String::from_utf8_lossy(&o).into_owned())
}

fn u16at(d: &[u8], o: usize) -> usize {
    u16::from_le_bytes(d[o..o + 2].try_into().unwrap()) as usize
}
fn u32at(d: &[u8], o: usize) -> u32 {
    u32::from_le_bytes(d[o..o + 4].try_into().unwrap())
}

/// (p_type, p_flags) of every program header.
fn phdrs(e: &[u8]) -> Vec<(u32, u32)> {
    let (off, n) = (u32at(e, 32) as usize, u16at(e, 56));
    (0..n)
        .map(|i| (u32at(e, off + 56 * i), u32at(e, off + 56 * i + 4)))
        .collect()
}

/// (name, addr, size) of every section.
fn sections(e: &[u8]) -> Vec<(String, u64, u64)> {
    use object::{Object, ObjectSection};
    let f = object::File::parse(e).unwrap();
    f.sections()
        .map(|s| (s.name().unwrap().to_string(), s.address(), s.size()))
        .collect()
}

/// musl pieces from the pinned zig (PIE or not), copied once per process.
fn libc(z: &Path, pie: bool) -> Option<&'static PathBuf> {
    static PIE: OnceLock<Option<PathBuf>> = OnceLock::new();
    static NOPIE: OnceLock<Option<PathBuf>> = OnceLock::new();
    let cell = if pie { &PIE } else { &NOPIE };
    cell.get_or_init(|| {
        let dir = tmp(if pie { "libc-pie" } else { "libc-nopie" });
        std::fs::write(dir.join("t.c"), "int main(void){return 0;}\n").unwrap();
        let mut c = zig_cmd(z);
        c.current_dir(&dir)
            .args([
                "build-exe",
                "t.c",
                "-lc",
                "-target",
                "x86_64-linux-musl",
                "-static",
            ])
            .args(["-O", "ReleaseFast", "--verbose-link", "-femit-bin=t.out"]);
        if pie {
            c.arg("-fPIE");
        }
        let out = c.output().ok()?;
        let text = String::from_utf8_lossy(&out.stdout).to_string()
            + &String::from_utf8_lossy(&out.stderr);
        let line = text.lines().rfind(|l| l.contains("ld.lld"))?;
        let start = if pie { "rcrt1.o" } else { "crt1.o" };
        for f in [start, "libc.a", "libzigc.a", "libcompiler_rt.a"] {
            let p = line.split_whitespace().find(|t| t.ends_with(f))?;
            std::fs::copy(dir.join(p), dir.join(f)).ok()?;
        }
        Some(dir)
    })
    .as_ref()
}

fn libc_inputs(dir: &Path, pie: bool, user: Vec<u8>) -> Vec<Input> {
    let rd = |n: &str| inp(n, std::fs::read(dir.join(n)).unwrap());
    vec![
        rd(if pie { "rcrt1.o" } else { "crt1.o" }),
        inp("user.o", user),
        rd("libc.a"),
        rd("libzigc.a"),
        rd("libcompiler_rt.a"),
    ]
}

const PROG: &str = r#"
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <stdint.h>
static char order[16]; static int on;
__attribute__((constructor(300))) static void c300(void) { order[on++] = '3'; }
__attribute__((constructor(100))) static void c100(void) { order[on++] = '1'; }
__attribute__((constructor)) static void c0(void) { order[on++] = 'z'; }
__attribute__((destructor(200))) static void d200(void) { puts("d200"); }
__attribute__((destructor(100))) static void d100(void) { puts("d100"); }
static __thread int tl = 7;
extern int missing __attribute__((weak));
static int cmp(const void *a, const void *b) { return *(const int *)a - *(const int *)b; }
static int (*const fns[])(const void *, const void *) = {cmp, cmp};
static const char *names[] = {"alpha", "beta", "gamma"};
int gv = 5;
int *gp = &gv;
int main(void) {
    int a[5] = {5, 3, 1, 4, 2};
    qsort(a, 5, sizeof(int), fns[1]);
    printf("order=%s sorted=%d%d%d%d%d tl=%d weak=%d names=%s%s%s gp=%d\n", order, a[0], a[1],
           a[2], a[3], a[4], tl, &missing == 0, names[0], names[1], names[2], *gp);
    printf("%s %s\n", "shared string", "shared string");
    char buf[64];
    snprintf(buf, 64, "%.2f", 3.5);
    puts(buf);
    printf("ASLR %lx\n", (unsigned long)(uintptr_t)&gv);
    return 3;
}
"#;

struct Case {
    ours: Vec<u8>,
    zig: Vec<u8>,
    dir: PathBuf,
}

/// PROG linked by dg-link as a static PIE, and by zig the same way.
fn musl_pie() -> &'static Option<Case> {
    static C: OnceLock<Option<Case>> = OnceLock::new();
    C.get_or_init(|| {
        let z = zig()?;
        let l = libc(&z, true)?;
        let dir = tmp("musl-pie");
        let user = cc(&z, &dir, "user", PROG, &["-O1", "-fPIE", "-g"]);
        let ins = libc_inputs(l, true, user.clone());
        let ours = link_static_pie(&ins, "_start").unwrap();
        assert_eq!(
            ours,
            link_static_pie(&ins, "_start").unwrap(),
            "PIE deterministic"
        );
        let zo = dir.join("zig.out");
        let st = zig_cmd(&z)
            .current_dir(&dir)
            .args([
                "cc",
                "-target",
                "x86_64-linux-musl",
                "-static",
                "-pie",
                "-fPIE",
            ])
            .args(["user.o", "-o"])
            .arg(&zo)
            .status()
            .ok()?;
        assert!(st.success(), "zig link");
        Some(Case {
            ours,
            zig: std::fs::read(zo).unwrap(),
            dir,
        })
    })
}

fn without_aslr(o: &[u8]) -> String {
    String::from_utf8_lossy(o)
        .lines()
        .filter(|l| !l.starts_with("ASLR"))
        .collect::<Vec<_>>()
        .join("\n")
}

#[test]
fn static_pie_headers() {
    let Some(c) = musl_pie() else {
        return eprintln!("skip: no zig");
    };
    let e = &c.ours;
    assert_eq!(u16at(e, 16), 3, "ET_DYN");
    let ph = phdrs(e);
    let has = |t: u32| ph.iter().find(|p| p.0 == t);
    assert!(has(2).is_some(), "PT_DYNAMIC");
    assert!(has(0x6474e552).is_some(), "PT_GNU_RELRO");
    assert!(has(0x6474e550).is_some(), "PT_GNU_EH_FRAME");
    assert!(has(3).is_none(), "no PT_INTERP");
    assert_eq!(has(0x6474e551).unwrap().1 & 1, 0, "non-exec stack");
    let s = sections(e);
    for n in [
        ".rela.dyn",
        ".dynamic",
        ".eh_frame",
        ".eh_frame_hdr",
        ".symtab",
        ".strtab",
        ".text",
    ] {
        assert!(s.iter().any(|x| x.0 == n), "missing {n}");
    }
    // the RELRO region ends on a page boundary and is followed by .data/.bss only
    let relro = ph.iter().position(|p| p.0 == 0x6474e552).unwrap();
    let off = u32at(e, 32) as usize + 56 * relro;
    let (va, sz) = (
        u64::from_le_bytes(e[off + 16..off + 24].try_into().unwrap()),
        u64::from_le_bytes(e[off + 40..off + 48].try_into().unwrap()),
    );
    assert_eq!((va + sz) % 0x1000, 0);
    let got = s.iter().find(|x| x.0 == ".got").unwrap();
    assert!(got.1 + got.2 <= va + sz, ".got inside RELRO");
    // readelf agrees (flags and relocations)
    let f = c.dir.join("headers.out");
    std::fs::write(&f, e).unwrap();
    if let Some(d) = tool(&["readelf", "-dW"], &f) {
        assert!(d.contains("BIND_NOW"), "{d}");
        assert!(d.contains("PIE"), "{d}");
    }
    if let Some(r) = tool(&["readelf", "-rW"], &f) {
        assert!(r.contains("R_X86_64_RELATIVE"), "{r}");
    }
}

#[test]
fn static_pie_runs_like_zig() {
    let Some(c) = musl_pie() else {
        return eprintln!("skip: no zig");
    };
    let (Some(a), Some(b)) = (
        run(&c.dir, "ours.out", &c.ours),
        run(&c.dir, "zig.out", &c.zig),
    ) else {
        return eprintln!("skip run: no WSL");
    };
    let t = without_aslr(&a.0);
    assert_eq!(a.1, Some(3), "{t}");
    assert_eq!(t, without_aslr(&b.0), "same output as the zig-linked PIE");
    assert!(
        t.contains("order=13z sorted=12345 tl=7 weak=1 names=alphabetagamma gp=5"),
        "{t}"
    );
    assert!(t.contains("d200\nd100"), "fini order: {t}");
    // ASLR: the load address changes between runs
    let p = put(&c.dir, "aslr.out", &c.ours);
    let addrs: std::collections::HashSet<_> = (0..4)
        .filter_map(|_| host(&wslp(&p), &[]))
        .map(|r| {
            String::from_utf8_lossy(&r.0)
                .lines()
                .find(|l| l.starts_with("ASLR"))
                .unwrap()
                .to_string()
        })
        .collect();
    assert!(addrs.len() > 1, "ASLR did not move the image: {addrs:?}");
}

#[test]
fn symbols_unwind_tables_and_debug_info() {
    let Some(c) = musl_pie() else {
        return eprintln!("skip: no zig");
    };
    let f = c.dir.join("symbols.out");
    std::fs::write(&f, &c.ours).unwrap();
    let Some(syms) = tool(&["readelf", "-sW"], &f) else {
        return eprintln!("skip: no readelf");
    };
    let line = |n: &str| {
        syms.lines()
            .find(|l| l.split_whitespace().last() == Some(n))
    };
    let m = line("main").expect("main in .symtab");
    assert!(m.contains("FUNC") && m.contains("GLOBAL"), "{m}");
    let l = line("d100").expect("local function symbol");
    assert!(l.contains("FUNC") && l.contains("LOCAL"), "{l}");
    assert!(
        line("heap.SmpAllocator.thread_index").is_some_and(|l| l.contains("TLS")),
        "TLS symbol"
    );
    // .eh_frame parses, and .eh_frame_hdr has one sorted entry per FDE
    let fr = tool(&["readelf", "--debug-dump=frames"], &f).unwrap();
    assert!(!fr.contains("arning"), "{fr}");
    let fdes = fr.matches(" FDE ").count();
    assert!(fdes > 0);
    let (e, s) = (&c.ours, sections(&c.ours));
    let hdr = s.iter().find(|x| x.0 == ".eh_frame_hdr").unwrap();
    let h = hdr.1 as usize; // base 0: address == file offset
    assert_eq!(e[h], 1);
    let n = u32at(e, h + 8) as usize;
    assert_eq!(n, fdes);
    let locs: Vec<i32> = (0..n).map(|i| u32at(e, h + 12 + 8 * i) as i32).collect();
    assert!(locs.windows(2).all(|w| w[0] <= w[1]), "table sorted");
    let text = s.iter().find(|x| x.0 == ".text").unwrap();
    let h0 = h as i64;
    assert!(locs.iter().all(|&l| {
        let a = (h0 + l as i64) as u64;
        a >= text.1 && a < text.1 + text.2
    }));
    // DWARF from the -g user object survives and is relocated: addr2line finds main.c
    assert!(s.iter().any(|x| x.0 == ".debug_info"));
    let main_addr = line("main").unwrap().split_whitespace().nth(1).unwrap();
    if host("which", &["addr2line"]).is_some_and(|w| !w.0.is_empty()) {
        let o = host(
            "addr2line",
            &["-f", "-e", &wslp(&f), &format!("0x{main_addr}")],
        )
        .unwrap();
        let t = String::from_utf8_lossy(&o.0).to_string();
        assert!(t.starts_with("main\n") && t.contains("user.c:"), "{t}");
    }
    // gdb (when installed) can unwind from a breakpoint inside a callback
    if let Some((g, _)) = host("which", &["gdb"]) {
        if !g.is_empty() {
            let o = host(
                "gdb",
                &[
                    "-batch",
                    "-ex",
                    "break cmp",
                    "-ex",
                    "run",
                    "-ex",
                    "bt",
                    &wslp(&f),
                ],
            )
            .unwrap();
            let t = String::from_utf8_lossy(&o.0).to_string();
            assert!(t.contains("#0") && t.contains("main"), "{t}");
        }
    }
}

const WITH_UNUSED_PARTS: &str = r#"
#include <stdio.h>
__attribute__((used, retain)) static const char kept[] = "kept without a reference";
extern int unused_and_undefined(void);
const char unused_text[] = "text of an unused function";
int unused(void) { puts(unused_text); return unused_and_undefined(); }
static int on_exit_seen;
__attribute__((destructor)) static void at_end(void) { printf("destructor %d\n", on_exit_seen); }
static int twice(int x) { return x * 2; }
int (*table[])(int) = {twice};
int main(void) { on_exit_seen = table[0](21); puts("main"); return 4; }
"#;

#[test]
fn stripped_pie_drops_what_nothing_reaches() {
    let Some((z, case)) = zig().zip(musl_pie().as_ref()) else {
        eprintln!("SKIPPED: zig toolchain needed");
        return;
    };
    let dir = tmp("stripped-pie");
    let l = libc(&z, true).unwrap();
    let flags = ["-O1", "-fPIE", "-ffunction-sections", "-fdata-sections"];
    let user = cc(&z, &dir, "parts", WITH_UNUSED_PARTS, &flags);
    let small = link_stripped_static_pie(&libc_inputs(l, true, user), "_start").unwrap();
    let has = |text: &str| small.windows(text.len()).any(|w| w == text.as_bytes());
    assert!(has("kept without a reference"));
    assert!(!has("text of an unused function"));
    let names: Vec<String> = sections(&small).into_iter().map(|s| s.0).collect();
    assert!(!names.iter().any(|n| n.starts_with(".debug_")), "{names:?}");
    assert!(small.len() < 40_000, "{} bytes", small.len());
    if let Some((out, code)) = run(&dir, "small", &small) {
        assert_eq!(String::from_utf8_lossy(&out), "main\ndestructor 42\n");
        assert_eq!(code, Some(4));
    }

    let user = cc(&z, &dir, "whole", PROG, &flags);
    let whole = link_stripped_static_pie(&libc_inputs(l, true, user), "_start").unwrap();
    assert!(whole.len() * 4 < case.ours.len());
    if let Some((ours, code)) = run(&dir, "whole", &whole) {
        let (zig, zig_code) = run(&case.dir, "zig-again", &case.zig).unwrap();
        assert_eq!(without_aslr(&ours), without_aslr(&zig));
        assert_eq!(code, zig_code);
    }
}

#[test]
fn et_exec_has_relro_symbols_and_runs_like_zig() {
    let Some(z) = zig() else {
        return eprintln!("skip: no zig");
    };
    let Some(l) = libc(&z, false) else {
        return eprintln!("skip: no libc");
    };
    let dir = tmp("musl-exec");
    let user = cc(&z, &dir, "user", PROG, &["-O1", "-fno-pic"]);
    let ins = libc_inputs(l, false, user);
    let e = link_static(&ins, "_start").unwrap();
    assert_eq!(e, link_static(&ins, "_start").unwrap());
    assert_eq!(u16at(&e, 16), 2, "ET_EXEC fallback");
    let ph = phdrs(&e);
    assert!(ph.iter().any(|p| p.0 == 0x6474e552), "PT_GNU_RELRO");
    assert_eq!(ph.iter().find(|p| p.0 == 0x6474e551).unwrap().1 & 1, 0);
    assert!(sections(&e).iter().any(|x| x.0 == ".symtab"));
    let zo = dir.join("zig.out");
    assert!(zig_cmd(&z)
        .current_dir(&dir)
        .args([
            "cc",
            "-target",
            "x86_64-linux-musl",
            "-static",
            "user.o",
            "-o"
        ])
        .arg(&zo)
        .status()
        .unwrap()
        .success());
    let (Some(a), Some(b)) = (
        run(&dir, "ours.out", &e),
        run(&dir, "zig.out", &std::fs::read(&zo).unwrap()),
    ) else {
        return eprintln!("skip run: no WSL");
    };
    assert_eq!(a.1, Some(3));
    assert_eq!(without_aslr(&a.0), without_aslr(&b.0));
}

const START: &str = r#"
static long sys(long n, long a) { long r; __asm__ volatile("syscall" : "=a"(r) : "a"(n), "D"(a) : "rcx", "r11", "memory"); return r; }
"#;

#[test]
fn init_fini_arrays_sorted_like_ld() {
    let Some(z) = zig() else {
        return eprintln!("skip: no zig");
    };
    let dir = tmp("initorder");
    let src = format!(
        r#"{START}
static char log_i[16], log_f[16]; static int ni, nf;
static void f0(void) {{ log_i[ni++] = '0'; }} static void f1(void) {{ log_i[ni++] = '1'; }}
static void f2(void) {{ log_i[ni++] = '2'; }} static void f4(void) {{ log_i[ni++] = '4'; }}
static void f5(void) {{ log_i[ni++] = '5'; }}
static void g1(void) {{ log_f[nf++] = 'a'; }} static void g2(void) {{ log_f[nf++] = 'b'; }}
static void g3(void) {{ log_f[nf++] = 'c'; }} static void g4(void) {{ log_f[nf++] = 'd'; }}
void (*const p2)(void) __attribute__((section(".init_array.200"), used)) = f2;
void (*const p1)(void) __attribute__((section(".init_array.100"), used)) = f1;
void (*const p0)(void) __attribute__((section(".ctors.65500"), used)) = f0;
void (*const p4)(void) __attribute__((section(".init_array"), used)) = f4;
void (*const p5)(void) __attribute__((section(".ctors"), used)) = f5;
void (*const q2)(void) __attribute__((section(".fini_array.20"), used)) = g2;
void (*const q1)(void) __attribute__((section(".fini_array.10"), used)) = g1;
void (*const q3)(void) __attribute__((section(".fini_array"), used)) = g3;
void (*const q4)(void) __attribute__((section(".dtors"), used)) = g4;
extern void (*__init_array_start[])(void), (*__init_array_end[])(void);
extern void (*__fini_array_start[])(void), (*__fini_array_end[])(void);
static int eq(const char *a, const char *b) {{ while (*a && *a == *b) a++, b++; return *a == *b; }}
void _start(void) {{
    for (void (**f)(void) = __init_array_start; f != __init_array_end; f++) (*f)();
    for (void (**f)(void) = __fini_array_start; f != __fini_array_end; f++) (*f)();
    sys(60, (eq(log_i, "01245") ? 0 : 1) + (eq(log_f, "abcd") ? 0 : 2));
}}
"#
    );
    let ins = [inp(
        "o.o",
        cc(
            &z,
            &dir,
            "o",
            &src,
            &["-fno-pic"]
                .iter()
                .chain(&FREE)
                .copied()
                .collect::<Vec<_>>(),
        ),
    )];
    let e = link_static(&ins, "_start").unwrap();
    if let Some((_, c)) = run(&dir, "o.out", &e) {
        assert_eq!(
            c,
            Some(0),
            "init/fini order (1 = init wrong, 2 = fini wrong)"
        );
    } else {
        eprintln!("skip run: no WSL");
    }
}

#[test]
fn merged_strings_are_deduplicated() {
    let Some(z) = zig() else {
        return eprintln!("skip: no zig");
    };
    let dir = tmp("strings");
    let lit = "Shared literal used by two translation units, long enough to be unique";
    let a = format!("const char *a(void) {{ return \"{lit}\"; }}\nconst char *a2(void) {{ return &\"{lit}\"[7]; }}\n");
    let b = format!("const char *b(void) {{ return \"{lit}\"; }}\nconst char *b2(void) {{ return \"only-in-b\"; }}\n");
    let main = format!(
        r#"{START}
const char *a(void); const char *a2(void); const char *b(void); const char *b2(void);
void _start(void) {{
    int r = (a() == b()) + 2 * (a2() == a() + 7) + 4 * (a2()[0] == 'l') + 8 * (b2()[0] == 'o');
    sys(60, r);
}}
"#
    );
    for pie in [false, true] {
        let fl: Vec<&str> = [if pie { "-fPIE" } else { "-fno-pic" }]
            .iter()
            .chain(&FREE)
            .copied()
            .collect();
        let ins = [
            inp("main.o", cc(&z, &dir, "m", &main, &fl)),
            inp("a.o", cc(&z, &dir, "a", &a, &fl)),
            inp("b.o", cc(&z, &dir, "b", &b, &fl)),
        ];
        let e = if pie {
            link_static_pie(&ins, "_start")
        } else {
            link_static(&ins, "_start")
        }
        .unwrap();
        let n = e
            .windows(lit.len())
            .filter(|w| *w == lit.as_bytes())
            .count();
        assert_eq!(n, 1, "literal stored once (pie={pie})");
        if let Some((_, c)) = run(&dir, "s.out", &e) {
            assert_eq!(c, Some(15), "pie={pie}");
        }
    }
}

/// GNU `ar` symbol index member (`/`): symbol -> header offset of the defining member.
fn indexed_ar(members: &[(&str, &[u8], &[&str])]) -> Vec<u8> {
    let names: Vec<u8> = members
        .iter()
        .flat_map(|m| m.2.iter().flat_map(|s| s.bytes().chain([0])))
        .collect();
    let nsyms: usize = members.iter().map(|m| m.2.len()).sum();
    let idx_len = 4 + 4 * nsyms + names.len();
    let hdr = |n: &str, len: usize| {
        format!(
            "{:<16}{:<12}{:<6}{:<6}{:<8}{:<10}`\n",
            n, 0, 0, 0, 100644, len
        )
    };
    let mut off = 8 + 60 + idx_len + idx_len % 2;
    let mut offs = vec![];
    for m in members {
        offs.push(off);
        off += 60 + m.1.len() + m.1.len() % 2;
    }
    let mut v = b"!<arch>\n".to_vec();
    v.extend(hdr("/", idx_len).bytes());
    v.extend((nsyms as u32).to_be_bytes());
    for (k, m) in members.iter().enumerate() {
        for _ in m.2 {
            v.extend((offs[k] as u32).to_be_bytes());
        }
    }
    v.extend(&names);
    if idx_len % 2 == 1 {
        v.push(b'\n');
    }
    for m in members {
        v.extend(hdr(&format!("{}/", m.0), m.1.len()).bytes());
        v.extend_from_slice(m.1);
        if m.1.len() % 2 == 1 {
            v.push(b'\n');
        }
    }
    v
}

#[test]
fn archive_index_drives_extraction() {
    let Some(z) = zig() else {
        return eprintln!("skip: no zig");
    };
    let dir = tmp("archive");
    let fl: Vec<&str> = ["-fno-pic"].iter().chain(&FREE).copied().collect();
    let main = format!(
        r#"{START}
extern int needed(void);
extern int weakdef __attribute__((weak));
void _start(void) {{ sys(60, needed() + 10 * (&weakdef == 0)); }}
"#
    );
    let needed = cc(&z, &dir, "needed", "int needed(void) { return 4; }\n", &fl);
    let weak = cc(&z, &dir, "weakdef", "int weakdef = 1;\n", &fl);
    // `junk` is not an object at all: only the symbol index keeps it from being parsed. `weak`
    // defines a symbol that is only weakly referenced, so it must not be pulled in.
    let junk = vec![0x42u8; 33];
    let lib = indexed_ar(&[
        ("junk.o", &junk, &["unrelated"]),
        ("weakdef.o", &weak, &["weakdef"]),
        ("needed.o", &needed, &["needed"]),
    ]);
    let ins = [
        inp("main.o", cc(&z, &dir, "m", &main, &fl)),
        inp("lib.a", lib),
    ];
    let e = link_static(&ins, "_start").unwrap();
    if let Some((_, c)) = run(&dir, "a.out", &e) {
        assert_eq!(
            c,
            Some(14),
            "4 from the archive, weak undefined resolved to 0"
        );
    }
}

#[test]
fn got_relaxation_and_weak_undefined_in_pie() {
    let Some(z) = zig() else {
        return eprintln!("skip: no zig");
    };
    let dir = tmp("relax");
    let fl: Vec<&str> = ["-fPIE", "-fno-plt"].iter().chain(&FREE).copied().collect();
    let main = format!(
        r#"{START}
extern int ext_val; extern int ext_fn(int);
extern int missing __attribute__((weak)); extern int missing_fn(void) __attribute__((weak));
int (*volatile fp)(int);
void _start(void) {{
    int r = ext_val + ext_fn(1);            /* GOTPCRELX call + REX_GOTPCRELX mov */
    r += (&missing == 0) + 2 * (missing_fn == 0);
    sys(60, r);
}}
"#
    );
    let other = "int ext_val = 20; int ext_fn(int x) { return x + 100; }\n";
    let obj = |n: &str, s: &str| inp(&format!("{n}.o"), cc(&z, &dir, n, s, &fl));
    let ins = [obj("m", &main), obj("o", other)];
    let e = link_static_pie(&ins, "_start").unwrap();
    // only the two absolute (weak undefined) references keep GOT slots
    let got = sections(&e).into_iter().find(|s| s.0 == ".got").unwrap();
    assert_eq!(got.2, 16, ".got holds just the 2 weak-undefined slots");
    // the same program without the weak references has nothing left in the GOT
    let main2 = main.replace("r += (&missing == 0) + 2 * (missing_fn == 0);", "");
    let ins2 = [obj("m2", &main2), obj("o", other)];
    let e2 = link_static_pie(&ins2, "_start").unwrap();
    assert_eq!(
        sections(&e2).iter().find(|s| s.0 == ".got").unwrap().2,
        8,
        "relaxed: only the placeholder slot"
    );
    if let Some((_, c)) = run(&dir, "r.out", &e) {
        assert_eq!(c, Some(20 + 101 + 3));
    }
    if let Some((_, c)) = run(&dir, "r2.out", &e2) {
        assert_eq!(c, Some(121));
    }
}

const MERGED_DATA_X86_64: &str = r#"
__asm__(
    ".section .rodata.cst16,\"aM\",@progbits,16\n .p2align 4\n"
    ".Lunused: .ascii \"NEVER-REFERENCED\"\n"
    ".Lbefore: .long 11, 12, 13, 14\n"
    ".Lpicked: .long 21, 22, 23, 24\n"
    ".section .rodata.str1.16,\"aMS\",@progbits,1\n .p2align 4\n"
    ".Lshort: .asciz \"abc\"\n .p2align 4\n"
    ".Llong: .asciz \"needs an aligned address\"\n .p2align 4\n"
    ".Lidle: .asciz \"text nobody reads\"\n"
    ".text\n .globl picked\npicked:\n"
    " pshufd $0xff, .Lpicked(%rip), %xmm0\n movd %xmm0, %eax\n"
    " pshufd $0, .Lbefore(%rip), %xmm0\n movd %xmm0, %ecx\n add %ecx, %eax\n ret\n"
    " .globl first_bytes\nfirst_bytes:\n"
    " movaps .Llong(%rip), %xmm0\n movd %xmm0, %eax\n and $0xff, %eax\n"
    " movzbl .Lshort(%rip), %ecx\n add %ecx, %eax\n ret\n");
int picked(void); int first_bytes(void);
__attribute__((force_align_arg_pointer)) void _start(void) {
    sys(60, (picked() == 24 + 11) + 2 * (first_bytes() == 'n' + 'a'));
}
"#;

#[test]
fn merged_data_is_split_by_piece_and_stays_aligned() {
    let Some(z) = zig() else {
        return eprintln!("skip: no zig");
    };
    let dir = tmp("pieces");
    let flags: Vec<&str> = ["-fPIE"].iter().chain(&FREE).copied().collect();
    let source = format!("{START}{MERGED_DATA_X86_64}");
    let object = inp("o.o", cc(&z, &dir, "o", &source, &flags));
    let exe = link_stripped_static_pie(&[object], "_start").unwrap();
    let find = |text: &str| exe.windows(text.len()).position(|w| w == text.as_bytes());
    assert_eq!(find("NEVER-REFERENCED"), None);
    assert_eq!(find("text nobody reads"), None);
    assert_eq!(find("needs an aligned address").map(|at| at % 16), Some(0));
    if let Some((_, code)) = run(&dir, "pieces.out", &exe) {
        assert_eq!(code, Some(3));
    }
}

const FOR_AARCH64: &str = r#"
static long sys(long n, long a) {
    register long x8 __asm__("x8") = n; register long x0 __asm__("x0") = a;
    __asm__ volatile("svc 0" : "+r"(x0) : "r"(x8) : "memory"); return x0;
}
extern int far_value; extern const char *names[3]; double scaled(double); int classify(int);
extern int missing(void) __attribute__((weak));
static unsigned char bytes[64]; static unsigned short halves[32]; static long longs[8];
static __int128 wide __attribute__((aligned(16)));
void _start(void) {
    volatile int k = 3;
    bytes[k] = 5; halves[k] = 6; longs[k] = 7; wide = k;
    int ok = far_value == 1234;
    ok += 2 * (names[1][0] == 'b' && names[2][4] == 'a');
    ok += 4 * (scaled(k) == 7.75);
    ok += 8 * (classify(k) == 33 && classify(5) == 55 && classify(9) == -1);
    ok += 16 * (bytes[3] + halves[3] + longs[3] + (int)wide == 21);
    ok += 32 * (missing == 0);
    sys(93, ok);
}
"#;

const FOR_AARCH64_OTHER: &str = r#"
int far_value = 1234; const char *names[3] = {"alpha", "beta", "gamma"};
double scaled(double x) { return x * 2.5 + 0.25; }
int classify(int x) {
    switch (x) { case 0: return 7; case 1: return 11; case 2: return 2; case 3: return 33;
                 case 4: return 40; case 5: return 55; case 6: return 1; default: return -1; }
}
"#;

#[test]
fn an_aarch64_program_links_and_runs() {
    let Some(z) = zig() else {
        return eprintln!("skip: no zig");
    };
    let dir = tmp("aarch64");
    let flags: Vec<&str> = ["-target", "aarch64-linux-musl", "-fPIE"]
        .iter()
        .chain(&FREE)
        .copied()
        .collect();
    let object = |n: &str, s: &str| inp(&format!("{n}.o"), cc(&z, &dir, n, s, &flags));
    let inputs = [object("m", FOR_AARCH64), object("o", FOR_AARCH64_OTHER)];
    let movable = link_static_pie(&inputs, "_start").unwrap();
    assert_eq!(u16at(&movable, 16), 3, "ET_DYN");
    let exe = link_static(&inputs, "_start").unwrap();
    assert_eq!(u16at(&exe, 18), 183, "EM_AARCH64");
    let nothing_left_to_relocate_at_start = u16at(&exe, 16) == 2;
    assert!(nothing_left_to_relocate_at_start, "ET_EXEC");
    let file = put(&dir, "ours.out", &exe);
    if cfg!(all(target_os = "linux", target_arch = "aarch64")) {
        let status = Command::new(file).status().unwrap();
        assert_eq!(status.code(), Some(63));
    }

    let for_x86 = cc(&z, &dir, "x", "int x;", &FREE);
    let mixed = [object("m", FOR_AARCH64), inp("x.o", for_x86)];
    let refused = link_static_pie(&mixed, "_start").unwrap_err();
    assert!(refused.contains("different processors"), "{refused}");
}
