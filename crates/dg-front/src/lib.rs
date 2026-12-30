//! Name resolution, type checking, ownership checking, lowering AST -> IR. Owner: frontend agent.
#![forbid(unsafe_code)]
use dg_ast::{Diag, FileId, Module, Severity, SourceMap, Span};
use std::collections::HashMap;

mod borrowck;
mod check;
mod compare;
mod exhaust;
mod lower;
mod resolve;
mod types;

pub use check::{BUILTIN_FNS, UNFINISHED_NAME};
pub use resolve::{CPP_BINDING, FN_ATTRIBUTES, RUST_BINDING};

/// Compile-time target info used by `when os == "linux":` and std layering.
#[derive(Clone, Debug)]
pub struct TargetInfo {
    pub os: String,   // "linux" | "windows" | "macos" | "wasi" | "none"
    pub arch: String, // "x86_64" | "aarch64" | "riscv64" | "wasm32"
}

pub struct Output {
    pub program: dg_ir::Program,
    pub warnings: Vec<Diag>,
    /// Span of every `unsafe:` block in user code (main file), in source order (S6).
    pub unsafe_blocks: Vec<Span>,
    pub to_verify: Option<ToVerify>,
}

pub struct ToVerify {
    pub program: dg_ir::Program,
    pub functions: Vec<(dg_ir::FuncId, String)>,
    pub never_instantiated: Vec<(String, String)>,
}

pub struct HoverInfo {
    pub span: Span,
    pub text: String,
}

/// A name use found by the checker (editor features: references, rename, definition).
#[derive(Clone, Debug)]
pub struct RefInfo {
    /// Text range containing the name; the name is its first (`first`) or last occurrence.
    pub span: Span,
    pub name: String,
    /// Declaration span (identifies the symbol: `FnDecl.span`, field/variant span, binding span).
    pub def: Span,
    pub first: bool,
    /// Enum written before a variant (`Shape` in `Shape.Circle`).
    pub parent: Option<(String, Span)>,
}

/// One completion candidate after `recv.`.
#[derive(Clone, Debug)]
pub struct Member {
    pub label: String,
    /// `field`, `method`, `function`, `struct`, `enum`, `variant`, `const`, `module`, `trait`.
    pub kind: &'static str,
    pub detail: String,
}

/// Members offered at the `.name` expression ending at `span.hi`.
#[derive(Clone, Debug)]
pub struct MemberSet {
    pub span: Span,
    pub items: Vec<Member>,
}

pub struct Analysis {
    pub diags: Vec<Diag>,
    pub hovers: Vec<HoverInfo>,
    pub refs: Vec<RefInfo>,
    pub members: Vec<MemberSet>,
}

const PRELUDE_SRC: &str = include_str!("../std/prelude.dg");
const FS_SRC: &str = include_str!("../std/fs.dg");
const THREAD_SRC: &str = include_str!("../std/thread.dg");
const TASK_SRC: &str = include_str!("../std/task.dg");
const RANDOM_SRC: &str = include_str!("../std/random.dg");
const IO_SRC: &str = include_str!("../std/io.dg");
const OS_SRC: &str = include_str!("../std/os.dg");
const PATH_SRC: &str = include_str!("../std/path.dg");
const TIME_SRC: &str = include_str!("../std/time.dg");
const WIDTH_SRC: &str = include_str!("../std/width.dg");
const KEYS_SRC: &str = include_str!("../std/keys.dg");
const EDITOR_SRC: &str = include_str!("../std/editor.dg");
const FOREIGN_SRC: &str = include_str!("../std/foreign.dg");
const DTLS_SRC: &str = include_str!("../std/dtls.dg");
const YAML_SRC: &str = include_str!("../std/yaml.dg");
const QR_SRC: &str = include_str!("../std/qr.dg");
const DIFF_SRC: &str = include_str!("../std/diff.dg");
const SQLITE_SRC: &str = include_str!("../std/sqlite.dg");
const IMAGE_SRC: &str = include_str!("../std/image.dg");
const FONT_SRC: &str = include_str!("../std/font.dg");
const GRAPHICS_SRC: &str = include_str!("../std/graphics.dg");
const SDP_SRC: &str = include_str!("../std/sdp.dg");
const ICE_SRC: &str = include_str!("../std/ice.dg");
const TURN_SRC: &str = include_str!("../std/turn.dg");
const SCTP_SRC: &str = include_str!("../std/sctp.dg");
const SRTP_SRC: &str = include_str!("../std/srtp.dg");
const RTP_SRC: &str = include_str!("../std/rtp.dg");
const WEBRTC_SRC: &str = include_str!("../std/webrtc.dg");
const GLOBS_SRC: &str = include_str!("../std/globs.dg");
const IGNORE_SRC: &str = include_str!("../std/ignore.dg");
const GREP_SRC: &str = include_str!("../std/grep.dg");
const TERM_SRC: &str = include_str!("../std/term.dg");
const PROCESS_SRC: &str = include_str!("../std/process.dg");
const GZIP_SRC: &str = include_str!("../std/gzip.dg");
const POOL_SRC: &str = include_str!("../std/pool.dg");
const CRYPTO_SRC: &str = include_str!("../std/crypto.dg");
const JSON_SRC: &str = include_str!("../std/json.dg");
const MATH_SRC: &str = include_str!("../std/math.dg");
const NET_SRC: &str = include_str!("../std/net.dg");
const HTTP_SRC: &str = include_str!("../std/http.dg");
const HTML_SRC: &str = include_str!("../std/html.dg");
const WS_SRC: &str = include_str!("../std/ws.dg");
const H2_SRC: &str = include_str!("../std/h2.dg");
const FETCH_SRC: &str = include_str!("../std/fetch.dg");
const BASE64_SRC: &str = include_str!("../std/base64.dg");
const TOML_SRC: &str = include_str!("../std/toml.dg");
const PYTHON_SRC: &str = include_str!("../std/python.dg");
const REGEX_SRC: &str = include_str!("../std/regex.dg");
const UNICODE_SRC: &str = include_str!("../std/unicode.dg");
const BIN_SRC: &str = include_str!("../std/bin.dg");

