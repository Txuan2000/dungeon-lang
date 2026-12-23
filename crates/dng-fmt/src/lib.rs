//! `dng fmt` (F8): one canonical layout, no options. See DESIGN.md "Giai đoạn 4" → "dng fmt".
//!
//! Works on tokens, not the AST (the AST has no comments): a small tokenizer that copies
//! strings / f-strings byte for byte, then indentation is recomputed from the block structure
//! (mirroring the lexer's INDENT/DEDENT + bracket + lambda-block rules), tokens are re-spaced
//! and blank lines normalized. The result is re-parsed and its AST compared with the input's.
#![forbid(unsafe_code)]

use dng_ast::Diag;

/// Formats a whole `.dng` file. `Err(msg)` when the source does not parse, or when the result
/// would not parse to the same AST (the formatter never changes meaning). Idempotent:
/// `format(format(x)?) == format(x)`.
pub fn format(src: &str) -> Result<String, String> {
    // A leading UTF-8 BOM is kept byte for byte: set aside here, put back on the result.
    let (bom, src) = match src.strip_prefix('\u{feff}') {
        Some(rest) => ("\u{feff}", rest),
        None => ("", src),
    };
    let src = src.replace("\r\n", "\n");
    let base = match parse(&src) {
        Ok(ast) => ast,
        // Tabs / 2-space indentation are lexer errors; their meaning is the Python-style
        // relative indentation, so the baseline is the re-indented (but not re-spaced) source.
        Err(e) if needs_reindent(&src) && !src.trim_start().starts_with('\u{feff}') => {
            parse(&layout(&src, false)?).map_err(|_| e)?
        }
        Err(e) => return Err(e),
    };
    let out = layout(&src, true)?;
    match parse(&out) {
        Ok(ast) if ast == base => Ok(format!("{bom}{out}")),
        _ => Err("dng fmt: kết quả định dạng sẽ đổi nghĩa chương trình (lỗi của formatter), không ghi file".into()),
    }
}

/// Parses and returns the AST's `Debug` text without spans and node ids.
fn parse(src: &str) -> Result<String, String> {
    match dng_parse::parse_file(0, src, &mut 0) {
        Ok(m) => Ok(strip_positions(&format!("{:?}", m.items))),
        Err(diags) => Err(diag_msg(src, &diags)),
    }
}

fn diag_msg(src: &str, diags: &[Diag]) -> String {
    let Some(d) = diags.first() else {
        return "lỗi cú pháp".into();
    };
    let off = (d.span.lo as usize).min(src.len());
    let before = src.get(..off).unwrap_or(src);
    let line = before.matches('\n').count() + 1;
    let col = before.rsplit('\n').next().map_or(0, |l| l.chars().count()) + 1;
    format!("{line}:{col}: {}", d.msg)
}

/// Removes `Span { .. }` and `id: N, ` from AST debug text.
fn strip_positions(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut rest = s;
    loop {
        let span = rest.find("Span { file: ");
        let id = rest.find("id: ");
        let (at, end) = match (span, id) {
            (Some(a), b) if b.is_none_or(|b| a < b) => (a, rest[a..].find('}').map(|e| a + e + 1)),
            (_, Some(b)) => {
                let digits = rest[b + 4..].bytes().take_while(u8::is_ascii_digit).count();
                let ident_before = rest[..b]
                    .bytes()
                    .last()
                    .is_some_and(|c| c.is_ascii_alphanumeric() || c == b'_');
                if digits == 0 || ident_before {
                    out.push_str(&rest[..b + 4]);
                    rest = &rest[b + 4..];
                    continue;
                }
                (b, Some(b + 4 + digits))
            }
            _ => (rest.len(), None),
        };
        out.push_str(&rest[..at]);
        match end {
            Some(e) => rest = &rest[e..],
            None => return out,
        }
    }
}

fn needs_reindent(src: &str) -> bool {
    src.lines().any(|l| {
        let ws = &l[..l.len() - l.trim_start_matches([' ', '\t']).len()];
        ws.contains('\t') || ws.len() % 4 != 0
    })
}

