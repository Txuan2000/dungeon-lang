mod emit;
mod types;

use crate::cause::dungeon_name;
use crate::{is_ident, Binding, Skipped, KEYWORDS};
use serde_json::Value;
use std::collections::{HashMap, HashSet};
use types::{Named, Prim, T};

pub struct CppOpts<'a> {
    pub header: &'a str,
    pub c_long_bits: u32,
    pub ptr_bits: u32,
    pub rejected: &'a HashMap<String, String>,
}

pub struct CppBinding {
    pub c_header: String,
    pub wrapper: String,
    pub binding: Binding,
    pub functions_at: HashMap<usize, String>,
}

pub const CHECK_ALL: &str = "DGCPP_ALL";

const WRAP_IT: &str = "viết một hàm C++ bọc nó, chỉ dùng kiểu được hỗ trợ (số, `bool`, `enum`, `std::string`, `std::vector` của số, struct chỉ có field số, con trỏ hoặc tham chiếu tới lớp), rồi khai báo hàm đó trong header được `import cpp`";

#[derive(Clone, Copy, PartialEq)]
enum Kind {
    Free,
    Method { fixed: bool },
    Static,
    New,
    Delete,
}

const CONST_METHOD: Kind = Kind::Method { fixed: true };

struct Function<'a> {
    node: &'a Value,
    path: String,
    scope: Vec<String>,
    owner: Option<String>,
    kind: Kind,
}

struct Gen<'a> {
    opts: &'a CppOpts<'a>,
    tag: String,
    named: HashMap<String, Named>,
    order: Vec<String>,
    functions: Vec<Function<'a>>,
    bases: Vec<(String, String)>,
    constants: Vec<(String, i128, Prim)>,
    skipped: Vec<Skipped>,
    seen: HashSet<(String, bool)>,
}

const BUILTIN_TYPES: &[&str] = &[
    "Option", "Result", "Rc", "Arc", "Weak", "list", "dict", "ptr", "array", "str", "i8", "i16",
    "i32", "i64", "u8", "u16", "u32", "u64", "f32",
];

const USED_BY_BINDINGS: &[&str] = &["panic", "range", "Ok", "Err"];

pub fn generate(ast: &str, opts: &CppOpts) -> Result<CppBinding, String> {
    let root: Value = serde_json::from_str(ast).map_err(|e| format!("AST của clang: {e}"))?;
    let tag = opts
        .header
        .chars()
        .map(|c| match c.is_ascii_alphanumeric() {
            true => c.to_string(),
            false => format!("_{:x}_", u32::from(c)),
        })
        .collect();
    let mut g = Gen {
        opts,
        tag,
        named: HashMap::new(),
        order: vec![],
        functions: vec![],
        bases: vec![],
        constants: vec![],
        skipped: vec![],
        seen: HashSet::new(),
    };
    g.types_in(&root, &[]);
    g.declarations_in(&root, &[]);
    Ok(g.finish())
}

fn text<'v>(n: &'v Value, key: &str) -> &'v str {
    n.get(key).and_then(Value::as_str).unwrap_or("")
}

fn flag(n: &Value, key: &str) -> bool {
    n.get(key).and_then(Value::as_bool).unwrap_or(false)
}

fn inner(n: &Value) -> &[Value] {
    n.get("inner")
        .and_then(Value::as_array)
        .map_or(&[], Vec::as_slice)
}

fn type_of(n: &Value) -> &str {
    n.get("type").map_or("", |t| text(t, "qualType"))
}

fn joined(scope: &[String], name: &str) -> String {
    inside(scope, name).join("::")
}

fn inside(scope: &[String], name: &str) -> Vec<String> {
    let mut all = scope.to_vec();
    all.push(name.to_string());
    all
}

fn last(path: &str) -> &str {
    path.rsplit("::").next().unwrap_or(path)
}

fn is_library(name: &str) -> bool {
    name == "std" || name.starts_with("__")
}

fn opened<'v>(n: &'v Value, scope: &[String]) -> Option<(&'v [Value], Vec<String>)> {
    let name = text(n, "name");
    match text(n, "kind") {
        "TranslationUnitDecl" | "LinkageSpecDecl" => Some((inner(n), scope.to_vec())),
        "NamespaceDecl" if name.is_empty() || is_library(name) => None,
        "NamespaceDecl" if flag(n, "isInline") => Some((inner(n), scope.to_vec())),
        "NamespaceDecl" => Some((inner(n), inside(scope, name))),
        _ => None,
    }
}

fn is_whole_class(n: &Value) -> bool {
    text(n, "kind") == "CXXRecordDecl" && flag(n, "completeDefinition") && !flag(n, "isImplicit")
}

