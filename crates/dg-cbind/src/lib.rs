//! `import c "x.h"` binding generator (F6). Input: the Zig source that the pinned
//! `zig translate-c` prints for the header; output: the Dungeon source of the binding module
//! (format: DESIGN.md "Giai đoạn 3 — FFI C"). Pure function: no I/O, no processes.
//!
//! This is a line/bracket-oriented reader of the small Zig subset translate-c emits, not a
//! general Zig parser: top-level declarations start at column 0 and end when brackets balance.
#![forbid(unsafe_code)]

mod access;
mod cause;
pub mod cpp;
mod num;
mod probe;
pub mod rust;

use access::{Access, Owner};
use cause::{dungeon_name, Cause};
pub use cause::{Skipped, WRAPPER_PLACE};
pub use probe::{asks_about_a_macro, asks_about_a_member, asks_about_volatile};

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
    /// translate-c output of the header followed by `Binding::questions`; `None` before they were asked.
    pub answers: Option<&'a str>,
    /// Record layouts clang prints for the header followed by `Binding::layouts`; `None` before they were asked.
    pub layouts: Option<&'a str>,
}

pub struct Binding {
    /// Dungeon source of the binding module.
    pub dg_src: String,
    /// Declarations that were dropped or are only partly usable. Shown by `dg bindgen` and in errors.
    pub skipped: Vec<Skipped>,
    /// C lines whose translation settles what the Zig source alone does not say: pass it back as `Opts::answers`.
    pub questions: Vec<String>,
    /// C lines that make clang print the members the Zig source hides: pass its output back as `Opts::layouts`.
    pub layouts: Vec<String>,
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

/// Public so `dg bindgen` can fold these (hundreds per header) into one summary line.
pub const R_BASELINE: &str = "tên có sẵn của trình biên dịch (baseline)";
pub const R_NOT_PROJECT: &str = "không khai báo trong header của project";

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
    Global {
        ty: String,
    },
    StaticVar,
}

struct Decl {
    name: String,
    kind: Kind,
    /// Text after the name (for fns: from the parameter list on).
    rest: String,
}

#[derive(Default)]
struct CStruct {
    name: String,
    c_type: String,
    is_union: bool,
    /// `None` = opaque.
    body: Option<String>,
    fields: Vec<(String, String)>,
    partial: bool,
    dropped: Vec<(String, Cause)>,
    limit: Option<Cause>,
    is_own: bool,
    is_demoted: bool,
}

struct Unnamed {
    zig: String,
    is_union: bool,
    body: Option<String>,
}

