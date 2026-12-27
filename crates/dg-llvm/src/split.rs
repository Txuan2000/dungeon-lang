use std::collections::hash_map::DefaultHasher;
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::fmt::Write;
use std::hash::{Hash, Hasher};

use dg_ir::Program;

pub const LOCATION_PREFIX: &str = "dg_l";
pub const LINES_PER_PART: usize = 25_000;
const MOST_PARTS: usize = 32;
const COPIED_LINES: usize = 200;

type R<T> = Result<T, String>;

fn unexpected(line: &str) -> String {
    let start: String = line.chars().take(120).collect();
    format!("LLVM IR có dạng chưa chia được: `{start}`")
}

fn digest(text: &str) -> String {
    let mut h = DefaultHasher::new();
    text.hash(&mut h);
    format!("{:016x}", h.finish())
}

fn is_name_byte(b: u8) -> bool {
    b.is_ascii_alphanumeric() || matches!(b, b'_' | b'.' | b'$' | b'-')
}

fn rewrite(text: &str, mut replace: impl FnMut(char, &str) -> Option<String>) -> String {
    let b = text.as_bytes();
    let mut out = String::with_capacity(text.len());
    let (mut i, mut copied) = (0, 0);
    while i < b.len() {
        match b[i] {
            b'"' => {
                i += 1;
                while i < b.len() && b[i] != b'"' {
                    i += 1;
                }
                i += 1;
            }
            sigil @ (b'@' | b'%' | b'#' | b'!') => {
                let start = i + 1;
                let mut end = start;
                if b.get(start) == Some(&b'"') && matches!(sigil, b'@' | b'%') {
                    end += 1;
                    while end < b.len() && b[end] != b'"' {
                        end += 1;
                    }
                    end = (end + 1).min(b.len());
                } else {
                    while end < b.len() && is_name_byte(b[end]) {
                        end += 1;
                    }
                }
                if end > start {
                    if let Some(new) = replace(char::from(sigil), &text[start..end]) {
                        out.push_str(&text[copied..start]);
                        out.push_str(&new);
                        copied = end;
                    }
                }
                i = end;
            }
            _ => i += 1,
        }
    }
    out.push_str(&text[copied..]);
    out
}

fn tokens(text: &str, mut each: impl FnMut(char, &str)) {
    rewrite(text, |sigil, name| {
        each(sigil, name);
        None
    });
}

#[derive(Default)]
struct Module<'a> {
    layout: Vec<&'a str>,
    assembly: Vec<&'a str>,
    types: HashMap<&'a str, &'a str>,
    globals: Vec<(&'a str, &'a str)>,
    functions: Vec<(&'a str, &'a str, &'a str)>,
    declared: Vec<(&'a str, &'a str)>,
    attributes: HashMap<&'a str, &'a str>,
    metadata: HashMap<&'a str, &'a str>,
    flags: Option<&'a str>,
}

fn symbol_of(line: &str) -> R<&str> {
    let at = line.find('@').ok_or_else(|| unexpected(line))?;
    let rest = &line[at + 1..];
    let end = if let Some(quoted) = rest.strip_prefix('"') {
        quoted.find('"').map(|n| n + 2)
    } else {
        rest.bytes().position(|b| !is_name_byte(b))
    };
    end.map(|n| &rest[..n]).ok_or_else(|| unexpected(line))
}

