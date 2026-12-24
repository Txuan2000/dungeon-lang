//! `import c "x.h"` binding generator (F6). Input: the Zig source that the pinned
//! `zig translate-c` prints for the header; output: the Dungeon source of the binding module
//! (format: DESIGN.md "Giai đoạn 3 — FFI C"). Pure function: no I/O, no processes.
//!
//! This is a line/bracket-oriented reader of the small Zig subset translate-c emits, not a
//! general Zig parser: top-level declarations start at column 0 and end when brackets balance.
#![forbid(unsafe_code)]

use std::collections::{HashMap, HashSet};

pub struct Opts<'a> {
    /// The header as written in `import c "raylib.h"`; goes into the header comment.
    pub header: &'a str,
    /// Width of C `long`/`unsigned long` on the target: 32 on windows and wasm32, else 64.
    pub c_long_bits: u32,
    /// Width of `usize`/`isize` (`size_t`): 32 on wasm32, else 64.
    pub ptr_bits: u32,
    /// When `Some`, keep only items whose name is in the set (identifiers that occur in
    /// the project's own header files); everything else is skipped with reason
    /// "không khai báo trong header của project". `None` for system headers (`math.h`).
    pub only: Option<&'a std::collections::HashSet<String>>,
    /// Names declared `static` in the project's headers. A function translated with a body is bound only if
    /// it is in this set: a plain `inline` function has no external symbol in C99, so calling it can fail to
    /// link. `None` (system headers): no body function is bound.
    pub static_fns: Option<&'a std::collections::HashSet<String>>,
}

pub struct Binding {
    /// Dungeon source of the binding module.
    pub dg_src: String,
    /// Declarations that were dropped: (name, reason in Vietnamese). Shown by `dg bindgen`.
    pub skipped: Vec<(String, String)>,
}

/// Dungeon keywords (language reference §2) plus `const`, `self`, `pass`.
const KEYWORDS: &[&str] = &[
    "fn", "let", "var", "return", "struct", "enum", "trait", "impl", "for", "in", "while", "break",
    "continue", "if", "elif", "else", "match", "when", "import", "as", "unsafe", "inout", "owned",
    "ref", "async", "await", "and", "or", "not", "true", "false", "const", "self", "pass",
];

// translate-c spells every C scalar with one of these; unmappable ones map to `None`.
#[rustfmt::skip]
const ZIG_PRIMS: &[&str] = &[
    "c_char", "c_short", "c_ushort", "c_int", "c_uint", "c_long", "c_ulong", "c_longlong",
    "c_ulonglong", "c_longdouble", "usize", "isize", "u8", "u16", "u32", "u64", "i8", "i16",
    "i32", "i64", "u128", "i128", "f16", "f32", "f64", "f80", "f128", "bool", "anyopaque",
    "void", "noreturn",
];

const R_UNDERSCORE: &str = "tên bắt đầu bằng `_`";
const R_KEYWORD: &str = "tên trùng từ khóa Dungeon";
/// Public so `dg bindgen` can fold these (hundreds per header) into one summary line.
pub const R_BASELINE: &str = "tên có sẵn của trình biên dịch (baseline)";
pub const R_NOT_PROJECT: &str = "không khai báo trong header của project";
const R_DUP: &str = "tên trùng với khai báo khác";
const R_BODY: &str = "hàm inline/có thân";
const R_MACRO_FN: &str = "macro hàm";
const R_CONST: &str = "hằng/macro không dịch được";
const R_NO_FIELDS: &str = "struct không có field ánh xạ được";
const R_OTHER: &str = "khai báo không hỗ trợ";

enum Kind {
    ExternFn,
    BodyFn,
    InlineFn,
    /// `[pub] const NAME[: ann] = rhs`
    Const {
        public: bool,
        ann: Option<String>,
        rhs: String,
    },
    Other,
}

struct Decl {
    name: String,
    kind: Kind,
    /// Text after the name (for fns: from the parameter list on).
    rest: String,
}

struct CStruct {
    zig: String,
    name: String,
    c_type: String,
    is_union: bool,
    /// `None` = opaque.
    body: Option<String>,
    fields: Vec<(String, String)>,
    partial: bool,
}

#[derive(Clone, Copy, PartialEq)]
enum Ctx {
    Param,
    Field,
    Ret,
    /// Inside `ptr[...]`: opaque structs allowed.
    Pointee,
}

/// `zig_src`: translate-c output for the header. `baseline_zig_src`: translate-c output for an
/// empty header with the same target/flags; every name it declares is dropped (compiler
/// builtins, predefined macros). Never fails: anything unmappable lands in `skipped`.
pub fn generate(zig_src: &str, baseline_zig_src: &str, opts: &Opts) -> Binding {
    let baseline: HashSet<String> = statements(baseline_zig_src)
        .iter()
        .filter_map(|s| parse_decl(s))
        .map(|d| d.name)
        .collect();
    let decls: Vec<Decl> = statements(zig_src)
        .iter()
        .filter_map(|s| parse_decl(s))
        .collect();
    let mut g = Gen {
        opts,
        baseline,
        skipped: Vec::new(),
        used: HashSet::new(),
        structs: Vec::new(),
        by_zig: HashMap::new(),
        aliases: HashMap::new(),
    };
    g.run(&decls)
}

struct Gen<'a> {
    opts: &'a Opts<'a>,
    baseline: HashSet<String>,
    skipped: Vec<(String, String)>,
    /// Names of emitted items (one namespace for structs, fns and consts).
    used: HashSet<String>,
    structs: Vec<CStruct>,
    /// Zig name of an emitted struct → index into `structs`.
    by_zig: HashMap<String, usize>,
    /// Every unannotated `pub const` that is not a struct/union: name → rhs.
    aliases: HashMap<String, String>,
}

