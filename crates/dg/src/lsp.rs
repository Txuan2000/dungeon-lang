// lsp_types::Uri has an internal cache that clippy flags, but its Hash/Eq never change.
#![allow(clippy::mutable_key_type)]
use dg_ast::{Diag, FileId, Item, ItemKind, Severity, SourceMap, Span, TypeExpr};
use lsp_server::{Connection, Message, Notification, Request, Response};
use lsp_types::{
    CompletionItem, CompletionItemKind, CompletionOptions, CompletionParams, CompletionResponse,
    Diagnostic, DiagnosticRelatedInformation, DiagnosticSeverity, DocumentSymbol,
    DocumentSymbolParams, DocumentSymbolResponse, GotoDefinitionParams, GotoDefinitionResponse,
    Hover, HoverContents, HoverParams, Location, MarkupContent, MarkupKind, Position, Range,
    ServerCapabilities, SymbolKind, TextDocumentSyncCapability, TextDocumentSyncKind, Uri,
};
use std::collections::HashMap;
use std::error::Error;
use std::ops::Range as ByteRange;
use std::panic::{catch_unwind, AssertUnwindSafe};

mod actions;
mod nav;

type ServerResult<T> = Result<T, Box<dyn Error>>;

pub fn run() -> ServerResult<()> {
    let (connection, io_threads) = Connection::stdio();
    let capabilities = serde_json::to_value(server_capabilities())?;
    let client = connection.initialize(capabilities)?;
    let edits = &client["capabilities"]["workspace"]["workspaceEdit"];
    let moves = edits["resourceOperations"].as_array();
    let mut session = Session {
        documents: HashMap::new(),
        cache: nav::Cache::default(),
        moves_files: edits["documentChanges"] == true
            && moves.is_some_and(|ops| ops.iter().any(|op| op == "rename")),
    };
    let mut shutdown_received = false;
    for message in &connection.receiver {
        match message {
            Message::Request(request) => {
                if connection.handle_shutdown(&request)? {
                    shutdown_received = true;
                } else if !shutdown_received {
                    handle_request(&connection, request, &session)?;
                }
            }
            Message::Notification(notification) => {
                if notification.method == "exit" {
                    break;
                }
                if !shutdown_received {
                    handle_notification(&connection, notification, &mut session)?;
                }
            }
            Message::Response(_) => {}
        }
    }
    drop(connection);
    io_threads.join()?;
    Ok(())
}

struct Session {
    documents: HashMap<Uri, String>,
    cache: nav::Cache,
    /// The client applies a `WorkspaceEdit` that also renames a file.
    moves_files: bool,
}

impl Session {
    fn ctx(&self, uri: &Uri) -> nav::Ctx<'_> {
        nav::Ctx::new(&self.documents, &self.cache, uri)
    }
}

fn server_capabilities() -> ServerCapabilities {
    ServerCapabilities {
        text_document_sync: Some(TextDocumentSyncCapability::Kind(TextDocumentSyncKind::FULL)),
        document_symbol_provider: Some(lsp_types::OneOf::Left(true)),
        definition_provider: Some(lsp_types::OneOf::Left(true)),
        completion_provider: Some(CompletionOptions {
            trigger_characters: Some(vec![".".to_string()]),
            ..CompletionOptions::default()
        }),
        hover_provider: Some(lsp_types::HoverProviderCapability::Simple(true)),
        references_provider: Some(lsp_types::OneOf::Left(true)),
        document_formatting_provider: Some(lsp_types::OneOf::Left(true)),
        inlay_hint_provider: Some(lsp_types::OneOf::Left(true)),
        code_action_provider: Some(lsp_types::CodeActionProviderCapability::Simple(true)),
        rename_provider: Some(lsp_types::OneOf::Right(lsp_types::RenameOptions {
            prepare_provider: Some(true),
            work_done_progress_options: Default::default(),
        })),
        ..ServerCapabilities::default()
    }
}

