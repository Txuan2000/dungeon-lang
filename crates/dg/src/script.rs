//! Build scripts written in Dungeon (spec S11): `[c-deps.x] script = "gen.dg"` / `[build] script`.
//! The script is compiled for the host with a restricted source check (only `import build`), the
//! injected module `build` (file ops checked at RUNTIME against `[permissions.<name>]`, the
//! checks are C code in a generated c-dep with the grants baked in) and run as a child process
//! with an empty environment plus the granted variables. No network API exists.

use crate::cdeps::{CDep, CEnv, Manifest, Perms, Resolved, Source};
use crate::{front, host_target, toolchain, Input};
use sha2::{Digest, Sha256};
use std::fs;
use std::path::{Path, PathBuf};

pub struct Job {
    name: String,
    root: PathBuf,
    script: String,
    src: String,
    perms: Perms,
    run: Vec<String>,
    os: String,
    limits: toolchain::Limits,
}

impl Job {
    pub fn new(
        name: &str,
        grant: &str,
        script: &str,
        root: &Path,
        m: &Manifest,
    ) -> Result<Job, String> {
        let perms =
            m.permissions.get(grant).cloned().ok_or_else(|| {
                format!("`{name}` có script nhưng thiếu [permissions.{grant}] (S11)")
            })?;
        let path = root.join(script);
        let src = fs::read_to_string(&path)
            .map_err(|e| format!("`{name}`: không đọc được script {}: {e}", path.display()))?;
        Ok(Job {
            name: name.to_string(),
            root: root.to_path_buf(),
            script: script.to_string(),
            src,
            perms,
            run: m.runs.get(grant).cloned().unwrap_or_default(),
            os: m.os.clone(),
            limits: m.limits.get(grant).copied().unwrap_or(toolchain::Limits {
                timeout_s: 60,
                memory_mb: 1024,
            }),
        })
    }
}

/// The module scripts import as `std.build` (or the legacy `build`). dg injects it as the user
/// module `build` and rewrites `import std.build` to it, so the front end needs no std entry.
const BUILD_DG: &str = r#"import c "dg_build.h" as b

@safe
fn read_text(path: str) -> str:
    unsafe:
        let p = b.dgb_read(path)
        if p.is_null():
            panic(b.dgb_error().to_str())
        return p.to_str()

@safe
fn write_text(path: str, text: str):
    unsafe:
        if b.dgb_write(path, text) != 0:
            panic(b.dgb_error().to_str())

@safe
fn list_dir(path: str) -> list[str]:
    var names: list[str] = []
    unsafe:
        let p = b.dgb_list(path)
        if p.is_null():
            panic(b.dgb_error().to_str())
        for name in p.to_str().split("\n"):
            if name != "":
                names.push(name)
    return names

@safe
fn env(name: str) -> str:
    unsafe:
        let p = b.dgb_env(name)
        if p.is_null():
            panic(b.dgb_error().to_str())
        return p.to_str()

@safe
fn args() -> list[str]:
    var out: list[str] = []
    unsafe:
        let n = b.dgb_argc().to_int()
        for i in range(0, n):
            out.push(b.dgb_arg(i.to_i32()).to_str())
    return out

@safe
fn run(cmd: str, args: list[str]) -> int:
    unsafe:
        for a in args:
            b.dgb_run_arg(a)
        if b.dgb_run(cmd) != 0:
            panic(b.dgb_error().to_str())
        return b.dgb_exit_code().to_int()
"#;

const BUILD_H: &str = "#ifndef DG_BUILD_H
#define DG_BUILD_H
const char* dgb_error(void);
const char* dgb_read(const char* path);
int dgb_write(const char* path, const char* data);
const char* dgb_list(const char* path);
const char* dgb_env(const char* name);
int dgb_argc(void);
const char* dgb_arg(int i);
void dgb_run_arg(const char* a);
int dgb_run(const char* cmd);
int dgb_exit_code(void);
#endif
";

/// The runtime checks. Paths are relative to the cwd (= the dep root): lexically normalized
/// (`.`/empty dropped, `..` pops, escaping the root is denied, absolute/`\`/`:` denied) and must
/// equal a grant or lie under it component-wise. Symlinks: see `no_symlinks`.
const BUILD_C: &str = r#"#define _POSIX_C_SOURCE 200809L /* strdup under -std=c11 */
#include "dg_build.h"
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#ifdef _WIN32
#include <windows.h>
#include <direct.h>
#define MKDIR(p) _mkdir(p)
#else
#include <dirent.h>
#include <sys/stat.h>
#include <sys/wait.h>
#include <errno.h>
#include <fcntl.h>
#include <spawn.h>
#include <unistd.h>
#define MKDIR(p) mkdir(p, 0777)
#endif
/*GRANTS*/
static char err[4096];
static char nbuf[4096];

static void deny(const char* what, const char* path, const char* const* g, const char* why) {
    size_t n = 0;
    n += snprintf(err, sizeof err, "quyền bị từ chối: %s `%s`", what, path);
    if (why) n += snprintf(err + n, sizeof err - n, " (%s)", why);
    else if (!g[0]) snprintf(err + n, sizeof err - n, " (chưa được cấp quyền)");
    else {
        n += snprintf(err + n, sizeof err - n, " (chỉ cho phép:");
        for (int i = 0; g[i] && n < sizeof err; i++) n += snprintf(err + n, sizeof err - n, " `%s`", g[i][0] ? g[i] : ".");
        if (n < sizeof err) snprintf(err + n, sizeof err - n, ")");
    }
}

const char* dgb_error(void) { return err; }