fn parse(text: &str) -> R<Module<'_>> {
    let mut m = Module::default();
    let mut rest = text;
    while !rest.is_empty() {
        let end = rest.find('\n').unwrap_or(rest.len());
        let line = &rest[..end];
        let next = (end + 1).min(rest.len());
        if line.starts_with("define ") {
            let close = rest.find("\n}\n").ok_or_else(|| unexpected(line))?;
            let head = line.strip_suffix(" {").ok_or_else(|| unexpected(line))?;
            m.functions
                .push((symbol_of(line)?, head, &rest[next..close + 3]));
            rest = &rest[close + 3..];
            continue;
        }
        rest = &rest[next..];
        let definition = || line.split_once(" = ").ok_or_else(|| unexpected(line));
        if line.is_empty() || line.starts_with(';') || line.starts_with("source_filename") {
        } else if line.starts_with("target ") {
            m.layout.push(line);
        } else if line.starts_with("module asm ") {
            m.assembly.push(line);
        } else if line.starts_with("declare ") {
            m.declared.push((symbol_of(line)?, line));
        } else if line.starts_with("attributes #") {
            let (name, value) = definition()?;
            m.attributes.insert(&name["attributes #".len()..], value);
        } else if line.starts_with('@') {
            let (name, value) = definition()?;
            m.globals.push((&name[1..], value));
        } else if line.starts_with('%') {
            let (name, value) = definition()?;
            m.types.insert(&name[1..], value);
        } else if line.starts_with("!llvm.module.flags = ") {
            m.flags = Some(definition()?.1);
        } else if line.starts_with("!llvm.") {
        } else if line.starts_with('!') {
            let (name, value) = definition()?;
            m.metadata.insert(&name[1..], value);
        } else {
            return Err(unexpected(line));
        }
    }
    Ok(m)
}

struct Identities {
    functions: Vec<String>,
    types: Vec<String>,
}

fn identities<'n>(names: impl Iterator<Item = &'n str>) -> Vec<String> {
    let mut seen: HashMap<&str, usize> = HashMap::new();
    names
        .map(|name| {
            let nth = seen.entry(name).or_default();
            *nth += 1;
            digest(&format!("{name}\0{nth}"))
        })
        .collect()
}

