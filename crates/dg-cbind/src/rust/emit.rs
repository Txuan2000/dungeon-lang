use super::*;
use std::fmt::Write;

struct Number {
    dg: &'static str,
    c: &'static str,
    rust: &'static str,
    wide: bool,
}

fn number(rust: &str) -> Number {
    let (dg, c, rust, wide) = match rust {
        "i8" => ("i8", "int8_t", "i8", false),
        "i16" => ("i16", "int16_t", "i16", false),
        "i32" => ("i32", "int32_t", "i32", false),
        "u8" => ("u8", "uint8_t", "u8", false),
        "u16" => ("u16", "uint16_t", "u16", false),
        "u32" => ("u32", "uint32_t", "u32", false),
        "u64" => ("u64", "uint64_t", "u64", false),
        "f32" => ("f32", "float", "f32", false),
        "f64" => ("float", "double", "f64", false),
        "usize" | "isize" => ("int", "int64_t", "i64", true),
        _ => ("int", "int64_t", "i64", false),
    };
    Number { dg, c, rust, wide }
}

#[derive(Default)]
struct Given {
    public: String,
    raw: Vec<(String, String)>,
    c: Vec<String>,
    rust: Vec<(String, String)>,
    given: Vec<String>,
    dg_before: String,
    rust_before: String,
    used: String,
}

impl Given {
    fn arg(&mut self, name: &str, raw: &str, c: &str, rust: &str, given: String) {
        self.raw.push((name.into(), raw.into()));
        self.c.push(c.into());
        self.rust.push((name.into(), rust.into()));
        self.given.push(given);
    }
}

fn filled(form: &str, with: &str) -> String {
    form.replace("{}", with)
}

const HELPERS: &str = include_str!("helpers.dg");

const HEADER: &str = "#pragma once
#include <stdint.h>
#ifndef DGRS_SHARED
#define DGRS_SHARED
typedef struct { int64_t value; int64_t ok; } dgrs_one_int;
typedef struct { uint64_t value; int64_t ok; } dgrs_one_u64;
typedef struct { double value; int64_t ok; } dgrs_one_float;
int64_t* dgrs_why(void);
void dgrs_put(uint8_t*, uint64_t);
void dgrs_close(int64_t);
#endif
";

