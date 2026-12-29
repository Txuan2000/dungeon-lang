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
    format!("enum {{ dg_ask_volatile_{key} = _Generic(&({element}), volatile __typeof__({element})*: 1, default: 0) }};\n")
}

pub fn volatile_field(key: &str, c_type: &str, field: &str, ty: &str) -> String {
    let dims = "[0]".repeat(ty.matches("array[").count());
    is_volatile(key, &format!("(({c_type}*)0)->{field}{dims}"))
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
    c_type.replace(' ', "_")
}

pub struct Answers(HashMap<String, u64>);

impl Answers {
    pub fn new(zig: &str) -> Answers {
        let found = statements(zig).into_iter().filter_map(|s| {
            let d = parse_decl(&s)?;
            let name = d.name.strip_prefix("dg_ask_")?.to_string();
            match d.kind {
                Kind::Const { rhs, .. } => Some((name, rhs.parse().ok()?)),
                _ => None,
            }
        });
        Answers(found.collect())
    }

    pub fn is_volatile(&self, name: &str) -> Option<bool> {
        self.0.get(&format!("volatile_{name}")).map(|v| *v == 1)
    }

    pub fn alignment(&self, c_type: &str) -> Option<u32> {
        let v = self.0.get(&format!("align_{}", key(c_type)))?;
        u32::try_from(*v).ok()
    }

    pub fn macro_value(&self, name: &str, long_bits: u32) -> Option<(String, String)> {
        let part = |p: &str| self.0.get(&format!("{p}_{name}")).copied();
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