const STD: &[(&str, &str)] = &[
    ("fs", FS_SRC),
    ("thread", THREAD_SRC),
    ("task", TASK_SRC),
    ("random", RANDOM_SRC),
    ("io", IO_SRC),
    ("os", OS_SRC),
    ("path", PATH_SRC),
    ("time", TIME_SRC),
    ("width", WIDTH_SRC),
    ("keys", KEYS_SRC),
    ("editor", EDITOR_SRC),
    ("foreign", FOREIGN_SRC),
    ("dtls", DTLS_SRC),
    ("yaml", YAML_SRC),
    ("qr", QR_SRC),
    ("diff", DIFF_SRC),
    ("sqlite", SQLITE_SRC),
    ("image", IMAGE_SRC),
    ("font", FONT_SRC),
    ("graphics", GRAPHICS_SRC),
    ("sdp", SDP_SRC),
    ("ice", ICE_SRC),
    ("turn", TURN_SRC),
    ("sctp", SCTP_SRC),
    ("srtp", SRTP_SRC),
    ("rtp", RTP_SRC),
    ("webrtc", WEBRTC_SRC),
    ("globs", GLOBS_SRC),
    ("ignore", IGNORE_SRC),
    ("grep", GREP_SRC),
    ("term", TERM_SRC),
    ("process", PROCESS_SRC),
    ("crypto", CRYPTO_SRC),
    ("gzip", GZIP_SRC),
    ("pool", POOL_SRC),
    ("json", JSON_SRC),
    ("math", MATH_SRC),
    ("net", NET_SRC),
    ("http", HTTP_SRC),
    ("html", HTML_SRC),
    ("ws", WS_SRC),
    ("h2", H2_SRC),
    ("fetch", FETCH_SRC),
    ("base64", BASE64_SRC),
    ("toml", TOML_SRC),
    ("python", PYTHON_SRC),
    ("regex", REGEX_SRC),
    ("unicode", UNICODE_SRC),
    ("bin", BIN_SRC),
];

fn std_src(name: &str) -> Option<&'static str> {
    let found = STD.iter().find(|(module, _)| *module == name);
    found.map(|(_, src)| *src)
}

pub fn std_modules() -> impl Iterator<Item = &'static str> {
    STD.iter().map(|(module, _)| *module)
}

fn finish(mut diags: Vec<Diag>) -> Vec<Diag> {
    diags.sort_by_key(|d| (d.span.file, d.span.lo, d.span.hi));
    let mut seen = std::collections::HashSet::new();
    diags.retain(|d| seen.insert((d.span.file, d.span.lo, d.span.hi, d.msg.clone())));
    diags
}

/// Resolves the header of `import c "x.h"` to the Dungeon source of its binding module
/// (generated by `dg-cbind`, format in DESIGN.md "Giai đoạn 3"). Supplied by the CLI, which
/// runs `zig translate-c`; `Err(msg)` becomes a diagnostic on the import. `None` passed to
/// `compile`/`analyze` = `import c` is reported as unavailable.
pub type CHeaders<'a> = &'a dyn Fn(&str) -> Result<CBinding, String>;

#[derive(Clone, Default, PartialEq, Eq, Hash)]
pub struct CBinding {
    pub source: String,
    pub skipped: CSkipped,
    pub header: Option<String>,
    pub foreign: bool,
}

/// C names (`f`, or `Struct.field`) that the binding left out: name to (cause, what to do instead).
pub type CSkipped = std::collections::BTreeMap<String, (String, String)>;

