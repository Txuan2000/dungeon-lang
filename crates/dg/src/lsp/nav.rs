//! Cross-file navigation for `dg lsp`: go to definition (user modules and std), references and
//! rename. Every file of the project is analysed by the front end (`analyze_with`), which reports
//! each name use together with its declaration; nothing here runs project code (S15).
use super::{
    c_header, host_target_info, offset_to_position, parse_document, position_to_offset, uri_path,
};
use dg_ast::{Import, ImportKind, Item, ItemKind, Severity, SourceMap};
use lsp_types::{Location, Position, Range, TextEdit, Uri, WorkspaceEdit};
use std::cell::RefCell;
use std::collections::hash_map::DefaultHasher;
use std::collections::{HashMap, HashSet};
use std::hash::{Hash, Hasher};
use std::panic::{catch_unwind, AssertUnwindSafe};
use std::path::{Path, PathBuf};
use std::rc::Rc;

mod rename;
pub use rename::{prepare_rename, rename};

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

#[derive(Clone)]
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

#[derive(Clone)]
pub struct Decl {
    pub file: String,
    pub name: String,
    pub kind: DeclKind,
    /// type / trait / enum the member belongs to
    pub container: String,
    /// the trait, for a method of an `impl Trait for T`
    pub impl_of: Option<String>,
}

#[derive(Clone)]
pub struct FileInfo {
    pub path: PathBuf,
    pub src: String,
}

#[derive(Default, Clone)]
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

type Loaded = Result<(String, String), String>;

/// Analyses kept between requests. An entry holds while the file, every module and every C header
/// it was made from still read the same.
#[derive(Default)]
pub struct Cache(RefCell<HashMap<String, Cached>>);

struct Cached {
    src: u64,
    modules: Vec<(String, u64)>,
    headers: Vec<(String, u64)>,
    found: Rc<Index>,
}

const MAX_CACHED: usize = 2000;

fn hash_of(v: &impl Hash) -> u64 {
    let mut h = DefaultHasher::new();
    v.hash(&mut h);
    h.finish()
}

/// What the front end may read: open (unsaved) documents first, then the disk.
pub struct Ctx<'a> {
    pub overlay: HashMap<String, String>,
    pub open: HashMap<String, Uri>,
    pub mod_dir: Option<PathBuf>,
    /// `[deps]` packages, offline only (path deps + cache; S15: nothing downloaded or run)
    pub pkgs: Vec<crate::pkg::Package>,
    /// why `pkgs` is empty although dg.toml has `[deps]`
    pkg_error: Option<String>,
    cache: &'a Cache,
    loaded: RefCell<HashMap<String, Loaded>>,
    headers: RefCell<HashMap<String, Result<String, String>>>,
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