impl Gen<'_> {
    fn run(&mut self, decls: &[Decl]) -> Binding {
        // translate-c appends `pub const X = struct_X;` for tags without a typedef at the very
        // end of the file; those are not typedefs and must not rename the struct.
        let mut tag_alias_from = decls.len();
        while tag_alias_from > 0 {
            let d = &decls[tag_alias_from - 1];
            let is_tag = matches!(&d.kind, Kind::Const { public: true, ann: None, rhs }
                if ["struct_", "union_", "enum_"].iter().any(|p| *rhs == format!("{p}{}", d.name)));
            if !is_tag {
                break;
            }
            tag_alias_from -= 1;
        }

        let mut candidates = Vec::new();
        for d in decls {
            let Kind::Const {
                public,
                ann: None,
                rhs,
            } = &d.kind
            else {
                continue;
            };
            let is_union = rhs.starts_with("extern union");
            if is_union || rhs.starts_with("extern struct") || rhs.starts_with("opaque") {
                if !public {
                    continue; // anonymous helper types (`const struct_unnamed_1`): no C name
                }
                let body = rhs
                    .starts_with("extern ")
                    .then(|| inside_braces(rhs).to_string());
                let (kw, prefix) = if is_union {
                    ("union", "union_")
                } else {
                    ("struct", "struct_")
                };
                let (name, c_type) = match d.name.strip_prefix(prefix) {
                    Some(tag) => {
                        let typedef = decls[..tag_alias_from].iter().find(|a| {
                            matches!(&a.kind, Kind::Const { public: true, ann: None, rhs } if *rhs == d.name)
                        });
                        match typedef {
                            Some(t) => (t.name.clone(), t.name.clone()),
                            None => (tag.to_string(), format!("{kw} {tag}")),
                        }
                    }
                    None => (d.name.clone(), d.name.clone()),
                };
                candidates.push((d.name.clone(), name, c_type, is_union, body));
            } else if *public {
                self.aliases.insert(d.name.clone(), rhs.clone());
            }
        }

        for (zig, mut name, c_type, is_union, body) in candidates {
            // `only` is applied at the end: types used by kept items stay (e.g. `FILE`).
            if let Some(r) = self.base_reason(&name) {
                let r = if self.excluded(&name) {
                    R_NOT_PROJECT
                } else {
                    r
                };
                self.skip(&name, r);
                continue;
            }
            // C has separate tag/function namespaces (`struct stat` + `stat()`); Dungeon does not.
            // Rule (only when `only` is set; without it the type keeps the name and the function is a
            // duplicate): the function keeps the name, the type becomes `<name>_struct` / `<name>_union`.
            if self.opts.only.is_some()
                && decls
                    .iter()
                    .any(|f| matches!(f.kind, Kind::ExternFn) && f.name == name)
            {
                name = format!("{name}_{}", if is_union { "union" } else { "struct" });
            }
            if !self.used.insert(name.clone()) {
                self.skip(&name, R_DUP);
                continue;
            }
            self.by_zig.insert(zig.clone(), self.structs.len());
            self.structs.push(CStruct {
                zig,
                name,
                c_type,
                is_union,
                body,
                fields: Vec::new(),
                partial: false,
            });
        }

        // Fields depend on which structs are emitted; dropping an empty struct can empty another.
        loop {
            for i in 0..self.structs.len() {
                let Some(body) = self.structs[i].body.clone() else {
                    continue;
                };
                let mut fields = Vec::new();
                let mut partial = false;
                for item in split_top(&body, &[',', ';']) {
                    let item = item.trim();
                    if item.is_empty() || item.starts_with("pub ") || item.starts_with("const ") {
                        continue; // nested `pub const X = __root.X;`
                    }
                    let Some((fname, rest)) = item.split_once(':') else {
                        continue;
                    };
                    let fname = unq(fname.trim()).to_string();
                    let fty = rest.split('=').next().unwrap_or("").trim();
                    match self.map_ty(fty, Ctx::Field, 0) {
                        Some(t) if !KEYWORDS.contains(&fname.as_str()) => fields.push((fname, t)),
                        _ => partial = true,
                    }
                }
                self.structs[i].fields = fields;
                self.structs[i].partial = partial;
            }
            let empty: Vec<usize> = (0..self.structs.len())
                .filter(|&i| self.structs[i].body.is_some() && self.structs[i].fields.is_empty())
                .collect();
            if empty.is_empty() {
                break;
            }
            for &i in empty.iter().rev() {
                let s = self.structs.remove(i);
                self.used.remove(&s.name);
                let r = if self.excluded(&s.name) {
                    R_NOT_PROJECT
                } else {
                    R_NO_FIELDS
                };
                self.skip(&s.name, r);
            }
            self.by_zig = self
                .structs
                .iter()
                .enumerate()
                .map(|(i, s)| (s.zig.clone(), i))
                .collect();
        }

        let mut fns = Vec::new();
        for d in decls {
            let fixed = match d.kind {
                Kind::ExternFn | Kind::BodyFn => None,
                Kind::InlineFn => Some(R_MACRO_FN),
                Kind::Other => Some(R_OTHER),
                Kind::Const { .. } => continue,
            };
            if let Some(r) = self.name_reason(&d.name).or(fixed) {
                self.skip(&d.name, r);
                continue;
            }
            // a `static inline` function translated with its body: the generated C includes the header, so the
            // call reaches the inline definition; only the signature matters here
            let sig = if matches!(d.kind, Kind::BodyFn) {
                match body_fn_signature(&d.rest)
                    .filter(|_| self.opts.static_fns.is_some_and(|f| f.contains(&d.name)))
                {
                    Some(sig) => sig,
                    None => {
                        self.skip(&d.name, R_BODY);
                        continue;
                    }
                }
            } else {
                d.rest.clone()
            };
            match self.extern_fn(&d.name, &sig) {
                Ok(text) if self.used.insert(d.name.clone()) => fns.push(text),
                Ok(_) => self.skip(&d.name, R_DUP),
                Err(r) => self.skip(&d.name, &r),
            }
        }

        let mut consts = Vec::new();
        for d in decls {
            let Kind::Const {
                public: true,
                ann,
                rhs,
            } = &d.kind
            else {
                continue;
            };
            if ann.is_none()
                && (rhs.starts_with("extern ") || rhs.starts_with("opaque") || self.is_type(rhs, 0))
            {
                continue; // type declarations and typedef aliases
            }
            if let Some(r) = self.name_reason(&d.name) {
                self.skip(&d.name, r);
                continue;
            }
            match self.const_value(ann.as_deref(), rhs) {
                Some((ty, v)) if self.used.insert(d.name.clone()) => {
                    consts.push(format!("const {}: {ty} = {v}\n", d.name))
                }
                Some(_) => self.skip(&d.name, R_DUP),
                None => self.skip(&d.name, R_CONST),
            }
        }

        // Keep a type that is in `only` or referenced (transitively) by a kept item.
        let mut refs = HashSet::new();
        for t in fns.iter().chain(&consts) {
            add_idents(&mut refs, t);
        }
        let mut keep = vec![false; self.structs.len()];
        while let Some(i) = (0..keep.len()).find(|&i| {
            let n = &self.structs[i].name;
            !keep[i] && (!self.excluded(n) || refs.contains(n))
        }) {
            keep[i] = true;
            for (_, t) in &self.structs[i].fields {
                add_idents(&mut refs, t);
            }
        }
        let all = std::mem::take(&mut self.structs);
        for (s, k) in all.into_iter().zip(keep) {
            if k {
                self.structs.push(s);
            } else {
                self.skip(&s.name, R_NOT_PROJECT);
            }
        }

        let mut out = format!(
            "# binding sinh tự động từ \"{}\" bởi zig translate-c 0.17.1 — không sửa tay\n",
            self.opts.header
        );
        for s in &self.structs {
            out.push_str(&format!("\n@c_type(\"{}\")\n", s.c_type));
            if s.is_union {
                out.push_str("@c_union\n");
            }
            if s.partial {
                out.push_str("@c_partial\n");
            }
            if s.body.is_none() {
                out.push_str(&format!("struct {}\n", s.name));
                continue;
            }
            out.push_str(&format!("struct {}:\n", s.name));
            for (f, t) in &s.fields {
                out.push_str(&format!("    {f}: {t}\n"));
            }
        }
        for f in fns {
            out.push('\n');
            out.push_str(&f);
        }
        if !consts.is_empty() {
            out.push('\n');
            out.extend(consts);
        }
        Binding {
            dg_src: out,
            skipped: std::mem::take(&mut self.skipped),
        }
    }

    fn skip(&mut self, name: &str, reason: &str) {
        self.skipped.push((name.to_string(), reason.to_string()));
    }

    fn excluded(&self, name: &str) -> bool {
        self.opts.only.is_some_and(|o| !o.contains(name))
    }

    fn name_reason(&self, name: &str) -> Option<&'static str> {
        if self.excluded(name) {
            Some(R_NOT_PROJECT) // first, so system-header noise all lands under one reason
        } else {
            self.base_reason(name)
        }
    }

    fn base_reason(&self, name: &str) -> Option<&'static str> {
        if name.starts_with('_') {
            Some(R_UNDERSCORE)
        } else if KEYWORDS.contains(&name) {
            Some(R_KEYWORD)
        } else if self.baseline.contains(name) {
            Some(R_BASELINE)
        } else {
            None
        }
    }

    /// `rest` = `(params) ret;`
    fn extern_fn(&self, name: &str, rest: &str) -> Result<String, String> {
        let close = matching_close(rest).ok_or_else(|| R_OTHER.to_string())?;
        let params = &rest[1..close];
        let ret = rest[close + 1..].trim().trim_end_matches(';').trim();
        let mut ps = Vec::new();
        let mut varargs = false;
        for (i, p) in split_top(params, &[',']).into_iter().enumerate() {
            // `restrict` params come out as `noalias name: T`; the qualifier means nothing to us.
            let p = p.trim();
            let p = p.strip_prefix("noalias ").unwrap_or(p).trim();
            if p.is_empty() {
                continue;
            }
            if p == "..." {
                varargs = true;
                continue;
            }
            // Unnamed C parameters come out as a bare type.
            let (pname, pty) = match p.split_once(':') {
                Some((n, t)) if !n.contains('(') => (unq(n.trim()).to_string(), t.trim()),
                _ => (format!("arg{i}"), p),
            };
            let t = match self.fn_ptr(pty, 0) {
                Some(f) => self.callback(f),
                None => self.map_ty(pty, Ctx::Param, 0),
            }
            .ok_or_else(|| unmappable(pty))?;
            let pname = if KEYWORDS.contains(&pname.as_str()) {
                format!("{pname}_")
            } else {
                pname
            };
            ps.push(format!("{pname}: {t}"));
        }
        let ret = match ret {
            "void" => String::new(),
            r => format!(
                " -> {}",
                self.map_ty(r, Ctx::Ret, 0).ok_or_else(|| unmappable(r))?
            ),
        };
        let va = if varargs { "@c_varargs\n" } else { "" };
        Ok(format!(
            "@extern(\"{name}\")\n{va}fn {name}({}){ret}\n",
            ps.join(", ")
        ))
    }

    /// The text of a C function-pointer type, directly or through typedef constants.
    fn fn_ptr<'s>(&'s self, t: &'s str, depth: u32) -> Option<&'s str> {
        let t = t.trim();
        if t.starts_with("?*const fn") || t.starts_with("*const fn") {
            return Some(t);
        }
        let id = unq(t);
        if depth > 16 || !is_ident(id) {
            return None;
        }
        self.fn_ptr(self.aliases.get(id)?, depth + 1)
    }

    /// `?*const fn (a: A, b: B) callconv(.c) R` -> `fn(A, B) -> R`.
    fn callback(&self, t: &str) -> Option<String> {
        let rest = t[t.find("fn")? + 2..].trim();
        let close = matching_close(rest)?;
        let ret = rest[close + 1..].trim();
        let ret = ret.strip_prefix("callconv(.c)").unwrap_or(ret).trim();
        let mut ps = Vec::new();
        for p in split_top(&rest[1..close], &[',']) {
            let p = p.trim();
            // `name: T` or a bare type.
            let ty = match p.split_once(':') {
                Some((n, t)) if !n.contains('(') => t.trim(),
                _ => p,
            };
            if !p.is_empty() {
                ps.push(self.map_ty(ty, Ctx::Ret, 0)?);
            }
        }
        let ret = match ret {
            "void" => String::new(),
            r => format!(" -> {}", self.map_ty(r, Ctx::Ret, 0)?),
        };
        Some(format!("fn({}){ret}", ps.join(", ")))
    }

    fn map_ty(&self, t: &str, ctx: Ctx, depth: u32) -> Option<String> {
        let t = t.trim();
        // a function pointer in a struct field or as a result is a `cfn(..)` value (parameters keep the
        // callback form `fn(..)`: they are filled with the name of a Dungeon function)
        if depth <= 16 && matches!(ctx, Ctx::Field | Ctx::Ret) {
            if let Some(f) = self.fn_ptr(t, 0) {
                return self.callback(f).map(|s| format!("c{s}"));
            }
        }
        if depth > 16 || t.contains("fn (") || t.contains("fn(") {
            return None; // function pointers (or an alias cycle)
        }
        for prefix in ["[*c]", "?*", "*", "[*]"] {
            let Some(inner) = t.strip_prefix(prefix) else {
                continue;
            };
            let (is_const, inner) = match inner.strip_prefix("const ") {
                Some(i) => (true, i.trim()),
                None => (false, inner.trim()),
            };
            let elem = if inner == "anyopaque" {
                "u8".to_string()
            } else {
                self.map_ty(inner, Ctx::Pointee, depth + 1)?
            };
            if ctx == Ctx::Param && is_const && elem == "u8" && inner != "anyopaque" {
                return Some("str".into());
            }
            let has_fields = self
                .structs
                .iter()
                .any(|s| s.name == elem && s.body.is_some());
            if ctx == Ctx::Param && !is_const && has_fields {
                return Some(format!("inout {elem}"));
            }
            return Some(format!("ptr[{elem}]"));
        }
        if let (Some(r), Ctx::Field) = (t.strip_prefix('['), ctx) {
            let (n, elem) = r.split_once(']')?;
            let n: u32 = n.parse().ok().filter(|&n| n > 0)?;
            if self.fn_ptr(elem.trim(), 0).is_some() {
                return None; // an array of function pointers: `cfn` is not an array element type
            }
            let elem = self.map_ty(elem, Ctx::Field, depth + 1)?;
            return Some(format!("array[{elem}, {n}]"));
        }
        let id = unq(t);
        if !is_ident(id) || id.ends_with("va_list") {
            return None; // `volatile`, anything else; va_list is a pointer in disguise
        }
        if ZIG_PRIMS.contains(&id) {
            let long = self.opts.c_long_bits;
            let size = self.opts.ptr_bits;
            return Some(match id {
                "c_char" => "u8".into(),
                "c_short" => "i16".into(),
                "c_ushort" => "u16".into(),
                "c_int" => "i32".into(),
                "c_uint" => "u32".into(),
                "c_long" => format!("i{long}"),
                "c_ulong" => format!("u{long}"),
                "c_longlong" => "i64".into(),
                "c_ulonglong" => "u64".into(),
                "usize" => format!("u{size}"),
                "isize" => format!("i{size}"),
                "f64" => "float".into(),
                "u8" | "u16" | "u32" | "u64" | "i8" | "i16" | "i32" | "i64" | "f32" | "bool" => {
                    id.into()
                }
                _ => return None,
            });
        }
        if let Some(&i) = self.by_zig.get(id) {
            let s = &self.structs[i];
            return (s.body.is_some() || ctx == Ctx::Pointee).then(|| s.name.clone());
        }
        let rhs = self.aliases.get(id)?;
        self.map_ty(rhs, ctx, depth + 1)
    }

    fn is_type(&self, rhs: &str, depth: u32) -> bool {
        let t = rhs.trim();
        if t.contains("fn (") || t.starts_with("?*") || t.starts_with('*') || t.starts_with('[') {
            return true;
        }
        let id = unq(t);
        if !is_ident(id) || depth > 16 {
            return false;
        }
        ZIG_PRIMS.contains(&id)
            || self.by_zig.contains_key(id)
            || id.starts_with("struct_")
            || id.starts_with("union_")
            || id.starts_with("enum_")
            || self
                .aliases
                .get(id)
                .is_some_and(|r| self.is_type(r, depth + 1))
    }

    /// Returns (Dungeon type, value text).
    fn const_value(&self, ann: Option<&str>, rhs: &str) -> Option<(String, String)> {
        if rhs.len() >= 2 && rhs.starts_with('"') && rhs.ends_with('"') {
            return Some(("str".into(), rhs.to_string()));
        }
        if let Some(inner) = rhs
            .strip_prefix("@import(\"std\").mem.zeroInit(")
            .and_then(|r| r.strip_suffix(')'))
        {
            return self.struct_literal(inner);
        }
        let (as_ty, lit, is_float) = match scalar(rhs) {
            Some((t, l, f)) => (t.map(str::to_string), l, f),
            None => {
                // `(0xF0u | 0x0Fu)`, `1 << 4`, `A + 1`: integer expressions of literals and other macros
                let (t, v) = eval_int(
                    rhs,
                    &|n| self.aliases.get(n).cloned(),
                    0,
                    &std::cell::Cell::new(2000),
                )?;
                (t, v.to_string(), false)
            }
        };
        let zty = ann.or(as_ty.as_deref());
        let ty = match zty {
            Some(z) => self.map_ty(z, Ctx::Field, 0)?,
            None if is_float => "float".into(),
            None => "i32".into(),
        };
        Some((ty.clone(), coerce(&ty, lit, is_float)?))
    }

    /// `T, .{ a, b }` or `CLITERAL(T), .{ .x = a, ... }` → `T(x=a, ...)`.
    fn struct_literal(&self, inner: &str) -> Option<(String, String)> {
        let parts = split_top(inner, &[',']);
        let (ty, rest) = (
            parts.first()?.trim(),
            inner[parts.first()?.len() + 1..].trim(),
        );
        // `CLITERAL(Color)` and similar wrapper macros: take the argument.
        let ty = match ty.find('(') {
            Some(p) => ty[p + 1..].strip_suffix(')')?,
            None => ty,
        };
        let name = self.map_ty(ty, Ctx::Field, 0)?;
        let s = self
            .structs
            .iter()
            .find(|s| s.name == name && s.body.is_some() && !s.partial)?;
        let items: Vec<&str> = split_top(inside_braces(rest), &[','])
            .into_iter()
            .map(str::trim)
            .filter(|x| !x.is_empty())
            .collect();
        if items.len() != s.fields.len() {
            return None;
        }
        let mut vals: HashMap<&str, &str> = HashMap::new();
        for (i, it) in items.iter().enumerate() {
            match it.strip_prefix('.').and_then(|x| x.split_once('=')) {
                Some((f, v)) => vals.insert(unq(f.trim()), v.trim()),
                None => vals.insert(s.fields[i].0.as_str(), it),
            };
        }
        let mut args = Vec::new();
        for (f, t) in &s.fields {
            args.push(format!(
                "{f}={}",
                self.field_value(t, vals.get(f.as_str())?)?
            ));
        }
        Some((name.clone(), format!("{name}({})", args.join(", "))))
    }

    fn field_value(&self, ty: &str, v: &str) -> Option<String> {
        if !self.structs.iter().any(|s| s.name == ty) {
            return field_literal(ty, v);
        }
        let (zig_ty, body) = v.split_once('{')?;
        let (name, text) = self.struct_literal(&format!("{zig_ty}, .{{{body}"))?;
        (name == ty).then_some(text)
    }
}

