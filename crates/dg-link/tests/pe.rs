//! PE/COFF linker tests. They need the pinned zig (skipped with a message otherwise) and a
//! Windows host (the produced EXEs are run and their output compared with the zig/lld-linked EXE).
//! The CRT tests feed the linker exactly the inputs lld gets (`zig cc -v` prints the lld-link line).

use dg_link::{link_pe, ImportLib, Input};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

fn zig() -> Option<PathBuf> {
    if !cfg!(windows) {
        eprintln!("skip: PE tests need a Windows host");
        return None;
    }
    #[allow(deprecated)]
    let home = std::env::home_dir()?;
    let found = std::fs::read_dir(home.join(".dg").join("toolchain"))
        .ok()?
        .flatten()
        .map(|e| e.path().join("zig.exe"))
        .find(|p| p.exists());
    if found.is_none() {
        eprintln!("skip: zig is not installed");
    }
    found
}

fn zig_cmd(zig: &Path) -> Command {
    let cache = zig
        .parent()
        .unwrap()
        .parent()
        .unwrap()
        .parent()
        .unwrap()
        .join("cache/zig");
    let mut c = Command::new(zig);
    c.env("ZIG_GLOBAL_CACHE_DIR", &cache)
        .env("ZIG_LOCAL_CACHE_DIR", &cache)
        .stdin(Stdio::null());
    c
}