fn handle_request(
    connection: &Connection,
    request: Request,
    session: &Session,
) -> ServerResult<()> {
    let documents = &session.documents;
    let result = match request.method.as_str() {
        "textDocument/documentSymbol" => {
            let params = serde_json::from_value::<DocumentSymbolParams>(request.params.clone())?;
            let symbols = documents
                .get(&params.text_document.uri)
                .map(|src| document_symbols(src))
                .unwrap_or_default();
            serde_json::to_value(DocumentSymbolResponse::Nested(symbols))?
        }
        "textDocument/definition" => {
            let params = serde_json::from_value::<GotoDefinitionParams>(request.params.clone())?;
            let pos = &params.text_document_position_params;
            let found = documents.get(&pos.text_document.uri).and_then(|src| {
                let ctx = session.ctx(&pos.text_document.uri);
                catch_unwind(AssertUnwindSafe(|| {
                    nav::definition(&ctx, &pos.text_document.uri, src, pos.position)
                }))
                .ok()
                .flatten()
                .or_else(|| definition(src, &pos.text_document.uri, pos.position))
            });
            serde_json::to_value(found)?
        }
        "textDocument/references" => {
            let params =
                serde_json::from_value::<lsp_types::ReferenceParams>(request.params.clone())?;
            let pos = &params.text_document_position;
            let found = documents.get(&pos.text_document.uri).map(|src| {
                let ctx = session.ctx(&pos.text_document.uri);
                catch_unwind(AssertUnwindSafe(|| {
                    nav::references(
                        &ctx,
                        &pos.text_document.uri,
                        src,
                        pos.position,
                        params.context.include_declaration,
                    )
                }))
                .unwrap_or_default()
            });
            serde_json::to_value(found)?
        }
        "textDocument/prepareRename" => {
            let params = serde_json::from_value::<lsp_types::TextDocumentPositionParams>(
                request.params.clone(),
            )?;
            let Some(src) = documents.get(&params.text_document.uri) else {
                return send_error(connection, request.id, "tài liệu chưa mở".to_string());
            };
            let ctx = session.ctx(&params.text_document.uri);
            match catch_unwind(AssertUnwindSafe(|| {
                nav::prepare_rename(&ctx, &params.text_document.uri, src, params.position)
            })) {
                Ok(Ok((range, placeholder))) => {
                    serde_json::to_value(lsp_types::PrepareRenameResponse::RangeWithPlaceholder {
                        range,
                        placeholder,
                    })?
                }
                Ok(Err(message)) => return send_error(connection, request.id, message),
                Err(_) => {
                    return send_error(connection, request.id, "lỗi nội bộ của dg".to_string())
                }
            }
        }
        "textDocument/rename" => {
            let params = serde_json::from_value::<lsp_types::RenameParams>(request.params.clone())?;
            let pos = &params.text_document_position;
            let Some(src) = documents.get(&pos.text_document.uri) else {
                return send_error(connection, request.id, "tài liệu chưa mở".to_string());
            };
            let ctx = session.ctx(&pos.text_document.uri);
            match catch_unwind(AssertUnwindSafe(|| {
                nav::rename(
                    &ctx,
                    &pos.text_document.uri,
                    src,
                    pos.position,
                    &params.new_name,
                    session.moves_files,
                )
            })) {
                Ok(Ok(edit)) => serde_json::to_value(edit)?,
                Ok(Err(message)) => return send_error(connection, request.id, message),
                Err(_) => {
                    return send_error(connection, request.id, "lỗi nội bộ của dg".to_string())
                }
            }
        }
        "textDocument/hover" => {
            let params = serde_json::from_value::<HoverParams>(request.params.clone())?;
            let found = documents
                .get(&params.text_document_position_params.text_document.uri)
                .and_then(|src| {
                    let uri = &params.text_document_position_params.text_document.uri;
                    let position = params.text_document_position_params.position;
                    hover(&session.ctx(uri), src, uri, position)
                });
            serde_json::to_value(found)?
        }
        "textDocument/formatting" => {
            let params = serde_json::from_value::<lsp_types::DocumentFormattingParams>(
                request.params.clone(),
            )?;
            // A file that does not parse (or that the formatter refuses) gets no edits.
            let edits = documents
                .get(&params.text_document.uri)
                .and_then(|src| {
                    let new = dg_fmt::format(src).ok()?;
                    (new != *src).then(|| {
                        vec![lsp_types::TextEdit {
                            range: Range::new(
                                Position::new(0, 0),
                                offset_to_position(src, src.len()),
                            ),
                            new_text: new,
                        }]
                    })
                })
                .unwrap_or_default();
            serde_json::to_value(edits)?
        }
        "textDocument/inlayHint" => {
            let params =
                serde_json::from_value::<lsp_types::InlayHintParams>(request.params.clone())?;
            let uri = &params.text_document.uri;
            let hints = documents
                .get(uri)
                .map(|src| inlay_hints(&session.ctx(uri), src, uri, params.range))
                .unwrap_or_default();
            serde_json::to_value(hints)?
        }
        "textDocument/codeAction" => {
            let params =
                serde_json::from_value::<lsp_types::CodeActionParams>(request.params.clone())?;
            let actions = documents
                .get(&params.text_document.uri)
                .map(|src| {
                    actions::code_actions(
                        src,
                        &params.text_document.uri,
                        &params.context.diagnostics,
                    )
                })
                .unwrap_or_default();
            serde_json::to_value(actions)?
        }
        "textDocument/completion" => {
            let params = serde_json::from_value::<CompletionParams>(request.params.clone())?;
            let items = documents
                .get(&params.text_document_position.text_document.uri)
                .map(|src| {
                    let uri = &params.text_document_position.text_document.uri;
                    let position = params.text_document_position.position;
                    completions(&session.ctx(uri), src, uri, position)
                })
                .unwrap_or_default();
            serde_json::to_value(CompletionResponse::Array(items))?
        }
        _ => {
            let response = Response::new_err(
                request.id,
                lsp_server::ErrorCode::MethodNotFound as i32,
                format!("method not found: {}", request.method),
            );
            connection.sender.send(Message::Response(response))?;
            return Ok(());
        }
    };
    connection
        .sender
        .send(Message::Response(Response::new_ok(request.id, result)))?;
    Ok(())
}