const TYPED: &str = "dg_const_";

pub fn brace_macros(zig: &str, only: Option<&HashSet<String>>) -> Vec<String> {
    zig.lines()
        .filter(|l| l.ends_with("unexpected token '{'\");"))
        .filter_map(|l| {
            l.strip_prefix("pub const ")?
                .split_once(" = @compileError(")
        })
        .map(|(name, _)| name.to_string())
        .filter(|name| is_ident(name) && only.is_none_or(|o| o.contains(name)))
        .collect()
}

pub fn typed_declaration(name: &str) -> String {
    format!("static const __typeof__({name}) {TYPED}{name} = {name};\n")
}

pub fn fill_brace_macros(zig: &str, typed: &str) -> String {
    let mut values = HashMap::new();
    for stmt in statements(typed) {
        if let Some((name, value)) = typed_value(&stmt) {
            values.insert(name, value);
        }
    }
    let mut out = String::new();
    for line in zig.lines() {
        let name = line
            .strip_prefix("pub const ")
            .and_then(|l| l.split_once(" = @compileError("))
            .map(|(name, _)| name);
        match name.and_then(|n| values.get(n)) {
            Some(value) => out.push_str(value),
            None => out.push_str(line),
        }
        out.push('\n');
    }
    out
}

fn typed_value(stmt: &str) -> Option<(String, String)> {
    let (name, rest) = stmt
        .strip_prefix("pub const ")?
        .strip_prefix(TYPED)?
        .split_once(": @TypeOf")?;
    let rhs = rest[matching_close(rest)? + 1..].trim().strip_prefix('=')?;
    let rhs = rhs.trim().trim_end_matches(';').trim();
    let (ty, body) = rhs
        .strip_prefix("@as(")?
        .strip_suffix(')')?
        .split_once(',')?;
    let body = &body[body.find('{')?..];
    Some((
        name.to_string(),
        format!("pub const {name} = @import(\"std\").mem.zeroInit({ty}, .{body});"),
    ))
}

