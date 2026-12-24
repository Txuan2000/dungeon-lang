//! Cross-file navigation for `dng lsp`: go to definition (user modules and std), references and
//! rename. Every file of the project is analysed by the front end (`analyze_with`), which reports
//! each name use together with its declaration; nothing here runs project code (S15).
use super::{
    c_header, host_target_info, offset_to_position, parse_document, position_to_offset, uri_path,
};
use dng_ast::{Item, ItemKind, Severity, SourceMap};
use lsp_types::{Location, Position, Range, TextEdit, Uri, WorkspaceEdit};
use std::collections::{HashMap, HashSet};
use std::panic::{catch_unwind, AssertUnwindSafe};
use std::path::{Path, PathBuf};

const KEYWORDS: &[&str] = &[
    "fn", "let", "var", "return", "struct", "enum", "trait", "impl", "for", "in", "while", "break",
    "continue", "if", "elif", "else", "match", "when", "import", "as", "unsafe", "inout", "owned",
    "ref", "async", "await", "and", "or", "not", "true", "false",
];

const BUILTINS: &[&str] = &[
    "print",
    "panic",
    "range",
    "null_ptr",
    "assert",
    "assert_eq",
    "self",
    "Self",
    "int",
    "i8",
    "i16",
    "i32",
    "i64",
    "u8",
    "u16",
    "u32",
    "u64",
    "float",
    "f32",
    "bool",
    "char",
    "str",
    "list",
    "dict",
    "array",
    "ptr",
    "Some",
    "None",
    "Ok",
    "Err",
];

/// Symbol identity: (declaration file key or `<std>/x.dg`, declaration span lo, hi).
pub type Key = (String, u32, u32);

#[derive(Clone, Debug)]
pub struct Occ {
    pub file: String,
    pub lo: usize,
    pub hi: usize,
    pub range: Range,
    pub key: Key,
    pub name: String,
    pub decl: bool,
}

pub struct DefLoc {
    /// Name in the source map: a file path, or `<std>/fs.dg`.
    pub file: String,
    pub range: Range,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum DeclKind {
    Fn,
    Method,
    TraitMethod,
    Struct,
    Enum,
    Trait,
    Field,
    Variant,
}

pub struct Decl {
    pub file: String,
    pub name: String,
    pub kind: DeclKind,
    /// type / trait / enum the member belongs to
    pub container: String,
    /// method of an `impl Trait for T`
    pub in_trait_impl: bool,
}

pub struct FileInfo {
    pub path: PathBuf,
    pub src: String,
}

#[derive(Default)]
pub struct Index {
    pub occs: Vec<Occ>,
    pub defs: HashMap<Key, DefLoc>,
    pub files: HashMap<String, FileInfo>,
    pub decls: HashMap<Key, Decl>,
    /// (file key, lo, hi) of every function including its body
    pub fn_ranges: Vec<(String, usize, usize)>,
    /// error messages of the analyses, `(file key, message)`
    pub errors: Vec<(String, String)>,
    /// files that do not parse
    pub broken: Vec<String>,
    seen: HashSet<(String, usize, usize)>,
    /// the document itself when it is not a file on disk (`untitled:`)
    doc: Option<(String, Uri)>,
}

/// What the front end may read: open (unsaved) documents first, then the disk.
pub struct Ctx {
    pub overlay: HashMap<String, String>,
    pub open: HashMap<String, Uri>,
    pub mod_dir: Option<PathBuf>,
    /// `[deps]` packages, offline only (path deps + cache; S15: nothing downloaded or run)
    pub pkgs: Vec<crate::pkg::Package>,
}

pub fn file_key(path: &Path) -> String {
    let s = path.to_string_lossy().replace('\\', "/");
    if cfg!(windows) {
        s.to_lowercase()
    } else {
        s
    }
}

fn shown_name(path: &Path) -> String {
    path.to_string_lossy().replace('\\', "/")
}

fn name_key(name: &str) -> String {
    if name.starts_with('<') {
        name.to_string()
    } else {
        file_key(Path::new(name))
    }
}

/// Folder `import a.b` is relative to: `src/` of the project (nearest `dng.toml`), else the
/// folder of the file.
pub fn module_dir(path: &Path) -> PathBuf {
    for dir in path.ancestors().skip(1) {
        if dir.join("dng.toml").is_file() {
            let src = dir.join("src");
            if path.starts_with(&src) {
                return src;
            }
            break;
        }
    }
    path.parent().unwrap_or(path).to_path_buf()
}

fn walk(dir: &Path, out: &mut Vec<PathBuf>) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    let mut entries: Vec<_> = entries.flatten().collect();
    entries.sort_by_key(|e| e.file_name());
    for entry in entries {
        if out.len() >= 1000 {
            return;
        }
        let path = entry.path();
        let name = entry.file_name().to_string_lossy().to_string();
        if path.is_dir() {
            if !name.starts_with('.') && name != "target" && name != "node_modules" {
                walk(&path, out);
            }
        } else if crate::source::is_source(&name) {
            out.push(path);
        }
    }
}