fn class_is(n: &Value, key: &str) -> bool {
    n.get("definitionData").is_some_and(|d| flag(d, key))
}

fn params(n: &Value) -> Vec<&Value> {
    inner(n)
        .iter()
        .filter(|p| text(p, "kind") == "ParmVarDecl")
        .collect()
}

fn copies(constructor: &Value, class: &str) -> bool {
    let all = params(constructor);
    let [one] = all.as_slice() else {
        return false;
    };
    let t = type_of(one);
    t.contains('&') && last(t.trim_start_matches("const ").trim_end_matches([' ', '&'])) == class
}

fn parameter_types(f: &Value) -> String {
    let all: Vec<&str> = params(f).iter().map(|p| type_of(p)).collect();
    all.join(",")
}

fn starts_public(class: &Value) -> bool {
    text(class, "tagUsed") != "class"
}

fn held_by(prim: &Prim, value: i128) -> i128 {
    match prim.dg {
        "u8" => value.rem_euclid(1 << 8),
        "u16" => value.rem_euclid(1 << 16),
        "u32" => value.rem_euclid(1 << 32),
        "u64" => value.rem_euclid(1 << 64),
        _ => value,
    }
}

fn enum_range(least: i128, most: i128) -> (i128, i128) {
    let reach = most.max(-least - 1).max(1) as u128;
    let top = (reach + 1).next_power_of_two() as i128 - 1;
    (if least < 0 { -top - 1 } else { 0 }, top)
}

fn constant(c: &Value) -> Option<i128> {
    inner(c)
        .iter()
        .find_map(|e| text(e, "value").parse().ok().or_else(|| constant(e)))
}

impl<'a> Gen<'a> {
    fn types_in(&mut self, n: &'a Value, scope: &[String]) {
        let Some((all, scope)) = opened(n, scope) else {
            return;
        };
        for d in all {
            self.type_in(d, &scope, true);
            self.types_in(d, &scope);
        }
    }

    fn type_in(&mut self, d: &'a Value, scope: &[String], reachable: bool) {
        let name = text(d, "name");
        if name.is_empty() || flag(d, "isImplicit") || is_library(name) {
            return;
        }
        let path = joined(scope, name);
        match text(d, "kind") {
            "EnumDecl" => self.enumeration(d, scope, path),
            "TypedefDecl" | "TypeAliasDecl" => {
                let alias = Named::Alias(type_of(d).to_string(), scope.to_vec());
                self.named.entry(path).or_insert(alias);
            }
            "CXXRecordDecl" if is_whole_class(d) => {
                self.add_type(&path, Named::Class);
                let own = inside(scope, name);
                let mut public = starts_public(d);
                for part in inner(d) {
                    match text(part, "kind") {
                        "AccessSpecDecl" => public = text(part, "access") == "public",
                        _ => self.type_in(part, &own, reachable && public),
                    }
                }
                let refused = self.opts.rejected.contains_key(&format!("::{path}"));
                let kind = match reachable && !refused {
                    true => self.shape_of(d, &own),
                    false => Named::Class,
                };
                self.named.insert(path, kind);
            }
            "CXXRecordDecl" if !self.named.contains_key(&path) => {
                self.add_type(&path, Named::Class)
            }
            _ => {}
        }
    }

    fn add_type(&mut self, path: &str, kind: Named) {
        self.order.retain(|p| p != path);
        self.order.push(path.to_string());
        self.named.insert(path.to_string(), kind);
    }

    fn enumeration(&mut self, d: &Value, scope: &[String], path: String) {
        let scoped = d.get("scopedEnumTag").is_some();
        let mut next = 0i128;
        let mut constants = vec![];
        for c in inner(d)
            .iter()
            .filter(|c| text(c, "kind") == "EnumConstantDecl")
        {
            next = constant(c).unwrap_or(next);
            constants.push((text(c, "name"), next));
            next += 1;
        }
        let least = constants.iter().map(|c| c.1).min().unwrap_or(0);
        let most = constants.iter().map(|c| c.1).max().unwrap_or(0);
        let (under, range) = match d.get("fixedUnderlyingType") {
            Some(t) => match text(t, "desugaredQualType") {
                "" => (text(t, "qualType"), None),
                plain => (plain, None),
            },
            None if scoped => ("int", None),
            None => (
                self.smallest_type(least, most),
                Some(enum_range(least, most)),
            ),
        };
        let prim = match self.read(under, scope) {
            Ok(T::Num(prim)) if prim.dg != "bool" => prim,
            _ => return self.skip(&path, "`enum` có kiểu nền chưa hỗ trợ".into()),
        };
        for (name, value) in constants {
            let own = match scoped {
                true => format!("{path}::{name}"),
                false => joined(scope, name),
            };
            let value = held_by(&prim, value);
            self.constants.push((own, value, prim.clone()));
        }
        self.named.insert(path, Named::Enum(prim, range));
    }