/// Folder `import a.b` is relative to: `src/` of the project (nearest `dg.toml`), else the
/// folder of the file.
pub fn module_dir(path: &Path) -> PathBuf {
    for dir in path.ancestors().skip(1) {
        if dir.join("dg.toml").is_file() {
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

impl<'a> Ctx<'a> {
    pub fn new(documents: &HashMap<Uri, String>, cache: &'a Cache, doc: &Uri) -> Ctx<'a> {
        let mut overlay = HashMap::new();
        let mut open = HashMap::new();
        for (uri, text) in documents {
            if let Some(path) = uri_path(uri) {
                overlay.insert(file_key(&path), text.clone());
                open.insert(file_key(&path), uri.clone());
            }
        }
        let found = uri_path(doc).map(|p| crate::pkg::offline_packages(&p));
        let (pkgs, pkg_error) = match found {
            Some(Ok(pkgs)) => (pkgs, None),
            Some(Err(e)) => (vec![], Some(e)),
            None => (vec![], None),
        };
        Ctx {
            overlay,
            open,
            mod_dir: uri_path(doc).map(|p| module_dir(&p)),
            pkgs,
            pkg_error,
            cache,
            loaded: Default::default(),
            headers: Default::default(),
        }
    }

    /// The project after an edit: the same packages, other texts.
    fn with_overlay(&self, overlay: HashMap<String, String>) -> Ctx<'a> {
        Ctx {
            overlay,
            open: self.open.clone(),
            mod_dir: self.mod_dir.clone(),
            pkgs: self.pkgs.clone(),
            pkg_error: self.pkg_error.clone(),
            cache: self.cache,
            loaded: Default::default(),
            headers: Default::default(),
        }
    }

    pub fn header(&self, uri: &Uri, name: &str) -> Result<String, String> {
        if let Some(found) = self.headers.borrow().get(name) {
            return found.clone();
        }
        let found = c_header(uri, name);
        let mut headers = self.headers.borrow_mut();
        headers.insert(name.to_string(), found.clone());
        found
    }

    pub fn load(&self, name: &str) -> Loaded {
        if let Some(found) = self.loaded.borrow().get(name) {
            return found.clone();
        }
        let found = self.read_module(name);
        let mut loaded = self.loaded.borrow_mut();
        loaded.insert(name.to_string(), found.clone());
        found
    }

    fn package(&self, module: &str) -> Option<&crate::pkg::Package> {
        let first = module.split('.').next()?;
        self.pkgs.iter().find(|p| p.name == first)
    }

    /// The file of the user module `name` (`a.b`), in the project or in a package.
    fn module_path(&self, name: &str) -> Option<PathBuf> {
        if let Some(p) = self.package(name) {
            let rest: Vec<&str> = name.split('.').skip(1).collect();
            return Some(crate::pkg::module_file(p, &rest).1);
        }
        let dir = self.mod_dir.as_ref()?;
        Some(dir.join(crate::source::file_name(dir, &name.replace('.', "/"))))
    }

    fn read_module(&self, name: &str) -> Loaded {
        let (Some(dir), Some(path)) = (&self.mod_dir, self.module_path(name)) else {
            return Err("`import` module chỉ hỗ trợ file trên đĩa".to_string());
        };
        match self.overlay.get(&file_key(&path)) {
            Some(text) => Ok((shown_name(&path), text.clone())),
            None => crate::load_user_module(dir, &self.pkgs, name)
                .map(|(_, src)| (shown_name(&path), src))
                .map_err(|e| match &self.pkg_error {
                    Some(why) => format!("{e} ({why})"),
                    None => e,
                }),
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

    /// Analyses `src` as the main file `name` (or reuses the last analysis) and adds what it found.
    pub fn add_file(&mut self, ctx: &Ctx, name: &str, uri: &Uri, src: &str) {
        let same = |c: &Cached| {
            let modules = |(n, h): &(String, u64)| hash_of(&ctx.load(n)) == *h;
            let headers = |(n, h): &(String, u64)| hash_of(&ctx.header(uri, n)) == *h;
            c.src == hash_of(&src) && c.modules.iter().all(modules) && c.headers.iter().all(headers)
        };
        let kept = ctx
            .cache
            .0
            .borrow()
            .get(name)
            .filter(|c| same(c))
            .map(|c| c.found.clone());
        let found = kept.unwrap_or_else(|| {
            let (modules, headers) = (RefCell::new(vec![]), RefCell::new(vec![]));
            let mut found = Index::default();
            found.analyse(ctx, name, uri, src, &modules, &headers);
            let found = Rc::new(found);
            let mut cache = ctx.cache.0.borrow_mut();
            if cache.len() >= MAX_CACHED {
                cache.clear();
            }
            let entry = Cached {
                src: hash_of(&src),
                modules: modules.into_inner(),
                headers: headers.into_inner(),
                found: found.clone(),
            };
            cache.insert(name.to_string(), entry);
            found
        });
        for o in &found.occs {
            if self.seen.insert((o.file.clone(), o.lo, o.hi)) {
                self.occs.push(o.clone());
            }
        }
        for (k, d) in &found.defs {
            self.defs.entry(k.clone()).or_insert_with(|| d.clone());
        }
        for (k, f) in &found.files {
            self.files.entry(k.clone()).or_insert_with(|| f.clone());
        }
        self.errors.extend(found.errors.iter().cloned());
    }

    fn analyse(
        &mut self,
        ctx: &Ctx,
        name: &str,
        uri: &Uri,
        src: &str,
        used_modules: &RefCell<Vec<(String, u64)>>,
        used_headers: &RefCell<Vec<(String, u64)>>,
    ) {
        let mut sm = SourceMap::default();
        let id = sm.add(name.to_string(), src.to_string());
        let outcome = catch_unwind(AssertUnwindSafe(|| {
            let headers = |h: &str| {
                let found = ctx.header(uri, h);
                used_headers
                    .borrow_mut()
                    .push((h.to_string(), hash_of(&found)));
                found
            };
            let modules = |n: &str| {
                let found = ctx.load(n);
                used_modules
                    .borrow_mut()
                    .push((n.to_string(), hash_of(&found)));
                found
            };
            let loaders = dg_front::Loaders {
                c_headers: Some(&headers),
                modules: Some(&modules),
            };
            dg_front::analyze_with(&mut sm, id, &host_target_info(), loaders)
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
            let import = def_src[r.def.lo as usize..].starts_with("import");
            let declared = |n: &str| narrow(def_src, r.def.lo, r.def.hi, n, !import);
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
        for (span, name, kind, container, impl_of) in decls {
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
                    impl_of,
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

    /// `key`, and when it is a trait's method or an implementation of one: the trait's
    /// declaration and every implementation, which can only change together.
    fn same_method(&self, key: &Key) -> Vec<Key> {
        let group = |d: &Decl| match d.kind {
            DeclKind::TraitMethod => Some((d.container.clone(), d.name.clone())),
            _ => Some((d.impl_of.clone()?, d.name.clone())),
        };
        let Some(want) = self.decls.get(key).and_then(group) else {
            return vec![key.clone()];
        };
        let members = self
            .decls
            .iter()
            .filter(|(_, d)| group(d).as_ref() == Some(&want));
        members.map(|(k, _)| k.clone()).collect()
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

type DeclRow = ((u32, u32), String, DeclKind, String, Option<String>);

fn collect_decls(
    items: &[Item],
    out: &mut Vec<DeclRow>,
    fns: &mut Vec<(String, usize, usize)>,
    file: &str,
) {
    let func = |f: &dg_ast::FnDecl,
                kind: DeclKind,
                container: &str,
                impl_of: Option<String>,
                out: &mut Vec<DeclRow>,
                fns: &mut Vec<(String, usize, usize)>| {
        out.push((
            (f.span.lo, f.span.hi),
            f.name.clone(),
            kind,
            container.to_string(),
            impl_of,
        ));
        if let Some(body) = &f.body {
            fns.push((file.to_string(), f.span.lo as usize, body.span.hi as usize));
        }
    };
    for item in items {
        match &item.kind {
            ItemKind::When { items, .. } => collect_decls(items, out, fns, file),
            ItemKind::Fn(f) => func(f, DeclKind::Fn, "", None, out, fns),
            ItemKind::Struct(s) => {
                out.push((
                    (s.span.lo, s.span.hi),
                    s.name.clone(),
                    DeclKind::Struct,
                    String::new(),
                    None,
                ));
                for field in &s.fields {
                    out.push((
                        (field.span.lo, field.span.hi),
                        field.name.clone(),
                        DeclKind::Field,
                        s.name.clone(),
                        None,
                    ));
                }
            }
            ItemKind::Enum(e) => {
                out.push((
                    (e.span.lo, e.span.hi),
                    e.name.clone(),
                    DeclKind::Enum,
                    String::new(),
                    None,
                ));
                for v in &e.variants {
                    out.push((
                        (v.span.lo, v.span.hi),
                        v.name.clone(),
                        DeclKind::Variant,
                        e.name.clone(),
                        None,
                    ));
                }
            }
            ItemKind::Trait(t) => {
                out.push((
                    (t.span.lo, t.span.hi),
                    t.name.clone(),
                    DeclKind::Trait,
                    String::new(),
                    None,
                ));
                for m in &t.methods {
                    func(m, DeclKind::TraitMethod, &t.name, None, out, fns);
                }
            }
            ItemKind::Impl(imp) => {
                let ty = super::type_name(&imp.ty);
                let of = imp.trait_.as_ref().map(super::type_name);
                for m in &imp.methods {
                    if let ItemKind::Fn(f) = &m.kind {
                        func(f, DeclKind::Method, &ty, of.clone(), out, fns);
                    }
                }
            }
            ItemKind::Import(_) | ItemKind::Const { .. } => {}
        }
    }
}

// ---------------------------------------------------------------- go to definition

/// Where the std module `name` can be opened read-only: the embedded source is written once under
/// `~/.dg/std-src/<version>/` (a plain file, so every editor can open it; no network).
fn std_file(name: &str) -> Option<PathBuf> {
    let src = dg_front::std_source(name)?;
    let dir = crate::toolchain::dg_home()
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
    if occ.key.0 == file {
        if let Some(location) = import_target(ctx, src, occ.key.1 as usize) {
            return Some(lsp_types::GotoDefinitionResponse::Scalar(location));
        }
    }
    def_location(&index, ctx, &occ.key).map(lsp_types::GotoDefinitionResponse::Scalar)
}

fn imports(items: &[Item], out: &mut Vec<Import>) {
    for item in items {
        match &item.kind {
            ItemKind::Import(i) => out.push(i.clone()),
            ItemKind::When { items, .. } => imports(items, out),
            _ => {}
        }
    }
}

/// The imports of `src` (also under `when`); none when it does not parse.
fn imports_of(src: &str) -> Vec<Import> {
    let mut out = vec![];
    if let Some(module) = parse_document(src) {
        imports(&module.items, &mut out);
    }
    out
}

fn import_at(src: &str, offset: usize) -> Option<Import> {
    imports_of(src).into_iter().find(|i| {
        i.kind == ImportKind::Module && (i.span.lo as usize..=i.span.hi as usize).contains(&offset)
    })
}

fn import_target(ctx: &Ctx, src: &str, offset: usize) -> Option<Location> {
    let import = import_at(src, offset)?;
    let zero = Range::new(Position::new(0, 0), Position::new(0, 0));
    if import.path.first().map(String::as_str) == Some("std") && import.path.len() == 2 {
        let uri = uri_from_path(&std_file(&import.path[1])?).parse().ok()?;
        return Some(Location { uri, range: zero });
    }
    let path = ctx.module_path(&import.path.join("."))?;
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
    let keys = index.same_method(&occ.key);
    index
        .occs
        .iter()
        .filter(|o| keys.contains(&o.key) && (include_declaration || !o.decl))
        .filter_map(|o| index.location(ctx, o))
        .collect()
}

fn doc_key(uri: &Uri) -> Option<String> {
    Some(match uri_path(uri) {
        Some(p) => file_key(&p),
        None => name_key(uri.as_str()),
    })
}
