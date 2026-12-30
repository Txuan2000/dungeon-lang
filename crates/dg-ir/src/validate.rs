//! Structural + type validation of a `Program`, so frontend lowering bugs surface as readable
//! errors instead of C compile errors or UB in a backend.
//!
//! Error format: `"<func name>: <stmt path>: <problem>"`, e.g. `main: body[3].then[0]: ...`.
//! Paths: `body[i]`, then `.then[i]` / `.els[i]` / `.loop[i]` / `.cases[k][i]` / `.default[i]`.
//! Type-level errors: `"type `Name`: <problem>"`; function-level: `"<func>: sig: <problem>"`.
//! Strict about borrows: `Field`/`VariantField`/`Index`/`Tag`/`Switch` need an explicit `Deref`
//! when the place is a `Ref`, and builtins take exactly the types in the `Builtin` doc table.

use crate::*;

/// `Some(T)`: the function is async (`AsyncFn` marker first); `T` is the result type, `Unit` when the
/// marker says the future is a unit one (then its `Receiver[u8]` carries a dummy 0).
pub fn async_out(f: &Func) -> Option<Ty> {
    let Some(Stmt::Eval(Rvalue::Builtin(Builtin::AsyncFn, args, _))) = f.body.first() else {
        return None;
    };
    match (&f.ret, args.as_slice()) {
        (Ty::Receiver(_), [Operand::Const(Const::Bool(true))]) => Some(Ty::Unit),
        (Ty::Receiver(t), _) => Some((**t).clone()),
        _ => None,
    }
}

pub fn validate(p: &Program) -> Result<(), Vec<String>> {
    let mut errs = Vec::new();
    check_entry(p, &mut errs);
    check_all(p, errs)
}

pub fn validate_without_entry(p: &Program) -> Result<(), Vec<String>> {
    check_all(p, Vec::new())
}

fn check_all(p: &Program, mut errs: Vec<String>) -> Result<(), Vec<String>> {
    check_types(p, &mut errs);
    for (i, h) in p.c_headers.iter().enumerate() {
        if h.is_empty() || h.contains(['"', '\n', '\r', '\0']) || p.c_headers[..i].contains(h) {
            errs.push(format!("program: bad or duplicate c_header {h:?}"));
        }
    }
    for (name, fid) in &p.tests {
        match p.funcs.get(*fid) {
            None => errs.push(format!("program: test `{name}`: FuncId {fid} out of range")),
            Some(f)
                if !f.params.is_empty()
                    || (f.ret != Ty::Unit && async_out(f) != Some(Ty::Unit))
                    || !f.captures.is_empty() =>
            {
                errs.push(format!(
                    "{}: sig: test function must be `fn()` with no captures",
                    f.name
                ))
            }
            _ => {}
        }
    }
    check_exports(p, &mut errs);
    for f in &p.funcs {
        Cx {
            p,
            f,
            errs: &mut errs,
            loops: 0,
        }
        .func();
    }
    if errs.is_empty() {
        Ok(())
    } else {
        Err(errs)
    }
}

/// Types an `@export_python` signature may use (see `Program::exports`): int, float, bool, str,
/// list of those types, dict with int/str keys, tuple, `Option[T]` (T not an Option) and a plain
/// struct whose fields are such types. `stack` holds the ADTs being expanded (no recursion).
fn py_ty(p: &Program, t: &Ty, stack: &mut Vec<TypeId>) -> bool {
    match t {
        Ty::Int(IntTy::I64) | Ty::Float(FloatTy::F64) | Ty::Bool | Ty::Str => true,
        Ty::List(e) => py_ty(p, e, stack),
        Ty::Dict(k, v) => matches!(**k, Ty::Int(IntTy::I64) | Ty::Str) && py_ty(p, v, stack),
        Ty::Adt(id) => {
            let Some(td) = p.types.get(*id) else {
                return false;
            };
            if td.c_name.is_some() || stack.contains(id) {
                return false;
            }
            stack.push(*id);
            let r = match &td.kind {
                TypeDefKind::Struct { fields, is_tuple } => {
                    (!*is_tuple || !fields.is_empty())
                        && fields.iter().all(|(_, t)| py_ty(p, t, stack))
                }
                TypeDefKind::Enum { variants } => {
                    td.name.starts_with("Option[")
                        && matches!(&variants[..], [(s, a), (n, b)]
                            if s == "Some" && n == "None" && a.len() == 1 && b.is_empty()
                                && !matches!(&a[0], Ty::Adt(o) if p.types.get(*o).is_some_and(|o| o.name.starts_with("Option[")))
                                && py_ty(p, &a[0], stack))
                }
            };
            stack.pop();
            r
        }
        _ => false,
    }
}

fn check_exports(p: &Program, errs: &mut Vec<String>) {
    for (i, (name, fid)) in p.exports.iter().enumerate() {
        if p.exports[..i].iter().any(|(n, _)| n == name) {
            errs.push(format!("program: duplicate export `{name}`"));
        }
        let Some(f) = p.funcs.get(*fid) else {
            errs.push(format!(
                "program: export `{name}`: FuncId {fid} out of range"
            ));
            continue;
        };
        let ok_param = |t: &Ty| match t {
            Ty::Ref(i) => py_ty(p, i, &mut vec![]),
            t => matches!(t, Ty::Int(IntTy::I64) | Ty::Float(FloatTy::F64) | Ty::Bool),
        };
        let ok_ret = f.ret == Ty::Unit || py_ty(p, &f.ret, &mut vec![]);
        let ok = f.captures.is_empty()
            && ok_ret
            && f.extern_c.is_none()
            && f.params.iter().all(|&l| ok_param(&f.locals[l].ty));
        if !ok {
            errs.push(format!(
                "{}: sig: export `{name}` has a type Python cannot take",
                f.name
            ));
        }
    }
}

/// Readable type name for messages.
pub fn show(p: &Program, t: &Ty) -> String {
    match t {
        Ty::Array(e, n) => format!("array[{}, {n}]", show(p, e)),
        Ty::CFn(ps, r) => format!(
            "cfn({}) -> {}",
            ps.iter().map(|t| show(p, t)).collect::<Vec<_>>().join(", "),
            show(p, r)
        ),
        Ty::Unit => "unit".into(),
        Ty::Never => "never".into(),
        Ty::Bool => "bool".into(),
        Ty::Char => "char".into(),
        Ty::Int(IntTy::I64) => "int".into(),
        Ty::Int(k) => format!("{}{}", if k.signed() { "i" } else { "u" }, k.bits()),
        Ty::Float(FloatTy::F64) => "float".into(),
        Ty::Float(FloatTy::F32) => "f32".into(),
        Ty::Str => "str".into(),
        Ty::List(e) => format!("list[{}]", show(p, e)),
        Ty::Dict(k, v) => format!("dict[{}, {}]", show(p, k), show(p, v)),
        Ty::Adt(id) => p
            .types
            .get(*id)
            .map_or(format!("<bad TypeId {id}>"), |t| t.name.clone()),
        Ty::Ref(i) => format!("&{}", show(p, i)),
        Ty::Ptr(i) => format!("ptr[{}]", show(p, i)),
        Ty::Fn(ps, r) => format!(
            "fn({}) -> {}",
            ps.iter().map(|t| show(p, t)).collect::<Vec<_>>().join(", "),
            show(p, r)
        ),
        Ty::Clo(ps, r) => format!(
            "clo({}) -> {}",
            ps.iter().map(|t| show(p, t)).collect::<Vec<_>>().join(", "),
            show(p, r)
        ),
        Ty::Scope => "thread.Scope".into(),
        Ty::JoinHandle(t) => format!("thread.JoinHandle[{}]", show(p, t)),
        Ty::Sender(t) => format!("thread.Sender[{}]", show(p, t)),
        Ty::Receiver(t) => format!("thread.Receiver[{}]", show(p, t)),
        Ty::Rc(t, atomic) => format!("{}[{}]", if *atomic { "Arc" } else { "Rc" }, show(p, t)),
        Ty::Weak(t) => format!("Weak[{}]", show(p, t)),
    }
}

