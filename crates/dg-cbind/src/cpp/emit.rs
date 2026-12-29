use super::types::{Named, Names, Param, Ret, Taken, T};
use super::*;
use std::fmt::Write;

const HELPERS: &str = include_str!("helpers.hpp");

struct Made {
    params: Vec<Param>,
    ret: Ret,
    quiet: bool,
}

fn is_noexcept(spelled: &str) -> bool {
    let after = spelled.rsplit_once(')').map_or("", |(_, after)| after);
    after.split_whitespace().any(|w| w == "noexcept")
}

fn arrow(t: &str) -> String {
    match t {
        "()" => String::new(),
        t => format!(" -> {t}"),
    }
}

impl Gen<'_> {
    pub fn finish(mut self) -> CppBinding {
        let names = self.short_names();
        let (tag, header) = (self.tag.clone(), self.opts.header);
        let mut dg = format!("# binding sinh tự động từ \"{header}\" bởi clang — không sửa tay\n");
        let mut c = format!(
            "#pragma once\n#include <stdbool.h>\n#include <stddef.h>\n#include <stdint.h>\n#ifdef __cplusplus\nextern \"C\" {{\n#endif\nconst char* dgcpp_{tag}_error(void);\nint64_t dgcpp_{tag}_count(void);\n"
        );
        let mut cpp = format!(
            "#include \"{header}\"\n#include \"{header}.dg.h\"\n{HELPERS}extern \"C\" const char* dgcpp_{tag}_error(void) {{ return dgcpp_failed ? dgcpp_why.c_str() : nullptr; }}\nextern \"C\" int64_t dgcpp_{tag}_count(void) {{ return dgcpp_items; }}\n"
        );
        let mut functions_at = HashMap::new();
        self.write_types(&names, &mut dg, &mut c, &mut cpp, &mut functions_at);
        let _ = write!(dg, "\n@extern(\"dgcpp_{tag}_error\")\nfn dgcpp_error() -> ptr[u8]\n\n@extern(\"dgcpp_{tag}_count\")\nfn dgcpp_count() -> i64\n");

        let functions = std::mem::take(&mut self.functions);
        let changing: HashSet<(&str, String)> = functions
            .iter()
            .filter(|f| f.kind != CONST_METHOD)
            .map(|f| (f.path.as_str(), parameter_types(f.node)))
            .collect();
        let is_const_twin = |f: &Function| {
            f.kind == CONST_METHOD && changing.contains(&(&f.path, parameter_types(f.node)))
        };
        let mut overloads: HashMap<&str, usize> = HashMap::new();
        for f in functions.iter().filter(|f| !is_const_twin(f)) {
            *overloads.entry(&f.path).or_default() += 1;
        }
        let constants = self.constants.iter().map(|c| &c.0);
        let mut taken: HashSet<String> = self
            .order
            .iter()
            .chain(constants)
            .map(|p| names[p].clone())
            .collect();
        for (n, f) in functions.iter().enumerate() {
            let made = match self.function(f, &names) {
                Ok(made) => made,
                Err(why) => {
                    self.skip(&names[&f.path], why);
                    continue;
                }
            };
            let mut name = names[&f.path].clone();
            if overloads[f.path.as_str()] > 1 {
                let object = usize::from(matches!(f.kind, Kind::Method { .. }));
                for p in &made.params[object..] {
                    name = format!("{name}_{}", p.tag);
                }
            }
            if is_const_twin(f) {
                name.push_str("_const");
            }
            if !is_ident(&name) || !taken.insert(name.clone()) {
                self.skip(
                    &names[&f.path],
                    format!("trùng tên `{name}` với khai báo khác"),
                );
                continue;
            }
            if let Some(why) = self.opts.rejected.get(&name) {
                self.skip(
                    &names[&f.path],
                    format!("trình biên dịch C++ từ chối lời gọi: {why}"),
                );
                continue;
            }
            let symbol = format!("dgcpp_{tag}_{n}");
            let _ = writeln!(cpp, "#if defined({CHECK_ALL}) || defined({symbol}_used)");
            write_c(&mut c, &mut cpp, f, &symbol, &made);
            functions_at.insert(cpp.lines().count(), name.clone());
            cpp.push_str("#endif\n");
            write_dg(&mut dg, &name, &format!("dgcpp_{n}"), &symbol, &made);
        }
        for (n, (from, to)) in std::mem::take(&mut self.bases).iter().enumerate() {
            let name = format!("{}_as_{}", names[from], names[to]);
            if let Some(why) = self.opts.rejected.get(&name) {
                self.skip(&name, format!("trình biên dịch C++ từ chối: {why}"));
                continue;
            }
            if !taken.insert(name.clone()) {
                self.skip(&name, format!("trùng tên `{name}` với khai báo khác"));
                continue;
            }
            let (a, b) = (self.c_type(from), self.c_type(to));
            let symbol = format!("dgcpp_{tag}_up{n}");
            let _ = writeln!(c, "{b}* {symbol}({a}*);");
            let _ = writeln!(
                cpp,
                "#if defined({CHECK_ALL}) || defined({symbol}_used)\nextern \"C\" {b}* {symbol}({a}* object) {{ return reinterpret_cast<{b}*>(static_cast<::{to}*>(reinterpret_cast<::{from}*>(object))); }}"
            );
            functions_at.insert(cpp.lines().count(), name.clone());
            cpp.push_str("#endif\n");
            let _ = write!(
                dg,
                "\n@extern(\"{symbol}\")\nfn {name}(object: ptr[{}]) -> ptr[{}]\n",
                names[from], names[to]
            );
        }
        c.push_str("#ifdef __cplusplus\n}\n#endif\n");
        CppBinding {
            c_header: c,
            wrapper: cpp,
            binding: Binding {
                dg_src: dg,
                skipped: self.skipped,
                questions: vec![],
                layouts: vec![],
            },
            functions_at,
        }
    }

    fn write_types(
        &self,
        names: &Names,
        dg: &mut String,
        c: &mut String,
        cpp: &mut String,
        types_at: &mut HashMap<usize, String>,
    ) {
        for path in &self.order {
            let own = self.c_type(path);
            let _ = write!(dg, "\n@c_type(\"{own}\")\nstruct {}", names[path]);
            let Named::Plain(fields) = &self.named[path] else {
                dg.push('\n');
                let _ = writeln!(c, "typedef struct {own} {own};");
                continue;
            };
            dg.push_str(":\n");
            let _ = write!(c, "typedef struct {own} {{ ");
            for (field, t) in fields {
                let (dungeon, in_c) = match t {
                    T::Num(p) | T::Enum(_, p) => (p.dg.to_string(), p.c.clone()),
                    T::Plain(p) => (names[p].clone(), self.c_type(p)),
                    _ => continue,
                };
                let _ = writeln!(dg, "    {field}: {dungeon}");
                let _ = write!(c, "{in_c} {field}; ");
                let _ = writeln!(
                    cpp,
                    "static_assert(sizeof({own}) == sizeof(::{path}) && alignof({own}) == alignof(::{path}) && offsetof({own}, {field}) == offsetof(::{path}, {field}), \"layout\");"
                );
                types_at.insert(cpp.lines().count(), format!("::{path}"));
            }
            let _ = writeln!(c, "}} {own};");
        }
        for (path, value, prim) in &self.constants {
            let _ = write!(dg, "\nconst {}: {} = {value}\n", names[path], prim.dg);
        }
    }

    fn function(&self, f: &Function, names: &Names) -> Result<Made, String> {
        let spelled = type_of(f.node);
        if spelled.contains("...") {
            return Err("hàm có số tham số thay đổi (`...`)".into());
        }
        let mut out = vec![];
        let owner = f.owner.clone().unwrap_or_default();
        let object = match self.named.get(&owner) {
            Some(Named::Plain(_)) => T::Plain(owner),
            _ => T::Class(owner),
        };
        match f.kind {
            Kind::Method { fixed } => {
                out.push(self.param("object", &T::Ref(Box::new(object.clone()), fixed), names)?)
            }
            Kind::Delete => {
                out.push(self.param("object", &T::Ptr(Box::new(object.clone()), false), names)?)
            }
            _ => {}
        }
        for (n, p) in params(f.node).iter().enumerate() {
            let mut name = dungeon_name(text(p, "name"));
            let used = out
                .iter()
                .any(|p| p.name == name || p.name.starts_with(&name));
            if !is_ident(&name) || name.starts_with("dgcpp") || used {
                name = format!("a{n}");
            }
            out.push(self.param(&name, &self.read(type_of(p), &f.scope)?, names)?);
        }
        let ret = match f.kind {
            Kind::Delete => T::Void,
            Kind::New => T::Ptr(Box::new(object), false),
            _ => {
                let end = spelled.find('(').unwrap_or(spelled.len());
                self.read(&spelled[..end], &f.scope)?
            }
        };
        Ok(Made {
            params: out,
            ret: self.ret(&ret, names)?,
            quiet: f.kind == Kind::Delete || is_noexcept(spelled),
        })
    }
}