fn add_idents(set: &mut HashSet<String>, text: &str) {
    set.extend(
        text.split(|c: char| !(c.is_ascii_alphanumeric() || c == '_'))
            .map(str::to_string),
    );
}

fn unmappable(t: &str) -> String {
    format!("kiểu không ánh xạ được: `{t}`")
}

/// Literal for a field of Dungeon type `ty` from its zig text: a scalar, or for `array[T, N]` a
/// brace list (`.{ a, b }`, `[N]T{ a, b }`, `[_]T{ a, b }`, nested for arrays of arrays) padded
/// with zeros up to N like C does. `None` when it does not fit.
fn field_literal(ty: &str, v: &str) -> Option<String> {
    let Some(inner) = ty.strip_prefix("array[").and_then(|r| r.strip_suffix(']')) else {
        let (_, lit, is_float) = scalar(v)?;
        return coerce(ty, lit, is_float);
    };
    let parts = split_top(inner, &[',']);
    let (elem, n) = (
        parts.first()?.trim(),
        parts.get(1)?.trim().parse::<usize>().ok()?,
    );
    // `[4]f32{ .. }` / `[_]f32{ .. }` / `.{ .. }`
    let body = &v[v.find('{')?..];
    let items: Vec<&str> = split_top(inside_braces(body), &[','])
        .into_iter()
        .map(str::trim)
        .filter(|x| !x.is_empty())
        .collect();
    if items.len() > n {
        return None;
    }
    let mut out = items
        .iter()
        .map(|it| field_literal(elem, it))
        .collect::<Option<Vec<_>>>()?;
    out.resize(n, zero_literal(elem)?);
    Some(format!("[{}]", out.join(", ")))
}

