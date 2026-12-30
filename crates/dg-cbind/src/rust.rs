mod emit;
mod read;

use crate::{is_ident, Binding, Skipped};
use serde_json::Value;
use std::collections::{HashMap, HashSet, VecDeque};

pub const BRIDGE: &str = include_str!("rust/bridge.rs");
const OLDEST_FORMAT: u64 = 45;
const NEWEST_TRIED: u64 = 61;

const WRAP_IT: &str = "viết một crate Rust nhỏ bọc nó bằng hàm chỉ dùng kiểu được hỗ trợ (số, `bool`, `char`, `&str`, `String`, `Vec`, `Option`, `Result`, struct không có tham số kiểu), rồi khai báo crate đó bằng `path` trong `[rust-deps]`";

pub struct RustOpts<'a> {
    pub rejected: &'a HashMap<String, String>,
}

pub struct RustBinding {
    pub binding: Binding,
    pub bridge: String,
    pub c_header: String,
    pub functions_at: Vec<(usize, String)>,
}

#[derive(Clone, Debug, PartialEq)]
enum T {
    Unit,
    Num(String),
    Bool,
    Char,
    Str(String),
    Path(String),
    Items(String, String),
    Texts(String),
    List(Box<T>),
    Opt(Box<T>),
    Res(Box<T>),
    Tuple(Vec<T>),
    Enum(u64),
    Object(u64),
    View(u64),
    Ref(Box<T>, bool),
}

struct Named {
    rust: String,
    name: String,
    kind: Kind,
    copies: bool,
}

#[derive(PartialEq)]
enum Kind {
    Enum(Vec<(String, String)>),
    Object,
    View(Vec<Function>),
    Item(String),
}

#[derive(Clone, PartialEq)]
enum Call {
    Path(String),
    Field(String),
    Build(String, Vec<String>),
}

#[derive(Clone, PartialEq)]
struct Function {
    name: String,
    owner: Option<u64>,
    method: bool,
    params: Vec<(String, T)>,
    ret: T,
    call: Call,
    chained: bool,
}

struct Gen<'a> {
    krate: &'a str,
    index: &'a serde_json::Map<String, Value>,
    paths: &'a serde_json::Map<String, Value>,
    opts: &'a RustOpts<'a>,
    named: HashMap<u64, Named>,
    order: Vec<u64>,
    functions: Vec<Function>,
    skipped: Vec<Skipped>,
    settled: bool,
    depth: std::cell::Cell<u32>,
}

pub fn generate(json: &str, opts: &RustOpts) -> Result<RustBinding, String> {
    let root: Value =
        serde_json::from_str(json).map_err(|e| format!("mô tả crate của rustdoc: {e}"))?;
    let format = root["format_version"].as_u64().unwrap_or(0);
    if format < OLDEST_FORMAT {
        return Err(format!(
            "bản Rust này mô tả crate theo định dạng {format}, `dg` cần từ {OLDEST_FORMAT}: cập nhật bằng `rustup update`"
        ));
    }
    let (Some(index), Some(paths)) = (root["index"].as_object(), root["paths"].as_object()) else {
        return Err("mô tả crate của rustdoc thiếu `index` hoặc `paths`".into());
    };
    let krate = root["root"]
        .as_u64()
        .and_then(|id| index.get(&id.to_string()));
    let krate = krate.map_or("", |k| text(k, "name"));
    if !is_ident(krate) {
        return Err("mô tả crate của rustdoc thiếu tên crate".into());
    }
    let mut g = Gen {
        krate,
        index,
        paths,
        opts,
        named: HashMap::new(),
        order: vec![],
        functions: vec![],
        skipped: vec![],
        settled: false,
        depth: std::cell::Cell::new(0),
    };
    g.find_names(&root["root"]);
    g.find_kinds();
    g.find_functions();
    if g.functions.is_empty() && format > NEWEST_TRIED {
        return Err(format!(
            "không đọc được hàm nào: bản Rust này mô tả crate theo định dạng {format}, mới hơn bản `dg` đã thử ({NEWEST_TRIED}); cập nhật `dg` hoặc dùng bản Rust cũ hơn"
        ));
    }
    Ok(g.finish())
}

