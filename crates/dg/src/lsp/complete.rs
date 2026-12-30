use super::nav::Ctx;
use super::{analyze, is_word_char, parse_document, position_to_offset, uri_path};
use dg_ast::{Item, ItemKind};
use dg_front::UNFINISHED_NAME;
use lsp_types::{CompletionItem, CompletionItemKind, Position, Uri};
use std::collections::HashSet;

const CONTRACT_WORDS: [&str; 3] = ["requires", "ensures", "invariant"];
const TYPES: [&str; 24] = [
    "int", "i8", "i16", "i32", "i64", "u8", "u16", "u32", "u64", "float", "f32", "bool", "char",
    "str", "list", "dict", "array", "ptr", "Option", "Result", "Rc", "Arc", "Weak", "Self",
];
const MOST_BROKEN_LINES: usize = 40;

pub fn completions(ctx: &Ctx, src: &str, uri: &Uri, position: Position) -> Vec<CompletionItem> {
    let offset = position_to_offset(src, position);
    let word = word_around(src, offset);
    let line_start = src[..word.start].rfind('\n').map_or(0, |i| i + 1);
    let before = src[line_start..word.start].trim_start();
    if before == "@" {
        let names = dg_front::FN_ATTRIBUTES.iter();
        return names
            .map(|n| item(n, CompletionItemKind::KEYWORD, "attribute"))
            .collect();
    }
    if let Some(path) = before.strip_prefix("import ") {
        return importable(ctx, src, uri, path.trim_start());
    }
    let after_dot = before.ends_with('.');
    let text = readable(src, &word);
    let found = text.as_deref().and_then(|t| offered(ctx, uri, t));
    if after_dot {
        return found.unwrap_or_default();
    }
    let mut items = found.unwrap_or_else(|| {
        let module = text.as_deref().and_then(parse_document);
        declared(&module.map_or(vec![], |m| m.items))
    });
    items.extend(language_words());
    if before.starts_with("ensures ") {
        items.push(item(
            "result",
            CompletionItemKind::VARIABLE,
            "giá trị trả về",
        ));
    }
    let mut seen = HashSet::new();
    items.retain(|i| seen.insert(i.label.clone()));
    items
}

fn word_around(src: &str, offset: usize) -> std::ops::Range<usize> {
    let start = src[..offset].trim_end_matches(is_word_char).len();
    let rest = &src[offset..];
    let end = src.len() - rest.trim_start_matches(is_word_char).len();
    start..end
}

fn offered(ctx: &Ctx, uri: &Uri, text: &str) -> Option<Vec<CompletionItem>> {
    let end = text.find(UNFINISHED_NAME)? + UNFINISHED_NAME.len();
    let analysis = analyze(ctx, uri, text)?;
    let set = analysis
        .members
        .iter()
        .find(|m| m.span.file == 0 && m.span.hi as usize == end)?;
    let items = set.items.iter().map(|m| {
        let kind = match m.kind {
            "variable" => CompletionItemKind::VARIABLE,
            "module" => CompletionItemKind::MODULE,
            "field" => CompletionItemKind::FIELD,
            "method" => CompletionItemKind::METHOD,
            "function" => CompletionItemKind::FUNCTION,
            "struct" => CompletionItemKind::STRUCT,
            "enum" => CompletionItemKind::ENUM,
            "variant" => CompletionItemKind::ENUM_MEMBER,
            "const" => CompletionItemKind::CONSTANT,
            "trait" => CompletionItemKind::INTERFACE,
            _ => CompletionItemKind::TEXT,
        };
        item(&m.label, kind, &m.detail)
    });
    Some(items.collect())
}

fn readable(src: &str, word: &std::ops::Range<usize>) -> Option<String> {
    let whole = format!(
        "{}{UNFINISHED_NAME}{}",
        &src[..word.start],
        &src[word.end..]
    );
    if first_broken_line(&whole).is_none() {
        return Some(whole);
    }
    let mut lines: Vec<String> = whole.lines().map(str::to_string).collect();
    let current = src[..word.start].matches('\n').count();
    lines[current] = alone(&lines[current]);
    let mut emptied = HashSet::new();
    for _ in 0..MOST_BROKEN_LINES {
        let text = lines.join("\n") + "\n";
        let Some(mut broken) = first_broken_line(&text) else {
            return Some(text);
        };
        while broken > 0 && lines.get(broken).is_none_or(|l| l.trim().is_empty()) {
            broken -= 1;
        }
        if broken == current {
            return None;
        }
        let indent = indent_of(&lines[broken]);
        let ends_block = lines[broken].trim() == "pass" || !emptied.insert(broken);
        lines[broken] = match ends_block || indent.is_empty() {
            true => String::new(),
            false => format!("{indent}pass"),
        };
    }
    None
}

