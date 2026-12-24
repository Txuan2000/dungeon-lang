//! Rename: symbols, trait methods with their implementations, the local name of an import, and a
//! module together with its file. The renamed project is analysed again before anything is returned.
use super::*;
use lsp_types::{
    DocumentChangeOperation, DocumentChanges, OneOf, OptionalVersionedTextDocumentIdentifier,
    RenameFile, ResourceOp, TextDocumentEdit,
};

struct Edit {
    file: String,
    lo: usize,
    hi: usize,
    text: String,
}

enum Target {
    Symbol(Occ),
    /// `util` in `util.f()`: declared by this import of the file
    Local(Import),
    /// the last segment of an import path: the module itself
    Module(Import),
}

/// Byte range of the last segment of the import's path.
fn last_segment(src: &str, import: &Import) -> Option<(usize, usize)> {
    let (lo, hi) = (import.span.lo as usize, import.span.hi as usize);
    let end = lo + src.get(lo..hi)?.find(&import.path.join("."))? + import.path.join(".").len();
    Some((end - import.path.last()?.len(), end))
}

fn target(
    index: &Index,
    uri: &Uri,
    src: &str,
    offset: usize,
) -> Result<(Target, usize, usize), String> {
    let word = crate::lsp::word_under_cursor(src, offset).map(|(w, _)| w);
    if let Some(w) = word.as_deref().filter(|w| KEYWORDS.contains(w)) {
        return Err(format!("`{w}` là từ khóa của Dungeon, không đổi tên được"));
    }
    if let Some(import) = import_at(src, offset) {
        if let Some((lo, hi)) = last_segment(src, &import) {
            if (lo..=hi).contains(&offset) {
                return Ok((Target::Module(import), lo, hi));
            }
            let alias = import.alias.clone().unwrap_or_default();
            let at = narrow(src, hi as u32, import.span.hi, &alias, false);
            if let Some((lo, hi)) = at.filter(|(lo, hi)| (*lo..=*hi).contains(&offset)) {
                return Ok((Target::Local(import), lo, hi));
            }
        }
    }
    let file = doc_key(uri);
    let occ = file.as_ref().and_then(|f| index.occ_at(f, offset));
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
    if Some(&occ.key.0) == file.as_ref() {
        let declares = |i: &Import| (i.span.lo, i.span.hi) == (occ.key.1, occ.key.2);
        if let Some(import) = imports_of(src).into_iter().find(declares) {
            return Ok((Target::Local(import), occ.lo, occ.hi));
        }
    }
    Ok((Target::Symbol(occ.clone()), occ.lo, occ.hi))
}

pub fn prepare_rename(
    ctx: &Ctx,
    uri: &Uri,
    src: &str,
    position: Position,
) -> Result<(Range, String), String> {
    let index = Index::build(ctx, uri, src);
    let (target, lo, hi) = target(&index, uri, src, position_to_offset(src, position))?;
    if let Target::Module(import) = &target {
        own_module(ctx, import)?;
    }
    let range = Range::new(offset_to_position(src, lo), offset_to_position(src, hi));
    Ok((range, src[lo..hi].to_string()))
}

/// The file of an imported module that belongs to this project.
fn own_module(ctx: &Ctx, import: &Import) -> Result<PathBuf, String> {
    let full = import.path.join(".");
    if import.path[0] == "std" {
        return Err(format!(
            "`{full}` là module của thư viện chuẩn, không đổi tên được"
        ));
    }
    let path = ctx.module_path(&full).filter(|p| p.is_file());
    let own = |p: &PathBuf| ctx.mod_dir.as_ref().is_some_and(|d| p.starts_with(d));
    if ctx.package(&full).is_some() && !path.as_ref().is_some_and(own) {
        return Err(format!(
            "`{full}` thuộc một gói trong [deps], không đổi tên từ project này được"
        ));
    }
    path.ok_or_else(|| format!("không tìm thấy file của module `{full}`"))
}

fn valid_ident(name: &str) -> bool {
    let mut chars = name.chars();
    chars.next().is_some_and(|c| c == '_' || c.is_alphabetic()) && chars.all(is_word)
}

