//! Lexer: tokens + Python-style NEWLINE/INDENT/DEDENT.
//!
//! Inside `(`/`[`/dict `{` newlines are ignored, except after the `:` of a lambda header
//! `fn(...)` [`-> T`] `:` that ends a line: that opens a lambda block
//! (`thread.scope(fn(s):` + indented body). The lexer then pushes a `Block` frame and tracks
//! indentation again until the body dedents back to the opening line (or a closing bracket
//! appears), after which bracket mode resumes.
//!
//! `{` opens a dict bracket only in expression position; after `)`, a name, a literal, `]`,
//! `>`, `?`, `else`, `unsafe` it is a Rust-style block brace that the parser reports.
use dg_ast::{Diag, FileId, Span};

#[derive(Clone, Debug, PartialEq)]
pub enum Tok {
    Ident(String),
    Kw(&'static str),
    Sym(&'static str),
    Int(u128),
    Float(f64),
    Str(String),
    Char(char),
    FStr(Vec<FRaw>),
    Newline,
    Indent,
    Dedent,
    Eof,
}

/// f-string piece; `Expr` holds absolute byte offsets of the expression text and of the
/// format spec after `:` (if any).
#[derive(Clone, Debug, PartialEq)]
pub enum FRaw {
    Lit(String),
    Expr(usize, usize, Option<(usize, usize)>),
    /// `{expr:spec}` whose spec holds nested `{expr}` (width/precision): expression, spec, and the
    /// byte ranges of the nested expressions inside the spec.
    ExprDyn(usize, usize, (usize, usize), Vec<(usize, usize)>),
}

#[derive(Clone, Debug)]
pub struct Token {
    pub tok: Tok,
    pub lo: usize,
    pub hi: usize,
}

pub const KEYWORDS: &[&str] = &[
    "fn", "let", "var", "return", "struct", "enum", "trait", "impl", "for", "in", "while", "break",
    "continue", "pass", "if", "elif", "else", "match", "when", "import", "as", "unsafe", "inout",
    "owned", "ref", "async", "await", "and", "or", "not", "true", "false",
];

// Longest first. `{ } ; !` are not Dungeon syntax; they are lexed so the parser can explain.
const SYMS: &[&str] = &[
    "==", "!=", "<=", ">=", "+=", "-=", "*=", "/=", "%=", "->", "=>", "<<", ">>", "+", "-", "*",
    "/", "%", "<", ">", "=", ":", ",", ".", "?", "@", "^", "&", "|", "(", ")", "[", "]", "{", "}",
    ";", "!",
];

enum Frame {
    /// The opening char: `(`, `[` or `{`.
    Bracket(char),
    /// Lambda block opened inside brackets; value = `indents.len()` when opened.
    Block(usize),
}

struct Lexer<'a> {
    src: &'a str,
    file: FileId,
    pos: usize,
    end: usize,
    toks: Vec<Token>,
    diags: Vec<Diag>,
    indents: Vec<usize>,
    frames: Vec<Frame>,
    /// `frames.len()` at the last `fn` keyword: its header `:` is at that depth.
    lambda_depth: Option<usize>,
}

/// Lex `src[lo..hi]` (offsets stay absolute; a UTF-8 BOM at offset 0, as Notepad writes, is skipped). `in_brackets` starts in bracket mode
/// (no NEWLINE/INDENT), used for f-string `{...}` sub-expressions.
pub fn lex(
    file: FileId,
    src: &str,
    lo: usize,
    hi: usize,
    in_brackets: bool,
) -> (Vec<Token>, Vec<Diag>) {
    let mut lx = Lexer {
        src,
        file,
        pos: if lo == 0 && src.starts_with('\u{feff}') {
            3
        } else {
            lo
        },
        end: hi,
        toks: vec![],
        diags: vec![],
        indents: vec![0],
        frames: if in_brackets {
            vec![Frame::Bracket('(')]
        } else {
            vec![]
        },
        lambda_depth: None,
    };
    lx.run();
    (lx.toks, lx.diags)
}

fn is_ident_start(c: char) -> bool {
    c.is_alphabetic() || c == '_'
}
fn is_ident_char(c: char) -> bool {
    c.is_alphanumeric() || c == '_'
}

impl<'a> Lexer<'a> {
    fn peek(&self) -> Option<char> {
        if self.pos < self.end {
            self.src[self.pos..self.end].chars().next()
        } else {
            None
        }
    }
    fn peek2(&self) -> Option<char> {
        let mut it = self.src[self.pos.min(self.end)..self.end].chars();
        it.next();
        it.next()
    }
    fn span(&self, lo: usize, hi: usize) -> Span {
        Span::new(self.file, lo, hi)
    }
    fn err(&mut self, lo: usize, hi: usize, msg: impl Into<String>, help: impl Into<String>) {
        let d = Diag::error(self.span(lo, hi), msg).help(help);
        self.diags.push(d);
    }
    fn push(&mut self, tok: Tok, lo: usize, hi: usize) {
        self.toks.push(Token { tok, lo, hi });
    }
    fn tracking(&self) -> bool {
        matches!(self.frames.last(), None | Some(Frame::Block(_)))
    }
    fn push_newline(&mut self, at: usize) {
        if let Some(t) = self.toks.last() {
            if !matches!(t.tok, Tok::Newline | Tok::Indent | Tok::Dedent) {
                self.push(Tok::Newline, at, at);
            }
        }
    }

