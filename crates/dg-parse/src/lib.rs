//! Lexer (INDENT/DEDENT) + recursive-descent parser for Dungeon. Owner: parser agent.
#![forbid(unsafe_code)]
use dg_ast::{Diag, FileId, Module, NodeId, Severity};

mod lexer;
mod parser;

pub use lexer::KEYWORDS;

/// Parse one file. `next_id` is the first free NodeId; on return it is advanced past every
/// id used, so several files can be parsed into one id space.
/// Errors (sorted by position) are returned if any diagnostic is an error.
pub fn parse_file(file: FileId, src: &str, next_id: &mut NodeId) -> Result<Module, Vec<Diag>> {
    let (toks, mut diags) = lexer::lex(file, src, 0, src.len(), false);
    let mut p = parser::Parser::new(src, file, toks, *next_id);
    let items = p.module();
    *next_id = p.next_id;
    diags.append(&mut p.diags);
    diags.sort_by_key(|d| d.span.lo);
    if diags.iter().any(|d| d.severity == Severity::Error) {
        return Err(diags);
    }
    Ok(Module { file, items })
}