/// Edits that give the module imported by `import` the name `new` inside `file`.
fn local_edits(
    index: &Index,
    file: &str,
    src: &str,
    import: &Import,
    new: &str,
    add_alias: bool,
) -> Result<Vec<Edit>, String> {
    let taken = |o: &&Occ| o.file == file && o.name == new;
    if index.occs.iter().any(|o| taken(&o)) {
        return Err(format!("tên `{new}` đã được dùng trong file này"));
    }
    let edit = |lo: usize, hi: usize, text: String| Edit {
        file: file.to_string(),
        lo,
        hi,
        text,
    };
    let key: Key = (file.to_string(), import.span.lo, import.span.hi);
    let uses = index.occs.iter().filter(|o| o.key == key && !o.decl);
    let mut out: Vec<Edit> = uses.map(|o| edit(o.lo, o.hi, new.to_string())).collect();
    if add_alias {
        let (_, end) = last_segment(src, import).ok_or("không đọc được lệnh import này")?;
        match &import.alias {
            Some(old) => {
                let (lo, hi) = narrow(src, end as u32, import.span.hi, old, false)
                    .ok_or("không đọc được lệnh import này")?;
                out.push(edit(lo, hi, new.to_string()));
            }
            None => out.push(edit(end, end, format!(" as {new}"))),
        }
    }
    Ok(out)
}

pub fn rename(
    ctx: &Ctx,
    uri: &Uri,
    src: &str,
    position: Position,
    new_name: &str,
    moves_files: bool,
) -> Result<WorkspaceEdit, String> {
    let index = Index::build(ctx, uri, src);
    let (target, lo, hi) = target(&index, uri, src, position_to_offset(src, position))?;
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
    if &src[lo..hi] == new_name {
        return Ok(WorkspaceEdit::default());
    }
    let doc = doc_key(uri).ok_or("tài liệu này không có địa chỉ")?;
    let mut edits: Vec<Edit> = vec![];
    let mut moved: Option<(PathBuf, PathBuf)> = None;
    match target {
        Target::Symbol(occ) => {
            let keys = index.same_method(&occ.key);
            check_owned(ctx, uri, src, &index, &keys)?;
            for key in &keys {
                taken(&index, key, new_name)?;
            }
            for o in index.occs.iter().filter(|o| keys.contains(&o.key)) {
                edits.push(Edit {
                    file: o.file.clone(),
                    lo: o.lo,
                    hi: o.hi,
                    text: new_name.to_string(),
                });
            }
        }
        Target::Local(import) => {
            edits = local_edits(&index, &doc, src, &import, new_name, true)?;
        }
        Target::Module(import) => {
            let from = own_module(ctx, &import)?;
            if !moves_files {
                return Err("trình soạn thảo này không cho dg đổi tên file, nên không đổi tên module được; đổi tên file bằng tay rồi sửa các dòng `import`".to_string());
            }
            let to = from.with_file_name(format!("{new_name}.dg"));
            if to.exists() {
                return Err(format!("đã có file `{}`", shown_name(&to)));
            }
            for (path, text) in ctx.project_files(uri, src) {
                let file = file_key(&path);
                for i in imports_of(&text) {
                    if i.kind != ImportKind::Module || i.path != import.path {
                        continue;
                    }
                    let (lo, hi) =
                        last_segment(&text, &i).ok_or("không đọc được một lệnh import")?;
                    edits.push(Edit {
                        file: file.clone(),
                        lo,
                        hi,
                        text: new_name.to_string(),
                    });
                    if i.alias.is_none() {
                        edits.extend(local_edits(&index, &file, &text, &i, new_name, false)?);
                    }
                }
            }
            moved = Some((from, to));
        }
    }
    let after = apply(&index, &edits);
    no_new_errors(ctx, uri, src, &index, after, moved.as_ref(), new_name)?;
    workspace_edit(ctx, &index, edits, moved)
}

/// Every declaration must be in a file of this project, not in a package.
fn check_owned(ctx: &Ctx, uri: &Uri, src: &str, index: &Index, keys: &[Key]) -> Result<(), String> {
    let files = ctx.project_files(uri, src);
    let owned = |k: &Key| files.is_empty() || files.iter().any(|(p, _)| file_key(p) == k.0);
    if let Some(key) = keys.iter().find(|k| !owned(k)) {
        let shown = index.files.get(&key.0).map(|f| shown_name(&f.path));
        return Err(format!(
            "tên này khai báo ngoài project ({}), không đổi được",
            shown.unwrap_or_else(|| key.0.clone())
        ));
    }
    let Some(decl) = index.decls.get(&keys[0]) else {
        return Ok(());
    };
    let of = match decl.kind {
        DeclKind::TraitMethod => decl.container.clone(),
        _ => match &decl.impl_of {
            Some(t) => t.clone(),
            None => return Ok(()),
        },
    };
    let declared = |d: &&Decl| d.kind == DeclKind::Trait && d.name == of;
    match index.decls.values().filter(declared).count() {
        1 => Ok(()),
        0 => Err(format!(
            "`{}` là method của trait `{of}` khai báo ngoài project, không đổi tên được",
            decl.name
        )),
        _ => Err(format!(
            "project có nhiều trait tên `{of}`: đổi tên trait trước để biết `{}` thuộc trait nào",
            decl.name
        )),
    }
}