/* 0 = ok (normalized path in nbuf), -1 = denied (message in err). */
static int check(const char* what, const char* path, const char* const* g) {
    size_t n = strlen(path), len = 0, i = 0;
    if (n == 0 || n >= sizeof nbuf - 2) { deny(what, path, g, "đường dẫn rỗng hoặc quá dài"); return -1; }
    if (path[0] == '/' || strchr(path, '\\') || strchr(path, ':')) {
        deny(what, path, g, "phải là đường dẫn tương đối dùng `/`");
        return -1;
    }
    nbuf[0] = 0;
    while (i <= n) {
        size_t j = i;
        while (j < n && path[j] != '/') j++;
        size_t cl = j - i;
        if (cl == 0 || (cl == 1 && path[i] == '.')) {
        } else if (cl == 2 && path[i] == '.' && path[i + 1] == '.') {
            if (len == 0) { deny(what, path, g, "thoát khỏi thư mục gốc"); return -1; }
            while (len > 0 && nbuf[len - 1] != '/') len--;
            if (len > 0) len--;
            nbuf[len] = 0;
        } else {
            if (len) nbuf[len++] = '/';
            memcpy(nbuf + len, path + i, cl);
            len += cl;
            nbuf[len] = 0;
        }
        i = j + 1;
    }
    for (int k = 0; g[k]; k++) {
        size_t gl = strlen(g[k]);
        if (gl == 0 || strcmp(nbuf, g[k]) == 0 || (strncmp(nbuf, g[k], gl) == 0 && nbuf[gl] == '/')) return 0;
    }
    deny(what, path, g, 0);
    return -1;
}

const char* dgb_read(const char* path) {
    if (check("đọc", path, READ)) return 0;
    FILE* f = fopen(nbuf, "rb");
    if (!f) { snprintf(err, sizeof err, "không đọc được `%s`", path); return 0; }
    size_t cap = 4096, len = 0;
    char* buf = malloc(cap);
    size_t got;
    while (buf && (got = fread(buf + len, 1, cap - len - 1, f)) > 0) {
        len += got;
        if (cap - len < 2) { cap *= 2; buf = realloc(buf, cap); }
    }
    fclose(f);
    if (!buf) { snprintf(err, sizeof err, "hết bộ nhớ"); return 0; }
    buf[len] = 0;
    return buf;
}

int dgb_write(const char* path, const char* data) {
    if (check("ghi", path, WRITE)) return -1;
    if (nbuf[0] == 0) { deny("ghi", path, WRITE, "đây là thư mục gốc"); return -1; }
    for (char* p = nbuf; *p; p++)
        if (*p == '/') { *p = 0; MKDIR(nbuf); *p = '/'; }
    FILE* f = fopen(nbuf, "wb");
    if (!f || fputs(data, f) < 0 || fclose(f) != 0) { snprintf(err, sizeof err, "không ghi được `%s`", path); return -1; }
    return 0;
}

static int cmp(const void* a, const void* b) { return strcmp(*(char* const*)a, *(char* const*)b); }

const char* dgb_list(const char* path) {
    if (check("liệt kê", path, READ)) return 0;
    char** names = 0;
    size_t n = 0, total = 1;
#ifdef _WIN32
    char pat[4200];
    snprintf(pat, sizeof pat, "%s%s*", nbuf, nbuf[0] ? "/" : "");
    WIN32_FIND_DATAA fd;
    HANDLE h = FindFirstFileA(pat, &fd);
    if (h == INVALID_HANDLE_VALUE) { snprintf(err, sizeof err, "không liệt kê được `%s`", path); return 0; }
    do {
        const char* nm = fd.cFileName;
#else
    DIR* d = opendir(nbuf[0] ? nbuf : ".");
    if (!d) { snprintf(err, sizeof err, "không liệt kê được `%s`", path); return 0; }
    struct dirent* e;
    while ((e = readdir(d))) {
        const char* nm = e->d_name;
#endif
        if (strcmp(nm, ".") && strcmp(nm, "..")) {
            names = realloc(names, (n + 1) * sizeof *names);
            names[n++] = strdup(nm);
            total += strlen(nm) + 1;
        }
#ifdef _WIN32
    } while (FindNextFileA(h, &fd));
    FindClose(h);
#else
    }
    closedir(d);
#endif
    if (n) qsort(names, n, sizeof *names, cmp);
    char* out = malloc(total);
    out[0] = 0;
    for (size_t i = 0; i < n; i++) { strcat(out, names[i]); strcat(out, "\n"); free(names[i]); }
    free(names);
    return out;
}

const char* dgb_env(const char* name) {
    for (int i = 0; ENV[i]; i++)
        if (strcmp(ENV[i], name) == 0) { const char* v = getenv(name); return v ? v : ""; }
    deny("đọc biến môi trường", name, ENV, 0);
    return 0;
}

int dgb_argc(void) { int n = 0; while (ARGS[n]) n++; return n; }
const char* dgb_arg(int i) { return i >= 0 && i < dgb_argc() ? ARGS[i] : ""; }

/* build.run: only a command named in RUN (exact match against the bare name, no paths) starts, with no
   shell. The child inherits cwd and the restricted environment; its stdin is empty and its stdout goes
   to stderr like the script's own prints. Windows: PATH lookup skips the current directory and
   .bat/.cmd are refused (CreateProcess would start cmd.exe). */