fn handle_notification(
    connection: &Connection,
    notification: Notification,
    session: &mut Session,
) -> ServerResult<()> {
    match notification.method.as_str() {
        "textDocument/didOpen" => {
            let params: lsp_types::DidOpenTextDocumentParams =
                serde_json::from_value(notification.params)?;
            let uri = params.text_document.uri;
            session
                .documents
                .insert(uri.clone(), params.text_document.text);
            publish_document_diagnostics(connection, &uri, session)?;
        }
        "textDocument/didChange" => {
            let params: lsp_types::DidChangeTextDocumentParams =
                serde_json::from_value(notification.params)?;
            let uri = params.text_document.uri;
            if let Some(change) = params.content_changes.into_iter().last() {
                session.documents.insert(uri.clone(), change.text);
            }
            publish_document_diagnostics(connection, &uri, session)?;
        }
        "textDocument/didSave" => {
            let params: lsp_types::DidSaveTextDocumentParams =
                serde_json::from_value(notification.params)?;
            let saved = params.text_document.uri;
            publish_document_diagnostics(connection, &saved, session)?;
            for other in session.documents.keys().filter(|uri| **uri != saved) {
                publish_document_diagnostics(connection, other, session)?;
            }
        }
        "textDocument/didClose" => {
            let params: lsp_types::DidCloseTextDocumentParams =
                serde_json::from_value(notification.params)?;
            session.documents.remove(&params.text_document.uri);
            publish_diagnostics(connection, params.text_document.uri, Vec::new())?;
        }
        _ => {}
    }
    Ok(())
}

fn publish_document_diagnostics(
    connection: &Connection,
    uri: &Uri,
    session: &Session,
) -> ServerResult<()> {
    if let Some(src) = session.documents.get(uri) {
        let diags = diagnostics(&session.ctx(uri), uri, src);
        publish_diagnostics(connection, uri.clone(), diags)?;
    }
    Ok(())
}

fn publish_diagnostics(
    connection: &Connection,
    uri: Uri,
    diagnostics: Vec<Diagnostic>,
) -> ServerResult<()> {
    let params = lsp_types::PublishDiagnosticsParams {
        uri,
        diagnostics,
        version: None,
    };
    connection
        .sender
        .send(Message::Notification(Notification::new(
            "textDocument/publishDiagnostics".to_string(),
            params,
        )))?;
    Ok(())
}

/// `import c` in the editor: only what is already installed/cached (no download, no C build).
fn c_header(uri: &Uri, header: &str) -> Result<String, String> {
    let path = uri_path(uri).ok_or("`import c` chỉ hỗ trợ file trên đĩa")?;
    let target = crate::host_target()?;
    let env = crate::cdeps::offline_env(&path, target)?;
    crate::cdeps::binding(&env, target, header, false).map(|b| b.dg_src)
}

/// `file:///d%3A/x/a.dg` → `d:/x/a.dg` (absolute local path).
fn uri_path(uri: &Uri) -> Option<std::path::PathBuf> {
    let rest = uri.as_str().strip_prefix("file://")?;
    let (mut bytes, mut it) = (vec![], rest.bytes());
    while let Some(b) = it.next() {
        if b == b'%' {
            let hex = [it.next()?, it.next()?];
            bytes.push(u8::from_str_radix(std::str::from_utf8(&hex).ok()?, 16).ok()?);
        } else {
            bytes.push(b);
        }
    }
    let s = String::from_utf8(bytes).ok()?;
    // Windows: `/d:/x` → `d:/x`
    let s = match s.as_bytes() {
        [b'/', _, b':', ..] if cfg!(windows) => &s[1..],
        _ => &s[..],
    };
    let p = std::path::PathBuf::from(s);
    p.is_absolute().then_some(p)
}

fn host_target_info() -> dg_front::TargetInfo {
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
    dg_front::TargetInfo {
        os: os.to_string(),
        arch: arch.to_string(),
    }
}

/// Does the document declare a top-level `fn main` (also under `when`)? An unparsable one
/// counts as yes: the parse errors are what matters then.
fn has_main(src: &str) -> bool {
    fn any(items: &[Item]) -> bool {
        items.iter().any(|item| match &item.kind {
            dg_ast::ItemKind::Fn(f) => f.name == "main",
            dg_ast::ItemKind::When { items, .. } => any(items),
            _ => false,
        })
    }
    parse_document(src).is_none_or(|module| any(&module.items))
}

