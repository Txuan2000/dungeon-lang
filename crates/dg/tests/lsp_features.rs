//! `dg lsp` over stdio, Phase-5 features: member completion, find references, rename and
//! go-to-definition across modules and into std. Each test works in its own temp project.

use serde_json::{json, Value};
use std::io::{BufRead, BufReader, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, ChildStdout, Command, Stdio};

const UTIL: &str = "struct Pair:
    left: int
    right: int

fn twice(n: int) -> int:
    return n * 2

fn make(n: int) -> Pair:
    return Pair(left=n, right=twice(n))
";

const MAIN: &str = "import util
import std.math

struct Point:
    x: int
    y: int

trait Area:
    fn area(self) -> int

trait Scale[T]:
    fn scale(self, k: T) -> int

impl Point:
    fn sum(self) -> int:
        return self.x + self.y

impl Area for Point:
    fn area(self) -> int:
        return self.x * self.y

impl Scale[int] for Point:
    fn scale(self, k: int) -> int:
        return self.x * k

fn main():
    let p = Point(x=1, y=2)
    let name = \"dung\"
    let xs = [1, 2, 3]
    let q = util.make(p.sum())
    print(p.sum())
    print(name.len())
    print(xs.len())
    print(util.twice(q.left))
    print(name.replace(\"d\", \"D\"))
    print(math.sin(1.0))
";

struct Lsp {
    child: Child,
    tx: ChildStdin,
    rx: BufReader<ChildStdout>,
    next_id: u64,
    dir: PathBuf,
}

fn send(w: &mut impl Write, v: Value) {
    let s = v.to_string();
    write!(w, "Content-Length: {}\r\n\r\n{s}", s.len()).unwrap();
    w.flush().unwrap();
}

fn read(r: &mut impl BufRead) -> Value {
    let mut len = 0;
    loop {
        let mut line = String::new();
        assert!(r.read_line(&mut line).unwrap() > 0, "server closed");
        match line.trim().strip_prefix("Content-Length: ") {
            Some(n) => len = n.parse().unwrap(),
            None if line.trim().is_empty() => break,
            None => {}
        }
    }
    let mut buf = vec![0; len];
    r.read_exact(&mut buf).unwrap();
    serde_json::from_slice(&buf).unwrap()
}

/// `file:///d:/x/a.dg` -> `d:/x/a.dg`, `file:///home/x/a.dg` -> `/home/x/a.dg` (std-src paths are plain).
fn path_of(uri: &str) -> String {
    let p = uri.strip_prefix("file://").unwrap_or(uri);
    let drive = p.len() > 2 && p.as_bytes()[0] == b'/' && p.as_bytes()[2] == b':';
    if drive {
        p[1..].to_string()
    } else {
        p.to_string()
    }
}

fn uri_of(path: &Path) -> String {
    let p = path.to_string_lossy().replace('\\', "/");
    if p.starts_with('/') {
        format!("file://{p}")
    } else {
        format!("file:///{p}")
    }
}

/// `text` with the cursor marker `|` removed, and the cursor's (line, character).
fn cursor(text: &str) -> (String, u32, u32) {
    let at = text.find('|').expect("cursor marker");
    let before = &text[..at];
    let line = before.matches('\n').count() as u32;
    let col = before.rsplit('\n').next().unwrap().chars().count() as u32;
    (text.replacen('|', "", 1), line, col)
}

/// (line, character) of the `nth` (0-based) occurrence of `needle` plus `shift` characters.
fn find(text: &str, needle: &str, nth: usize, shift: usize) -> (u32, u32) {
    let at = text.match_indices(needle).nth(nth).expect("needle").0 + shift;
    let before = &text[..at];
    (
        before.matches('\n').count() as u32,
        before.rsplit('\n').next().unwrap().chars().count() as u32,
    )
}

impl Lsp {
    /// A project in a fresh temp dir (`files`: relative path, text); `HOME` is a sibling dir so
    /// the std cache stays out of the real home.
    fn start(name: &str, files: &[(&str, &str)]) -> Lsp {
        let dir =
            std::path::Path::new(env!("CARGO_TARGET_TMPDIR")).join(format!("lsp-features-{name}"));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        for (rel, text) in files {
            let path = dir.join(rel);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, text).unwrap();
        }
        let home = dir.join("home");
        std::fs::create_dir_all(&home).unwrap();
        let mut child = Command::new(env!("CARGO_BIN_EXE_dg"))
            .arg("lsp")
            .current_dir(&dir)
            .env("HOME", &home)
            .env("USERPROFILE", &home)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .expect("spawn dg lsp");
        let tx = child.stdin.take().unwrap();
        let rx = BufReader::new(child.stdout.take().unwrap());
        let mut lsp = Lsp {
            child,
            tx,
            rx,
            next_id: 1,
            dir,
        };
        let edits = json!({"documentChanges":true,"resourceOperations":["rename"]});
        let init = lsp.request(
            "initialize",
            json!({"capabilities":{"workspace":{"workspaceEdit":edits}}}),
        );
        let caps = &init["result"]["capabilities"];
        assert_eq!(caps["referencesProvider"], true);
        assert_eq!(caps["documentFormattingProvider"], true);
        assert_eq!(caps["codeActionProvider"], true);
        assert_eq!(caps["inlayHintProvider"], true);
        assert_eq!(caps["renameProvider"]["prepareProvider"], true);
        send(
            &mut lsp.tx,
            json!({"jsonrpc":"2.0","method":"initialized","params":{}}),
        );
        lsp
    }

    fn path(&self, rel: &str) -> PathBuf {
        self.dir.join(rel)
    }

    fn uri(&self, rel: &str) -> String {
        uri_of(&self.path(rel))
    }

    fn request(&mut self, method: &str, params: Value) -> Value {
        let id = self.next_id;
        self.next_id += 1;
        send(
            &mut self.tx,
            json!({"jsonrpc":"2.0","id":id,"method":method,"params":params}),
        );
        loop {
            let m = read(&mut self.rx);
            if m["id"] == id {
                return m;
            }
        }
    }

    fn open(&mut self, rel: &str, text: &str) {
        let uri = self.uri(rel);
        send(
            &mut self.tx,
            json!({"jsonrpc":"2.0","method":"textDocument/didOpen","params":{"textDocument":{"uri":uri,"languageId":"dg","version":1,"text":text}}}),
        );
    }

    fn change(&mut self, rel: &str, text: &str) {
        let uri = self.uri(rel);
        send(
            &mut self.tx,
            json!({"jsonrpc":"2.0","method":"textDocument/didChange","params":{"textDocument":{"uri":uri,"version":2},"contentChanges":[{"text":text}]}}),
        );
    }

    fn at(&mut self, method: &str, rel: &str, (line, ch): (u32, u32), extra: Value) -> Value {
        let mut params =
            json!({"textDocument":{"uri":self.uri(rel)},"position":{"line":line,"character":ch}});
        for (k, v) in extra.as_object().unwrap() {
            params[k] = v.clone();
        }
        self.request(method, params)
    }

    fn complete(&mut self, rel: &str, marked: &str) -> Vec<(String, String)> {
        let (text, line, ch) = cursor(marked);
        self.change(rel, &text);
        let r = self.at("textDocument/completion", rel, (line, ch), json!({}));
        r["result"]
            .as_array()
            .unwrap_or_else(|| panic!("completion: {r}"))
            .iter()
            .map(|i| {
                (
                    i["label"].as_str().unwrap().to_string(),
                    i["detail"].as_str().unwrap_or("").to_string(),
                )
            })
            .collect()
    }

    fn finish(mut self) {
        let id = self.next_id;
        send(
            &mut self.tx,
            json!({"jsonrpc":"2.0","id":id,"method":"shutdown"}),
        );
        read(&mut self.rx);
        send(&mut self.tx, json!({"jsonrpc":"2.0","method":"exit"}));
        assert!(self.child.wait().unwrap().success());
    }
}

fn detail<'a>(items: &'a [(String, String)], label: &str) -> &'a str {
    &items
        .iter()
        .find(|(l, _)| l == label)
        .unwrap_or_else(|| panic!("no `{label}` in {items:?}"))
        .1
}