static char** rargv;
static int rargc;
static int rcode;
void dgb_run_arg(const char* a) {
    rargv = realloc(rargv, ((size_t)rargc + 1) * sizeof *rargv);
    rargv[rargc++] = strdup(a);
}
static void run_clear(void) {
    for (int i = 0; i < rargc; i++) free(rargv[i]);
    free(rargv);
    rargv = 0;
    rargc = 0;
}
int dgb_exit_code(void) { return rcode; }
#ifdef _WIN32
static void quote(char** b, size_t* n, size_t* cap, const char* a, int sep) { /* MSVCRT argv rules, UTF-8 kept as is */
    size_t l = strlen(a);
    while (*n + 2 * l + 4 > *cap) { *cap = *cap ? *cap * 2 : 256; *b = realloc(*b, *cap); }
    int q = l == 0;
    for (size_t i = 0; i < l; i++) if (a[i] == ' ' || a[i] == '\t' || a[i] == '"') q = 1;
    char* o = *b + *n;
    if (sep) *o++ = ' ';
    if (!q) { memcpy(o, a, l); o += l; }
    else {
        size_t bs = 0;
        *o++ = '"';
        for (size_t i = 0; i < l; i++) {
            if (a[i] == '\\') { bs++; *o++ = '\\'; continue; }
            if (a[i] == '"') { for (size_t j = 0; j <= bs; j++) *o++ = '\\'; *o++ = '"'; bs = 0; continue; }
            bs = 0;
            *o++ = a[i];
        }
        for (size_t j = 0; j < bs; j++) *o++ = '\\';
        *o++ = '"';
    }
    *n = (size_t)(o - *b);
}
static wchar_t* widen(const char* s) {
    int k = MultiByteToWideChar(CP_UTF8, MB_ERR_INVALID_CHARS, s, -1, 0, 0);
    if (k <= 0) return 0;
    wchar_t* w = malloc((size_t)k * sizeof *w);
    MultiByteToWideChar(CP_UTF8, MB_ERR_INVALID_CHARS, s, -1, w, k);
    return w;
}
static int is_file(const char* p) {
    DWORD a = GetFileAttributesA(p);
    return a != INVALID_FILE_ATTRIBUTES && !(a & FILE_ATTRIBUTE_DIRECTORY);
}
int dgb_run(const char* cmd) {
    int g = 0;
    for (int i = 0; RUN[i]; i++) if (strcmp(cmd, RUN[i]) == 0) g = 1;
    if (!g) { deny("chạy", cmd, RUN, 0); run_clear(); return -1; }
    size_t cl = strlen(cmd);
    int ext = cl > 4 && (_stricmp(cmd + cl - 4, ".exe") == 0 || _stricmp(cmd + cl - 4, ".com") == 0);
    if (cl > 4 && (_stricmp(cmd + cl - 4, ".bat") == 0 || _stricmp(cmd + cl - 4, ".cmd") == 0)) {
        snprintf(err, sizeof err, "không chạy .bat/.cmd `%s` (sẽ qua cmd.exe)", cmd);
        run_clear();
        return -1;
    }
    char exe[4096] = "";
    const char* d = getenv("PATH");
    while (d && *d && !exe[0]) {
        const char* e = strchr(d, ';');
        size_t dl = e ? (size_t)(e - d) : strlen(d);
        if (dl > 0 && dl + cl + 8 < sizeof exe) {
            char f[4096];
            snprintf(f, sizeof f, "%.*s%s%s%s", (int)dl, d, d[dl - 1] == '\\' || d[dl - 1] == '/' ? "" : "\\", cmd, ext ? "" : ".exe");
            if (is_file(f)) strcpy(exe, f);
        }
        d = e ? e + 1 : 0;
    }
    if (!exe[0]) { snprintf(err, sizeof err, "không tìm thấy lệnh `%s` trong PATH", cmd); run_clear(); return -1; }
    char* line = 0;
    size_t n = 0, cap = 0;
    quote(&line, &n, &cap, exe, 0);
    for (int i = 0; i < rargc; i++) quote(&line, &n, &cap, rargv[i], 1);
    line[n] = 0;
    wchar_t* wl = widen(line);
    wchar_t* we = widen(exe);
    free(line);
    run_clear();
    if (!wl || !we) { snprintf(err, sizeof err, "tham số của `%s` không phải UTF-8 hợp lệ", cmd); return -1; }
    SECURITY_ATTRIBUTES sa = { sizeof sa, 0, TRUE };
    HANDLE in = CreateFileA("NUL", GENERIC_READ, FILE_SHARE_READ | FILE_SHARE_WRITE, &sa, OPEN_EXISTING, 0, 0);
    STARTUPINFOW si;
    PROCESS_INFORMATION pi;
    memset(&si, 0, sizeof si);
    si.cb = sizeof si;
    si.dwFlags = STARTF_USESTDHANDLES;
    si.hStdInput = in;
    si.hStdOutput = si.hStdError = GetStdHandle(STD_ERROR_HANDLE);
    fflush(stdout);
    fflush(stderr);
    BOOL ok = CreateProcessW(we, wl, 0, 0, TRUE, 0, 0, 0, &si, &pi);
    free(wl);
    free(we);
    if (in != INVALID_HANDLE_VALUE) CloseHandle(in);
    if (!ok) { snprintf(err, sizeof err, "không chạy được `%s` (mã lỗi %lu)", cmd, GetLastError()); return -1; }
    WaitForSingleObject(pi.hProcess, INFINITE);
    DWORD ec = 1;
    GetExitCodeProcess(pi.hProcess, &ec);
    rcode = (int)ec;
    CloseHandle(pi.hThread);
    CloseHandle(pi.hProcess);
    return 0;
}
#else
extern char** environ;
int dgb_run(const char* cmd) {
    int g = 0;
    for (int i = 0; RUN[i]; i++) if (strcmp(cmd, RUN[i]) == 0) g = 1;
    if (!g) { deny("chạy", cmd, RUN, 0); run_clear(); return -1; }
    char** argv = malloc(((size_t)rargc + 2) * sizeof *argv);
    argv[0] = (char*)cmd;
    for (int i = 0; i < rargc; i++) argv[i + 1] = rargv[i];
    argv[rargc + 1] = 0;
    posix_spawn_file_actions_t fa;
    posix_spawn_file_actions_init(&fa);
    posix_spawn_file_actions_addopen(&fa, 0, "/dev/null", O_RDONLY, 0);
    posix_spawn_file_actions_adddup2(&fa, 2, 1);
    fflush(stdout);
    fflush(stderr);
    pid_t pid;
    int rc = posix_spawnp(&pid, cmd, &fa, 0, argv, environ);
    posix_spawn_file_actions_destroy(&fa);
    free(argv);
    run_clear();
    if (rc != 0) { snprintf(err, sizeof err, "không chạy được `%s`: %s", cmd, strerror(rc)); return -1; }
    int st = 0;
    while (waitpid(pid, &st, 0) < 0 && errno == EINTR) {}
    rcode = WIFEXITED(st) ? WEXITSTATUS(st) : 128 + WTERMSIG(st);
    return 0;
}
#endif
"#;