/// Every TypeId in range; Unit/Never only where `allow_unit` (top level of a return type).
fn check_ty(p: &Program, t: &Ty, allow_unit: bool) -> Result<(), String> {
    match t {
        Ty::Unit | Ty::Never if !allow_unit => Err(format!("`{}` not allowed here", show(p, t))),
        Ty::Adt(id) if *id >= p.types.len() => Err(format!(
            "TypeId {id} out of range ({} types)",
            p.types.len()
        )),
        Ty::List(i) | Ty::Ref(i) | Ty::Sender(i) | Ty::Receiver(i) | Ty::Rc(i, _) => {
            check_ty(p, i, false)
        }
        Ty::Weak(r) if !matches!(**r, Ty::Rc(..)) => Err(format!(
            "`{}`: expects Weak[Rc[T]]/Weak[Arc[T]]",
            show(p, t)
        )),
        Ty::Weak(r) => check_ty(p, r, false),
        Ty::JoinHandle(r) => check_ty(p, r, true),
        Ty::Fn(ps, r) | Ty::Clo(ps, r) => {
            for t in ps {
                check_ty(p, t, false)?;
            }
            check_ty(p, r, true)
        }
        Ty::Ptr(i) => {
            if !matches!(**i, Ty::Int(_) | Ty::Float(_) | Ty::Bool | Ty::Ptr(_))
                && !is_c_struct(p, i)
            {
                return Err(format!(
                    "ptr pointee must be a number/bool/ptr/C struct, got `{}`",
                    show(p, i)
                ));
            }
            check_ty(p, i, false)
        }
        Ty::Array(e, n) => {
            if *n == 0 {
                return Err("array length must be > 0".into());
            }
            if !is_array_elem(p, e) {
                return Err(format!(
                    "array element must be a number/bool/ptr/C struct/array, got `{}`",
                    show(p, e)
                ));
            }
            check_ty(p, e, false)
        }
        Ty::CFn(ps, r) => {
            for (i, t) in ps.iter().chain(std::iter::once(&**r)).enumerate() {
                let unit_ret = i == ps.len() && **r == Ty::Unit;
                if !unit_ret && !is_c_scalar(p, t) {
                    return Err(format!(
                        "cfn param/return must be a number/bool/ptr/C struct, got `{}`",
                        show(p, t)
                    ));
                }
                check_ty(p, t, true)?;
            }
            Ok(())
        }
        Ty::Dict(k, v) => {
            if !matches!(**k, Ty::Int(_) | Ty::Bool | Ty::Char | Ty::Str) {
                return Err(format!(
                    "dict key type must be int/bool/char/str, got `{}`",
                    show(p, k)
                ));
            }
            check_ty(p, v, false)
        }
        _ => Ok(()),
    }
}

/// `Adt` of a C struct (`TypeDef.c_name`).
fn is_c_struct(p: &Program, t: &Ty) -> bool {
    matches!(t, Ty::Adt(id) if p.types.get(*id).is_some_and(|td| td.c_name.is_some()))
}

/// Duplicated bitwise, never dropped: Copy types, C structs, join handles (Drop = no-op).
fn is_pod(p: &Program, t: &Ty) -> bool {
    t.is_copy() || is_c_struct(p, t) || matches!(t, Ty::JoinHandle(_))
}

/// Scalar that crosses the C ABI as is (C struct fields, c_abi params/returns).
fn is_c_scalar(p: &Program, t: &Ty) -> bool {
    matches!(
        t,
        Ty::Int(_) | Ty::Float(_) | Ty::Bool | Ty::Ptr(_) | Ty::CFn(..)
    ) || is_c_struct(p, t)
}

/// Element of `Ty::Array`: scalar, C struct, or another array.
fn is_array_elem(p: &Program, t: &Ty) -> bool {
    is_c_scalar(p, t) || matches!(t, Ty::Array(e, _) if is_array_elem(p, e))
}

fn fields_of(td: &TypeDef) -> Vec<&Ty> {
    match &td.kind {
        TypeDefKind::Struct { fields, .. } => fields.iter().map(|(_, t)| t).collect(),
        TypeDefKind::Enum { variants } => variants.iter().flat_map(|(_, ts)| ts.iter()).collect(),
    }
}

fn check_entry(p: &Program, errs: &mut Vec<String>) {
    if p.entry >= p.funcs.len() {
        errs.push(format!(
            "program: entry FuncId {} out of range ({} funcs)",
            p.entry,
            p.funcs.len()
        ));
    } else if p.exports.is_empty() {
        let e = &p.funcs[p.entry];
        let unit_main = e.ret == Ty::Unit || async_out(e) == Some(Ty::Unit);
        if !e.params.is_empty() || !unit_main || !e.captures.is_empty() {
            errs.push(format!(
                "{}: sig: entry function must take no params and return unit",
                e.name
            ));
        }
    }
}

fn check_types(p: &Program, errs: &mut Vec<String>) {
    for td in &p.types {
        for t in fields_of(td) {
            if let Err(e) = check_ty(p, t, false) {
                errs.push(format!("type `{}`: field: {e}", td.name));
            }
        }
        if td.c_name.is_some() {
            match &td.kind {
                TypeDefKind::Struct {
                    fields,
                    is_tuple: false,
                } => {
                    for (n, t) in fields {
                        if !(is_c_scalar(p, t)
                            || matches!(t, Ty::Array(..)) && check_ty(p, t, false).is_ok())
                        {
                            errs.push(format!(
                                "type `{}`: C struct field `{n}` must be a number/bool/ptr/C struct, got `{}`",
                                td.name,
                                show(p, t)
                            ));
                        }
                    }
                }
                _ => errs.push(format!(
                    "type `{}`: c_name only allowed on a (non-tuple) struct",
                    td.name
                )),
            }
        }
        if td.c_union && td.c_name.is_none() {
            errs.push(format!("type `{}`: c_union requires c_name", td.name));
        }
        if let TypeDefKind::Enum { variants } = &td.kind {
            let names: Vec<(&str, usize)> = variants
                .iter()
                .map(|(n, ts)| (n.as_str(), ts.len()))
                .collect();
            let want: Option<&[(&str, usize)]> = if td.name.starts_with("Option[") {
                Some(&[("Some", 1), ("None", 0)])
            } else if td.name.starts_with("Result[") {
                Some(&[("Ok", 1), ("Err", 1)])
            } else {
                None
            };
            if let Some(w) = want {
                if names != w {
                    errs.push(format!(
                        "type `{}`: layout must be {w:?}, got {names:?}",
                        td.name
                    ));
                }
            }
        }
    }
    // By-value containment cycles (infinite size).
    fn visit(p: &Program, id: usize, st: &mut Vec<u8>, errs: &mut Vec<String>) {
        match st[id] {
            1 => {
                errs.push(format!(
                    "type `{}`: contains itself by value",
                    p.types[id].name
                ));
                return;
            }
            2 => return,
            _ => {}
        }
        st[id] = 1;
        for t in fields_of(&p.types[id]) {
            if let Ty::Adt(d) = t {
                if *d < p.types.len() {
                    visit(p, *d, st, errs);
                }
            }
        }
        st[id] = 2;
    }
    let mut st = vec![0u8; p.types.len()];
    for id in 0..p.types.len() {
        visit(p, id, &mut st, errs);
    }
}