impl Ctx {
    pub fn new(documents: &HashMap<Uri, String>, doc: &Uri) -> Ctx {
        let mut overlay = HashMap::new();
        let mut open = HashMap::new();
        for (uri, text) in documents {
            if let Some(path) = uri_path(uri) {
                overlay.insert(file_key(&path), text.clone());
                open.insert(file_key(&path), uri.clone());
            }
        }
        Ctx {
            overlay,
            open,
            mod_dir: uri_path(doc).map(|p| module_dir(&p)),
            pkgs: uri_path(doc)
                .and_then(|p| crate::pkg::offline_packages(&p).ok())
                .unwrap_or_default(),
        }
    }

    fn load(&self, name: &str) -> Result<(String, String), String> {
        let dir = self
            .mod_dir
            .as_ref()
            .ok_or("`import` module chỉ hỗ trợ file trên đĩa")?;
        let path = dir.join(crate::source::file_name(dir, &name.replace('.', "/")));
        match self.overlay.get(&file_key(&path)) {
            Some(text) => Ok((shown_name(&path), text.clone())),
            None => crate::load_user_module(dir, &self.pkgs, name)
                .map(|(_, src)| (shown_name(&path), src)),
        }
    }

    /// Every `.dg` file of the project of `doc` with its current text (the open documents win).
    pub fn project_files(&self, doc: &Uri, doc_src: &str) -> Vec<(PathBuf, String)> {
        let mut out: Vec<(PathBuf, String)> = vec![];
        let mut seen = HashSet::new();
        if let (Some(dir), Some(doc_path)) = (&self.mod_dir, uri_path(doc)) {
            let mut paths = vec![];
            walk(dir, &mut paths);
            paths.push(doc_path.clone());
            for (key, uri) in &self.open {
                if let Some(p) = uri_path(uri).filter(|p| p.starts_with(dir)) {
                    let _ = key;
                    paths.push(p);
                }
            }
            for path in paths {
                if !seen.insert(file_key(&path)) {
                    continue;
                }
                let src = if file_key(&path) == file_key(&doc_path) {
                    Some(doc_src.to_string())
                } else {
                    self.overlay
                        .get(&file_key(&path))
                        .cloned()
                        .or_else(|| std::fs::read_to_string(&path).ok())
                };
                if let Some(src) = src {
                    out.push((path, src));
                }
            }
        }
        out
    }

    pub fn uri_of(&self, path: &Path) -> Option<Uri> {
        self.open
            .get(&file_key(path))
            .cloned()
            .or_else(|| uri_from_path(path).parse().ok())
    }
}