    fn run(&mut self) {
        let mut line_start = true;
        loop {
            if line_start {
                line_start = false;
                if self.tracking() {
                    self.indentation();
                }
            }
            while matches!(self.peek(), Some(' ' | '\t' | '\r')) {
                self.pos += 1;
            }
            let Some(c) = self.peek() else { break };
            let lo = self.pos;
            match c {
                '\n' => {
                    if self.tracking() {
                        self.push_newline(lo);
                    }
                    self.pos += 1;
                    line_start = true;
                }
                '#' => {
                    self.pos = self.src[lo..self.end]
                        .find('\n')
                        .map_or(self.end, |i| lo + i)
                }
                '"' => self.string(false, false),
                '\'' => self.char_lit(),
                'f' if self.peek2() == Some('"') => self.string(true, false),
                'r' if self.peek2() == Some('"') => self.string(false, true),
                'r' | 'f' if self.rf_prefix() => self.raw_f_err(),
                c if c.is_ascii_digit() => self.number(),
                c if is_ident_start(c) => {
                    while self.peek().is_some_and(is_ident_char) {
                        self.pos += self.peek().unwrap().len_utf8();
                    }
                    let s = &self.src[lo..self.pos];
                    let tok = match KEYWORDS.iter().find(|k| **k == s) {
                        Some(k) => Tok::Kw(k),
                        None => Tok::Ident(s.to_string()),
                    };
                    if tok == Tok::Kw("fn") {
                        self.lambda_depth = Some(self.frames.len());
                    }
                    self.push(tok, lo, self.pos);
                }
                _ => self.symbol(c),
            }
        }
        let end = self.end;
        if self.tracking() {
            self.push_newline(end);
        }
        while self.indents.len() > 1 {
            self.indents.pop();
            self.push(Tok::Dedent, end, end);
        }
        self.push(Tok::Eof, end, end);
    }