fn param_tys(f: &Func) -> Vec<Ty> {
    f.params
        .iter()
        .map(|&l| f.locals.get(l).map_or(Ty::Unit, |l| l.ty.clone()))
        .collect()
}

fn is_int(t: &Ty) -> bool {
    matches!(t, Ty::Int(_))
}

const INT: Ty = Ty::Int(IntTy::I64);

struct Cx<'a> {
    p: &'a Program,
    f: &'a Func,
    errs: &'a mut Vec<String>,
    loops: usize,
}

type R<T> = Result<T, String>;

impl<'a> Cx<'a> {
    fn show(&self, t: &Ty) -> String {
        show(self.p, t)
    }

    fn func(&mut self) {
        let f = self.f;
        let sig = |e: String| format!("{}: sig: {e}", f.name);
        if let Err(e) = check_ty(self.p, &f.ret, true) {
            self.errs.push(sig(format!("return type: {e}")));
        }
        for (i, l) in f.locals.iter().enumerate() {
            if let Err(e) = check_ty(self.p, &l.ty, false) {
                self.errs.push(sig(format!("local {i} `{}`: {e}", l.name)));
            }
        }
        for (n, &pi) in f.params.iter().enumerate() {
            if pi >= f.locals.len() {
                self.errs.push(sig(format!(
                    "param {n}: LocalId {pi} out of range ({} locals)",
                    f.locals.len()
                )));
            } else if f.params[..n].contains(&pi) {
                self.errs
                    .push(sig(format!("param {n}: LocalId {pi} listed twice")));
            }
        }
        for (n, &c) in f.captures.iter().enumerate() {
            match f.locals.get(c) {
                None => self.errs.push(sig(format!(
                    "capture {n}: LocalId {c} out of range ({} locals)",
                    f.locals.len()
                ))),
                Some(l) if !matches!(l.ty, Ty::Ref(_)) => self.errs.push(sig(format!(
                    "capture {n}: local {c} `{}` must be a Ref, got `{}`",
                    l.name,
                    self.show(&l.ty)
                ))),
                _ if f.params.contains(&c) || f.captures[..n].contains(&c) => self.errs.push(sig(
                    format!("capture {n}: local {c} is a param or listed twice"),
                )),
                _ => {}
            }
        }
        if f.extern_c.is_some() && !f.captures.is_empty() {
            self.errs
                .push(sig("extern_c function cannot have captures".into()));
        }
        if f.extern_c.is_some() && !f.body.is_empty() {
            self.errs
                .push(sig("extern_c function must have an empty body".into()));
        }
        if f.c_abi {
            let p = self.p;
            if f.extern_c.is_none() {
                self.errs
                    .push(sig("c_abi function must be extern_c".into()));
            }
            if !(f.ret == Ty::Unit || is_c_scalar(p, &f.ret)) {
                self.errs.push(sig(format!(
                    "c_abi return type `{}` not allowed",
                    self.show(&f.ret)
                )));
            }
            for (n, t) in f
                .params
                .iter()
                .filter_map(|&l| f.locals.get(l))
                .map(|l| &l.ty)
                .enumerate()
            {
                let ok = match t {
                    Ty::Str => true,
                    Ty::Ref(i) => is_c_struct(p, i),
                    Ty::CFn(..) => true,
                    t => is_c_scalar(p, t),
                };
                if !ok {
                    self.errs.push(sig(format!(
                        "c_abi param {n} type `{}` not allowed",
                        self.show(t)
                    )));
                }
            }
        }
        self.block(&f.body, "body");
    }

    fn block(&mut self, stmts: &[Stmt], path: &str) {
        for (i, s) in stmts.iter().enumerate() {
            let path = format!("{path}[{i}]");
            if let Err(e) = self.stmt(s, &path) {
                self.errs.push(format!("{}: {path}: {e}", self.f.name));
            }
        }
    }

    fn stmt(&mut self, s: &Stmt, path: &str) -> R<()> {
        match s {
            Stmt::Assign(place, rv) => {
                let pt = self.place(place)?;
                let rt = self.rvalue(rv)?;
                if matches!(rt, Ty::Unit | Ty::Never) {
                    return Err(format!("assigning a `{}` value (use Eval)", self.show(&rt)));
                }
                if pt != rt {
                    return Err(format!(
                        "assign type mismatch: place is `{}`, value is `{}`",
                        self.show(&pt),
                        self.show(&rt)
                    ));
                }
            }
            Stmt::Eval(rv) => {
                let t = self.rvalue(rv)?;
                if !is_pod(self.p, &t) {
                    return Err(format!(
                        "owned result discarded (leak): value of type `{}`",
                        self.show(&t)
                    ));
                }
            }
            Stmt::Drop(place) => {
                let t = self.place(place)?;
                if is_c_struct(self.p, &t) {
                    return Err(format!("Drop of C struct `{}` (POD)", self.show(&t)));
                }
            }
            Stmt::If { cond, then, els } => {
                let t = self.operand(cond)?;
                if t != Ty::Bool {
                    return Err(format!(
                        "If condition must be bool, got `{}`",
                        self.show(&t)
                    ));
                }
                self.block(then, &format!("{path}.then"));
                self.block(els, &format!("{path}.els"));
            }
            Stmt::Contract(..) => return Err("contract clause was not flattened".into()),
            Stmt::Loop(body) => {
                self.loops += 1;
                self.block(body, &format!("{path}.loop"));
                self.loops -= 1;
            }
            Stmt::Break | Stmt::Continue => {
                if self.loops == 0 {
                    return Err(format!("{s:?} outside of a Loop"));
                }
            }
            Stmt::Return(op) => {
                let out = async_out(self.f);
                let ret = out.as_ref().unwrap_or(&self.f.ret);
                match (op, ret) {
                    (None, Ty::Unit | Ty::Never) => {}
                    (None, _) => {
                        return Err(format!(
                            "Return without value in function returning `{}`",
                            self.show(ret)
                        ))
                    }
                    (Some(_), Ty::Unit | Ty::Never) => {
                        return Err(format!(
                            "Return with value in function returning `{}`",
                            self.show(ret)
                        ))
                    }
                    (Some(o), _) => {
                        let t = self.operand(o)?;
                        if &t != ret {
                            return Err(format!(
                                "Return type mismatch: function returns `{}`, value is `{}`",
                                self.show(ret),
                                self.show(&t)
                            ));
                        }
                    }
                }
            }
            Stmt::Switch {
                scrut,
                cases,
                default,
            } => {
                let t = self.place(scrut)?;
                let n = match self.enum_of(&t) {
                    Some(vs) => vs.len(),
                    None => {
                        return Err(format!(
                            "Switch scrutinee must be an enum, got `{}`",
                            self.show(&t)
                        ))
                    }
                };
                let mut seen = Vec::new();
                let mut bad = None;
                for (k, (tag, body)) in cases.iter().enumerate() {
                    if *tag as usize >= n {
                        bad = Some(format!("Switch case tag {tag} out of range ({n} variants)"));
                    } else if seen.contains(tag) {
                        bad = Some(format!("Switch case tag {tag} duplicated"));
                    }
                    seen.push(*tag);
                    self.block(body, &format!("{path}.cases[{k}]"));
                }
                self.block(default, &format!("{path}.default"));
                if let Some(b) = bad {
                    return Err(b);
                }
            }
        }
        Ok(())
    }