pub fn kept(dg_src: String, skipped: Vec<(String, String, String)>) -> Binding {
    let skipped = skipped.into_iter().map(|(name, why, fix)| Skipped {
        name,
        why,
        fix,
        noted: false,
        through_functions: false,
    });
    Binding {
        dg_src,
        skipped: skipped.collect(),
        questions: vec![],
        layouts: vec![],
    }
}

impl RustBinding {
    pub fn only(&self, called: &std::collections::BTreeSet<&str>) -> String {
        let mut out = String::new();
        for line in self.bridge.lines() {
            let name = line
                .split_once("extern \"C\" fn ")
                .and_then(|(_, l)| l.split_once('('));
            if name.is_none_or(|(name, _)| called.contains(name)) {
                out.push_str(line);
                out.push('\n');
            }
        }
        out
    }
}

fn text<'v>(v: &'v Value, key: &str) -> &'v str {
    v[key].as_str().unwrap_or("")
}

fn list<'v>(v: &'v Value, key: &str) -> &'v [Value] {
    v[key].as_array().map_or(&[], Vec::as_slice)
}

fn inner(item: &Value) -> (&str, &Value) {
    let first = item["inner"].as_object().and_then(|o| o.iter().next());
    first.map_or(("", &Value::Null), |(k, v)| (k.as_str(), v))
}

fn has_type_params(generics: &Value) -> bool {
    list(generics, "params")
        .iter()
        .any(|p| p["kind"]["lifetime"].is_null())
}

fn has_lifetimes(generics: &Value) -> bool {
    list(generics, "params")
        .iter()
        .any(|p| !p["kind"]["lifetime"].is_null())
}

fn is_public(item: &Value) -> bool {
    matches!(text(item, "visibility"), "public" | "default")
}