    /// At the start of a line in tracking mode: emit INDENT/DEDENT.
    fn indentation(&mut self) {
        let lo = self.pos;
        let mut width: usize = 0;
        let mut tab = false;
        while let Some(c @ (' ' | '\t')) = self.peek() {
            if c == '\t' {
                tab = true;
                width += 4;
            } else {
                width += 1;
            }
            self.pos += 1;
        }
        let mut rest = self.pos;
        while self.src[rest..self.end].starts_with('\r') {
            rest += 1;
        }
        if rest >= self.end || matches!(self.src[rest..].chars().next(), Some('\n' | '#')) {
            return; // blank / comment-only line
        }
        if tab {
            self.err(
                lo,
                self.pos,
                "thụt lề bằng tab",
                "dùng 4 dấu cách cho mỗi cấp thụt lề, không dùng tab",
            );
        } else if !width.is_multiple_of(4) {
            self.err(
                lo,
                self.pos,
                format!("thụt lề {width} dấu cách, không phải bội số của 4"),
                "mỗi cấp thụt lề là đúng 4 dấu cách",
            );
            width = width.div_ceil(4) * 4;
        }
        // Lambda block whose body never got indented: drop the frame, back to bracket mode.
        if let Some(Frame::Block(b)) = self.frames.last() {
            if self.indents.len() == *b && width <= *self.indents.last().unwrap() {
                self.frames.pop();
                return;
            }
        }
        let top = *self.indents.last().unwrap();
        if width > top {
            self.indents.push(width);
            self.push(Tok::Indent, lo, self.pos);
            return;
        }
        while *self.indents.last().unwrap() > width {
            // indents[0] == 0 <= width, so there is always a level below the top here.
            if self.indents[self.indents.len() - 2] < width {
                // Between two levels: report, and keep the line in the current block (fewer cascades).
                self.err(
                    lo,
                    self.pos,
                    "thụt lề không khớp với khối nào bên ngoài",
                    "lùi dòng này về đúng cột của một khối bao ngoài",
                );
                return;
            }
            self.indents.pop();
            self.push(Tok::Dedent, self.pos, self.pos);
            if let Some(Frame::Block(b)) = self.frames.last() {
                if self.indents.len() == *b {
                    self.frames.pop(); // lambda body ended; rest of this line is inside brackets
                    return;
                }
            }
        }
    }

    fn symbol(&mut self, c: char) {
        let lo = self.pos;
        let rest = &self.src[lo..self.end];
        let Some(sym) = SYMS.iter().find(|s| rest.starts_with(**s)) else {
            self.pos += c.len_utf8();
            self.err(
                lo,
                self.pos,
                format!("ký tự không hợp lệ `{c}`"),
                "xóa ký tự này",
            );
            return;
        };
        self.pos += sym.len();
        match *sym {
            "(" | "[" => self.frames.push(Frame::Bracket(c)),
            "{" if self.dict_position() => self.frames.push(Frame::Bracket('{')),
            ")" | "]" | "}" => {
                let open = self.frames.iter().rev().find_map(|f| match f {
                    Frame::Bracket(o) => Some(*o),
                    Frame::Block(_) => None,
                });
                // A `}` that closes no dict is a Rust-style block brace: leave frames alone.
                if open.is_none() || (*sym == "}" && open != Some('{')) {
                    self.push(Tok::Sym(sym), lo, self.pos);
                    return;
                }
                // Closing bracket ends any lambda block still open inside it.
                while let Some(Frame::Block(b)) = self.frames.last() {
                    let b = *b;
                    self.push_newline(lo);
                    while self.indents.len() > b {
                        self.indents.pop();
                        self.push(Tok::Dedent, lo, lo);
                    }
                    self.frames.pop();
                }
                if matches!(self.frames.last(), Some(Frame::Bracket(_))) {
                    self.frames.pop();
                }
            }
            ":" if !self.tracking() && self.lambda_depth == Some(self.frames.len()) => {
                self.lambda_depth = None;
                let mut p = self.pos;
                while matches!(
                    self.src[p..self.end].chars().next(),
                    Some(' ' | '\t' | '\r')
                ) {
                    p += 1;
                }
                if matches!(
                    self.src[p..self.end].chars().next(),
                    None | Some('\n' | '#')
                ) {
                    self.frames.push(Frame::Block(self.indents.len()));
                }
            }
            _ => {}
        }
        self.push(Tok::Sym(sym), lo, self.pos);
    }

    /// Is a `{` here an expression (dict literal) rather than a Rust-style block brace?
    fn dict_position(&self) -> bool {
        if matches!(self.toks.last().map(|t| &t.tok), Some(Tok::Kw("else"))) {
            // `else` after a newline/dedent starts a statement block (`else {`); mid-line it is
            // the `else` of `a if cond else { ... }` so `{` is a dict literal.
            return !matches!(
                self.toks.iter().rev().nth(1).map(|t| &t.tok),
                None | Some(Tok::Newline | Tok::Indent | Tok::Dedent)
            );
        }
        !matches!(
            self.toks.last().map(|t| &t.tok),
            Some(
                Tok::Ident(_)
                    | Tok::Int(_)
                    | Tok::Float(_)
                    | Tok::Str(_)
                    | Tok::Char(_)
                    | Tok::FStr(_)
                    | Tok::Sym(")" | "]" | ">" | ">>" | "?")
                    | Tok::Kw("unsafe" | "true" | "false")
            )
        )
    }