impl From<&str> for CBinding {
    fn from(source: &str) -> CBinding {
        CBinding {
            source: source.to_string(),
            skipped: CSkipped::new(),
            ..CBinding::default()
        }
    }
}

/// Resolves `import a.b` (not `std`) to `(file name for diagnostics, source)` of `a/b.dg`: the
/// argument is the dotted path `"a.b"`. Supplied by the CLI/LSP, which read the files (the front end never touches the
/// filesystem); `Err(msg)` becomes a diagnostic on the import. `None` = user imports are
/// reported as unsupported.
pub type ModuleLoader<'a> = &'a dyn Fn(&str) -> Result<(String, String), String>;

/// Everything the front end may ask its host for.
#[derive(Clone, Copy, Default)]
pub struct Loaders<'a> {
    pub c_headers: Option<CHeaders<'a>>,
    pub modules: Option<ModuleLoader<'a>>,
    pub python: Option<&'a str>,
    pub packages: &'a [String],
}

/// Front end entry. `main_file` is already in `sm`; std modules (embedded with include_str!)
/// and C binding modules are added to `sm` by this function as needed. Errors are returned
/// sorted by position.
pub fn compile(
    sm: &mut SourceMap,
    main_file: FileId,
    target: &TargetInfo,
    c_headers: Option<CHeaders>,
) -> Result<Output, Vec<Diag>> {
    run_pipeline(sm, main_file, target, ch(c_headers), false, Mode::Normal).0
}

/// Test mode (`dg test`): like `compile`, but `main` is optional and not run; every
/// `@test fn name():` of the main file and of the project modules it imports (not of std or of
/// `[deps]` packages) is checked, lowered and listed in `Program.tests`.
/// No `@test` fn → error "không có hàm `@test` nào".
pub fn compile_tests(
    sm: &mut SourceMap,
    main_file: FileId,
    target: &TargetInfo,
    c_headers: Option<CHeaders>,
) -> Result<Output, Vec<Diag>> {
    run_pipeline(sm, main_file, target, ch(c_headers), false, Mode::Tests).0
}

/// Python mode (`dg build --python`): like `compile`, but `main` is optional and not run; every
/// `@export_python fn` of the main file is checked against the allowed signatures, lowered and
/// listed in `Program.exports`. None → error "không có hàm `@export_python` nào".
pub fn compile_python(
    sm: &mut SourceMap,
    main_file: FileId,
    target: &TargetInfo,
    c_headers: Option<CHeaders>,
) -> Result<Output, Vec<Diag>> {
    run_pipeline(sm, main_file, target, ch(c_headers), false, Mode::Python).0
}

/// Which kind of build the front end prepares (see `compile`, `compile_tests`, `compile_python`).
#[derive(Clone, Copy, PartialEq)]
pub enum Mode {
    Normal,
    Tests,
    Python,
    /// A file with no `main` (a module imported by others, opened on its own in the editor):
    /// checked like a program but a missing `main` is not an error. Never built or run.
    Library,
    Verify,
    DespiteErrors,
}

/// Like `compile`/`compile_tests`/`compile_python` (by `mode`), with user-module loading.
pub fn compile_with(
    sm: &mut SourceMap,
    main_file: FileId,
    target: &TargetInfo,
    loaders: Loaders,
    mode: Mode,
) -> Result<Output, Vec<Diag>> {
    run_pipeline(sm, main_file, target, loaders, false, mode).0
}

/// Like `analyze`, with user-module loading.
pub fn analyze_with(
    sm: &mut SourceMap,
    main_file: FileId,
    target: &TargetInfo,
    loaders: Loaders,
) -> Analysis {
    let (result, hovers, extra) = run_pipeline(sm, main_file, target, loaders, true, Mode::Normal);
    let diags = match result {
        Ok(output) => output.warnings,
        Err(diags) => diags,
    };
    Analysis {
        diags,
        hovers,
        refs: extra.refs,
        members: extra.members,
    }
}

/// Analyze a source file and collect hover information alongside the normal diagnostics.
pub fn analyze(
    sm: &mut SourceMap,
    main_file: FileId,
    target: &TargetInfo,
    c_headers: Option<CHeaders>,
) -> Analysis {
    let (result, hovers, extra) =
        run_pipeline(sm, main_file, target, ch(c_headers), true, Mode::Normal);
    let diags = match result {
        Ok(output) => output.warnings,
        Err(diags) => diags,
    };
    Analysis {
        diags,
        hovers,
        refs: extra.refs,
        members: extra.members,
    }
}

fn is_name(s: &str) -> bool {
    !s.starts_with(|c: char| c.is_ascii_digit())
        && !s.is_empty()
        && s.chars().all(|c| c.is_alphanumeric() || c == '_')
}

