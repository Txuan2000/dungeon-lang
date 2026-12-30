use dg_cgen::Layouts;
use dg_ir::*;
use std::collections::HashMap;
use std::fmt::Write;

const FIRST_ID: usize = 100;
const COMPILE_UNIT: usize = FIRST_ID;
const NO_EXPRESSION: &str = "!DIExpression()";
const VALUE_AT_ADDRESS: &str = "!DIExpression(DW_OP_deref)";
const POINTER_BITS: u32 = 64;

struct SourceLoc<'a> {
    file: &'a str,
    line: u32,
    column: u32,
}

fn parse_loc(loc: &str) -> Option<SourceLoc<'_>> {
    let (rest, column) = loc.rsplit_once(':')?;
    let (file, line) = rest.rsplit_once(':')?;
    Some(SourceLoc {
        file,
        line: line.parse().ok()?,
        column: column.parse().ok()?,
    })
}

fn first_loc(stmts: &[Stmt]) -> Option<&str> {
    stmts.iter().find_map(|s| match s {
        Stmt::Eval(Rvalue::Builtin(Builtin::SetLoc, args, _)) => match args.first() {
            Some(Operand::Const(Const::Str(loc))) => Some(loc.as_str()),
            _ => None,
        },
        Stmt::If { then, els, .. } => first_loc(then).or_else(|| first_loc(els)),
        Stmt::Loop(body) => first_loc(body),
        Stmt::Switch { cases, default, .. } => cases
            .iter()
            .find_map(|(_, body)| first_loc(body))
            .or_else(|| first_loc(default)),
        _ => None,
    })
}

fn quoted(s: &str) -> String {
    let mut o = String::from("\"");
    for b in s.bytes() {
        if matches!(b, b' '..=b'~') && b != b'"' && b != b'\\' {
            o.push(b as char);
        } else {
            let _ = write!(o, "\\{b:02X}");
        }
    }
    o.push('"');
    o
}

fn is_compiler_temporary(name: &str) -> bool {
    name.starts_with('$')
}

#[derive(Clone, Copy, Debug)]
pub enum DebugFormat {
    CodeView,
    Dwarf,
}

#[derive(Clone)]
pub struct FuncDebug {
    subprogram: usize,
    file: usize,
    position: usize,
    variables: HashMap<LocalId, usize>,
}

impl FuncDebug {
    pub fn definition(&self) -> String {
        format!(" !dbg !{}", self.subprogram)
    }

    pub fn attachment(&self) -> String {
        format!(", !dbg !{}", self.position)
    }

    pub fn value_unknown(&self, local: LocalId, scalar: &str) -> Option<String> {
        let variable = self.variables.get(&local)?;
        Some(format!(
            "#dbg_value({scalar} poison, !{variable}, {NO_EXPRESSION}, !{})",
            self.position
        ))
    }
}

pub struct DebugInfo {
    source_root: String,
    nodes: String,
    next: usize,
    files: HashMap<String, usize>,
    types: HashMap<Ty, usize>,
    positions: HashMap<(usize, u32, u32), usize>,
    foreign_scopes: HashMap<(usize, usize), usize>,
}

impl DebugInfo {
    pub fn new(p: &Program, source_root: &str) -> Self {
        let mut d = DebugInfo {
            source_root: source_root.to_string(),
            nodes: String::new(),
            next: COMPILE_UNIT + 1,
            files: HashMap::new(),
            types: HashMap::new(),
            positions: HashMap::new(),
            foreign_scopes: HashMap::new(),
        };
        let main_file = first_loc(&p.funcs[p.entry].body)
            .and_then(parse_loc)
            .map_or("<unknown>", |l| l.file);
        let file = d.file(main_file);
        d.define(
            COMPILE_UNIT,
            format!("distinct !DICompileUnit(language: DW_LANG_C11, file: !{file}, producer: \"dg\", isOptimized: true, runtimeVersion: 0, emissionKind: FullDebug)"),
        );
        d
    }

    pub fn module(&mut self, format: DebugFormat) -> String {
        let format = self.node(match format {
            DebugFormat::CodeView => "!{i32 2, !\"CodeView\", i32 1}",
            DebugFormat::Dwarf => "!{i32 7, !\"Dwarf Version\", i32 4}",
        });
        let version = self.node("!{i32 2, !\"Debug Info Version\", i32 3}");
        format!(
            "!llvm.dbg.cu = !{{!{COMPILE_UNIT}}}\n!llvm.module.flags = !{{!{format}, !{version}}}\n{}",
            self.nodes
        )
    }

    fn reserve(&mut self) -> usize {
        self.next += 1;
        self.next - 1
    }

