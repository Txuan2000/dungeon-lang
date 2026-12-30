//! `dg` CLI. All host access (processes, env, network, home dir) lives in `toolchain.rs`.

#![deny(unsafe_code)] // only `toolchain.rs` (Win32 job objects / handles) may opt out

mod add;
mod bundled;
mod cache;
mod cdeps;
mod cpp;
mod doc;
mod inspect;
mod lsp;
mod pkg;
mod publish;
mod python;
mod registry;
mod release;
mod rust_crate;
mod rust_dep;
mod script;
mod setup;
mod source;
mod submit;
#[allow(unsafe_code)]
mod toolchain;
mod verify;

use cdeps::{valid_name, CEnv, Manifest, Resolved};
use dg_ast::{Diag, Severity, SourceMap};
use std::path::{Path, PathBuf};
use std::process::ExitCode;

pub struct Target {
    pub name: &'static str,
    pub triple: &'static str,
    pub os: &'static str,
    pub arch: &'static str,
}

pub const TARGETS: &[Target] = &[
    Target {
        name: "linux-x64",
        triple: "x86_64-linux-musl",
        os: "linux",
        arch: "x86_64",
    },
    Target {
        name: "linux-arm64",
        triple: "aarch64-linux-musl",
        os: "linux",
        arch: "aarch64",
    },
    Target {
        name: "linux-riscv64",
        triple: "riscv64-linux-musl",
        os: "linux",
        arch: "riscv64",
    },
    // glibc 2.31 (Ubuntu 20.04 / Debian 11): the oldest still common, so the binary runs on every
    // later distro; dynamic, so `[host-deps]` can link the host's libX11/libGL.
    Target {
        name: "linux-x64-gnu",
        triple: "x86_64-linux-gnu.2.31",
        os: "linux",
        arch: "x86_64",
    },
    Target {
        name: "linux-arm64-gnu",
        triple: "aarch64-linux-gnu.2.31",
        os: "linux",
        arch: "aarch64",
    },
    Target {
        name: "windows-x64",
        triple: "x86_64-windows-gnu",
        os: "windows",
        arch: "x86_64",
    },
    Target {
        name: "windows-arm64",
        triple: "aarch64-windows-gnu",
        os: "windows",
        arch: "aarch64",
    },
    Target {
        name: "macos-x64",
        triple: "x86_64-macos",
        os: "macos",
        arch: "x86_64",
    },
    Target {
        name: "macos-arm64",
        triple: "aarch64-macos",
        os: "macos",
        arch: "aarch64",
    },
    Target {
        name: "wasm32",
        triple: "wasm32-wasi",
        os: "wasi",
        arch: "wasm32",
    },
    // JavaScript (dg-jsgen), run with node; no C toolchain involved.
    Target {
        name: "js",
        triple: "js",
        os: "none",
        arch: "wasm32",
    },
];

/// Default target = the platform this `dg` binary was built for (never read from env).
fn host_target() -> Result<&'static Target, String> {
    let os = if cfg!(target_os = "windows") {
        "windows"
    } else if cfg!(target_os = "macos") {
        "macos"
    } else {
        "linux"
    };
    let arch = if cfg!(target_arch = "x86_64") {
        "x86_64"
    } else if cfg!(target_arch = "aarch64") {
        "aarch64"
    } else {
        "riscv64"
    };
    TARGETS
        .iter()
        .find(|t| t.os == os && t.arch == arch)
        .ok_or_else(|| format!("máy host {os}-{arch} chưa được hỗ trợ, hãy dùng --target"))
}

fn find_target(name: &str) -> Result<&'static Target, String> {
    TARGETS.iter().find(|t| t.name == name).ok_or_else(|| {
        let names: Vec<_> = TARGETS.iter().map(|t| t.name).collect();
        format!(
            "target `{name}` không tồn tại; các target hỗ trợ: {}",
            names.join(", ")
        )
    })
}

const USAGE: &str = "\
dg — trình biên dịch Dungeon

cách dùng:
  dg run [file.dg] [--deny-unsafe] [-- tham số...]   biên dịch debug và chạy
  dg run --target js [file.dg]                    sinh JavaScript rồi chạy bằng node
  dg build [file.dg] [--release] [--target X] [-o out] [--deny-unsafe]
  dg build --verify [file.dg] ...                 chứng minh hợp đồng trước (như `dg verify`), có phản ví dụ thật thì không build
  dg build --release --incremental [file.dg] ...  chương trình lớn: sửa xong dịch lại vài giây, chạy có thể chậm hơn 0-30%
  dg build -g [file.dg] ...                       bản có thông tin gỡ lỗi (gdb, lldb, Visual Studio)
  dg build --python [file.dg] ...                 module CPython (.pyd/.so) từ các hàm @export_python
  dg check [file.dg] [--target X] [--deny-unsafe] [--json]   chỉ kiểm tra lỗi, không cần zig
  dg symbols <file.dg> --json                     các hàm, kiểu và field của một file
  dg test [file.dg] [lọc]                         chạy các hàm @test
  dg verify [file.dg] [--json]                    chứng minh `requires`/`ensures`/`invariant`/`@no_panic` bằng bộ giải SMT
  dg fmt [--check] [file|thư mục...]               định dạng mã nguồn
  dg doc [--out thư mục]                           sinh tài liệu Markdown của thư viện chuẩn
  dg add <tên>                                   thêm C dep có sẵn (raylib, sqlite)
  dg add @chủ/tên[@phiên-bản] [--index URL]        thêm gói Dungeon từ registry
  dg add <tên> --path DIR | --git URL --tag TAG    thêm gói Dungeon từ thư mục hoặc từ git
  dg emit-c [file.dg] [--release] [--target X]    in mã C sinh ra
  dg update [@chủ/tên] [--index URL]               giải lại phiên bản registry (mới nhất thỏa mãn), ghi dg.lock
  dg audit [--offline] [--index URL]               tra advisories của gói trong dg.lock (exit 1 nếu có)
  dg publish @chủ/tên --url URL [--submit]         kiểm và đóng gói; --submit: tải lên GitHub release và mở pull request vào registry
  dg new <tên>                                     tạo project mới
  dg lsp                                           chạy language server qua stdio
  dg targets                                       liệt kê target
  dg self-update [--check]                         cập nhật dg (kiểm tra checksum + chữ ký số)
  dg bindgen <header.h|crate> [--target X]         in binding Dungeon sinh từ header C, C++ hoặc crate trong [rust-deps]
  dg install                                       cài mọi thứ project cần (zig, gói, C dep) để các lần build sau chạy offline
  dg doctor                                        kiểm tra môi trường, báo thiếu thành phần nào (không tải gì)
  dg toolchain list                                zig, bitwuzla đã cài: phiên bản, dung lượng, trạng thái
  dg toolchain install [zig|bitwuzla|all]          tải trước từng thành phần (mặc định: zig)
  dg toolchain verify [zig|bitwuzla]               kiểm tra toàn vẹn thành phần đã cài (exit 1 nếu hỏng)
  dg toolchain remove <zig|bitwuzla> | --unused   gỡ một thành phần, hoặc dọn bản cũ và file tạm
  dg toolchain keygen | sign | verify <file> | cc  khóa ký phát hành, kiểm chữ ký, biên dịch file C
  dg --version

Không có file.dg: dùng dg.toml gần nhất từ thư mục hiện tại đi lên (src/main.dg).";