const MAX_ALIGN: u32 = 16;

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
        warnings: warnings(zig_src),
        answers: opts.answers.map(probe::Answers::new),
        questions: Vec::new(),
        layouts: Vec::new(),
        records: opts.layouts.map(access::records).unwrap_or_default(),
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
    warnings: HashMap<String, String>,
    answers: Option<probe::Answers>,
    questions: Vec<String>,
    layouts: Vec<String>,
    records: HashMap<String, access::Record>,
    skipped: Vec<Skipped>,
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
        let mut unnamed = Vec::new();
        for d in decls {
            let Kind::Const {
                public,
                ann: None,
                rhs,
            } = &d.kind
            else {
                continue;
            };
            let is_union = rhs.starts_with("extern union")
                || (rhs.starts_with("opaque") && d.name.starts_with("union_"));
            if is_union || rhs.starts_with("extern struct") || rhs.starts_with("opaque") {
                let body = rhs
                    .starts_with("extern ")
                    .then(|| inside_braces(rhs).to_string());
                if !public {
                    unnamed.push(Unnamed {
                        zig: d.name.clone(),
                        is_union,
                        body,
                    });
                    continue;
                }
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
            } else if *public || d.name.starts_with("enum_unnamed_") {
                self.aliases.insert(d.name.clone(), rhs.clone());
            }
        }

        for (zig, mut name, c_type, is_union, body) in candidates {
            // `only` is applied at the end: types used by kept items stay (e.g. `FILE`).
            if let Some(r) = self.base_reason(&name) {
                let r = if self.excluded(&name) {
                    Cause::NotProject
                } else {
                    r
                };
                self.skip(&name, &r);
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
            name = dungeon_name(&name);
            if !self.used.insert(name.clone()) {
                self.skip(&name, &Cause::Duplicate);
                continue;
            }
            let (body, limit) = self.shape(&zig, &name, &c_type, body);
            let is_own = self.opts.only.is_some() && !self.excluded(&name);
            self.add_struct(&zig, name, c_type, is_union, (body, limit), is_own);
        }
        for i in 0..self.structs.len() {
            let s = &self.structs[i];
            if let Some(body) = s.body.clone() {
                let (owner, place) = (s.name.clone(), format!("(({}*)0)->", s.c_type));
                self.name_inner_types(&owner, &place, &body, &unnamed, s.is_own);
            }
        }

        for i in 0..self.structs.len() {
            let Some(body) = self.structs[i].body.clone() else {
                continue;
            };
            let mut fields = Vec::new();
            let mut dropped = Vec::new();
            for (name, ty) in fields_of(&body) {
                match self.map_ty(ty, Ctx::Field, 0) {
                    Some(t) if !KEYWORDS.contains(&name) => fields.push((name.to_string(), t)),
                    Some(_) => dropped.push((name.to_string(), Cause::KeywordField)),
                    None => {
                        let cause = self.field_cause(name, ty);
                        let name = match cause {
                            Cause::FlexibleArray => name.trim_start_matches('_'),
                            _ => name,
                        };
                        dropped.push((name.to_string(), cause));
                    }
                }
            }
            let s = &mut self.structs[i];
            if fields.is_empty() && s.limit.is_none() {
                s.limit = Some(Cause::NoFields);
            }
            s.partial = !dropped.is_empty() || fields.is_empty();
            if unanswered(&self.answers, &s.c_type) {
                s.body = None;
                s.limit = Some(Cause::OverAligned);
            }
            s.fields = fields;
            s.dropped = dropped;
        }

        let mut fns = Vec::new();
        for d in decls {
            let fixed = match d.kind {
                Kind::ExternFn | Kind::BodyFn => None,
                Kind::InlineFn => Some(Cause::MacroFn(macro_params(&d.rest))),
                Kind::StaticVar => Some(Cause::StaticVar),
                Kind::Const { .. } | Kind::Global { .. } => continue,
            };
            if let Some(r) = self.name_reason(&d.name).or(fixed) {
                let r = self.of_this_header(&d.name, r);
                self.skip(&d.name, &r);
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
                        self.skip(&d.name, &Cause::Inline);
                        continue;
                    }
                }
            } else {
                d.rest.clone()
            };
            match self.extern_fn(&d.name, &sig) {
                Ok(text) if self.used.insert(dungeon_name(&d.name)) => fns.push(text),
                Ok(_) => self.skip(&d.name, &Cause::Duplicate),
                Err(r) => self.skip(&d.name, &r),
            }
        }
        for d in decls {
            let Kind::Global { ty } = &d.kind else {
                continue;
            };
            if let Some(r) = self.name_reason(&d.name) {
                self.skip(&d.name, &r);
                continue;
            }
            match self.global(&d.name, ty) {
                Ok(text) if self.used.insert(dungeon_name(&d.name)) => fns.push(text),
                Ok(_) => self.skip(&d.name, &Cause::Duplicate),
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
                self.note_typedef(&d.name, rhs);
                continue;
            }
            if let Some(r) = self.name_reason(&d.name) {
                self.skip(&d.name, &r);
                continue;
            }
            let value = self.const_value(ann.as_deref(), rhs).or_else(|| {
                self.answers
                    .as_ref()?
                    .macro_value(&d.name, self.opts.c_long_bits)
            });
            match value {
                Some((ty, v)) if self.used.insert(dungeon_name(&d.name)) => {
                    consts.push(format!("const {}: {ty} = {v}\n", dungeon_name(&d.name)))
                }
                Some(_) => self.skip(&d.name, &Cause::Duplicate),
                None => {
                    let cause = self.const_cause(&d.name, rhs);
                    let names_a_type =
                        rhs.starts_with("@Vector") || rhs.contains("typedef child type");
                    if matches!(cause, Cause::Macro(_)) && self.opts.only.is_some() {
                        self.questions.push(probe::macro_value(&d.name));
                    }
                    let cause = self.of_this_header(&d.name, cause);
                    let mut skipped = cause.skipped(&d.name);
                    skipped.noted &= !names_a_type;
                    self.skipped.push(skipped);
                }
            }
        }

        for i in 0..self.structs.len() {
            fns.extend(self.accessors(i));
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
            if !k {
                self.skip(&s.name, &Cause::NotProject);
                continue;
            }
            if s.body.is_some() || matches!(s.limit, Some(Cause::BitFields)) {
                self.questions.push(probe::alignment(&s.c_type));
            }
            if let Some(limit) = &s.limit {
                self.skip(&s.name, limit);
            }
            let is_known = self.records.contains_key(&s.name);
            for (field, cause) in s.dropped.iter().filter(|_| s.body.is_some() || is_known) {
                self.skip(&format!("{}.{field}", s.name), cause);
            }
            self.structs.push(s);
        }

        let mut out = format!(
            "# binding sinh tự động từ \"{}\" bởi zig translate-c 0.17.1 — không sửa tay\n",
            self.opts.header
        );
        for s in &self.structs {
            out.push_str(&format!("\n@c_type(\"{}\")\n", s.c_type));
            if s.is_union && !s.fields.is_empty() {
                out.push_str("@c_union\n");
            }
            if s.partial && s.body.is_some() {
                out.push_str("@c_partial\n");
            }
            if s.fields.is_empty() || s.body.is_none() {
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
            questions: std::mem::take(&mut self.questions),
            layouts: std::mem::take(&mut self.layouts),
        }
    }

    fn skip(&mut self, name: &str, cause: &Cause) {
        self.skipped.push(cause.skipped(name));
    }

    fn of_this_header(&self, name: &str, cause: Cause) -> Cause {
        let elsewhere = self
            .opts
            .only
            .is_some_and(|o| !o.contains(&defined_macro(name)));
        match cause {
            Cause::Macro(_) | Cause::MacroFn(_) if elsewhere => Cause::NotProject,
            cause => cause,
        }
    }

    fn add_struct(
        &mut self,
        zig: &str,
        name: String,
        c_type: String,
        is_union: bool,
        (body, limit): (Option<String>, Option<Cause>),
        is_own: bool,
    ) {
        self.by_zig.insert(zig.to_string(), self.structs.len());
        self.structs.push(CStruct {
            name,
            c_type,
            is_union,
            body,
            fields: Vec::new(),
            partial: false,
            dropped: Vec::new(),
            limit,
            is_own,
            is_demoted: self.warnings.contains_key(zig),
        });
    }

    fn name_inner_types(
        &mut self,
        owner: &str,
        place: &str,
        body: &str,
        unnamed: &[Unnamed],
        is_own: bool,
    ) {
        for (field, ty) in fields_of(body) {
            let (inner, element) = array_base(ty);
            let Some(record) = unnamed.iter().find(|u| u.zig == inner) else {
                continue;
            };
            let inner_body = record.body.as_deref().unwrap_or("");
            if field.starts_with("unnamed_") {
                self.name_inner_types(owner, place, inner_body, unnamed, is_own);
                continue;
            }
            if self.by_zig.contains_key(inner) {
                continue;
            }
            let mut name = format!("{owner}_{field}");
            while !self.used.insert(name.clone()) {
                name.push('_');
            }
            let place = format!("{place}{field}{element}");
            let c_type = format!("__typeof__({place})");
            let shape = self.shape(inner, &name, &c_type, record.body.clone());
            self.add_struct(inner, name.clone(), c_type, record.is_union, shape, is_own);
            self.name_inner_types(&name, &format!("{place}."), inner_body, unnamed, is_own);
        }
    }

    fn accessors(&mut self, i: usize) -> Vec<String> {
        let mut s = std::mem::take(&mut self.structs[i]);
        let mut out = Vec::new();
        if s.is_own {
            self.volatile_fields(&s, &mut out);
            let has_const = self.opts.only.is_some_and(|o| o.contains("const"));
            let is_hidden = !s.dropped.is_empty() || s.is_demoted;
            if self.opts.layouts.is_none() {
                if is_hidden || (has_const && s.body.is_some()) {
                    self.layouts.push(access::layout_of(&s.name, &s.c_type));
                }
            } else if let Some(record) = self.records.remove(&s.name) {
                let by_pointer = record.align > MAX_ALIGN || s.limit == Some(Cause::ConstMember);
                if is_hidden || by_pointer {
                    self.hidden_members(&mut s, &record.members, &mut out);
                }
                self.records.insert(s.name.clone(), record);
            }
        }
        self.structs[i] = s;
        out
    }

    fn volatile_fields(&mut self, s: &CStruct, out: &mut Vec<String>) {
        if s.body.is_none() || !self.opts.only.is_some_and(|o| o.contains("volatile")) {
            return;
        }
        for (field, ty) in &s.fields {
            let key = format!("{}__{field}", s.name);
            match self.answers.as_ref().and_then(|a| a.is_volatile(&key)) {
                Some(true) => {
                    let (element, dims) = access::array_element(ty);
                    let access = Access {
                        place: &format!(".{field}"),
                        name: field.clone(),
                        owner: Some(Owner {
                            name: &s.name,
                            by_value: true,
                        }),
                        ty: element.to_string(),
                        dims,
                        is_bits: false,
                        writable: !self.is_const(&format!("volatile_{key}")),
                    };
                    let usage = self.add_access(&access, out);
                    self.skip(
                        &format!("{}.{field}", s.name),
                        &Cause::VolatileField(usage.ok()),
                    );
                }
                Some(false) => {}
                None => self
                    .questions
                    .push(probe::volatile_field(&key, &s.c_type, field, ty)),
            }
        }
    }

    fn hidden_members(
        &mut self,
        s: &mut CStruct,
        members: &[access::Member],
        out: &mut Vec<String>,
    ) {
        let before = out.len();
        for m in members {
            let first = m.path.split('.').next().unwrap_or(&m.path);
            let key = format!("{}__{}", s.name, m.path.replace('.', "__"));
            if self.answers.is_none() {
                self.questions
                    .push(probe::member(&key, &s.c_type, &m.path, m.dims));
                continue;
            }
            if s.fields.iter().any(|(f, _)| f == first) {
                continue;
            }
            let old = s.dropped.iter().position(|(f, _)| *f == m.path);
            let old = old.map(|k| s.dropped.remove(k).1);
            let ty = match m.is_open_array {
                true => Err(Cause::FlexibleArray),
                false => self.member_type(&key),
            };
            let found = ty.and_then(|(ty, dims)| {
                let access = Access {
                    place: &format!(".{}", m.path),
                    name: m.path.replace('.', "_"),
                    owner: Some(Owner {
                        name: &s.name,
                        by_value: s.body.is_some(),
                    }),
                    ty,
                    dims,
                    is_bits: m.is_bits,
                    writable: !self.is_const(&key),
                };
                self.add_access(&access, out)
            });
            let cause = match found {
                Ok(usage) if m.is_bits => Cause::BitField(usage),
                Ok(usage) => {
                    let why = match old {
                        Some(cause) => cause.why(),
                        None if m.in_unnamed => Cause::AnonymousField.why(),
                        None => "field của struct này chỉ đọc ghi được qua hàm".to_string(),
                    };
                    Cause::ThroughFunctions(why, usage)
                }
                Err(cause) => old.unwrap_or(cause),
            };
            if first != m.path && !s.dropped.iter().any(|(f, _)| f == first) {
                s.dropped.push((first.to_string(), cause.clone()));
            }
            s.dropped.push((m.path.clone(), cause));
        }
        if !members.is_empty() {
            s.dropped.retain(|(f, _)| !f.starts_with("unnamed_"));
        }
        if out.len() > before {
            if s.body.is_some() && s.partial {
                let zero = format!("{}_zero", s.name);
                if self.used.insert(zero.clone()) {
                    out.push(format!("@extern(\"zero:\")\nfn {zero}() -> {}\n", s.name));
                }
            }
            if s.body.is_some() && matches!(s.limit, Some(Cause::BitFields | Cause::NoFields)) {
                s.limit = Some(Cause::FieldsThroughFunctions);
            }
        }
    }

    fn is_const(&self, key: &str) -> bool {
        self.answers.as_ref().and_then(|a| a.is_const(key)) == Some(true)
    }

    fn member_type(&self, key: &str) -> Result<(String, usize), Cause> {
        let ty = self.answers.as_ref().and_then(|a| a.member_type(key));
        let ty = ty.ok_or_else(|| Cause::Untranslated(String::new()))?;
        let (element, dims) = self.element(ty);
        match self.map_ty(element, Ctx::Field, 0) {
            Some(mapped) => Ok((mapped, dims)),
            None if element.contains("_unnamed_") => Err(Cause::AnonymousField),
            None => Err(self.cause(element, 0)),
        }
    }

    fn add_access(&mut self, access: &Access, out: &mut Vec<String>) -> Result<String, Cause> {
        let names: Vec<String> = [Some(access.getter()), access.setter()]
            .into_iter()
            .flatten()
            .collect();
        if let Some(taken) = names.iter().find(|n| self.used.contains(*n)) {
            return Err(Cause::NameTaken(taken.clone()));
        }
        self.used.extend(names);
        out.push(access.functions());
        Ok(access.usage())
    }

    fn shape(
        &self,
        zig: &str,
        name: &str,
        c_type: &str,
        body: Option<String>,
    ) -> (Option<String>, Option<Cause>) {
        let dump = self.opts.layouts.unwrap_or("");
        if access::refuses_assignment(dump, name) {
            return (None, Some(Cause::ConstMember));
        }
        let bit_fields = body.is_none()
            && self
                .warnings
                .get(zig)
                .is_some_and(|w| w.contains("bitfield") || w.contains("has opaque field"));
        match self.answers.as_ref().and_then(|a| a.alignment(c_type)) {
            Some(n) if n > MAX_ALIGN => (None, Some(Cause::OverAligned)),
            Some(_) if bit_fields => (Some(String::new()), Some(Cause::BitFields)),
            _ => (body, bit_fields.then_some(Cause::BitFields)),
        }
    }

    fn note_typedef(&mut self, name: &str, rhs: &str) {
        let tag = ["struct_", "union_", "enum_"]
            .iter()
            .any(|p| name.starts_with(p));
        if tag || self.used.contains(name) || self.name_reason(name).is_some() {
            return;
        }
        if let Some(t) = self.map_ty(rhs, Ctx::Field, 0).filter(|t| t != name) {
            self.skip(name, &Cause::Typedef(t));
        }
    }

    fn global(&mut self, name: &str, ty: &str) -> Result<String, Cause> {
        let ty = ty.split(" align(").next().unwrap_or(ty).trim();
        let open_array = ty.strip_prefix("@extern [*c]");
        let object = open_array.unwrap_or(ty);
        let (element, dims) = self.element(object);
        if self.fn_ptr(element, 0).is_some() {
            return Err(Cause::FnPointerGlobal);
        }
        let pointer = format!("[*c]{object}");
        let mapped = self
            .map_ty(&pointer, Ctx::Ret, 0)
            .ok_or_else(|| self.cause(&pointer, 0))?;
        let dims = dims + usize::from(open_array.is_some());
        match self.answers.as_ref().and_then(|a| a.is_volatile(name)) {
            Some(false) => Ok(format!(
                "@extern(\"&{name}\")\nfn {}() -> {mapped}\n",
                dungeon_name(name)
            )),
            Some(true) if open_array.is_some() => Err(Cause::VolatileGlobal(None)),
            Some(true) => {
                let element_ty = self
                    .map_ty(element, Ctx::Field, 0)
                    .ok_or_else(|| self.cause(element, 0))?;
                let access = Access {
                    place: name,
                    name: name.to_string(),
                    owner: None,
                    ty: element_ty,
                    dims,
                    is_bits: false,
                    writable: !self.is_const(&format!("volatile_{name}")),
                };
                let mut out = Vec::new();
                let usage = self.add_access(&access, &mut out)?;
                self.skip(name, &Cause::VolatileGlobal(Some(usage)));
                Ok(out.concat())
            }
            None => {
                self.questions.push(probe::volatile(name, dims));
                Err(Cause::UncheckedGlobal)
            }
        }
    }

    fn element<'s>(&'s self, t: &'s str) -> (&'s str, usize) {
        let (mut t, mut dims) = (t.trim(), 0);
        for _ in 0..32 {
            let array = t
                .strip_prefix('[')
                .and_then(|r| r.split_once(']'))
                .filter(|(n, _)| n.parse::<u32>().is_ok_and(|n| n > 0));
            if let Some((_, rest)) = array {
                t = rest.trim();
                dims += 1;
                continue;
            }
            match self.aliases.get(unq(t)) {
                Some(rhs) if rhs.starts_with('[') && !rhs.starts_with("[*") => t = rhs,
                _ => break,
            }
        }
        (t, dims)
    }

    fn field_cause(&self, name: &str, ty: &str) -> Cause {
        if name.starts_with("unnamed_") || ty.contains("_unnamed_") {
            return Cause::AnonymousField;
        }
        match ty.split_once(" align(") {
            Some((plain, align)) if self.map_ty(plain, Ctx::Field, 0).is_some() => {
                Cause::Aligned(align.trim_end_matches(')').parse().unwrap_or(0))
            }
            Some((plain, _)) => self.cause(plain, 0),
            None => self.cause(ty, 0),
        }
    }

    fn const_cause(&self, name: &str, rhs: &str) -> Cause {
        if rhs.starts_with("@Vector") {
            return Cause::Vector;
        }
        let Some(why) = rhs
            .strip_prefix("@compileError(\"")
            .and_then(|r| r.strip_suffix("\")"))
        else {
            return Cause::Macro(String::new());
        };
        if !why.starts_with("unable to resolve") {
            return Cause::Macro(why.replace('`', "'"));
        }
        let warning = self.warnings.get(name).map_or(why, String::as_str);
        if warning.contains("_Complex") {
            Cause::Complex
        } else if warning.contains("_Atomic") || name.starts_with("atomic_") {
            Cause::Atomic
        } else {
            Cause::Untranslated(warning.replace('`', "'"))
        }
    }

    fn cause(&self, t: &str, depth: u32) -> Cause {
        let t = t.trim();
        let unknown = || Cause::Unknown(t.replace('`', "'"));
        if depth > 16 {
            return unknown();
        }
        if let Some(f) = self.fn_ptr(t, 0) {
            return self.callback_cause(f, depth);
        }
        for prefix in ["[*c]", "?*", "*", "[*]"] {
            let Some(inner) = t.strip_prefix(prefix) else {
                continue;
            };
            let inner = inner.strip_prefix("const ").unwrap_or(inner);
            if inner.starts_with("volatile ") {
                return Cause::Volatile;
            }
            return match self.element(inner) {
                (e, dims) if dims > 0 && self.map_ty(e, Ctx::Pointee, 0).is_some() => {
                    Cause::ArrayPointerField
                }
                (e, _) => self.cause(e, depth + 1),
            };
        }
        if t.starts_with("[0]") {
            return Cause::FlexibleArray;
        }
        if t.starts_with('[') {
            let (element, _) = self.element(t);
            return if self.fn_ptr(element, 0).is_some() {
                Cause::FnPointerArray
            } else if element == t {
                unknown()
            } else {
                self.cause(element, depth + 1)
            };
        }
        if t.starts_with("@Vector") {
            return Cause::Vector;
        }
        let id = unq(t);
        if is_va_list(id) {
            return Cause::VaList;
        }
        match id {
            "c_longdouble" => return Cause::LongDouble,
            "u128" | "i128" | "f16" | "f80" | "f128" => return Cause::WideNumber(id.into()),
            _ => {}
        }
        if let Some(&i) = self.by_zig.get(id) {
            return Cause::ByValue(self.structs[i].name.clone());
        }
        match self.aliases.get(id) {
            Some(rhs) if rhs.starts_with("@compileError") => self.const_cause(id, rhs),
            Some(rhs) => self.cause(rhs, depth + 1),
            None => unknown(),
        }
    }

    fn callback_cause(&self, f: &str, depth: u32) -> Cause {
        let unknown = || Cause::Unknown(f.replace('`', "'"));
        let Some(rest) = f.find("fn").map(|i| f[i + 2..].trim()) else {
            return unknown();
        };
        let Some(close) = matching_close(rest) else {
            return unknown();
        };
        let ret = rest[close + 1..].trim();
        let ret = ret.strip_prefix("callconv(.c)").unwrap_or(ret).trim();
        let params = split_top(&rest[1..close], &[',']);
        if params.iter().any(|p| p.trim() == "...") {
            return Cause::VariadicCallback;
        }
        params
            .into_iter()
            .map(param_type)
            .chain([ret])
            .filter(|t| !t.is_empty() && *t != "void")
            .find(|t| self.map_ty(t, Ctx::Ret, 0).is_none())
            .map_or_else(unknown, |t| self.cause(t, depth + 1))
    }

    fn excluded(&self, name: &str) -> bool {
        self.opts.only.is_some_and(|o| !o.contains(name))
    }

    fn name_reason(&self, name: &str) -> Option<Cause> {
        if self.excluded(name) {
            Some(Cause::NotProject) // first, so system-header noise all lands under one reason
        } else {
            self.base_reason(name)
        }
    }

    fn base_reason(&self, name: &str) -> Option<Cause> {
        if name.starts_with('_') {
            Some(Cause::Underscore)
        } else if self.baseline.contains(name) {
            Some(Cause::Baseline)
        } else {
            None
        }
    }

    /// `rest` = `(params) ret;`
    fn extern_fn(&self, name: &str, rest: &str) -> Result<String, Cause> {
        let close = matching_close(rest).ok_or_else(|| Cause::Untranslated(String::new()))?;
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
            .ok_or_else(|| self.cause(pty, 0))?;
            ps.push(format!("{}: {t}", dungeon_name(&pname)));
        }
        let ret = match ret {
            "void" => String::new(),
            r => format!(
                " -> {}",
                self.map_ty(r, Ctx::Ret, 0)
                    .ok_or_else(|| self.cause(r, 0))?
            ),
        };
        let va = if varargs { "@c_varargs\n" } else { "" };
        Ok(format!(
            "@extern(\"{name}\")\n{va}fn {}({}){ret}\n",
            dungeon_name(name),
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
            let ty = param_type(p);
            if !ty.is_empty() {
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
            let (is_volatile, inner) = match inner.strip_prefix("volatile ") {
                Some(i) if ctx == Ctx::Param => (true, i.trim()),
                _ => (false, inner),
            };
            let (inner, dims) = if ctx == Ctx::Field {
                (inner, 0)
            } else {
                self.element(inner)
            };
            let plain = !is_volatile && dims == 0;
            let elem = if inner == "anyopaque" {
                "u8".to_string()
            } else {
                self.map_ty(inner, Ctx::Pointee, depth + 1)?
            };
            if plain && ctx == Ctx::Param && is_const && elem == "u8" && inner != "anyopaque" {
                return Some("str".into());
            }
            let has_fields = self
                .structs
                .iter()
                .any(|s| s.name == elem && s.body.is_some());
            if plain && ctx == Ctx::Param && !is_const && has_fields {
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
        if !is_ident(id) || is_va_list(id) {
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
        if rhs.starts_with('"') {
            return string_literal(rhs).map(|text| ("str".into(), text));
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
                let names = num::Names {
                    find: &|n| self.aliases.get(n).cloned(),
                    left: std::cell::Cell::new(2000),
                    long_bits: self.opts.c_long_bits,
                };
                let (t, lit, is_float) = num::eval(rhs, &names, 0)?.zig_type_literal_is_float();
                (Some(t), lit, is_float)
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

pub fn defined_macro(name: &str) -> String {
    format!("#define {name}")
}

fn string_literal(rhs: &str) -> Option<String> {
    let mut out = String::from("\"");
    let mut rest = rhs;
    loop {
        let body = rest.trim_start().strip_prefix('"')?;
        let mut escaped = false;
        let end = body.find(|c| {
            let closes = c == '"' && !escaped;
            escaped = c == '\\' && !escaped;
            closes
        })?;
        out.push_str(&body[..end]);
        rest = body[end + 1..].trim_start();
        if rest.is_empty() {
            out.push('"');
            return Some(out);
        }
        rest = rest.strip_prefix("++")?;
    }
}

fn warnings(zig: &str) -> HashMap<String, String> {
    let mut out = HashMap::new();
    let mut seen = String::new();
    for line in zig.lines() {
        if let Some((_, text)) = line
            .strip_prefix("//")
            .and_then(|l| l.split_once("warning: "))
        {
            if !seen.is_empty() {
                seen.push_str("; ");
            }
            seen.push_str(text.trim());
        } else if let Some(d) = parse_decl(line).filter(|_| !seen.is_empty()) {
            out.insert(d.name, std::mem::take(&mut seen));
        } else if !line.is_empty() && !line.starts_with("//") {
            seen.clear();
        }
    }
    out
}

fn fields_of(body: &str) -> Vec<(&str, &str)> {
    split_top(body, &[',', ';'])
        .into_iter()
        .map(str::trim)
        .filter(|item| !item.starts_with("pub ") && !item.starts_with("const "))
        .filter_map(|item| item.split_once(':'))
        .map(|(name, rest)| {
            let ty = rest.split('=').next().unwrap_or("");
            (unq(name.trim()), ty.trim())
        })
        .collect()
}

fn unanswered(answers: &Option<probe::Answers>, c_type: &str) -> bool {
    answers
        .as_ref()
        .is_some_and(|a| a.alignment(c_type).is_none())
}

fn array_base(ty: &str) -> (&str, String) {
    let mut ty = ty.split(" align(").next().unwrap_or(ty).trim();
    let mut steps = String::new();
    while let Some((_, rest)) = ty.strip_prefix('[').and_then(|t| t.split_once(']')) {
        ty = rest.trim();
        steps.push_str("[0]");
    }
    (ty, steps)
}

fn param_type(p: &str) -> &str {
    let p = p.trim();
    match p.split_once(':') {
        Some((n, t)) if !n.contains('(') => t.trim(),
        _ => p,
    }
}

fn macro_params(rest: &str) -> String {
    let Some(close) = matching_close(rest) else {
        return String::new();
    };
    split_top(&rest[1..close], &[','])
        .into_iter()
        .filter_map(|p| p.split_once(':'))
        .map(|(name, _)| unq(name.trim()))
        .collect::<Vec<_>>()
        .join(", ")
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

fn is_va_list(id: &str) -> bool {
    id.ends_with("va_list") || id.starts_with("struct___va_list")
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
    let is_extern = rest.starts_with("extern ");
    let rest = if kind_word == 5 {
        rest.trim_start_matches("extern ")
            .trim_start_matches("threadlocal ")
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
            match ann {
                Some(pointer) if rhs.starts_with("@extern(") => Kind::Global {
                    ty: format!("@extern {pointer}"),
                },
                ann => Kind::Const {
                    public: kind_word == 3,
                    ann,
                    rhs,
                },
            }
        }
        _ if is_extern => Kind::Global {
            ty: after
                .strip_prefix(':')?
                .trim_end_matches(';')
                .trim()
                .to_string(),
        },
        _ => Kind::StaticVar,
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
