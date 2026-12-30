//! `dg doc [--out dir]`: Markdown reference of the embedded std library, one file per module plus
//! `index.md`, generated from the `##` comments above each item of `crates/dg-front/std/*.dg`
//! and the item's signature. A `##` block at the top of a file followed by a blank line is the
//! module description. `## @internal` hides an item (helpers reachable as `mod.name` but not part
//! of the API); items named `*_raw` are the `@extern` shims behind wrappers and are never listed.
//! Plain `#` comments are ordinary comments and never reach the docs.

use std::fmt::Write as _;
use std::path::Path;

/// (module, source) in the order of the index; `prelude` is always loaded, the rest need `import std.<name>`.
pub const SOURCES: &[(&str, &str)] = &[
    ("prelude", include_str!("../../dg-front/std/prelude.dg")),
    ("fs", include_str!("../../dg-front/std/fs.dg")),
    ("io", include_str!("../../dg-front/std/io.dg")),
    ("os", include_str!("../../dg-front/std/os.dg")),
    ("path", include_str!("../../dg-front/std/path.dg")),
    ("time", include_str!("../../dg-front/std/time.dg")),
    ("width", include_str!("../../dg-front/std/width.dg")),
    ("keys", include_str!("../../dg-front/std/keys.dg")),
    ("editor", include_str!("../../dg-front/std/editor.dg")),
    ("foreign", include_str!("../../dg-front/std/foreign.dg")),
    ("dtls", include_str!("../../dg-front/std/dtls.dg")),
    ("yaml", include_str!("../../dg-front/std/yaml.dg")),
    ("qr", include_str!("../../dg-front/std/qr.dg")),
    ("diff", include_str!("../../dg-front/std/diff.dg")),
    ("sqlite", include_str!("../../dg-front/std/sqlite.dg")),
    ("sdp", include_str!("../../dg-front/std/sdp.dg")),
    ("ice", include_str!("../../dg-front/std/ice.dg")),
    ("turn", include_str!("../../dg-front/std/turn.dg")),
    ("sctp", include_str!("../../dg-front/std/sctp.dg")),
    ("srtp", include_str!("../../dg-front/std/srtp.dg")),
    ("rtp", include_str!("../../dg-front/std/rtp.dg")),
    ("webrtc", include_str!("../../dg-front/std/webrtc.dg")),
    ("globs", include_str!("../../dg-front/std/globs.dg")),
    ("ignore", include_str!("../../dg-front/std/ignore.dg")),
    ("grep", include_str!("../../dg-front/std/grep.dg")),
    ("term", include_str!("../../dg-front/std/term.dg")),
    ("process", include_str!("../../dg-front/std/process.dg")),
    ("json", include_str!("../../dg-front/std/json.dg")),
    ("math", include_str!("../../dg-front/std/math.dg")),
    ("random", include_str!("../../dg-front/std/random.dg")),
    ("crypto", include_str!("../../dg-front/std/crypto.dg")),
    ("gzip", include_str!("../../dg-front/std/gzip.dg")),
    ("pool", include_str!("../../dg-front/std/pool.dg")),
    ("thread", include_str!("../../dg-front/std/thread.dg")),
    ("task", include_str!("../../dg-front/std/task.dg")),
    ("net", include_str!("../../dg-front/std/net.dg")),
    ("http", include_str!("../../dg-front/std/http.dg")),
    ("html", include_str!("../../dg-front/std/html.dg")),
    ("ws", include_str!("../../dg-front/std/ws.dg")),
    ("fetch", include_str!("../../dg-front/std/fetch.dg")),
    ("base64", include_str!("../../dg-front/std/base64.dg")),
    ("toml", include_str!("../../dg-front/std/toml.dg")),
    ("python", include_str!("../../dg-front/std/python.dg")),
    ("regex", include_str!("../../dg-front/std/regex.dg")),
    ("unicode", include_str!("../../dg-front/std/unicode.dg")),
    ("bin", include_str!("../../dg-front/std/bin.dg")),
];

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Kind {
    Const,
    Type,
    Fn,
    Method,
}

#[derive(Debug)]
pub struct Item {
    pub kind: Kind,
    pub name: String,
    /// Header line (fn/const) or header + members (struct/enum/trait), no trailing `:` on fns.
    pub sig: String,
    pub doc: Vec<String>,
}

impl Item {
    pub fn is_raw(&self) -> bool {
        self.name.ends_with("_raw")
    }
    pub fn is_internal(&self) -> bool {
        self.doc.first().is_some_and(|l| l.trim() == "@internal")
    }
    pub fn is_listed(&self) -> bool {
        !self.is_raw() && !self.is_internal()
    }
}