struct Opts {
    file: Option<String>,
    release: bool,
    incremental: Option<usize>,
    target: Option<String>,
    out: Option<String>,
    deny_unsafe: bool,
    verify: bool,
    python: bool,
    debugger: bool,
    json: bool,
    /// hidden test flag `--alloc-check`: the module exports `_dg_live_allocs()` (with `--python`), a
    /// program reports live allocations after a panic caught in a C callback and at exit
    alloc_check: bool,
    /// `--backend clif` given: say why when the Cranelift backend cannot be used. Without it,
    /// debug builds try it anyway (the default) and fall back to C on unsupported programs.
    clif: bool,
    /// `--backend c`: never use the Cranelift backend.
    c_only: bool,
    /// hidden `--backend llvm` (with `--release`): textual LLVM IR through zig's LLVM,
    /// falling back to C with one note line when the program is outside its subset.
    llvm: bool,
    rest: Vec<String>,
}

fn parse_opts(args: &[String]) -> Result<Opts, String> {
    let mut o = Opts {
        file: None,
        release: false,
        incremental: None,
        target: None,
        out: None,
        deny_unsafe: false,
        verify: false,
        python: false,
        debugger: false,
        json: false,
        alloc_check: false,
        clif: false,
        c_only: false,
        llvm: false,
        rest: vec![],
    };
    let mut it = args.iter();
    while let Some(a) = it.next() {
        match a.as_str() {
            "--" => {
                o.rest = it.cloned().collect();
                break;
            }
            "--release" => o.release = true,
            "--incremental" => o.incremental = Some(dg_llvm::split::LINES_PER_PART),
            "--deny-unsafe" => o.deny_unsafe = true,
            "--verify" => o.verify = true,
            "--python" => o.python = true,
            "-g" => o.debugger = true,
            "--json" => o.json = true,
            "--alloc-check" => o.alloc_check = true,
            "--backend" => match it.next().map(String::as_str) {
                Some("clif") => (o.clif, o.c_only, o.llvm) = (true, false, false),
                Some("c") => (o.clif, o.c_only, o.llvm) = (false, true, false),
                Some("llvm") => (o.clif, o.c_only, o.llvm) = (false, false, true),
                _ => return Err("--backend nhận `c` hoặc `clif`".into()),
            },
            "--target" => o.target = Some(it.next().ok_or("--target cần một giá trị")?.clone()),
            "-o" => o.out = Some(it.next().ok_or("-o cần một giá trị")?.clone()),
            s if s.starts_with("--incremental=") => {
                let lines = s["--incremental=".len()..].parse();
                o.incremental = Some(lines.map_err(|_| format!("tùy chọn không hợp lệ: `{s}`"))?);
            }
            s if s.starts_with('-') => return Err(format!("tùy chọn không hợp lệ: `{s}`")),
            s if o.file.is_none() => o.file = Some(s.to_string()),
            s => return Err(format!("thừa đối số: `{s}`")),
        }
    }
    Ok(o)
}

/// What to compile: display name + source + output stem, plus where `import c` looks.
struct Input {
    name: String,
    src: String,
    stem: String,
    /// Dir of the main file (single-file mode) or the project root.
    base: PathBuf,
    root: PathBuf,
    manifest: Option<Manifest>,
}

fn nearest_project(file: &Path) -> Option<(PathBuf, bool)> {
    let file = std::path::absolute(file).ok()?;
    let root = file
        .ancestors()
        .skip(1)
        .find(|d| d.join("dg.toml").is_file())?;
    Some((root.to_path_buf(), file.starts_with(root.join("src"))))
}

/// Project mode (no file argument): like cargo, use the nearest `dg.toml` at or above the cwd as
/// the project root by moving the cwd there (sources, `build/`, panic locations are all
/// root-relative). Returns the original cwd when it moved; `exec_path` goes back before running.
fn enter_project_root(file: &Option<String>) -> Result<Option<PathBuf>, String> {
    if file.is_some() {
        return Ok(None);
    }
    let cwd =
        std::env::current_dir().map_err(|e| format!("không đọc được thư mục hiện tại: {e}"))?;
    let Some(root) = cwd.ancestors().find(|d| d.join("dg.toml").is_file()) else {
        return match cwd.ancestors().find(|d| d.join("dng.toml").is_file()) {
            Some(old) => Err(format!(
                "project ở {} dùng tên cũ: đổi dng.toml thành dg.toml và dng.lock thành dg.lock",
                old.display()
            )),
            None => Ok(None),
        };
    };
    if root == cwd {
        return Ok(None);
    }
    std::env::set_current_dir(root)
        .map_err(|e| format!("không vào được {}: {e}", root.display()))?;
    Ok(Some(cwd))
}

/// `out` as the program runner needs it: absolute, with the cwd restored to where the user was.
fn exec_path(orig: &Option<PathBuf>, out: &Path) -> Result<PathBuf, String> {
    let Some(orig) = orig else {
        return Ok(out.to_path_buf());
    };
    let abs = std::path::absolute(out).map_err(|e| format!("{}: {e}", out.display()))?;
    std::env::set_current_dir(orig)
        .map_err(|e| format!("không quay lại {}: {e}", orig.display()))?;
    Ok(abs)
}

fn load_input(file: &Option<String>, target: &Target) -> Result<Input, String> {
    if let Some(f) = file {
        let src = std::fs::read_to_string(f).map_err(|e| format!("không đọc được `{f}`: {e}"))?;
        let stem = Path::new(f)
            .file_stem()
            .and_then(|s| s.to_str())
            .unwrap_or("main")
            .to_string();
        let base = Path::new(f).parent().unwrap_or(Path::new("")).to_path_buf();
        let (root, manifest) = match nearest_project(Path::new(f)) {
            Some((root, true)) => {
                let toml = root.join("dg.toml");
                let text = std::fs::read_to_string(&toml)
                    .map_err(|e| format!("không đọc được {}: {e}", toml.display()))?;
                (root, Some(cdeps::parse_manifest(&text, target.os)?))
            }
            _ => (base.clone(), None),
        };
        return Ok(Input {
            name: f.clone(),
            src,
            stem,
            base,
            root,
            manifest,
        });
    }
    let toml = std::fs::read_to_string("dg.toml").map_err(|_| {
        "không có file .dg nào được chỉ định và không thấy dg.toml ở thư mục hiện tại hay thư mục cha"
            .to_string()
    })?;
    let manifest = cdeps::parse_manifest(&toml, target.os)?;
    let entry = format!("src/{}", source::file_name(Path::new("src"), "main"));
    let src =
        std::fs::read_to_string(&entry).map_err(|e| format!("không đọc được `{entry}`: {e}"))?;
    Ok(Input {
        name: entry,
        src,
        stem: manifest.name.clone(),
        base: PathBuf::new(),
        root: PathBuf::new(),
        manifest: Some(manifest),
    })
}

/// dg.toml of the current dir, if any (for `toolchain cc` and `bindgen`).
fn cwd_manifest(target: &Target) -> Result<Option<Manifest>, String> {
    match std::fs::read_to_string("dg.toml") {
        Ok(t) => cdeps::parse_manifest(&t, target.os).map(Some),
        Err(_) => Ok(None),
    }
}

fn input_deps(input: &Input) -> Result<(Vec<pkg::Package>, CEnv, Vec<Resolved>), String> {
    let (pkgs, mut env, deps) = deps_setup(&input.root, input.manifest.as_ref())?;
    if input.root != input.base {
        env.include.push(absolute_dir(&input.base)?);
    }
    Ok((pkgs, env, deps))
}

fn absolute_dir(dir: &Path) -> Result<PathBuf, String> {
    std::path::absolute(dir.join("."))
        .map_err(|e| format!("không xác định được {}: {e}", dir.display()))
}