fn c_str(s: &str) -> String {
    let mut o = String::from("\"");
    for b in s.bytes() {
        if b.is_ascii_alphanumeric() || b"_./-".contains(&b) {
            o.push(b as char);
        } else {
            o.push_str(&format!("\\{b:03o}"));
        }
    }
    o + "\""
}

/// Grant as the C code compares it: `.`/`./x` forms normalized, "" = the whole root.
fn norm_grant(g: &str) -> String {
    g.split('/')
        .filter(|c| !c.is_empty() && *c != ".")
        .collect::<Vec<_>>()
        .join("/")
}

fn c_array(name: &str, items: &[String]) -> String {
    let body: String = items.iter().map(|i| format!("{}, ", c_str(i))).collect();
    format!("static const char* const {name}[] = {{{body}0}};\n")
}

/// (dg_build.h, dg_build.c) with the grants and the script args baked in.
#[cfg(test)]
pub fn generate(p: &Perms, args: &[String]) -> (String, String) {
    generate_with_run(p, &[], args)
}

/// `generate` plus the `run = [...]` grants (bare command names) of the script.
pub fn generate_with_run(p: &Perms, run: &[String], args: &[String]) -> (String, String) {
    let norm = |l: &[String]| l.iter().map(|g| norm_grant(g)).collect::<Vec<_>>();
    let grants = c_array("READ", &norm(&p.read))
        + &c_array("WRITE", &norm(&p.write))
        + &c_array("ENV", &p.env)
        + &c_array("RUN", run)
        + &c_array("ARGS", args);
    (BUILD_H.to_string(), BUILD_C.replace("/*GRANTS*/", &grants))
}

fn tokens(line: &str) -> Vec<String> {
    let (mut out, mut cur) = (vec![], String::new());
    let mut chars = line.chars();
    while let Some(c) = chars.next() {
        if c.is_alphanumeric() || c == '_' || c == '.' {
            cur.push(c);
            continue;
        }
        if !cur.is_empty() {
            out.push(std::mem::take(&mut cur));
        }
        match c {
            '#' => break,
            '"' => {
                while let Some(s) = chars.next() {
                    match s {
                        '\\' => {
                            chars.next();
                        }
                        '"' => break,
                        _ => {}
                    }
                }
            }
            _ => {}
        }
    }
    if !cur.is_empty() {
        out.push(cur);
    }
    out
}

/// S11: a script may only `import build`: no `import c`, `unsafe:`, `std.*` (fs/thread/...),
/// `@extern`, `@export_python`. Conservative token check (a false positive is a refusal).
#[cfg(test)]
pub fn check_restricted(src: &str) -> Result<(), String> {
    check_restricted_with(src, &|_| false)
}

/// `check_restricted` that also accepts `import <name>` when `sibling(name)` (a `.dg` file next
/// to the script, which is checked by the same rules).
fn check_restricted_with(src: &str, sibling: &dyn Fn(&str) -> bool) -> Result<(), String> {
    for (i, line) in src.lines().enumerate() {
        let t = tokens(line);
        for (k, w) in t.iter().enumerate() {
            let bad = match w.as_str() {
                "unsafe" => Some("khối `unsafe:`"),
                "extern" | "export_python" | "c_type" | "c_partial" => {
                    Some("thuộc tính `@extern`/`@export_python`/`@c_type`")
                }
                "import"
                    if !t
                        .get(k + 1)
                        .is_some_and(|n| matches!(n.as_str(), "build" | "std.build") || sibling(n))
                        || t.len() > k + 2 && t[k + 2] != "as" =>
                {
                    Some("`import` khác `import std.build` hoặc file .dg cùng thư mục (không có `import c`, `std.*` khác)")
                }
                _ => None,
            };
            if let Some(what) = bad {
                return Err(format!(
                    "script build bị hạn chế (S11): dòng {}: không được dùng {what}",
                    i + 1
                ));
            }
        }
    }
    Ok(())
}

/// A script can create files but no symlinks, so refusing symlinks that already exist under a
/// granted dir (or on the way to it) closes symlink escapes.
fn no_symlinks(root: &Path, grants: &[String]) -> Result<(), String> {
    fn walk(p: &Path) -> Result<(), String> {
        let Ok(m) = fs::symlink_metadata(p) else {
            return Ok(()); // does not exist yet
        };
        if m.file_type().is_symlink() {
            return Err(format!(
                "script build bị từ chối (S11): `{}` là symlink trong vùng được cấp quyền",
                p.display()
            ));
        }
        if m.is_dir() {
            let rd = fs::read_dir(p).map_err(|e| format!("không đọc được {}: {e}", p.display()))?;
            for e in rd {
                walk(&e.map_err(|e| e.to_string())?.path())?;
            }
        }
        Ok(())
    }
    for g in grants {
        let mut p = root.to_path_buf();
        for c in norm_grant(g).split('/').filter(|c| !c.is_empty()) {
            p.push(c);
            if fs::symlink_metadata(&p).is_ok_and(|m| m.file_type().is_symlink()) {
                walk(&p)?;
            }
        }
        walk(&p)?;
    }
    Ok(())
}