fn diagnostics(ctx: &nav::Ctx, uri: &Uri, src: &str) -> Vec<Diagnostic> {
    let mut source_map = SourceMap::default();
    let file: FileId = source_map.add(uri.as_str().to_string(), src.to_string());
    let outcome = catch_unwind(AssertUnwindSafe(|| {
        let headers = |h: &str| ctx.header(uri, h);
        let modules = |n: &str| ctx.load(n);
        let loaders = dg_front::Loaders {
            c_headers: Some(&headers),
            modules: Some(&modules),
        };
        dg_front::compile_with(
            &mut source_map,
            file,
            &host_target_info(),
            loaders,
            if has_main(src) {
                dg_front::Mode::Normal
            } else {
                dg_front::Mode::Library
            },
        )
    }));
    let diags: Vec<Diag> = match outcome {
        Ok(Ok(output)) => output.warnings,
        Ok(Err(diags)) => diags,
        Err(_) => {
            return vec![Diagnostic {
                range: Range::new(Position::new(0, 0), Position::new(0, 0)),
                severity: Some(DiagnosticSeverity::ERROR),
                code: None,
                code_description: None,
                source: Some("dg".to_string()),
                message: "lỗi nội bộ của dg khi kiểm tra file này".to_string(),
                related_information: None,
                tags: None,
                data: None,
            }]
        }
    };

    diags
        .iter()
        .filter(|diag| diag.span.file == file)
        .map(|diag| diagnostic_to_lsp(uri, src, diag))
        .collect()
}

fn diagnostic_to_lsp(uri: &Uri, src: &str, diag: &Diag) -> Diagnostic {
    let (start, end) = if diag.span.lo as usize > src.len() {
        (Position::new(0, 0), Position::new(0, 0))
    } else {
        (
            offset_to_position(src, diag.span.lo as usize),
            offset_to_position(src, diag.span.hi.max(diag.span.lo) as usize),
        )
    };
    let related_information: Vec<_> = diag
        .notes
        .iter()
        .filter(|(span, _)| span.file == diag.span.file)
        .map(|(span, message)| {
            let range = if span.lo as usize > src.len() {
                Range::new(Position::new(0, 0), Position::new(0, 0))
            } else {
                span_to_range(*span, src)
            };
            DiagnosticRelatedInformation {
                location: Location {
                    uri: uri.clone(),
                    range,
                },
                message: message.clone(),
            }
        })
        .collect();
    let mut message = diag.msg.clone();
    if let Some(help) = &diag.help {
        message.push_str("\ncách sửa: ");
        message.push_str(help);
    }
    Diagnostic {
        range: Range::new(start, end),
        severity: Some(match diag.severity {
            Severity::Error => DiagnosticSeverity::ERROR,
            Severity::Warning => DiagnosticSeverity::WARNING,
        }),
        code: None,
        code_description: None,
        source: Some("dg".to_string()),
        message,
        related_information: if related_information.is_empty() {
            None
        } else {
            Some(related_information)
        },
        tags: None,
        data: None,
    }
}

fn offset_to_position(src: &str, byte_offset: usize) -> Position {
    let limit = byte_offset.min(src.len());
    let mut line = 0u32;
    let mut character = 0u32;
    for (offset, ch) in src.char_indices() {
        if offset >= limit {
            break;
        }
        if ch == '\n' {
            line += 1;
            character = 0;
        } else {
            character += ch.len_utf16() as u32;
        }
    }
    Position::new(line, character)
}

fn position_to_offset(src: &str, position: Position) -> usize {
    let mut line_start = 0usize;
    for _ in 0..position.line {
        match src[line_start..].find('\n') {
            Some(newline) => line_start += newline + 1,
            None => return src.len(),
        }
    }
    let line_end = src[line_start..]
        .find('\n')
        .map(|newline| line_start + newline)
        .unwrap_or(src.len());
    let visible_end = if line_end > line_start && src.as_bytes()[line_end - 1] == b'\r' {
        line_end - 1
    } else {
        line_end
    };
    let mut units = 0u32;
    for (offset, ch) in src[line_start..visible_end].char_indices() {
        if units >= position.character {
            return line_start + offset;
        }
        let next = units + ch.len_utf16() as u32;
        if next > position.character {
            return line_start + offset;
        }
        units = next;
    }
    visible_end
}

/// Analyses `src` as the main file, which is file 0 of the spans.
fn analyze(ctx: &nav::Ctx, uri: &Uri, src: &str) -> Option<dg_front::Analysis> {
    let mut source_map = SourceMap::default();
    let file = source_map.add(uri.as_str().to_string(), src.to_string());
    catch_unwind(AssertUnwindSafe(|| {
        let headers = |h: &str| ctx.header(uri, h);
        let modules = |n: &str| ctx.load(n);
        let loaders = dg_front::Loaders {
            c_headers: Some(&headers),
            modules: Some(&modules),
        };
        dg_front::analyze_with(&mut source_map, file, &host_target_info(), loaders)
    }))
    .ok()
}