    fn define(&mut self, id: usize, body: impl AsRef<str>) {
        let _ = writeln!(self.nodes, "!{id} = {}", body.as_ref());
    }

    fn node(&mut self, body: impl AsRef<str>) -> usize {
        let id = self.reserve();
        self.define(id, body);
        id
    }

    fn list(&mut self, ids: &[usize]) -> usize {
        let refs: Vec<String> = ids.iter().map(|i| format!("!{i}")).collect();
        self.node(format!("!{{{}}}", refs.join(", ")))
    }

    fn file(&mut self, name: &str) -> usize {
        if let Some(&id) = self.files.get(name) {
            return id;
        }
        let in_project = !name.starts_with('<') && !std::path::Path::new(name).is_absolute();
        let directory = if in_project { &self.source_root } else { "" };
        let body = format!(
            "!DIFile(filename: {}, directory: {})",
            quoted(name),
            quoted(directory)
        );
        let id = self.node(body);
        self.files.insert(name.to_string(), id);
        id
    }

    fn position(&mut self, scope: usize, line: u32, column: u32) -> usize {
        if let Some(&id) = self.positions.get(&(scope, line, column)) {
            return id;
        }
        let id = self.node(format!(
            "!DILocation(line: {line}, column: {column}, scope: !{scope})"
        ));
        self.positions.insert((scope, line, column), id);
        id
    }

    pub fn function(
        &mut self,
        lay: &mut Layouts,
        p: &Program,
        f: &Func,
        symbol: &str,
    ) -> Option<FuncDebug> {
        let mut signature = vec![match f.ret {
            Ty::Unit | Ty::Never => "null".to_string(),
            _ => format!("!{}", self.ty(lay, p, &f.ret)),
        }];
        for &l in &f.params {
            signature.push(format!("!{}", self.ty(lay, p, &f.locals[l].ty)));
        }
        self.subprogram(f, &f.name, symbol, &signature.join(", "), "")
    }

    pub fn adapter(&mut self, f: &Func, symbol: &str) -> Option<FuncDebug> {
        self.subprogram(f, symbol, symbol, "null", ", flags: DIFlagArtificial")
    }

    fn subprogram(
        &mut self,
        f: &Func,
        name: &str,
        symbol: &str,
        signature: &str,
        flags: &str,
    ) -> Option<FuncDebug> {
        let loc = first_loc(&f.body).and_then(parse_loc)?;
        let file = self.file(loc.file);
        let types = self.node(format!("!{{{signature}}}"));
        let ty = self.node(format!("!DISubroutineType(types: !{types})"));
        let line = loc.line;
        let subprogram = self.node(format!(
            "distinct !DISubprogram(name: {}, linkageName: {}, scope: !{file}, file: !{file}, line: {line}, type: !{ty}, scopeLine: {line}{flags}, spFlags: DISPFlagDefinition | DISPFlagOptimized, unit: !{COMPILE_UNIT})",
            quoted(name),
            quoted(symbol)
        ));
        Some(FuncDebug {
            subprogram,
            file,
            position: self.position(subprogram, line, loc.column),
            variables: HashMap::new(),
        })
    }

    pub fn move_to(&mut self, at: &mut FuncDebug, loc: &str) {
        let Some(loc) = parse_loc(loc) else { return };
        let file = self.file(loc.file);
        let scope = if file == at.file {
            at.subprogram
        } else if let Some(&id) = self.foreign_scopes.get(&(at.subprogram, file)) {
            id
        } else {
            let id = self.node(format!(
                "!DILexicalBlockFile(scope: !{}, file: !{file}, discriminator: 0)",
                at.subprogram
            ));
            self.foreign_scopes.insert((at.subprogram, file), id);
            id
        };
        at.position = self.position(scope, loc.line, loc.column);
    }

    pub fn declare(
        &mut self,
        lay: &mut Layouts,
        p: &Program,
        at: &mut FuncDebug,
        f: &Func,
        id: LocalId,
        slot: &str,
    ) -> Option<String> {
        let local = &f.locals[id];
        if is_compiler_temporary(&local.name) {
            return None;
        }
        let ty = self.ty(lay, p, &local.ty);
        let parameter = f.params.iter().position(|&p| p == id);
        let arg = parameter.map_or(String::new(), |n| format!("arg: {}, ", n + 1));
        let variable = self.node(format!(
            "!DILocalVariable(name: {}, {arg}scope: !{}, file: !{}, type: !{ty})",
            quoted(&local.name),
            at.subprogram,
            at.file
        ));
        let (record, expression) = if local.ty.is_copy() && crate::lt(&local.ty).is_some() {
            at.variables.insert(id, variable);
            ("#dbg_declare", NO_EXPRESSION)
        } else {
            ("#dbg_value", VALUE_AT_ADDRESS)
        };
        Some(format!(
            "{record}(ptr {slot}, !{variable}, {expression}, !{})",
            at.position
        ))
    }