/// A temp dir that removes itself (only our own `dg-pelink-*` dir; kept when the test fails).
struct Tmp(PathBuf);
impl std::ops::Deref for Tmp {
    type Target = Path;
    fn deref(&self) -> &Path {
        &self.0
    }
}
impl AsRef<Path> for Tmp {
    fn as_ref(&self) -> &Path {
        &self.0
    }
}
impl Drop for Tmp {
    fn drop(&mut self) {
        let own = self.0.parent() == Some(std::env::temp_dir().as_path())
            && self
                .0
                .file_name()
                .is_some_and(|n| n.to_string_lossy().starts_with("dg-pelink-"));
        if own && !std::thread::panicking() {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }
}

fn tmp(name: &str) -> Tmp {
    let d = std::env::temp_dir().join(format!("dg-pelink-{name}-{}", std::process::id()));
    std::fs::create_dir_all(&d).unwrap();
    Tmp(d)
}

/// (stdout, stderr, exit code)
fn run(exe: &Path) -> (String, String, i32) {
    let o = Command::new(exe).stdin(Stdio::null()).output().unwrap();
    (
        String::from_utf8_lossy(&o.stdout).into_owned(),
        String::from_utf8_lossy(&o.stderr).into_owned(),
        o.status.code().unwrap_or(-1),
    )
}

fn file_input(p: &Path) -> Input {
    Input {
        name: p.display().to_string(),
        data: std::fs::read(p).unwrap(),
    }
}

/// Builds `src` with zig (mingw CRT) and returns (reference exe, the inputs lld linked it from).
fn zig_build(
    zig: &Path,
    triple: &str,
    dir: &Path,
    src: &Path,
    extra: &[&str],
) -> (PathBuf, Vec<Input>) {
    let exe = dir.join("ref.exe");
    let o = zig_cmd(zig)
        .current_dir(dir)
        .args([
            "cc",
            "-target",
            triple,
            "-std=c11",
            "-fno-strict-aliasing",
            "-fwrapv",
        ])
        .args(["-O1", "-fno-sanitize=undefined", "-Wl,-Brepro", "-v", "-o"])
        .arg(&exe)
        .arg(src)
        .args(extra)
        .output()
        .unwrap();
    let err = String::from_utf8_lossy(&o.stderr);
    assert!(o.status.success(), "zig cc failed:\n{err}");
    let line = err
        .lines()
        .find(|l| l.starts_with("lld-link"))
        .expect("no lld-link line");
    let inputs = line
        .split_whitespace()
        .skip(1)
        .filter(|t| !t.starts_with('-') && Path::new(t).is_file())
        .map(|t| file_input(Path::new(t)))
        .collect();
    (exe, inputs)
}

struct Pe {
    machine: u16,
    stamp: u32,
    chars: u16,
    dll_chars: u16,
    subsystem: u16,
    dirs: Vec<(u32, u32)>,
    sections: Vec<String>,
}

fn parse_pe(b: &[u8]) -> Pe {
    let u16_ = |o: usize| u16::from_le_bytes([b[o], b[o + 1]]);
    let u32_ = |o: usize| u32::from_le_bytes([b[o], b[o + 1], b[o + 2], b[o + 3]]);
    assert_eq!(&b[..2], b"MZ");
    let pe = u32_(0x3C) as usize;
    assert_eq!(&b[pe..pe + 4], b"PE\0\0");
    let nsec = u16_(pe + 6) as usize;
    let opt = pe + 24;
    assert_eq!(u16_(opt), 0x20B);
    let nd = u32_(opt + 108) as usize;
    let dirs = (0..nd)
        .map(|i| (u32_(opt + 112 + 8 * i), u32_(opt + 116 + 8 * i)))
        .collect();
    let st = opt + u16_(pe + 20) as usize;
    let sections = (0..nsec)
        .map(|i| {
            let n = &b[st + 40 * i..st + 40 * i + 8];
            String::from_utf8_lossy(&n[..n.iter().position(|&c| c == 0).unwrap_or(8)]).into_owned()
        })
        .collect();
    Pe {
        machine: u16_(pe + 4),
        stamp: u32_(pe + 8),
        chars: u16_(pe + 22),
        dll_chars: u16_(opt + 70),
        subsystem: u16_(opt + 68),
        dirs,
        sections,
    }
}

fn check_flags(exe: &[u8], machine: u16) {
    let p = parse_pe(exe);
    assert_eq!(p.machine, machine);
    assert_eq!(p.subsystem, 3, "console");
    assert_ne!(p.stamp, 0);
    assert_ne!(p.chars & 0x20, 0, "LARGE_ADDRESS_AWARE");
    assert_eq!(p.chars & 1, 0, "relocs not stripped");
    assert_ne!(p.dll_chars & 0x20, 0, "HIGH_ENTROPY_VA");
    assert_ne!(p.dll_chars & 0x40, 0, "DYNAMIC_BASE");
    assert_ne!(p.dll_chars & 0x100, 0, "NX_COMPAT");
}

fn check_relocs(exe: &[u8]) {
    let p = parse_pe(exe);
    assert_ne!(p.dirs[5].0, 0, "base relocation directory");
    assert!(p.sections.iter().any(|s| s == ".reloc"));
}

const FREESTANDING: &str = r#"
typedef void* H;
__declspec(dllimport) H __stdcall GetStdHandle(unsigned long);
__declspec(dllimport) int __stdcall WriteFile(H, const void*, unsigned long, unsigned long*, void*);
void __stdcall ExitProcess(unsigned int);   /* no dllimport: goes through the thunk */
static const char msg[] = "hello pe\n";
static int counter = 5;
int bss_arr[64];
void mainCRTStartup(void) {
    unsigned long n;
    for (int i = 0; i < 64; i++) bss_arr[i] = i;
    counter += bss_arr[63];
    WriteFile(GetStdHandle((unsigned long)-11), msg, sizeof msg - 1, &n, 0);
    ExitProcess(counter - 61);
}
"#;

fn kernel32() -> ImportLib {
    ImportLib {
        data: vec![],
        dll: "kernel32.dll".into(),
        symbols: ["GetStdHandle", "WriteFile", "ExitProcess", "Sleep"]
            .map(String::from)
            .to_vec(),
    }
}

fn compile_obj(zig: &Path, dir: &Path, name: &str, src: &str, extra: &[&str]) -> Input {
    let c = dir.join(format!("{name}.c"));
    let o = dir.join(format!("{name}.obj"));
    std::fs::write(&c, src).unwrap();
    let st = zig_cmd(zig)
        .current_dir(dir)
        .args([
            "cc",
            "-c",
            "-O1",
            "-target",
            "x86_64-windows-gnu",
            "-ffreestanding",
            "-nostdlib",
        ])
        .args(["-fno-stack-protector", "-fno-sanitize=undefined"])
        .args(extra)
        .arg("-o")
        .arg(&o)
        .arg(&c)
        .status()
        .unwrap();
    assert!(st.success(), "zig cc -c {name}");
    file_input(&o)
}

#[test]
fn freestanding_kernel32_only() {
    let Some(zig) = zig() else { return };
    let dir = tmp("free");
    let obj = compile_obj(&zig, &dir, "free", FREESTANDING, &[]);
    let exe = link_pe(&[obj], "mainCRTStartup", &[kernel32()]).unwrap();
    check_flags(&exe, 0x8664);
    let p = dir.join("free.exe");
    std::fs::write(&p, &exe).unwrap();
    assert_eq!(run(&p), ("hello pe\n".to_string(), String::new(), 7));
    let p = parse_pe(&exe);
    assert_ne!(p.dirs[1].0, 0, "import directory");
    assert_ne!(p.dirs[12].0, 0, "IAT directory");
}

/// An import library in the short format (what zig/llvm-dlltool make) read from an archive.
#[test]
fn short_import_archive() {
    let Some(zig) = zig() else { return };
    let dir = tmp("impar");
    let obj = compile_obj(&zig, &dir, "free", FREESTANDING, &[]);
    let (_, inputs) = zig_build(
        &zig,
        "x86_64-windows-gnu",
        &dir,
        &dir.join("free.c"),
        &[
            "-ffreestanding",
            "-nostdlib",
            "-lkernel32",
            "-Wl,--entry=mainCRTStartup",
        ],
    );
    let k32: Vec<Input> = inputs
        .into_iter()
        .filter(|i| i.name.ends_with("kernel32.lib"))
        .collect();
    assert_eq!(k32.len(), 1, "kernel32.lib among lld inputs");
    let mut all = vec![obj];
    all.extend(k32);
    let exe = link_pe(&all, "mainCRTStartup", &[]).unwrap();
    let p = dir.join("a.exe");
    std::fs::write(&p, &exe).unwrap();
    assert_eq!(run(&p), ("hello pe\n".to_string(), String::new(), 7));
}

const CRT_PRINTF: &str = r#"
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
static int cmp(const void* a, const void* b) { return *(const int*)a - *(const int*)b; }
int main(void) {
    int* v = malloc(100 * sizeof(int));
    for (int i = 0; i < 100; i++) v[i] = (i * 37) % 101;
    qsort(v, 100, sizeof(int), cmp);
    char buf[64];
    snprintf(buf, sizeof buf, "%d-%d-%.3f", v[0], v[99], 3.14159);
    printf("crt ok %s %zu\n", buf, strlen(buf));
    free(v);
    return 3;
}
"#;

/// The TLS template must start at the beginning of `.tls` (tlssup's `_tls_start`) and cover
/// all thread-local data; a wrong order here silently corrupts memory.
fn tls_size_and_alignment(exe: &[u8]) -> (u64, u32) {
    let p = parse_pe(exe);
    let u64_ = |o: usize| u64::from_le_bytes(exe[o..o + 8].try_into().unwrap());
    let u32_ = |o: usize| u32::from_le_bytes(exe[o..o + 4].try_into().unwrap());
    let pe = u32_(0x3C) as usize;
    let image_base = u64_(pe + 24 + 24);
    let st = pe + 24 + u16::from_le_bytes([exe[pe + 20], exe[pe + 21]]) as usize;
    let file_off = |rva: u32| {
        (0..p.sections.len())
            .map(|i| st + 40 * i)
            .find(|&h| u32_(h + 12) <= rva && rva < u32_(h + 12) + u32_(h + 16))
            .map(|h| (u32_(h + 20) + rva - u32_(h + 12)) as usize)
            .expect("rva in a section")
    };
    let tls = file_off(p.dirs[9].0);
    let (start, end) = (u64_(tls) - image_base, u64_(tls + 8) - image_base);
    let tls_sec = p
        .sections
        .iter()
        .position(|s| s == ".tls")
        .expect(".tls section");
    assert_eq!(
        start as u32,
        u32_(st + 40 * tls_sec + 12),
        "TLS template starts at .tls"
    );
    (end - start, u32_(tls + 36))
}

fn compare_with_zig(name: &str, src: &str, extra: &[&str]) {
    let Some(zig) = zig() else { return };
    for (triple, machine) in [
        ("x86_64-windows-gnu", 0x8664),
        ("aarch64-windows-gnu", 0xAA64),
    ] {
        compare_for_target(&zig, (triple, machine), name, src, extra);
    }
}

fn compare_for_target(
    zig: &Path,
    (triple, machine): (&str, u16),
    name: &str,
    src: &str,
    extra: &[&str],
) {
    let dir = tmp(&format!("{name}-{machine:x}"));
    let c = dir.join(format!("{name}.c"));
    std::fs::write(&c, src).unwrap();
    let (ref_exe, inputs) = zig_build(zig, triple, &dir, &c, extra);
    let exe = link_pe(&inputs, "mainCRTStartup", &[]).unwrap_or_else(|e| panic!("{e}"));
    check_flags(&exe, machine);
    check_relocs(&exe);
    let again = link_pe(&inputs, "mainCRTStartup", &[]).unwrap();
    assert!(exe == again, "linking twice must give identical bytes");
    let own = dir.join("own.exe");
    std::fs::write(&own, &exe).unwrap();
    let runs_here = machine == 0x8664 || cfg!(target_arch = "aarch64");
    if runs_here {
        let (a, b) = (run(&ref_exe), run(&own));
        assert_eq!(a, b, "own-linked EXE differs from lld-linked EXE");
        assert!(!a.0.is_empty());
    }
    let p = parse_pe(&exe);
    assert_ne!(p.dirs[3].0, 0, ".pdata (SEH unwind) directory");
    assert_ne!(p.dirs[9].0, 0, "TLS directory (mingw tlssup)");
    let ref_bytes = std::fs::read(&ref_exe).unwrap();
    assert_eq!(
        tls_size_and_alignment(&exe),
        tls_size_and_alignment(&ref_bytes),
        "TLS template as lld"
    );
    if src.contains("_Thread_local") {
        assert!(tls_size_and_alignment(&exe).0 >= 4);
    }
    eprintln!(
        "{name} {triple}: {} bytes (lld {}), run: {runs_here}",
        exe.len(),
        std::fs::metadata(&ref_exe).unwrap().len()
    );
}

const TLS_THREADS: &str = r#"
#include <stdio.h>
#include <windows.h>
static _Thread_local int big[256];
static _Thread_local int counter = 7;
static _Thread_local _Alignas(64) int padded = 3;
static int bad;
static DWORD WINAPI worker(LPVOID p) {
    int id = (int)(INT_PTR)p;
    for (int i = 0; i < 256; i++) big[i] = id * 1000 + i;
    counter += id;
    Sleep(20);
    for (int i = 0; i < 256; i++) if (big[i] != id * 1000 + i) bad++;
    if (counter != 7 + id) bad++;
    if (((INT_PTR)&padded & 63) || padded != 3) bad++;
    return 0;
}
int main(void) {
    HANDLE h[4];
    for (int i = 0; i < 4; i++) h[i] = CreateThread(0, 0, worker, (LPVOID)(INT_PTR)(i + 1), 0, 0);
    WaitForMultipleObjects(4, h, TRUE, INFINITE);
    printf("tls bad=%d main counter=%d big0=%d\n", bad, counter, big[0]);
    return bad;
}
"#;

#[test]
fn mingw_crt_thread_local_threads() {
    compare_with_zig("tls", TLS_THREADS, &[]);
}

#[test]
fn mingw_crt_printf_malloc() {
    compare_with_zig("crt", CRT_PRINTF, &[]);
}

fn fixture(name: &str) -> String {
    std::fs::read_to_string(
        Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("tests/pe_fixtures")
            .join(name),
    )
    .unwrap()
}

#[test]
fn dungeon_arithmetic() {
    compare_with_zig("arith", &fixture("arith.c"), &[]);
}

#[test]
fn dungeon_threads_and_tls() {
    compare_with_zig("threads", &fixture("threads.c"), &[]);
}

/// Infinite recursion: needs correct .pdata/.xdata (vectored handler + unwinder) and the 16 MB stack.
#[test]
fn dungeon_stack_overflow_panic() {
    compare_with_zig("stack", &fixture("stack.c"), &[]);
}

#[test]
fn dungeon_net_ws2_32() {
    compare_with_zig("net", &fixture("net.c"), &["-lws2_32"]);
}

#[test]
fn unresolved_symbol_is_a_clear_error() {
    let Some(zig) = zig() else { return };
    let dir = tmp("unres");
    let obj = compile_obj(&zig, &dir, "free", FREESTANDING, &[]);
    let e = link_pe(&[obj], "mainCRTStartup", &[]).unwrap_err();
    assert!(e.contains("unresolved") && e.contains("ExitProcess"), "{e}");
    let e = link_pe(
        &[Input {
            name: "x.o".into(),
            data: b"\x7fELF....................".to_vec(),
        }],
        "main",
        &[],
    )
    .unwrap_err();
    assert!(e.contains("COFF object"), "{e}");
}

const LIBRARY: &str = r#"
#include <stdio.h>
#include <stdlib.h>
#include <windows.h>
extern __declspec(dllimport) int host_number;
__declspec(dllimport) int host_adds(int a, int b);
static _Thread_local int calls = 5;
static int constructed;
static const char *names[] = { "zero", "one", "two" };
static void at_exit(void) { }
BOOL WINAPI DllMain(HINSTANCE self, DWORD why, LPVOID p) {
    if (why == DLL_PROCESS_ATTACH) { constructed = 40; atexit(at_exit); }
    return TRUE;
}
const char *name_of(int i) { calls++; return names[i]; }
int answer(void) { return constructed + host_adds(calls, host_number); }
"#;

const LIBRARY_HOST: &str = r#"
#include <stdio.h>
#include <windows.h>
__declspec(dllexport) int host_number = 100;
__declspec(dllexport) int host_adds(int a, int b) { return a + b; }
typedef const char *(*Name)(int);
typedef int (*Answer)(void);
static Answer answer;
static DWORD WINAPI other_thread(LPVOID p) { return (DWORD)answer(); }
int main(int argc, char **argv) {
    for (int round = 0; round < 3; round++) {
        HMODULE m = LoadLibraryA(argv[1]);
        if (!m) { printf("load failed %lu\n", GetLastError()); return 1; }
        Name name_of = (Name)(void *)GetProcAddress(m, "name_of");
        answer = (Answer)(void *)GetProcAddress(m, "answer");
        if (!name_of || !answer || GetProcAddress(m, "DllMain")) { printf("exports\n"); return 2; }
        printf("%s %s %d", name_of(0), name_of(2), answer());
        HANDLE t = CreateThread(0, 0, other_thread, 0, 0, 0);
        DWORD in_thread = 0;
        WaitForSingleObject(t, INFINITE);
        GetExitCodeThread(t, &in_thread);
        printf(" %lu %d\n", in_thread, FreeLibrary(m) != 0);
    }
    return 0;
}
"#;

#[test]
fn a_dll_loads_exports_and_imports_from_its_host() {
    let Some(zig) = zig() else { return };
    for (triple, machine) in [
        ("x86_64-windows-gnu", 0x8664),
        ("aarch64-windows-gnu", 0xAA64),
    ] {
        let dir = tmp(&format!("dll-{machine:x}"));
        std::fs::write(dir.join("host.c"), LIBRARY_HOST).unwrap();
        std::fs::write(dir.join("empty.c"), "").unwrap();
        std::fs::write(dir.join("library.c"), LIBRARY).unwrap();
        let build = |args: &[&str]| {
            let built = zig_cmd(&zig)
                .current_dir(&*dir)
                .args(["cc", "-O1", "-target", triple, "-fno-sanitize=undefined"])
                .args(args)
                .status();
            assert!(built.unwrap().success(), "{args:?}");
        };
        build(&["host.c", "-o", "host.exe"]);
        build(&["-c", "library.c", "-o", "library.obj"]);
        let (_, mut inputs) = zig_build(
            &zig,
            triple,
            &dir,
            &dir.join("empty.c"),
            &["-shared", "-Wl,-Brepro"],
        );
        inputs.push(file_input(&dir.join("library.obj")));
        let host = ImportLib {
            dll: "host.exe".into(),
            symbols: vec!["host_adds".into()],
            data: vec!["host_number".into()],
        };
        let library = |exports| dg_link::Dll {
            name: "library.dll",
            exports,
        };
        let hosts = [host];
        let link =
            |exports| dg_link::link_dll(&inputs, "DllMainCRTStartup", &hosts, library(exports));
        let dll = link(&["name_of", "answer"]).unwrap();
        check_flags(&dll, machine);
        check_relocs(&dll);
        assert!(dll == link(&["answer", "name_of"]).unwrap(), "same bytes");
        let missing = link(&["answer", "no_such_function"]).unwrap_err();
        assert!(missing.contains("no_such_function (export)"), "{missing}");
        let own = dir.join("library.dll");
        std::fs::write(&own, &dll).unwrap();
        if machine == 0x8664 || cfg!(target_arch = "aarch64") {
            let ran = Command::new(dir.join("host.exe"))
                .arg(&own)
                .output()
                .unwrap();
            let said = String::from_utf8_lossy(&ran.stdout).replace('\r', "");
            assert_eq!(said, "zero two 147 145 1\n".repeat(3));
            assert!(ran.status.success());
        }
    }
}

#[test]
fn data_of_a_dll_is_never_mistaken_for_a_function() {
    let Some(zig) = zig() else { return };
    let dir = tmp("dlldata");
    let source = "extern int host_number; int mainCRTStartup(void) { return host_number; }";
    let obj = compile_obj(&zig, &dir, "data", source, &["-mcmodel=small"]);
    let host = ImportLib {
        dll: "host.exe".into(),
        symbols: vec![],
        data: vec!["host_number".into()],
    };
    let refused = link_pe(&[obj], "mainCRTStartup", &[host]).unwrap_err();
    assert!(refused.contains("host_number"), "{refused}");
}