fn python_module(name: &str, host: &str) -> String {
    let host = host
        .replace('\\', "\\\\")
        .replace('"', "\\\"")
        .replace('\n', "\\n");
    format!(
        r#"import std.python

## Gọi hàm `name` của module Python `{name}`; tên có thể có dấu chấm (`linalg.norm`).
fn call(name: str, args: list[python.Value]) -> Result[python.Value, python.Error]:
    return python.invoke("{host}", "{name}", name, true, args, {{}})

## Như `call`, thêm đối số có tên.
fn call_named(name: str, args: list[python.Value], named: dict[str, python.Value]) -> Result[python.Value, python.Error]:
    return python.invoke("{host}", "{name}", name, true, args, named)

## Giá trị của `name` trong module Python `{name}`, không gọi.
fn get(name: str) -> Result[python.Value, python.Error]:
    return python.invoke("{host}", "{name}", name, false, [], {{}})
"#
    )
}

pub(crate) fn header_shown(h: &str) -> String {
    if let Some(name) = h.strip_suffix(resolve::RUST_BINDING) {
        return format!("crate Rust \"{name}\"");
    }
    match h.strip_suffix(resolve::CPP_BINDING) {
        Some(h) => format!("header C++ \"{h}\""),
        None => format!("header C \"{h}\""),
    }
}

fn ch(c_headers: Option<CHeaders>) -> Loaders {
    Loaders {
        c_headers,
        modules: None,
        python: None,
        packages: &[],
    }
}

#[derive(Default)]
struct Extra {
    refs: Vec<RefInfo>,
    members: Vec<MemberSet>,
}