impl<'a> Gen<'a> {
    fn item(&self, id: &Value) -> Option<&'a Value> {
        self.index.get(&id.as_u64()?.to_string())
    }

    fn skip(&mut self, name: &str, why: impl Into<String>) {
        self.skipped.push(Skipped {
            name: name.to_string(),
            why: why.into(),
            fix: WRAP_IT.to_string(),
            noted: false,
            through_functions: false,
        });
    }

    fn find_names(&mut self, root: &Value) {
        let mut todo = VecDeque::from([(root.clone(), vec![])]);
        let mut seen = HashSet::new();
        let mut taken = HashSet::new();
        while let Some((id, at)) = todo.pop_front() {
            let Some(module) = self.item(&id) else {
                continue;
            };
            if !seen.insert((id.as_u64(), at.is_empty())) || at.len() > 8 {
                continue;
            }
            for child in list(inner(module).1, "items") {
                let Some(item) = self.item(child) else {
                    continue;
                };
                if !is_public(item) {
                    continue;
                }
                let (kind, body) = inner(item);
                let mut place = at.clone();
                let (to, name) = match kind {
                    "use" if body["is_glob"] == true => {
                        todo.push_back((body["id"].clone(), at.clone()));
                        continue;
                    }
                    "use" => (&body["id"], text(body, "name")),
                    _ => (child, text(item, "name")),
                };
                let Some(item) = self.item(to) else {
                    if !name.is_empty() {
                        self.skip(name, "nó thuộc một crate khác được công bố lại ở đây");
                    }
                    continue;
                };
                place.push(name.to_string());
                let kind = inner(item).0;
                if kind == "module" {
                    todo.push_back((to.clone(), place));
                    continue;
                }
                let Some(key) = to.as_u64() else { continue };
                let name = place.join("_");
                if self.named.contains_key(&key) || !taken.insert(name.clone()) {
                    continue;
                }
                self.order.push(key);
                self.named.insert(
                    key,
                    Named {
                        rust: format!("::{}::{}", self.krate, place.join("::")),
                        name,
                        kind: Kind::Item(kind.to_string()),
                        copies: false,
                    },
                );
            }
        }
    }

    fn find_kinds(&mut self) {
        for id in self.order.clone() {
            let Some(item) = self.index.get(&id.to_string()) else {
                continue;
            };
            let (kind, body) = inner(item);
            if !matches!(kind, "struct" | "enum" | "union") {
                continue;
            }
            let name = self.named[&id].name.clone();
            if has_type_params(&body["generics"]) {
                self.skip(&name, "kiểu có tham số kiểu (generic)");
                continue;
            }
            let variants = list(body, "variants");
            let plain: Option<Vec<(String, String)>> = variants
                .iter()
                .map(|v| {
                    let v = self.item(v)?;
                    let unit = inner(v).1["kind"] == "plain";
                    unit.then(|| (text(v, "name").to_string(), variant_name(text(v, "name"))))
                })
                .collect();
            let kind = match plain {
                Some(all) if kind == "enum" && !all.is_empty() => Kind::Enum(all),
                _ if has_lifetimes(&body["generics"]) => Kind::View(vec![]),
                _ => Kind::Object,
            };
            let copies = self
                .trait_impls(body)
                .iter()
                .any(|i| trait_path(i) == "Copy");
            if let Some(n) = self.named.get_mut(&id) {
                (n.kind, n.copies) = (kind, copies);
            }
        }
        for round in 0..6 {
            self.settled = round > 2;
            for id in self.order.clone() {
                if matches!(self.named[&id].kind, Kind::View(_)) {
                    let fields = self.view_fields(id);
                    if let Some(n) = self.named.get_mut(&id) {
                        n.kind = Kind::View(fields);
                    }
                }
            }
        }
    }

    fn impls(&self, body: &Value) -> Vec<&'a Value> {
        let all = list(body, "impls").iter().filter_map(|i| self.item(i));
        all.map(|i| inner(i).1)
            .filter(|i| {
                i["blanket_impl"].is_null() && i["is_synthetic"] != true && i["is_negative"] != true
            })
            .collect()
    }

    fn trait_impls(&self, body: &Value) -> Vec<&'a Value> {
        let mut all = self.impls(body);
        all.retain(|i| !i["trait"].is_null());
        all
    }

    fn view_fields(&self, id: u64) -> Vec<Function> {
        let Some(item) = self.index.get(&id.to_string()) else {
            return vec![];
        };
        let own = &self.named[&id];
        let mut out: Vec<Function> = vec![];
        for i in self
            .impls(inner(item).1)
            .iter()
            .filter(|i| i["trait"].is_null())
        {
            for f in list(i, "items").iter().filter_map(|f| self.item(f)) {
                let sig = &inner(f).1["sig"];
                let inputs = list(sig, "inputs");
                let by_ref = inputs
                    .first()
                    .is_some_and(|p| p[0] == "self" && p[1]["borrowed_ref"]["is_mutable"] == false);
                if inputs.len() != 1 || !by_ref || !is_public(f) {
                    continue;
                }
                let name = format!("{}.{}", own.name, text(f, "name"));
                if self.opts.rejected.contains_key(&name) {
                    continue;
                }
                if let Ok(f) = self.function(f, Some(id), &name) {
                    let loops = self.mentions(&f.ret, id, 0);
                    if !loops && !out.iter().any(|o| o.name == f.name) {
                        out.push(f);
                    }
                }
            }
        }
        out
    }

    fn left_out(&self, body: &Value, kept: &[Function]) -> Vec<String> {
        let impls = self.impls(body).into_iter();
        let own = impls.filter(|i| i["trait"].is_null());
        let all = own
            .flat_map(|i| list(i, "items"))
            .filter_map(|f| self.item(f));
        all.filter(|f| inner(f).0 == "function" && is_public(f))
            .map(|f| text(f, "name").to_string())
            .filter(|n| !kept.iter().any(|k| k.name == *n))
            .collect()
    }

    fn mentions(&self, t: &T, id: u64, depth: usize) -> bool {
        depth > 3
            || match t {
                T::View(v) if *v == id => true,
                T::View(v) => match &self.named[v].kind {
                    Kind::View(fields) => {
                        fields.iter().any(|f| self.mentions(&f.ret, id, depth + 1))
                    }
                    _ => false,
                },
                T::List(t) | T::Opt(t) | T::Res(t) | T::Ref(t, _) => self.mentions(t, id, depth),
                T::Tuple(ts) => ts.iter().any(|t| self.mentions(t, id, depth)),
                _ => false,
            }
    }

    fn find_functions(&mut self) {
        for id in self.order.clone() {
            let Some(item) = self.index.get(&id.to_string()) else {
                continue;
            };
            let (kind, body) = inner(item);
            let name = self.named[&id].name.clone();
            match kind {
                "function" => {
                    let made = self.function(item, None, &name);
                    self.add(&name, made);
                }
                "struct" | "enum" | "union" => {
                    let left_out = match &self.named[&id].kind {
                        Kind::Object | Kind::Enum(_) => {
                            self.members(id, body, &name);
                            continue;
                        }
                        Kind::View(kept) => self.left_out(body, kept),
                        Kind::Item(_) => continue,
                    };
                    for f in left_out {
                        self.skip(&format!("{name}.{f}"), "đây là bản chép của một giá trị mượn, chỉ có kết quả của các hàm đọc không tham số");
                    }
                }
                "macro" | "proc_macro" => {
                    self.skip(&name, "macro của Rust chạy lúc biên dịch Rust")
                }
                "trait" | "trait_alias" => self.skip(&name, "trait của Rust"),
                "constant" | "static" => self.skip(&name, "hằng và biến toàn cục của Rust"),
                _ => {}
            }
        }
    }

    fn add(&mut self, name: &str, made: Result<Function, String>) {
        match made {
            Ok(f) => self.functions.push(f),
            Err(why) => self.skip(name, why),
        }
    }

    fn members(&mut self, id: u64, body: &Value, owner: &str) {
        let impls = self.impls(body);
        let mut known = HashSet::from(["close".to_string()]);
        for i in impls.iter().filter(|i| i["trait"].is_null()) {
            let items: Vec<&Value> = list(i, "items")
                .iter()
                .filter_map(|f| self.item(f))
                .collect();
            for f in items {
                if inner(f).0 != "function" || !is_public(f) {
                    continue;
                }
                let rust = text(f, "name");
                let name = match rust {
                    "close" => "close_rust".to_string(),
                    _ => rust.to_string(),
                };
                if !known.insert(name.clone()) {
                    continue;
                }
                let shown = format!("{owner}.{name}");
                let made = self.function(f, Some(id), &shown);
                self.add(&shown, made);
            }
        }
        for i in impls.iter().filter(|i| !i["trait"].is_null()) {
            for f in self.trait_methods(id, i) {
                if known.insert(f.name.clone()) {
                    self.functions.push(f);
                }
            }
        }
        if matches!(self.named[&id].kind, Kind::Object) {
            self.fields(id, body, owner, &mut known);
        }
    }

    fn fields(&mut self, id: u64, body: &Value, owner: &str, known: &mut HashSet<String>) {
        let plain = &body["kind"]["plain"];
        let fields: Vec<&Value> = list(plain, "fields")
            .iter()
            .filter_map(|f| self.item(f))
            .collect();
        let mut all = vec![];
        for f in &fields {
            let name = text(f, "name");
            if !is_public(f) || !known.insert(name.to_string()) {
                continue;
            }
            match self.read(inner(f).1, &read::Scope::default()) {
                Ok(t) => {
                    all.push((name.to_string(), t.clone()));
                    self.functions.push(Function {
                        name: name.to_string(),
                        owner: Some(id),
                        method: true,
                        params: vec![("self".into(), T::Ref(Box::new(T::Object(id)), false))],
                        ret: T::Ref(Box::new(t), false),
                        call: Call::Field(name.to_string()),
                        chained: false,
                    });
                }
                Err(why) => self.skip(&format!("{owner}.{name}"), why),
            }
        }
        let whole = plain["has_stripped_fields"] == false && !fields.is_empty();
        let givable = all.iter().all(|(_, t)| self.can_be_given(t).is_ok());
        if whole && givable && all.len() == fields.len() && known.insert("new".into()) {
            self.functions.push(Function {
                name: "new".into(),
                owner: Some(id),
                method: false,
                params: all.clone(),
                ret: T::Object(id),
                call: Call::Build(
                    self.named[&id].rust.clone(),
                    all.into_iter().map(|(n, _)| n).collect(),
                ),
                chained: false,
            });
        }
    }

    fn trait_methods(&self, id: u64, i: &Value) -> Vec<Function> {
        let own = || match self.named[&id].kind {
            Kind::Enum(_) => T::Enum(id),
            _ => T::Object(id),
        };
        let seen = || T::Ref(Box::new(own()), false);
        let (name, call, params, ret) = match trait_path(i) {
            "Display" => (
                "to_text",
                "::std::string::ToString>::to_string",
                vec![("self", seen())],
                T::Str(String::new()),
            ),
            "Clone" => (
                "copy",
                "::std::clone::Clone>::clone",
                vec![("self", seen())],
                own(),
            ),
            "Default" => (
                "default",
                "::std::default::Default>::default",
                vec![],
                own(),
            ),
            "PartialEq"
                if !i["trait"]["args"]["angle_bracketed"]["args"][0].is_object()
                    || same_as_self(i) =>
            {
                (
                    "equals",
                    "::std::cmp::PartialEq>::eq",
                    vec![("self", seen()), ("other", seen())],
                    T::Bool,
                )
            }
            "Ord" => (
                "compare",
                "::std::cmp::Ord>::cmp",
                vec![("self", seen()), ("other", seen())],
                T::Num("i8".into()),
            ),
            "FromStr" => (
                "parse",
                "::std::str::FromStr>::from_str",
                vec![("text", T::Str("{}".into()))],
                T::Res(Box::new(own())),
            ),
            "Iterator" => {
                let mut items = list(i, "items").iter().filter_map(|x| self.item(x));
                let item = items.find(|x| text(x, "name") == "Item");
                let Some(Ok(t)) =
                    item.map(|x| self.read(&inner(x).1["type"], &read::Scope::default()))
                else {
                    return vec![];
                };
                let me = T::Ref(Box::new(own()), true);
                (
                    "next",
                    "::std::iter::Iterator>::next",
                    vec![("self", me)],
                    T::Opt(Box::new(t)),
                )
            }
            _ => return vec![],
        };
        if matches!(own(), T::Enum(_)) && name != "parse" && name != "to_text" {
            return vec![];
        }
        vec![Function {
            name: name.to_string(),
            owner: Some(id),
            method: params.first().is_some_and(|p| p.0 == "self"),
            params: params
                .into_iter()
                .map(|(n, t)| (n.to_string(), t))
                .collect(),
            ret,
            call: Call::Path(format!("<{} as {call}", self.named[&id].rust)),
            chained: false,
        }]
    }
}

fn trait_path(i: &Value) -> &str {
    text(&i["trait"], "path").rsplit("::").next().unwrap_or("")
}

fn same_as_self(i: &Value) -> bool {
    let first = &i["trait"]["args"]["angle_bracketed"]["args"][0]["type"];
    first["generic"] == "Self" || first["resolved_path"]["id"] == i["for"]["resolved_path"]["id"]
}

fn variant_name(rust: &str) -> String {
    match rust {
        "None" | "Some" | "Ok" | "Err" => format!("{rust}_"),
        _ => crate::cause::dungeon_name(rust),
    }
}