pub fn uri_from_path(path: &Path) -> String {
    let s = path.to_string_lossy().replace('\\', "/");
    let mut out = String::from(if s.starts_with('/') {
        "file://"
    } else {
        "file:///"
    });
    for b in s.bytes() {
        if b.is_ascii_alphanumeric() || b"/:._-~".contains(&b) {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

fn is_word(c: char) -> bool {
    c == '_' || c.is_alphanumeric()
}

/// The whole-word `name` inside `src[span]` (first or last occurrence), as absolute offsets.
fn narrow(src: &str, lo: u32, hi: u32, name: &str, first: bool) -> Option<(usize, usize)> {
    let text = src.get(lo as usize..hi as usize)?;
    let found = |&(i, _): &(usize, &str)| {
        let before = text[..i].chars().next_back();
        let after = text[i + name.len()..].chars().next();
        !before.is_some_and(is_word) && !after.is_some_and(is_word)
    };
    let mut hits = text.match_indices(name).filter(found);
    let (i, _) = if first { hits.next()? } else { hits.last()? };
    Some((lo as usize + i, lo as usize + i + name.len()))
}

impl Index {
    #[allow(clippy::too_many_arguments)]
    fn push(
        &mut self,
        src: &str,
        file: &str,
        lo: usize,
        hi: usize,
        key: &Key,
        name: &str,
        decl: bool,
    ) {
        if !self.seen.insert((file.to_string(), lo, hi)) {
            return;
        }
        self.occs.push(Occ {
            file: file.to_string(),
            lo,
            hi,
            range: Range::new(offset_to_position(src, lo), offset_to_position(src, hi)),
            key: key.clone(),
            name: name.to_string(),
            decl,
        });
    }

    /// Analyses `src` as the main file `name` and adds what it found.
    pub fn add_file(&mut self, ctx: &Ctx, name: &str, uri: &Uri, src: &str) {
        let mut sm = SourceMap::default();
        let id = sm.add(name.to_string(), src.to_string());
        let outcome = catch_unwind(AssertUnwindSafe(|| {
            let headers = |h: &str| c_header(uri, h);
            let modules = |n: &str| ctx.load(n);
            let loaders = dng_front::Loaders {
                c_headers: Some(&headers),
                modules: Some(&modules),
            };
            dng_front::analyze_with(&mut sm, id, &host_target_info(), loaders)
        }));
        let Ok(analysis) = outcome else {
            return;
        };
        for diag in analysis
            .diags
            .iter()
            .filter(|d| d.severity == Severity::Error)
        {
            let file = name_key(&sm.get(diag.span.file).name);
            self.errors.push((file, diag.msg.clone()));
        }
        for file in &sm.files {
            if !file.name.starts_with('<') {
                self.files.entry(name_key(&file.name)).or_insert(FileInfo {
                    path: PathBuf::from(&file.name),
                    src: file.src.clone(),
                });
            }
        }
        for r in &analysis.refs {
            let (use_file, def_file) = (&sm.get(r.span.file).name, &sm.get(r.def.file).name);
            if use_file.starts_with('<') || def_file.starts_with("<c>") {
                continue;
            }
            let (use_src, def_src) = (&sm.get(r.span.file).src, &sm.get(r.def.file).src);
            let Some((lo, hi)) = narrow(use_src, r.span.lo, r.span.hi, &r.name, r.first) else {
                continue;
            };
            // prelude methods are declared `__str_m` / `__list_m` and written `.m`
            let declared = |n: &str| narrow(def_src, r.def.lo, r.def.hi, n, true);
            let Some((dlo, dhi)) = declared(&r.name)
                .or_else(|| declared(&format!("__str_{}", r.name)))
                .or_else(|| declared(&format!("__list_{}", r.name)))
            else {
                continue;
            };
            let key: Key = (name_key(def_file), r.def.lo, r.def.hi);
            self.defs.entry(key.clone()).or_insert(DefLoc {
                file: def_file.clone(),
                range: Range::new(
                    offset_to_position(def_src, dlo),
                    offset_to_position(def_src, dhi),
                ),
            });
            let ukey = name_key(use_file);
            self.push(use_src, &ukey, lo, hi, &key, &r.name, false);
            if !def_file.starts_with('<') {
                self.push(def_src, &key.0, dlo, dhi, &key, &r.name, true);
            }
            // `Shape` of `Shape.Circle`
            if let Some((pname, pdef)) = &r.parent {
                let before = use_src[..lo]
                    .trim_end()
                    .strip_suffix('.')
                    .map(str::trim_end);
                let ends_with_name = |s: &str| {
                    s.ends_with(pname.as_str())
                        && !s[..s.len() - pname.len()]
                            .chars()
                            .next_back()
                            .is_some_and(is_word)
                };
                if let Some(head) = before.filter(|s| ends_with_name(s)) {
                    let pkey: Key = (name_key(&sm.get(pdef.file).name), pdef.lo, pdef.hi);
                    let phi = head.len();
                    let plo = phi - pname.len();
                    let pdef_src = &sm.get(pdef.file).src;
                    if let Some((a, b)) = narrow(pdef_src, pdef.lo, pdef.hi, pname, true) {
                        self.defs.entry(pkey.clone()).or_insert(DefLoc {
                            file: sm.get(pdef.file).name.clone(),
                            range: Range::new(
                                offset_to_position(pdef_src, a),
                                offset_to_position(pdef_src, b),
                            ),
                        });
                        self.push(use_src, &ukey, plo, phi, &pkey, pname, false);
                        if !sm.get(pdef.file).name.starts_with('<') {
                            self.push(pdef_src, &pkey.0, a, b, &pkey, pname, true);
                        }
                    }
                }
            }
        }
    }

    /// Declarations written in `src` (also those nothing uses yet) and the function extents.
    pub fn add_decls(&mut self, file: &str, src: &str) {
        let Some(module) = parse_document(src) else {
            self.broken.push(file.to_string());
            return;
        };
        let mut decls = vec![];
        collect_decls(&module.items, &mut decls, &mut self.fn_ranges, file);
        for (span, name, kind, container, in_trait_impl) in decls {
            let Some((lo, hi)) = narrow(src, span.0, span.1, &name, true) else {
                continue;
            };
            let key: Key = (file.to_string(), span.0, span.1);
            self.push(src, file, lo, hi, &key, &name, true);
            self.decls.insert(
                key,
                Decl {
                    file: file.to_string(),
                    name,
                    kind,
                    container,
                    in_trait_impl,
                },
            );
        }
    }

    /// The whole project: every file analysed as the main file.
    pub fn build(ctx: &Ctx, doc: &Uri, doc_src: &str) -> Index {
        let mut index = Index::default();
        let files = ctx.project_files(doc, doc_src);
        if files.is_empty() {
            let name = doc.as_str().to_string();
            index.add_file(ctx, &name, doc, doc_src);
            index.doc = Some((name_key(&name), doc.clone()));
            index.files.insert(
                name_key(&name),
                FileInfo {
                    path: PathBuf::from(&name),
                    src: doc_src.to_string(),
                },
            );
            return index;
        }
        for (path, src) in &files {
            let uri = ctx.uri_of(path).unwrap_or_else(|| doc.clone());
            index.add_file(ctx, &shown_name(path), &uri, src);
        }
        for (path, src) in &files {
            index.add_decls(&file_key(path), src);
        }
        index
    }

    pub fn occ_at(&self, file: &str, offset: usize) -> Option<&Occ> {
        self.occs
            .iter()
            .filter(|o| o.file == file && o.lo <= offset && offset <= o.hi)
            .min_by_key(|o| o.hi - o.lo)
    }

    fn uri_for(&self, ctx: &Ctx, file: &str) -> Option<Uri> {
        match &self.doc {
            Some((key, uri)) if key == file => Some(uri.clone()),
            _ => ctx.uri_of(&self.files.get(file)?.path),
        }
    }

    fn location(&self, ctx: &Ctx, occ: &Occ) -> Option<Location> {
        Some(Location {
            uri: self.uri_for(ctx, &occ.file)?,
            range: occ.range,
        })
    }
}

type DeclRow = ((u32, u32), String, DeclKind, String, bool);

fn collect_decls(
    items: &[Item],
    out: &mut Vec<DeclRow>,
    fns: &mut Vec<(String, usize, usize)>,
    file: &str,
) {
    let func = |f: &dng_ast::FnDecl,
                kind: DeclKind,
                container: &str,
                in_trait_impl: bool,
                out: &mut Vec<DeclRow>,
                fns: &mut Vec<(String, usize, usize)>| {
        out.push((
            (f.span.lo, f.span.hi),
            f.name.clone(),
            kind,
            container.to_string(),
            in_trait_impl,
        ));
        if let Some(body) = &f.body {
            fns.push((file.to_string(), f.span.lo as usize, body.span.hi as usize));
        }
    };
    for item in items {
        match &item.kind {
            ItemKind::When { items, .. } => collect_decls(items, out, fns, file),
            ItemKind::Fn(f) => func(f, DeclKind::Fn, "", false, out, fns),
            ItemKind::Struct(s) => {
                out.push((
                    (s.span.lo, s.span.hi),
                    s.name.clone(),
                    DeclKind::Struct,
                    String::new(),
                    false,
                ));
                for field in &s.fields {
                    out.push((
                        (field.span.lo, field.span.hi),
                        field.name.clone(),
                        DeclKind::Field,
                        s.name.clone(),
                        false,
                    ));
                }
            }
            ItemKind::Enum(e) => {
                out.push((
                    (e.span.lo, e.span.hi),
                    e.name.clone(),
                    DeclKind::Enum,
                    String::new(),
                    false,
                ));
                for v in &e.variants {
                    out.push((
                        (v.span.lo, v.span.hi),
                        v.name.clone(),
                        DeclKind::Variant,
                        e.name.clone(),
                        false,
                    ));
                }
            }
            ItemKind::Trait(t) => {
                out.push((
                    (t.span.lo, t.span.hi),
                    t.name.clone(),
                    DeclKind::Trait,
                    String::new(),
                    false,
                ));
                for m in &t.methods {
                    func(m, DeclKind::TraitMethod, &t.name, false, out, fns);
                }
            }
            ItemKind::Impl(imp) => {
                let ty = super::type_name(&imp.ty);
                for m in &imp.methods {
                    if let ItemKind::Fn(f) = &m.kind {
                        func(f, DeclKind::Method, &ty, imp.trait_.is_some(), out, fns);
                    }
                }
            }
            ItemKind::Import(_) | ItemKind::Const { .. } => {}
        }
    }
}

// ---------------------------------------------------------------- go to definition

/// Where the std module `name` can be opened read-only: the embedded source is written once under
/// `~/.dng/std-src/<version>/` (a plain file, so every editor can open it; no network).
fn std_file(name: &str) -> Option<PathBuf> {
    let src = dng_front::std_source(name)?;
    let dir = crate::toolchain::dng_home()
        .ok()?
        .join("std-src")
        .join(env!("CARGO_PKG_VERSION"));
    std::fs::create_dir_all(&dir).ok()?;
    let path = dir.join(format!("{name}.dg"));
    if std::fs::read_to_string(&path).ok().as_deref() != Some(src) {
        if path.exists() {
            let mut perm = std::fs::metadata(&path).ok()?.permissions();
            #[allow(clippy::permissions_set_readonly_false)]
            perm.set_readonly(false);
            let _ = std::fs::set_permissions(&path, perm);
        }
        std::fs::write(&path, src).ok()?;
    }
    let mut perm = std::fs::metadata(&path).ok()?.permissions();
    perm.set_readonly(true);
    let _ = std::fs::set_permissions(&path, perm);
    Some(path)
}

fn std_name(file: &str) -> Option<&str> {
    file.strip_prefix("<std>/")?.strip_suffix(".dg")
}

fn def_location(index: &Index, ctx: &Ctx, key: &Key) -> Option<Location> {
    let def = index.defs.get(key)?;
    let uri: Uri = match std_name(&def.file) {
        Some(name) => uri_from_path(&std_file(name)?).parse().ok()?,
        None => index.uri_for(ctx, &key.0)?,
    };
    Some(Location {
        uri,
        range: def.range,
    })
}

pub fn definition(
    ctx: &Ctx,
    uri: &Uri,
    src: &str,
    position: Position,
) -> Option<lsp_types::GotoDefinitionResponse> {
    let offset = position_to_offset(src, position);
    let path = uri_path(uri);
    let name = path
        .as_deref()
        .map(shown_name)
        .unwrap_or_else(|| uri.as_str().to_string());
    // `import util` / `import std.fs`: the module file
    if let Some(location) = import_target(ctx, src, offset) {
        return Some(lsp_types::GotoDefinitionResponse::Scalar(location));
    }
    let mut index = Index::default();
    index.add_file(ctx, &name, uri, src);
    let file = name_key(&name);
    let occ = index.occ_at(&file, offset)?;
    def_location(&index, ctx, &occ.key).map(lsp_types::GotoDefinitionResponse::Scalar)
}

fn import_target(ctx: &Ctx, src: &str, offset: usize) -> Option<Location> {
    let module = parse_document(src)?;
    let mut found = None;
    fn find<'a>(items: &'a [Item], offset: usize, found: &mut Option<&'a dng_ast::Import>) {
        for item in items {
            match &item.kind {
                ItemKind::Import(i)
                    if i.kind == dng_ast::ImportKind::Module
                        && i.span.lo as usize <= offset
                        && offset <= i.span.hi as usize =>
                {
                    *found = Some(i)
                }
                ItemKind::When { items, .. } => find(items, offset, found),
                _ => {}
            }
        }
    }
    find(&module.items, offset, &mut found);
    let import = found?;
    let zero = Range::new(Position::new(0, 0), Position::new(0, 0));
    if import.path.first().map(String::as_str) == Some("std") && import.path.len() == 2 {
        let uri = uri_from_path(&std_file(&import.path[1])?).parse().ok()?;
        return Some(Location { uri, range: zero });
    }
    let dir = ctx.mod_dir.as_ref()?;
    let path = dir.join(crate::source::file_name(dir, &import.path.join("/")));
    path.is_file().then_some(())?;
    Some(Location {
        uri: ctx.uri_of(&path)?,
        range: zero,
    })
}

// ---------------------------------------------------------------- references

pub fn references(
    ctx: &Ctx,
    uri: &Uri,
    src: &str,
    position: Position,
    include_declaration: bool,
) -> Vec<Location> {
    let index = Index::build(ctx, uri, src);
    let offset = position_to_offset(src, position);
    let Some(file) = doc_key(uri) else {
        return vec![];
    };
    let Some(occ) = index.occ_at(&file, offset) else {
        return vec![];
    };
    let key = occ.key.clone();
    index
        .occs
        .iter()
        .filter(|o| o.key == key && (include_declaration || !o.decl))
        .filter_map(|o| index.location(ctx, o))
        .collect()
}

fn doc_key(uri: &Uri) -> Option<String> {
    Some(match uri_path(uri) {
        Some(p) => file_key(&p),
        None => name_key(uri.as_str()),
    })
}
// ---------------------------------------------------------------- rename

fn word_at(src: &str, offset: usize) -> Option<String> {
    super::word_under_cursor(src, offset).map(|(w, _)| w)
}

/// Why the symbol at `offset` cannot be renamed, or its occurrence.
fn rename_target<'a>(
    index: &'a Index,
    uri: &Uri,
    src: &str,
    offset: usize,
) -> Result<&'a Occ, String> {
    let word = word_at(src, offset);
    if let Some(w) = word.as_deref().filter(|w| KEYWORDS.contains(w)) {
        return Err(format!("`{w}` là từ khóa của Dungeon, không đổi tên được"));
    }
    let occ = doc_key(uri).and_then(|f| index.occ_at(&f, offset));
    let Some(occ) = occ else {
        return Err(match word {
            Some(w) if BUILTINS.contains(&w.as_str()) => {
                format!("`{w}` là tên dựng sẵn của ngôn ngữ, không đổi tên được")
            }
            Some(w) => format!("không tìm thấy ký hiệu `{w}` để đổi tên (kiểm tra file có lỗi cú pháp/import không)"),
            None => "không có ký hiệu nào để đổi tên ở vị trí này".to_string(),
        });
    };
    if occ.key.0.starts_with('<') {
        return Err(format!(
            "`{}` được khai báo trong thư viện chuẩn (std/prelude), không đổi tên được",
            occ.name
        ));
    }
    if occ.name == "self" {
        return Err("`self` không đổi tên được".to_string());
    }
    if let Some(d) = index.decls.get(&occ.key) {
        if d.kind == DeclKind::TraitMethod || d.in_trait_impl {
            return Err(format!(
                "`{}` là method của một trait: phải đổi tên cả trait và mọi `impl` của nó, chưa hỗ trợ",
                occ.name
            ));
        }
    }
    Ok(occ)
}