const MAX_HINT: usize = 60;

/// The inferred type after every name bound without one: `let x`, `for x in`, a pattern, a lambda parameter.
fn inlay_hints(ctx: &nav::Ctx, src: &str, uri: &Uri, range: Range) -> Vec<lsp_types::InlayHint> {
    let Some(analysis) = analyze(ctx, uri, src) else {
        return vec![];
    };
    let (from, to) = (
        position_to_offset(src, range.start),
        position_to_offset(src, range.end),
    );
    let types: HashMap<u32, &str> = analysis
        .hovers
        .iter()
        .filter_map(|h| Some((h.span.lo, h.text.split_once(": ")?.1)))
        .collect();
    let mut hints: Vec<lsp_types::InlayHint> = vec![];
    for r in analysis.refs.iter().filter(|r| r.span == r.def) {
        let (lo, hi) = (r.span.lo as usize, r.span.lo as usize + r.name.len());
        let named = src.get(lo..hi) == Some(r.name.as_str());
        if r.span.file != 0 || !named || lo < from || hi > to || r.name == "self" {
            continue;
        }
        let Some(ty) = types.get(&r.span.lo) else {
            continue;
        };
        let unknown = ty.split(|c: char| !is_word_char(c)).any(|part| part == "_");
        if r.name.starts_with('_') || unknown || src[hi..].trim_start().starts_with(':') {
            continue;
        }
        let position = offset_to_position(src, hi);
        if hints.iter().any(|h| h.position == position) {
            continue;
        }
        let mut label = format!(": {ty}");
        if label.chars().count() > MAX_HINT {
            label = label.chars().take(MAX_HINT - 1).chain(['…']).collect();
        }
        hints.push(lsp_types::InlayHint {
            position,
            label: lsp_types::InlayHintLabel::String(label),
            kind: Some(lsp_types::InlayHintKind::TYPE),
            text_edits: None,
            tooltip: None,
            padding_left: None,
            padding_right: None,
            data: None,
        });
    }
    hints
}

fn hover(ctx: &nav::Ctx, src: &str, uri: &Uri, position: Position) -> Option<Hover> {
    let offset = position_to_offset(src, position);
    let analysis = analyze(ctx, uri, src)?;
    let info = analysis
        .hovers
        .iter()
        .filter(|hover| {
            hover.span.file == 0
                && hover.span.lo as usize <= offset
                && offset < hover.span.hi as usize
        })
        .min_by_key(|hover| hover.span.hi.saturating_sub(hover.span.lo))?;
    Some(Hover {
        contents: HoverContents::Markup(MarkupContent {
            kind: MarkupKind::Markdown,
            value: format!("```dg\n{}\n```", info.text),
        }),
        range: Some(span_to_range(info.span, src)),
    })
}

fn parse_document(src: &str) -> Option<dg_ast::Module> {
    let mut next_id = 0;
    dg_parse::parse_file(0, src, &mut next_id).ok()
}

fn document_symbols(src: &str) -> Vec<DocumentSymbol> {
    let Some(module) = parse_document(src) else {
        return Vec::new();
    };
    module
        .items
        .iter()
        .flat_map(|item| item_symbols(item, src))
        .collect()
}

fn item_symbols(item: &Item, src: &str) -> Vec<DocumentSymbol> {
    match &item.kind {
        ItemKind::When { items, .. } => items
            .iter()
            .flat_map(|item| item_symbols(item, src))
            .collect(),
        ItemKind::Const { name, .. } => vec![symbol(
            name.clone(),
            SymbolKind::CONSTANT,
            item.span,
            src,
            Vec::new(),
        )],
        ItemKind::Fn(function) => vec![symbol(
            function.name.clone(),
            SymbolKind::FUNCTION,
            item.span,
            src,
            Vec::new(),
        )],
        ItemKind::Struct(structure) => vec![symbol(
            structure.name.clone(),
            SymbolKind::STRUCT,
            item.span,
            src,
            structure
                .fields
                .iter()
                .map(|field| {
                    symbol(
                        field.name.clone(),
                        SymbolKind::FIELD,
                        field.span,
                        src,
                        Vec::new(),
                    )
                })
                .collect(),
        )],
        ItemKind::Enum(enumeration) => vec![symbol(
            enumeration.name.clone(),
            SymbolKind::ENUM,
            item.span,
            src,
            enumeration
                .variants
                .iter()
                .map(|variant| {
                    symbol(
                        variant.name.clone(),
                        SymbolKind::ENUM_MEMBER,
                        variant.span,
                        src,
                        Vec::new(),
                    )
                })
                .collect(),
        )],
        ItemKind::Trait(trait_decl) => vec![symbol(
            trait_decl.name.clone(),
            SymbolKind::INTERFACE,
            item.span,
            src,
            Vec::new(),
        )],
        ItemKind::Impl(implementation) => vec![symbol(
            impl_symbol_name(implementation),
            SymbolKind::OBJECT,
            item.span,
            src,
            implementation
                .methods
                .iter()
                .filter_map(|method| match &method.kind {
                    ItemKind::Fn(function) => Some(symbol(
                        function.name.clone(),
                        SymbolKind::METHOD,
                        method.span,
                        src,
                        Vec::new(),
                    )),
                    _ => None,
                })
                .collect(),
        )],
        ItemKind::Import(_) => Vec::new(),
    }
}