    fn number(&mut self) {
        let lo = self.pos;
        // Tuple field after `.`: `t.0.1` is `t` `.` `0` `.` `1`, never the float `0.1`.
        if matches!(
            self.toks.last(),
            Some(Token {
                tok: Tok::Sym("."),
                ..
            })
        ) {
            while self.peek().is_some_and(|c| c.is_ascii_digit()) {
                self.pos += 1;
            }
            let v = self.src[lo..self.pos].parse().unwrap_or(0);
            self.push(Tok::Int(v), lo, self.pos);
            return;
        }
        let radix = match (self.peek(), self.peek2()) {
            (Some('0'), Some('x' | 'X')) => 16,
            (Some('0'), Some('b' | 'B')) => 2,
            _ => 10,
        };
        if radix != 10 {
            self.pos += 2;
        }
        let digits_lo = self.pos;
        while self.peek().is_some_and(|c| c.is_digit(radix) || c == '_') {
            self.pos += 1;
        }
        let mut is_float = false;
        if radix == 10 {
            if self.peek() == Some('.') && self.peek2().is_some_and(|c| c.is_ascii_digit()) {
                is_float = true;
                self.pos += 1;
                while self.peek().is_some_and(|c| c.is_ascii_digit() || c == '_') {
                    self.pos += 1;
                }
            }
            if matches!(self.peek(), Some('e' | 'E')) {
                let save = self.pos;
                self.pos += 1;
                if matches!(self.peek(), Some('+' | '-')) {
                    self.pos += 1;
                }
                if self.peek().is_some_and(|c| c.is_ascii_digit()) {
                    is_float = true;
                    while self.peek().is_some_and(|c| c.is_ascii_digit()) {
                        self.pos += 1;
                    }
                } else {
                    self.pos = save;
                }
            }
        }
        let text: String = self.src[digits_lo..self.pos]
            .chars()
            .filter(|c| *c != '_')
            .collect();
        if is_float {
            self.push(Tok::Float(text.parse().unwrap_or(0.0)), lo, self.pos);
            return;
        }
        if text.is_empty() {
            self.err(
                lo,
                self.pos,
                "số thiếu chữ số",
                "viết ít nhất một chữ số sau tiền tố, ví dụ `0xff`",
            );
        }
        let v = u128::from_str_radix(if text.is_empty() { "0" } else { &text }, radix)
            .unwrap_or_else(|_| {
                self.err(
                    lo,
                    self.pos,
                    "số nguyên quá lớn",
                    "giá trị phải vừa 128 bit",
                );
                0
            });
        self.push(Tok::Int(v), lo, self.pos);
    }

    /// After the backslash; returns the decoded char (or None after reporting an error).
    fn escape(&mut self) -> Option<char> {
        let lo = self.pos - 1;
        let c = self.peek()?;
        self.pos += c.len_utf8();
        let r = match c {
            'n' => '\n',
            't' => '\t',
            'r' => '\r',
            '0' => '\0',
            '\\' => '\\',
            '"' => '"',
            '\'' => '\'',
            'u' if self.peek() == Some('{') => {
                let start = self.pos + 1;
                let close = self.src[start..self.end].find('}').map(|i| start + i);
                let v = close
                    .and_then(|e| u32::from_str_radix(&self.src[start..e], 16).ok())
                    .and_then(char::from_u32);
                if let (Some(e), Some(ch)) = (close, v) {
                    self.pos = e + 1;
                    return Some(ch);
                }
                self.err(
                    lo,
                    self.pos,
                    "escape `\\u{...}` không hợp lệ",
                    "viết mã hex của ký tự Unicode, ví dụ `\\u{1F600}`",
                );
                return None;
            }
            _ => {
                self.err(
                    lo,
                    self.pos,
                    format!("escape không hợp lệ `\\{c}`"),
                    "escape hợp lệ: \\n \\t \\r \\0 \\\\ \\\" \\' \\u{XXXX}",
                );
                return None;
            }
        };
        Some(r)
    }