pub fn prepare_rename(
    ctx: &Ctx,
    uri: &Uri,
    src: &str,
    position: Position,
) -> Result<(Range, String), String> {
    let index = Index::build(ctx, uri, src);
    let occ = rename_target(&index, uri, src, position_to_offset(src, position))?;
    Ok((occ.range, occ.name.clone()))
}

fn valid_ident(name: &str) -> bool {
    let mut chars = name.chars();
    chars.next().is_some_and(|c| c == '_' || c.is_alphabetic()) && chars.all(is_word)
}

pub fn rename(
    ctx: &Ctx,
    uri: &Uri,
    src: &str,
    position: Position,
    new_name: &str,
) -> Result<WorkspaceEdit, String> {
    let index = Index::build(ctx, uri, src);
    let occ = rename_target(&index, uri, src, position_to_offset(src, position))?.clone();
    if !valid_ident(new_name) {
        return Err(format!(
            "`{new_name}` không phải tên hợp lệ (chữ, số và `_`, không bắt đầu bằng số)"
        ));
    }
    if KEYWORDS.contains(&new_name) || BUILTINS.contains(&new_name) {
        return Err(format!(
            "`{new_name}` là từ khóa hoặc tên dựng sẵn, không dùng làm tên được"
        ));
    }
    if let Some(p) = index.broken.first().map(|f| {
        index
            .files
            .get(f)
            .map_or(f.clone(), |i| shown_name(&i.path))
    }) {
        return Err(format!("file `{p}` có lỗi cú pháp: sửa trước khi đổi tên"));
    }
    if let Some((f, m)) = index
        .errors
        .iter()
        .find(|(_, m)| m.starts_with("không nạp được") || m.starts_with("vòng lặp import"))
    {
        return Err(format!(
            "project chưa phân tích được đầy đủ ({f}: {m}), sửa trước khi đổi tên"
        ));
    }
    if occ.name == new_name {
        return Ok(WorkspaceEdit::default());
    }
    taken(&index, &occ, new_name)?;

    let mut changes: HashMap<Uri, Vec<TextEdit>> = HashMap::new();
    for o in index.occs.iter().filter(|o| o.key == occ.key) {
        let Some(target) = index.uri_for(ctx, &o.file) else {
            continue;
        };
        changes.entry(target).or_default().push(TextEdit {
            range: o.range,
            new_text: new_name.to_string(),
        });
    }
    // the renamed project must analyse without new errors
    let mut offsets: HashMap<&String, Vec<(usize, usize)>> = HashMap::new();
    for o in index.occs.iter().filter(|o| o.key == occ.key) {
        offsets.entry(&o.file).or_default().push((o.lo, o.hi));
    }
    let mut after_ctx = Ctx {
        overlay: ctx.overlay.clone(),
        open: ctx.open.clone(),
        mod_dir: ctx.mod_dir.clone(),
        pkgs: ctx.pkgs.clone(),
    };
    let mut doc_after = src.to_string();
    for (file, spans) in offsets {
        let Some(info) = index.files.get(file) else {
            continue;
        };
        let mut text = info.src.clone();
        let mut spans = spans;
        spans.sort_unstable_by(|a, b| b.cmp(a));
        for (lo, hi) in spans {
            text.replace_range(lo..hi, new_name);
        }
        if Some(file) == doc_key(uri).as_ref() {
            doc_after = text.clone();
        }
        after_ctx.overlay.insert(file.clone(), text);
    }
    let after = Index::build(&after_ctx, uri, &doc_after);
    let mut before_errors = index.errors.clone();
    for e in &after.errors {
        match before_errors.iter().position(|b| b == e) {
            Some(i) => {
                before_errors.swap_remove(i);
            }
            None => {
                return Err(format!(
                    "đổi tên thành `{new_name}` sẽ gây lỗi mới ({}): {}",
                    e.0, e.1
                ))
            }
        }
    }
    Ok(WorkspaceEdit {
        changes: Some(changes),
        ..WorkspaceEdit::default()
    })
}

