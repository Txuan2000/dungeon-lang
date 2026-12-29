use crate::*;
use std::collections::HashSet;

pub fn catches_panics(p: &Program) -> bool {
    p.funcs
        .iter()
        .any(|f| f.extern_c.as_deref() == Some("dg_task_catch_next"))
}

pub(crate) struct Owners {
    never_dropped: HashSet<LocalId>,
}

impl Owners {
    pub(crate) fn of(f: &Func, types: &[TypeDef]) -> Owners {
        let mut dropped = HashSet::new();
        dropped_locals(&f.body, &mut dropped);
        let never_dropped = (0..f.locals.len())
            .filter(|l| !dropped.contains(l) && !f.params.contains(l))
            .filter(|l| !is_plain(types, &f.locals[*l].ty))
            .collect();
        Owners { never_dropped }
    }

    fn frame_slot(&self, p: &Place) -> bool {
        match p {
            Place::Deref(b) => matches!(**b, Place::Local(l) if self.never_dropped.contains(&l)),
            Place::Field(b, _)
            | Place::VariantField(b, ..)
            | Place::Index(b, _)
            | Place::IndexU(b, _) => self.frame_slot(b),
            Place::Local(_) => false,
        }
    }
}

pub(crate) fn one_owner_at_a_time(
    body: Vec<Stmt>,
    owners: &Owners,
    types: &[TypeDef],
    locals: &mut Vec<Local>,
) -> Vec<Stmt> {
    let mut out = Vec::with_capacity(body.len());
    for s in body {
        let mut nested = |b| one_owner_at_a_time(b, owners, types, locals);
        match s {
            Stmt::If { cond, then, els } => out.push(Stmt::If {
                cond,
                then: nested(then),
                els: nested(els),
            }),
            Stmt::Loop(b) => out.push(Stmt::Loop(nested(b))),
            Stmt::Switch {
                scrut,
                cases,
                default,
            } => out.push(Stmt::Switch {
                scrut,
                cases: cases.into_iter().map(|(t, b)| (t, nested(b))).collect(),
                default: nested(default),
            }),
            Stmt::Assign(dst, Rvalue::Use(Operand::Copy(src))) => {
                let moved = moved_type(&src, owners, types, locals);
                out.push(Stmt::Assign(dst, Rvalue::Use(Operand::Copy(src.clone()))));
                out.extend(moved.map(|t| Stmt::Assign(src, Rvalue::Zero(t))));
            }
            Stmt::Assign(dst, mut rv) => {
                take_operands(&mut rv, owners, types, locals, &mut out);
                out.push(Stmt::Assign(dst, rv));
            }
            Stmt::Eval(mut rv) => {
                take_operands(&mut rv, owners, types, locals, &mut out);
                out.push(Stmt::Eval(rv));
            }
            s => out.push(s),
        }
    }
    out
}

fn take_operands(
    rv: &mut Rvalue,
    owners: &Owners,
    types: &[TypeDef],
    locals: &mut Vec<Local>,
    out: &mut Vec<Stmt>,
) {
    let frame_still_drops_message = matches!(
        rv,
        Rvalue::Builtin(Builtin::Panic | Builtin::Unreachable, ..)
    );
    if frame_still_drops_message {
        return;
    }
    for op in operands(rv) {
        let Operand::Copy(p) = op else { continue };
        let Some(ty) = moved_type(p, owners, types, locals) else {
            continue;
        };
        locals.push(Local {
            name: "taken".into(),
            ty: ty.clone(),
        });
        let taken = Place::Local(locals.len() - 1);
        let p = std::mem::replace(p, taken.clone());
        out.push(Stmt::Assign(taken, Rvalue::Use(Operand::Copy(p.clone()))));
        out.push(Stmt::Assign(p, Rvalue::Zero(ty)));
    }
}

fn moved_type(p: &Place, owners: &Owners, types: &[TypeDef], locals: &[Local]) -> Option<Ty> {
    if !owners.frame_slot(p) {
        return None;
    }
    let ty = place_type(p, types, locals)?;
    (!is_plain(types, &ty)).then_some(ty)
}

fn operands(rv: &mut Rvalue) -> Vec<&mut Operand> {
    use Rvalue::*;
    match rv {
        Use(o) | Un(_, o) | Cast(o, _) | CloView(o) => vec![o],
        Bin(_, a, b) => vec![a, b],
        Call(_, v)
        | Builtin(_, v, _)
        | Struct(_, v)
        | Variant(_, _, v)
        | List(_, v)
        | Closure(_, v)
        | CloNew(_, v)
        | Array(_, v) => v.iter_mut().collect(),
        CallFn(c, v) | CallCFn(c, v) => std::iter::once(c).chain(v).collect(),
        Dict(_, _, kv) => kv.iter_mut().flat_map(|(k, v)| [k, v]).collect(),
        Ref(_) | Clone(_) | CFnPtr(_) | Tag(_) | Format(_) | Zero(_) => vec![],
    }
}