fn zero_literal(ty: &str) -> Option<String> {
    match ty.strip_prefix("array[").and_then(|r| r.strip_suffix(']')) {
        Some(inner) => {
            let parts = split_top(inner, &[',']);
            let n = parts.get(1)?.trim().parse::<usize>().ok()?;
            let z = zero_literal(parts.first()?.trim())?;
            Some(format!("[{}]", vec![z; n].join(", ")))
        }
        None => coerce(ty, "0".into(), false),
    }
}

/// Literal text for a field/const of Dungeon type `ty`; `None` when it does not fit.
fn coerce(ty: &str, lit: String, is_float: bool) -> Option<String> {
    match ty {
        "f32" | "float" if is_float => Some(lit),
        "f32" | "float" => Some(format!("{lit}.0")),
        "i8" | "i16" | "i32" | "i64" | "u8" | "u16" | "u32" | "u64" if !is_float => {
            // an expression such as `ULONG_MAX` can name a wider type than the one it ends up with
            let v: i128 = lit.parse().ok()?;
            let bits: u32 = ty[1..].parse().ok()?;
            let (lo, hi) = if ty.starts_with('i') {
                (-(1i128 << (bits - 1)), (1i128 << (bits - 1)) - 1)
            } else {
                (0, (1i128 << bits) - 1)
            };
            (lo..=hi).contains(&v).then_some(lit)
        }
        _ => None,
    }
}