    fn basic(&mut self, name: &str, bits: u32, encoding: &str) -> usize {
        self.node(format!(
            "!DIBasicType(name: \"{name}\", size: {bits}, encoding: {encoding})"
        ))
    }

    fn pointer_to(&mut self, base: Option<usize>) -> usize {
        let base = base.map_or("null".to_string(), |b| format!("!{b}"));
        self.node(format!(
            "!DIDerivedType(tag: DW_TAG_pointer_type, baseType: {base}, size: {POINTER_BITS})"
        ))
    }

    fn aggregate(
        &mut self,
        id: usize,
        tag: &str,
        name: &str,
        bytes: u32,
        members: &[(String, usize, u32, u32)],
    ) {
        let members: Vec<usize> = members
            .iter()
            .map(|(name, ty, size, offset)| {
                self.node(format!(
                    "!DIDerivedType(tag: DW_TAG_member, name: {}, scope: !{id}, baseType: !{ty}, size: {}, offset: {})",
                    quoted(name),
                    u64::from(*size) * 8,
                    u64::from(*offset) * 8
                ))
            })
            .collect();
        let elements = self.list(&members);
        self.define(
            id,
            format!(
                "distinct !DICompositeType(tag: {tag}, name: {}, size: {}, elements: !{elements})",
                quoted(name),
                u64::from(bytes) * 8
            ),
        );
    }

    fn words(&mut self, id: usize, name: &str, words: &[(&str, usize)]) {
        let members: Vec<_> = words
            .iter()
            .zip((0..).step_by(8))
            .map(|((name, ty), offset)| (name.to_string(), *ty, 8, offset))
            .collect();
        let bytes = 8 * words.len() as u32;
        self.aggregate(id, "DW_TAG_structure_type", name, bytes, &members);
    }

    fn ty(&mut self, lay: &mut Layouts, p: &Program, t: &Ty) -> usize {
        if let Some(&id) = self.types.get(t) {
            return id;
        }
        let int = Ty::Int(IntTy::I64);
        let id = match t {
            Ty::Bool => self.basic("bool", 8, "DW_ATE_boolean"),
            Ty::Char => self.basic("char", 32, "DW_ATE_UTF"),
            Ty::Int(k) => {
                let name = type_name(p, t);
                let encoding = if k.signed() {
                    "DW_ATE_signed"
                } else {
                    "DW_ATE_unsigned"
                };
                self.basic(&name, k.bits(), encoding)
            }
            Ty::Float(FloatTy::F32) => self.basic("f32", 32, "DW_ATE_float"),
            Ty::Float(FloatTy::F64) => self.basic("float", 64, "DW_ATE_float"),
            _ => self.reserve(),
        };
        self.types.insert(t.clone(), id);
        match t {
            Ty::Bool | Ty::Char | Ty::Int(_) | Ty::Float(_) => {}
            Ty::Str => {
                let byte = self.basic("char", 8, "DW_ATE_signed_char");
                let bytes = self.pointer_to(Some(byte));
                let int = self.ty(lay, p, &int);
                let count = self.pointer_to(Some(int));
                self.words(id, "str", &[("ptr", bytes), ("len", int), ("rc", count)]);
            }
            Ty::List(e) => {
                let e = self.ty(lay, p, e);
                let data = self.pointer_to(Some(e));
                let int = self.ty(lay, p, &int);
                let name = type_name(p, t);
                self.words(id, &name, &[("data", data), ("len", int), ("cap", int)]);
            }
            Ty::Dict(k, v) => {
                let k = self.ty(lay, p, k);
                let keys = self.pointer_to(Some(k));
                let v = self.ty(lay, p, v);
                let vals = self.pointer_to(Some(v));
                let int = self.ty(lay, p, &int);
                let ints = self.pointer_to(Some(int));
                let name = type_name(p, t);
                self.words(
                    id,
                    &name,
                    &[
                        ("keys", keys),
                        ("vals", vals),
                        ("len", int),
                        ("used", int),
                        ("cap", int),
                        ("idx", ints),
                        ("icap", int),
                        ("dead", ints),
                    ],
                );
            }
            Ty::Fn(..) => {
                let opaque = self.pointer_to(None);
                let int = self.ty(lay, p, &int);
                self.words(id, "fn", &[("code", opaque), ("env", opaque), ("envn", int)]);
            }
            Ty::Array(e, n) => {
                let (size, _) = lay.size_align(t);
                let e = self.ty(lay, p, e);
                let range = self.node(format!("!DISubrange(count: {n})"));
                let ranges = self.list(&[range]);
                self.define(
                    id,
                    format!(
                        "!DICompositeType(tag: DW_TAG_array_type, baseType: !{e}, size: {}, elements: !{ranges})",
                        u64::from(size) * 8
                    ),
                );
            }
            Ty::Adt(def) if lay.laid_out(t) => self.adt(lay, p, id, *def),
            Ty::Adt(def) => self.define(
                id,
                format!(
                    "!DICompositeType(tag: DW_TAG_structure_type, name: {}, flags: DIFlagFwdDecl)",
                    quoted(&p.types[*def].name)
                ),
            ),
            Ty::Ref(to) | Ty::Ptr(to) => {
                let to = match **to {
                    Ty::Unit | Ty::Never => "null".to_string(),
                    _ => format!("!{}", self.ty(lay, p, to)),
                };
                self.define(
                    id,
                    format!("!DIDerivedType(tag: DW_TAG_pointer_type, baseType: {to}, size: {POINTER_BITS})"),
                );
            }
            _ => self.define(
                id,
                format!("!DIDerivedType(tag: DW_TAG_pointer_type, baseType: null, size: {POINTER_BITS})"),
            ),
        }
        id
    }