fn stable_name(name: &str, ids: &Identities) -> String {
    let number = |s: &str| s.parse::<usize>().ok();
    let function = |n: usize| ids.functions.get(n).cloned();
    for prefix in ["dg_u", "dg_clifcb", "dg_cl"] {
        if let Some(id) = name
            .strip_prefix(prefix)
            .and_then(number)
            .and_then(function)
        {
            return format!("{prefix}.{id}");
        }
    }
    let mut out: Vec<String> = vec![];
    let mut before = "";
    for part in name.split('_') {
        let kind = |n: usize| ids.types.get(n).map(|t| format!("t{t}"));
        let renamed = match before {
            "Call" | "CloNew" | "CFnPtr" | "cdrop" => number(part).and_then(function),
            "Adt" => number(part).and_then(kind),
            _ => part.strip_prefix('t').and_then(number).and_then(kind),
        };
        out.push(renamed.unwrap_or_else(|| part.to_string()));
        before = part;
    }
    out.join("_")
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Home {
    Bucket(usize),
    Libc,
}

struct Function {
    module: usize,
    home: Home,
    head: String,
    body: String,
    lines: usize,
    uses: BTreeSet<String>,
}

struct Split<'a> {
    modules: [Module<'a>; 2],
    symbols: HashMap<&'a str, String>,
    types: BTreeMap<String, String>,
    type_names: HashMap<&'a str, String>,
    constants: BTreeMap<String, (String, BTreeSet<String>)>,
    constant_names: [HashMap<&'a str, String>; 2],
    locations: HashMap<&'a str, &'a str>,
    location_lines: String,
    state: BTreeMap<String, (String, String, BTreeSet<String>)>,
    functions: BTreeMap<String, Function>,
    outside: BTreeMap<String, (usize, String)>,
    target_attributes: String,
}

const LINKAGE: [&str; 5] = [
    "internal ",
    "dso_local ",
    "hidden ",
    "available_externally ",
    "private ",
];

fn without_linkage(mut s: &str) -> &str {
    while let Some(rest) = LINKAGE.iter().find_map(|l| s.strip_prefix(l)) {
        s = rest;
    }
    s
}

fn skip_type(s: &str) -> usize {
    let mut depth = 0;
    for (i, c) in s.char_indices() {
        match c {
            '[' | '{' | '<' | '(' => depth += 1,
            ']' | '}' | '>' | ')' => depth -= 1,
            ' ' if depth == 0 => return i,
            _ => {}
        }
    }
    s.len()
}

fn external(value: &str) -> R<String> {
    let value = without_linkage(value);
    let at = ["global ", "constant "]
        .iter()
        .filter_map(|k| value.find(k).map(|i| i + k.len()))
        .min()
        .ok_or_else(|| unexpected(value))?;
    let kind = &value[at..];
    let align = value.rfind(", align ").map_or("", |i| &value[i..]);
    Ok(format!(
        "external hidden {}{}{align}",
        &value[..at],
        &kind[..skip_type(kind)]
    ))
}

fn declaration(head: &str) -> String {
    let mut out = String::from("declare ");
    let rest = without_linkage(&head["define ".len()..]);
    let open = rest
        .find('@')
        .and_then(|a| rest[a..].find('(').map(|o| a + o));
    let open = open.unwrap_or(rest.len());
    let is_export = rest[..open].ends_with("@main");
    if !is_export {
        out.push_str("hidden ");
    }
    out.push_str(&rest[..open]);
    let (mut depth, mut name_at) = (0, None);
    let b = rest.as_bytes();
    let mut i = open;
    while i < b.len() {
        match b[i] {
            b'(' | b'{' | b'[' | b'<' => depth += 1,
            b')' | b'}' | b']' | b'>' | b',' => {
                if depth == 1 && matches!(b[i], b')' | b',') {
                    if let Some(at) = name_at.take() {
                        out.truncate(at);
                    }
                }
                if b[i] != b',' {
                    depth -= 1;
                }
                if depth == 0 {
                    out.push(')');
                    i += 1;
                    break;
                }
            }
            b' ' if depth == 1 && b.get(i + 1) == Some(&b'%') => name_at = Some(out.len()),
            _ => {}
        }
        out.push(char::from(b[i]));
        i += 1;
    }
    let tail = &rest[i..];
    out.push_str(tail.find(" align ").map_or(tail, |a| &tail[..a]));
    out
}

impl<'a> Split<'a> {
    fn new(user: &'a str, runtime: &'a str, ids: &Identities) -> R<Self> {
        let modules = [parse(user)?, parse(runtime)?];
        let mut s = Split {
            symbols: HashMap::new(),
            types: BTreeMap::new(),
            type_names: HashMap::new(),
            constants: BTreeMap::new(),
            constant_names: [HashMap::new(), HashMap::new()],
            locations: HashMap::new(),
            location_lines: String::new(),
            state: BTreeMap::new(),
            functions: BTreeMap::new(),
            outside: BTreeMap::new(),
            target_attributes: String::new(),
            modules,
        };
        s.name_everything(ids)?;
        s.take_state()?;
        s.take_functions()?;
        s.take_outside();
        Ok(s)
    }

    fn name_everything(&mut self, ids: &Identities) -> R<()> {
        let mut taken: HashSet<String> = HashSet::new();
        let mut claim = |new: String| {
            if taken.insert(new.clone()) {
                Ok(new)
            } else {
                Err(format!("hai ký hiệu LLVM trùng tên `{new}`"))
            }
        };
        for m in &self.modules {
            for (name, head, _) in &m.functions {
                let hidden = head.starts_with("define internal ") && !name.starts_with("dg_");
                let libc = head.contains(" available_externally ");
                let new = match (hidden, libc) {
                    (_, true) => name.to_string(),
                    (true, _) => format!("dg_own.{name}"),
                    _ => stable_name(name, ids),
                };
                self.symbols.insert(name, claim(new)?);
            }
            for (name, value) in &m.globals {
                if value.starts_with("internal ") {
                    self.symbols
                        .insert(name, claim(format!("dg_own.{}", stable_name(name, ids)))?);
                } else if !value.starts_with("private ") && !value.starts_with("external ") {
                    return Err(unexpected(value));
                }
            }
        }
        for name in self.modules[1].types.keys().copied().collect::<Vec<_>>() {
            self.name_type(name)?;
        }
        for m in 0..2 {
            let globals: HashMap<&str, &str> = self.modules[m].globals.iter().copied().collect();
            let names: Vec<&'a str> = self.modules[m].globals.iter().map(|g| g.0).collect();
            for name in names {
                let is_location = m == 0
                    && name
                        .strip_prefix(LOCATION_PREFIX)
                        .is_some_and(|n| n.bytes().all(|b| b.is_ascii_digit()));
                if is_location {
                    self.locations.insert(name, globals[name]);
                } else if globals[name].starts_with("private ") {
                    self.name_constant(m, name, &globals)?;
                }
            }
        }
        if let Some(line) = self.modules[1].attributes.values().min() {
            for key in ["\"target-cpu\"", "\"target-features\"", "\"tune-cpu\""] {
                if let Some(at) = line.find(key) {
                    let end = line[at..].find("\" ").map_or(line.len(), |n| at + n + 1);
                    let _ = write!(self.target_attributes, " {}", &line[at..end]);
                }
            }
        }
        Ok(())
    }

    fn name_type(&mut self, name: &'a str) -> R<()> {
        if self.type_names.contains_key(name) {
            return Ok(());
        }
        let value = self.modules[1].types[name];
        let mut inner = vec![];
        tokens(value, |sigil, used| {
            if let ('%', Some((key, _))) = (sigil, self.modules[1].types.get_key_value(used)) {
                inner.push(*key);
            }
        });
        for used in inner {
            if used == name {
                return Err(unexpected(value));
            }
            self.name_type(used)?;
        }
        let text = self.renamed(1, value);
        let new = format!("type.{}", digest(&text));
        if self.types.get(&new).is_some_and(|known| *known != text) {
            return Err(format!("trùng mã băm kiểu `{new}`"));
        }
        self.types.insert(new.clone(), text);
        self.type_names.insert(name, new);
        Ok(())
    }

    fn name_constant(
        &mut self,
        m: usize,
        name: &'a str,
        globals: &HashMap<&'a str, &'a str>,
    ) -> R<()> {
        if self.constant_names[m].contains_key(name) {
            return Ok(());
        }
        let value = globals[name];
        if !value.contains("constant ") {
            return Err(unexpected(value));
        }
        let mut inner = vec![];
        tokens(value, |sigil, used| {
            if sigil == '@' {
                if let Some((key, v)) = globals.get_key_value(used) {
                    if v.starts_with("private ") {
                        inner.push(*key);
                    }
                }
            }
        });
        for used in inner {
            if used == name {
                return Err(unexpected(value));
            }
            self.name_constant(m, used, globals)?;
        }
        let text = self.renamed(m, value);
        let new = format!("dg_const.{}", digest(&text));
        let uses = self.symbols_in(&text);
        if let Some((known, _)) = self.constants.get(&new) {
            if *known != text {
                return Err(format!("trùng mã băm hằng `{new}`"));
            }
        }
        self.constants.insert(new.clone(), (text, uses));
        self.constant_names[m].insert(name, new);
        Ok(())
    }

    fn renamed(&self, m: usize, text: &str) -> String {
        rewrite(text, |sigil, name| match sigil {
            '@' => self.constant_names[m]
                .get(name)
                .or_else(|| self.symbols.get(name))
                .cloned(),
            '%' => self.type_names.get(name).cloned(),
            _ => None,
        })
    }

    fn symbols_in(&self, text: &str) -> BTreeSet<String> {
        let mut out = BTreeSet::new();
        tokens(text, |sigil, name| {
            if sigil == '@' {
                out.insert(name.to_string());
            }
        });
        out
    }

    fn take_state(&mut self) -> R<()> {
        let mut state = vec![];
        for (m, module) in self.modules.iter().enumerate() {
            for (name, value) in &module.globals {
                if value.starts_with("internal ") {
                    let text = self.renamed(m, value);
                    let uses = self.symbols_in(&text);
                    let outer = external(&text)?;
                    let own = format!("hidden {}", without_linkage(&text));
                    state.push((self.symbols[name].clone(), (own, outer, uses)));
                }
            }
        }
        self.state.extend(state);
        Ok(())
    }

    fn take_functions(&mut self) -> R<()> {
        let mut functions = vec![];
        for (m, module) in self.modules.iter().enumerate() {
            for (name, head, body) in &module.functions {
                let new = &self.symbols[name];
                let mut order: Vec<&str> = vec![];
                let body = rewrite(body, |sigil, used| {
                    let location = self.locations.get_key_value(used);
                    match location {
                        Some((key, _)) if sigil == '@' && m == 0 => {
                            let at = order.iter().position(|o| o == key).unwrap_or_else(|| {
                                order.push(key);
                                order.len() - 1
                            });
                            Some(format!("dg_at.{new}.{at}"))
                        }
                        _ => None,
                    }
                });
                for (at, key) in order.iter().enumerate() {
                    let value = without_linkage(self.locations[key]);
                    let _ = writeln!(self.location_lines, "@dg_at.{new}.{at} = hidden {value}");
                }
                let body = self.renamed(m, &body);
                let head = self.renamed(m, head);
                let mut uses = self.symbols_in(&body);
                uses.extend(self.symbols_in(&head));
                uses.remove(new);
                let home = if head.contains(" available_externally ") {
                    Home::Libc
                } else {
                    Home::Bucket(0)
                };
                functions.push((
                    new.clone(),
                    Function {
                        module: m,
                        home,
                        lines: body.lines().count(),
                        head,
                        body,
                        uses,
                    },
                ));
            }
        }
        self.functions.extend(functions);
        Ok(())
    }

    fn take_outside(&mut self) {
        let mut outside = vec![];
        for (m, module) in self.modules.iter().enumerate() {
            for (name, line) in &module.declared {
                if !self.symbols.contains_key(name) {
                    outside.push((name.to_string(), (m, self.renamed(m, line))));
                }
            }
        }
        for (name, value) in &self.modules[1].globals {
            if value.starts_with("external ") {
                let line = format!("@{name} = {}", self.renamed(1, value));
                outside.push((name.to_string(), (1, line)));
            }
        }
        self.outside.extend(outside);
    }

    fn spread(&mut self, lines_per_part: usize) -> usize {
        let total: usize = self.functions.values().map(|f| f.lines).sum();
        let parts = (total / lines_per_part.max(1))
            .next_power_of_two()
            .clamp(1, MOST_PARTS);
        for (name, f) in &mut self.functions {
            if let Home::Bucket(at) = &mut f.home {
                let mut h = DefaultHasher::new();
                name.hash(&mut h);
                *at = (h.finish() % parts as u64) as usize;
            }
        }
        parts
    }

    fn members(&self, part: usize) -> (BTreeSet<&str>, BTreeSet<&str>) {
        let own: BTreeSet<&str> = self
            .functions
            .iter()
            .filter(|(_, f)| f.home == Home::Bucket(part))
            .map(|(n, _)| n.as_str())
            .collect();
        let mut copied: BTreeSet<&str> = BTreeSet::new();
        let mut front: Vec<&str> = own.iter().copied().collect();
        let mut limit = COPIED_LINES;
        while !front.is_empty() {
            let mut next = vec![];
            for name in front {
                for used in &self.functions[name].uses {
                    let Some((used, f)) = self.functions.get_key_value(used) else {
                        continue;
                    };
                    let wanted = f.home == Home::Libc || f.lines <= limit;
                    if wanted && !own.contains(used.as_str()) && copied.insert(used) {
                        next.push(used.as_str());
                    }
                }
            }
            front = next;
            limit = limit * 7 / 10;
        }
        (own, copied)
    }

    fn parts(&mut self, lines_per_part: usize) -> Vec<String> {
        let count = self.spread(lines_per_part);
        let members: Vec<_> = (0..count).map(|part| self.members(part)).collect();
        let mut shared: HashSet<&str> = HashSet::new();
        for (own, copied) in &members {
            for name in own.iter().chain(copied) {
                for used in &self.functions[*name].uses {
                    if !own.contains(used.as_str()) {
                        shared.insert(used);
                    }
                }
            }
            shared.extend(copied);
        }
        for (_, _, uses) in self.state.values() {
            shared.extend(uses.iter().map(String::as_str));
        }
        for (_, uses) in self.constants.values() {
            shared.extend(uses.iter().map(String::as_str));
        }
        let mut out = vec![self.data_part()];
        for (own, copied) in &members {
            out.push(self.code_part(own, copied, &shared));
        }
        out
    }

    fn data_part(&self) -> String {
        let mut o = Part::new(self);
        for line in &self.modules[1].assembly {
            let _ = writeln!(o.text, "{line}");
        }
        o.text.push_str(&self.location_lines);
        for (name, (own, _, uses)) in &self.state {
            let _ = writeln!(o.text, "@{name} = {own}");
            o.wanted.extend(uses.iter().map(String::as_str));
        }
        o.finish(&self.state.keys().map(String::as_str).collect())
    }

    fn code_part(
        &self,
        own: &BTreeSet<&str>,
        copied: &BTreeSet<&str>,
        shared: &HashSet<&str>,
    ) -> String {
        let mut o = Part::new(self);
        for name in own.union(copied) {
            let f = &self.functions[*name];
            let linkage = if copied.contains(name) {
                "available_externally hidden "
            } else if *name == "main" {
                ""
            } else if shared.contains(name) || !f.head.contains("internal ") {
                "hidden "
            } else {
                "internal "
            };
            let linkage = if f.home == Home::Libc {
                "available_externally "
            } else {
                linkage
            };
            let head = without_linkage(&f.head["define ".len()..]);
            let text = format!("define {linkage}{head} {{\n{}\n", f.body);
            o.add(f.module, &text);
            o.wanted.extend(f.uses.iter().map(String::as_str));
        }
        o.finish(&own.union(copied).copied().collect())
    }
}

struct Part<'s, 'a> {
    from: &'s Split<'a>,
    text: String,
    wanted: BTreeSet<&'s str>,
    attributes: Vec<(usize, String)>,
    metadata: Vec<(usize, String)>,
}

impl<'s, 'a> Part<'s, 'a> {
    fn new(from: &'s Split<'a>) -> Self {
        Part {
            from,
            text: String::new(),
            wanted: BTreeSet::new(),
            attributes: vec![],
            metadata: vec![],
        }
    }

    fn numbered(&mut self, m: usize, text: &str) -> String {
        let (attributes, metadata) = (&mut self.attributes, &mut self.metadata);
        let place = |list: &mut Vec<(usize, String)>, name: &str| {
            let key = (m, name.to_string());
            let at = list.iter().position(|k| *k == key).unwrap_or_else(|| {
                list.push(key);
                list.len() - 1
            });
            Some(at.to_string())
        };
        rewrite(text, |sigil, name| {
            let is_number = name.bytes().all(|b| b.is_ascii_digit());
            match sigil {
                '#' if is_number => place(attributes, name),
                '!' if is_number => place(metadata, name),
                _ => None,
            }
        })
    }

    fn add(&mut self, m: usize, text: &str) {
        let text = self.numbered(m, text);
        self.text.push_str(&text);
    }

    fn finish(mut self, defined: &BTreeSet<&str>) -> String {
        let from = self.from;
        let mut constants = String::new();
        let mut known: BTreeSet<&str> = BTreeSet::new();
        while let Some(name) = self.wanted.pop_first() {
            if defined.contains(name) || !known.insert(name) {
                continue;
            }
            if let Some((name, (text, uses))) = from.constants.get_key_value(name) {
                let _ = writeln!(constants, "@{name} = {text}");
                self.wanted.extend(uses.iter().map(String::as_str));
            } else if let Some((_, outer, _)) = from.state.get(name) {
                let _ = writeln!(constants, "@{name} = {outer}");
            } else if let Some(f) = from.functions.get(name) {
                let line = declaration(&f.head);
                self.add(f.module, &line);
                self.text.push('\n');
            } else if let Some((m, line)) = from.outside.get(name) {
                self.add(*m, line);
                self.text.push('\n');
            } else if name.starts_with("dg_at.") {
                let _ = writeln!(constants, "@{name} = external hidden constant i8");
            }
        }
        let mut o = String::new();
        for line in &from.modules[1].layout {
            let _ = writeln!(o, "{line}");
        }
        let mut types: BTreeSet<&str> = BTreeSet::new();
        let mut searched = vec![constants.as_str(), self.text.as_str()];
        while let Some(text) = searched.pop() {
            tokens(text, |sigil, name| {
                if sigil == '%' && name.starts_with("type.") {
                    if let Some((name, value)) = from.types.get_key_value(name) {
                        if types.insert(name) {
                            searched.push(value);
                        }
                    }
                }
            });
        }
        for name in types {
            let _ = writeln!(o, "%{name} = {}", from.types[name]);
        }
        o.push_str(&constants);
        let body = std::mem::take(&mut self.text);
        o.push_str(&body);
        let flags = from.modules[1].flags.map(|f| self.numbered(1, f));
        for (at, (m, name)) in self.attributes.iter().enumerate() {
            let text = from.modules[*m].attributes.get(name.as_str()).copied();
            let mut text = text.unwrap_or("{ }").to_string();
            if *m == 0 {
                text.insert_str(text.len() - 2, &from.target_attributes);
            }
            let _ = writeln!(o, "attributes #{at} = {text}");
        }
        if let Some(flags) = flags {
            let _ = writeln!(o, "!llvm.module.flags = {flags}");
        }
        let mut at = 0;
        while at < self.metadata.len() {
            let (m, name) = self.metadata[at].clone();
            let text = from.modules[m].metadata.get(name.as_str()).copied();
            let text = self.numbered(m, text.unwrap_or("!{}"));
            let _ = writeln!(o, "!{at} = {text}");
            at += 1;
        }
        o
    }
}

pub fn split(user: &str, runtime: &str, p: &Program, lines_per_part: usize) -> R<Vec<String>> {
    let ids = Identities {
        functions: identities(p.funcs.iter().map(|f| f.name.as_str())),
        types: identities(p.types.iter().map(|t| t.name.as_str())),
    };
    Ok(Split::new(user, runtime, &ids)?.parts(lines_per_part))
}

#[cfg(test)]
mod tests {
    use super::*;

    const RUNTIME: &str = "target triple = \"x\"
%struct.pair = type { i64, i64 }
@count = internal global i64 0, align 8
@.str = private unnamed_addr constant [3 x i8] c\"@x\\00\", align 1
@stderr = external global ptr, align 8
define dso_local void @dg_w_Call_1_i64(ptr noundef %p, ptr noundef %at) #0 {
  %n = load i64, ptr @count, align 8
  call void @puts(ptr noundef @.str), !srcloc !1
  %e = load ptr, ptr @stderr, align 8
  ret void
}
declare void @puts(ptr noundef) #1
attributes #0 = { nounwind \"target-cpu\"=\"generic\" }
attributes #1 = { cold }
!llvm.module.flags = !{!0}
!0 = !{i32 1, !\"wchar_size\", i32 2}
!1 = !{i64 7}
";

    fn user(first: usize, location: &str, constant: &str) -> String {
        let (second, main) = (first + 1, first + 2);
        format!(
            "@dg_l0 = private unnamed_addr constant [4 x i8] c\"{location}\\00\", align 1
@dg_s0 = private unnamed_addr constant [1 x i8] c\"{constant}\", align 1
define internal void @dg_u{first}() #0 {{
  call void @dg_w_Call_1_i64(ptr @dg_s0, ptr @dg_l0)
  ret void
}}
define internal i64 @dg_u{second}(i64 %a, ptr %b) #0 {{
  call void @dg_u{first}()
  ret i64 %a
}}
define i32 @main() #0 {{
  %x = call i64 @dg_u{second}(i64 1, ptr null)
  ret i32 0
}}
declare void @dg_w_Call_1_i64(ptr, ptr)
attributes #0 = {{ nounwind }}
; {main}
"
        )
    }

    fn parts_with(user: &str, runtime: &str, functions: &[&str], lines: usize) -> Vec<String> {
        let ids = Identities {
            functions: identities(functions.iter().copied()),
            types: vec![],
        };
        Split::new(user, runtime, &ids).unwrap().parts(lines)
    }

    fn parts(user: &str, functions: &[&str], lines: usize) -> Vec<String> {
        parts_with(user, RUNTIME, functions, lines)
    }

    fn changed(a: &[String], b: &[String]) -> usize {
        assert_eq!(a.len(), b.len());
        a.iter().zip(b).filter(|(x, y)| x != y).count()
    }

    #[test]
    fn a_moved_line_changes_only_the_data() {
        let before = parts(&user(0, "1:1", "a"), &["f", "g"], 1);
        let after = parts(&user(0, "2:1", "a"), &["f", "g"], 1);
        assert!(before.len() > 4);
        assert_eq!(changed(&before, &after), 1);
        assert_ne!(before[0], after[0]);
    }

    #[test]
    fn a_function_added_before_the_others_changes_nothing_else() {
        let before = parts(&user(0, "1:1", "a"), &["f", "g"], 1);
        let renumbered = |text: &str| text.replace("Call_1_", "Call_2_");
        let user = renumbered(&user(1, "1:1", "a"));
        let after = parts_with(&user, &renumbered(RUNTIME), &["new", "f", "g"], 1);
        assert_eq!(changed(&before, &after), 0);
    }

    #[test]
    fn every_function_has_one_home_and_every_use_is_declared() {
        for lines in [1, 5, 1_000_000] {
            let all = parts(&user(0, "1:1", "a"), &["f", "g"], lines);
            let homes: Vec<&str> = all
                .iter()
                .flat_map(|p| p.lines())
                .filter(|l| l.starts_with("define ") && !l.contains("available_externally"))
                .map(|l| symbol_of(l).unwrap())
                .collect();
            let unique: HashSet<&str> = homes.iter().copied().collect();
            assert_eq!((homes.len(), unique.len()), (4, 4));
            for part in &all {
                let m = parse(part).unwrap();
                let mut known: HashSet<&str> = m.globals.iter().map(|g| g.0).collect();
                known.extend(m.functions.iter().map(|f| f.0));
                known.extend(m.declared.iter().map(|d| d.0));
                tokens(part, |sigil, name| {
                    assert!(sigil != '@' || known.contains(name), "{name} in {part}");
                    assert!(sigil != '#' || m.attributes.contains_key(name), "{part}");
                });
            }
        }
    }

    #[test]
    fn functions_with_one_name_stay_apart() {
        let ids = identities(["read", "write", "read"].into_iter());
        assert_ne!(ids[0], ids[2]);
        assert_eq!(ids[0], identities(["read"].into_iter())[0]);
    }

    #[test]
    fn a_declaration_drops_parameter_names_and_keeps_attributes() {
        let head = "define internal zeroext i1 @f(ptr noalias sret(%t) align 8 %0, [2 x i8] %x) #3";
        assert_eq!(
            declaration(head),
            "declare hidden zeroext i1 @f(ptr noalias sret(%t) align 8, [2 x i8]) #3"
        );
    }

    #[test]
    fn unknown_text_is_refused() {
        assert!(parse("something new\n").is_err());
        let odd = "@a = weak global i32 0\n";
        let ids = Identities {
            functions: vec![],
            types: vec![],
        };
        assert!(Split::new(odd, RUNTIME, &ids).is_err());
    }
}