/// The text of every edited file after the edits.
fn apply(index: &Index, edits: &[Edit]) -> HashMap<String, String> {
    let mut by_file: HashMap<&String, Vec<&Edit>> = HashMap::new();
    for e in edits {
        by_file.entry(&e.file).or_default().push(e);
    }
    let mut out = HashMap::new();
    for (file, mut edits) in by_file {
        let Some(info) = index.files.get(file) else {
            continue;
        };
        let mut text = info.src.clone();
        edits.sort_by_key(|e| std::cmp::Reverse((e.lo, e.hi)));
        for e in edits {
            text.replace_range(e.lo..e.hi, &e.text);
        }
        out.insert(file.clone(), text);
    }
    out
}

fn no_new_errors(
    ctx: &Ctx,
    uri: &Uri,
    src: &str,
    index: &Index,
    after: HashMap<String, String>,
    moved: Option<&(PathBuf, PathBuf)>,
    new_name: &str,
) -> Result<(), String> {
    let doc = doc_key(uri).unwrap_or_default();
    let doc_after = after.get(&doc).cloned().unwrap_or_else(|| src.to_string());
    let mut overlay = ctx.overlay.clone();
    if let Some((from, to)) = moved {
        let key = file_key(from);
        let text = after.get(&key).or_else(|| ctx.overlay.get(&key)).cloned();
        let text = text.or_else(|| std::fs::read_to_string(from).ok());
        overlay.insert(file_key(to), text.unwrap_or_default());
    }
    overlay.extend(after);
    let after = Index::build(&ctx.with_overlay(overlay), uri, &doc_after);
    let mut known = index.errors.clone();
    for e in &after.errors {
        match known.iter().position(|b| b == e) {
            Some(i) => {
                known.swap_remove(i);
            }
            None => {
                return Err(format!(
                    "đổi tên thành `{new_name}` sẽ gây lỗi mới ({}): {}",
                    e.0, e.1
                ))
            }
        }
    }
    Ok(())
}

fn workspace_edit(
    ctx: &Ctx,
    index: &Index,
    edits: Vec<Edit>,
    moved: Option<(PathBuf, PathBuf)>,
) -> Result<WorkspaceEdit, String> {
    let mut changes: HashMap<Uri, Vec<TextEdit>> = HashMap::new();
    for e in edits {
        let (Some(uri), Some(info)) = (index.uri_for(ctx, &e.file), index.files.get(&e.file))
        else {
            continue;
        };
        changes.entry(uri).or_default().push(TextEdit {
            range: Range::new(
                offset_to_position(&info.src, e.lo),
                offset_to_position(&info.src, e.hi),
            ),
            new_text: e.text,
        });
    }
    let Some((from, to)) = moved else {
        return Ok(WorkspaceEdit {
            changes: Some(changes),
            ..WorkspaceEdit::default()
        });
    };
    let bad = || "đường dẫn file không biểu diễn được".to_string();
    let mut ops: Vec<DocumentChangeOperation> = changes
        .into_iter()
        .map(|(uri, edits)| {
            DocumentChangeOperation::Edit(TextDocumentEdit {
                text_document: OptionalVersionedTextDocumentIdentifier { uri, version: None },
                edits: edits.into_iter().map(OneOf::Left).collect(),
            })
        })
        .collect();
    ops.push(DocumentChangeOperation::Op(ResourceOp::Rename(
        RenameFile {
            old_uri: ctx.uri_of(&from).ok_or_else(bad)?,
            new_uri: uri_from_path(&to).parse().map_err(|_| bad())?,
            options: None,
            annotation_id: None,
        },
    )));
    Ok(WorkspaceEdit {
        document_changes: Some(DocumentChanges::Operations(ops)),
        ..WorkspaceEdit::default()
    })
}

/// Is `new_name` already used where the symbol lives?
fn taken(index: &Index, key: &Key, new_name: &str) -> Result<(), String> {
    let clash = |what: &str| Err(format!("tên `{new_name}` đã được dùng {what}"));
    match index.decls.get(key) {
        None => {
            // local or parameter: any other name use inside the enclosing function
            let def_file = &key.0;
            let def_lo = key.1 as usize;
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
                dg_front::std_source("prelude")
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
                    DeclKind::TraitMethod => {
                        other.container == d.container && other.kind == DeclKind::TraitMethod
                    }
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
