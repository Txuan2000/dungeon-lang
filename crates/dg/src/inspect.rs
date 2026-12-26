use crate::{lsp, source};
use dg_ast::{Diag, Severity, SourceMap, Span};
use serde_json::{json, Value as Json};

pub const SCHEMA: u32 = 1;

pub fn diagnostics(diags: &[Diag], sm: &SourceMap) -> Json {
    let errors = diags.iter().any(|d| d.severity == Severity::Error);
    json!({
        "schema": SCHEMA,
        "ok": !errors,
        "diagnostics": diags.iter().map(|d| diagnostic(d, sm)).collect::<Vec<_>>(),
    })
}

fn diagnostic(d: &Diag, sm: &SourceMap) -> Json {
    let mut out = place(d.span, sm);
    out["severity"] = json!(match d.severity {
        Severity::Error => "error",
        Severity::Warning => "warning",
    });
    out["message"] = json!(d.msg);
    out["help"] = json!(d.help);
    let notes = d.notes.iter().map(|(span, text)| {
        let mut note = place(*span, sm);
        note["message"] = json!(text);
        note
    });
    out["notes"] = notes.collect();
    out
}

fn place(span: Span, sm: &SourceMap) -> Json {
    let file = sm.get(span.file);
    let (line, column) = sm.line_col(span.file, span.lo);
    json!({
        "file": file.name,
        "line": line,
        "column": column,
        "range": lsp::span_to_range(span, &file.src),
    })
}

pub fn symbols(args: &[String]) -> Result<(), String> {
    let files: Vec<&String> = args.iter().filter(|a| *a != "--json").collect();
    let [file] = files[..] else {
        return Err("cách dùng: dg symbols <file.dg> --json".into());
    };
    if !source::is_source(file) || args.len() != 2 {
        return Err("cách dùng: dg symbols <file.dg> --json".into());
    }
    let src = std::fs::read_to_string(file).map_err(|e| format!("không đọc được `{file}`: {e}"))?;
    let symbols = lsp::document_symbols(&src)
        .ok_or_else(|| format!("`{file}` có lỗi cú pháp: xem `dg check {file} --json`"))?;
    let out = json!({ "schema": SCHEMA, "file": file, "symbols": symbols });
    println!("{out:#}");
    Ok(())
}