fn file_name(uri: &str) -> &str {
    uri.rsplit('/').next().unwrap()
}

#[test]
fn member_completion_struct_str_list_module() {
    let mut lsp = Lsp::start("complete", &[("main.dg", MAIN), ("util.dg", UTIL)]);
    lsp.open("main.dg", MAIN);
    let with = |line: &str| MAIN.replacen("    print(name.len())\n", &format!("    {line}\n"), 1);

    // struct: fields, inherent method, trait method, generic-trait method
    let items = lsp.complete("main.dg", &with("p.|"));
    assert_eq!(detail(&items, "x"), "field x: int");
    assert_eq!(detail(&items, "y"), "field y: int");
    assert!(detail(&items, "sum").contains("sum") && detail(&items, "sum").contains("-> int"));
    assert!(detail(&items, "area").contains("area"));
    assert!(detail(&items, "scale").contains("k: int"));
    assert!(!items.iter().any(|(l, _)| l == "len"), "{items:?}");

    // a partly typed name keeps working
    let items = lsp.complete("main.dg", &with("p.su|"));
    assert!(items.iter().any(|(l, _)| l == "sum"));

    // str
    let items = lsp.complete("main.dg", &with("name.|"));
    assert!(detail(&items, "len").starts_with("str.len("), "{items:?}");
    assert!(detail(&items, "trim").contains("-> str"));
    assert!(detail(&items, "replace").contains("old: str"));
    assert!(!items.iter().any(|(l, _)| l == "push"));

    // list
    let items = lsp.complete("main.dg", &with("xs.|"));
    assert!(detail(&items, "push").starts_with("list[int].push("));
    assert!(detail(&items, "len").contains("-> int"));
    assert!(items.iter().any(|(l, _)| l == "map"));

    // user module and std module
    let items = lsp.complete("main.dg", &with("util.|"));
    assert!(detail(&items, "twice").contains("n: int"));
    assert!(detail(&items, "make").contains("Pair"));
    assert!(detail(&items, "Pair").starts_with("struct"));
    let items = lsp.complete("main.dg", &with("math.|"));
    assert!(detail(&items, "sin").contains("x: float"));
    assert!(items.iter().any(|(l, _)| l == "PI"));

    // chained receiver: the field of a value returned by a module function
    let items = lsp.complete("main.dg", &with("q.|"));
    assert_eq!(detail(&items, "left"), "field left: int");
    lsp.finish();
}

