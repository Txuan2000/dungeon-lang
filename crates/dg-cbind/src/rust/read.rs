use super::*;

#[derive(Default)]
pub struct Scope {
    own: Option<u64>,
    generics: HashMap<String, Result<T, String>>,
}

const NUMBERS: &[&str] = &[
    "i8", "i16", "i32", "i64", "isize", "u8", "u16", "u32", "u64", "usize", "f32", "f64",
];

fn given(t: T) -> T {
    match t {
        T::Str(f) => T::Str(format!("&{f}")),
        T::Path(f) => T::Path(format!("&{f}")),
        T::Items(n, f) => T::Items(n, format!("&{f}")),
        T::Texts(f) => T::Texts(format!("&{f}")),
        t => T::Ref(Box::new(t), false),
    }
}

fn arguments(path: &Value) -> impl Iterator<Item = &Value> {
    let all = list(&path["args"]["angle_bracketed"], "args").iter();
    all.map(|a| &a["type"]).filter(|t| t.is_object())
}

impl Gen<'_> {
    pub fn function(&self, f: &Value, owner: Option<u64>, shown: &str) -> Result<Function, String> {
        let body = inner(f).1;
        let (header, sig) = (&body["header"], &body["sig"]);
        if header["is_async"] == true {
            return Err("hàm `async` của Rust".into());
        }
        if header["is_unsafe"] == true {
            return Err("hàm `unsafe` của Rust".into());
        }
        if let Some(why) = self.opts.rejected.get(shown) {
            return Err(format!("rustc từ chối lời gọi: {why}"));
        }
        let mut scope = Scope {
            own: owner,
            generics: HashMap::new(),
        };
        let params = list(&body["generics"], "params");
        for p in params.iter().filter(|p| p["kind"]["lifetime"].is_null()) {
            let name = text(p, "name");
            if !p["kind"]["const"].is_null() {
                return Err("tham số hằng (`const` generic)".into());
            }
            let mut bounds: Vec<&Value> = list(&p["kind"]["type"], "bounds").iter().collect();
            for w in list(&body["generics"], "where_predicates") {
                let b = &w["bound_predicate"];
                if b["type"]["generic"] == name {
                    bounds.extend(list(b, "bounds"));
                }
            }
            scope
                .generics
                .insert(name.to_string(), Err(format!("tham số kiểu `{name}`")));
            let t = self.stand_in(&bounds, body, &scope);
            scope.generics.insert(name.to_string(), t);
        }
        let mut out = vec![];
        for p in list(sig, "inputs") {
            let name = p[0].as_str().unwrap_or("");
            let t = self.read(&p[1], &scope)?;
            let borrowed =
                name == "self" && matches!(&t, T::Ref(v, false) if matches!(**v, T::View(_)));
            if !borrowed {
                self.can_be_given(&t)?;
            }
            out.push((name.to_string(), t));
        }
        let method = out.first().is_some_and(|p| p.0 == "self");
        let ret = match &sig["output"] {
            Value::Null => T::Unit,
            t => self.returned(t, &scope)?,
        };
        let me = |t: &T, changed| *t == T::Ref(Box::new(T::Object(owner.unwrap_or(0))), changed);
        let chained = method && me(&out[0].1, true) && me(&ret, true);
        let name = shown.rsplit('.').next().unwrap_or(shown);
        let rust = text(f, "name");
        let path = match owner {
            Some(id) => match self.named[&id].kind {
                Kind::View(_) => format!("{}::{rust}", self.named[&id].rust),
                _ => format!("<{}>::{rust}", self.named[&id].rust),
            },
            None => self.named_function(f)?,
        };
        Ok(Function {
            name: name.to_string(),
            owner,
            method,
            params: out,
            ret: if chained { T::Unit } else { ret },
            call: Call::Path(path),
            chained,
        })
    }

    fn returned(&self, t: &Value, scope: &Scope) -> Result<T, String> {
        let Some(bounds) = t["impl_trait"].as_array() else {
            return self.read(t, scope);
        };
        let traits = bounds.iter().map(|b| &b["trait_bound"]["trait"]);
        let mut iterators = traits.filter(|t| text(t, "path").ends_with("Iterator"));
        let item = iterators.next().and_then(item_named);
        let item = item.ok_or("trả về `impl` một trait")?;
        Ok(T::List(Box::new(self.read(item, scope)?)))
    }

    fn named_function(&self, f: &Value) -> Result<String, String> {
        let id = f["id"].as_u64().unwrap_or(u64::MAX);
        let found = self.named.get(&id).map(|n| n.rust.clone());
        found.ok_or_else(|| "hàm không công khai".to_string())
    }

    pub fn can_be_given(&self, t: &T) -> Result<(), String> {
        let fine = match t {
            T::Num(_) | T::Bool | T::Char | T::Str(_) | T::Path(_) | T::Enum(_) | T::Object(_) => {
                true
            }
            T::Items(..) => true,
            T::Texts(f) => !f.is_empty(),
            T::Ref(t, false) => matches!(
                **t,
                T::Num(_) | T::Bool | T::Char | T::Enum(_) | T::Object(_)
            ),
            T::Ref(t, true) => matches!(**t, T::Object(_)),
            T::Opt(t) => matches!(**t, T::Num(_) | T::Bool | T::Char | T::Str(_) | T::Path(_)),
            _ => false,
        };
        match fine {
            true => Ok(()),
            false => Err(format!("tham số kiểu {}", self.kind_shown(t))),
        }
    }

    fn kind_shown(&self, t: &T) -> String {
        match t {
            T::View(id) => format!("`{}` (mượn từ giá trị khác)", self.named[id].name),
            T::Ref(t, true) => format!("`&mut` tới {}", self.kind_shown(t)),
            T::Ref(t, false) => self.kind_shown(t),
            T::Enum(id) | T::Object(id) => format!("`{}`", self.named[id].name),
            T::List(_) | T::Texts(_) => "danh sách phần tử phức tạp".into(),
            T::Opt(_) => "`Option` của kiểu phức tạp".into(),
            T::Res(_) => "`Result`".into(),
            T::Tuple(_) => "tuple".into(),
            _ => "chưa hỗ trợ".into(),
        }
    }

    fn stand_in(&self, bounds: &[&Value], f: &Value, scope: &Scope) -> Result<T, String> {
        let traits = bounds
            .iter()
            .map(|b| &b["trait_bound"]["trait"])
            .filter(|t| t.is_object());
        for t in traits {
            let path = text(t, "path").rsplit("::").next().unwrap_or("");
            let of = arguments(t).next();
            match path {
                "Fn" | "FnMut" | "FnOnce" => return Err("nhận một closure".into()),
                "Read" | "Write" | "BufRead" | "Hasher" | "Serialize" | "Deserialize"
                | "Serializer" => return Err(format!("tham số có trait `{path}`")),
                "IntoIterator" | "Iterator" => {
                    let item = item_named(t);
                    let name = item.and_then(|i| i["generic"].as_str());
                    let elem = match name {
                        Some(g) => self.stand_in(&bounds_of(f, g), f, &Scope::default()),
                        None => item.map_or(Err("dãy".into()), |i| self.read(i, scope)),
                    };
                    return match (elem?, path) {
                        (T::Str(s), "IntoIterator") if s == "{}" => Ok(T::Texts(AS_STRS.into())),
                        (T::Str(_), "IntoIterator") => Ok(T::Texts("{}".into())),
                        (T::Num(n), "IntoIterator") => Ok(T::Items(n, "{}.to_vec()".into())),
                        _ => Err("nhận một dãy".into()),
                    };
                }
                "AsRef" | "Into" | "Borrow" => match of.map(|t| self.read(t, scope)) {
                    Some(Ok(T::Items(n, _))) => return Ok(T::Items(n, "{}".into())),
                    Some(Ok(T::Num(n))) => return Ok(T::Num(n)),
                    Some(Ok(T::Str(_) | T::Path(_))) => return Ok(T::Str("{}".into())),
                    _ => return Err(format!("tham số có trait `{path}`")),
                },
                _ => {}
            }
        }
        Ok(T::Str("{}".into()))
    }

    pub fn read(&self, t: &Value, scope: &Scope) -> Result<T, String> {
        let deep = self.depth.get();
        if deep > 32 {
            return Err("kiểu lồng nhau quá sâu".into());
        }
        self.depth.set(deep + 1);
        let found = self.read_one(t, scope);
        self.depth.set(deep);
        found
    }

    fn read_one(&self, t: &Value, scope: &Scope) -> Result<T, String> {
        let unknown = |what: &str| Err(format!("kiểu {what} chưa hỗ trợ"));
        let Some((kind, body)) = t.as_object().and_then(|o| o.iter().next()) else {
            return unknown("lạ");
        };
        match kind.as_str() {
            "primitive" => match body.as_str().unwrap_or("") {
                "bool" => Ok(T::Bool),
                "char" => Ok(T::Char),
                "str" => Ok(T::Str("{}".into())),
                "unit" => Ok(T::Unit),
                n if NUMBERS.contains(&n) => Ok(T::Num(n.to_string())),
                n => unknown(&format!("`{n}`")),
            },
            "tuple" => {
                let all = body.as_array().map_or(&[][..], Vec::as_slice);
                if all.is_empty() {
                    return Ok(T::Unit);
                }
                let all: Result<Vec<T>, String> = all.iter().map(|t| self.read(t, scope)).collect();
                Ok(T::Tuple(all?))
            }
            "borrowed_ref" => {
                let to = &body["type"];
                if body["is_mutable"] == true {
                    return match self.read(to, scope)? {
                        t @ T::Object(_) => Ok(T::Ref(Box::new(t), true)),
                        _ => unknown("`&mut` tới giá trị thường"),
                    };
                }
                if to["primitive"] == "str" {
                    return Ok(T::Str("{}".into()));
                }
                if let Some(of) = to.get("slice") {
                    return self.items(of, scope, "{}");
                }
                if is_path(self, to) {
                    return Ok(T::Path("{}".into()));
                }
                Ok(given(self.read(to, scope)?))
            }
            "slice" => self.items(body, scope, "{}"),
            "array" => {
                let sized =
                    "{}.try_into().unwrap_or_else(|_| stop(\"mảng truyền cho Rust sai độ dài\"))";
                match self.read(&body["type"], scope)? {
                    T::Num(n) => Ok(T::Items(n, sized.into())),
                    t => Ok(T::List(Box::new(t))),
                }
            }
            "generic" => match body.as_str().unwrap_or("") {
                "Self" => scope.own.map_or(unknown("`Self`"), |id| self.local(id)),
                g => scope
                    .generics
                    .get(g)
                    .cloned()
                    .unwrap_or_else(|| unknown(&format!("`{g}`"))),
            },
            "impl_trait" => {
                let bounds: Vec<&Value> = body.as_array().map_or(vec![], |b| b.iter().collect());
                self.stand_in(&bounds, &Value::Null, scope)
            }
            "resolved_path" => self.path(body, scope),
            "raw_pointer" => unknown("con trỏ"),
            "function_pointer" => unknown("con trỏ hàm"),
            "dyn_trait" => unknown("`dyn` trait"),
            "qualified_path" => unknown("gắn với trait"),
            other => unknown(&format!("`{other}`")),
        }
    }

    fn items(&self, of: &Value, scope: &Scope, form: &str) -> Result<T, String> {
        Ok(match self.read(of, scope)? {
            T::Num(n) => T::Items(n, form.into()),
            T::Str(s) if s == "{}" => T::Texts(format!("&{AS_STRS}")),
            T::Str(s) if s == OWNED => T::Texts("&{}".into()),
            T::Str(_) => T::Texts(String::new()),
            t => given(T::List(Box::new(t))),
        })
    }

    fn local(&self, id: u64) -> Result<T, String> {
        let n = self.named.get(&id).ok_or("kiểu không công khai")?;
        match &n.kind {
            Kind::Enum(_) => Ok(T::Enum(id)),
            Kind::Object => Ok(T::Object(id)),
            Kind::View(fields) if self.settled && fields.is_empty() => Err(format!(
                "kiểu `{}` mượn từ giá trị khác và không có hàm đọc nào dùng được",
                n.name
            )),
            Kind::View(_) => Ok(T::View(id)),
            Kind::Item(_) => Err(format!("kiểu `{}` có tham số kiểu (generic)", n.name)),
        }
    }

    fn path(&self, p: &Value, scope: &Scope) -> Result<T, String> {
        let id = &p["id"];
        let shown = text(p, "path");
        let mut args = arguments(p);
        if let Some(item) = self.item(id) {
            let (kind, body) = inner(item);
            if kind == "type_alias" {
                let mut within = Scope {
                    own: None,
                    generics: HashMap::new(),
                };
                for g in list(&body["generics"], "params") {
                    let given = args.next().unwrap_or(&g["kind"]["type"]["default"]);
                    let t = self.read(given, scope);
                    within.generics.insert(text(g, "name").to_string(), t);
                }
                return self.read(&body["type"], &within);
            }
            if item["crate_id"] == 0 {
                let own = id.as_u64().unwrap_or(0);
                let borrows = self
                    .named
                    .get(&own)
                    .is_some_and(|n| matches!(n.kind, Kind::View(_)));
                let item = borrows.then(|| self.item_of(own)).flatten();
                return item.map_or_else(|| self.local(own), |t| Ok(T::List(Box::new(t))));
            }
        }
        let known = self.known(id);
        let first = args.next();
        let of = |why: &str| match first {
            Some(t) => self.read(t, scope),
            None => Err(why.to_string()),
        };
        match (
            known.first().copied().unwrap_or(""),
            known.last().copied().unwrap_or(""),
        ) {
            ("alloc" | "std", "String") => Ok(T::Str(OWNED.into())),
            ("std", "PathBuf") => Ok(T::Path("::std::path::PathBuf::from({})".into())),
            ("std", "OsString") => Ok(T::Path("::std::ffi::OsString::from({})".into())),
            ("alloc" | "std", "Vec") => {
                let first = first.ok_or("`Vec` thiếu kiểu phần tử")?;
                match self.read(first, scope)? {
                    T::Num(n) => Ok(T::Items(n, "{}.to_vec()".into())),
                    T::Str(s) if s == "{}" => Ok(T::Texts(AS_STRS.into())),
                    T::Str(s) if s == OWNED => Ok(T::Texts("{}".into())),
                    T::Str(_) => Ok(T::Texts(String::new())),
                    t => Ok(T::List(Box::new(t))),
                }
            }
            ("alloc" | "std", "Box" | "Rc" | "Arc" | "Cow") => {
                let to = first.ok_or("con trỏ thông minh thiếu kiểu")?;
                match to.get("slice").map(|of| self.items(of, scope, "{}")) {
                    Some(t) => match t? {
                        T::Items(n, _) => Ok(T::Items(n, "{}.into()".into())),
                        t => Ok(t),
                    },
                    None => match self.read(to, scope)? {
                        T::Str(_) => Ok(T::Str("{}.into()".into())),
                        _ => Err(format!("kiểu `{shown}` chưa hỗ trợ")),
                    },
                }
            }
            ("core" | "std", "Option") => Ok(T::Opt(Box::new(of("`Option` thiếu kiểu")?))),
            ("core" | "std", "Result") => Ok(T::Res(Box::new(of("`Result` thiếu kiểu")?))),
            _ if is_path(self, &serde_json::json!({ "resolved_path": p })) => {
                Ok(T::Path("{}".into()))
            }
            _ => Err(format!("kiểu `{shown}` chưa hỗ trợ")),
        }
    }

    fn known(&self, id: &Value) -> Vec<&str> {
        let found = id.as_u64().and_then(|id| self.paths.get(&id.to_string()));
        found.map_or(vec![], |p| {
            list(p, "path").iter().filter_map(Value::as_str).collect()
        })
    }

    fn item_of(&self, id: u64) -> Option<T> {
        let body = inner(self.index.get(&id.to_string())?).1;
        let impls = self.trait_impls(body);
        let i = impls.into_iter().find(|i| trait_path(i) == "Iterator")?;
        let mut items = list(i, "items").iter().filter_map(|x| self.item(x));
        let item = items.find(|x| text(x, "name") == "Item")?;
        self.read(&inner(item).1["type"], &Scope::default()).ok()
    }
}

const OWNED: &str = "{}.to_string()";
const AS_STRS: &str = "{}.iter().map(String::as_str).collect::<Vec<&str>>()";

fn item_named(iterator: &Value) -> Option<&Value> {
    let all = list(&iterator["args"]["angle_bracketed"], "constraints");
    let item = all.iter().find(|c| c["name"] == "Item")?;
    Some(&item["binding"]["equality"]["type"]).filter(|t| t.is_object())
}

fn is_path(g: &Gen, t: &Value) -> bool {
    let known = g.known(&t["resolved_path"]["id"]);
    known.first() == Some(&"std") && matches!(known.last(), Some(&"Path" | &"OsStr"))
}

fn bounds_of<'v>(f: &'v Value, name: &str) -> Vec<&'v Value> {
    let params = list(&f["generics"], "params").iter();
    let own = params
        .filter(|p| p["name"] == name)
        .flat_map(|p| list(&p["kind"]["type"], "bounds"));
    let rest = list(&f["generics"], "where_predicates")
        .iter()
        .map(|w| &w["bound_predicate"]);
    let rest = rest
        .filter(|b| b["type"]["generic"] == name)
        .flat_map(|b| list(b, "bounds"));
    own.chain(rest).collect()
}