/// `-@as(T, lit)`, `@as(T, lit)` or a bare literal → (zig type, literal, is float).
/// Integers come out in decimal.
fn scalar(s: &str) -> Option<(Option<&str>, String, bool)> {
    let s = s.trim();
    if let Some(whole) = s.strip_prefix("@floatFromInt(") {
        let (_, lit, _) = scalar(whole.strip_suffix(')')?)?;
        return Some((None, format!("{lit}.0"), true));
    }
    let (neg, s) = match s.strip_prefix('-') {
        Some(r) => ("-", r.trim()),
        None => ("", s),
    };
    let (ty, lit) = match s.strip_prefix("@as(").and_then(|r| r.strip_suffix(')')) {
        Some(inner) => {
            let (t, l) = inner.split_once(',')?;
            (Some(t.trim()), l.trim())
        }
        None => (None, s),
    };
    let lower = lit.to_ascii_lowercase();
    let int = if let Some(h) = lower.strip_prefix("0x") {
        u128::from_str_radix(h, 16).ok()
    } else if let Some(o) = lower.strip_prefix("0o") {
        u128::from_str_radix(o, 8).ok()
    } else if let Some(b) = lower.strip_prefix("0b") {
        u128::from_str_radix(b, 2).ok()
    } else {
        lit.parse::<u128>().ok()
    };
    if let Some(v) = int {
        return Some((ty, format!("{neg}{v}"), false));
    }
    let is_float = lit.starts_with(|c: char| c.is_ascii_digit())
        && lit
            .chars()
            .all(|c| c.is_ascii_digit() || ".eE+-".contains(c))
        && lit.parse::<f64>().is_ok();
    is_float.then(|| (ty, format!("{neg}{lit}"), true))
}

/// `(params) callconv(.c) ret {body}` → `(params) ret;`
fn body_fn_signature(rest: &str) -> Option<String> {
    let close = matching_close(rest)?;
    let after = &rest[close + 1..];
    let head = &after[..after.find('{')?];
    let head = head.trim();
    let head = head.strip_prefix("callconv(.c)").unwrap_or(head).trim();
    // translate-c renames the parameters of a function it translates with a body to `arg_<name>`
    let params = split_top(&rest[1..close], &[','])
        .into_iter()
        .map(|p| {
            let p = p.trim();
            p.strip_prefix("arg_").unwrap_or(p).to_string()
        })
        .collect::<Vec<_>>()
        .join(", ");
    Some(format!("({params}) {head};"))
}