fn deps_setup(
    base: &Path,
    manifest: Option<&Manifest>,
) -> Result<(Vec<pkg::Package>, CEnv, Vec<Resolved>), String> {
    // translate-c and the link run in a cache dir, so include dirs must be absolute.
    let base = absolute_dir(base)?;
    let (pkgs, mut deps) = match manifest {
        Some(m) => {
            let mut pkgs = pkg::resolve(m, &base, false)?;
            pkgs.extend(pkg::itself(m, &base, &pkgs));
            let deps = cdeps::resolve(m, &base, &pkgs, false)?;
            (pkgs, deps)
        }
        None => (vec![], vec![]),
    };
    let host = manifest.map(|m| m.host_deps.clone()).unwrap_or_default();
    for r in &mut deps {
        r.dep.host_flags.extend(host.compile_flags());
    }
    let mut env = CEnv::new(&base, &deps).with_host(&host);
    env.rust = manifest.map(|m| m.crates(&base)).unwrap_or_default();
    Ok((pkgs, env, deps))
}

/// `import a.b` -> `<dir>/a/b.dg` (dir = folder of the main file; `src/` in project mode).
/// When `a` is a `[deps]` package it is `<pkg>/src/b.dg` instead (`import a` = `src/lib.dg`),
/// shown as `a/src/b.dg`; a project module of the same name is an error.
pub(crate) fn load_user_module(
    dir: &Path,
    pkgs: &[pkg::Package],
    name: &str,
) -> Result<(String, String), String> {
    let segs: Vec<&str> = name.split('.').collect();
    let (shown, path) = match pkgs.iter().find(|p| p.name == segs[0]) {
        Some(p) => {
            if dir.join(source::file_name(dir, segs[0])).is_file() || dir.join(segs[0]).is_dir() {
                return Err(format!(
                    "`{}` trùng tên với gói trong [deps]: đổi tên module của project",
                    segs[0]
                ));
            }
            pkg::module_file(p, &segs[1..])
        }
        None => {
            let path = dir.join(source::file_name(dir, &name.replace('.', "/")));
            (path.display().to_string(), path)
        }
    };
    match std::fs::read_to_string(&path) {
        Ok(src) => Ok((shown, src)),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            Err(format!("không tìm thấy file `{shown}`"))
        }
        Err(e) => Err(format!("không đọc được `{shown}`: {e}")),
    }
}

fn main_dir(input: &Input) -> PathBuf {
    Path::new(&input.name)
        .parent()
        .unwrap_or(Path::new(""))
        .to_path_buf()
}

/// S6: (what, number of `unsafe:` blocks) for the project and each package.
type UnsafeCounts = Vec<(String, usize)>;

#[derive(Clone, Copy, Default)]
struct Asked {
    deny_unsafe: bool,
    c_notes: bool,
    debugger: bool,
    json: bool,
    warned: bool,
}

/// Front end (+ IR validation). Prints diagnostics; Err(None) means errors were already reported.
/// `deny_unsafe`: every `unsafe:` block is an error (S6).
fn front(
    input: &Input,
    target: &Target,
    env: &CEnv,
    pkgs: &[pkg::Package],
    mode: dg_front::Mode,
    asked: Asked,
) -> Result<(dg_front::Output, UnsafeCounts), Option<String>> {
    let mut sm = SourceMap {
        loc_root: input.base.clone(),
        mark_statements: asked.debugger,
        ..Default::default()
    };
    let id = sm.add(input.name.clone(), input.src.clone());
    let info = dg_front::TargetInfo {
        os: target.os.to_string(),
        arch: target.arch.to_string(),
    };
    let headers: dg_front::CHeaders = &|h: &str| {
        let binding = cdeps::binding(env, target, h, true).map_err(|why| {
            let alone = input.manifest.is_none() && why.contains(&format!("'{h}' not found"));
            match alone.then(|| nearest_project(Path::new(&input.name))) {
                Some(Some((root, _))) => format!(
                    "{why}\n`{}` nằm ngoài `src/` của project nên `[c-deps]` trong {} không được dùng; chuyển file vào `src/`",
                    input.name,
                    root.join("dg.toml").display()
                ),
                _ => why,
            }
        })?;
        if let Some(note) = cdeps::unusable_names_note(env, h, &binding).filter(|_| asked.c_notes) {
            eprintln!("{note}");
        }
        Ok(cdeps::for_front_end(env, h, binding))
    };
    let mod_dir = main_dir(input);
    let modules: dg_front::ModuleLoader = &|n: &str| load_user_module(&mod_dir, pkgs, n);
    let root = absolute_dir(&input.root)?;
    let packages: Vec<String> = pkgs
        .iter()
        .filter(|p| p.dir != root)
        .map(|p| p.name.clone())
        .collect();
    let loaders = dg_front::Loaders {
        packages: &packages,
        c_headers: Some(headers),
        modules: Some(modules),
        python: env
            .python
            .as_deref()
            .filter(|_| !matches!(mode, dg_front::Mode::Python)),
    };
    let runs = !matches!(mode, dg_front::Mode::Library | dg_front::Mode::Verify);
    let res = dg_front::compile_with(&mut sm, id, &info, loaders, mode);
    let res = res.and_then(|out| {
        if !asked.deny_unsafe || out.unsafe_blocks.is_empty() {
            return Ok(out);
        }
        Err(out
            .unsafe_blocks
            .iter()
            .map(|&span| {
                let mut d = Diag::error(span, "khối `unsafe:` bị cấm (--deny-unsafe)");
                d.help =
                    Some("bỏ --deny-unsafe, hoặc viết lại phần này không dùng `unsafe:`".into());
                d
            })
            .collect())
    });
    match res {
        Ok(mut out) => {
            if !asked.json && !asked.warned {
                for w in &out.warnings {
                    eprint!("{}", w.render(&sm));
                }
            }
            let valid = match runs {
                true => dg_ir::validate::validate(&out.program),
                false => dg_ir::validate::validate_without_entry(&out.program),
            };
            if let Err(errs) = valid.and_then(|()| owners_agree(&out.program)) {
                return Err(Some(format!(
                    "lỗi nội bộ của dg: IR không hợp lệ (đây là bug của compiler, không phải lỗi trong code của bạn):\n  {}",
                    errs.join("\n  ")
                )));
            }
            if asked.json {
                println!("{:#}", inspect::diagnostics(&out.warnings, &sm));
            }
            if runs {
                dg_ir::prune::prune(&mut out.program);
                if !asked.debugger {
                    dg_opt::move_last_uses(&mut out.program);
                    still_valid(&out.program, "chuyển giá trị ở lần dùng cuối")?;
                }
            }
            // S6: `unsafe:` blocks of the project, then of each package (files are named `<pkg>/src/...`).
            let mut counts = vec![(input.name.clone(), 0)];
            counts.extend(pkgs.iter().map(|p| (format!("gói {}", p.name), 0)));
            for span in &out.unsafe_blocks {
                let file = &sm.get(span.file).name;
                let i = pkgs
                    .iter()
                    .position(|p| {
                        file.strip_prefix(&p.name)
                            .is_some_and(|r| r.starts_with("/src/"))
                    })
                    .map_or(0, |i| i + 1);
                counts[i].1 += 1;
            }
            Ok((out, counts))
        }
        Err(diags) if asked.json => {
            println!("{:#}", inspect::diagnostics(&diags, &sm));
            Err(None)
        }
        Err(diags) => {
            for d in &diags {
                eprint!("{}", d.render(&sm));
            }
            let n = diags
                .iter()
                .filter(|d| d.severity == Severity::Error)
                .count();
            eprintln!("{n} lỗi");
            Err(None)
        }
    }
}

fn out_path(o: &Opts, input: &Input, target: &Target) -> PathBuf {
    if let Some(out) = &o.out {
        return PathBuf::from(out);
    }
    if o.python {
        let ext = if target.os == "windows" { "pyd" } else { "so" };
        return Path::new("build")
            .join(target.name)
            .join(format!("{}.{ext}", module_name(input)));
    }
    let ext = match target.os {
        "windows" => ".exe",
        "wasi" => ".wasm",
        _ => "",
    };
    Path::new("build")
        .join(target.name)
        .join(format!("{}{ext}", input.stem))
}