fn write_c(c: &mut String, cpp: &mut String, f: &Function, symbol: &str, made: &Made) {
    let ret = &made.ret;
    let all: Vec<String> = made
        .params
        .iter()
        .flat_map(|p| &p.c)
        .map(|(ty, name)| format!("{ty} {name}"))
        .collect();
    let shown = match all.is_empty() {
        true => "void".to_string(),
        false => all.join(", "),
    };
    let types: Vec<&str> = made
        .params
        .iter()
        .flat_map(|p| &p.c)
        .map(|(ty, _)| ty.as_str())
        .collect();
    let types = match types.is_empty() {
        true => "void".to_string(),
        false => types.join(", "),
    };
    let _ = writeln!(c, "{} {symbol}({types});", ret.c);
    let used: Vec<&str> = made.params.iter().map(|p| p.used.as_str()).collect();
    let owner = f.owner.as_deref().unwrap_or("");
    let call = match f.kind {
        Kind::Free | Kind::Static => format!("::{}({})", f.path, used.join(", ")),
        Kind::New => format!("new ::{owner}({})", used.join(", ")),
        Kind::Delete => format!("delete {}", used[0]),
        Kind::Method { fixed } => {
            let object = match fixed {
                true => format!("static_cast<const ::{owner}&>({})", used[0]),
                false => used[0].to_string(),
            };
            format!("({object}).{}({})", last(&f.path), used[1..].join(", "))
        }
    };
    let value = (ret.made)(&call);
    let (body, end) = match ret.taken {
        Taken::Unit => (format!("{value};"), ""),
        _ => (format!("return {value};"), " return {};"),
    };
    let answer = match made.quiet {
        true => "dgcpp_die",
        false => "dgcpp_fail",
    };
    let _ = writeln!(
        cpp,
        "extern \"C\" {} {symbol}({shown}) {{ DGCPP_TRY {body} DGCPP_CATCH({answer}){end} }}",
        ret.c
    );
}