fn eval_int(
    src: &str,
    lookup: &dyn Fn(&str) -> Option<String>,
    depth: u32,
    budget: &std::cell::Cell<u32>,
) -> Option<(Option<String>, i128)> {
    struct P<'a> {
        b: &'a [u8],
        i: usize,
        ty: Option<String>,
        uns: bool,
        neg: bool,
        nest: u32,
        budget: &'a std::cell::Cell<u32>,
        look: &'a dyn Fn(&str) -> Option<String>,
        depth: u32,
    }
    impl P<'_> {
        fn ws(&mut self) {
            while self.b.get(self.i).is_some_and(|c| c.is_ascii_whitespace()) {
                self.i += 1;
            }
        }
        fn eat(&mut self, t: &str) -> bool {
            self.ws();
            if self
                .b
                .get(self.i..)
                .is_some_and(|r| r.starts_with(t.as_bytes()))
            {
                self.i += t.len();
                true
            } else {
                false
            }
        }
        fn level(&mut self, ops: &[&str], next: fn(&mut Self) -> Option<i128>) -> Option<i128> {
            let mut l = next(self)?;
            'outer: loop {
                self.ws();
                for op in ops {
                    let rest = &self.b[self.i..];
                    if rest.starts_with(op.as_bytes())
                        && !rest[op.len()..].starts_with(op.as_bytes())
                    {
                        self.i += op.len();
                        let r = next(self)?;
                        l = match *op {
                            "*" => l.checked_mul(r)?,
                            "/" => l.checked_div(r)?,
                            "%" => l.checked_rem(r)?,
                            "+" => l.checked_add(r)?,
                            "-" => l.checked_sub(r)?,
                            "<<" => l.checked_mul(
                                1i128.checked_shl(u32::try_from(r).ok().filter(|n| *n < 100)?)?,
                            )?,
                            ">>" => l.checked_shr(u32::try_from(r).ok().filter(|n| *n < 100)?)?,
                            "&" => l & r,
                            "^" => l ^ r,
                            _ => l | r,
                        };
                        self.neg |= l < 0;
                        if let Some(b) = self.ty.as_deref().and_then(unsigned_bits) {
                            if l < 0 || l >> b != 0 {
                                return None;
                            }
                        }
                        continue 'outer;
                    }
                }
                return Some(l);
            }
        }
        fn or(&mut self) -> Option<i128> {
            self.level(&["|"], Self::xor)
        }
        fn xor(&mut self) -> Option<i128> {
            self.level(&["^"], Self::and)
        }
        fn and(&mut self) -> Option<i128> {
            self.level(&["&"], Self::shift)
        }
        fn shift(&mut self) -> Option<i128> {
            self.level(&["<<", ">>"], Self::add)
        }
        fn add(&mut self) -> Option<i128> {
            self.level(&["+", "-"], Self::mul)
        }
        fn mul(&mut self) -> Option<i128> {
            self.level(&["*", "/", "%"], Self::unary)
        }
        fn unary(&mut self) -> Option<i128> {
            self.nest += 1;
            let r = if self.nest > 64 {
                None
            } else {
                self.unary_inner()
            };
            self.nest -= 1;
            r
        }
        fn unary_inner(&mut self) -> Option<i128> {
            if self.eat("-") {
                let v = self.unary()?.checked_neg()?;
                self.neg |= v < 0;
                return Some(v);
            }
            if self.eat("~") {
                let v = !self.unary()?;
                return Some(match self.ty.as_deref().and_then(unsigned_bits) {
                    Some(b) => v & ((1i128 << b) - 1),
                    None => v,
                });
            }
            self.atom()
        }
        fn typed(&mut self, promote: bool) -> Option<i128> {
            let start = self.i;
            let mut depth = 0;
            while let Some(&c) = self.b.get(self.i) {
                match c {
                    b'(' | b'[' => depth += 1,
                    b')' | b']' => depth -= 1,
                    b',' if depth == 0 => break,
                    _ => {}
                }
                self.i += 1;
            }
            self.b.get(self.i)?;
            let t = std::str::from_utf8(&self.b[start..self.i])
                .ok()?
                .trim()
                .to_string();
            let (lo, hi) = int_range(&t)?;
            if self.ty.as_ref().is_some_and(|f| *f != t) {
                return None;
            }
            self.uns |= is_unsigned_ty(&t);
            if self.ty.is_none() {
                self.ty = Some(t);
            }
            self.i += 1;
            let v = self.or()?;
            if v < lo || v > hi {
                return None;
            }
            if promote {
                self.eat(",").then_some(())?;
                self.eat(".").then_some(())?;
                while self.b.get(self.i).is_some_and(u8::is_ascii_alphabetic) {
                    self.i += 1;
                }
            }
            self.eat(")").then_some(v)
        }
        fn atom(&mut self) -> Option<i128> {
            self.ws();
            if self.eat("@as(") {
                return self.typed(false);
            }
            if self.eat("__helpers.promoteIntLiteral(") {
                return self.typed(true);
            }
            for (head, div) in [("__helpers.div(", true), ("__helpers.rem(", false)] {
                if self.eat(head) {
                    let a = self.or()?;
                    self.eat(",").then_some(())?;
                    let b = self.or()?;
                    self.eat(")").then_some(())?;
                    let v = if div {
                        a.checked_div(b)?
                    } else {
                        a.checked_rem(b)?
                    };
                    self.neg |= v < 0;
                    return Some(v);
                }
            }
            if self.eat("__helpers.cast(") {
                return self.typed(false);
            }
            if self.eat("(") {
                let v = self.or()?;
                return self.eat(")").then_some(v);
            }
            let c = *self.b.get(self.i)?;
            if c == b'\'' {
                let r = &self.b[self.i + 1..];
                let (v, n) = match r {
                    [b'\\', b'n', b'\'', ..] => (10, 3),
                    [b'\\', b't', b'\'', ..] => (9, 3),
                    [b'\\', b'0', b'\'', ..] => (0, 3),
                    [b'\\', b'\\', b'\'', ..] => (92, 3),
                    [b'\\', b'\'', b'\'', ..] => (39, 3),
                    [ch, b'\'', ..] if *ch != b'\\' && ch.is_ascii() => (i128::from(*ch), 2),
                    _ => return None,
                };
                self.i += 1 + n;
                return Some(v);
            }
            if c.is_ascii_digit() {
                let st = self.i;
                while self
                    .b
                    .get(self.i)
                    .is_some_and(|c| c.is_ascii_alphanumeric() || *c == b'_')
                {
                    self.i += 1;
                }
                let t = std::str::from_utf8(&self.b[st..self.i])
                    .ok()?
                    .to_ascii_lowercase();
                return if let Some(h) = t.strip_prefix("0x") {
                    i128::from_str_radix(h, 16).ok()
                } else if let Some(o) = t.strip_prefix("0o") {
                    i128::from_str_radix(o, 8).ok()
                } else if let Some(b) = t.strip_prefix("0b") {
                    i128::from_str_radix(b, 2).ok()
                } else {
                    t.parse().ok()
                };
            }
            if c.is_ascii_alphabetic() || c == b'_' {
                let st = self.i;
                while self
                    .b
                    .get(self.i)
                    .is_some_and(|c| c.is_ascii_alphanumeric() || *c == b'_')
                {
                    self.i += 1;
                }
                let name = std::str::from_utf8(&self.b[st..self.i]).ok()?;
                if self.depth >= 8 || self.budget.get() == 0 {
                    return None;
                }
                self.budget.set(self.budget.get() - 1);
                let rhs = (self.look)(name)?;
                let (t, v) = eval_int(&rhs, self.look, self.depth + 1, self.budget)?;
                if let (Some(a), Some(b)) = (&self.ty, &t) {
                    if a != b {
                        return None;
                    }
                }
                self.uns |= t.as_deref().is_some_and(is_unsigned_ty);
                self.neg |= v < 0;
                if self.ty.is_none() {
                    self.ty = t;
                }
                return Some(v);
            }
            None
        }
    }
    let mut p = P {
        b: src.as_bytes(),
        i: 0,
        ty: None,
        uns: false,
        neg: false,
        nest: 0,
        budget,
        look: lookup,
        depth,
    };
    let v = p.or()?;
    p.ws();
    (p.i == p.b.len() && !(p.uns && (p.neg || v < 0))).then_some((p.ty, v))
}

fn int_range(t: &str) -> Option<(i128, i128)> {
    let signed = |b: u32| Some((-(1i128 << (b - 1)), (1i128 << (b - 1)) - 1));
    let unsigned = |b: u32| Some((0, (1i128 << b) - 1));
    match t {
        "c_char" | "c_schar" | "i8" => signed(8),
        "c_uchar" | "u8" => unsigned(8),
        "c_short" | "i16" => signed(16),
        "c_ushort" | "u16" => unsigned(16),
        "c_int" | "i32" => signed(32),
        "c_uint" | "u32" => unsigned(32),
        "c_long" | "c_longlong" | "i64" | "isize" => signed(64),
        "c_ulong" | "c_ulonglong" | "u64" | "usize" => unsigned(64),
        _ => None,
    }
}