impl Gen<'_> {
    pub fn finish(mut self) -> RustBinding {
        let krate = self.krate;
        let mut dg =
            format!("# module sinh tự động từ crate Rust `{krate}` — không sửa tay\n{HELPERS}");
        let mut c = HEADER.to_string();
        let mut rust = String::from("use crate::bridge::*;\n");
        let functions = std::mem::take(&mut self.functions);
        self.types(&mut dg);
        let mut at = vec![];
        let mut inside: HashMap<u64, String> = HashMap::new();
        for (n, f) in functions.iter().enumerate() {
            let owner = f.owner.map(|id| self.named[&id].name.clone());
            let shown = match &owner {
                Some(o) => format!("{o}.{}", f.name),
                None => f.name.clone(),
            };
            if let Some(why) = self.opts.rejected.get(&shown) {
                self.skip(&shown, format!("rustc từ chối lời gọi: {why}"));
                continue;
            }
            let name = crate::cause::dungeon_name(&f.name);
            if !crate::is_ident(&name) || BUILTIN.contains(&name.as_str()) && f.owner.is_none() {
                self.skip(&shown, "tên này không dùng được trong Dungeon");
                continue;
            }
            let symbol = format!("dgrs_{krate}_{n}");
            let made = self.write(f, &name, &symbol, &mut c, &mut rust);
            at.push((rust.lines().count(), shown));
            let (raw, public) = made;
            dg.push_str(&raw);
            match f.owner {
                Some(id) => inside.entry(id).or_default().push_str(&indented(&public)),
                None => dg.push_str(&public),
            }
        }
        for id in &self.order {
            let n = &self.named[id];
            let own = inside.remove(id).unwrap_or_default();
            let close = match n.kind {
                Kind::Object => "\n    ## Giải phóng đối tượng. Dùng nó sau đó, kể cả qua bản sao, thì panic.\n    @safe\n    fn close(self):\n        unsafe:\n            dgrs_close(self.dgrs_id)\n",
                _ => "",
            };
            if !own.is_empty() || !close.is_empty() {
                let _ = write!(dg, "\nimpl {}:{close}{own}", n.name);
            }
        }
        RustBinding {
            binding: Binding {
                dg_src: dg,
                skipped: self.skipped,
                questions: vec![],
                layouts: vec![],
            },
            bridge: rust,
            c_header: c,
            functions_at: at,
        }
    }

    fn types(&self, dg: &mut String) {
        for id in &self.order {
            let n = &self.named[id];
            let name = &n.name;
            match &n.kind {
                Kind::Object => {
                    let _ = write!(dg, "\n## Đối tượng `{}` của Rust; gọi `close()` khi dùng xong.\nstruct {name}:\n    dgrs_id: int\n", &n.rust[2..]);
                }
                Kind::View(fields) if !fields.is_empty() => {
                    let _ = write!(
                        dg,
                        "\n## Bản chép của một `{}` do Rust trả về.\nstruct {name}:\n",
                        &n.rust[2..]
                    );
                    for f in fields {
                        let _ = writeln!(
                            dg,
                            "    {}: {}",
                            crate::cause::dungeon_name(&f.name),
                            self.shown(&f.ret)
                        );
                    }
                }
                Kind::Enum(all) => {
                    let _ = write!(dg, "\nenum {name}:\n");
                    for (_, v) in all {
                        let _ = writeln!(dg, "    {v}");
                    }
                    let _ = write!(
                        dg,
                        "\nfn dgrs_index_{name}(x: {name}) -> u32:\n    match x:\n"
                    );
                    for (i, (_, v)) in all.iter().enumerate() {
                        let _ = writeln!(dg, "        {name}.{v} => return {i}");
                    }
                    let _ = write!(dg, "\nfn dgrs_make_{name}(n: int) -> {name}:\n");
                    for (i, (_, v)) in all.iter().enumerate().skip(1) {
                        let _ = write!(dg, "    if n == {i}:\n        return {name}.{v}\n");
                    }
                    let _ = writeln!(dg, "    return {name}.{}", all[0].1);
                }
                _ => {}
            }
        }
    }

    fn shown(&self, t: &T) -> String {
        match t {
            T::Unit => "()".into(),
            T::Num(n) => number(n).dg.into(),
            T::Bool => "bool".into(),
            T::Char => "char".into(),
            T::Str(_) | T::Path(_) => "str".into(),
            T::Items(n, _) => format!("list[{}]", number(n).dg),
            T::Texts(_) => "list[str]".into(),
            T::List(t) => format!("list[{}]", self.shown(t)),
            T::Opt(t) => format!("Option[{}]", self.shown(t)),
            T::Res(t) => format!("Result[{}, str]", self.shown(t)),
            T::Tuple(ts) => {
                let all: Vec<String> = ts.iter().map(|t| self.shown(t)).collect();
                format!("({})", all.join(", "))
            }
            T::Enum(id) | T::Object(id) | T::View(id) => self.named[id].name.clone(),
            T::Ref(t, _) => self.shown(t),
        }
    }

    fn given(&self, name: &str, from: &str, t: &T) -> Given {
        let mut g = Given {
            public: self.shown(t),
            ..Default::default()
        };
        match t {
            T::Num(n) => {
                let k = number(n);
                g.arg(name, k.dg, k.c, k.rust, from.into());
                g.used = match n.as_str() {
                    "usize" => format!("index({name})"),
                    "isize" => format!("{name} as isize"),
                    _ => name.into(),
                };
            }
            T::Bool => {
                g.arg(name, "bool", "bool", "bool", from.into());
                g.used = name.into();
            }
            T::Char => {
                g.arg(
                    name,
                    "u32",
                    "uint32_t",
                    "u32",
                    format!("{from}.to_int().to_u32()"),
                );
                g.used = format!("char::from_u32({name}).unwrap_or('\\u{{fffd}}')");
            }
            T::Str(f) | T::Path(f) => {
                let size = format!("{name}_size");
                g.arg(
                    name,
                    "ptr[u8]",
                    "uint8_t*",
                    "*const u8",
                    format!("foreign.start_raw({from})"),
                );
                g.arg(
                    &size,
                    "u64",
                    "uint64_t",
                    "u64",
                    format!("{from}.len().to_u64()"),
                );
                let s = format!("text(&call, {name}, {size})");
                g.used = match (t, f.as_str()) {
                    (T::Path(_), "{}") => format!("{s}.as_ref()"),
                    _ => filled(f, &s),
                };
            }
            T::Items(n, f) => {
                let (k, size) = (number(n), format!("{name}_size"));
                g.arg(
                    name,
                    &format!("ptr[{}]", k.dg),
                    &format!("{}*", k.c),
                    &format!("*const {}", k.rust),
                    format!("{from}.as_ptr()"),
                );
                g.arg(&size, "i64", "int64_t", "i64", format!("{from}.len()"));
                let mut s = format!("items(&call, {name}, {size})");
                if k.wide {
                    let to = if n == "usize" {
                        "index(*n)"
                    } else {
                        "*n as isize"
                    };
                    let _ = writeln!(
                        g.rust_before,
                        "let {name}_all: Vec<{n}> = {s}.iter().map(|n| {to}).collect();"
                    );
                    s = format!("{name}_all[..]");
                    s = if f.starts_with("{}") && f.len() > 2 {
                        s
                    } else {
                        format!("&{s}")
                    };
                }
                g.used = filled(f, &s);
            }
            T::Texts(f) => {
                g.arg(name, "i64", "int64_t", "i64", format!("{from}.len()"));
                let _ = write!(g.dg_before, "for dgrs_text_of in {from}:\n    dgrs_put(foreign.start_raw(dgrs_text_of), dgrs_text_of.len().to_u64())\n");
                let _ = writeln!(g.rust_before, "let {name}_all = texts({name});");
                g.used = filled(f, &format!("{name}_all"));
            }
            T::Enum(id) => {
                let n = &self.named[id];
                g.arg(
                    name,
                    "u32",
                    "uint32_t",
                    "u32",
                    format!("dgrs_index_{}({from})", n.name),
                );
                let Kind::Enum(all) = &n.kind else { return g };
                let arms: String = all
                    .iter()
                    .enumerate()
                    .map(|(i, (v, _))| format!("{i} => {}::{v}, ", n.rust))
                    .collect();
                g.used = format!("match {name} {{ {arms}_ => stop(\"giá trị enum lạ\") }}");
            }
            T::Object(id) => {
                let n = &self.named[id];
                g.arg(name, "i64", "int64_t", "i64", format!("{from}.dgrs_id"));
                g.used = match n.copies {
                    true => format!(
                        "*look::<{}>(&held({name}, {:?}), {:?})",
                        n.rust, n.name, n.name
                    ),
                    false => format!("take::<{}>({name}, {:?})", n.rust, n.name),
                };
            }
            T::Ref(to, changed) => match &**to {
                T::Object(id) => {
                    let n = &self.named[id];
                    g.arg(name, "i64", "int64_t", "i64", format!("{from}.dgrs_id"));
                    let (var, how, used) = match changed {
                        true => ("let mut", "change", "&mut *"),
                        false => ("let", "look", "&*"),
                    };
                    let _ = writeln!(
                        g.rust_before,
                        "let {name}_held = held({name}, {:?}); {var} {name}_seen = {how}::<{}>(&{name}_held, {:?});",
                        n.name, n.rust, n.name
                    );
                    g.used = format!("{used}{name}_seen");
                }
                to => {
                    g = self.given(name, from, to);
                    g.used = format!("&{}", g.used);
                }
            },
            T::Opt(to) => {
                let blank = match &**to {
                    T::Bool => "false",
                    T::Char => "' '",
                    T::Str(_) | T::Path(_) => "\"\"",
                    T::Num(n) if n.starts_with('f') => "0.0",
                    _ => "0",
                };
                let value = format!("{name}_value");
                let within = self.given(&value, &value, to);
                g.arg(
                    &format!("{name}_some"),
                    "bool",
                    "bool",
                    "bool",
                    format!("{from}.is_some()"),
                );
                g.raw.extend(within.raw);
                g.c.extend(within.c);
                g.rust.extend(within.rust);
                g.given.extend(within.given);
                let _ = write!(
                    g.dg_before,
                    "let {value} = {from}.unwrap_or({blank})\n{}",
                    within.dg_before
                );
                g.rust_before = within.rust_before;
                g.used = format!("if {name}_some {{ Some({}) }} else {{ None }}", within.used);
            }
            _ => {}
        }
        g
    }

    fn write(
        &self,
        f: &Function,
        name: &str,
        symbol: &str,
        c: &mut String,
        rust: &mut String,
    ) -> (String, String) {
        let mut taken = HashSet::new();
        let given: Vec<(String, Given)> = f
            .params
            .iter()
            .enumerate()
            .map(|(i, (n, t))| {
                let mut public = match n.as_str() {
                    "self" => "self".to_string(),
                    n if n != "_"
                        && crate::is_ident(n)
                        && !BUILTIN.contains(&n)
                        && !n.starts_with("dgrs") =>
                    {
                        crate::cause::dungeon_name(n)
                    }
                    _ => format!("a{i}"),
                };
                while !taken.insert(public.clone()) {
                    public.push('_');
                }
                let g = self.given(&format!("p{i}"), &public, t);
                (public, g)
            })
            .collect();
        let types: Vec<&str> = given
            .iter()
            .flat_map(|g| &g.1.c)
            .map(String::as_str)
            .collect();
        let types = if types.is_empty() {
            "void".into()
        } else {
            types.join(", ")
        };
        let joined = |of: fn(&Given) -> &Vec<(String, String)>| {
            let all = given.iter().flat_map(|g| of(&g.1));
            all.map(|(n, t)| format!("{n}: {t}"))
                .collect::<Vec<_>>()
                .join(", ")
        };
        let used: Vec<&str> = given.iter().map(|g| g.1.used.as_str()).collect();
        let call = match &f.call {
            Call::Path(p) => format!("{p}({})", used.join(", ")),
            Call::Field(n) => format!("&({}).{n}", used[0]),
            Call::Build(p, names) => {
                let all = names.iter().zip(&used).map(|(n, u)| format!("{n}: {u}"));
                format!("{p} {{ {} }}", all.collect::<Vec<_>>().join(", "))
            }
        };
        let before: String = given.iter().map(|g| g.1.rust_before.as_str()).collect();
        let before = format!(
            "let call = Call; let _ = &call; {}",
            before.replace('\n', " ")
        );
        let one = match f.ret {
            T::Unit => Some(("int", format!("let _ = {call}; 0i64"))),
            _ => self
                .scalar(&f.ret, "made", false)
                .map(|(kind, x)| (kind, format!("let made = {call}; {x}"))),
        };
        let (in_rust, in_c, in_dg, work) = match &one {
            Some((kind, x)) => {
                let rust_kind = match *kind {
                    "float" => "f64",
                    "u64" => "u64",
                    _ => "i64",
                };
                (
                    format!("One<{rust_kind}>"),
                    format!("dgrs_one_{kind}"),
                    format!("dgrs_One_{kind}"),
                    format!("one(|| {{ {before}{x} }})"),
                )
            }
            None => {
                let put = self.put(&f.ret, "made", false, 0);
                (
                    "*const u64".to_string(),
                    "int64_t*".to_string(),
                    "ptr[i64]".to_string(),
                    format!("answer(|out| {{ {before}let made = {call}; {put} }})"),
                )
            }
        };
        let _ = writeln!(c, "{in_c} {symbol}({types});");
        let _ = writeln!(
            rust,
            "#[no_mangle] pub extern \"C\" fn {symbol}({}) -> {in_rust} {{ {work} }}",
            joined(|g| &g.rust),
        );
        let raw = format!(
            "\n@extern(\"{symbol}\")\nfn {symbol}({}) -> {in_dg}\n",
            joined(|g| &g.raw)
        );
        let public: Vec<String> = given
            .iter()
            .map(|(n, g)| {
                if n == "self" {
                    n.clone()
                } else {
                    format!("{n}: {}", g.public)
                }
            })
            .collect();
        let mut body = String::new();
        for (_, g) in &given {
            body.push_str(&g.dg_before);
        }
        let args: Vec<&str> = given
            .iter()
            .flat_map(|g| &g.1.given)
            .map(String::as_str)
            .collect();
        let bad = match one {
            Some(_) => "dgrs.ok == 0",
            None => "dgrs.is_null()",
        };
        let _ = writeln!(body, "let dgrs = {symbol}({})", args.join(", "));
        let _ = writeln!(body, "if {bad}:\n    dgrs_failed()");
        let mut ret = format!(" -> {}", self.shown(&f.ret));
        match (&f.ret, &one) {
            (T::Unit, _) if f.chained => {
                body.push_str("return self\n");
                ret = format!(" -> {}", self.shown(&f.params[0].1));
            }
            (T::Unit, _) => ret.clear(),
            (t, Some(_)) => {
                let value = self.made_of(t, |_| "dgrs.value".to_string());
                let _ = writeln!(body, "return {value}");
            }
            (t, None) => {
                body.push_str("var dgrs_at = 3\nvar dgrs_blob = 0\n");
                let value = self.get(t, &mut body, "", &mut 0);
                let _ = writeln!(body, "return {value}");
            }
        }
        let public = format!(
            "\n@safe\nfn {name}({}){ret}:\n    unsafe:\n{}",
            public.join(", "),
            indented(&indented(&body))
        );
        (raw, public)
    }

    fn put(&self, t: &T, e: &str, by_ref: bool, depth: usize) -> String {
        let x = format!("x{depth}");
        if let Some((kind, one)) = self.scalar(t, e, by_ref) {
            return match kind {
                "float" => format!("out.num({{ {one} }}.to_bits());"),
                _ => format!("out.num({{ {one} }} as u64);"),
            };
        }
        let within = |t: &T, by_ref| self.put(t, &x, by_ref, depth + 1);
        match t {
            T::Unit => format!("let _ = {e};"),
            T::Str(_) => format!("out.text(AsRef::<str>::as_ref(&{e}));"),
            T::Path(_) => {
                format!("out.text(&AsRef::<::std::path::Path>::as_ref(&{e}).to_string_lossy());")
            }
            T::Items(n, _) if number(n).wide => {
                format!("out.wide(AsRef::<[{n}]>::as_ref(&{e}).iter().map(|n| *n as i64));")
            }
            T::Items(n, _) => format!("out.items(AsRef::<[{n}]>::as_ref(&{e}));"),
            T::Texts(_) => {
                let each = format!("out.text(AsRef::<str>::as_ref(&{x}));");
                format!("out.list({e}.into_iter(), |out, {x}| {{ {each} }});")
            }
            T::List(of) => {
                let each = within(of, by_ref || matches!(**of, T::Ref(..)));
                format!("out.list({e}.into_iter(), |out, {x}| {{ {each} }});")
            }
            T::Opt(of) => {
                let some = within(of, by_ref);
                format!("match {e} {{ Some({x}) => {{ out.num(1); {some} }} None => out.num(0) }}")
            }
            T::Res(of) => {
                let ok = within(of, by_ref);
                let bad = "out.num(1); out.text(&(&&Why(&why)).why());";
                format!("match {e} {{ Ok({x}) => {{ out.num(0); {ok} }} Err(why) => {{ {bad} }} }}")
            }
            T::Tuple(all) => {
                let names: Vec<String> = (0..all.len()).map(|i| format!("{x}_{i}")).collect();
                let each = all.iter().zip(&names);
                let each: String = each
                    .map(|(t, n)| self.put(t, n, by_ref, depth + 1))
                    .collect();
                format!("{{ let ({},) = {e}; {each} }}", names.join(", "))
            }
            T::View(id) => {
                let Kind::View(fields) = &self.named[id].kind else {
                    return String::new();
                };
                let amp = if by_ref { "" } else { "&" };
                let each = fields.iter().map(|f| {
                    let Call::Path(p) = &f.call else {
                        return String::new();
                    };
                    let one = within(&f.ret, false);
                    format!("{{ let {x} = {p}({amp}{e}); {one} }} ")
                });
                each.collect()
            }
            T::Ref(of, _) => self.put(of, e, true, depth),
            _ => String::new(),
        }
    }

    fn scalar(&self, t: &T, e: &str, by_ref: bool) -> Option<(&'static str, String)> {
        let star = if by_ref { "*" } else { "" };
        Some(match t {
            T::Num(n) if n.starts_with('f') => ("float", format!("f64::from({star}{e})")),
            T::Num(n) if n == "u64" => ("u64", format!("{star}{e}")),
            T::Num(_) => ("int", format!("{star}{e} as i64")),
            T::Bool => ("int", format!("i64::from({star}{e})")),
            T::Char => ("int", format!("i64::from(u32::from({star}{e}))")),
            T::Enum(id) => {
                let n = &self.named[id];
                let Kind::Enum(all) = &n.kind else {
                    return None;
                };
                let arms = all.iter().enumerate();
                let arms: String = arms
                    .map(|(i, (v, _))| format!("{}::{v} => {i}i64, ", n.rust))
                    .collect();
                let new = "stop(\"giá trị enum Rust này mới hơn bản mô tả\")";
                let rest = format!("#[allow(unreachable_patterns)] _ => {new}");
                ("int", format!("match {star}{e} {{ {arms}{rest} }}"))
            }
            T::Object(id) => {
                let rust = &self.named[id].rust;
                let own = match by_ref {
                    true => format!("<{rust} as Clone>::clone({e})"),
                    false => e.to_string(),
                };
                ("int", format!("object::<{rust}>({own})"))
            }
            T::Ref(of, _) => return self.scalar(of, e, true),
            _ => return None,
        })
    }

    fn made_of(&self, t: &T, read: impl Fn(&str) -> String) -> String {
        match t {
            T::Num(k) => match number(k).dg {
                "f32" => format!("{}.to_f32()", read("float")),
                whole @ ("float" | "int" | "u64") => read(whole),
                small => format!("{}.to_{small}()", read("int")),
            },
            T::Bool => format!("{} != 0", read("int")),
            T::Char => format!("{}.to_char()", read("int")),
            T::Enum(id) => format!("dgrs_make_{}({})", self.named[id].name, read("int")),
            T::Object(id) => format!("{}(dgrs_id={})", self.named[id].name, read("int")),
            T::Ref(of, _) => self.made_of(of, read),
            _ => String::new(),
        }
    }

    fn get(&self, t: &T, body: &mut String, pad: &str, n: &mut usize) -> String {
        const INT: &str = "dgrs_int(dgrs, dgrs_at)";
        const TEXT: &str = "dgrs_text(dgrs, dgrs_at, dgrs_blob)";
        *n += 1;
        let v = format!("dgrs_v{n}");
        let deeper = format!("{pad}    ");
        let shown = self.shown(t);
        match t {
            T::Unit => return "()".into(),
            T::Num(_) | T::Bool | T::Char | T::Enum(_) | T::Object(_) => {
                let value = self.made_of(t, |kind| format!("dgrs_{kind}(dgrs, dgrs_at)"));
                let _ = writeln!(body, "{pad}let {v} = {value}");
            }
            T::Str(_) | T::Path(_) => {
                let _ = writeln!(body, "{pad}let {v} = {TEXT}");
            }
            T::Items(k, _) => {
                let kind = number(k).dg;
                let size = match kind {
                    "i8" | "u8" => 1,
                    "i16" | "u16" => 2,
                    "i32" | "u32" | "f32" => 4,
                    _ => 8,
                };
                let bytes = format!("dgrs_bytes(dgrs, dgrs_blob, {v}_n, {size})");
                let _ = writeln!(body, "{pad}var {v}: {shown} = []");
                let _ = writeln!(body, "{pad}let {v}_n = {INT}");
                let _ = writeln!(body, "{pad}foreign.{kind}_raw({v}, {bytes}, {v}_n, {size})");
            }
            T::Texts(_) => {
                return self.get(&T::List(Box::new(T::Str(String::new()))), body, pad, n)
            }
            T::List(of) => {
                let _ = writeln!(body, "{pad}var {v}: {shown} = []");
                let _ = writeln!(body, "{pad}for {v}_i in range({INT}):");
                let x = self.get(of, body, &deeper, n);
                let _ = writeln!(body, "{deeper}{v}.push({x})");
            }
            T::Opt(of) => {
                let _ = writeln!(body, "{pad}var {v}: {shown} = None");
                let _ = writeln!(body, "{pad}if {INT} != 0:");
                let x = self.get(of, body, &deeper, n);
                let _ = writeln!(body, "{deeper}{v} = Some({x})");
            }
            T::Res(of) => {
                let _ = writeln!(body, "{pad}var {v}: {shown} = Err(\"\")");
                let _ = writeln!(body, "{pad}if {INT} != 0:");
                let _ = writeln!(body, "{deeper}{v} = Err({TEXT})\n{pad}else:");
                let x = self.get(of, body, &deeper, n);
                let _ = writeln!(body, "{deeper}{v} = Ok({x})");
            }
            T::Tuple(all) => {
                let all: Vec<String> = all.iter().map(|t| self.get(t, body, pad, n)).collect();
                return format!("({})", all.join(", "));
            }
            T::View(id) => {
                let Kind::View(fields) = &self.named[id].kind else {
                    return v;
                };
                let each = fields.iter().map(|f| {
                    let x = self.get(&f.ret, body, pad, n);
                    format!("{}={x}", crate::cause::dungeon_name(&f.name))
                });
                let each: Vec<String> = each.collect();
                return format!("{shown}({})", each.join(", "));
            }
            T::Ref(of, _) => return self.get(of, body, pad, n),
        }
        v
    }
}

const BUILTIN: &[&str] = &[
    "print", "panic", "range", "main", "Some", "None", "Ok", "Err", "foreign",
];

fn indented(body: &str) -> String {
    let lines = body.lines().map(|l| match l.is_empty() {
        true => "\n".to_string(),
        false => format!("    {l}\n"),
    });
    lines.collect()
}