const TYPING: &str = "import std.math
import util

struct Point:
    x: int

fn half(n: int) -> int:
    requires n > 0
    return n / 2

fn main():
    let total = 3
    let p = Point(x=1)
    for item in [1, 2]:
        let inner = item
    |
";

fn labels(lsp: &mut Lsp, marked: &str) -> Vec<String> {
    let items = lsp.complete("main.dg", marked);
    items.into_iter().map(|(label, _)| label).collect()
}

#[test]
fn completion_offers_names_in_scope_even_in_an_unfinished_line() {
    let mut lsp = Lsp::start("typing", &[("main.dg", ""), ("util.dg", UTIL)]);
    lsp.open("main.dg", "");
    let unfinished = [
        "|",
        "to|",
        "let q = |",
        "let q = total + |",
        "print(|",
        "print(f\"{|}\")",
        "if |",
        "for i in |",
        "let q = [1, half(|",
        "|\n    let broken = \n    ((",
    ];
    for line in unfinished {
        let found = labels(&mut lsp, &TYPING.replace('|', line));
        for name in [
            "total", "p", "half", "Point", "math", "util", "print", "match",
        ] {
            assert!(found.iter().any(|l| l == name), "`{line}`: no {name}");
        }
        for name in ["item", "inner", "n", "__dg__"] {
            assert!(!found.iter().any(|l| l == name), "`{line}`: {name}");
        }
    }
    let items = lsp.complete("main.dg", &TYPING.replace('|', "let q = |"));
    assert_eq!(detail(&items, "total"), "let total: int");
    let found = labels(&mut lsp, &TYPING.replace('|', "").replace("= item", "= |"));
    assert!(found.contains(&"item".to_string()));
    let found = labels(&mut lsp, &TYPING.replace('|', "").replace("n > 0", "|"));
    assert!(found.contains(&"n".to_string()));
    lsp.finish();
}

#[test]
fn completion_offers_attributes_modules_and_contract_words() {
    let mut lsp = Lsp::start("context", &[("main.dg", ""), ("util.dg", UTIL)]);
    lsp.open("main.dg", "");
    let main = "fn main():\n    print(1)\n";
    let found = labels(&mut lsp, &format!("@no|\n{main}"));
    assert_eq!(
        found,
        ["safe", "test", "unchecked", "no_panic", "export_python"]
    );
    let found = labels(&mut lsp, &format!("import std.|\n{main}"));
    assert!(found.contains(&"json".to_string()) && !found.contains(&"prelude".to_string()));
    let found = labels(&mut lsp, &format!("import |\n{main}"));
    assert!(found.contains(&"util".to_string()) && found.contains(&"std".to_string()));
    assert!(found.contains(&"c".to_string()) && found.contains(&"cpp".to_string()));
    assert!(!found.contains(&"main".to_string()));
    let found = labels(&mut lsp, "fn f(n: int) -> int:\n    re|\n    return n\n");
    assert!(found.contains(&"requires".to_string()));
    lsp.finish();
}

#[test]
fn members_are_exact_when_the_document_does_not_parse() {
    let mut lsp = Lsp::start("fallback", &[("main.dg", "fn main():\n    print(1)\n")]);
    lsp.open("main.dg", "fn main():\n    print(1)\n");
    let mut found = |line: &str| {
        let text = format!("fn main():\n    let s = \"x\"\n    {line}\n    ((\n");
        labels(&mut lsp, &text)
    };
    assert!(found("s.|").contains(&"trim".to_string()));
    assert!(!found("s.|").contains(&"push".to_string()));
    assert!(found("print(s.|").contains(&"trim".to_string()));
    assert!(found("let t = s.trim().|").contains(&"trim".to_string()));
    lsp.finish();
}

fn locations(response: &Value) -> Vec<(String, u64, u64)> {
    let mut out: Vec<_> = response["result"]
        .as_array()
        .unwrap_or_else(|| panic!("references: {response}"))
        .iter()
        .map(|l| {
            (
                file_name(l["uri"].as_str().unwrap()).to_string(),
                l["range"]["start"]["line"].as_u64().unwrap(),
                l["range"]["start"]["character"].as_u64().unwrap(),
            )
        })
        .collect();
    out.sort();
    out
}

