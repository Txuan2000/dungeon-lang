use std::collections::HashMap;

const HOLDER: &str = "dg_layout_";
const ASSIGNED: &str = "dg_assign_";

pub struct Member {
    pub path: String,
    pub dims: usize,
    pub is_bits: bool,
    pub in_unnamed: bool,
    pub is_open_array: bool,
}

#[derive(Default)]
pub struct Record {
    pub members: Vec<Member>,
    pub align: u32,
}

pub fn layout_of(name: &str, c_type: &str) -> String {
    format!("struct {HOLDER}{name} {{ {c_type} v; }}; static void {ASSIGNED}{name}({c_type} *a, {c_type} *b) {{ *a = *b; }}\n")
}

pub fn refuses_assignment(dump: &str, name: &str) -> bool {
    dump.contains(&format!("static void {ASSIGNED}{name}("))
}

enum Level {
    Inside(String),
    Finished,
}

pub fn records(dump: &str) -> HashMap<String, Record> {
    let mut out: HashMap<String, Record> = HashMap::new();
    let mut current: Option<String> = None;
    let mut levels: Vec<(usize, Level)> = Vec::new();
    for line in dump.lines() {
        let Some((offset, text)) = line.split_once("| ") else {
            current = None;
            continue;
        };
        if let Some(name) = text
            .strip_prefix("struct ")
            .and_then(|t| t.strip_prefix(HOLDER))
        {
            out.insert(name.to_string(), Record::default());
            current = Some(name.to_string());
            levels.clear();
            continue;
        }
        let Some(found) = current.as_ref().and_then(|name| out.get_mut(name)) else {
            continue;
        };
        if offset.trim().is_empty() {
            let align = text.rsplit_once("align=").map(|(_, n)| n);
            let digits = align.and_then(|n| n.trim_end_matches(']').parse().ok());
            found.align = digits.unwrap_or(0);
            current = None;
            continue;
        }
        let depth = text.len() - text.trim_start().len();
        let (ty, name) = text.trim_start().rsplit_once(' ').unwrap_or(("", ""));
        while levels.last().is_some_and(|(d, _)| *d >= depth) {
            levels.pop();
        }
        let prefix = match levels.last() {
            None => {
                levels.push((depth, Level::Inside(String::new())));
                continue;
            }
            Some((_, Level::Finished)) => continue,
            Some((_, Level::Inside(prefix))) => prefix.clone(),
        };
        let path = format!("{prefix}{name}");
        if is_unnamed_record(ty) {
            let inner = if name.is_empty() {
                prefix
            } else {
                format!("{path}.")
            };
            levels.push((depth, Level::Inside(inner)));
            continue;
        }
        let in_unnamed = levels.len() > 1;
        levels.push((depth, Level::Finished));
        if !name.is_empty() {
            found.members.push(Member {
                path,
                dims: if ty.contains("(*") {
                    0
                } else {
                    ty.matches('[').count()
                },
                is_bits: offset.contains(':'),
                in_unnamed,
                is_open_array: ty.ends_with("[]"),
            });
        }
    }
    out
}

fn is_unnamed_record(ty: &str) -> bool {
    (ty.starts_with("struct ") || ty.starts_with("union "))
        && ty.ends_with(')')
        && (ty.contains("(unnamed at ") || ty.contains("(anonymous at "))
}

pub struct Access<'a> {
    pub place: &'a str,
    pub name: String,
    pub owner: Option<Owner<'a>>,
    pub ty: String,
    pub dims: usize,
    pub is_bits: bool,
    pub writable: bool,
}

pub struct Owner<'a> {
    pub name: &'a str,
    pub by_value: bool,
}

impl Access<'_> {
    pub fn getter(&self) -> String {
        format!("{}_get{}", self.stem().0, self.stem().1)
    }

    pub fn setter(&self) -> Option<String> {
        let (before, after) = self.stem();
        self.writable.then(|| format!("{before}_set{after}"))
    }

    fn stem(&self) -> (String, String) {
        match &self.owner {
            Some(o) => (o.name.to_string(), format!("_{}", self.name)),
            None => (self.name.clone(), String::new()),
        }
    }

    pub fn functions(&self) -> String {
        let owner = |mode: &str| {
            self.owner.as_ref().map(|o| {
                if o.by_value {
                    format!("s: {mode}{}", o.name)
                } else {
                    format!("s: ptr[{}]", o.name)
                }
            })
        };
        let indexes = (0..self.dims).map(|i| format!("{}: int", index_name(i)));
        let list = |mode: &str, value: Option<String>| {
            owner(mode)
                .into_iter()
                .chain(indexes.clone())
                .chain(value)
                .collect::<Vec<_>>()
                .join(", ")
        };
        let mut out = format!(
            "@extern(\"get:{}\")\nfn {}({}) -> {}\n",
            self.place,
            self.getter(),
            list("", None),
            self.ty
        );
        if let Some(setter) = self.setter() {
            out.push_str(&format!(
                "\n@extern(\"{}:{}\")\nfn {setter}({})\n",
                if self.is_bits { "bits" } else { "set" },
                self.place,
                list("inout ", Some(format!("value: {}", self.ty)))
            ));
        }
        out
    }

    pub fn usage(&self) -> String {
        let args = |value: Option<&str>| {
            self.owner
                .iter()
                .map(|_| "s".to_string())
                .chain((0..self.dims).map(index_name))
                .chain(value.map(str::to_string))
                .collect::<Vec<_>>()
                .join(", ")
        };
        let read = format!("đọc bằng `{}({})`", self.getter(), args(None));
        match self.setter() {
            Some(setter) => format!("{read}, ghi bằng `{setter}({})`", args(Some("v"))),
            None => format!("{read}; nó là `const` nên không có hàm ghi"),
        }
    }
}

fn index_name(i: usize) -> String {
    ["i", "j", "k"]
        .get(i)
        .map_or_else(|| format!("i{i}"), |n| n.to_string())
}

pub fn array_element(ty: &str) -> (&str, usize) {
    let (mut ty, mut dims) = (ty, 0);
    while let Some((inner, _)) = ty.strip_prefix("array[").and_then(|t| t.rsplit_once(", ")) {
        ty = inner;
        dims += 1;
    }
    (ty, dims)
}