/// Python module name: file stem (or package name), `-` -> `_`.
fn module_name(input: &Input) -> String {
    input.stem.replace('-', "_")
}

fn fail(msg: impl std::fmt::Display) -> ExitCode {
    eprintln!("lỗi: {msg}");
    ExitCode::from(1)
}

const COMPILER_STACK: usize = 256 << 20;

fn main() -> ExitCode {
    let worker = std::thread::Builder::new()
        .name("main".into())
        .stack_size(COMPILER_STACK)
        .spawn(run_command);
    match worker.map(|w| w.join()) {
        Ok(Ok(code)) => {
            cache::tidy_after_use();
            code
        }
        Ok(Err(panic)) => std::panic::resume_unwind(panic),
        Err(e) => fail(format!("không tạo được luồng biên dịch: {e}")),
    }
}

fn usage_of(cmd: &str) -> String {
    let lines: Vec<&str> = USAGE
        .lines()
        .filter(|l| {
            l.strip_prefix("  dg ")
                .and_then(|l| l.split_whitespace().next())
                == Some(cmd)
        })
        .collect();
    lines.join("\n")
}

fn run_command() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let Some(cmd) = args.first() else {
        println!("{USAGE}");
        return ExitCode::from(2);
    };
    let rest = &args[1..];
    toolchain::cleanup_old_exe();
    if matches!(rest.first().map(String::as_str), Some("--help" | "-h")) {
        let usage = usage_of(cmd);
        if !usage.is_empty() {
            println!("cách dùng:\n{usage}");
            return ExitCode::SUCCESS;
        }
    }
    match cmd.as_str() {
        "--version" | "-V" | "version" => {
            println!("dg {} (zig {})", release::version(), toolchain::ZIG_VERSION);
            ExitCode::SUCCESS
        }
        "help" | "--help" | "-h" => {
            println!("{USAGE}");
            ExitCode::SUCCESS
        }
        "targets" => {
            let host = host_target().ok().map(|t| t.name);
            for t in TARGETS {
                let mark = if Some(t.name) == host { "  (host)" } else { "" };
                println!(
                    "{:<14} {:<20} os={:<8} arch={}{mark}",
                    t.name, t.triple, t.os, t.arch
                );
            }
            ExitCode::SUCCESS
        }
        "new" => match rest {
            [name] if !name.starts_with('-') => {
                new_project(name).map_or_else(fail, |_| ExitCode::SUCCESS)
            }
            _ => fail("cách dùng: dg new <tên>"),
        },
        "lsp" => {
            if let Err(err) = lsp::run() {
                eprintln!("lỗi dg lsp: {err}");
            }
            ExitCode::SUCCESS
        }
        "run" | "build" | "check" | "emit-c" => match compile_cmd(cmd, rest) {
            Ok(code) => code,
            Err(Some(msg)) => fail(msg),
            Err(None) => ExitCode::from(1),
        },
        "test" => match test_cmd(rest) {
            Ok(code) => code,
            Err(Some(msg)) => fail(msg),
            Err(None) => ExitCode::from(1),
        },
        "verify" => match verify::run(rest) {
            Ok(code) => code,
            Err(Some(msg)) => fail(msg),
            Err(None) => ExitCode::from(1),
        },
        "fmt" => fmt_cmd(rest).unwrap_or_else(fail),
        "symbols" => inspect::symbols(rest).map_or_else(fail, |_| ExitCode::SUCCESS),
        "doc" => doc::run(rest).map_or_else(fail, |_| ExitCode::SUCCESS),
        "add" if add::is_package_spec(rest) => {
            add::run(rest).map_or_else(fail, |_| ExitCode::SUCCESS)
        }
        "add" => match rest {
            [name] => add_cmd(name).map_or_else(fail, |_| ExitCode::SUCCESS),
            _ => fail("cách dùng: dg add <tên>"),
        },
        "update" => registry_cmd(rest, false).unwrap_or_else(fail),
        "install" => setup::install_project(rest).map_or_else(fail, |_| ExitCode::SUCCESS),
        "doctor" => setup::doctor(rest),
        "audit" => registry_cmd(rest, true).unwrap_or_else(fail),
        "publish" => publish::run(rest).map_or_else(fail, |_| ExitCode::SUCCESS),
        "self-update" => match rest {
            [] => toolchain::self_update(false).map_or_else(fail, |_| ExitCode::SUCCESS),
            [f] if f == "--check" => {
                toolchain::self_update(true).map_or_else(fail, |_| ExitCode::SUCCESS)
            }
            _ => fail("cách dùng: dg self-update [--check]"),
        },
        // Hidden: `dg toolchain install` / `dg toolchain cc file.c [--release] [--target X] [-o out]`.
        "toolchain" => toolchain_cmd(rest),
        // Hidden: `dg bindgen <header> [--target X]` prints the binding module + skipped list.
        "bindgen" => bindgen_cmd(rest).map_or_else(fail, |_| ExitCode::SUCCESS),
        _ => {
            eprintln!("lỗi: lệnh không tồn tại: `{cmd}`\n\n{USAGE}");
            ExitCode::from(2)
        }
    }
}

/// `dg update [@o/n] [--index URL]` / `dg audit [--offline] [--index URL]` for the project in the
/// current directory. Neither builds nor runs project code.
fn registry_cmd(args: &[String], audit: bool) -> Result<ExitCode, String> {
    let (mut index, mut offline, mut name) = (None, false, None);
    let mut it = args.iter();
    while let Some(a) = it.next() {
        match a.as_str() {
            "--index" => index = Some(it.next().ok_or("`--index` cần một URL")?.clone()),
            "--offline" if audit => offline = true,
            n if !audit && n.starts_with('@') && name.is_none() => name = Some(n.to_string()),
            _ => {
                return Err(if audit {
                    "cách dùng: dg audit [--offline] [--index URL]".into()
                } else {
                    "cách dùng: dg update [@chủ/tên] [--index URL]".into()
                })
            }
        }
    }
    let text = std::fs::read_to_string("dg.toml").map_err(|_| {
        let more = if audit {
            ""
        } else {
            "; `dg update` chỉ cập nhật gói của project, muốn cập nhật chính dg dùng `dg self-update`"
        };
        format!("không thấy dg.toml trong thư mục hiện tại (tạo project bằng `dg new`){more}")
    })?;
    let mut m = cdeps::parse_manifest(&text, host_target()?.os)?;
    if index.is_some() {
        m.registry_index = index;
    }
    let root = std::path::absolute(".").map_err(|e| e.to_string())?;
    if audit {
        return Ok(if registry::audit(&root, &m, offline)? > 0 {
            ExitCode::from(1)
        } else {
            ExitCode::SUCCESS
        });
    }
    let lock = |r: &Path| {
        let t = std::fs::read_to_string(r.join("dg.lock")).unwrap_or_default();
        cdeps::parse_lock_versions(&t)
    };
    let before = lock(&root)?;
    if let Some(n) = &name {
        if !before.contains_key(n) {
            return Err(format!(
                "`{n}` không có trong dg.lock (chưa phải gói registry đã khóa)"
            ));
        }
    }
    let unlock = name.as_deref().map_or(pkg::Unlock::All, pkg::Unlock::One);
    pkg::resolve_with(&m, &root, false, unlock)?;
    let after = lock(&root)?;
    let mut changed = false;
    for (n, v) in &after {
        match before.get(n) {
            Some(b) if b == v => {}
            Some(b) => {
                changed = true;
                println!("cập nhật {n}: {b} -> {v}");
            }
            None => {
                changed = true;
                println!("thêm {n} {v}");
            }
        }
    }
    if !changed {
        println!("không có gì để cập nhật");
    }
    Ok(ExitCode::SUCCESS)
}