#[test]
fn references_across_two_files() {
    let mut lsp = Lsp::start("refs", &[("main.dg", MAIN), ("util.dg", UTIL)]);
    lsp.open("main.dg", MAIN);
    let ctx = json!({"context":{"includeDeclaration":true}});

    // function used in both files, asked from the use in main
    let at = find(MAIN, "util.twice", 0, "util.".len());
    let r = locations(&lsp.at("textDocument/references", "main.dg", at, ctx.clone()));
    assert_eq!(
        r,
        vec![
            ("main.dg".into(), 33, 15),
            ("util.dg".into(), 4, 3),
            ("util.dg".into(), 8, 30)
        ],
        "twice"
    );
    // without the declaration
    let r = locations(&lsp.at(
        "textDocument/references",
        "main.dg",
        at,
        json!({"context":{"includeDeclaration":false}}),
    ));
    assert_eq!(r.len(), 2, "{r:?}");

    // field: declaration, named argument in util, reads in main
    let at = find(MAIN, "q.left", 0, 2);
    let r = locations(&lsp.at("textDocument/references", "main.dg", at, ctx.clone()));
    assert_eq!(
        r,
        vec![
            ("main.dg".into(), 33, 23),
            ("util.dg".into(), 1, 4),
            ("util.dg".into(), 8, 16)
        ],
        "left"
    );

    // method: declaration + two calls
    let at = find(MAIN, "p.sum()", 0, 2);
    let r = locations(&lsp.at("textDocument/references", "main.dg", at, ctx.clone()));
    assert_eq!(
        r,
        vec![
            ("main.dg".into(), 14, 7),
            ("main.dg".into(), 29, 24),
            ("main.dg".into(), 30, 12)
        ],
        "sum"
    );

    // struct: type uses, constructor, impl headers; the type declared in another file
    let at = find(MAIN, "struct Point", 0, "struct ".len());
    let r = locations(&lsp.at("textDocument/references", "main.dg", at, ctx.clone()));
    assert_eq!(r.len(), 5, "Point: {r:?}"); // decl, impl x3, constructor
    lsp.open("util.dg", UTIL);
    let at = find(UTIL, "struct Pair", 0, "struct ".len());
    let r = locations(&lsp.at("textDocument/references", "util.dg", at, ctx.clone()));
    assert!(r.iter().any(|(f, _, _)| f == "util.dg"), "{r:?}");
    assert_eq!(r.len(), 3, "Pair: {r:?}"); // decl, return type, constructor

    // a local and its uses
    let at = find(MAIN, "let name", 0, "let ".len());
    let r = locations(&lsp.at("textDocument/references", "main.dg", at, ctx.clone()));
    assert_eq!(r.len(), 3, "name: {r:?}"); // decl + len() + replace()

    // std symbols: only the project's own uses, never std locations
    let at = find(MAIN, "math.sin", 0, "math.".len());
    let r = locations(&lsp.at("textDocument/references", "main.dg", at, ctx));
    assert!(r.iter().all(|(f, _, _)| f == "main.dg"), "{r:?}");
    lsp.finish();
}

fn edits(response: &Value) -> Vec<(String, u64, u64, String)> {
    let changes = response["result"]["changes"]
        .as_object()
        .unwrap_or_else(|| panic!("rename: {response}"));
    let mut out = vec![];
    for (uri, list) in changes {
        for e in list.as_array().unwrap() {
            out.push((
                file_name(uri).to_string(),
                e["range"]["start"]["line"].as_u64().unwrap(),
                e["range"]["start"]["character"].as_u64().unwrap(),
                e["newText"].as_str().unwrap().to_string(),
            ));
        }
    }
    out.sort();
    out
}

fn refusal(response: &Value) -> String {
    assert!(
        response["result"].is_null(),
        "expected a refusal: {response}"
    );
    response["error"]["message"].as_str().unwrap().to_string()
}

