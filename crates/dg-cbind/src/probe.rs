use crate::{parse_decl, statements, Kind};
use std::collections::HashMap;

const C_TYPES: [(&str, &str); 6] = [
    ("int", "i32"),
    ("unsigned", "u32"),
    ("long", "i"),
    ("unsigned long", "u"),
    ("long long", "i64"),
    ("unsigned long long", "u64"),
];

pub fn volatile(name: &str, dims: usize) -> String {
    is_volatile(name, &format!("{name}{}", "[0]".repeat(dims)))
}

fn is_volatile(key: &str, element: &str) -> String {
    let constant = constant(&format!("volatile_{key}"), element, 0);
    format!("enum {{ dg_ask_volatile_{key} = _Generic(&({element}), volatile __typeof__({element})*: 1, default: 0) }}; {constant}")
}

pub fn volatile_field(key: &str, c_type: &str, field: &str, ty: &str) -> String {
    let dims = "[0]".repeat(ty.matches("array[").count());
    is_volatile(key, &format!("(({c_type}*)0)->{field}{dims}"))
}

pub fn member(key: &str, c_type: &str, path: &str, dims: usize) -> String {
    let place = format!("(({c_type}*)0)->{path}");
    let constant = constant(key, &place, dims);
    let spelled_out_by_zig = format!("((struct {{ {c_type} v; int b : 1; }}*)0)->v.{path}");
    format!("typedef __typeof__({spelled_out_by_zig}) dg_ask_type_{key}; {constant}")
}

pub fn constant(key: &str, place: &str, dims: usize) -> String {
    let element = format!("{place}{}", "[0]".repeat(dims));
    format!("enum {{ dg_ask_const_{key} = _Generic((__typeof__({element})*)0, const __typeof__({element})*: 1, default: 0) }};\n")
}

pub fn asks_about_a_member(question: &str) -> bool {
    question.starts_with("typedef __typeof__(")
}

pub fn alignment(c_type: &str) -> String {
    format!(
        "enum {{ dg_ask_align_{} = _Alignof({c_type}) }};\n",
        key(c_type)
    )
}

pub fn macro_value(name: &str) -> String {
    let kinds: Vec<String> = C_TYPES
        .iter()
        .enumerate()
        .map(|(i, (c, _))| format!("{c}: {}", i + 1))
        .collect();
    let wide = format!("(unsigned long long)({name})");
    format!(
        "enum {{ dg_ask_kind_{name} = _Generic(({name}), {}, default: 0), dg_ask_low_{name} = (int)({wide} & 0x7fffffff), dg_ask_mid_{name} = (int)(({wide} >> 31) & 0x7fffffff), dg_ask_high_{name} = (int)({wide} >> 62) }};\n",
        kinds.join(", ")
    )
}

pub fn asks_about_a_macro(question: &str) -> bool {
    question.starts_with("enum { dg_ask_kind_")
}

pub fn asks_about_volatile(question: &str) -> bool {
    question.starts_with("enum { dg_ask_volatile_")
}

fn key(c_type: &str) -> String {
    c_type.replace(|c: char| !c.is_ascii_alphanumeric(), "_")
}

pub struct Answers {
    numbers: HashMap<String, u64>,
    types: HashMap<String, String>,
}

impl Answers {
    pub fn new(zig: &str) -> Answers {
        let (mut numbers, mut types) = (HashMap::new(), HashMap::new());
        for d in statements(zig).iter().filter_map(|s| parse_decl(s)) {
            let (Some(name), Kind::Const { rhs, .. }) = (d.name.strip_prefix("dg_ask_"), d.kind)
            else {
                continue;
            };
            if let Some(member) = name.strip_prefix("type_") {
                types.insert(member.to_string(), rhs);
            } else if let Ok(n) = rhs.parse() {
                numbers.insert(name.to_string(), n);
            }
        }
        Answers { numbers, types }
    }

    pub fn member_type(&self, key: &str) -> Option<&str> {
        self.types.get(key).map(String::as_str)
    }

    pub fn is_const(&self, key: &str) -> Option<bool> {
        self.numbers.get(&format!("const_{key}")).map(|v| *v == 1)
    }

    pub fn is_volatile(&self, name: &str) -> Option<bool> {
        self.numbers
            .get(&format!("volatile_{name}"))
            .map(|v| *v == 1)
    }

    pub fn alignment(&self, c_type: &str) -> Option<u32> {
        let v = self.numbers.get(&format!("align_{}", key(c_type)))?;
        u32::try_from(*v).ok()
    }

    pub fn macro_value(&self, name: &str, long_bits: u32) -> Option<(String, String)> {
        let part = |p: &str| self.numbers.get(&format!("{p}_{name}")).copied();
        let kind = usize::try_from(part("kind")?).ok()?.checked_sub(1)?;
        let bits = part("low")? | part("mid")? << 31 | part("high")? << 62;
        let ty = match C_TYPES.get(kind)?.1 {
            sign @ ("i" | "u") => format!("{sign}{long_bits}"),
            t => t.to_string(),
        };
        let value = if ty.starts_with('i') {
            (bits as i64).to_string()
        } else {
            bits.to_string()
        };
        Some((ty, value))
    }
}