// ---------------------------------------------------------------- tokens

#[derive(Clone, Copy, PartialEq, Debug)]
enum K {
    Word,
    Kw,
    Num,
    Str,
    Open,
    Close,
    Op,
    Comment,
}

struct Tok {
    k: K,
    lo: usize,
    hi: usize,
}

/// Tokens starting on one physical line (a multi-line string stays one token).
struct Line {
    toks: Vec<Tok>,
    width: usize, // leading whitespace, tab = 4 (as the lexer)
    blank: usize, // blank lines before
}

const KEYWORDS: &[&str] = &[
    "fn", "let", "var", "return", "struct", "enum", "trait", "impl", "for", "in", "while", "break",
    "continue", "pass", "if", "elif", "else", "match", "when", "import", "as", "unsafe", "inout",
    "owned", "ref", "async", "await", "and", "or", "not", "true", "false",
];

const SYMS: &[&str] = &[
    "==", "!=", "<=", ">=", "+=", "-=", "*=", "/=", "%=", "->", "=>", "<<", ">>", "+", "-", "*",
    "/", "%", "<", ">", "=", ":", ",", ".", "?", "@", "^", "&", "|", "(", ")", "[", "]", "{", "}",
    ";", "!",
];

fn tokenize(src: &str) -> Vec<Line> {
    let b = src.as_bytes();
    let mut lines: Vec<Line> = vec![];
    let (mut i, mut width, mut blank) = (0, 0, 0);
    let (mut at_start, mut new_line) = (true, true);
    while i < b.len() {
        match b[i] {
            b'\n' => {
                blank += new_line as usize;
                (new_line, at_start, width) = (true, true, 0);
                i += 1;
                continue;
            }
            b' ' | b'\t' | b'\r' => {
                if at_start {
                    width += match b[i] {
                        b' ' => 1,
                        b'\t' => 4,
                        _ => 0,
                    };
                }
                i += 1;
                continue;
            }
            _ => at_start = false,
        }
        let (k, hi) = scan(src, i);
        if new_line {
            lines.push(Line {
                toks: vec![],
                width,
                blank,
            });
            (blank, new_line) = (0, false);
        }
        lines.last_mut().unwrap().toks.push(Tok { k, lo: i, hi });
        i = hi;
    }
    lines
}

fn scan(src: &str, i: usize) -> (K, usize) {
    let b = src.as_bytes();
    let at = |j: usize| b.get(j).copied().unwrap_or(0);
    let c = src[i..].chars().next().unwrap();
    match c {
        '#' => (K::Comment, src[i..].find('\n').map_or(b.len(), |n| i + n)),
        '"' => (K::Str, scan_string(b, i, false, false)),
        'f' if at(i + 1) == b'"' => (K::Str, scan_string(b, i + 1, true, false)),
        'r' if at(i + 1) == b'"' => (K::Str, scan_string(b, i + 1, false, true)),
        '\'' => {
            let mut j = i + 1;
            while j < b.len() && j < i + 16 && !matches!(b[j], b'\'' | b'\n') {
                j += if b[j] == b'\\' { 2 } else { 1 };
            }
            if at(j) == b'\'' {
                (K::Str, j + 1)
            } else {
                (K::Op, i + 1)
            }
        }
        '0'..='9' => {
            let word = |j: usize| {
                j + src[j..]
                    .find(|c: char| !c.is_alphanumeric() && c != '_')
                    .unwrap_or(src.len() - j)
            };
            let mut j = word(i);
            if at(j) == b'.' && at(j + 1).is_ascii_digit() {
                j = word(j + 1);
            }
            if matches!(at(j - 1), b'e' | b'E')
                && matches!(at(j), b'+' | b'-')
                && at(j + 1).is_ascii_digit()
            {
                j = word(j + 1);
            }
            (K::Num, j)
        }
        c if c.is_alphabetic() || c == '_' => {
            let n = src[i..]
                .find(|c: char| !c.is_alphanumeric() && c != '_')
                .unwrap_or(src.len() - i);
            let k = if KEYWORDS.contains(&&src[i..i + n]) {
                K::Kw
            } else {
                K::Word
            };
            (k, i + n)
        }
        _ => match SYMS.iter().find(|s| src[i..].starts_with(**s)).copied() {
            Some(s @ ("(" | "[" | "{")) => (K::Open, i + s.len()),
            Some(s @ (")" | "]" | "}")) => (K::Close, i + s.len()),
            Some(s) => (K::Op, i + s.len()),
            None => (K::Op, i + c.len_utf8()),
        },
    }
}