#[test]
fn rename_across_two_files_and_refusals() {
    let mut lsp = Lsp::start("rename", &[("main.dg", MAIN), ("util.dg", UTIL)]);
    lsp.open("main.dg", MAIN);
    let rename = |lsp: &mut Lsp, at: (u32, u32), name: &str| {
        lsp.at(
            "textDocument/rename",
            "main.dg",
            at,
            json!({ "newName": name }),
        )
    };

    // function: declaration and call in util.dg, call in main.dg
    let at = find(MAIN, "util.twice", 0, "util.".len());
    let r = rename(&mut lsp, at, "double");
    assert_eq!(
        edits(&r),
        vec![
            ("main.dg".into(), 33, 15, "double".into()),
            ("util.dg".into(), 4, 3, "double".into()),
            ("util.dg".into(), 8, 30, "double".into())
        ]
    );

    // prepareRename gives the identifier's range
    let p = lsp.at("textDocument/prepareRename", "main.dg", at, json!({}));
    assert_eq!(p["result"]["placeholder"], "twice");
    assert_eq!(p["result"]["range"]["start"]["character"], 15);
    assert_eq!(p["result"]["range"]["end"]["character"], 20);

    // field: declaration, named argument, read
    let at = find(MAIN, "q.left", 0, 2);
    let r = rename(&mut lsp, at, "first");
    assert_eq!(
        edits(&r),
        vec![
            ("main.dg".into(), 33, 23, "first".into()),
            ("util.dg".into(), 1, 4, "first".into()),
            ("util.dg".into(), 8, 16, "first".into())
        ]
    );

    // struct: every type use, constructor and impl header
    let at = find(MAIN, "struct Point", 0, "struct ".len());
    let e = edits(&rename(&mut lsp, at, "Vec2"));
    assert_eq!(e.len(), 5, "{e:?}");
    assert!(e.iter().all(|(f, _, _, n)| f == "main.dg" && n == "Vec2"));

    // local variable
    let at = find(MAIN, "let name", 0, "let ".len());
    let e = edits(&rename(&mut lsp, at, "title"));
    assert_eq!(e.len(), 3, "{e:?}");

    // refusals
    let at = find(MAIN, "print(p.sum", 0, 2);
    let m = refusal(&rename(&mut lsp, at, "show"));
    assert!(m.contains("dựng sẵn"), "{m}");
    let at = find(MAIN, "fn main", 0, 1);
    let m = refusal(&rename(&mut lsp, at, "start"));
    assert!(m.contains("từ khóa"), "{m}");
    let at = find(MAIN, "math.sin", 0, "math.".len());
    let m = refusal(&rename(&mut lsp, at, "sine"));
    assert!(m.contains("thư viện chuẩn"), "{m}");
    let at = find(MAIN, "name.replace", 0, "name.".len());
    let m = refusal(&rename(&mut lsp, at, "substitute"));
    assert!(m.contains("thư viện chuẩn"), "{m}");
    let at = find(MAIN, "let name", 0, "let ".len());
    let m = refusal(&rename(&mut lsp, at, "1x"));
    assert!(m.contains("không phải tên hợp lệ"), "{m}");
    let m = refusal(&rename(&mut lsp, at, "while"));
    assert!(m.contains("từ khóa"), "{m}");
    let m = refusal(&rename(&mut lsp, at, "xs"));
    assert!(m.contains("đã được dùng"), "{m}");
    // the field `left` -> `right` clashes inside Pair
    let at = find(MAIN, "q.left", 0, 2);
    let m = refusal(&rename(&mut lsp, at, "right"));
    assert!(m.contains("đã được dùng"), "{m}");
    // a function onto another function of its module
    let at = find(MAIN, "util.twice", 0, "util.".len());
    let m = refusal(&rename(&mut lsp, at, "make"));
    assert!(m.contains("đã được dùng"), "{m}");
    let at = find(MAIN, "fn area(self) -> int:\n        return", 0, 3);
    let e = edits(&rename(&mut lsp, at, "surface"));
    assert_eq!(e.len(), 2, "{e:?}");
    // nothing under the cursor
    let m = refusal(&rename(&mut lsp, (1, 0), "x"));
    assert!(!m.is_empty());
    lsp.finish();
}

#[test]
fn definition_in_another_module_and_into_std() {
    let mut lsp = Lsp::start("definition", &[("main.dg", MAIN), ("util.dg", UTIL)]);
    lsp.open("main.dg", MAIN);
    let def = |lsp: &mut Lsp, at: (u32, u32)| {
        let r = lsp.at("textDocument/definition", "main.dg", at, json!({}));
        let loc = if r["result"].is_array() {
            r["result"][0].clone()
        } else {
            r["result"].clone()
        };
        assert!(loc.is_object(), "no definition: {r}");
        (
            loc["uri"].as_str().unwrap().to_string(),
            loc["range"]["start"]["line"].as_u64().unwrap(),
            loc["range"]["start"]["character"].as_u64().unwrap(),
        )
    };

    // function of a user module
    let (uri, line, ch) = def(&mut lsp, find(MAIN, "util.twice", 0, "util.".len() + 1));
    assert_eq!(file_name(&uri), "util.dg");
    assert_eq!((line, ch), (4, 3));
    // field of a struct declared in the module
    let (uri, line, ch) = def(&mut lsp, find(MAIN, "q.left", 0, 2));
    assert_eq!((file_name(&uri), line, ch), ("util.dg", 1, 4));
    // `import util`
    let (uri, ..) = def(&mut lsp, (0, 8));
    assert_eq!(file_name(&uri), "util.dg");
    // same-file method and local
    let (uri, line, _) = def(&mut lsp, find(MAIN, "p.sum()", 0, 2));
    assert_eq!((file_name(&uri), line), ("main.dg", 14));
    let (_, line, ch) = def(&mut lsp, find(MAIN, "print(xs.len", 0, 8));
    assert_eq!((line, ch), (28, 8));

    // std: a module function, and a method written in the prelude
    let (uri, line, ch) = def(&mut lsp, find(MAIN, "math.sin", 0, "math.".len()));
    assert_eq!(file_name(&uri), "math.dg");
    let text = std::fs::read_to_string(path_of(&uri)).unwrap();
    assert!(
        text.lines().nth(line as usize).unwrap()[ch as usize..].starts_with("sin"),
        "{line}:{ch}"
    );
    assert!(uri.contains("std-src"), "{uri}");
    let (uri, line, _) = def(&mut lsp, find(MAIN, "name.replace", 0, "name.".len()));
    assert_eq!(file_name(&uri), "prelude.dg");
    let text = std::fs::read_to_string(path_of(&uri)).unwrap();
    assert!(text
        .lines()
        .nth(line as usize)
        .unwrap()
        .contains("__str_replace"));
    // read-only
    let file = lsp.dir.join("home/.dg/std-src");
    assert!(file.is_dir());
    lsp.finish();
}

