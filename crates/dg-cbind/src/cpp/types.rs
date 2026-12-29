use super::{joined, last, Gen};
use std::collections::HashMap;

pub type Names = HashMap<String, String>;
type Expr = Box<dyn Fn(&str) -> String>;

#[derive(Clone, Debug, PartialEq)]
pub struct Prim {
    pub c: String,
    pub dg: &'static str,
}

#[derive(Clone, Debug, PartialEq)]
pub enum T {
    Void,
    Num(Prim),
    Enum(String, Prim),
    Plain(String),
    Class(String),
    Text,
    TextView,
    Items(Prim),
    Unique(String),
    Ptr(Box<T>, bool),
    Ref(Box<T>, bool),
    Moved(Box<T>),
}

#[derive(Clone, Debug)]
pub enum Named {
    Enum(Prim, Option<(i128, i128)>),
    Plain(Vec<(String, T)>),
    Class,
    Alias(String, Vec<String>),
}

pub struct Param {
    pub name: String,
    pub public: String,
    pub raw: Vec<(String, String)>,
    pub c: Vec<(String, String)>,
    pub given: Vec<String>,
    pub used: String,
    pub tag: String,
}

#[derive(PartialEq)]
pub enum Taken {
    Unit,
    Same,
    Text,
    Items,
}

pub struct Ret {
    pub public: String,
    pub raw: String,
    pub c: String,
    pub made: Expr,
    pub taken: Taken,
}

fn template_argument<'s>(s: &'s str, name: &str) -> Option<&'s str> {
    let of = s.strip_prefix(name)?.strip_prefix('<')?.strip_suffix('>')?;
    (!of.contains(',')).then_some(of)
}

fn simple(public: String, c: String, made: Expr) -> Ret {
    Ret {
        raw: public.clone(),
        public,
        c,
        made,
        taken: Taken::Same,
    }
}