/// A module name a script may import from its own dir: plain `a.b` segments, not shadowing
/// `std`, `c`, `prelude`, the injected `build` or the scratch `script` file.
fn sibling_name(n: &str) -> bool {
    let ok = |s: &str| {
        s.starts_with(|c: char| c.is_ascii_alphabetic() || c == '_')
            && s.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
    };
    n.split('.').all(ok)
        && !matches!(
            n.split('.').next(),
            Some("std" | "c" | "prelude" | "build" | "script")
        )
}

/// `import <name>` targets of a source (token view, like `check_restricted`).
fn import_names(src: &str) -> Vec<String> {
    let mut out = vec![];
    for line in src.lines() {
        let t = tokens(line);
        if let Some(k) = t.iter().position(|w| w == "import") {
            if let Some(n) = t.get(k + 1) {
                out.push(n.clone());
            }
        }
    }
    out
}

/// The script plus the sibling `.dg` files it imports (transitively) from its own dir, every
/// one under the restricted rules: `(module name, source)`, main first (name "").
fn gather(job: &Job) -> Result<Vec<(String, String)>, String> {
    let dir = Path::new(&job.script)
        .parent()
        .map(|p| job.root.join(p))
        .unwrap_or_else(|| job.root.clone());
    let mut all = vec![(String::new(), job.src.clone())];
    let mut i = 0;
    while i < all.len() {
        let (owner, src) = (all[i].0.clone(), all[i].1.clone());
        check_restricted_with(&src, &sibling_name).map_err(|e| {
            let file = if owner.is_empty() {
                job.script.clone()
            } else {
                format!("{}.dg", owner.replace('.', "/"))
            };
            format!("{} ({file}): {e}", job.name)
        })?;
        i += 1;
        for n in import_names(&src) {
            if !sibling_name(&n) || all.iter().any(|(m, _)| *m == n) {
                continue;
            }
            let path = dir.join(crate::source::file_name(&dir, &n.replace('.', "/")));
            let text = fs::read_to_string(&path).map_err(|e| {
                format!(
                    "{}: không đọc được module `{n}` của script ({}): {e}",
                    job.name,
                    path.display()
                )
            })?;
            all.push((n, text));
        }
    }
    Ok(all)
}

/// `import std.build` -> `import build` (the module dg injects), same line, nothing else touched.
fn inject_build(src: &str) -> String {
    let mut out = String::with_capacity(src.len());
    for line in src.split_inclusive('\n') {
        let t = tokens(line);
        match t.iter().position(|w| w == "import") {
            Some(k) if t.get(k + 1).map(String::as_str) == Some("std.build") => {
                out.push_str(&line.replacen("std.build", "build", 1))
            }
            _ => out.push_str(line),
        }
    }
    out
}