    fn char_lit(&mut self) {
        let lo = self.pos;
        self.pos += 1;
        let c = match self.peek() {
            Some('\\') => {
                self.pos += 1;
                self.escape()
            }
            Some(c) if c != '\n' && c != '\'' => {
                self.pos += c.len_utf8();
                Some(c)
            }
            _ => None,
        };
        if self.peek() == Some('\'') {
            self.pos += 1;
            self.push(Tok::Char(c.unwrap_or('\0')), lo, self.pos);
            return;
        }
        if c.is_some_and(is_ident_start) {
            while self.peek().is_some_and(is_ident_char) {
                self.pos += self.peek().unwrap().len_utf8();
            }
            let name = self.src[lo..self.pos].to_string();
            self.err(
                lo,
                self.pos,
                format!("Dungeon không có lifetime (`{name}`)"),
                "bỏ lifetime; compiler tự suy luận. Cần view vào dữ liệu thì dùng `ref struct`",
            );
            return;
        }
        self.err(
            lo,
            self.pos,
            "ký tự chưa đóng",
            "ký tự viết dạng `'c'`; chuỗi dùng dấu nháy kép `\"...\"`",
        );
    }

    fn rf_prefix(&self) -> bool {
        let s = &self.src[self.pos..self.end];
        s.starts_with("rf\"") || s.starts_with("fr\"")
    }

    /// `rf"..."` / `fr"..."`: report, then lex the rest as a raw string to avoid cascades.
    fn raw_f_err(&mut self) {
        self.err(
            self.pos,
            self.pos + 2,
            "f-string thô (`rf\"...\"`/`fr\"...\"`) chưa được hỗ trợ",
            "dùng `r\"...\"` (không có `{expr}`) hoặc `f\"...\"` (có escape)",
        );
        self.pos += 1;
        self.string(false, true);
    }

    /// `"..."`, `"""..."""`, `f"..."`, `f"""..."""`, `r"..."`, `r"""..."""` (pos at `f`/`r` or the first quote).
    /// Raw strings keep backslashes literally.
    fn string(&mut self, is_f: bool, raw: bool) {
        let lo = self.pos;
        if is_f || raw {
            self.pos += 1;
        }
        let triple = self.src[self.pos..self.end].starts_with("\"\"\"");
        self.pos += if triple { 3 } else { 1 };
        let mut parts = vec![];
        let mut lit = String::new();
        loop {
            if triple && self.src[self.pos..self.end].starts_with("\"\"\"") {
                self.pos += 3;
                break;
            }
            match self.peek() {
                None => {
                    let close = if triple { "\"\"\"" } else { "\"" };
                    self.err(
                        lo,
                        self.pos,
                        "chuỗi chưa đóng",
                        format!("thêm `{close}` ở cuối chuỗi"),
                    );
                    break;
                }
                Some('\n') if !triple => {
                    self.err(
                        lo,
                        self.pos,
                        "chuỗi chưa đóng",
                        "thêm `\"` ở cuối chuỗi; chuỗi nhiều dòng dùng `\"\"\"...\"\"\"` hoặc `\\n`",
                    );
                    break;
                }
                Some('"') if !triple => {
                    self.pos += 1;
                    break;
                }
                // CRLF inside a multi-line string is kept as `\n` (reproducible output).
                Some('\r') if triple && self.peek2() == Some('\n') => self.pos += 1,
                Some('\\') if !raw => {
                    self.pos += 1;
                    if let Some(c) = self.escape() {
                        lit.push(c);
                    }
                }
                Some('{') if is_f && self.peek2() == Some('{') => {
                    self.pos += 2;
                    lit.push('{');
                }
                Some('}') if is_f && self.peek2() == Some('}') => {
                    self.pos += 2;
                    lit.push('}');
                }
                Some('}') if is_f => {
                    self.err(
                        self.pos,
                        self.pos + 1,
                        "`}` lẻ trong f-string",
                        "viết `}}` để in dấu `}`",
                    );
                    self.pos += 1;
                }
                Some('{') if is_f => {
                    if let Some(part) = self.fexpr() {
                        if !lit.is_empty() {
                            parts.push(FRaw::Lit(std::mem::take(&mut lit)));
                        }
                        parts.push(part);
                    }
                }
                Some(c) => {
                    self.pos += c.len_utf8();
                    lit.push(c);
                }
            }
        }
        if !is_f {
            self.push(Tok::Str(lit), lo, self.pos);
            return;
        }
        if !lit.is_empty() {
            parts.push(FRaw::Lit(lit));
        }
        self.push(Tok::FStr(parts), lo, self.pos);
    }

