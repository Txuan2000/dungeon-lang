//! `textDocument/codeAction`: quick fixes keyed on the exact wording of the front end's
//! diagnostics (dg-front check.rs). Pure text -> WorkspaceEdit; nothing is compiled here.
use super::{offset_to_position, parse_document, position_to_offset};
use lsp_types::{
    CodeAction, CodeActionKind, CodeActionOrCommand, Diagnostic, Position, Range, TextEdit, Uri,
    WorkspaceEdit,
};
use std::collections::HashMap;

/// Methods `check.rs` accepts on numbers (`builtin_sig` cast table).
const CASTS: &[&str] = &[
    "to_int", "to_i64", "to_i8", "to_i16", "to_i32", "to_u8", "to_u16", "to_u32", "to_u64",
    "to_float", "to_f32",
];

pub fn code_actions(src: &str, uri: &Uri, diags: &[Diagnostic]) -> Vec<CodeActionOrCommand> {
    let mut out = Vec::new();
    for d in diags {
        let msg = d.message.lines().next().unwrap_or("");
        let fixes: Vec<(String, Vec<TextEdit>)> = if let Some(rest) =
            msg.strip_prefix("kiểu không khớp: cần `")
        {
            convert(src, d, rest).into_iter().collect()
        } else if msg.starts_with("gọi hàm C `") && msg.ends_with("phải nằm trong khối `unsafe:`")
        {
            wrap_unsafe(src, d).into_iter().collect()
        } else if let Some(name) = msg
            .strip_prefix("hàm `")
            .and_then(|r| r.split_once("` dùng `unsafe:` mà không có `@safe`"))
            .map(|(n, _)| n)
        {
            let mut v: Vec<_> = add_safe(src, name).into_iter().collect();
            v.extend(wrap_unsafe(src, d));
            v
        } else if let Some(n) = msg
            .strip_prefix("tên `")
            .or_else(|| msg.strip_prefix("hàm `"))
            .and_then(|r| r.strip_suffix("` chưa xác định"))
        {
            import_std(src, n).into_iter().collect()
        } else {
            Vec::new()
        };
        for (title, edits) in fixes {
            out.push(CodeActionOrCommand::CodeAction(CodeAction {
                title,
                kind: Some(CodeActionKind::QUICKFIX),
                diagnostics: Some(vec![d.clone()]),
                edit: Some(WorkspaceEdit {
                    changes: Some(HashMap::from([(uri.clone(), edits)])),
                    ..WorkspaceEdit::default()
                }),
                ..CodeAction::default()
            }));
        }
    }
    out
}

fn edit(start: Position, end: Position, new_text: String) -> TextEdit {
    TextEdit {
        range: Range::new(start, end),
        new_text,
    }
}

/// `cần `W`, nhận `G``: both numeric and `.to_W()` exists -> append it to the expression.
fn convert(src: &str, d: &Diagnostic, rest: &str) -> Option<(String, Vec<TextEdit>)> {
    let (want, got) = rest.split_once("`, nhận `")?;
    let got = got.strip_suffix('`')?;
    let num = |s: &str| CASTS.contains(&format!("to_{s}").as_str());
    if !num(want) || !num(got) {
        return None;
    }
    let method = format!(".to_{want}()");
    let (lo, hi) = (
        position_to_offset(src, d.range.start),
        position_to_offset(src, d.range.end),
    );
    let text = src.get(lo..hi)?;
    let atomic = !text.contains(|c: char| " +-*/%<>=&|^!".contains(c)) || text.starts_with('(');
    let (head, tail) = if atomic {
        (String::new(), method.clone())
    } else {
        ("(".to_string(), format!("){method}"))
    };
    Some((
        format!("Chuyển kiểu: thêm `{method}`"),
        vec![
            edit(d.range.start, d.range.start, head),
            edit(d.range.end, d.range.end, tail),
        ],
    ))
}