#[derive(Debug)]
pub struct Module {
    pub name: &'static str,
    pub doc: Vec<String>,
    pub items: Vec<Item>,
}

fn strip_comment(line: &str) -> &str {
    // shortcut: a `#` inside a string literal is not recognised, no std signature has one.
    if line.contains('"') {
        return line.trim_end();
    }
    line.split('#').next().unwrap_or("").trim_end()
}

/// Identifier at the start of `s`.
fn ident(s: &str) -> String {
    s.chars()
        .take_while(|c| c.is_alphanumeric() || *c == '_')
        .collect()
}

/// `__str_find` -> `str.find`, `__list_sort` -> `list.sort`: the prelude writes methods as functions.
fn display_name(module: &str, name: &str) -> String {
    if module == "prelude" {
        for ty in ["str", "list"] {
            if let Some(m) = name.strip_prefix(&format!("__{ty}_")) {
                return format!("{ty}.{m}");
            }
        }
    }
    name.to_string()
}

pub fn parse(module: &'static str, src: &str) -> Module {
    let mut m = Module {
        name: module,
        doc: vec![],
        items: vec![],
    };
    let mut pending: Vec<String> = vec![];
    let mut owner: Option<String> = None;
    for raw in src.lines() {
        let line = raw.trim_end_matches('\r');
        let t = line.trim_start();
        let indented = line.starts_with(' ');
        if let Some(d) = t.strip_prefix("##") {
            pending.push(d.strip_prefix(' ').unwrap_or(d).to_string());
            continue;
        }
        if t.is_empty() {
            if m.items.is_empty() && m.doc.is_empty() && !pending.is_empty() {
                m.doc = std::mem::take(&mut pending);
            }
            continue;
        }
        if t.starts_with('#') || t.starts_with('@') {
            continue;
        }
        if !indented {
            owner = None;
            let rest = t.strip_prefix("ref ").unwrap_or(t);
            let (kind, name, sig) = if let Some(r) = rest.strip_prefix("fn ") {
                let sig = strip_comment(t).trim_end_matches(':').to_string();
                (Kind::Fn, ident(r), sig)
            } else if let Some(r) = rest.strip_prefix("const ") {
                (Kind::Const, ident(r), strip_comment(t).to_string())
            } else if let Some(r) = ["struct ", "enum ", "trait "]
                .iter()
                .find_map(|k| rest.strip_prefix(k))
            {
                (Kind::Type, ident(r), strip_comment(t).to_string())
            } else if let Some(r) = rest.strip_prefix("impl ") {
                owner = Some(ident(r));
                pending.clear();
                continue;
            } else {
                pending.clear();
                continue;
            };
            m.items.push(Item {
                kind,
                name: display_name(module, &name),
                sig: sig.replace(&name, &display_name(module, &name)),
                doc: std::mem::take(&mut pending),
            });
        } else if line.starts_with("    ") && !line.starts_with("     ") {
            if let (Some(o), Some(r)) = (&owner, t.strip_prefix("fn ")) {
                m.items.push(Item {
                    kind: Kind::Method,
                    name: format!("{o}.{}", ident(r)),
                    sig: strip_comment(t).trim_end_matches(':').to_string(),
                    doc: std::mem::take(&mut pending),
                });
            } else if let Some(last) = m.items.last_mut() {
                // member of the struct/enum/trait just declared (fn bodies are indented too: skip those)
                if last.kind == Kind::Type && owner.is_none() {
                    last.sig.push_str("\n    ");
                    last.sig.push_str(strip_comment(t).trim());
                }
            }
        }
    }
    if m.items.is_empty() && m.doc.is_empty() {
        m.doc = pending; // a file that holds only its description (std/thread.dg)
    }
    m
}

pub fn modules() -> Vec<Module> {
    SOURCES.iter().map(|(n, s)| parse(n, s)).collect()
}

fn title(m: &Module) -> String {
    if m.name == "prelude" {
        "std.prelude (luôn được nạp)".to_string()
    } else {
        format!("std.{}", m.name)
    }
}