/// Err(None) = diagnostics already printed.
fn compile_cmd(cmd: &str, args: &[String]) -> Result<ExitCode, Option<String>> {
    let mut o = parse_opts(args)?;
    if o.file.is_none() {
        // `-o` is relative to where the user is, not to the project root
        if let Some(p) = o
            .out
            .as_mut()
            .filter(|p| Path::new(p.as_str()).is_relative())
        {
            if let Ok(a) = std::path::absolute(&*p) {
                *p = a.to_string_lossy().into_owned();
            }
        }
    }
    if cmd == "run" && o.target.as_deref().is_some_and(|t| t != "js") {
        return Err(Some(
            "`dg run` chỉ chạy cho máy host; dùng `dg build --target X`".into(),
        ));
    }
    let target = match &o.target {
        Some(t) => find_target(t)?,
        None => host_target()?,
    };
    if o.json && cmd != "check" {
        return Err(Some(format!("`--json` không dùng được với `dg {cmd}`")));
    }
    if o.verify && cmd != "build" {
        return Err(Some(format!(
            "`--verify` chỉ dùng với `dg build`, không dùng với `dg {cmd}`; chạy riêng phần chứng minh bằng `dg verify`"
        )));
    }
    if o.python && !matches!(cmd, "build" | "check" | "emit-c") {
        return Err(Some(format!("`--python` không dùng được với `dg {cmd}`")));
    }
    if o.python && matches!(target.os, "wasi" | "none") {
        return Err(Some(format!(
            "`--python` không hỗ trợ target {}",
            target.name
        )));
    }
    let js = target.name == "js";
    if js && (cmd == "emit-c" || o.clif || o.llvm) {
        return Err(Some("target js chỉ có `build`, `run` và `check`".into()));
    }
    if o.debugger && (js || o.python || o.clif || (o.llvm && !o.release)) {
        return Err(Some(
            "`-g` chỉ dùng cho chương trình native qua backend C, hoặc LLVM khi có --release (không kèm --python, --target js, --backend clif)"
                .into(),
        ));
    }
    let whole_only = js || o.python || o.debugger || o.clif || o.c_only;
    if o.incremental.is_some() && (!o.release || whole_only || matches!(target.os, "wasi" | "none"))
    {
        return Err(Some(
            "`--incremental` chỉ dùng kèm --release cho chương trình native (không kèm -g, --python, --backend c|clif, target js hay wasm)"
                .into(),
        ));
    }
    let orig = enter_project_root(&o.file)?;
    let input = load_input(&o.file, target)?;
    let target = match o.target {
        Some(_) => target,
        None => python::target_for(input.manifest.as_ref(), target),
    };
    if let (Some(m), false) = (&input.manifest, cmd == "check") {
        let host = host_target()?;
        // a glibc/musl pair of the same os+arch runs on this machine: same host for `[host-deps]`
        let same = host.os == target.os && host.arch == target.arch;
        cdeps::check_host_deps(m, target.name, if same { target.name } else { host.name })?;
    }
    let module = module_name(&input);
    if o.python
        && (module.starts_with(|c: char| c.is_ascii_digit())
            || !module
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || c == '_'))
    {
        return Err(Some(format!(
            "tên module Python `{module}` không hợp lệ (chỉ chữ ASCII, số, `_`, không bắt đầu bằng số)"
        )));
    }
    let (pkgs, mut env, deps) = input_deps(&input)?;
    if let Some(m) = &input.manifest {
        if cmd == "check" {
            env.python = m.host_deps.python.as_ref().map(|_| String::new());
        } else {
            python::setup(&mut env, m, target, &main_dir(&input))?;
        }
    }
    let mode = if o.python {
        dg_front::Mode::Python
    } else {
        dg_front::Mode::Normal
    };
    let asked = Asked {
        deny_unsafe: o.deny_unsafe,
        c_notes: cmd != "run",
        debugger: o.debugger,
        json: o.json,
        warned: false,
    };
    let (mut fe, unsafe_counts) = front(&input, target, &env, &pkgs, mode, asked)?;
    if cmd == "check" {
        return Ok(ExitCode::SUCCESS);
    }
    let given = target;
    let target = match o.target {
        Some(_) => given,
        None => bundled::target_for(&fe.program, given),
    };
    if target.name != given.name && !fe.program.c_headers.is_empty() {
        let quiet = Asked {
            c_notes: false,
            warned: true,
            ..asked
        };
        fe = front(&input, target, &env, &pkgs, mode, quiet)?.0;
    }
    let wanted = o.verify || input.manifest.as_ref().is_some_and(|m| m.verify);
    if cmd == "build" && wanted {
        verify::before_build(&input, target, &env, &pkgs)?;
    }
    if js {
        let code = dg_jsgen::emit_js(&fe.program)?;
        let out = match &o.out {
            Some(p) => PathBuf::from(p),
            None => Path::new("build")
                .join("js")
                .join(format!("{}.js", input.stem)),
        };
        if let Some(dir) = out.parent().filter(|d| !d.as_os_str().is_empty()) {
            std::fs::create_dir_all(dir)
                .map_err(|e| format!("không tạo được {}: {e}", dir.display()))?;
        }
        std::fs::write(&out, code).map_err(|e| format!("không ghi được {}: {e}", out.display()))?;
        if cmd == "build" {
            eprintln!("đã build: {}", out.display());
            return Ok(ExitCode::SUCCESS);
        }
        cache::release();
        let code = toolchain::run_node(&exec_path(&orig, &out)?, &o.rest)?;
        return Ok(ExitCode::from(
            if code < 0 { 101 } else { code.min(255) } as u8
        ));
    }
    lower_async(&mut fe.program)?;
    if o.release {
        dg_opt::optimize(&mut fe.program);
        still_valid(&fe.program, "tối ưu")?;
    }
    let debug_root = o.debugger.then(|| source_root(&input)).transpose()?;
    let c = if o.python {
        dg_cgen::emit_c_python(&fe.program, &module, o.release)
    } else if let Some(root) = &debug_root {
        dg_cgen::emit_c_with_lines(&fe.program, root, o.release)
    } else if o.release {
        dg_cgen::emit_c(&fe.program)
    } else {
        dg_cgen::emit_c_debug(&fe.program) // shadow stack for the panic backtrace
    };
    let c = count_allocs(o.alloc_check, c);
    if cmd == "emit-c" {
        use std::io::Write;
        // `| head` closes the pipe early: that is the reader's choice, not an error (print! would panic)
        return match std::io::stdout().lock().write_all(c.as_bytes()) {
            Err(e) if e.kind() != std::io::ErrorKind::BrokenPipe => {
                Err(Some(format!("không ghi được đầu ra: {e}")))
            }
            _ => Ok(ExitCode::SUCCESS),
        };
    }
    for (what, n) in unsafe_counts.iter().filter(|(_, n)| *n > 0) {
        eprintln!("unsafe: {n} khối trong {what}");
    }
    let out = out_path(&o, &input, target);
    if o.clif && o.release {
        eprintln!("ghi chú: backend clif chưa hỗ trợ (chỉ dành cho build debug), dùng backend C");
    }
    let mut objects = toolchain::build_objects(&deps, target, o.release)?;
    cpp::add_wrappers(&mut env, &mut objects, &fe.program, target, o.release)?;
    rust_crate::add_wrappers(&mut env, &mut objects, &fe.program, target, o.release)?;
    objects.extend(bundled::objects(&fe.program, target, &mut env)?);
    if o.python {
        let built = if o.c_only {
            false
        } else if o.release {
            let module = Native::Python(&module);
            try_llvm(&fe.program, target, &env, &objects, &out, &o, module)?
        } else {
            try_clif_python(
                &fe.program,
                &module,
                target,
                &env,
                &objects,
                &out,
                o.alloc_check,
            )?
        };
        if !built {
            toolchain::compile_python(&c, &out, target, o.release, &env, &objects)?;
        }
    } else if o.release
        && !o.c_only
        && !o.clif
        && try_llvm(
            &fe.program,
            target,
            &env,
            &objects,
            &out,
            &o,
            debug_root
                .as_deref()
                .map_or(Native::Program, Native::Debuggable),
        )?
    {
        // built by the LLVM IR backend (the default for release builds)
    } else if o.debugger {
        toolchain::compile_c_for_debugger(&c, &out, target, o.release, &env, &objects)?;
    } else if !o.release
        && !o.c_only
        && try_clif(&fe.program, target, &env, &objects, &out, o.alloc_check)?
    {
        // built by the Cranelift backend (the default for debug builds)
    } else {
        toolchain::compile_c(&c, &out, target, o.release, &env, &objects)?;
    }
    if cmd == "build" {
        eprintln!("đã build: {}", out.display());
        return Ok(ExitCode::SUCCESS);
    }
    cache::release();
    let code = toolchain::run_exe(&exec_path(&orig, &out)?, &o.rest)?;
    // a native crash (negative NTSTATUS / signal) must never look like success
    Ok(ExitCode::from(
        if code < 0 { 101 } else { code.min(255) } as u8
    ))
}

