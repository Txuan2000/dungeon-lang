//! Splits the single-header runtime (`runtime/dng_rt.h`) into
//! - `decl`: what a program includes when the runtime is a precompiled library: macros, types and
//!   `static inline` hot paths unchanged; every other top-level `static` function becomes a prototype and
//!   every `static` variable an `extern` declaration;
//! - `lib`: the whole header with `static` dropped from exactly those items, compiled once into `libdngrt.a`.
//!
//! The split is mechanical (no marker in the header): a top-level line starting with `static ` that is not
//! `static inline` is such an item. The header must keep that formatting (`}` of a function at column 0 or
//! on the same line, no braces split by `#if` inside a function).

/// End (exclusive, byte offset in `s`) of the item starting at 0, and what it is: a function body
/// (`Some(open)` = offset of its `{`) or a variable/prototype (`None`).
fn item_end(s: &str) -> (usize, Option<usize>) {
    let b = s.as_bytes();
    let (mut i, mut paren, mut brace) = (0, 0i32, 0i32);
    let mut open = None;
    while i < b.len() {
        match b[i] {
            b'"' | b'\'' => {
                let q = b[i];
                i += 1;
                while i < b.len() && b[i] != q {
                    if b[i] == b'\\' {
                        i += 1;
                    }
                    i += 1;
                }
            }
            b'/' if b.get(i + 1) == Some(&b'*') => {
                i += 2;
                while i + 1 < b.len() && !(b[i] == b'*' && b[i + 1] == b'/') {
                    i += 1;
                }
                i += 1;
            }
            b'/' if b.get(i + 1) == Some(&b'/') => {
                while i < b.len() && b[i] != b'\n' {
                    i += 1;
                }
                continue;
            }
            b'(' => paren += 1,
            b')' => paren -= 1,
            b'{' => {
                if brace == 0 && paren == 0 && open.is_none() {
                    open = Some(i);
                }
                brace += 1;
            }
            b'}' => {
                brace -= 1;
                if brace == 0 && open.is_some() {
                    return (i + 1, open);
                }
            }
            b';' if brace == 0 && paren == 0 => return (i + 1, None),
            _ => {}
        }
        i += 1;
    }
    (b.len(), open)
}

pub fn split(src: &str) -> (String, String) {
    let (mut decl, mut lib) = (
        String::with_capacity(src.len()),
        String::with_capacity(src.len()),
    );
    let mut rest = src;
    while !rest.is_empty() {
        let line_end = rest.find('\n').map_or(rest.len(), |n| n + 1);
        let line = &rest[..line_end];
        let is_item = line.starts_with("static ") && !line.starts_with("static inline ");
        if !is_item {
            decl.push_str(line);
            lib.push_str(line);
            rest = &rest[line_end..];
            continue;
        }
        let (end, open) = item_end(rest);
        // the rest of the line after the item (a trailing comment) stays with it
        let end = end + rest[end..].find('\n').map_or(rest.len() - end, |n| n + 1);
        let item = &rest[..end];
        let plain = &item["static ".len()..];
        lib.push_str(plain);
        match open {
            Some(o) => {
                decl.push_str(plain[..o - "static ".len()].trim_end());
                decl.push_str(";\n");
            }
            None => {
                // variable: `extern T name[N];` without initializer
                let stmt = plain.split("/*").next().unwrap_or(plain).trim_end();
                let stmt = stmt.find(" = ").map_or(stmt, |e| &stmt[..e]);
                let stmt = stmt.trim_end_matches(';');
                decl.push_str("extern ");
                decl.push_str(stmt);
                decl.push_str(";\n");
            }
        }
        rest = &rest[end..];
    }
    (decl, lib)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn splits_items() {
        let src = "static inline int a(void) { return 1; }\nstatic int b(int x,\n  int y) {\n  if (x) { return \"}\"[0]; }\n  return y;\n}\nstatic _Thread_local int t[3]; /* c */\nstatic long n = -1; /* d */\nstatic void c(void) { }\n#define X 1\n";
        let (d, l) = split(src);
        assert_eq!(
            d,
            "static inline int a(void) { return 1; }\nint b(int x,\n  int y);\nextern _Thread_local int t[3];\nextern long n;\nvoid c(void);\n#define X 1\n"
        );
        assert!(l.contains("\nint b(int x,") && l.contains("\n_Thread_local int t[3];"));
        assert!(!l.contains("static void") && l.contains("static inline int a"));
    }
}