fn dropped_locals(body: &[Stmt], out: &mut HashSet<LocalId>) {
    for s in body {
        match s {
            Stmt::Drop(Place::Local(l)) => {
                out.insert(*l);
            }
            Stmt::If { then, els, .. } => {
                dropped_locals(then, out);
                dropped_locals(els, out);
            }
            Stmt::Loop(b) => dropped_locals(b, out),
            Stmt::Switch { cases, default, .. } => {
                cases.iter().for_each(|(_, b)| dropped_locals(b, out));
                dropped_locals(default, out);
            }
            _ => {}
        }
    }
}

fn is_plain(types: &[TypeDef], t: &Ty) -> bool {
    t.is_copy()
        || matches!(t, Ty::JoinHandle(_))
        || matches!(t, Ty::Adt(id) if types[*id].c_name.is_some())
}

fn place_type(p: &Place, types: &[TypeDef], locals: &[Local]) -> Option<Ty> {
    let field = |q: &Place, variant: Option<usize>, i: usize| {
        let Ty::Adt(id) = place_type(q, types, locals)? else {
            return None;
        };
        match (&types.get(id)?.kind, variant) {
            (TypeDefKind::Struct { fields, .. }, None) => Some(fields.get(i)?.1.clone()),
            (TypeDefKind::Enum { variants }, Some(v)) => variants.get(v)?.1.get(i).cloned(),
            _ => None,
        }
    };
    match p {
        Place::Local(l) => Some(locals.get(*l)?.ty.clone()),
        Place::Deref(q) => match place_type(q, types, locals)? {
            Ty::Ref(t) => Some(*t),
            _ => None,
        },
        Place::Field(q, i) => field(q, None, *i),
        Place::VariantField(q, v, i) => field(q, Some(*v), *i),
        Place::Index(q, _) | Place::IndexU(q, _) => match place_type(q, types, locals)? {
            Ty::List(t) | Ty::Array(t, _) => Some(*t),
            _ => None,
        },
    }
}

pub fn runtime_function_never_panics(symbol: &str) -> bool {
    symbol.starts_with("dg_math_")
        || matches!(
            symbol,
            "dg_sx_find"
                | "dg_str_case"
                | "dg_str_parse_float"
                | "dg_crypto_constant_time_eq"
                | "dg_bin_text"
                | "dg_bin_lossy"
                | "dg_bin_set"
                | "dg_io_write"
                | "dg_io_eprint"
                | "dg_io_flush"
        )
}

pub fn never_panics(b: Builtin) -> bool {
    use Builtin::*;
    matches!(
        b,
        SetLoc
            | Unreachable
            | PrintStr
            | StrLen
            | StrLines
            | StrSplit
            | StrTrim
            | StrParseInt
            | StrContains
            | StrStartsWith
            | StrEndsWith
            | StrChars
            | ListLen
            | ListPush
            | ListPop
            | ListExtend
            | ListClear
            | DictLen
            | DictGet
            | DictContains
            | DictFind
            | DictSlot
            | DictInsert
            | DictRemove
            | DictKeys
            | DictValues
            | DictClear
            | FloatSqrt
            | FloatAbs
            | CharIsDigit
            | CharIsAlpha
            | CharIsSpace
            | PtrIsNull
            | ArrayToStr
    )
}

pub fn shared_part(
    t: &Ty,
    types: &[TypeDef],
    seen: &mut std::collections::BTreeSet<TypeId>,
) -> Option<&'static str> {
    match t {
        Ty::Rc(..) | Ty::Weak(_) => Some("`Rc`/`Arc`"),
        Ty::Sender(_) | Ty::Receiver(_) => Some("kênh hoặc tác vụ"),
        Ty::Scope | Ty::JoinHandle(_) => Some("luồng"),
        Ty::Clo(..) => Some("hàm lưu được"),
        Ty::List(t) | Ty::Ref(t) | Ty::Ptr(t) | Ty::Array(t, _) => shared_part(t, types, seen),
        Ty::Dict(k, v) => shared_part(k, types, seen).or_else(|| shared_part(v, types, seen)),
        Ty::Adt(id) if seen.insert(*id) => match &types[*id].kind {
            TypeDefKind::Struct { fields, .. } => {
                fields.iter().find_map(|(_, t)| shared_part(t, types, seen))
            }
            TypeDefKind::Enum { variants } => variants
                .iter()
                .flat_map(|(_, payload)| payload)
                .find_map(|t| shared_part(t, types, seen)),
        },
        _ => None,
    }
}