impl Gen<'_> {
    fn prim(&self, name: &str) -> Option<Prim> {
        let sized = |bits: u32, signed: bool| match (bits, signed) {
            (32, true) => "i32",
            (32, false) => "u32",
            (_, true) => "i64",
            (_, false) => "u64",
        };
        let (long, pointer) = (self.opts.c_long_bits, self.opts.ptr_bits);
        let bare = name.strip_prefix("std::").unwrap_or(name);
        let dg = match bare {
            "bool" => "bool",
            "char" | "unsigned char" | "uint8_t" => "u8",
            "signed char" | "int8_t" => "i8",
            "short" | "int16_t" => "i16",
            "unsigned short" | "uint16_t" => "u16",
            "int" | "int32_t" => "i32",
            "unsigned int" | "unsigned" | "uint32_t" => "u32",
            "long" => sized(long, true),
            "unsigned long" => sized(long, false),
            "long long" | "int64_t" => "i64",
            "unsigned long long" | "uint64_t" => "u64",
            "size_t" | "uintptr_t" => sized(pointer, false),
            "ptrdiff_t" | "intptr_t" => sized(pointer, true),
            "float" => "f32",
            "double" => "float",
            _ => return None,
        };
        Some(Prim {
            c: bare.to_string(),
            dg,
        })
    }

    pub fn read(&self, spelled: &str, scope: &[String]) -> Result<T, String> {
        let unknown = || format!("kiểu `{}` chưa hỗ trợ", spelled.trim());
        let s = spelled.trim();
        if s.contains('(') || s.ends_with(']') {
            return Err(format!("kiểu `{s}` là con trỏ hàm hoặc mảng C"));
        }
        if let Some(to) = s.strip_suffix("&&") {
            return Ok(T::Moved(Box::new(self.read(to, scope)?)));
        }
        let outer = s.strip_suffix("const").map_or(s, str::trim_end);
        for (mark, wrap) in [('&', T::Ref as fn(Box<T>, bool) -> T), ('*', T::Ptr)] {
            if let Some(to) = outer.strip_suffix(mark) {
                let to = to.trim();
                let fixed = to.starts_with("const ") || to.ends_with(" const");
                return Ok(wrap(Box::new(self.read(to, scope)?), fixed));
            }
        }
        let mut s = s.strip_suffix(" const").unwrap_or(s);
        for word in ["const ", "struct ", "class ", "enum "] {
            s = s.strip_prefix(word).unwrap_or(s).trim();
        }
        if let Some(p) = self.prim(s) {
            return Ok(T::Num(p));
        }
        match s {
            "void" => return Ok(T::Void),
            "std::string" | "std::basic_string<char>" => return Ok(T::Text),
            "std::string_view" | "std::basic_string_view<char>" => return Ok(T::TextView),
            _ => {}
        }
        if let Some(of) = template_argument(s, "std::vector") {
            return match self.read(of, scope)? {
                T::Num(p) if p.dg != "bool" => Ok(T::Items(p)),
                _ => Err(unknown()),
            };
        }
        if let Some(of) = template_argument(s, "std::unique_ptr") {
            return match self.read(of, scope)? {
                T::Class(c) => Ok(T::Unique(c)),
                _ => Err(unknown()),
            };
        }
        let mut around = scope.to_vec();
        loop {
            let path = joined(&around, s);
            match self.named.get(&path) {
                Some(Named::Enum(p, _)) => return Ok(T::Enum(path, p.clone())),
                Some(Named::Plain(_)) => return Ok(T::Plain(path)),
                Some(Named::Class) => return Ok(T::Class(path)),
                Some(Named::Alias(to, at)) if to != s => return self.read(to, at),
                _ => {}
            }
            if around.pop().is_none() {
                return Err(unknown());
            }
        }
    }

    pub fn c_type(&self, path: &str) -> String {
        let path = path.replace('_', "__").replace("::", "_1");
        format!("dgcpp_{}_{path}", self.tag)
    }

    pub fn param(&self, name: &str, t: &T, names: &Names) -> Result<Param, String> {
        let one = |public: String, c: String, used: String, tag: String| Param {
            name: name.into(),
            raw: vec![(name.into(), public.clone())],
            c: vec![(c, name.into())],
            given: vec![name.into()],
            public,
            used,
            tag,
        };
        let short = |path: &String| names[path].clone();
        let pointer = |path: &str| format!("reinterpret_cast<::{path}*>({name})");
        let c_pointer = |path: &str| format!("{}*", self.c_type(path));
        let from_text = |made: &str| {
            let used = format!("{made}({name})");
            one("str".into(), "const char*".into(), used, "str".into())
        };
        Ok(match t {
            T::Num(p) => one(p.dg.into(), p.c.clone(), name.into(), p.dg.into()),
            T::Enum(path, p) => {
                let used = match self.named.get(path) {
                    Some(Named::Enum(_, Some((least, most))))
                        if *least > i64::MIN.into() && *most <= i64::MAX.into() =>
                    {
                        format!("dgcpp_enum<::{path}>({name}, {least}LL, {most}LL)")
                    }
                    _ => format!("static_cast<::{path}>({name})"),
                };
                one(p.dg.into(), p.c.clone(), used, last(path).into())
            }
            T::Plain(path) => {
                let used = format!("dgcpp_same<::{path}>({name})");
                one(short(path), self.c_type(path), used, short(path))
            }
            T::Class(path) => {
                let used = format!("dgcpp_ref({})", pointer(path));
                let public = format!("ptr[{}]", short(path));
                one(public, c_pointer(path), used, short(path))
            }
            T::Unique(path) => {
                let used = format!("std::unique_ptr<::{path}>({})", pointer(path));
                let public = format!("ptr[{}]", short(path));
                one(public, c_pointer(path), used, short(path))
            }
            T::Text => from_text("std::string"),
            T::TextView => from_text("std::string_view"),
            T::Items(p) => {
                let count = format!("{name}_len");
                Param {
                    name: name.into(),
                    public: format!("list[{}]", p.dg),
                    raw: vec![
                        (name.into(), format!("ptr[{}]", p.dg)),
                        (count.clone(), "i64".into()),
                    ],
                    c: vec![
                        (format!("const {}*", p.c), name.into()),
                        ("int64_t".into(), count.clone()),
                    ],
                    given: vec![format!("{name}.as_ptr()"), format!("{name}.len()")],
                    used: format!("std::vector<{}>({name}, {name} + {count})", p.c),
                    tag: format!("list_{}", p.dg),
                }
            }
            T::Moved(to) => {
                let mut p = self.param(name, to, names)?;
                p.used = format!("std::move({})", p.used);
                p
            }
            T::Ref(to, fixed) => match (&**to, fixed) {
                (T::Class(_), _) => self.param(name, to, names)?,
                (T::Ptr(..) | T::Ref(..) | T::Moved(_), _) => {
                    return Err("tham chiếu tới con trỏ".into())
                }
                (T::Unique(_), _) => return Err("tham chiếu tới `std::unique_ptr`".into()),
                (_, true) => self.param(name, to, names)?,
                (T::Plain(path), false) => {
                    let used = format!("*{}", pointer(path));
                    let public = format!("inout {}", short(path));
                    one(public, c_pointer(path), used, short(path))
                }
                (T::Num(p), false) => {
                    let used = format!("dgcpp_ref({name})");
                    let public = format!("ptr[{}]", p.dg);
                    one(public, format!("{}*", p.c), used, p.dg.into())
                }
                _ => return Err("tham chiếu mà hàm C++ được phép sửa".into()),
            },
            T::Ptr(to, fixed) => match &**to {
                T::Num(p) if p.c == "char" && *fixed => from_text(""),
                T::Num(p) => {
                    let c = format!("{}{}*", if *fixed { "const " } else { "" }, p.c);
                    let public = format!("ptr[{}]", p.dg);
                    one(public, c, name.into(), format!("ptr_{}", p.dg))
                }
                T::Plain(path) | T::Class(path) => {
                    let public = format!("ptr[{}]", short(path));
                    one(public, c_pointer(path), pointer(path), short(path))
                }
                T::Void => one("ptr[u8]".into(), "void*".into(), name.into(), "ptr".into()),
                _ => return Err("con trỏ tới kiểu chưa hỗ trợ".into()),
            },
            T::Void => return Err("kiểu tham số `void`".into()),
        })
    }

    pub fn ret(&self, t: &T, names: &Names) -> Result<Ret, String> {
        let pointer = |path: &String, made: Expr| {
            let public = format!("ptr[{}]", names[path]);
            simple(public, format!("{}*", self.c_type(path)), made)
        };
        let cast_from = |path: &String, before: &'static str, after: &'static str| -> Expr {
            let (c, of) = (self.c_type(path), path.clone());
            Box::new(move |e| {
                format!("reinterpret_cast<{c}*>(const_cast<::{of}*>({before}{e}{after}))")
            })
        };
        let number = |p: &Prim, how: &str| {
            let (c, how) = (p.c.clone(), how.to_string());
            simple(
                p.dg.into(),
                p.c.clone(),
                Box::new(move |e| format!("{how}<{c}>({e})")),
            )
        };
        Ok(match t {
            T::Void => Ret {
                taken: Taken::Unit,
                ..simple("()".into(), "void".into(), Box::new(|e| e.to_string()))
            },
            T::Num(p) => number(p, "dgcpp_number"),
            T::Enum(_, p) => number(p, "static_cast"),
            T::Plain(path) => {
                let c = self.c_type(path);
                let made = format!("dgcpp_same<{c}>");
                simple(
                    names[path].clone(),
                    c,
                    Box::new(move |e| format!("{made}({e})")),
                )
            }
            T::Class(path) => {
                let (c, of) = (self.c_type(path), path.clone());
                let made = move |e: &str| format!("reinterpret_cast<{c}*>(new ::{of}({e}))");
                pointer(path, Box::new(made))
            }
            T::Unique(path) => pointer(path, cast_from(path, "(", ").release()")),
            T::Text | T::TextView => Ret {
                public: "str".into(),
                raw: "ptr[u8]".into(),
                c: "const char*".into(),
                made: Box::new(|e| format!("dgcpp_give(std::string({e}))")),
                taken: Taken::Text,
            },
            T::Items(p) => {
                let c = p.c.clone();
                Ret {
                    public: format!("list[{}]", p.dg),
                    raw: format!("ptr[{}]", p.dg),
                    c: format!("{}*", p.c),
                    made: Box::new(move |e| format!("dgcpp_give_items<{c}>({e})")),
                    taken: Taken::Items,
                }
            }
            T::Ref(to, fixed) => match (&**to, fixed) {
                (T::Class(path), _) | (T::Plain(path), false) => {
                    pointer(path, cast_from(path, "std::addressof(", ")"))
                }
                (T::Num(p), false) => simple(
                    format!("ptr[{}]", p.dg),
                    format!("{}*", p.c),
                    Box::new(|e| format!("std::addressof({e})")),
                ),
                (
                    T::Num(_) | T::Enum(..) | T::Plain(_) | T::Text | T::TextView | T::Items(_),
                    _,
                ) => self.ret(to, names)?,
                _ => return Err("kiểu trả về chưa hỗ trợ".into()),
            },
            T::Ptr(to, _) => match &**to {
                T::Class(path) | T::Plain(path) => pointer(path, cast_from(path, "", "")),
                T::Num(p) => {
                    let c = p.c.clone();
                    simple(
                        format!("ptr[{}]", p.dg),
                        format!("{}*", p.c),
                        Box::new(move |e| format!("const_cast<{c}*>({e})")),
                    )
                }
                T::Void => simple(
                    "ptr[u8]".into(),
                    "void*".into(),
                    Box::new(|e| format!("const_cast<void*>({e})")),
                ),
                _ => return Err("con trỏ tới kiểu chưa hỗ trợ".into()),
            },
            T::Moved(_) => return Err("kiểu trả về `&&`".into()),
        })
    }
}