fn run_pipeline(
    sm: &mut SourceMap,
    main_file: FileId,
    target: &TargetInfo,
    loaders: Loaders,
    collect_hovers: bool,
    mode: Mode,
) -> (Result<Output, Vec<Diag>>, Vec<HoverInfo>, Extra) {
    let test_mode = mode == Mode::Tests;
    let c_headers = loaders.c_headers;
    let mut diags: Vec<Diag> = vec![];
    let mut hovers = vec![];
    let mut hover_spans = std::collections::HashSet::new();
    let mut next_id = 0;
    let mut parse = |sm: &mut SourceMap, file: FileId, diags: &mut Vec<Diag>| -> Option<Module> {
        let src = sm.get(file).src.clone();
        match dg_parse::parse_file(file, &src, &mut next_id) {
            Ok(m) => Some(m),
            Err(mut d) => {
                diags.append(&mut d);
                None
            }
        }
    };
    let pf = sm.add("<std>/prelude.dg", PRELUDE_SRC);
    let prelude = parse(sm, pf, &mut diags);
    let main = parse(sm, main_file, &mut diags);
    let (Some(prelude), Some(main)) = (prelude, main) else {
        return (Err(finish(diags)), hovers, Extra::default());
    };
    let mut unsafe_blocks = resolve::module_unsafe_spans(&main);
    let mut mods: Vec<(String, Module, resolve::ModKind)> = vec![
        ("prelude".into(), prelude, resolve::ModKind::Std),
        (String::new(), main, resolve::ModKind::User),
    ];
    // user modules, breadth first from main; `edges` (importer -> imports) finds cycles
    let mut edges: HashMap<String, Vec<(String, Span)>> = HashMap::new();
    let mut seen_user: Vec<String> = vec![];
    let mut qi = 1;
    while qi < mods.len() {
        let from = mods[qi].0.clone();
        let imports = resolve::user_imports(&mods[qi].1, target);
        qi += 1;
        for (path, span) in imports {
            let name = path.join(".");
            edges
                .entry(from.clone())
                .or_default()
                .push((name.clone(), span));
            if seen_user.contains(&name) {
                continue;
            }
            seen_user.push(name.clone());
            if name == "prelude" || std_src(&name).is_some() {
                diags.push(
                    Diag::error(
                        span,
                        format!("tên module `{name}` trùng với module thư viện chuẩn"),
                    )
                    .help(format!(
                        "đổi tên file, hoặc dùng `import std.{name}` cho thư viện chuẩn"
                    )),
                );
                continue;
            }
            let Some(load) = loaders.modules else {
                diags.push(resolve::unsupported(
                    span,
                    &format!("import module `{name}` ngoài thư viện chuẩn"),
                    4,
                ));
                continue;
            };
            match load(&name) {
                Ok((file, src)) => {
                    let f = sm.add(file, src);
                    if let Some(m) = parse(sm, f, &mut diags) {
                        unsafe_blocks.extend(resolve::module_unsafe_spans(&m));
                        mods.push((name, m, resolve::ModKind::User));
                    }
                }
                Err(msg) => diags.push(
                    Diag::error(span, format!("không nạp được module `{name}`: {msg}")).help(
                        format!(
                            "tạo file `{}.dg` cạnh file chính (project: trong `src/`)",
                            path.join("/")
                        ),
                    ),
                ),
            }
        }
    }
    let mut cycles = vec![];
    find_cycle(
        "",
        &edges,
        &mut vec![],
        &mut std::collections::HashSet::new(),
        &mut cycles,
    );
    diags.extend(cycles);
    let mut py_names: Vec<String> = vec![];
    for i in 1..mods.len() {
        for (name, span) in resolve::py_imports(&mods[i].1, target) {
            let Some(host) = loaders.python else {
                diags.push(Diag::error(span, "gọi Python cần khai báo Python của máy này").help(
                    "thêm `python = \"python3\"` vào `[host-deps]` trong dg.toml; đích js, wasm và `--python` không gọi được Python",
                ));
                continue;
            };
            let Some(name) = name else { continue };
            unsafe_blocks.push(span);
            if !name.split('.').all(is_name) {
                let msg = format!("tên module Python `{name}` không hợp lệ");
                diags.push(Diag::error(span, msg));
                continue;
            }
            if py_names.contains(&name) {
                continue;
            }
            let file = sm.add(format!("<py>/{name}.dg"), python_module(&name, host));
            if let Some(m) = parse(sm, file, &mut diags) {
                mods.push((format!("py:{name}"), m, resolve::ModKind::Std));
            }
            py_names.push(name);
        }
    }
    // C bindings: one callback call per distinct header, module named by its header
    let c_imports: Vec<(String, Span)> = mods[1..]
        .iter()
        .filter(|(_, _, k)| *k == resolve::ModKind::User)
        .flat_map(|(_, m, _)| resolve::c_imports(m, target))
        .collect();
    let mut c_header_list: Vec<String> = vec![];
    let mut c_skipped = HashMap::new();
    let mut asked = std::collections::HashSet::new();
    for (mut h, span) in c_imports {
        if c_header_list.contains(&h) || !asked.insert(h.clone()) {
            continue;
        }
        if target.os == "none" {
            diags.push(
                Diag::error(
                    span,
                    format!("{} không dùng được trên target js: thư viện C/C++ chỉ có ở chương trình native", header_shown(&h)),
                )
                .help("build cho target native (bỏ `--target js`), hoặc đặt import trong `when os != \"none\":` rồi dùng mã Dungeon thuần cho js"),
            );
            c_header_list.push(h);
            continue;
        }
        let src = match c_headers {
            Some(cb) => cb(&h),
            None => Err("không có công cụ đọc header C trong ngữ cảnh này".into()),
        };
        match src {
            Ok(binding) => {
                if binding.foreign {
                    unsafe_blocks.push(span);
                }
                h = binding.header.unwrap_or(h);
                if c_header_list.contains(&h) {
                    continue;
                }
                c_skipped.insert(h.clone(), binding.skipped);
                let cpp = h.strip_suffix(resolve::CPP_BINDING);
                let shown = match (cpp, h.strip_suffix(resolve::RUST_BINDING)) {
                    (Some(cpp), _) => format!("<c++>/{cpp}.dg"),
                    (_, Some(krate)) => format!("<rust>/{krate}.dg"),
                    _ => format!("<c>/{h}.dg"),
                };
                let f = sm.add(shown, binding.source);
                if let Some(m) = parse(sm, f, &mut diags) {
                    mods.push((h.clone(), m, resolve::ModKind::C));
                }
            }
            Err(msg) => diags.push(
                Diag::error(span, format!("không nạp được {}: {msg}", header_shown(&h)))
                    .help(match h.ends_with(resolve::RUST_BINDING) {
                        true => "khai báo crate trong `[rust-deps]` của dg.toml, ví dụ `regex = \"1\"`, và cho phép cargo chạy nó",
                        false => "kiểm tra tên header và thư mục include (`include` của `[c-deps]` trong dg.toml)",
                    }),
            ),
        }
        c_header_list.push(h);
    }
    let mut imported: Vec<String> = mods[1..]
        .iter()
        .flat_map(|(_, m, _)| resolve::std_imports(m))
        .collect();
    imported.dedup();
    imported.reverse();
    while let Some(name) = imported.pop() {
        if mods
            .iter()
            .any(|(n, _, k)| *n == name && *k == resolve::ModKind::Std)
        {
            continue;
        }
        if let Some(src) = std_src(&name) {
            let f = sm.add(format!("<std>/{name}.dg"), src);
            match parse(sm, f, &mut diags) {
                Some(m) => {
                    imported.extend(resolve::std_imports(&m));
                    mods.push((name, m, resolve::ModKind::Std));
                }
                None => return (Err(finish(diags)), hovers, Extra::default()),
            }
        }
    }
    if diags.iter().any(|d| d.severity == Severity::Error) {
        return (Err(finish(diags)), hovers, Extra::default());
    }
    let refs: Vec<(String, &Module, resolve::ModKind)> =
        mods.iter().map(|(n, m, k)| (n.clone(), m, *k)).collect();
    let g = resolve::collect(&refs, c_skipped, target, &mut diags, collect_hovers);
    let mut members: Vec<MemberSet> = vec![];
    if collect_hovers {
        for fd in &g.fns {
            if fd.module == resolve::MAIN && fd.decl.span.file == main_file && fd.ir_name == fd.name
            {
                push_hover(
                    &mut hovers,
                    &mut hover_spans,
                    HoverInfo {
                        span: fd.decl.span,
                        text: check::function_signature(&g, fd, None),
                    },
                    main_file,
                );
            }
        }
    }

    let entry = match g.modules[resolve::MAIN].scope.get("main") {
        Some((resolve::ItemRef::Fn(f), _)) => {
            let fd = &g.fns[*f];
            let unit_ret = fd.ret == types::Ty::Unit
                || (fd.decl.is_async && fd.ret == types::Ty::Task(Box::new(types::Ty::Unit)));
            if !fd.params.is_empty() || !unit_ret || !fd.generics.is_empty() {
                diags.push(Diag::error(
                    fd.decl.span,
                    "hàm `main` phải có dạng `fn main():` (không tham số, không giá trị trả về)",
                ));
            }
            Some(*f)
        }
        _ if test_mode || matches!(mode, Mode::Python | Mode::Library | Mode::Verify) => None,
        _ => {
            diags.push(
                Diag::error(
                    Span {
                        file: main_file,
                        lo: 0,
                        hi: 0,
                    },
                    "chương trình thiếu hàm `main`",
                )
                .help("thêm `fn main():` làm điểm vào"),
            );
            None
        }
    };
    let runs_tests = |m: &resolve::ModuleInfo| {
        let first = m.name.split('.').next().unwrap_or_default();
        !m.user || !loaders.packages.iter().any(|p| p == first)
    };
    let mut tests: Vec<resolve::FnId> = (0..g.fns.len())
        .filter(|&f| g.fns[f].is_test && runs_tests(&g.modules[g.fns[f].module]))
        .collect();
    tests.sort_by_key(|&f| (g.fns[f].module, g.fns[f].decl.span.lo));
    if test_mode && tests.is_empty() {
        diags.push(
            Diag::error(
                Span {
                    file: main_file,
                    lo: 0,
                    hi: 0,
                },
                "không có hàm `@test` nào",
            )
            .help("thêm `@test` trước một hàm `fn tên():` dùng `assert(...)`"),
        );
    }

    let mut exports: Vec<resolve::FnId> = vec![];
    if mode == Mode::Python {
        exports = (0..g.fns.len())
            .filter(|&f| g.fns[f].export_python)
            .collect();
        exports.sort_by_key(|&f| g.fns[f].decl.span.lo);
        for &f in &exports {
            check::check_export(&g, f, &mut diags);
        }
        if exports.is_empty() {
            diags.push(
                Diag::error(
                    Span {
                        file: main_file,
                        lo: 0,
                        hi: 0,
                    },
                    "không có hàm `@export_python` nào",
                )
                .help("thêm `@export_python` trước một hàm `fn tên(...) -> ...:`"),
            );
        }
    }

    // check every non-generic fn, then generic instances on demand (template style)
    let mut ids: HashMap<(resolve::FnId, Vec<types::Ty>), usize> = HashMap::new();
    let mut order: Vec<(resolve::FnId, Vec<types::Ty>)> = vec![];
    let request =
        |k: (resolve::FnId, Vec<types::Ty>), ids: &mut HashMap<_, _>, order: &mut Vec<_>| {
            if !ids.contains_key(&k) {
                ids.insert(k.clone(), order.len());
                order.push(k);
            }
        };
    for (f, fd) in g.fns.iter().enumerate() {
        // C functions are requested by their callers (bindings declare hundreds)
        if fd.generics.is_empty() && !fd.c_abi {
            request((f, vec![]), &mut ids, &mut order);
        }
    }
    let main_src = sm.get(main_file).src.as_str();
    // bounds are enforced once per generic fn, checked against its own parameters
    let mut bad_generic = std::collections::HashSet::new();
    for (f, fd) in g.fns.iter().enumerate() {
        if !fd.generics.is_empty() {
            let params: Vec<types::Ty> = (0..fd.generics.len() as u32)
                .map(types::Ty::Param)
                .collect();
            let before = diags.len();
            let (_, fn_hovers, fn_members) = check::check_fn(
                &g,
                f,
                &params,
                &mut diags,
                &mut vec![],
                main_file,
                main_src,
                collect_hovers,
            );
            members.extend(fn_members);
            for hover in fn_hovers {
                push_hover(&mut hovers, &mut hover_spans, hover, main_file);
            }
            if diags[before..]
                .iter()
                .any(|d| d.severity == Severity::Error)
            {
                bad_generic.insert(f);
            }
        }
    }
    let mut callers: Vec<Option<(usize, dg_ast::Span)>> = vec![None; order.len()];
    let mut tables = vec![];
    let mut i = 0;
    while i < order.len() {
        let (f, targs) = order[i].clone();
        if bad_generic.contains(&f) {
            tables.push(None);
            i += 1;
            continue;
        }
        let mut reqs = vec![];
        let before = diags.len();
        let (table, fn_hovers, fn_members) = check::check_fn(
            &g,
            f,
            &targs,
            &mut diags,
            &mut reqs,
            main_file,
            main_src,
            collect_hovers,
        );
        members.extend(fn_members);
        for hover in fn_hovers {
            push_hover(&mut hovers, &mut hover_spans, hover, main_file);
        }
        tables.push(Some(table));
        blame_caller(&mut diags, before, i, &callers, sm);
        let known = order.len();
        for (callee, targs, span) in reqs {
            request((callee, targs), &mut ids, &mut order);
            callers.resize(order.len(), Some((i, span)));
        }
        i += 1;
        if order.len() > 5000
            || order[known..]
                .iter()
                .any(|(_, targs)| types::too_big(targs))
        {
            diags.push(Diag::error(
                g.fns[f].decl.span,
                "quá nhiều bản đơn hình hóa (generic đệ quy vô hạn?)",
            ));
            break;
        }
    }
    let lower_anyway = mode == Mode::DespiteErrors
        && tables.len() == order.len()
        && tables.iter().all(|t| t.is_some());
    if !lower_anyway && diags.iter().any(|d| d.severity == Severity::Error) {
        let refs = g.refs.take().unwrap_or_default();
        return (Err(finish(diags)), hovers, Extra { refs, members });
    }

    let mut pb = lower::ProgB::new(&g, ids.clone(), &*sm);
    let mut funcs = vec![];
    for ((f, targs), t) in order.iter().zip(&tables) {
        let fd = &g.fns[*f];
        let name = if targs.is_empty() {
            fd.ir_name.clone()
        } else {
            format!(
                "{}[{}]",
                fd.ir_name,
                targs
                    .iter()
                    .map(|t| g.ty_name(t))
                    .collect::<Vec<_>>()
                    .join(", ")
            )
        };
        funcs.push(lower::lower_fn(
            &mut pb,
            *f,
            targs,
            t.as_ref().unwrap(),
            name,
        ));
    }
    funcs.extend(pb.lambdas.drain(..).map(|f| f.expect("lambda lowered")));
    let tests: Vec<(String, usize)> = if test_mode {
        tests
            .iter()
            .map(|&f| {
                let d = &g.fns[f];
                let name = match d.module {
                    resolve::MAIN => d.name.clone(),
                    m => format!("{}.{}", g.modules[m].name, d.name),
                };
                (name, ids[&(f, vec![])])
            })
            .collect()
    } else {
        vec![]
    };
    let exports: Vec<(String, usize)> = exports
        .iter()
        .filter_map(|&f| Some((g.fns[f].name.clone(), *ids.get(&(f, vec![]))?)))
        .collect();
    let entry = match (test_mode, entry) {
        (true, _) => tests[0].1,
        (false, Some(e)) => ids[&(e, vec![])],
        // `Mode::Library` has no program to run: `entry` is a placeholder
        (false, None) if matches!(mode, Mode::Library | Mode::Verify) => 0,
        (false, None) => exports[0].1,
    };
    let spans_of_locs = pb.spans_of_locs.take();
    let locs: Vec<String> = match mode {
        Mode::Verify => g.fns.iter().map(|f| pb.loc(f.decl.span)).collect(),
        _ => vec![],
    };
    let mut program = dg_ir::Program {
        c_headers: c_header_list,
        tests,
        exports,
        types: pb.types,
        funcs,
        entry,
    };
    if let Some(spans) = spans_of_locs {
        check_no_panic(&g, &program, &order, &spans, &mut diags);
        if diags.iter().any(|d| d.severity == Severity::Error) {
            let refs = g.refs.take().unwrap_or_default();
            return (Err(finish(diags)), hovers, Extra { refs, members });
        }
    }
    let to_verify = (mode == Mode::Verify).then(|| what_to_verify(&g, &program, &order, &locs));
    dg_ir::contract::flatten(&mut program);
    (
        Ok(Output {
            program,
            warnings: finish(diags),
            unsafe_blocks,
            to_verify,
        }),
        hovers,
        Extra {
            refs: g.refs.take().unwrap_or_default(),
            members,
        },
    )
}