    fn adt(&mut self, lay: &mut Layouts, p: &Program, id: usize, def: TypeId) {
        let td = &p.types[def];
        let layout = lay.adt(def);
        let mut members = vec![];
        let mut tag = "DW_TAG_structure_type";
        match &td.kind {
            TypeDefKind::Struct { fields, .. } => {
                if td.c_union {
                    tag = "DW_TAG_union_type";
                }
                for ((name, t), offset) in fields.iter().zip(&layout.fields) {
                    let ty = self.ty(lay, p, t);
                    members.push((name.clone(), ty, lay.size_align(t).0, *offset));
                }
            }
            TypeDefKind::Enum { variants } => {
                let names: Vec<usize> = variants
                    .iter()
                    .enumerate()
                    .map(|(n, (name, _))| {
                        self.node(format!("!DIEnumerator(name: {}, value: {n})", quoted(name)))
                    })
                    .collect();
                let names = self.list(&names);
                let base = self.ty(lay, p, &Ty::Int(IntTy::U32));
                let kind = self.node(format!(
                    "distinct !DICompositeType(tag: DW_TAG_enumeration_type, name: {}, baseType: !{base}, size: 32, elements: !{names})",
                    quoted(&format!("{}.tag", td.name))
                ));
                members.push(("tag".to_string(), kind, 4, 0));
                for ((name, payload), offsets) in variants.iter().zip(&layout.variants) {
                    for (n, (t, offset)) in payload.iter().zip(offsets).enumerate() {
                        let ty = self.ty(lay, p, t);
                        members.push((format!("{name}_{n}"), ty, lay.size_align(t).0, *offset));
                    }
                }
            }
        }
        self.aggregate(id, tag, &td.name, layout.size, &members);
    }
}

fn type_name(p: &Program, t: &Ty) -> String {
    match t {
        Ty::Unit | Ty::Never => "()".into(),
        Ty::Bool => "bool".into(),
        Ty::Char => "char".into(),
        Ty::Int(IntTy::I64) => "int".into(),
        Ty::Int(k) => format!("{}{}", if k.signed() { 'i' } else { 'u' }, k.bits()),
        Ty::Float(FloatTy::F32) => "f32".into(),
        Ty::Float(FloatTy::F64) => "float".into(),
        Ty::Str => "str".into(),
        Ty::List(e) => format!("list[{}]", type_name(p, e)),
        Ty::Dict(k, v) => format!("dict[{}, {}]", type_name(p, k), type_name(p, v)),
        Ty::Array(e, n) => format!("array[{}, {n}]", type_name(p, e)),
        Ty::Adt(id) => p.types[*id].name.clone(),
        Ty::Ref(t) => type_name(p, t),
        Ty::Ptr(t) => format!("ptr[{}]", type_name(p, t)),
        Ty::JoinHandle(t) => format!("thread[{}]", type_name(p, t)),
        Ty::Sender(t) => format!("Sender[{}]", type_name(p, t)),
        Ty::Receiver(t) => format!("Receiver[{}]", type_name(p, t)),
        Ty::Rc(t, _) => format!("Rc[{}]", type_name(p, t)),
        Ty::Weak(t) => format!("Weak[{}]", type_name(p, t)),
        Ty::Scope => "Scope".into(),
        Ty::Fn(..) | Ty::CFn(..) | Ty::Clo(..) => "fn".into(),
    }
}