#[test]
fn project_layout_with_src_dir() {
    // modules resolve from `src/` of the nearest dg.toml, also for files in sub folders
    let main = "import util\n\nfn main():\n    print(util.twice(2))\n";
    let mut lsp = Lsp::start(
        "layout",
        &[
            ("dg.toml", "[package]\nname = \"p\"\nversion = \"0.1.0\"\n"),
            ("src/main.dg", main),
            ("src/util.dg", UTIL),
        ],
    );
    lsp.open("src/main.dg", main);
    let at = find(main, "util.twice", 0, 6);
    let r = locations(&lsp.at(
        "textDocument/references",
        "src/main.dg",
        at,
        json!({"context":{"includeDeclaration":true}}),
    ));
    assert_eq!(r.len(), 3, "{r:?}");
    lsp.finish();
}

#[test]
fn rename_enum_variant_param_and_fstring_local() {
    let src = "enum Shape:
    Circle(float)
    Rect(float, float)

fn area(s: Shape) -> float:
    match s:
        Circle(r) => return r
        Rect(w, h) => return w * h

fn main():
    let c = Shape.Circle(1.0)
    let label = \"a\"
    print(f\"{label} {area(c)}\")
    print(area(Shape.Rect(1.0, 2.0)))
";
    let mut lsp = Lsp::start("enum", &[("main.dg", src)]);
    lsp.open("main.dg", src);
    let rename = |lsp: &mut Lsp, at: (u32, u32), name: &str| {
        edits(&lsp.at(
            "textDocument/rename",
            "main.dg",
            at,
            json!({ "newName": name }),
        ))
    };
    // variant: declaration, pattern, qualified construction
    let e = rename(&mut lsp, find(src, "Circle(float)", 0, 1), "Disc");
    assert_eq!(e.len(), 3, "{e:?}");
    // enum: declaration, parameter type, two `Shape.` prefixes
    let e = rename(&mut lsp, find(src, "enum Shape", 0, 6), "Form");
    assert_eq!(e.len(), 4, "{e:?}");
    // local used only inside an f-string
    let e = rename(&mut lsp, find(src, "let label", 0, 5), "text");
    assert_eq!(e.len(), 2, "{e:?}");
    // parameter
    let e = rename(&mut lsp, find(src, "(s: Shape)", 0, 1), "shape");
    assert_eq!(e.len(), 2, "{e:?}");
    lsp.finish();
}

// ---- formatting and code actions ----

/// Diagnostics the server publishes for the document just opened (call right after `open`).
fn published(lsp: &mut Lsp, rel: &str) -> Vec<Value> {
    let uri = lsp.uri(rel);
    loop {
        let m = read(&mut lsp.rx);
        if m["method"] == "textDocument/publishDiagnostics" && m["params"]["uri"] == uri {
            return m["params"]["diagnostics"].as_array().unwrap().clone();
        }
    }
}

fn offset_at(text: &str, line: u64, ch: u64) -> usize {
    let mut off = 0;
    for _ in 0..line {
        off += text[off..].find('\n').unwrap() + 1;
    }
    off + text[off..]
        .chars()
        .take(ch as usize)
        .map(char::len_utf8)
        .sum::<usize>()
}

/// Applies a WorkspaceEdit's edits (for the one document) to `text`.
fn apply(text: &str, action: &Value) -> String {
    let mut edits: Vec<Value> = action["edit"]["changes"]
        .as_object()
        .unwrap()
        .values()
        .next()
        .unwrap()
        .as_array()
        .unwrap()
        .clone();
    let key = |e: &Value| {
        let p = &e["range"]["start"];
        (
            p["line"].as_u64().unwrap(),
            p["character"].as_u64().unwrap(),
        )
    };
    edits.sort_by_key(|e| std::cmp::Reverse(key(e)));
    let mut out = text.to_string();
    for e in edits {
        let (s, t) = (&e["range"]["start"], &e["range"]["end"]);
        let a = offset_at(
            &out,
            s["line"].as_u64().unwrap(),
            s["character"].as_u64().unwrap(),
        );
        let b = offset_at(
            &out,
            t["line"].as_u64().unwrap(),
            t["character"].as_u64().unwrap(),
        );
        out.replace_range(a..b, e["newText"].as_str().unwrap());
    }
    out
}

/// (title, fixed text) for every quick fix offered for the diagnostics of `text`.
fn fixes(name: &str, text: &str) -> Vec<(String, String)> {
    let mut lsp = Lsp::start(name, &[("a.dg", text)]);
    lsp.open("a.dg", text);
    let diags = published(&mut lsp, "a.dg");
    assert!(!diags.is_empty(), "no diagnostics for {text}");
    let range = diags[0]["range"].clone();
    let r = lsp.request(
        "textDocument/codeAction",
        json!({"textDocument":{"uri":lsp.uri("a.dg")},"range":range,"context":{"diagnostics":diags}}),
    );
    let out = r["result"]
        .as_array()
        .unwrap()
        .iter()
        .map(|a| {
            assert_eq!(a["kind"], "quickfix");
            (a["title"].as_str().unwrap().to_string(), apply(text, a))
        })
        .collect();
    lsp.finish();
    out
}

#[test]
fn formatting_whole_document_and_refusing_broken_files() {
    let mut lsp = Lsp::start("fmt", &[("a.dg", "")]);
    let ugly = "fn main():\n  let x=1\n  print( x )\n";
    lsp.open("a.dg", ugly);
    let uri = lsp.uri("a.dg");
    let q = json!({"textDocument":{"uri":uri},"options":{"tabSize":4,"insertSpaces":true}});
    let r = lsp.request("textDocument/formatting", q.clone());
    let e = &r["result"][0];
    assert_eq!(e["newText"], "fn main():\n    let x = 1\n    print(x)\n");
    assert_eq!(e["range"]["start"], json!({"line":0,"character":0}));
    // already formatted: no edits
    lsp.change("a.dg", "fn main():\n    print(1)\n");
    assert_eq!(
        lsp.request("textDocument/formatting", q.clone())["result"],
        json!([])
    );
    // does not parse: no edits, no error
    lsp.change("a.dg", "fn main(:\n  let x=\n");
    let r = lsp.request("textDocument/formatting", q);
    assert_eq!(r["result"], json!([]), "{r}");
    lsp.finish();
}

#[test]
fn quick_fix_numeric_conversion() {
    let src = "fn main():\n    let a: i32 = 1\n    let b: int = a\n    print(b)\n";
    let f = fixes("conv", src);
    assert_eq!(f.len(), 1, "{f:?}");
    assert_eq!(f[0].1, src.replace("= a\n", "= a.to_int()\n"));
    // compound expression is parenthesized; target type picks the method
    let src = "fn main():\n    let a: i32 = 1\n    let c: u8 = a + a\n    print(c)\n";
    let f = fixes("conv2", src);
    assert_eq!(f[0].1, src.replace("= a + a", "= (a + a).to_u8()"));
    // not numeric: no fix
    let src = "fn main():\n    let s: str = 1\n    print(s)\n";
    let mut lsp = Lsp::start("conv3", &[("a.dg", src)]);
    lsp.open("a.dg", src);
    let diags = published(&mut lsp, "a.dg");
    let range = diags[0]["range"].clone();
    let r = lsp.request(
        "textDocument/codeAction",
        json!({"textDocument":{"uri":lsp.uri("a.dg")},"range":range,"context":{"diagnostics":diags}}),
    );
    assert_eq!(r["result"], json!([]), "{r}");
    lsp.finish();
}

#[test]
fn quick_fix_safe_and_unsafe_wrapping() {
    let src = "fn f():\n    unsafe:\n        print(1)\n\nfn main():\n    f()\n";
    let f = fixes("unsafe", src);
    assert_eq!(f.len(), 2, "{f:?}");
    let safe = f.iter().find(|(t, _)| t.contains("@safe")).unwrap();
    assert_eq!(safe.1, format!("@safe\n{src}"));
    let wrap = f.iter().find(|(t, _)| t.contains("unsafe:")).unwrap();
    assert_eq!(
        wrap.1,
        src.replace("    f()\n", "    unsafe:\n        f()\n")
    );
}

#[test]
fn quick_fix_missing_std_import() {
    let src = "fn main():\n    print(math.sin(1.0))\n";
    let f = fixes("imp", src);
    assert_eq!(f.len(), 1, "{f:?}");
    assert_eq!(f[0].1, format!("import std.math\n\n{src}"));
    // after the existing imports
    let src = "import std.io\n\nfn main():\n    print(math.sin(1.0))\n";
    let f = fixes("imp2", src);
    assert_eq!(
        f[0].1,
        src.replace("import std.io\n", "import std.io\nimport std.math\n")
    );
}

const TOOLS: &str = "import shapes.square
import std.math as m

trait Shape:
    fn area(self) -> int
    fn scale(self, k: int) -> int

impl Shape for square.Square:
    fn area(self) -> int:
        return self.side * self.side
    fn scale(self, k: int) -> int:
        return self.side * k

fn total[T: Shape](xs: list[T]) -> int:
    var sum = 0
    for x in xs:
        sum += x.area()
    return sum

fn main():
    let root = m.sin(4.0)
    print(total([square.Square(side=2)]), root)
    let make: fn(int) -> square.Square = fn(n): square.Square(side=n)
    print(make(3).side)
";
const SQUARE: &str = "struct Square:\n    side: int\n";
const OTHER: &str =
    "import shapes.square as sq\n\nfn unit() -> sq.Square:\n    return sq.Square(side=1)\n";

fn tools(name: &str) -> Lsp {
    let mut lsp = Lsp::start(
        name,
        &[
            ("dg.toml", "[package]\nname = \"tools\"\n"),
            ("src/main.dg", TOOLS),
            ("src/other.dg", OTHER),
            ("src/shapes/square.dg", SQUARE),
        ],
    );
    lsp.open("src/main.dg", TOOLS);
    lsp
}

fn rename_main(lsp: &mut Lsp, at: (u32, u32), name: &str) -> Value {
    let extra = json!({ "newName": name });
    lsp.at("textDocument/rename", "src/main.dg", at, extra)
}

#[test]
fn a_generic_body_knows_its_bounds() {
    let mut lsp = tools("bounds");
    let marked = TOOLS.replace("sum += x.area()", "sum += x.|");
    let items = lsp.complete("src/main.dg", &marked);
    assert_eq!(detail(&items, "area"), "Shape.area() -> int");
    assert_eq!(detail(&items, "scale"), "Shape.scale(k: int) -> int");
    assert!(!items.iter().any(|(l, _)| l == "side"), "{items:?}");
    lsp.change("src/main.dg", TOOLS);
    let at = find(TOOLS, "x.area", 0, 2);
    let e = edits(&rename_main(&mut lsp, at, "surface"));
    let lines: Vec<u64> = e.iter().map(|e| e.1).collect();
    assert_eq!(lines, [4, 8, 16], "{e:?}");
    lsp.finish();
}

#[test]
fn the_local_name_of_an_import_can_change() {
    let mut lsp = tools("alias");
    let at = find(TOOLS, "m.sin", 0, 0);
    let e = edits(&rename_main(&mut lsp, at, "maths"));
    let main = |l: u64, c: u64, t: &str| ("main.dg".to_string(), l, c, t.to_string());
    assert_eq!(e, [main(1, 19, "maths"), main(20, 15, "maths")]);
    let at = find(TOOLS, "square.Square(side=2)", 0, 0);
    let e = edits(&rename_main(&mut lsp, at, "sq"));
    assert_eq!(e[0], main(0, 20, " as sq"));
    assert_eq!(e.len(), 5, "{e:?}");
    let m = refusal(&rename_main(&mut lsp, at, "total"));
    assert!(m.contains("đã được dùng"), "{m}");
    lsp.finish();
}

#[test]
fn a_module_changes_with_its_file_and_every_import() {
    let mut lsp = tools("module");
    let at = find(TOOLS, "import shapes.square", 0, "import shapes.".len());
    let r = rename_main(&mut lsp, at, "quad");
    let ops = r["result"]["documentChanges"].as_array().unwrap();
    let moved = ops.last().unwrap();
    assert_eq!(moved["kind"], "rename");
    assert!(moved["oldUri"]
        .as_str()
        .unwrap()
        .ends_with("shapes/square.dg"));
    assert!(moved["newUri"]
        .as_str()
        .unwrap()
        .ends_with("shapes/quad.dg"));
    let count = |file: &str| {
        ops.iter()
            .filter(|o| {
                o["textDocument"]["uri"]
                    .as_str()
                    .unwrap_or("")
                    .ends_with(file)
            })
            .map(|o| o["edits"].as_array().unwrap().len())
            .sum::<usize>()
    };
    assert_eq!((count("main.dg"), count("other.dg")), (5, 1), "{r}");
    let at = find(TOOLS, "std.math", 0, 4);
    let m = refusal(&rename_main(&mut lsp, at, "maths"));
    assert!(m.contains("thư viện chuẩn"), "{m}");
    lsp.finish();
}

#[test]
fn inferred_types_are_shown_as_hints() {
    let mut lsp = tools("hints");
    let range = json!({"start":{"line":0,"character":0},"end":{"line":99,"character":0}});
    let uri = lsp.uri("src/main.dg");
    let params = json!({"textDocument":{"uri":uri},"range":range});
    let r = lsp.request("textDocument/inlayHint", params);
    let hints: Vec<(u64, String)> = r["result"]
        .as_array()
        .unwrap()
        .iter()
        .map(|h| {
            let line = h["position"]["line"].as_u64().unwrap();
            (line, h["label"].as_str().unwrap().to_string())
        })
        .collect();
    let want = [(14, ": int"), (15, ": T"), (20, ": float"), (22, ": int")];
    for (line, label) in want {
        assert!(hints.contains(&(line, label.to_string())), "{hints:?}");
    }
    assert_eq!(hints.len(), want.len(), "{hints:?}");
    lsp.finish();
}

#[test]
fn a_change_on_disk_or_in_another_file_is_seen_after_caching() {
    let mut lsp = tools("cache");
    let at = find(TOOLS, "square.Square(side=2)", 0, "square.".len());
    let extra = json!({"context":{"includeDeclaration":true}});
    let before = lsp.at("textDocument/references", "src/main.dg", at, extra.clone());
    let again = lsp.at("textDocument/references", "src/main.dg", at, extra.clone());
    assert_eq!(before["result"], again["result"]);
    std::fs::write(lsp.path("src/other.dg"), "fn none():\n    print(1)\n").unwrap();
    let after = lsp.at("textDocument/references", "src/main.dg", at, extra);
    let len = |v: &Value| v["result"].as_array().unwrap().len();
    assert_eq!(len(&before) - len(&after), 2, "{before} {after}");
    lsp.open("src/shapes/square.dg", "struct Box:\n    side: int\n");
    lsp.change("src/main.dg", TOOLS);
    let shown = published(&mut lsp, "src/main.dg");
    assert!(!shown.is_empty(), "unsaved text of an open module is used");
    lsp.finish();
}