    /// `{expr}` / `{expr:spec}` inside an f-string; pos at `{`. The spec separator is the
    /// first `:` outside brackets and quoted strings. Strings of either quote kind may be
    /// nested (Python 3.12 style).
    fn fexpr(&mut self) -> Option<FRaw> {
        let open = self.pos;
        self.pos += 1;
        let mut depth = 0usize;
        let mut colon = None;
        let mut nested: Vec<(usize, usize)> = vec![];
        while let Some(c) = self.peek() {
            match c {
                '\n' => break,
                '"' | '\'' if colon.is_none() => {
                    if !self.skip_quoted(c) {
                        break;
                    }
                    continue;
                }
                '"' => break,
                '{' if colon.is_some() => {
                    let st = self.pos + 1;
                    let mut d = 0usize;
                    let mut p = st;
                    let mut close = None;
                    for ch in self.src[st..].chars() {
                        match ch {
                            '\n' => break,
                            '(' | '[' => d += 1,
                            ')' | ']' => d = d.saturating_sub(1),
                            '}' if d == 0 => {
                                close = Some(p);
                                break;
                            }
                            _ => {}
                        }
                        p += ch.len_utf8();
                    }
                    match close {
                        Some(cl) if !self.src[st..cl].trim().is_empty() => {
                            nested.push((st, cl));
                            self.pos = cl + 1;
                            continue;
                        }
                        _ => {
                            self.err(
                                self.pos,
                                self.pos + 1,
                                "định dạng lồng `{...}` thiếu biểu thức hoặc thiếu `}`",
                                "viết biểu thức số nguyên trong `{}`, ví dụ `{x:>{w}}`",
                            );
                            return self.skip_to_close();
                        }
                    }
                }
                '(' | '[' | '{' => depth += 1,
                ')' | ']' => depth = depth.saturating_sub(1),
                '}' if depth == 0 => {
                    self.pos += 1;
                    let end = colon.unwrap_or(self.pos - 1);
                    if !nested.is_empty() {
                        return Some(FRaw::ExprDyn(
                            open + 1,
                            end,
                            (colon.unwrap() + 1, self.pos - 1),
                            nested,
                        ));
                    }
                    return Some(FRaw::Expr(
                        open + 1,
                        end,
                        colon.map(|c| (c + 1, self.pos - 1)),
                    ));
                }
                '}' => depth -= 1,
                ':' if depth == 0 && colon.is_none() => colon = Some(self.pos),
                _ => {}
            }
            self.pos += c.len_utf8();
        }
        self.err(
            open,
            self.pos,
            "thiếu `}` trong f-string",
            "đóng biểu thức bằng `}`; muốn in `{` thì viết `{{`",
        );
        None
    }
    fn skip_to_close(&mut self) -> Option<FRaw> {
        while let Some(c) = self.peek() {
            if matches!(c, '\n' | '"') {
                break;
            }
            self.pos += c.len_utf8();
            if c == '}' {
                break;
            }
        }
        None
    }
    /// Skips a quoted literal inside an f-string expression; false if it is not closed on this line.
    fn skip_quoted(&mut self, q: char) -> bool {
        self.pos += 1;
        while let Some(c) = self.peek() {
            match c {
                '\n' => return false,
                '\\' => {
                    self.pos += 1;
                    if let Some(n) = self.peek() {
                        self.pos += n.len_utf8();
                    }
                    continue;
                }
                _ => {}
            }
            self.pos += c.len_utf8();
            if c == q {
                return true;
            }
        }
        false
    }
}