fn impl_symbol_name(implementation: &dg_ast::ImplDecl) -> String {
    let ty = type_name(&implementation.ty);
    match &implementation.trait_ {
        Some(trait_type) => format!("impl {} for {ty}", type_name(trait_type)),
        None => format!("impl {ty}"),
    }
}

fn type_name(ty: &TypeExpr) -> String {
    match ty {
        TypeExpr::Named { path, .. } => path.join("."),
        TypeExpr::Tuple { .. } => "()".to_string(),
        TypeExpr::Fn { c: true, .. } => "cfn".to_string(),
        TypeExpr::Fn { .. } => "fn".to_string(),
        TypeExpr::Len { value, .. } => value.to_string(),
    }
}

#[allow(deprecated)] // lsp-types still requires the `deprecated` field in the struct literal
fn symbol(
    name: String,
    kind: SymbolKind,
    span: Span,
    src: &str,
    children: Vec<DocumentSymbol>,
) -> DocumentSymbol {
    let range = span_to_range(span, src);
    DocumentSymbol {
        name,
        detail: None,
        kind,
        tags: None,
        deprecated: None,
        range,
        selection_range: range,
        children: if children.is_empty() {
            None
        } else {
            Some(children)
        },
    }
}

fn span_to_range(span: Span, src: &str) -> Range {
    Range::new(
        offset_to_position(src, span.lo as usize),
        offset_to_position(src, span.hi.max(span.lo) as usize),
    )
}

fn definition(src: &str, uri: &Uri, position: Position) -> Option<GotoDefinitionResponse> {
    let offset = position_to_offset(src, position);
    let (name, _) = word_under_cursor(src, offset)?;
    let module = parse_document(src)?;
    // shortcut: cross-file declarations and local variables are outside this same-document lookup.
    let mut declarations = Vec::new();
    collect_definitions(&module.items, &mut declarations);
    declarations
        .into_iter()
        .find(|(candidate, _)| candidate == &name)
        .map(|(_, span)| {
            GotoDefinitionResponse::Scalar(Location {
                uri: uri.clone(),
                range: span_to_range(span, src),
            })
        })
}

fn collect_definitions(items: &[Item], out: &mut Vec<(String, Span)>) {
    for item in items {
        match &item.kind {
            ItemKind::When { items, .. } => collect_definitions(items, out),
            ItemKind::Const { name, .. } => out.push((name.clone(), item.span)),
            ItemKind::Fn(function) => out.push((function.name.clone(), item.span)),
            ItemKind::Struct(structure) => out.push((structure.name.clone(), item.span)),
            ItemKind::Enum(enumeration) => {
                out.push((enumeration.name.clone(), item.span));
                out.extend(
                    enumeration
                        .variants
                        .iter()
                        .map(|variant| (variant.name.clone(), variant.span)),
                );
            }
            ItemKind::Trait(trait_decl) => out.push((trait_decl.name.clone(), item.span)),
            ItemKind::Impl(implementation) => {
                for method in &implementation.methods {
                    if let ItemKind::Fn(function) = &method.kind {
                        out.push((function.name.clone(), method.span));
                    }
                }
            }
            ItemKind::Import(_) => {}
        }
    }
}

fn word_under_cursor(src: &str, byte_offset: usize) -> Option<(String, ByteRange<usize>)> {
    let offset = byte_offset.min(src.len());
    let chars: Vec<(usize, char)> = src.char_indices().collect();
    let at_or_after = chars.iter().position(|(start, _)| *start >= offset);
    let seed = match at_or_after {
        Some(index) if chars[index].0 == offset && is_word_char(chars[index].1) => index,
        _ => {
            let before = chars
                .iter()
                .enumerate()
                .take_while(|(_, (start, _))| *start < offset)
                .last();
            match before {
                Some((index, (_, ch))) if is_word_char(*ch) => index,
                _ => return None,
            }
        }
    };
    let mut first = seed;
    while first > 0 && is_word_char(chars[first - 1].1) {
        first -= 1;
    }
    let mut last = seed;
    while last + 1 < chars.len() && is_word_char(chars[last + 1].1) {
        last += 1;
    }
    let start = chars[first].0;
    let end = if last + 1 < chars.len() {
        chars[last + 1].0
    } else {
        src.len()
    };
    Some((src[start..end].to_string(), start..end))
}