fn has_contract(body: &dg_ast::Block) -> bool {
    use dg_ast::StmtKind::*;
    body.stmts.iter().any(|s| match &s.kind {
        Contract(..) => true,
        If { branches, else_ } => {
            branches.iter().any(|(_, b)| has_contract(b))
                || else_.as_ref().is_some_and(has_contract)
        }
        While { body, .. } | For { body, .. } | When { body, .. } | Unsafe(body) => {
            has_contract(body)
        }
        Match { arms, .. } => arms.iter().any(|a| has_contract(&a.body)),
        _ => false,
    })
}

fn what_to_verify(
    g: &resolve::Globals,
    program: &dg_ir::Program,
    instances: &[(resolve::FnId, Vec<types::Ty>)],
    locs: &[String],
) -> ToVerify {
    let marked = |f: resolve::FnId| {
        let body = g.fns[f].decl.body.as_ref();
        g.fns[f].no_panic || body.is_some_and(has_contract)
    };
    let functions = instances.iter().enumerate();
    let lambdas = program.funcs.iter().enumerate().skip(instances.len());
    let never = (0..g.fns.len()).filter(|&f| !instances.iter().any(|(i, _)| *i == f));
    ToVerify {
        program: program.clone(),
        functions: functions
            .filter(|(_, (f, _))| marked(*f))
            .map(|(i, (f, _))| (i, locs[*f].clone()))
            .chain(
                lambdas
                    .filter(|(_, f)| dg_ir::contract::is_in(&f.body))
                    .map(|(i, f)| (i, dg_ir::contract::first_location(&f.body))),
            )
            .collect(),
        never_instantiated: never
            .filter(|&f| marked(f))
            .map(|f| (g.fns[f].name.clone(), locs[f].clone()))
            .collect(),
    }
}