    fn smallest_type(&self, least: i128, most: i128) -> &'static str {
        let long = self.opts.c_long_bits;
        for (bits, signed, unsigned) in [
            (32, "int", "unsigned int"),
            (long, "long", "unsigned long"),
            (64, "long long", "unsigned long long"),
        ] {
            if least >= -(1i128 << (bits - 1)) && most < 1i128 << (bits - 1) {
                return signed;
            }
            if least >= 0 && most < 1i128 << bits {
                return unsigned;
            }
        }
        "__int128"
    }

    fn shape_of(&self, d: &Value, scope: &[String]) -> Named {
        let simple = ["isAggregate", "isStandardLayout", "isTriviallyCopyable"]
            .iter()
            .all(|key| class_is(d, key));
        let aligned = inner(d).iter().any(|a| text(a, "kind") == "AlignedAttr");
        let built_by_code = class_is(d, "hasUserDeclaredConstructor");
        if !simple
            || built_by_code
            || aligned
            || d.get("bases").is_some()
            || text(d, "tagUsed") == "union"
        {
            return Named::Class;
        }
        let mut fields = vec![];
        for f in inner(d).iter().filter(|f| text(f, "kind") == "FieldDecl") {
            let name = text(f, "name");
            let known = match self.read(type_of(f), scope) {
                Ok(t @ (T::Num(_) | T::Enum(..) | T::Plain(_))) => t,
                _ => return Named::Class,
            };
            let after = name.strip_prefix('_');
            let reserved_in_c = name == "restrict"
                || after.is_some_and(|n| n.starts_with(|c: char| c.is_ascii_uppercase()));
            if flag(f, "isBitfield") || !is_ident(name) || KEYWORDS.contains(&name) || reserved_in_c
            {
                return Named::Class;
            }
            fields.push((name.to_string(), known));
        }
        if fields.is_empty() {
            return Named::Class;
        }
        Named::Plain(fields)
    }

    fn declarations_in(&mut self, n: &'a Value, scope: &[String]) {
        let Some((all, scope)) = opened(n, scope) else {
            return;
        };
        for d in all {
            self.declaration(d, &scope);
            self.declarations_in(d, &scope);
        }
    }

    fn declaration(&mut self, d: &'a Value, scope: &[String]) {
        let name = text(d, "name");
        if name.is_empty() || flag(d, "isImplicit") || is_library(name) {
            return;
        }
        let path = joined(scope, name);
        match text(d, "kind") {
            "FunctionDecl" if name.starts_with("operator") => {
                self.skip(&path, "toán tử C++".into())
            }
            "FunctionDecl" => self.add_function(d, path, scope, None, Kind::Free),
            "CXXRecordDecl" if is_whole_class(d) => self.class(d, scope, path),
            "FunctionTemplateDecl" | "ClassTemplateDecl" => self.skip(
                &path,
                "template C++ chưa chỉ rõ kiểu nên chưa có mã để gọi".into(),
            ),
            "VarDecl" => self.skip(&path, "biến C++".into()),
            _ => {}
        }
    }

    fn add_function(
        &mut self,
        node: &'a Value,
        path: String,
        scope: &[String],
        owner: Option<String>,
        kind: Kind,
    ) {
        if flag(node, "explicitlyDeleted") {
            return;
        }
        let written = format!("{path}({})", parameter_types(node));
        if self.seen.insert((written, kind == CONST_METHOD)) {
            self.functions.push(Function {
                node,
                path,
                scope: scope.to_vec(),
                owner,
                kind,
            });
        }
    }

    fn class(&mut self, d: &'a Value, scope: &[String], path: String) {
        let own = inside(scope, text(d, "name"));
        let plain = matches!(self.named.get(&path), Some(Named::Plain(_)));
        let can_create = !plain && !class_is(d, "isAbstract");
        let mut public = starts_public(d);
        let mut has_constructor = false;
        let mut can_delete = !plain;
        for m in inner(d) {
            let (kind, name) = (text(m, "kind"), text(m, "name"));
            if flag(m, "isImplicit") {
                continue;
            }
            match kind {
                "AccessSpecDecl" => public = text(m, "access") == "public",
                "CXXDestructorDecl" => {
                    can_delete &= public && !flag(m, "explicitlyDeleted");
                }
                "CXXConstructorDecl" => {
                    has_constructor = true;
                    if public && can_create && !copies(m, name) {
                        let made = format!("{path}::new");
                        self.add_function(m, made, &own, Some(path.clone()), Kind::New);
                    }
                }
                _ if public => self.member(m, &own, &path, plain),
                _ => {}
            }
        }
        let bases = d.get("bases").and_then(Value::as_array);
        for b in bases.into_iter().flatten() {
            let public = text(b, "access") == "public";
            if let (true, Ok(T::Class(base))) = (public, self.read(type_of(b), scope)) {
                self.bases.push((path.clone(), base));
            }
        }
        let has_default = d
            .get("definitionData")
            .and_then(|all| all.get("defaultCtor"))
            .is_some_and(|c| flag(c, "exists"));
        if can_create && !has_constructor && has_default {
            self.add_implicit(&path, "new", &own, Kind::New);
        }
        if can_delete {
            self.add_implicit(&path, "delete", &own, Kind::Delete);
        }
    }

    fn add_implicit(&mut self, class: &str, name: &str, scope: &[String], kind: Kind) {
        self.functions.push(Function {
            node: &Value::Null,
            path: format!("{class}::{name}"),
            scope: scope.to_vec(),
            owner: Some(class.to_string()),
            kind,
        });
    }

    fn member(&mut self, m: &'a Value, own: &[String], class: &str, plain: bool) {
        let name = text(m, "name");
        let at = joined(own, name);
        let shown = format!("{}.{name}", class.rsplit("::").next().unwrap_or(class));
        match text(m, "kind") {
            "CXXMethodDecl" if name.starts_with("operator") => {
                self.skip(&shown, "toán tử C++".into())
            }
            "CXXMethodDecl" if type_of(m).trim_end().ends_with("&&") => {
                self.skip(&shown, "phương thức chỉ gọi được trên giá trị tạm".into())
            }
            "CXXMethodDecl" => {
                let after = type_of(m).rsplit(')').next().unwrap_or("");
                let kind = match text(m, "storageClass") {
                    "static" => Kind::Static,
                    _ => Kind::Method {
                        fixed: after.split_whitespace().any(|w| w == "const"),
                    },
                };
                self.add_function(m, at, own, Some(class.to_string()), kind);
            }
            "CXXRecordDecl" if is_whole_class(m) && !name.is_empty() => {
                self.class(m, own, at);
            }
            "CXXConversionDecl" => self.skip(&shown, "toán tử đổi kiểu C++".into()),
            "FunctionTemplateDecl" | "ClassTemplateDecl" => {
                self.skip(&shown, "template C++ chưa chỉ rõ kiểu".into())
            }
            "FieldDecl" if !plain => self.skip(&shown, "field của lớp C++".into()),
            "VarDecl" => self.skip(&shown, "biến C++".into()),
            _ => {}
        }
    }

    fn skip(&mut self, name: &str, why: String) {
        self.skipped.push(Skipped {
            name: name.to_string(),
            why,
            fix: WRAP_IT.to_string(),
            noted: true,
            through_functions: false,
        });
    }

    fn short_names(&self) -> HashMap<String, String> {
        let mut paths: Vec<&String> = self.order.iter().collect();
        paths.extend(self.constants.iter().map(|c| &c.0));
        paths.extend(self.functions.iter().map(|f| &f.path));
        paths.sort();
        paths.dedup();
        let short = |path: &str| {
            let parts: Vec<&str> = path.split("::").collect();
            let mut from = parts.len() - 1;
            while from > 0 && self.named.contains_key(&parts[..from].join("::")) {
                from -= 1;
            }
            parts[from..].join("_")
        };
        let mut used: HashMap<String, usize> = HashMap::new();
        for p in &paths {
            *used.entry(short(p)).or_default() += 1;
        }
        let mut taken = HashSet::new();
        paths
            .into_iter()
            .map(|p| {
                let own = short(p);
                let name = match used[&own] {
                    1 => dungeon_name(&own),
                    _ => dungeon_name(&p.replace("::", "_")),
                };
                let is_type = self.order.contains(p);
                let is_builtin = is_type && BUILTIN_TYPES.contains(&name.as_str());
                let name = match is_builtin || USED_BY_BINDINGS.contains(&name.as_str()) {
                    true => format!("{name}_"),
                    false => name,
                };
                let free = std::iter::once(name.clone())
                    .chain((2..).map(|n| format!("{name}_{n}")))
                    .find(|n| !taken.contains(n));
                let name = free.unwrap_or(name);
                taken.insert(name.clone());
                (p.clone(), name)
            })
            .collect()
    }
}