pub fn render_module(m: &Module) -> String {
    let mut out = format!("# {}\n\n", title(m));
    if m.name != "prelude" {
        let _ = writeln!(out, "Dùng bằng `import std.{}`.\n", m.name);
    }
    if !m.doc.is_empty() {
        out.push_str(&m.doc.join("\n"));
        out.push_str("\n\n");
    }
    for (kind, heading) in [
        (Kind::Const, "Hằng"),
        (Kind::Type, "Kiểu"),
        (Kind::Fn, "Hàm"),
        (Kind::Method, "Phương thức"),
    ] {
        let items: Vec<&Item> = m
            .items
            .iter()
            .filter(|i| i.kind == kind && i.is_listed())
            .collect();
        if items.is_empty() {
            continue;
        }
        let _ = writeln!(out, "## {heading}\n");
        for i in items {
            let _ = writeln!(out, "### `{}`\n\n```dg\n{}\n```\n", i.name, i.sig);
            if !i.doc.is_empty() {
                out.push_str(&i.doc.join("\n"));
                out.push_str("\n\n");
            }
        }
    }
    out.truncate(out.trim_end().len());
    out.push('\n');
    out
}

pub fn render_index(mods: &[Module]) -> String {
    let mut out = String::from(
        "# Thư viện chuẩn Dungeon\n\n\
         Trang này do `dg doc` sinh từ các comment `##` trong `crates/dg-front/std/*.dg`. \
         Hướng dẫn: [Học Dungeon trong 30 phút](../docs/hoc-dungeon/README.md).\n\n\
         | Module | Mô tả |\n| --- | --- |\n",
    );
    for m in mods {
        let _ = writeln!(
            out,
            "| [{}]({}.md) | {} |",
            title(m),
            m.name,
            m.doc.join(" ")
        );
    }
    out.push_str(
        "\nMethod của `int`, `float`, `char`, `str`, `list`, `dict`, `ptr` mà trình biên dịch \
         biết sẵn (`len`, `push`, `slice`, `to_int`, ...) được liệt kê trong DESIGN.md, \
         mục \"Hàm và method có sẵn\"; method viết bằng Dungeon nằm ở trang prelude.\n",
    );
    out
}

pub fn run(args: &[String]) -> Result<(), String> {
    let mut out_dir = "dg-doc".to_string();
    let mut it = args.iter();
    while let Some(a) = it.next() {
        match a.as_str() {
            "--out" => out_dir = it.next().ok_or("--out cần một thư mục")?.clone(),
            s => {
                return Err(format!(
                    "tùy chọn không hợp lệ: `{s}`\ncách dùng: dg doc [--out thư mục]"
                ))
            }
        }
    }
    let dir = Path::new(&out_dir);
    std::fs::create_dir_all(dir).map_err(|e| format!("không tạo được `{out_dir}`: {e}"))?;
    let mods = modules();
    let mut files: Vec<(String, String)> = mods
        .iter()
        .map(|m| (format!("{}.md", m.name), render_module(m)))
        .collect();
    files.push(("index.md".into(), render_index(&mods)));
    for (name, text) in &files {
        let p = dir.join(name);
        std::fs::write(&p, text).map_err(|e| format!("không ghi được `{}`: {e}", p.display()))?;
        println!("{}", p.display());
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_std_item_has_a_doc_comment() {
        let mut missing = vec![];
        for m in modules() {
            for i in m.items.iter().filter(|i| !i.is_raw()) {
                if i.doc.iter().all(|l| l.trim().is_empty()) {
                    missing.push(format!("std.{}: {}", m.name, i.name));
                }
            }
        }
        assert!(missing.is_empty(), "thiếu comment `##`: {missing:#?}");
    }

    #[test]
    fn every_module_has_a_description() {
        for m in modules() {
            assert!(!m.doc.is_empty(), "std.{} thiếu mô tả đầu file", m.name);
        }
    }

    #[test]
    fn parse_basics() {
        let src = "## mô tả\n\n## tổng\n@extern(\"x\")\nfn add(a: int, b: int) -> int   # ghi chú\n\n## kiểu\nstruct P:\n    x: int\n\nimpl P:\n    ## dịch\n    fn shift(inout self):\n        self.x += 1\n";
        let m = parse("t", src);
        assert_eq!(m.doc, ["mô tả"]);
        assert_eq!(m.items.len(), 3);
        assert_eq!(m.items[0].sig, "fn add(a: int, b: int) -> int");
        assert_eq!(m.items[1].sig, "struct P:\n    x: int");
        assert_eq!(m.items[2].name, "P.shift");
        assert_eq!(m.items[2].doc, ["dịch"]);
    }

    #[test]
    fn prelude_methods_are_named_like_calls() {
        let m = parse(
            "prelude",
            "## x\n\n## tìm\nfn __str_find(s: str, n: str) -> int:\n    return 0\n",
        );
        assert_eq!(m.items[0].name, "str.find");
        assert_eq!(m.items[0].sig, "fn str.find(s: str, n: str) -> int");
    }
}