fn check_no_panic(
    g: &resolve::Globals,
    program: &dg_ir::Program,
    instances: &[(resolve::FnId, Vec<types::Ty>)],
    spans: &HashMap<String, Span>,
    diags: &mut Vec<Diag>,
) {
    let marked: Vec<usize> = (0..instances.len())
        .filter(|&i| g.fns[instances[i].0].no_panic)
        .collect();
    for (&i, found) in marked.iter().zip(dg_opt::panics_in(program, &marked)) {
        let fd = &g.fns[instances[i].0];
        for risk in found {
            let span = risk.loc.and_then(|loc| spans.get(&loc).copied());
            let msg = format!(
                "`{}` được đánh dấu `@no_panic`, nhưng {}",
                program.funcs[i].name, risk.what
            );
            diags.push(Diag::error(span.unwrap_or(fd.decl.span), msg).help(risk.fix));
        }
    }
    for (f, fd) in g.fns.iter().enumerate() {
        if fd.no_panic && !marked.iter().any(|&i| instances[i].0 == f) {
            diags.push(Diag::warning(
                fd.decl.span,
                format!(
                    "`@no_panic` của `{}` chưa được kiểm: hàm generic này chưa có nơi nào gọi",
                    fd.name
                ),
            ));
        }
    }
}