fn first_broken_line(text: &str) -> Option<usize> {
    let mut next_id = 0;
    let diags = dg_parse::parse_file(0, text, &mut next_id).err()?;
    let at = diags.iter().map(|d| d.span.lo as usize).min().unwrap_or(0);
    Some(text[..at.min(text.len())].matches('\n').count())
}

fn indent_of(line: &str) -> &str {
    &line[..line.len() - line.trim_start().len()]
}

fn alone(line: &str) -> String {
    let at = line.find(UNFINISHED_NAME).unwrap_or(0);
    let mut depth = 0;
    let receiver = line[..at]
        .char_indices()
        .rev()
        .take_while(|(_, c)| {
            match c {
                ')' | ']' => depth += 1,
                '(' | '[' => depth -= 1,
                _ => {}
            }
            depth > 0 || (depth == 0 && (is_word_char(*c) || ".()[]".contains(*c)))
        })
        .last()
        .map_or(at, |(i, _)| i);
    let receiver = match line[..at].ends_with('.') {
        true => &line[receiver..at],
        false => "",
    };
    format!("{}{receiver}{UNFINISHED_NAME}", indent_of(line))
}

fn importable(ctx: &Ctx, src: &str, uri: &Uri, path: &str) -> Vec<CompletionItem> {
    let module = |n: &str| item(n, CompletionItemKind::MODULE, "module");
    if path == "std." {
        return dg_front::std_modules().map(module).collect();
    }
    if !path.is_empty() && !path.ends_with('.') {
        return vec![];
    }
    let mut names = HashSet::new();
    if let (Some(dir), Some(own)) = (&ctx.mod_dir, uri_path(uri)) {
        for (file, _) in ctx.project_files(uri, src) {
            let Ok(relative) = file
                .with_extension("")
                .strip_prefix(dir)
                .map(|p| p.to_owned())
            else {
                continue;
            };
            let parts: Vec<_> = relative.iter().map(|p| p.to_string_lossy()).collect();
            let rest = parts.join(".");
            let next = rest.strip_prefix(path).and_then(|r| r.split('.').next());
            if let Some(next) = next.filter(|n| file != own && !n.is_empty()) {
                names.insert(next.to_string());
            }
        }
    }
    let mut items: Vec<_> = names.iter().map(|n| module(n)).collect();
    if path.is_empty() {
        items.extend(["std", "c", "cpp", "rust"].map(module));
        items.extend(ctx.pkgs.iter().map(|p| module(&p.name)));
    }
    items
}

fn language_words() -> Vec<CompletionItem> {
    let keywords = dg_parse::KEYWORDS.iter().chain(&CONTRACT_WORDS);
    let mut items: Vec<_> = keywords
        .map(|w| item(w, CompletionItemKind::KEYWORD, "keyword"))
        .collect();
    let functions = dg_front::BUILTIN_FNS.iter();
    items.extend(functions.map(|f| item(f, CompletionItemKind::FUNCTION, "builtin function")));
    items.extend(TYPES.map(|t| item(t, CompletionItemKind::CLASS, "builtin type")));
    let variants = ["Some", "None", "Ok", "Err"];
    items.extend(variants.map(|v| item(v, CompletionItemKind::ENUM_MEMBER, "builtin variant")));
    items
}

fn declared(items: &[Item]) -> Vec<CompletionItem> {
    let mut out = vec![];
    for i in items {
        match &i.kind {
            ItemKind::When { items, .. } => out.extend(declared(items)),
            ItemKind::Const { name, .. } => {
                out.push(item(name, CompletionItemKind::CONSTANT, "const"));
            }
            ItemKind::Fn(f) => out.push(item(&f.name, CompletionItemKind::FUNCTION, "function")),
            ItemKind::Struct(s) => out.push(item(&s.name, CompletionItemKind::STRUCT, "struct")),
            ItemKind::Enum(e) => out.push(item(&e.name, CompletionItemKind::ENUM, "enum")),
            ItemKind::Trait(t) => out.push(item(&t.name, CompletionItemKind::INTERFACE, "trait")),
            ItemKind::Impl(_) | ItemKind::Import(_) => {}
        }
    }
    out
}

fn item(label: &str, kind: CompletionItemKind, detail: &str) -> CompletionItem {
    CompletionItem {
        label: label.to_string(),
        kind: Some(kind),
        detail: Some(detail.to_string()),
        ..CompletionItem::default()
    }
}