/// `i` at the opening quote; returns the end offset (mirrors the lexer, incl. nested quotes in
/// f-string `{...}`). Every return point is an ASCII delimiter or the end, so a char boundary.
fn scan_string(b: &[u8], mut i: usize, is_f: bool, raw: bool) -> usize {
    let triple = b[i..].starts_with(b"\"\"\"");
    i += if triple { 3 } else { 1 };
    while i < b.len() {
        if triple && b[i..].starts_with(b"\"\"\"") {
            return i + 3;
        }
        match b[i] {
            b'\n' if !triple => return i,
            b'"' if !triple => return i + 1,
            b'\\' if !raw => i += 2,
            b'{' if is_f && b.get(i + 1) == Some(&b'{') => i += 2,
            b'{' if is_f => i = scan_fexpr(b, i),
            _ => i += 1,
        }
    }
    b.len()
}

fn scan_fexpr(b: &[u8], mut i: usize) -> usize {
    i += 1;
    let (mut depth, mut colon) = (0usize, false);
    while i < b.len() {
        match b[i] {
            b'\n' => return i,
            q @ (b'"' | b'\'') if !colon => {
                i += 1;
                while i < b.len() && b[i] != q && b[i] != b'\n' {
                    i += if b[i] == b'\\' { 2 } else { 1 };
                }
                if b.get(i) != Some(&q) {
                    return i.min(b.len());
                }
            }
            b'"' => return i,
            b'(' | b'[' | b'{' => depth += 1,
            b')' | b']' => depth = depth.saturating_sub(1),
            b'}' if depth == 0 => return i + 1,
            b'}' => depth -= 1,
            b':' if depth == 0 => colon = true,
            _ => {}
        }
        i += 1;
    }
    b.len()
}

// ---------------------------------------------------------------- layout

enum Frame {
    /// Open bracket char, new indent of the line that opened it.
    Br(u8, usize),
    /// Lambda block inside brackets: `indents.len()` when opened, new indent of the header line.
    Block(usize, usize),
}

struct Out {
    text: String,
    indent: usize,
    stmt: usize, // indent of the statement this line belongs to
    tracked: bool,
    comment: bool,
    close_first: bool,
    blank: usize,
}

/// One token as seen by the spacing rules.
#[derive(Clone, Copy)]
struct P<'a> {
    k: K,
    s: &'a str,
    unary: bool,
    named: bool,
}

fn operand_end(p: &P) -> bool {
    matches!(p.k, K::Word | K::Num | K::Str | K::Close) || matches!(p.s, "true" | "false" | "?")
}

fn space(p: &P, c: &P) -> bool {
    if p.k == K::Open || c.k == K::Close {
        return false;
    }
    if matches!(c.s, "," | ":" | "?" | ".") || matches!(p.s, "." | "@") || p.unary {
        return false;
    }
    if matches!(p.s, "," | ":") {
        return true;
    }
    if p.named || c.named {
        return false;
    }
    if c.k == K::Open {
        return !(operand_end(p) || (p.k == K::Kw && p.s == "fn"));
    }
    true
}

fn comment(s: &str) -> String {
    match s[1..].trim() {
        "" => "#".into(),
        body => format!("# {body}"),
    }
}