fn write_dg(dg: &mut String, name: &str, raw: &str, symbol: &str, made: &Made) {
    let (params, ret) = (&made.params, &made.ret);
    let raw_params: Vec<String> = params
        .iter()
        .flat_map(|p| &p.raw)
        .map(|(n, t)| format!("{n}: {t}"))
        .collect();
    let public: Vec<String> = params
        .iter()
        .map(|p| format!("{}: {}", p.name, p.public))
        .collect();
    let given: Vec<String> = params.iter().flat_map(|p| p.given.clone()).collect();
    let answer = match made.quiet {
        true => arrow(&ret.public),
        false => format!(" -> Result[{}, str]", ret.public),
    };
    let kept = match ret.taken {
        Taken::Unit => "",
        _ => "let dgcpp_made = ",
    };
    let no_nul: String = params
        .iter()
        .filter(|p| p.public == "str")
        .map(|p| {
            format!(
                "    if {}.contains(\"\\0\"):\n        panic(\"chuỗi truyền cho C++ có byte 0\")\n",
                p.name
            )
        })
        .collect();
    let _ = write!(
        dg,
        "\n@extern(\"{symbol}\")\nfn {raw}({}){}\n\nfn {name}({}){answer}:\n{no_nul}    unsafe:\n        {kept}{raw}({})\n",
        raw_params.join(", "),
        arrow(&ret.raw),
        public.join(", "),
        given.join(", ")
    );
    if !made.quiet {
        dg.push_str("        let dgcpp_why = dgcpp_error()\n        if not dgcpp_why.is_null():\n            return Err(dgcpp_why.to_str())\n");
    }
    let value = match ret.taken {
        Taken::Unit => "()",
        Taken::Same => "dgcpp_made",
        Taken::Text => "dgcpp_made.to_str()",
        Taken::Items => {
            let _ = write!(
                dg,
                "        var dgcpp_all: {} = []\n        for dgcpp_i in range(dgcpp_count()):\n            dgcpp_all.push(dgcpp_made.offset(dgcpp_i).read())\n",
                ret.public
            );
            "dgcpp_all"
        }
    };
    let _ = match (made.quiet, &ret.taken) {
        (true, Taken::Unit) => Ok(()),
        (true, _) => writeln!(dg, "        return {value}"),
        (false, _) => writeln!(dg, "        return Ok({value})"),
    };
}