/// Wrap the statement holding the diagnostic in `unsafe:`. Not `let`/`var`: the binding would leave
/// scope, and taking the rest of the block along would make more code unsafe than needed.
fn wrap_unsafe(src: &str, d: &Diagnostic) -> Option<(String, Vec<TextEdit>)> {
    let start = position_to_offset(src, Position::new(d.range.start.line, 0));
    let last = position_to_offset(src, Position::new(d.range.end.line, 0));
    let end = src[last..].find('\n').map_or(src.len(), |n| last + n);
    let raw = src[start..end].trim_end_matches('\r');
    let body = raw.trim_start();
    if body.is_empty()
        || body.ends_with(':')
        || ["let ", "var ", "@", "fn "]
            .iter()
            .any(|k| body.starts_with(k))
    {
        return None;
    }
    let indent = &raw[..raw.len() - body.len()];
    let body = body.replace('\n', "\n    ");
    let text = format!("{indent}unsafe:\n{indent}    {body}");
    let after = format!("{}{text}{}", &src[..start], &src[start + raw.len()..]);
    let several = d.range.start.line != d.range.end.line;
    if several && (raw.contains("\"\"\"") || parse_document(&after).is_none()) {
        return None;
    }
    Some((
        "Bọc trong khối `unsafe:`".to_string(),
        vec![edit(
            offset_to_position(src, start),
            offset_to_position(src, start + raw.len()),
            text,
        )],
    ))
}

/// `@safe` above `fn name` when this document defines it.
fn add_safe(src: &str, name: &str) -> Option<(String, Vec<TextEdit>)> {
    let head = format!("fn {name}(");
    let head_g = format!("fn {name}[");
    let mut off = 0;
    for line in src.split_inclusive('\n') {
        let body = line.trim_start();
        if body.starts_with(&head) || body.starts_with(&head_g) {
            let indent = &line[..line.len() - body.len()];
            let p = offset_to_position(src, off);
            return Some((
                format!("Thêm `@safe` trước `fn {name}`"),
                vec![edit(p, p, format!("{indent}@safe\n"))],
            ));
        }
        off += line.len();
    }
    None
}

/// Unknown name that is a std module: insert `import std.<name>` after the last import.
fn import_std(src: &str, name: &str) -> Option<(String, Vec<TextEdit>)> {
    if name == "prelude" || dg_front::std_source(name).is_none() {
        return None;
    }
    let line = format!("import std.{name}");
    if src.lines().any(|l| l.trim() == line) {
        return None;
    }
    let mut off = 0;
    let mut after = None;
    for l in src.split_inclusive('\n') {
        if l.starts_with("import ") {
            after = Some(off + l.len());
        }
        off += l.len();
    }
    let (at, text) = match after {
        Some(a) if src[..a].ends_with('\n') => (a, format!("{line}\n")),
        Some(a) => (a, format!("\n{line}\n")),
        None => (0, format!("{line}\n\n")),
    };
    let p = offset_to_position(src, at);
    Some((format!("Thêm `{line}`"), vec![edit(p, p, text)]))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn c_call_is_wrapped_in_unsafe_but_let_is_not() {
        let src = "fn main():\n    if true:\n        InitWindow(1, 2)\n    let b = Get()\n";
        let diag = |line, msg: &str| Diagnostic {
            range: Range::new(Position::new(line, 8), Position::new(line, 20)),
            message: msg.to_string(),
            ..Diagnostic::default()
        };
        let uri: Uri = "file:///x.dg".parse().unwrap();
        let msg = "gọi hàm C `InitWindow` phải nằm trong khối `unsafe:`\ncách sửa: bọc";
        let acts = code_actions(src, &uri, &[diag(2, msg)]);
        let CodeActionOrCommand::CodeAction(a) = &acts[0] else {
            panic!()
        };
        let e = &a.edit.as_ref().unwrap().changes.as_ref().unwrap()[&uri][0];
        assert_eq!(e.new_text, "        unsafe:\n            InitWindow(1, 2)");
        let msg = "gọi hàm C `Get` phải nằm trong khối `unsafe:`";
        assert!(code_actions(src, &uri, &[diag(3, msg)]).is_empty());

        let src = "fn main():\n    Draw(\n        1,\n    )\n    if Get(\n        1):\n        print(1)\n";
        let over = |from, to| Diagnostic {
            range: Range::new(Position::new(from, 4), Position::new(to, 5)),
            message: msg.to_string(),
            ..Diagnostic::default()
        };
        let acts = code_actions(src, &uri, &[over(1, 3)]);
        let CodeActionOrCommand::CodeAction(a) = &acts[0] else {
            panic!()
        };
        let e = &a.edit.as_ref().unwrap().changes.as_ref().unwrap()[&uri][0];
        assert_eq!(
            e.new_text,
            "    unsafe:\n        Draw(\n            1,\n        )"
        );
        assert!(code_actions(src, &uri, &[over(4, 5)]).is_empty());
    }
}