fn layout(src: &str, respace: bool) -> Result<String, String> {
    let lines = tokenize(src);
    let mut indents: Vec<(usize, usize)> = vec![(0, 0)]; // (original width, new indent)
    let mut frames: Vec<Frame> = vec![];
    let mut lambda: Option<usize> = None;
    let mut stmt = 0;
    let mut outs: Vec<Out> = vec![];
    for (li, line) in lines.iter().enumerate() {
        let first = &line.toks[0];
        let tracking = matches!(frames.last(), None | Some(Frame::Block(..)));
        let top = *indents.last().unwrap();
        let push_new = |indents: &Vec<(usize, usize)>, frames: &Vec<Frame>| match frames.last() {
            Some(&Frame::Block(n, h)) if n == indents.len() => h + 4,
            _ => indents.last().unwrap().1 + 4,
        };
        let bracket = |frames: &Vec<Frame>, close: bool, stmt: usize| {
            let h = frames.iter().rev().find_map(|f| match f {
                Frame::Br(_, h) => Some(*h),
                Frame::Block(..) => None,
            });
            h.map_or(stmt, |h| if close { h } else { h + 4 })
        };
        let (indent, tracked);
        if first.k == K::Comment {
            tracked = tracking;
            indent = if !tracking {
                bracket(&frames, false, stmt)
            } else if line.width > top.0
                && lines[li + 1..]
                    .iter()
                    .find(|l| l.toks[0].k != K::Comment)
                    .is_some_and(|l| l.width > top.0)
            {
                push_new(&indents, &frames)
            } else {
                indents
                    .iter()
                    .rev()
                    .find(|l| l.0 <= line.width)
                    .map_or(0, |l| l.1)
            };
        } else {
            let mut in_block = tracking;
            let mut ended_lambda_header = None;
            if tracking {
                let w = line.width;
                let unopened_lambda = match frames.last() {
                    Some(&Frame::Block(n, header)) if n == indents.len() && w <= top.0 => {
                        Some(header)
                    }
                    _ => None,
                };
                if unopened_lambda.is_some() {
                    frames.pop();
                    ended_lambda_header = unopened_lambda;
                    in_block = false;
                } else if w > top.0 {
                    indents.push((w, push_new(&indents, &frames)));
                } else {
                    while indents.last().unwrap().0 > w {
                        if indents[indents.len() - 2].0 < w {
                            return Err(format!(
                                "{}: thụt lề không khớp với khối nào bên ngoài",
                                line_no(src, first.lo)
                            ));
                        }
                        indents.pop();
                        if let Some(&Frame::Block(n, header)) = frames.last() {
                            if n != indents.len() {
                                continue;
                            }
                            frames.pop();
                            ended_lambda_header = Some(header);
                            stmt = indents.last().unwrap().1;
                            in_block = false;
                            break;
                        }
                    }
                }
            }
            tracked = in_block;
            indent = if in_block {
                stmt = indents.last().unwrap().1;
                stmt
            } else if let (Some(header), false) = (ended_lambda_header, first.k == K::Close) {
                header
            } else {
                bracket(&frames, first.k == K::Close, stmt)
            };
        }

        let last_code = line.toks.iter().rposition(|t| t.k != K::Comment);
        let mut text = String::new();
        let mut prev: Option<P> = None;
        let mut number_then_dot = false;
        for (ti, t) in line.toks.iter().enumerate() {
            let s = &src[t.lo..t.hi];
            if t.k == K::Comment {
                if ti == 0 {
                    text.push_str(s.trim_end());
                } else {
                    text.push_str("  ");
                    text.push_str(&comment(s));
                }
                continue;
            }
            let cur = P {
                k: t.k,
                s,
                unary: s == "-" && !prev.as_ref().is_some_and(operand_end),
                named: s == "=" && matches!(frames.last(), Some(Frame::Br(b'(', _))),
            };
            let would_join_float = number_then_dot && t.k == K::Num;
            if would_join_float || prev.is_some_and(|p| space(&p, &cur)) {
                text.push(' ');
            }
            number_then_dot = s == "." && prev.is_some_and(|p| p.k == K::Num);
            text.push_str(s);
            prev = Some(cur);
            match t.k {
                K::Open => frames.push(Frame::Br(s.as_bytes()[0], indent)),
                K::Close => {
                    let open = frames.iter().rev().find_map(|f| match f {
                        Frame::Br(o, _) => Some(*o),
                        Frame::Block(..) => None,
                    });
                    if open.is_some() && (s != "}" || open == Some(b'{')) {
                        while let Some(&Frame::Block(n, _)) = frames.last() {
                            indents.truncate(n);
                            frames.pop();
                            stmt = indents.last().unwrap().1;
                        }
                        frames.pop();
                    }
                }
                K::Kw if s == "fn" => lambda = Some(frames.len()),
                K::Op if s == ":" => {
                    let tracking_now = matches!(frames.last(), None | Some(Frame::Block(..)));
                    if !tracking_now && lambda == Some(frames.len()) {
                        lambda = None;
                        if Some(ti) == last_code {
                            frames.push(Frame::Block(indents.len(), indent));
                        }
                    }
                }
                _ => {}
            }
        }
        if !respace {
            text = src[first.lo..line.toks.last().unwrap().hi].to_string();
        }
        outs.push(Out {
            text,
            indent,
            stmt: if first.k == K::Comment && tracked {
                indent
            } else {
                stmt
            },
            tracked,
            comment: first.k == K::Comment,
            close_first: first.k == K::Close,
            blank: line.blank,
        });
    }
    Ok(render(&outs))
}