/// Width of an unsigned integer type name (`c_ulong`/`usize`: the wider 64, so only an overflow of both is caught).
fn unsigned_bits(t: &str) -> Option<u32> {
    match t {
        "c_uchar" | "u8" => Some(8),
        "c_ushort" | "u16" => Some(16),
        "c_uint" | "u32" => Some(32),
        t if is_unsigned_ty(t) => Some(64),
        _ => None,
    }
}

fn is_unsigned_ty(t: &str) -> bool {
    t == "usize"
        || t.starts_with("c_u")
        || t.strip_prefix('u')
            .is_some_and(|d| !d.is_empty() && d.bytes().all(|b| b.is_ascii_digit()))
}

fn is_ident(s: &str) -> bool {
    !s.is_empty() && s.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
}

/// `@"type"` → `type`.
fn unq(s: &str) -> &str {
    s.strip_prefix("@\"")
        .and_then(|r| r.strip_suffix('"'))
        .unwrap_or(s)
}

fn parse_decl(stmt: &str) -> Option<Decl> {
    let (kind_word, rest) = [
        ("pub extern fn ", 0),
        ("pub inline fn ", 1),
        ("pub fn ", 2),
        ("pub const ", 3),
        ("const ", 4),
        ("pub ", 5),
    ]
    .into_iter()
    .find_map(|(p, k)| stmt.strip_prefix(p).map(|r| (k, r)))?;
    // `pub extern var x`, `pub extern const x`, ...: name is the last word before `:`/`=`.
    let rest = if kind_word == 5 {
        rest.trim_start_matches("extern ")
            .trim_start_matches("var ")
            .trim_start_matches("const ")
    } else {
        rest
    };
    let name_len = if let Some(q) = rest.strip_prefix("@\"") {
        q.find('"')? + 3
    } else {
        rest.find(|c: char| !(c.is_ascii_alphanumeric() || c == '_'))
            .unwrap_or(rest.len())
    };
    let name = unq(&rest[..name_len]).to_string();
    let after = rest[name_len..].trim();
    let kind = match kind_word {
        0 => Kind::ExternFn,
        1 => Kind::InlineFn,
        2 => Kind::BodyFn,
        3 | 4 => {
            let (ann, rhs) = match after.strip_prefix(':') {
                Some(r) => {
                    let (a, v) = r.split_once('=')?;
                    (Some(a.trim().to_string()), v)
                }
                None => (None, after.strip_prefix('=')?),
            };
            let rhs = rhs.trim().trim_end_matches(';').trim().to_string();
            Kind::Const {
                public: kind_word == 3,
                ann,
                rhs,
            }
        }
        _ => Kind::Other,
    };
    Some(Decl {
        name,
        kind,
        rest: after.to_string(),
    })
}

/// Top-level statements: start at a non-comment line, end when brackets balance on a line
/// ending in `;` or `}`.
fn statements(src: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut cur = String::new();
    let mut depth = 0i32;
    for line in src.lines() {
        let trimmed = line.trim();
        if cur.is_empty() && (trimmed.is_empty() || trimmed.starts_with("//")) {
            continue;
        }
        if !cur.is_empty() {
            cur.push('\n');
        }
        cur.push_str(line);
        depth += bracket_delta(line);
        if depth <= 0 && (trimmed.ends_with(';') || trimmed.ends_with('}')) {
            out.push(std::mem::take(&mut cur));
            depth = 0;
        }
    }
    out
}

/// Calls `f(byte index, char)` for every char outside string/char literals and `//` comments.
fn scan(s: &str, mut f: impl FnMut(usize, char)) {
    let mut quote: Option<char> = None;
    let mut chars = s.char_indices().peekable();
    while let Some((i, c)) = chars.next() {
        match quote {
            Some(q) => {
                if c == '\\' {
                    chars.next();
                } else if c == q || c == '\n' {
                    quote = None;
                }
            }
            None if c == '"' || c == '\'' => quote = Some(c),
            None if c == '/' && chars.peek().is_some_and(|&(_, n)| n == '/') => {
                // comment: skip to end of line
                for (_, n) in chars.by_ref() {
                    if n == '\n' {
                        break;
                    }
                }
            }
            None => f(i, c),
        }
    }
}

fn bracket_delta(line: &str) -> i32 {
    let mut d = 0;
    scan(line, |_, c| match c {
        '{' | '(' | '[' => d += 1,
        '}' | ')' | ']' => d -= 1,
        _ => {}
    });
    d
}

/// Splits on `seps` at bracket depth 0.
fn split_top<'s>(s: &'s str, seps: &[char]) -> Vec<&'s str> {
    let mut out = Vec::new();
    let (mut depth, mut start) = (0i32, 0);
    scan(s, |i, c| match c {
        '{' | '(' | '[' => depth += 1,
        '}' | ')' | ']' => depth -= 1,
        c if depth == 0 && seps.contains(&c) => {
            out.push(&s[start..i]);
            start = i + 1;
        }
        _ => {}
    });
    out.push(&s[start..]);
    out
}

/// Index of the `)` matching the `(` that `s` starts with.
fn matching_close(s: &str) -> Option<usize> {
    let mut depth = 0i32;
    let mut found = None;
    scan(s, |i, c| {
        if found.is_some() {
            return;
        }
        match c {
            '(' => depth += 1,
            ')' => {
                depth -= 1;
                if depth == 0 {
                    found = Some(i);
                }
            }
            _ => {}
        }
    });
    found.filter(|_| s.starts_with('('))
}

/// Text between the first `{` and the last `}`.
fn inside_braces(s: &str) -> &str {
    match (s.find('{'), s.rfind('}')) {
        (Some(a), Some(b)) if a < b => &s[a + 1..b],
        _ => "",
    }
}