/// Is `new_name` already used where the symbol lives?
fn taken(index: &Index, occ: &Occ, new_name: &str) -> Result<(), String> {
    let clash = |what: &str| Err(format!("tên `{new_name}` đã được dùng {what}"));
    match index.decls.get(&occ.key) {
        None => {
            // local or parameter: any other name use inside the enclosing function
            let def_file = &occ.key.0;
            let def_lo = occ.key.1 as usize;
            let range = index
                .fn_ranges
                .iter()
                .filter(|(f, lo, hi)| f == def_file && *lo <= def_lo && def_lo <= *hi)
                .min_by_key(|(_, lo, hi)| hi - lo);
            if let Some((f, lo, hi)) = range {
                if index
                    .occs
                    .iter()
                    .any(|o| &o.file == f && o.lo >= *lo && o.hi <= *hi && o.name == new_name)
                {
                    return clash("trong hàm này");
                }
            }
        }
        Some(d) => {
            let prelude = || {
                dng_front::std_source("prelude")
                    .and_then(parse_document)
                    .is_some_and(|m| {
                        m.items.iter().any(|i| match &i.kind {
                            ItemKind::Fn(f) => f.name == new_name,
                            ItemKind::Struct(s) => s.name == new_name,
                            ItemKind::Enum(e) => {
                                e.name == new_name || e.variants.iter().any(|v| v.name == new_name)
                            }
                            ItemKind::Trait(t) => t.name == new_name,
                            _ => false,
                        })
                    })
            };
            for other in index.decls.values().filter(|o| o.name == new_name) {
                let same_scope = match d.kind {
                    DeclKind::Fn | DeclKind::Struct | DeclKind::Enum | DeclKind::Trait => {
                        other.file == d.file
                            && matches!(
                                other.kind,
                                DeclKind::Fn | DeclKind::Struct | DeclKind::Enum | DeclKind::Trait
                            )
                    }
                    DeclKind::Field | DeclKind::Method => {
                        other.container == d.container
                            && matches!(other.kind, DeclKind::Field | DeclKind::Method)
                    }
                    DeclKind::Variant => other.file == d.file && other.kind == DeclKind::Variant,
                    DeclKind::TraitMethod => false,
                };
                if same_scope {
                    return clash("trong phạm vi này");
                }
            }
            if matches!(
                d.kind,
                DeclKind::Fn
                    | DeclKind::Struct
                    | DeclKind::Enum
                    | DeclKind::Trait
                    | DeclKind::Variant
            ) && prelude()
            {
                return clash("trong prelude của ngôn ngữ");
            }
        }
    }
    Ok(())
}