fn line_no(src: &str, off: usize) -> String {
    format!("dòng {}", src[..off].matches('\n').count() + 1)
}

/// Blank-line rules, then the text.
fn render(outs: &[Out]) -> String {
    let top = |o: &Out| o.tracked && o.indent == 0;
    let is_branch = |o: &Out| {
        let w = o
            .text
            .split(|c: char| !c.is_alphanumeric() && c != '_')
            .next();
        matches!(w, Some("elif" | "else"))
    };
    // Item starts: top-level code lines, except `elif`/`else` and the line after an attribute.
    let mut starts = vec![];
    let mut prev_attr = false;
    for (i, o) in outs.iter().enumerate() {
        if top(o) && !o.comment {
            if !prev_attr && !is_branch(o) {
                starts.push(i);
            }
            prev_attr = o.text.starts_with('@');
        }
    }
    // An item with no indented line after its (attribute and) first line, e.g. `import`.
    let short = |s: usize| {
        let mut j = s;
        while (outs[j].text.starts_with('@') || outs[j].comment) && j + 1 < outs.len() {
            j += 1;
        }
        outs.get(j + 1).is_none_or(|o| o.indent == 0)
    };
    // Comments right above an item belong to it: the boundary is above them.
    let mut boundary = vec![None; outs.len()];
    for &s in &starts {
        let mut h = s;
        while h > 0 && outs[h].blank == 0 && top(&outs[h - 1]) && outs[h - 1].comment {
            h -= 1;
        }
        boundary[h] = Some(s);
    }
    let mut res = String::new();
    for (i, o) in outs.iter().enumerate() {
        let b = o.blank.min(1);
        let blank = if i == 0 {
            0
        } else if let Some(s) = boundary[i] {
            match starts.iter().rev().find(|&&p| p < i) {
                Some(&p) if !(short(p) && short(s)) => 1,
                _ => b,
            }
        } else if top(o) {
            b
        } else if o.tracked {
            // No blank right after a block opener or before `elif`/`else`; after a nested
            // block ends, a blank line separates statements of the outer block and is kept.
            let cont = o.text.starts_with("elif") || o.text.starts_with("else");
            if o.indent > outs[i - 1].stmt || (o.indent < outs[i - 1].stmt && cont) {
                0
            } else {
                b
            }
        } else if o.indent == outs[i - 1].indent && !o.close_first {
            b
        } else {
            0
        };
        res.push_str(&"\n".repeat(blank));
        res.push_str(&" ".repeat(o.indent));
        res.push_str(&o.text);
        res.push('\n');
    }
    res
}