fn count_allocs(alloc_check: bool, c: String) -> String {
    if alloc_check {
        format!("#define DG_ALLOC_CHECK 1\n#define DG_ALLOC_REPORT 1\n{c}")
    } else {
        c
    }
}

fn source_root(input: &Input) -> Result<String, String> {
    let root = absolute_dir(&input.base)?;
    let root = root.to_string_lossy().replace('\\', "/");
    Ok(root.trim_end_matches(['/', '.']).to_string())
}

/// `async fn` -> state machines (every backend but JS), then re-validate the IR.
fn lower_async(p: &mut dg_ir::Program) -> Result<(), Option<String>> {
    dg_ir::asynclower::lower(p);
    still_valid(p, "biến async thành máy trạng thái")
}

fn owners_agree(p: &dg_ir::Program) -> Result<(), Vec<String>> {
    match cfg!(debug_assertions) {
        true => dg_ir::owncheck::check(p),
        false => Ok(()),
    }
}

fn still_valid(p: &dg_ir::Program, step: &str) -> Result<(), Option<String>> {
    let checked = dg_ir::validate::validate(p).and_then(|()| owners_agree(p));
    checked.map_err(|e| {
        Some(format!(
            "nội bộ: IR sau khi {step} không hợp lệ:\n{}",
            e.join("\n")
        ))
    })
}

/// Debug builds: true if the Cranelift backend built the program; false (after one note line)
/// = use the C path.
fn try_clif(
    program: &dg_ir::Program,
    target: &Target,
    env: &CEnv,
    objects: &[PathBuf],
    out: &Path,
    alloc_check: bool,
) -> Result<bool, String> {
    let reason = match clif_target(target) {
        None => return Ok(false),
        Some(ct) => match dg_clif::compile(program, ct) {
            Ok(c) => {
                let mut units = if toolchain::separate_runtime(target) {
                    dg_cgen::emit_helper_unit_split(program, &c.wraps)
                } else {
                    dg_cgen::HelperUnits {
                        helper: dg_cgen::emit_helper_unit(program, &c.wraps),
                        separate_runtime: None,
                    }
                };
                units.helper = count_allocs(alloc_check, units.helper);
                units.separate_runtime = units
                    .separate_runtime
                    .map(|unit| count_allocs(alloc_check, unit));
                match toolchain::link_clif(
                    &c.object,
                    &units,
                    out,
                    target,
                    env,
                    &program.c_headers,
                    objects,
                ) {
                    Ok(()) => return Ok(true),
                    // The header's real layout disagrees with the guessed one (or the header
                    // does not compile): the C path reports it properly or just works.
                    Err(e)
                        if !program.c_headers.is_empty()
                            && e.starts_with(toolchain::HELPER_FAILED) =>
                    {
                        "layout/biên dịch header C".to_string()
                    }
                    Err(e) => return Err(e),
                }
            }
            Err(r) => r.trim_start_matches("chưa hỗ trợ: ").to_string(),
        },
    };
    eprintln!("ghi chú: backend clif chưa hỗ trợ ({reason}), dùng backend C");
    Ok(false)
}

fn clif_target(target: &Target) -> Option<dg_clif::Target> {
    Some(match target.name {
        "windows-x64" => dg_clif::Target::WindowsX64,
        "linux-x64" | "linux-x64-gnu" => dg_clif::Target::LinuxX64,
        "linux-arm64" | "linux-arm64-gnu" => dg_clif::Target::LinuxArm64,
        "macos-x64" => dg_clif::Target::MacosX64,
        "macos-arm64" => dg_clif::Target::MacosArm64,
        _ => return None,
    })
}

fn try_clif_python(
    program: &dg_ir::Program,
    module: &str,
    target: &Target,
    env: &CEnv,
    objects: &[PathBuf],
    out: &Path,
    alloc_check: bool,
) -> Result<bool, String> {
    let Some(clif) = clif_target(target) else {
        return Ok(false);
    };
    let reason = match dg_clif::compile(program, clif) {
        Err(reason) => reason.trim_start_matches("chưa hỗ trợ: ").to_string(),
        Ok(unit) => {
            let glue = dg_cgen::emit_helper_unit_python(program, &unit.wraps, module);
            let glue = count_allocs(alloc_check, glue);
            let mut objects = objects.to_vec();
            objects.push(toolchain::cache_clif_object(&unit.object)?);
            match toolchain::compile_python(&glue, out, target, false, env, &objects) {
                Ok(()) => return Ok(true),
                Err(_) if !program.c_headers.is_empty() => "layout/biên dịch header C".to_string(),
                Err(e) => return Err(e),
            }
        }
    };
    eprintln!("ghi chú: backend clif chưa hỗ trợ ({reason}), dùng backend C");
    Ok(false)
}

fn llvm_target(target: &Target) -> Option<dg_llvm::Target> {
    let (triple, callers_widen_integers_below) = match target.name {
        "windows-x64" => ("x86_64-unknown-windows-gnu", 0),
        "windows-arm64" => ("aarch64-unknown-windows-gnu", 0),
        "linux-x64" => ("x86_64-unknown-linux-musl", 32),
        "linux-x64-gnu" => ("x86_64-unknown-linux-gnu", 32),
        "linux-arm64" => ("aarch64-unknown-linux-musl", 0),
        "linux-arm64-gnu" => ("aarch64-unknown-linux-gnu", 0),
        "linux-riscv64" => ("riscv64-unknown-linux-musl", 64),
        "macos-x64" => ("x86_64-apple-macosx", 32),
        "macos-arm64" => ("arm64-apple-macosx", 32),
        _ => return None,
    };
    Some(dg_llvm::Target {
        triple,
        callers_widen_integers_below,
        debug_format: if target.os == "windows" {
            dg_llvm::DebugFormat::CodeView
        } else {
            dg_llvm::DebugFormat::Dwarf
        },
    })
}