fn is_word_char(ch: char) -> bool {
    ch == '_' || ch.is_alphanumeric()
}

/// `recv.` / `recv.pa`: fields and methods of the receiver's type, or the members of a module /
/// enum. The checker needs a complete expression, so a placeholder name is inserted after the
/// dot; it reports the candidates at the `recv.name` expression. `None`: not after a dot, or the
/// document does not analyse (the caller falls back to the generic list).
fn member_completions(
    ctx: &nav::Ctx,
    src: &str,
    uri: &Uri,
    offset: usize,
) -> Option<Vec<CompletionItem>> {
    let before = &src[..offset];
    let start = before
        .char_indices()
        .rev()
        .take_while(|(_, ch)| is_word_char(*ch))
        .last()
        .map_or(offset, |(i, _)| i);
    if !src[..start].ends_with('.') {
        return None;
    }
    let end = offset
        + src[offset..]
            .find(|ch| !is_word_char(ch))
            .unwrap_or(src.len() - offset);
    let mut patched = src.to_string();
    let at = if start == end {
        patched.insert_str(offset, "__dg__");
        offset + "__dg__".len()
    } else {
        end
    };
    let analysis = analyze(ctx, uri, &patched)?;
    let set = analysis
        .members
        .iter()
        .find(|m| m.span.file == 0 && m.span.hi as usize == at)?;
    Some(
        set.items
            .iter()
            .map(|m| {
                let kind = match m.kind {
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
                completion(&m.label, kind, Some(&m.detail))
            })
            .collect(),
    )
}

fn send_error(
    connection: &Connection,
    id: lsp_server::RequestId,
    message: String,
) -> ServerResult<()> {
    let response = Response::new_err(id, lsp_server::ErrorCode::RequestFailed as i32, message);
    connection.sender.send(Message::Response(response))?;
    Ok(())
}

fn completions(ctx: &nav::Ctx, src: &str, uri: &Uri, position: Position) -> Vec<CompletionItem> {
    let offset = position_to_offset(src, position);
    if let Some(items) = member_completions(ctx, src, uri, offset) {
        return items;
    }
    if offset > 0 && src[..offset].ends_with('.') {
        return method_completions();
    }

    let mut items = Vec::new();
    for keyword in [
        "fn", "let", "var", "return", "struct", "enum", "trait", "impl", "for", "in", "while",
        "break", "continue", "if", "elif", "else", "match", "when", "import", "as", "unsafe",
        "inout", "owned", "ref", "async", "await", "and", "or", "not", "true", "false",
    ] {
        items.push(completion(keyword, CompletionItemKind::KEYWORD, None));
    }
    for function in ["print", "panic", "range"] {
        items.push(completion(
            function,
            CompletionItemKind::FUNCTION,
            Some("builtin function"),
        ));
    }
    for ty in [
        "int", "i8", "i16", "i32", "i64", "u8", "u16", "u32", "u64", "float", "f32", "bool",
        "char", "str", "list", "Option", "Result",
    ] {
        items.push(completion(
            ty,
            CompletionItemKind::CLASS,
            Some("builtin type"),
        ));
    }
    for variant in ["Some", "None", "Ok", "Err"] {
        items.push(completion(
            variant,
            CompletionItemKind::ENUM_MEMBER,
            Some("builtin variant"),
        ));
    }
    if let Some(module) = parse_document(src) {
        collect_completion_items(&module.items, &mut items);
    }
    items
}

fn collect_completion_items(items: &[Item], out: &mut Vec<CompletionItem>) {
    for item in items {
        match &item.kind {
            ItemKind::When { items, .. } => collect_completion_items(items, out),
            ItemKind::Const { name, .. } => out.push(completion(
                name,
                CompletionItemKind::CONSTANT,
                Some("const"),
            )),
            ItemKind::Fn(function) => out.push(completion(
                &function.name,
                CompletionItemKind::FUNCTION,
                Some("function"),
            )),
            ItemKind::Struct(structure) => out.push(completion(
                &structure.name,
                CompletionItemKind::STRUCT,
                Some("struct"),
            )),
            ItemKind::Enum(enumeration) => {
                out.push(completion(
                    &enumeration.name,
                    CompletionItemKind::ENUM,
                    Some("enum"),
                ));
                for variant in &enumeration.variants {
                    out.push(completion(
                        &variant.name,
                        CompletionItemKind::ENUM_MEMBER,
                        Some("enum variant"),
                    ));
                }
            }
            ItemKind::Trait(trait_decl) => out.push(completion(
                &trait_decl.name,
                CompletionItemKind::INTERFACE,
                Some("trait"),
            )),
            ItemKind::Impl(_) | ItemKind::Import(_) => {}
        }
    }
}

fn completion(label: &str, kind: CompletionItemKind, detail: Option<&str>) -> CompletionItem {
    CompletionItem {
        label: label.to_string(),
        kind: Some(kind),
        detail: detail.map(str::to_string),
        ..CompletionItem::default()
    }
}

fn method_completions() -> Vec<CompletionItem> {
    let mut methods = Vec::new();
    for method in [
        "len",
        "at",
        "slice",
        "lines",
        "split",
        "trim",
        "parse_int",
        "contains",
        "starts_with",
        "ends_with",
        "chars",
    ] {
        methods.push(("str", method));
    }
    for method in [
        "len", "is_empty", "at", "push", "pop", "remove", "insert", "clear",
    ] {
        methods.push(("list", method));
    }
    for method in [
        "to_int",
        "to_i8",
        "to_i16",
        "to_i32",
        "to_i64",
        "to_u8",
        "to_u16",
        "to_u32",
        "to_u64",
        "to_float",
        "to_f32",
        "to_char",
        "wrapping_add",
        "wrapping_sub",
        "wrapping_mul",
        "abs",
        "sqrt",
    ] {
        methods.push(("number", method));
    }
    for method in ["is_digit", "is_alpha", "is_space", "to_int"] {
        methods.push(("char", method));
    }
    methods
        .into_iter()
        .map(|(receiver, method)| CompletionItem {
            label: method.to_string(),
            kind: Some(CompletionItemKind::METHOD),
            detail: Some(receiver.to_string()),
            ..CompletionItem::default()
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn offsets_count_utf16_code_units() {
        assert_eq!(offset_to_position("abc\ndef", 6), Position::new(1, 2));
        let vietnamese = "Hiệp sĩ";
        assert_eq!(
            offset_to_position(vietnamese, vietnamese.find("sĩ").unwrap()),
            Position::new(0, 5)
        );
        let emoji = "a😀b";
        assert_eq!(
            offset_to_position(emoji, emoji.find('b').unwrap()),
            Position::new(0, 3)
        );
    }

    #[test]
    fn positions_convert_back_to_utf8_offsets() {
        let vietnamese = "Hiệp sĩ";
        let offset = vietnamese.find("sĩ").unwrap();
        assert_eq!(
            position_to_offset(vietnamese, offset_to_position(vietnamese, offset)),
            offset
        );

        let emoji = "a😀b";
        let offset = emoji.find('b').unwrap();
        assert_eq!(
            position_to_offset(emoji, offset_to_position(emoji, offset)),
            offset
        );
        assert_eq!(position_to_offset(emoji, Position::new(0, 2)), 1);
    }

    #[test]
    fn finds_unicode_word_at_or_around_cursor() {
        let src = "gọi Hiệp_sĩ!";
        let start = src.find("Hiệp_sĩ").unwrap();
        assert_eq!(
            word_under_cursor(src, start + "Hiệp".len()),
            Some(("Hiệp_sĩ".to_string(), start..start + "Hiệp_sĩ".len()))
        );
        assert_eq!(
            word_under_cursor(src, start + "Hiệp_sĩ".len()),
            Some(("Hiệp_sĩ".to_string(), start..start + "Hiệp_sĩ".len()))
        );
        assert_eq!(word_under_cursor(src, src.len()), None);
    }

    #[test]
    fn module_without_main_is_a_library() {
        let uri: Uri = "untitled:util.dg".parse().unwrap();
        let (documents, cache) = (HashMap::new(), nav::Cache::default());
        let ctx = nav::Ctx::new(&documents, &cache, &uri);
        let module = "fn helper(a: int) -> int:
    return a + 1
";
        assert!(!has_main(module));
        assert!(diagnostics(&ctx, &uri, module).is_empty());
        // a real error in the module still shows
        let bad = "fn helper(a: int) -> int:
    return a + \"x\"
";
        assert_eq!(diagnostics(&ctx, &uri, bad).len(), 1);
        let with_main = "fn main():
    print(1)
";
        assert!(has_main(with_main));
        assert!(diagnostics(&ctx, &uri, with_main).is_empty());
        assert!(has_main(
            "when os == \"linux\":
    fn main():
        print(1)
"
        ));
    }

    #[test]
    fn uri_to_path() {
        let uri: Uri = if cfg!(windows) {
            "file:///d%3A/ws/my%20game/main.dg"
        } else {
            "file:///ws/my%20game/main.dg"
        }
        .parse()
        .unwrap();
        let want = if cfg!(windows) {
            "d:/ws/my game/main.dg"
        } else {
            "/ws/my game/main.dg"
        };
        assert_eq!(uri_path(&uri), Some(std::path::PathBuf::from(want)));
        assert_eq!(uri_path(&"untitled:x".parse().unwrap()), None);
    }
}