/// Compiles and runs the script. Output goes to stderr; non-zero exit (incl. a denied
/// operation) fails the build; exceeding the time or memory limit kills it with a clear error.
pub fn run(job: &Job) -> Result<(), String> {
    let sources = gather(job)?;
    let all: Vec<String> = job
        .perms
        .read
        .iter()
        .chain(&job.perms.write)
        .cloned()
        .collect();
    no_symlinks(&job.root, &all)?;
    let args = vec![job.os.clone()];
    let (h, c) = generate_with_run(&job.perms, &job.run, &args);
    let mut key_in = vec![job.src.clone(), h.clone(), c.clone(), job.os.clone()];
    for (n, s) in &sources[1..] {
        key_in.push(format!("{n}\0{s}"));
    }
    let key = toolchain::hex(&Sha256::digest(key_in.join("\0")));
    let dir = std::path::absolute(toolchain::script_dir(&key)?).map_err(|e| e.to_string())?;
    let w = |name: &str, text: &str| {
        let p = dir.join(name);
        if let Some(parent) = p.parent() {
            fs::create_dir_all(parent).map_err(|e| format!("không tạo được {name}: {e}"))?;
        }
        fs::write(p, text).map_err(|e| format!("không ghi được {name}: {e}"))
    };
    let main_src = inject_build(&job.src);
    w("script.dg", &main_src)?;
    for (n, s) in &sources[1..] {
        w(&format!("{}.dg", n.replace('.', "/")), &inject_build(s))?;
    }
    w("build.dg", BUILD_DG)?;
    w("dg_build.h", &h)?;
    w("dg_build.c", &c)?;
    let target = host_target()?;
    let input = Input {
        name: dir.join("script.dg").display().to_string(),
        src: main_src,
        stem: "script".into(),
        base: dir.clone(),
        root: dir.clone(),
        manifest: None,
    };
    let helper = Resolved {
        dep: CDep {
            name: "dg_build".into(),
            source: Source::Path(String::new()),
            include: vec![".".into()],
            host_flags: vec![],
            sources: vec!["dg_build.c".into()],
            defines: vec![],
            libs: vec![],
            script: None,
            cargo: false,
        },
        root: dir.clone(),
        id: key.clone(),
        build_dir: dir.clone(),
    };
    let deps = [helper];
    let mut env = CEnv::new(&dir, &deps);
    let (fe, _) = front(
        &input,
        target,
        &env,
        &[],
        dg_front::Mode::Normal,
        crate::Asked::default(),
    )
    .map_err(|e| {
        e.unwrap_or_else(|| {
            format!(
                "script `{}` của `{}` không biên dịch được",
                job.script, job.name
            )
        })
    })?;
    let mut objects = toolchain::build_objects(&deps, target, false)?;
    crate::cpp::add_wrappers(&mut env, &mut objects, &fe.program, target, false)?;
    let ext = if target.os == "windows" { ".exe" } else { "" };
    let exe = dir.join(format!("script{ext}"));
    toolchain::compile_c(
        &dg_cgen::emit_c_debug(&fe.program),
        &exe,
        target,
        false,
        &env,
        &objects,
    )?;
    eprintln!("chạy script build `{}` của `{}`", job.script, job.name);
    let r = toolchain::run_script_limited(
        &exe,
        &job.root,
        &args,
        &job.perms.env,
        &[("TARGET_OS", &job.os)],
        job.limits,
    )?;
    eprint!("{}{}", r.out, r.err);
    let (name, script, lim) = (&job.name, &job.script, job.limits);
    if r.timed_out {
        return Err(format!(
            "script build `{script}` của `{name}` bị dừng: vượt quá thời gian {} giây (`timeout` trong [permissions.{name}])",
            lim.timeout_s
        ));
    }
    if r.code != 0 && lim.memory_mb > 0 && r.err.contains("hết bộ nhớ") {
        return Err(format!(
            "script build `{script}` của `{name}` bị dừng: vượt giới hạn bộ nhớ {} MB (`memory` trong [permissions.{name}])",
            lim.memory_mb
        ));
    }
    if r.code != 0 {
        return Err(format!(
            "script build `{script}` của `{name}` thất bại (mã {})",
            r.code
        ));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn restricted_source() {
        let ok = "import build\n\nfn main():\n    # unsafe in a comment\n    build.write_text(\"a\", \"unsafe: import c\")\n";
        assert!(check_restricted(ok).is_ok());
        assert!(check_restricted("import build as b\n").is_ok());
        for bad in [
            "import c \"stdio.h\"\n",
            "import std.fs\n",
            "import std.thread\n",
            "import build.x\n",
            "import other\n",
            "fn f():\n    unsafe:\n        pass\n",
            "@extern(\"system\")\nfn s(c: str) -> int\n",
            "@export_python\nfn f():\n    pass\n",
            "when os == \"linux\":\n    import c \"x.h\"\n",
        ] {
            assert!(check_restricted(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn grants_are_normalized_and_escaped() {
        assert_eq!(norm_grant("./a//b/."), "a/b");
        assert_eq!(norm_grant("."), "");
        assert_eq!(c_str("a\"b"), "\"a\\042b\"");
        let (_, c) = generate(
            &Perms {
                read: vec!["./src".into()],
                write: vec![],
                env: vec!["X".into()],
            },
            &["linux".into()],
        );
        assert!(c.contains("READ[] = {\"src\", 0}") && c.contains("WRITE[] = {0}"));
    }

    /// Runs the generated C checks natively (needs zig, like the other toolchain tests).
    #[test]
    fn runtime_permission_checks() {
        let tmp = std::env::temp_dir().join(format!("dg-perm-{}", std::process::id()));
        let _ = fs::remove_dir_all(&tmp);
        fs::create_dir_all(tmp.join("src")).unwrap();
        fs::create_dir_all(tmp.join("gen")).unwrap();
        fs::write(tmp.join("src/a.txt"), "hello").unwrap();
        fs::write(tmp.join("src/b.txt"), "b").unwrap();
        fs::write(tmp.join("secret.txt"), "s").unwrap();
        let (h, c) = generate(
            &Perms {
                read: vec!["src".into()],
                write: vec!["gen".into()],
                env: vec!["TARGET_OS".into()],
            },
            &["linux".into()],
        );
        let (h0, c0) = generate(&Perms::default(), &[]);
        let harness = r##"
#define ASSERT(x) do { if (!(x)) { printf("FAIL line %d: %s | %s\n", __LINE__, #x, dgb_error()); return 1; } } while (0)
int main(void) {
    ASSERT(dgb_read("src/a.txt") && !strcmp(dgb_read("src/a.txt"), "hello"));
    ASSERT(dgb_read("./src//a.txt") && dgb_read("src/../src/a.txt") && dgb_read("src/./x/../a.txt"));
    const char* bad[] = {"secret.txt", "src/../secret.txt", "../x", "src/../../x", "/etc/passwd", "C:x",
                         "src\\a.txt", "", "srcx/a.txt", "gen/x", ".", "..", 0};
    for (int i = 0; bad[i]; i++) { ASSERT(!dgb_read(bad[i])); ASSERT(DENIED()); }
    ASSERT(!strcmp(dgb_list("src"), "a.txt\nb.txt\n"));
    ASSERT(!dgb_list(".") && DENIED());
    ASSERT(dgb_write("gen/out.h", "#define X 1\n") == 0);
    ASSERT(dgb_write("gen/sub/deep/f.txt", "d") == 0);
    ASSERT(dgb_write("gen/../gen/g.txt", "d") == 0);
    const char* wbad[] = {"src/a.txt", "genx/a", "gen/../src/a.txt", "../gen/x", "/tmp/x", ".", "secret.txt", 0};
    for (int i = 0; wbad[i]; i++) { ASSERT(dgb_write(wbad[i], "x") != 0); ASSERT(DENIED()); }
    ASSERT(dgb_env("TARGET_OS") != 0 && !strcmp(dgb_env("TARGET_OS"), "linux"));
    ASSERT(dgb_write("gen", "x") != 0);
    ASSERT(!dgb_env("HOME") && DENIED());
    ASSERT(dgb_argc() == 1 && !strcmp(dgb_arg(0), "linux"));
    return 0;
}
"##;
        let harness0 = r##"
int main(void) {
    ASSERT0(!dgb_read("a") && DENIED());
    ASSERT0(dgb_write("a", "x") != 0 && DENIED());
    ASSERT0(!dgb_list(".") && DENIED());
    ASSERT0(!dgb_env("PATH") && DENIED());
    ASSERT0(dgb_argc() == 0);
    return 0;
}
"##;
        let host = host_target().unwrap();
        let exe = if host.os == "windows" { ".exe" } else { "" };
        for (name, c, harness) in [("granted", c, harness), ("empty", c0, harness0)] {
            let _ = (&h, &h0);
            let dir = tmp.join(name);
            fs::create_dir_all(&dir).unwrap();
            fs::write(
                dir.join("dg_build.h"),
                if name == "empty" { &h0 } else { &h },
            )
            .unwrap();
            let pre = "#include <stdio.h>\n#define ASSERT0(x) do { if (!(x)) { printf(\"FAIL line %d: %s | %s\\n\", __LINE__, #x, dgb_error()); return 1; } } while (0)\n#define DENIED() (strstr(dgb_error(), \"quy\") != 0)
";
            let src = format!("{c}{pre}{harness}");
            let out = dir.join(format!("t{exe}"));
            let env = CEnv::new(&dir, &[]);
            toolchain::compile_c(&src, &out, host, false, &env, &[]).unwrap();
            let (code, stdout, stderr) = toolchain::run_script(
                &out,
                &tmp,
                &["linux".into()],
                &["TARGET_OS".into()],
                &[("TARGET_OS", "linux")],
            )
            .unwrap();
            assert_eq!(code, 0, "{name}: {stdout}{stderr}");
        }
        assert_eq!(
            fs::read_to_string(tmp.join("gen/out.h")).unwrap(),
            "#define X 1\n"
        );
        assert_eq!(
            fs::read_to_string(tmp.join("gen/sub/deep/f.txt")).unwrap(),
            "d"
        );
        assert_eq!(fs::read_to_string(tmp.join("src/a.txt")).unwrap(), "hello");
        let _ = fs::remove_dir_all(&tmp);
    }
}

#[cfg(test)]
mod l2b_tests {
    use super::*;

    #[test]
    fn std_build_and_siblings_in_source_check() {
        assert!(check_restricted("import std.build\nimport std.build as b\n").is_ok());
        assert!(check_restricted("import std.fs\n").is_err());
        assert!(check_restricted("import helper\n").is_err());
        assert!(check_restricted_with("import helper\n", &sibling_name).is_ok());
        assert!(check_restricted_with("import c \"x.h\"\n", &sibling_name).is_err());
        assert!(check_restricted_with("import std.thread\n", &sibling_name).is_err());
        for n in [
            "std.fs", "c", "build", "build.x", "script", "..x", "a..b", "",
        ] {
            assert!(!sibling_name(n), "{n}");
        }
        assert!(sibling_name("util.nums"));
        assert_eq!(
            inject_build("import std.build as b\nlet s = \"import std.build\"\n"),
            "import build as b\nlet s = \"import std.build\"\n"
        );
    }

    #[test]
    fn time_and_memory_limits_kill() {
        let host = host_target().unwrap();
        let tmp = std::env::temp_dir().join(format!("dg-lim-{}", std::process::id()));
        let _ = fs::remove_dir_all(&tmp);
        fs::create_dir_all(&tmp).unwrap();
        let exe = if host.os == "windows" { ".exe" } else { "" };
        let env = CEnv::new(&tmp, &[]);
        let spin = "int main(void) { volatile unsigned long i = 0; for (;;) i++; }\n";
        let hog = "#include <stdio.h>\n#include <stdlib.h>\n#include <string.h>\nint main(void) { for (int i = 0; i < 64; i++) { char* p = malloc(16u << 20); if (!p) { fputs(\"hết bộ nhớ\", stderr); return 101; } memset(p, 1, 16u << 20); } return 0; }\n";
        let lim = |t, m| toolchain::Limits {
            timeout_s: t,
            memory_mb: m,
        };
        let build = |name: &str, src: &str| {
            let out = tmp.join(format!("{name}{exe}"));
            toolchain::compile_c(src, &out, host, false, &env, &[]).unwrap();
            out
        };
        let run = |name: &str, src: &str, l| {
            let out = build(name, src);
            toolchain::run_script_limited(&out, &tmp, &[], &[], &[], l).unwrap()
        };
        // time only the run: a cold zig cache on CI makes the compile alone take tens of seconds
        let spin_exe = build("spin", spin);
        let t0 = std::time::Instant::now();
        let r = toolchain::run_script_limited(&spin_exe, &tmp, &[], &[], &[], lim(1, 0)).unwrap();
        assert!(r.timed_out && r.code != 0);
        assert!(t0.elapsed().as_secs() < 30);
        let r = run("hog", hog, lim(0, 64));
        assert!(!r.timed_out && r.code != 0, "{}{}", r.out, r.err);
        let r = run("hog", hog, lim(0, 0));
        assert_eq!(r.code, 0);
        let _ = fs::remove_dir_all(&tmp);
    }

    #[test]
    fn what_a_script_started_dies_with_it() {
        let host = host_target().unwrap();
        let tmp = std::env::temp_dir().join(format!("dg-group-{}", std::process::id()));
        let _ = fs::remove_dir_all(&tmp);
        fs::create_dir_all(&tmp).unwrap();
        let src = r##"#include <stdio.h>
#include <string.h>
#ifdef _WIN32
#include <windows.h>
#include <process.h>
#define start(self) _spawnl(_P_NOWAIT, self, "child", "child", (char*)0)
#define nap(ms) Sleep(ms)
#else
#include <poll.h>
#include <unistd.h>
#define start(self) do { if (fork() == 0) { execl(self, self, "child", (char*)0); _exit(1); } } while (0)
#define nap(ms) poll(0, 0, ms)
#endif
int main(int argc, char** argv) {
    if (strcmp(argv[argc - 1], "child") == 0) {
        fclose(fopen("started", "w"));
        nap(3000);
        fclose(fopen("survived", "w"));
        return 0;
    }
    start(argv[0]);
    for (FILE* f = 0; !f; nap(10)) f = fopen("started", "r");
    if (argc > 1) nap(60000);
    return 0;
}
"##;
        let out = tmp.join(if host.os == "windows" { "s.exe" } else { "s" });
        toolchain::compile_c(src, &out, host, false, &CEnv::new(&tmp, &[]), &[]).unwrap();
        let limits = toolchain::Limits {
            timeout_s: 2,
            memory_mb: 0,
        };
        for args in [vec!["wait".to_string()], vec![]] {
            let _ = fs::remove_file(tmp.join("started"));
            let r = toolchain::run_script_limited(&out, &tmp, &args, &[], &[], limits).unwrap();
            assert_eq!(r.timed_out, !args.is_empty(), "{}", r.err);
            assert!(tmp.join("started").exists());
            std::thread::sleep(std::time::Duration::from_millis(3500));
            assert!(!tmp.join("survived").exists(), "{args:?}");
        }
        let _ = fs::remove_dir_all(&tmp);
    }
}

#[cfg(test)]
mod run_tests {
    use super::*;

    /// `build.run` natively (needs zig): exit code, verbatim arguments (quoting), the `run` grant,
    /// no paths, args cleared after a call. The child is a tiny C program found through PATH.
    #[test]
    fn run_permission_and_arguments() {
        let tmp = std::env::temp_dir().join(format!("dg-run-{}", std::process::id()));
        fs::create_dir_all(&tmp).unwrap();
        let host = host_target().unwrap();
        let exe = if host.os == "windows" { ".exe" } else { "" };
        let env = CEnv::new(&tmp, &[]);
        let echo = r##"#include <stdio.h>
#include <stdlib.h>
int main(int argc, char** argv) {
    for (int i = 1; i < argc; i++) printf("[%s]\n", argv[i]);
    fflush(stdout);
    return argc > 1 ? atoi(argv[1]) : 0;
}
"##;
        toolchain::compile_c(
            echo,
            &tmp.join(format!("dgecho{exe}")),
            host,
            false,
            &env,
            &[],
        )
        .unwrap();
        let (h, c) =
            generate_with_run(&Perms::default(), &["dgecho".into(), "missing".into()], &[]);
        fs::write(tmp.join("dg_build.h"), &h).unwrap();
        let harness = r##"
#define FAIL(n) do { printf("FAIL %d: %s\n", n, dgb_error()); return n; } while (0)
int main(void) {
    const char* a[] = {"5", "a b", "q\"x", "t\\", "", "u\\\\v", "e\\\"f", "tab\there", 0};
    for (int i = 0; a[i]; i++) dgb_run_arg(a[i]);
    if (dgb_run("dgecho") != 0) FAIL(1);
    if (dgb_exit_code() != 5) FAIL(2);
    dgb_run_arg("9");
    if (dgb_run("dgecho") != 0 || dgb_exit_code() != 9) FAIL(3);
    dgb_run_arg("1");
    if (dgb_run("other") == 0 || !strstr(dgb_error(), "quy") || !strstr(dgb_error(), "`dgecho`")) FAIL(4);
    dgb_run_arg("1");
    if (dgb_run("../dgecho") == 0 || !strstr(dgb_error(), "quy")) FAIL(5);
    if (dgb_run("dgecho.exe") == 0 || !strstr(dgb_error(), "quy")) FAIL(6);
    if (dgb_run("missing") == 0 || strstr(dgb_error(), "quy")) FAIL(7);
    if (dgb_run("dgecho") != 0 || dgb_exit_code() != 0) FAIL(8); /* no leftover args from the denied calls */
    return 0;
}
"##;
        let pre = "#include <stdio.h>\n";
        let out = tmp.join(format!("harness{exe}"));
        let src = format!("{c}{pre}{harness}");
        toolchain::compile_c(&src, &out, host, false, &env, &[]).unwrap();
        let path = tmp.display().to_string();
        let (code, stdout, stderr) = toolchain::run_script(
            &out,
            &tmp,
            &[],
            &["PATH".into()],
            &[("PATH", path.as_str())],
        )
        .unwrap();
        assert_eq!(code, 0, "{stdout}{stderr}");
        let want = "[5]\n[a b]\n[q\"x]\n[t\\]\n[]\n[u\\\\v]\n[e\\\"f]\n[tab\there]\n[9]\n";
        assert_eq!(
            stderr.replace('\r', ""),
            want,
            "child output goes to stderr"
        );
        assert_eq!(stdout, "");
        // the POSIX branch of the generated C must also compile (cross, not run)
        for name in ["linux-x64", "linux-x64-gnu", "macos-arm64"] {
            let t = crate::TARGETS.iter().find(|t| t.name == name).unwrap();
            toolchain::compile_c(
                &src,
                &tmp.join(format!("cross-{name}")),
                t,
                false,
                &env,
                &[],
            )
            .unwrap();
        }
    }
}