#[derive(Clone, Copy)]
enum Native<'a> {
    Program,
    Debuggable(&'a str),
    Python(&'a str),
}

/// Release builds (default where `llvm_target` knows the ABI; `--backend llvm` elsewhere reports a note): true if the LLVM IR backend built the program; false (after one
/// note line) = use the C path.
fn try_llvm(
    program: &dg_ir::Program,
    target: &Target,
    env: &CEnv,
    objects: &[PathBuf],
    out: &Path,
    o: &Opts,
    output: Native,
) -> Result<bool, String> {
    let reason = if let Some(llvm_target) = llvm_target(target) {
        let (kind, compiled) = match output {
            Native::Program => (
                toolchain::Output::Program,
                dg_llvm::compile(program, llvm_target),
            ),
            Native::Debuggable(root) => (
                toolchain::Output::DebuggableProgram,
                dg_llvm::compile_for_debugger(program, llvm_target, root),
            ),
            Native::Python(module) => (
                toolchain::Output::PythonModule,
                dg_llvm::compile_python(program, llvm_target, module),
            ),
        };
        match compiled {
            Ok(c) => {
                let helper = match output {
                    Native::Python(module) => {
                        dg_cgen::emit_helper_unit_python_release(program, &c.wraps, module)
                    }
                    _ => dg_cgen::emit_helper_unit_release(program, &c.wraps),
                };
                let helper = count_allocs(o.alloc_check, helper);
                let unit = toolchain::LlvmUnit {
                    user_ll: &c.ir,
                    helper_c: &helper,
                    headers: &program.c_headers,
                    kind,
                    incremental: o.incremental.map(|lines_per_part| toolchain::Incremental {
                        program,
                        lines_per_part,
                    }),
                };
                let linked = match output {
                    Native::Python(module) => {
                        toolchain::link_llvm_python(&unit, module, out, target, env, objects)
                    }
                    _ => toolchain::link_llvm(&unit, out, target, env, objects),
                };
                match linked {
                    Ok(()) => return Ok(true),
                    Err(e)
                        if !program.c_headers.is_empty()
                            && e.starts_with(toolchain::HELPER_FAILED) =>
                    {
                        "layout/biên dịch header C".to_string()
                    }
                    Err(e) => return Err(e),
                }
            }
            Err(r) => r.trim_start_matches("chưa hỗ trợ: ").to_string(),
        }
    } else if o.llvm {
        format!("target {}", target.name)
    } else {
        return Ok(false);
    };
    eprintln!("ghi chú: backend llvm chưa hỗ trợ ({reason}), dùng backend C");
    Ok(false)
}

/// `dg test [file.dg] [filter]`: one debug build, then one process per test, in order.
fn test_cmd(args: &[String]) -> Result<ExitCode, Option<String>> {
    let (mut file, mut filter, mut c_only) = (None, None, false);
    let mut it = args.iter();
    while let Some(a) = it.next() {
        match a {
            s if s == "--backend" => match it.next().map(String::as_str) {
                Some("c") => c_only = true,
                Some("clif") => c_only = false,
                _ => return Err(Some("--backend nhận `c` hoặc `clif`".into())),
            },
            s if s == "--python" => {
                return Err(Some("`--python` không dùng được với `dg test`".into()))
            }
            s if s.starts_with('-') => return Err(Some(format!("tùy chọn không hợp lệ: `{s}`"))),
            s if source::is_source(s) && file.is_none() => file = Some(s.clone()),
            s if filter.is_none() => filter = Some(s.clone()),
            s => return Err(Some(format!("thừa đối số: `{s}`"))),
        }
    }
    let target = host_target()?;
    let orig = enter_project_root(&file)?;
    let input = load_input(&file, target)?;
    let target = python::target_for(input.manifest.as_ref(), target);
    if let Some(m) = &input.manifest {
        cdeps::check_host_deps(m, target.name, target.name)?;
    }
    let (pkgs, mut env, deps) = input_deps(&input)?;
    if let Some(m) = &input.manifest {
        python::setup(&mut env, m, target, &main_dir(&input))?;
    }
    let tests = |target, asked| front(&input, target, &env, &pkgs, dg_front::Mode::Tests, asked);
    let (mut fe, _) = tests(target, Asked::default())?;
    let given = target;
    let target = bundled::target_for(&fe.program, given);
    if target.name != given.name && !fe.program.c_headers.is_empty() {
        let quiet = Asked {
            warned: true,
            ..Asked::default()
        };
        fe = tests(target, quiet)?.0;
    }
    lower_async(&mut fe.program)?;
    let c = dg_cgen::emit_c_debug(&fe.program);
    let ext = if target.os == "windows" { ".exe" } else { "" };
    let out = Path::new("build")
        .join(target.name)
        .join(format!("{}-test{ext}", input.stem));
    let mut objects = toolchain::build_objects(&deps, target, false)?;
    cpp::add_wrappers(&mut env, &mut objects, &fe.program, target, false)?;
    rust_crate::add_wrappers(&mut env, &mut objects, &fe.program, target, false)?;
    objects.extend(bundled::objects(&fe.program, target, &mut env)?);
    // Debug build: the Cranelift backend unless it cannot take the program.
    if c_only || !try_clif(&fe.program, target, &env, &objects, &out, false)? {
        toolchain::compile_c(&c, &out, target, false, &env, &objects)?;
    }
    let out = exec_path(&orig, &out)?;
    let (mut ok, mut bad) = (0, 0);
    for (i, (name, _)) in fe.program.tests.iter().enumerate() {
        if filter.as_ref().is_some_and(|f| !name.contains(f.as_str())) {
            continue;
        }
        let (passed, stderr) = toolchain::run_test(&out, i)?;
        if passed {
            ok += 1;
            println!("test {name} ... ok");
        } else {
            bad += 1;
            println!("test {name} ... LỖI");
            // includes the panic location line (`  tại file:l:c`) so a failing test points at its line
            for line in stderr.lines() {
                println!("    {line}");
            }
        }
    }
    println!("kết quả: {ok} đạt, {bad} lỗi");
    Ok(ExitCode::from(u8::from(bad > 0)))
}

/// `.dg` files in `dir` (subdirs too when `recursive`), sorted.
fn dg_files(dir: &Path, recursive: bool, out: &mut Vec<PathBuf>) -> Result<(), String> {
    let rd =
        std::fs::read_dir(dir).map_err(|e| format!("không đọc được {}: {e}", dir.display()))?;
    let mut entries: Vec<PathBuf> = rd.filter_map(|e| e.ok().map(|e| e.path())).collect();
    entries.sort();
    for p in entries {
        if p.is_dir() {
            if recursive {
                dg_files(&p, true, out)?;
            }
        } else if source::is_source(&p.to_string_lossy()) {
            out.push(p);
        }
    }
    Ok(())
}

/// `dg fmt [--check] [file|dir...]`.
fn fmt_cmd(args: &[String]) -> Result<ExitCode, String> {
    let check = args.iter().any(|a| a == "--check");
    let mut files = vec![];
    let paths: Vec<&String> = args.iter().filter(|a| *a != "--check").collect();
    for a in &paths {
        if a.starts_with('-') {
            return Err(format!("tùy chọn không hợp lệ: `{a}`"));
        }
        let p = PathBuf::from(a);
        if p.is_dir() {
            dg_files(&p, true, &mut files)?;
        } else {
            files.push(p);
        }
    }
    if paths.is_empty() {
        if Path::new("dg.toml").is_file() {
            dg_files(Path::new("src"), true, &mut files)?;
        } else {
            dg_files(Path::new("."), false, &mut files)?;
        }
    }
    let mut failed = false;
    for f in &files {
        let src = match std::fs::read_to_string(f) {
            Ok(s) => s,
            Err(e) => {
                eprintln!("lỗi: không đọc được `{}`: {e}", f.display());
                failed = true;
                continue;
            }
        };
        // one separator style on every host (Windows would mix `\` from read_dir with `/` from args)
        let shown = f.display().to_string().replace('\\', "/");
        match dg_fmt::format(&src) {
            Err(e) => {
                eprintln!("lỗi: {shown}: {e}");
                failed = true;
            }
            Ok(new) if new == src => {}
            Ok(_) if check => {
                println!("{shown}");
                failed = true;
            }
            Ok(new) => {
                std::fs::write(f, new)
                    .map_err(|e| format!("không ghi được `{}`: {e}", f.display()))?;
                println!("đã định dạng: {shown}");
            }
        }
    }
    Ok(ExitCode::from(u8::from(failed)))
}

/// `dg add <name>`: appends a built-in `[c-deps.<name>]` table to dg.toml and locks it.
fn add_cmd(name: &str) -> Result<(), String> {
    let Some((_, table)) = cdeps::CATALOG.iter().find(|(n, _)| *n == name) else {
        let names: Vec<_> = cdeps::CATALOG.iter().map(|(n, _)| *n).collect();
        return Err(format!(
            "`{name}` không có trong danh mục C dep có sẵn ({}); gói Dungeon cần registry (giai đoạn 5)",
            names.join(", ")
        ));
    };
    let text = std::fs::read_to_string("dg.toml").map_err(|_| {
        "không thấy dg.toml trong thư mục hiện tại (tạo project bằng `dg new`)".to_string()
    })?;
    let os = host_target()?.os;
    if cdeps::parse_manifest(&text, os)?
        .c_deps
        .iter()
        .any(|d| d.name == name)
    {
        println!("dg.toml đã có [c-deps.{name}]");
        return Ok(());
    }
    let mut new = text.clone();
    if !new.is_empty() && !new.ends_with('\n') {
        new.push('\n');
    }
    new.push('\n');
    new.push_str(table);
    let dep = cdeps::parse_manifest(&new, os)?
        .c_deps
        .into_iter()
        .find(|d| d.name == name)
        .ok_or("lỗi nội bộ: bảng trong danh mục không hợp lệ")?;
    std::fs::write("dg.toml", new).map_err(|e| format!("không ghi được dg.toml: {e}"))?;
    cdeps::lock_dep(Path::new("."), &dep)?;
    println!("đã thêm [c-deps.{name}] vào dg.toml");
    Ok(())
}

fn toolchain_cmd(args: &[String]) -> ExitCode {
    let rest = args.get(1..).unwrap_or_default();
    match args.first().map(String::as_str) {
        Some("verify") if rest.iter().all(|a| setup::is_component(a)) => {
            return setup::verify(rest).unwrap_or_else(fail);
        }
        Some("remove") => return setup::remove(rest).unwrap_or_else(fail),
        _ => {}
    }
    let res = match args.first().map(|s| s.as_str()) {
        Some("install") => setup::install_components(rest),
        Some("list") => setup::list(rest),
        Some("cc") => (|| {
            let o = parse_opts(&args[1..])?;
            let file = o.file.clone().ok_or("thiếu file .c")?;
            let target = match &o.target {
                Some(t) => find_target(t)?,
                None => host_target()?,
            };
            let src = std::fs::read_to_string(&file).map_err(|e| format!("không đọc được `{file}`: {e}"))?;
            let stem = Path::new(&file).file_stem().and_then(|s| s.to_str()).unwrap_or("out").to_string();
            // In a project dir, link the c-deps too (lets C deps be tested without the front end).
            let manifest = cwd_manifest(target)?;
            let base = match manifest {
                Some(_) => PathBuf::new(),
                None => Path::new(&file).parent().unwrap_or(Path::new("")).to_path_buf(),
            };
            let (_, env, deps) = deps_setup(&base, manifest.as_ref())?;
            let objects = toolchain::build_objects(&deps, target, o.release)?;
            let input = Input { name: file, src: String::new(), stem, root: base.clone(), base, manifest: None };
            let out = out_path(&o, &input, target);
            toolchain::compile_c(&src, &out, target, o.release, &env, &objects)?;
            println!("{}", out.display());
            Ok(())
        })(),
        Some("keygen") => match &args[1..] {
            [dir] => release::keygen(Path::new(dir)),
            _ => Err("cách dùng: dg toolchain keygen <thư mục>".into()),
        },
        Some("sign") => match &args[1..] {
            [file, k, key] if k == "--key" => release::sign_file(Path::new(file), Path::new(key)),
            _ => Err("cách dùng: dg toolchain sign <file> --key <khóa>".into()),
        },
        Some("verify") => match &args[1..] {
            [file] => release::verify_file(Path::new(file)).map(|_| println!("chữ ký hợp lệ")),
            _ => Err("cách dùng: dg toolchain verify <file>".into()),
        },
        _ => Err("cách dùng: dg toolchain list | install | verify | remove | keygen | sign | cc <file.c> [--release] [--target X] [-o out]".into()),
    };
    res.map_or_else(fail, |_| ExitCode::SUCCESS)
}

fn bindgen_cmd(args: &[String]) -> Result<(), String> {
    let o = parse_opts(args)?;
    let header = o
        .file
        .ok_or("cách dùng: dg bindgen <header.h|crate> [--target X]")?;
    let target = match &o.target {
        Some(t) => find_target(t)?,
        None => host_target()?,
    };
    let manifest = cwd_manifest(target)?;
    let (_, env, _) = deps_setup(Path::new(""), manifest.as_ref())?;
    let crate_header = format!("{header}{}", cdeps::RUST_BINDING);
    let asked = match cdeps::is_cpp_header(&header) {
        true => format!("{header}{}", cdeps::CPP_BINDING),
        false if env.rust.direct(&crate_header).is_some() => crate_header,
        false => header,
    };
    let b = cdeps::binding(&env, target, &asked, true)?;
    print!("{}", b.dg_src);
    // Hundreds of compiler/system names: one summary line per such reason.
    let folded = [dg_cbind::R_BASELINE, dg_cbind::R_NOT_PROJECT];
    for s in b
        .skipped
        .iter()
        .filter(|s| !folded.contains(&s.why.as_str()))
    {
        if s.fix.starts_with("viết `") {
            println!("# {} là {}", s.name, s.why);
            continue;
        }
        if s.through_functions {
            println!("# {}: {}; {}", s.name, s.why, s.fix);
            continue;
        }
        println!("# bỏ qua: {} — {}", s.name, s.why);
        if s.noted {
            let fix = s.fix.replace(dg_cbind::WRAPPER_PLACE, "");
            println!("#   cách làm: {fix}");
        }
    }
    if b.skipped.iter().any(|s| s.noted) {
        let place = dg_cbind::WRAPPER_PLACE.replace("; đặt hàm bọc", ": đặt");
        println!("# mọi hàm bọc{}", cdeps::for_language(&place, &asked));
    }
    for r in folded {
        let n = b.skipped.iter().filter(|s| s.why == r).count();
        if n > 0 {
            println!("# bỏ qua: {n} tên — {r}");
        }
    }
    Ok(())
}

fn new_project(name: &str) -> Result<(), String> {
    if !valid_name(name) {
        return Err(format!(
            "tên project `{name}` không hợp lệ (chỉ dùng chữ, số, `_`, `-`)"
        ));
    }
    let root = Path::new(name);
    if root.exists() {
        return Err(format!("`{name}` đã tồn tại"));
    }
    let io = |e: std::io::Error| format!("không tạo được project: {e}");
    std::fs::create_dir_all(root.join("src")).map_err(io)?;
    std::fs::write(
        root.join("dg.toml"),
        format!("[package]\nname = \"{name}\"\nversion = \"0.1.0\"\n"),
    )
    .map_err(io)?;
    std::fs::write(
        root.join("src").join("main.dg"),
        format!("fn main():\n    let name = \"{name}\"\n    print(f\"Xin chào từ {{name}}!\")\n"),
    )
    .map_err(io)?;
    println!("đã tạo project `{name}` (cd {name} && dg run)");
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn opts() {
        let a: Vec<String> = ["f.dg", "--release", "--target", "wasm32", "--", "-x", "y"]
            .iter()
            .map(|s| s.to_string())
            .collect();
        let o = parse_opts(&a).unwrap();
        assert_eq!(
            (
                o.file.as_deref(),
                o.release,
                o.target.as_deref(),
                o.rest.len()
            ),
            (Some("f.dg"), true, Some("wasm32"), 2)
        );
        assert!(host_target().is_ok());
    }
}