/// Depth-first search for an import cycle from `node`; `stack` is the current import chain.
fn find_cycle(
    node: &str,
    edges: &HashMap<String, Vec<(String, Span)>>,
    stack: &mut Vec<String>,
    done: &mut std::collections::HashSet<String>,
    out: &mut Vec<Diag>,
) {
    stack.push(node.to_string());
    for (next, span) in edges.get(node).into_iter().flatten() {
        if let Some(i) = stack.iter().position(|n| n == next) {
            let mut chain: Vec<&str> = stack[i..].iter().map(String::as_str).collect();
            chain.push(next);
            out.push(
                Diag::error(*span, format!("vòng lặp import: {}", chain.join(" -> ")))
                    .help("tách phần dùng chung ra một module thứ ba mà cả hai cùng import"),
            );
        } else if done.insert(next.clone()) {
            find_cycle(next, edges, stack, done, out);
        }
    }
    stack.pop();
}

fn blame_caller(
    diags: &mut Vec<Diag>,
    from: usize,
    instance: usize,
    callers: &[Option<(usize, dg_ast::Span)>],
    sm: &SourceMap,
) {
    let in_std = |span: dg_ast::Span| sm.get(span.file).name.starts_with("<std>/");
    let mut at = callers[instance];
    while let Some((caller, _)) = at.filter(|(_, span)| in_std(*span)) {
        at = callers[caller];
    }
    let Some((_, span)) = at else { return };
    let Some(first) = diags[from..]
        .iter()
        .position(|d| d.severity == Severity::Error && in_std(d.span))
    else {
        return;
    };
    let mut kept = diags.split_off(from).swap_remove(first);
    kept.notes
        .insert(0, (kept.span, "lỗi phát sinh ở đây trong std".into()));
    kept.span = span;
    diags.push(kept);
}

fn push_hover(
    hovers: &mut Vec<HoverInfo>,
    seen: &mut std::collections::HashSet<(u32, u32)>,
    hover: HoverInfo,
    main_file: FileId,
) {
    if hover.span.file == main_file && seen.insert((hover.span.lo, hover.span.hi)) {
        hovers.push(hover);
    }
}

/// Embedded std module source (`prelude` included), for editor "go to definition".
pub fn std_source(name: &str) -> Option<&'static str> {
    if name == "prelude" {
        Some(PRELUDE_SRC)
    } else {
        std_src(name)
    }
}