    fn enum_of(&self, t: &Ty) -> Option<&'a Vec<(String, Vec<Ty>)>> {
        let p: &'a Program = self.p;
        match t {
            Ty::Adt(id) => match &p.types.get(*id)?.kind {
                TypeDefKind::Enum { variants } => Some(variants),
                _ => None,
            },
            _ => None,
        }
    }

    // ------------------------------------------------------------ places / operands

    fn place(&mut self, p: &Place) -> R<Ty> {
        match p {
            Place::Local(l) => self.f.locals.get(*l).map(|l| l.ty.clone()).ok_or_else(|| {
                format!("LocalId {l} out of range ({} locals)", self.f.locals.len())
            }),
            Place::Deref(i) => match self.place(i)? {
                Ty::Ref(t) => Ok(*t),
                t => Err(format!(
                    "Deref of non-Ref place of type `{}`",
                    self.show(&t)
                )),
            },
            Place::Field(i, n) => {
                let t = self.place(i)?;
                let fields = match &t {
                    Ty::Adt(id) => match self.p.types.get(*id).map(|t| &t.kind) {
                        Some(TypeDefKind::Struct { fields, .. }) => fields,
                        _ => return Err(format!("Field on non-struct `{}`", self.show(&t))),
                    },
                    _ => return Err(format!("Field on non-struct `{}`", self.show(&t))),
                };
                fields.get(*n).map(|(_, t)| t.clone()).ok_or_else(|| {
                    format!(
                        "Field {n} out of range for `{}` ({} fields)",
                        self.show(&t),
                        fields.len()
                    )
                })
            }
            Place::VariantField(i, v, n) => {
                let t = self.place(i)?;
                let vs = self
                    .enum_of(&t)
                    .ok_or_else(|| format!("VariantField on non-enum `{}`", self.show(&t)))?;
                let (_, ts) = vs.get(*v).ok_or_else(|| {
                    format!(
                        "VariantField variant {v} out of range for `{}`",
                        self.show(&t)
                    )
                })?;
                ts.get(*n).cloned().ok_or_else(|| {
                    format!(
                        "VariantField field {n} out of range for `{}` variant {v} ({} fields)",
                        self.show(&t),
                        ts.len()
                    )
                })
            }
            Place::Index(i, idx) | Place::IndexU(i, idx) => {
                let t = self.place(i)?;
                let it = self.operand(idx)?;
                if it != INT {
                    return Err(format!("Index must be `int`, got `{}`", self.show(&it)));
                }
                match t {
                    Ty::List(e) | Ty::Array(e, _) => Ok(*e),
                    t => Err(format!("Index on non-list `{}`", self.show(&t))),
                }
            }
        }
    }

    fn operand(&mut self, o: &Operand) -> R<Ty> {
        match o {
            Operand::Copy(p) => self.place(p),
            Operand::Const(c) => Ok(match c {
                Const::Int(v, k) => {
                    let (lo, hi) = if k.signed() {
                        (-(1i128 << (k.bits() - 1)), (1i128 << (k.bits() - 1)) - 1)
                    } else {
                        (0, (1i128 << k.bits()) - 1)
                    };
                    if *v < lo || *v > hi {
                        return Err(format!(
                            "constant {v} does not fit `{}`",
                            self.show(&Ty::Int(*k))
                        ));
                    }
                    Ty::Int(*k)
                }
                Const::Float(_, k) => Ty::Float(*k),
                Const::Bool(_) => Ty::Bool,
                Const::Char(_) => Ty::Char,
                Const::Str(_) => Ty::Str,
            }),
        }
    }

    fn operands(&mut self, os: &[Operand]) -> R<Vec<Ty>> {
        os.iter().map(|o| self.operand(o)).collect()
    }

    fn expect_args(&self, what: &str, got: &[Ty], want: &[Ty]) -> R<()> {
        if got.len() != want.len() {
            return Err(format!(
                "{what}: expected {} args, got {}",
                want.len(),
                got.len()
            ));
        }
        for (i, (g, w)) in got.iter().zip(want).enumerate() {
            if g != w {
                return Err(format!(
                    "{what}: arg {i} must be `{}`, got `{}`",
                    self.show(w),
                    self.show(g)
                ));
            }
        }
        Ok(())
    }

    // ------------------------------------------------------------ rvalues

    fn rvalue(&mut self, rv: &Rvalue) -> R<Ty> {
        match rv {
            Rvalue::CFnPtr(fid) => {
                let t = self.p.funcs.get(*fid).ok_or_else(|| {
                    format!("FuncId {fid} out of range ({} funcs)", self.p.funcs.len())
                })?;
                if !t.captures.is_empty() || t.c_abi {
                    return Err(format!(
                        "CFnPtr of `{}`: must be a top-level function with no captures, not c_abi",
                        t.name
                    ));
                }
                let ty = Ty::CFn(param_tys(t), Box::new(t.ret.clone()));
                check_ty(self.p, &ty, true).map_err(|e| format!("CFnPtr of `{}`: {e}", t.name))?;
                Ok(ty)
            }
            Rvalue::Array(elem, ops) => {
                let ty = Ty::Array(Box::new(elem.clone()), ops.len() as u32);
                check_ty(self.p, &ty, false)?;
                let got = self.operands(ops)?;
                self.expect_args("array literal", &got, &vec![elem.clone(); ops.len()])?;
                Ok(ty)
            }
            Rvalue::Use(o) => self.operand(o),
            Rvalue::Ref(p) => Ok(Ty::Ref(Box::new(self.place(p)?))),
            Rvalue::Bin(op, a, b) => {
                let (x, y) = (self.operand(a)?, self.operand(b)?);
                self.bin(*op, x, y)
            }
            Rvalue::Un(op, a) => {
                let t = self.operand(a)?;
                match (op, &t) {
                    (UnOp::Neg, Ty::Int(_) | Ty::Float(_)) | (UnOp::Not, Ty::Bool) => Ok(t),
                    _ => Err(format!("{op:?} not defined for `{}`", self.show(&t))),
                }
            }
            Rvalue::Cast(o, to) => {
                let from = self.operand(o)?;
                check_ty(self.p, to, false)?;
                let ok = matches!(
                    (&from, to),
                    (Ty::Int(_) | Ty::Float(_), Ty::Int(_) | Ty::Float(_))
                        | (Ty::Char, Ty::Int(_))
                        | (Ty::Int(_), Ty::Char)
                        | (Ty::Char, Ty::Char)
                        | (Ty::Ptr(_), Ty::Ptr(_))
                );
                if !ok {
                    return Err(format!(
                        "Cast from `{}` to `{}` not allowed",
                        self.show(&from),
                        self.show(to)
                    ));
                }
                Ok(to.clone())
            }
            Rvalue::Call(fid, args) => {
                let callee = self.p.funcs.get(*fid).ok_or_else(|| {
                    format!("FuncId {fid} out of range ({} funcs)", self.p.funcs.len())
                })?;
                if !callee.captures.is_empty() {
                    return Err(format!(
                        "call `{}`: a function with captures is only called through CallFn",
                        callee.name
                    ));
                }
                let mut got = self.operands(args)?;
                let want = param_tys(callee);
                if callee.c_varargs && got.len() > want.len() {
                    for (i, t) in got.split_off(want.len()).iter().enumerate() {
                        if !matches!(
                            t,
                            Ty::Int(_) | Ty::Float(_) | Ty::Bool | Ty::Ptr(_) | Ty::Str
                        ) {
                            return Err(format!(
                                "call `{}`: varargs arg {i} must be number/bool/ptr/str, got `{}`",
                                callee.name,
                                self.show(t)
                            ));
                        }
                    }
                }
                for (g, w) in got.iter_mut().zip(&want) {
                    if callee.takes_pointer_for(w, g) {
                        *g = w.clone();
                    }
                }
                self.expect_args(&format!("call `{}`", callee.name), &got, &want)?;
                Ok(callee.ret.clone())
            }
            Rvalue::Closure(fid, caps) => {
                let target = self.p.funcs.get(*fid).ok_or_else(|| {
                    format!("FuncId {fid} out of range ({} funcs)", self.p.funcs.len())
                })?;
                if target.c_abi {
                    return Err(format!("Closure of c_abi function `{}`", target.name));
                }
                let got = self.operands(caps)?;
                let want: Vec<Ty> = target
                    .captures
                    .iter()
                    .map(|&l| target.locals.get(l).map_or(Ty::Unit, |l| l.ty.clone()))
                    .collect();
                self.expect_args(&format!("closure `{}` captures", target.name), &got, &want)?;
                Ok(Ty::Fn(param_tys(target), Box::new(target.ret.clone())))
            }
            Rvalue::CloNew(fid, caps) => {
                let target = self.p.funcs.get(*fid).ok_or_else(|| {
                    format!("FuncId {fid} out of range ({} funcs)", self.p.funcs.len())
                })?;
                if target.c_abi {
                    return Err(format!("CloNew of c_abi function `{}`", target.name));
                }
                let got = self.operands(caps)?;
                let mut want = vec![];
                for &l in &target.captures {
                    match target.locals.get(l).map(|l| &l.ty) {
                        Some(Ty::Ref(t)) => want.push((**t).clone()),
                        _ => {
                            return Err(format!(
                                "closure `{}`: capture local is not a Ref",
                                target.name
                            ))
                        }
                    }
                }
                self.expect_args(&format!("closure `{}` captures", target.name), &got, &want)?;
                Ok(Ty::Clo(param_tys(target), Box::new(target.ret.clone())))
            }
            Rvalue::CloView(c) => match self.operand(c)? {
                Ty::Clo(ps, r) => Ok(Ty::Fn(ps, r)),
                t => Err(format!("CloView of `{}`, expected a Clo", self.show(&t))),
            },
            Rvalue::CallFn(c, args) => {
                let (Ty::Fn(ps, ret) | Ty::Clo(ps, ret)) = self.operand(c)? else {
                    return Err("CallFn on a non-`fn` operand".into());
                };
                let got = self.operands(args)?;
                self.expect_args("CallFn", &got, &ps)?;
                Ok(*ret)
            }
            Rvalue::CallCFn(c, args) => {
                let Ty::CFn(ps, ret) = self.operand(c)? else {
                    return Err("CallCFn on a non-`cfn` operand".into());
                };
                let got = self.operands(args)?;
                self.expect_args("CallCFn", &got, &ps)?;
                Ok(*ret)
            }
            Rvalue::Builtin(b, args, ret) => {
                check_ty(self.p, ret, true)?;
                let got = self.operands(args)?;
                self.builtin(*b, &got, ret)?;
                Ok(ret.clone())
            }
            Rvalue::Struct(id, ops) => {
                let td = self
                    .p
                    .types
                    .get(*id)
                    .ok_or_else(|| format!("TypeId {id} out of range"))?;
                if td.c_union {
                    return Err(format!(
                        "Struct constructor for union `{}` (use Zero + field assign)",
                        td.name
                    ));
                }
                let TypeDefKind::Struct { fields, .. } = &td.kind else {
                    return Err(format!("Struct constructor for enum `{}`", td.name));
                };
                let got = self.operands(ops)?;
                let want: Vec<Ty> = fields.iter().map(|(_, t)| t.clone()).collect();
                self.expect_args(&format!("struct `{}`", td.name), &got, &want)?;
                Ok(Ty::Adt(*id))
            }
            Rvalue::Variant(id, v, ops) => {
                let t = Ty::Adt(*id);
                check_ty(self.p, &t, false)?;
                let vs = self.enum_of(&t).ok_or_else(|| {
                    format!("Variant constructor for non-enum `{}`", self.show(&t))
                })?;
                let (name, ts) = vs
                    .get(*v as usize)
                    .ok_or_else(|| format!("variant {v} out of range for `{}`", self.show(&t)))?;
                let got = self.operands(ops)?;
                self.expect_args(&format!("variant `{}.{name}`", self.show(&t)), &got, ts)?;
                Ok(t)
            }
            Rvalue::List(e, ops) => {
                check_ty(self.p, e, false)?;
                for (i, o) in ops.iter().enumerate() {
                    let t = self.operand(o)?;
                    if &t != e {
                        return Err(format!(
                            "List element {i} must be `{}`, got `{}`",
                            self.show(e),
                            self.show(&t)
                        ));
                    }
                }
                Ok(Ty::List(Box::new(e.clone())))
            }
            Rvalue::Dict(k, v, pairs) => {
                let t = Ty::Dict(Box::new(k.clone()), Box::new(v.clone()));
                check_ty(self.p, &t, false)?;
                for (i, (ko, vo)) in pairs.iter().enumerate() {
                    let (kt, vt) = (self.operand(ko)?, self.operand(vo)?);
                    if &kt != k || &vt != v {
                        return Err(format!(
                            "Dict pair {i} must be `{}: {}`, got `{}: {}`",
                            self.show(k),
                            self.show(v),
                            self.show(&kt),
                            self.show(&vt)
                        ));
                    }
                }
                Ok(t)
            }
            Rvalue::Clone(p) => {
                let t = self.place(p)?;
                if let Ty::Ref(_) = t {
                    return Err(format!(
                        "Clone of a Ref-typed place `{}` (clone its Deref)",
                        self.show(&t)
                    ));
                }
                if is_c_struct(self.p, &t) {
                    return Err(format!("Clone of C struct `{}` (POD: copy)", self.show(&t)));
                }
                Ok(t)
            }
            Rvalue::Tag(p) => {
                let t = self.place(p)?;
                if self.enum_of(&t).is_none() {
                    return Err(format!("Tag of non-enum `{}`", self.show(&t)));
                }
                Ok(Ty::Int(IntTy::U32))
            }
            Rvalue::Format(parts) => {
                let mut specs: Vec<FmtSpec> = Vec::with_capacity(parts.len());
                for part in parts {
                    let (o, ty, spec) = match part {
                        FmtPart::Lit(_) => continue,
                        FmtPart::Val(o, ty) => (o, ty, None),
                        FmtPart::Spec(o, ty, sp) => (o, ty, Some(sp)),
                        FmtPart::SpecDyn(o, ty, sp, w, p) => {
                            for x in [w, p].into_iter().flatten() {
                                let xt = self.operand(x)?;
                                if xt != Ty::Int(IntTy::I64) {
                                    return Err(format!(
                                        "dynamic format width/precision must be int, got `{}`",
                                        self.show(&xt)
                                    ));
                                }
                            }
                            let mut sp = sp.clone();
                            if p.is_some() {
                                sp.precision = Some(0);
                            }
                            specs.push(sp);
                            (o, ty, Some(specs.last().unwrap()))
                        }
                    };
                    check_ty(self.p, ty, false)?;
                    let t = self.operand(o)?;
                    if &t != ty {
                        return Err(format!(
                            "Format value is `{}` but part says `{}`",
                            self.show(&t),
                            self.show(ty)
                        ));
                    }
                    if let Some(sp) = spec {
                        let mut vt = ty;
                        while let Ty::Ref(i) = vt {
                            vt = i;
                        }
                        let bad = |what: &str| {
                            Err(format!(
                                "format spec {what} not allowed for `{}`",
                                self.show(ty)
                            ))
                        };
                        if sp.precision.is_some() && !matches!(vt, Ty::Float(_)) {
                            return bad("precision");
                        }
                        if sp.kind.is_some() && !matches!(vt, Ty::Int(_)) {
                            return bad("kind");
                        }
                        if let Some(k) = sp.kind {
                            if !matches!(k, 'x' | 'X' | 'b') {
                                return Err(format!("format spec kind `{k}` must be x, X or b"));
                            }
                        }
                        if sp.zero && !matches!(vt, Ty::Int(_) | Ty::Float(_)) {
                            return bad("zero flag");
                        }
                    }
                }
                Ok(Ty::Str)
            }
            Rvalue::Zero(t) => {
                check_ty(self.p, t, false)?;
                if let Ty::Ref(_) = t {
                    return Err("Zero of a Ref type (no null borrows)".into());
                }
                Ok(t.clone())
            }
        }
    }

    fn bin(&self, op: BinOp, x: Ty, y: Ty) -> R<Ty> {
        use BinOp::*;
        if x != y {
            return Err(format!(
                "{op:?} operands differ: `{}` vs `{}`",
                self.show(&x),
                self.show(&y)
            ));
        }
        let ok = match op {
            Add => matches!(x, Ty::Int(_) | Ty::Float(_) | Ty::Str),
            Sub | Mul | Div | Mod => matches!(x, Ty::Int(_) | Ty::Float(_)),
            WrapAdd | WrapSub | WrapMul | BitAnd | BitOr | BitXor | Shl | Shr => is_int(&x),
            Eq | Ne | Lt | Le | Gt | Ge => {
                matches!(x, Ty::Int(_) | Ty::Float(_) | Ty::Bool | Ty::Char | Ty::Str)
                    || (matches!(x, Ty::Ptr(_) | Ty::CFn(..)) && matches!(op, Eq | Ne))
            }
        };
        if !ok {
            return Err(format!("{op:?} not defined for `{}`", self.show(&x)));
        }
        Ok(if matches!(op, Eq | Ne | Lt | Le | Gt | Ge) {
            Ty::Bool
        } else {
            x
        })
    }

    /// `Option[T]` layout check: enum [Some(T), None].
    fn option_payload(&self, ret: &Ty) -> Option<&'a Ty> {
        let vs = self.enum_of(ret)?;
        match vs.as_slice() {
            [(s, a), (n, b)] if s == "Some" && n == "None" && a.len() == 1 && b.is_empty() => {
                Some(&a[0])
            }
            _ => None,
        }
    }

    fn builtin(&self, b: Builtin, got: &[Ty], ret: &Ty) -> R<()> {
        use Builtin::*;
        let what = format!("{b:?}");
        let s = Ty::Str;
        let list_of = |t: &Ty| Ty::List(Box::new(t.clone()));
        let want_ret = |want: Ty| -> R<()> {
            if ret != &want {
                return Err(format!(
                    "{what}: result type must be `{}`, got `{}`",
                    self.show(&want),
                    self.show(ret)
                ));
            }
            Ok(())
        };
        match b {
            ArrayToStr => match got {
                [Ty::Ref(a)] if matches!(&**a, Ty::Array(e, _) if **e == Ty::Int(IntTy::U8)) => {
                    want_ret(Ty::Str)
                }
                _ => Err(format!("{what}: expects one `&array[u8, N]`")),
            },
            ListSlice => match got {
                [lr @ Ty::Ref(l), _, _] if matches!(**l, Ty::List(_)) => {
                    self.expect_args(&what, got, &[lr.clone(), INT, INT])?;
                    want_ret((**l).clone())
                }
                _ => Err(format!("{what}: expects (&list[T], int, int)")),
            },
            ThreadScope => match got {
                [Ty::Fn(ps, r) | Ty::Clo(ps, r)] if ps.as_slice() == [Ty::Scope] => {
                    want_ret((**r).clone())
                }
                _ => Err(format!("{what}: expects one `fn(thread.Scope) -> R`")),
            },
            ScopeSpawn => match got {
                [Ty::Scope, Ty::Fn(ps, r) | Ty::Clo(ps, r)] if ps.is_empty() => {
                    want_ret(Ty::JoinHandle(r.clone()))
                }
                _ => Err(format!("{what}: expects (thread.Scope, fn() -> R)")),
            },
            AsyncFn => {
                self.expect_args(&what, got, &[Ty::Bool])?;
                want_ret(Ty::Unit)
            }
            Await => match got {
                [Ty::Receiver(t)] => {
                    if **t == Ty::Int(IntTy::U8) && ret == &Ty::Unit {
                        Ok(())
                    } else {
                        want_ret((**t).clone())
                    }
                }
                _ => Err(format!("{what}: expects one `Receiver[T]`")),
            },
            TaskGroup => match got {
                [Ty::Fn(ps, r) | Ty::Clo(ps, r)] if ps.as_slice() == [Ty::Scope] => {
                    want_ret((**r).clone())
                }
                _ => Err(format!("{what}: expects one `fn(Scope) -> R`")),
            },
            GroupSpawn => match got {
                [Ty::Scope, rx @ Ty::Receiver(_)] => want_ret(rx.clone()),
                _ => Err(format!("{what}: expects (Scope, Receiver[T])")),
            },
            Cancelled => {
                self.expect_args(&what, got, &[])?;
                want_ret(Ty::Bool)
            }
            Sleep => {
                self.expect_args(&what, got, &[INT])?;
                want_ret(Ty::Receiver(Box::new(Ty::Int(IntTy::U8))))
            }
            TaskSpawn => match got {
                [Ty::Clo(ps, r)] if ps.is_empty() && **r == Ty::Bool => want_ret(Ty::Unit),
                _ => Err(format!("{what}: expects one `Clo([], bool)`")),
            },
            JobStart => match got {
                [Ty::Clo(ps, r)]
                    if ps.is_empty()
                        && (**r == Ty::Unit
                            || **r == Ty::Receiver(Box::new(Ty::Int(IntTy::U8)))) =>
                {
                    want_ret(Ty::Unit)
                }
                _ => Err(format!(
                    "{what}: expects one `Clo([], ())` or `Clo([], Receiver[u8])`"
                )),
            },
            JobCount => {
                self.expect_args(&what, got, &[INT, INT])?;
                want_ret(Ty::Unit)
            }
            TaskWait | RunLoop => match got {
                [Ty::Ref(r)] if matches!(**r, Ty::Receiver(_)) => want_ret(Ty::Unit),
                _ => Err(format!("{what}: expects one `&Receiver[T]`")),
            },
            TaskYield => {
                self.expect_args(&what, got, &[])?;
                want_ret(Ty::Unit)
            }
            GroupNew => {
                self.expect_args(&what, got, &[])?;
                want_ret(Ty::Scope)
            }
            GroupWait => {
                self.expect_args(&what, got, &[Ty::Scope])?;
                want_ret(Ty::Bool)
            }
            GroupEnd => {
                self.expect_args(&what, got, &[Ty::Scope])?;
                want_ret(Ty::Unit)
            }
            JoinWait => match got {
                [Ty::Ref(h)] => match &**h {
                    Ty::JoinHandle(r) => want_ret((**r).clone()),
                    _ => Err(format!("{what}: expects one `&thread.JoinHandle[R]`")),
                },
                _ => Err(format!("{what}: expects one `&thread.JoinHandle[R]`")),
            },
            ChannelNew => {
                self.expect_args(&what, got, &[])?;
                let ok = match ret {
                    Ty::Adt(id) => match self.p.types.get(*id).map(|t| &t.kind) {
                        Some(TypeDefKind::Struct {
                            fields,
                            is_tuple: true,
                        }) => matches!(
                            fields.as_slice(),
                            [(_, Ty::Sender(a)), (_, Ty::Receiver(b))] if a == b
                        ),
                        _ => false,
                    },
                    _ => false,
                };
                if !ok {
                    return Err(format!(
                        "{what}: result must be a tuple (thread.Sender[T], thread.Receiver[T]), got `{}`",
                        self.show(ret)
                    ));
                }
                Ok(())
            }
            ChannelSend => match got {
                [Ty::Ref(tx), _] => match &**tx {
                    Ty::Sender(t) => {
                        self.expect_args(&what, got, &[got[0].clone(), (**t).clone()])?;
                        want_ret(Ty::Unit)
                    }
                    _ => Err(format!("{what}: arg 0 must be `&thread.Sender[T]`")),
                },
                _ => Err(format!("{what}: expects (&thread.Sender[T], T)")),
            },
            ChannelRecv | ChannelTryRecv | ChannelNext => {
                let t = match got {
                    [Ty::Ref(rx)] => match &**rx {
                        Ty::Receiver(t) => (**t).clone(),
                        _ => return Err(format!("{what}: expects one `&thread.Receiver[T]`")),
                    },
                    _ => return Err(format!("{what}: expects one `&thread.Receiver[T]`")),
                };
                if b == ChannelRecv {
                    return want_ret(t);
                }
                if self.option_payload(ret) != Some(&t) {
                    return Err(format!(
                        "{what}: result must be Option[{}] ([Some(T), None]), got `{}`",
                        self.show(&t),
                        self.show(ret)
                    ));
                }
                Ok(())
            }
            RcNew => match (got, ret) {
                ([t], Ty::Rc(i, _)) if t == &**i => Ok(()),
                _ => Err(format!("{what}: expects (T) -> Rc[T]/Arc[T]")),
            },
            RcDowngrade => match got {
                [Ty::Ref(r)] if matches!(**r, Ty::Rc(..)) => want_ret(Ty::Weak(r.clone())),
                _ => Err(format!("{what}: expects (&Rc[T]/&Arc[T]) -> Weak")),
            },
            RcUpgrade => {
                let rc = match got {
                    [Ty::Ref(w)] => match &**w {
                        Ty::Weak(r) => (**r).clone(),
                        _ => return Err(format!("{what}: arg 0 must be `&Weak[..]`")),
                    },
                    _ => return Err(format!("{what}: arg 0 must be `&Weak[..]`")),
                };
                let ok = matches!(ret, Ty::Adt(id) if matches!(&self.p.types[*id].kind,
                    TypeDefKind::Enum { variants } if matches!(variants.as_slice(),
                        [(_, a), (_, b)] if a.as_slice() == [rc.clone()] && b.is_empty())));
                if !ok {
                    return Err(format!(
                        "{what}: result must be Option[{}], got `{}`",
                        self.show(&rc),
                        self.show(ret)
                    ));
                }
                Ok(())
            }
            RcGet | RcSet | RcReplace | RcBegin | RcEnd | RcPtrEq => {
                let inner = match got.first() {
                    Some(Ty::Ref(r)) => match &**r {
                        Ty::Rc(t, _) => (**t).clone(),
                        _ => return Err(format!("{what}: arg 0 must be `&Rc[T]`/`&Arc[T]`")),
                    },
                    _ => return Err(format!("{what}: arg 0 must be `&Rc[T]`/`&Arc[T]`")),
                };
                match b {
                    RcGet => {
                        self.expect_args(&what, got, &[got[0].clone()])?;
                        want_ret(inner)
                    }
                    RcSet => {
                        self.expect_args(&what, got, &[got[0].clone(), inner])?;
                        want_ret(Ty::Unit)
                    }
                    RcReplace => {
                        self.expect_args(&what, got, &[got[0].clone(), inner.clone()])?;
                        want_ret(inner)
                    }
                    RcBegin => {
                        self.expect_args(&what, got, &[got[0].clone()])?;
                        want_ret(Ty::Ref(Box::new(inner)))
                    }
                    RcEnd => {
                        self.expect_args(&what, got, &[got[0].clone()])?;
                        want_ret(Ty::Unit)
                    }
                    _ => {
                        self.expect_args(&what, got, &[got[0].clone(), got[0].clone()])?;
                        want_ret(Ty::Bool)
                    }
                }
            }
            PtrIsNull | PtrRead | PtrWrite | PtrOffset => {
                // a C function pointer can be null-checked like a data pointer
                if let (PtrIsNull, Some(Ty::CFn(..))) = (b, got.first()) {
                    self.expect_args(&what, got, &[got[0].clone()])?;
                    return want_ret(Ty::Bool);
                }
                let Some(Ty::Ptr(pt)) = got.first() else {
                    return Err(format!("{what}: arg 0 must be `ptr[T]`"));
                };
                let (pr, pt) = (got[0].clone(), (**pt).clone());
                match b {
                    PtrIsNull => {
                        self.expect_args(&what, got, &[pr])?;
                        want_ret(Ty::Bool)
                    }
                    PtrRead => {
                        self.expect_args(&what, got, &[pr])?;
                        want_ret(pt)
                    }
                    PtrWrite => {
                        self.expect_args(&what, got, &[pr, pt])?;
                        want_ret(Ty::Unit)
                    }
                    _ => {
                        self.expect_args(&what, got, &[pr.clone(), INT])?;
                        want_ret(pr)
                    }
                }
            }
            PtrToStr => {
                self.expect_args(&what, got, &[Ty::Ptr(Box::new(Ty::Int(IntTy::U8)))])?;
                want_ret(Ty::Str)
            }
            ListAsPtr => match got {
                [Ty::Ref(lt)] => match &**lt {
                    Ty::List(e) => want_ret(Ty::Ptr(e.clone())),
                    _ => Err(format!("{what}: arg 0 must be `&list[T]`")),
                },
                _ => Err(format!("{what}: expects one `&list[T]` argument")),
            },
            PrintStr => {
                self.expect_args(&what, got, &[s])?;
                want_ret(Ty::Unit)
            }
            StrLen => {
                self.expect_args(&what, got, &[s])?;
                want_ret(INT)
            }
            StrAt => {
                self.expect_args(&what, got, &[s, INT])?;
                want_ret(Ty::Char)
            }
            StrSlice => {
                self.expect_args(&what, got, &[s, INT, INT])?;
                want_ret(Ty::Str)
            }
            StrLines => {
                self.expect_args(&what, got, &[s])?;
                want_ret(list_of(&Ty::Str))
            }
            StrSplit => {
                self.expect_args(&what, got, &[s.clone(), s])?;
                want_ret(list_of(&Ty::Str))
            }
            StrTrim => {
                self.expect_args(&what, got, &[s])?;
                want_ret(Ty::Str)
            }
            StrParseInt => {
                self.expect_args(&what, got, &[s])?;
                if self.option_payload(ret) != Some(&INT) {
                    return Err(format!(
                        "{what}: result must be Option[int] ([Some(int), None]), got `{}`",
                        self.show(ret)
                    ));
                }
                Ok(())
            }
            StrContains | StrStartsWith | StrEndsWith => {
                self.expect_args(&what, got, &[s.clone(), s])?;
                want_ret(Ty::Bool)
            }
            StrChars => {
                self.expect_args(&what, got, &[s])?;
                want_ret(list_of(&Ty::Char))
            }
            ListLen | ListPush | ListPop | ListRemove | ListInsert | ListExtend | ListClear => {
                let elem = match got.first() {
                    Some(Ty::Ref(l)) => match &**l {
                        Ty::List(e) => (**e).clone(),
                        _ => {
                            return Err(format!(
                                "{what}: arg 0 must be `&list[T]`, got `{}`",
                                self.show(&got[0])
                            ))
                        }
                    },
                    Some(t) => {
                        return Err(format!(
                            "{what}: arg 0 must be `&list[T]`, got `{}`",
                            self.show(t)
                        ))
                    }
                    None => return Err(format!("{what}: missing list argument")),
                };
                let lr = got[0].clone();
                match b {
                    ListLen => {
                        self.expect_args(&what, got, &[lr])?;
                        want_ret(INT)
                    }
                    ListExtend => {
                        self.expect_args(&what, got, &[lr.clone(), lr])?;
                        want_ret(Ty::Unit)
                    }
                    ListPush => {
                        self.expect_args(&what, got, &[lr, elem])?;
                        want_ret(Ty::Unit)
                    }
                    ListPop => {
                        self.expect_args(&what, got, &[lr])?;
                        if self.option_payload(ret) != Some(&elem) {
                            return Err(format!(
                                "{what}: result must be Option[{}] ([Some(T), None]), got `{}`",
                                self.show(&elem),
                                self.show(ret)
                            ));
                        }
                        Ok(())
                    }
                    ListRemove => {
                        self.expect_args(&what, got, &[lr, INT])?;
                        want_ret(elem)
                    }
                    ListInsert => {
                        self.expect_args(&what, got, &[lr, INT, elem])?;
                        want_ret(Ty::Unit)
                    }
                    _ => {
                        self.expect_args(&what, got, &[lr])?;
                        want_ret(Ty::Unit)
                    }
                }
            }
            DictLen | DictGet | DictAt | DictRef | DictContains | DictFind | DictSlot
            | DictInsert | DictRemove | DictKeys | DictValues | DictClear => {
                let (k, v) = match got.first() {
                    Some(Ty::Ref(d)) => match &**d {
                        Ty::Dict(k, v) => ((**k).clone(), (**v).clone()),
                        _ => {
                            return Err(format!(
                                "{what}: arg 0 must be `&dict[K, V]`, got `{}`",
                                self.show(&got[0])
                            ))
                        }
                    },
                    Some(t) => {
                        return Err(format!(
                            "{what}: arg 0 must be `&dict[K, V]`, got `{}`",
                            self.show(t)
                        ))
                    }
                    None => return Err(format!("{what}: missing dict argument")),
                };
                let dr = got[0].clone();
                match b {
                    DictLen => {
                        self.expect_args(&what, got, &[dr])?;
                        want_ret(INT)
                    }
                    DictGet | DictRemove => {
                        self.expect_args(&what, got, &[dr, k])?;
                        if self.option_payload(ret) != Some(&v) {
                            return Err(format!(
                                "{what}: result must be Option[{}] ([Some(V), None]), got `{}`",
                                self.show(&v),
                                self.show(ret)
                            ));
                        }
                        Ok(())
                    }
                    DictAt => {
                        self.expect_args(&what, got, &[dr, k])?;
                        want_ret(v)
                    }
                    DictRef => {
                        self.expect_args(&what, got, &[dr, k])?;
                        want_ret(Ty::Ref(Box::new(v)))
                    }
                    DictContains => {
                        self.expect_args(&what, got, &[dr, k])?;
                        want_ret(Ty::Bool)
                    }
                    DictFind => {
                        self.expect_args(&what, got, &[dr, k])?;
                        want_ret(INT)
                    }
                    DictSlot => {
                        self.expect_args(&what, got, &[dr, INT, k])?;
                        want_ret(Ty::Ref(Box::new(v)))
                    }
                    DictInsert => {
                        self.expect_args(&what, got, &[dr, k, v])?;
                        want_ret(Ty::Unit)
                    }
                    DictKeys => {
                        self.expect_args(&what, got, &[dr])?;
                        want_ret(list_of(&k))
                    }
                    DictValues => {
                        self.expect_args(&what, got, &[dr])?;
                        want_ret(list_of(&v))
                    }
                    _ => {
                        self.expect_args(&what, got, &[dr])?;
                        want_ret(Ty::Unit)
                    }
                }
            }
            IntAbs => match got {
                [t @ Ty::Int(_)] => want_ret(t.clone()),
                _ => Err(format!("{what}: expects one int argument")),
            },
            FloatSqrt | FloatAbs => match got {
                [t @ Ty::Float(_)] => want_ret(t.clone()),
                _ => Err(format!("{what}: expects one float argument")),
            },
            CharIsDigit | CharIsAlpha | CharIsSpace => {
                self.expect_args(&what, got, &[Ty::Char])?;
                want_ret(Ty::Bool)
            }
            Panic | Unreachable => {
                self.expect_args(&what, got, &[s])?;
                want_ret(Ty::Never)
            }
            SetLoc => {
                self.expect_args(&what, got, &[Ty::Str])?;
                want_ret(Ty::Unit)
            }
        }
    }
}
