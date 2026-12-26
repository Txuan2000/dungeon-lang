use dg_ir::*;

pub(crate) const LONGEST_LIST: u64 = 1 << 61;
pub(crate) const INDEX: &str = "(_ BitVec 64)";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Sort {
    Bits(u32),
    Bool,
    Float(FloatTy),
}

impl Sort {
    pub(crate) fn text(self) -> String {
        match self {
            Sort::Bits(w) => format!("(_ BitVec {w})"),
            Sort::Bool => "Bool".to_string(),
            Sort::Float(FloatTy::F32) => "(_ FloatingPoint 8 24)".to_string(),
            Sort::Float(FloatTy::F64) => "(_ FloatingPoint 11 53)".to_string(),
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub(crate) enum Step {
    Field(usize),
    Payload(usize, usize),
    At(String),
}

#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Target {
    pub(crate) root: usize,
    pub(crate) steps: Vec<Step>,
}

#[derive(Clone, Debug, PartialEq)]
pub(crate) enum Sym {
    Scalar(String, Sort),
    Str(String),
    Struct(Vec<Sym>),
    Enum(String, Vec<Vec<Sym>>),
    List(String, Box<Sym>),
    Ref(Target),
    Fun(FuncId, Vec<Sym>),
    Unknown(Ty),
}

pub(crate) fn bits(v: i128, width: u32) -> String {
    let n = v & ((1i128 << width) - 1);
    format!("(_ bv{n} {width})")
}

pub(crate) fn index(v: u64) -> String {
    bits(v as i128, 64)
}

pub(crate) fn scalar_sort(t: &Ty) -> Option<Sort> {
    Some(match t {
        Ty::Bool => Sort::Bool,
        Ty::Char => Sort::Bits(32),
        Ty::Int(t) => Sort::Bits(t.bits()),
        Ty::Float(t) => Sort::Float(*t),
        _ => return None,
    })
}

pub(crate) fn and(a: &str, b: &str) -> String {
    match (a, b) {
        ("true", x) | (x, "true") => x.to_string(),
        ("false", _) | (_, "false") => "false".to_string(),
        _ => format!("(and {a} {b})"),
    }
}

pub(crate) fn or(a: &str, b: &str) -> String {
    match (a, b) {
        ("false", x) | (x, "false") => x.to_string(),
        ("true", _) | (_, "true") => "true".to_string(),
        _ => format!("(or {a} {b})"),
    }
}

pub(crate) fn not(a: &str) -> String {
    match a {
        "true" => "false".to_string(),
        "false" => "true".to_string(),
        _ => format!("(not {a})"),
    }
}

pub(crate) fn between(low: &str, x: &str, high: &str) -> String {
    format!("(and (bvsle {low} {x}) (bvslt {x} {high}))")
}

pub(crate) fn is_length(x: &str) -> String {
    let (low, high) = (index(0), index(LONGEST_LIST));
    format!("(and (bvsle {low} {x}) (bvsle {x} {high}))")
}

pub(crate) fn is_char(x: &str) -> String {
    let (last, low, high) = (bits(0x10_FFFF, 32), bits(0xD800, 32), bits(0xDFFF, 32));
    format!("(and (bvule {x} {last}) (not (and (bvule {low} {x}) (bvule {x} {high}))))")
}

pub(crate) fn float(v: f64, t: FloatTy) -> String {
    match t {
        FloatTy::F64 => format!("((_ to_fp 11 53) #x{:016x})", v.to_bits()),
        FloatTy::F32 => format!("((_ to_fp 8 24) #x{:08x})", (v as f32).to_bits()),
    }
}

pub(crate) fn sorted(s: Sort, lifted: bool) -> String {
    match lifted {
        true => format!("(Array {INDEX} {})", s.text()),
        false => s.text(),
    }
}

pub(crate) type Merge<'a> = dyn FnMut(&str, &str, &str) -> String + 'a;

impl Sym {
    pub(crate) fn select(&self, i: &str) -> Sym {
        let at = |t: &str| format!("(select {t} {i})");
        match self {
            Sym::Scalar(t, s) => Sym::Scalar(at(t), *s),
            Sym::Str(t) => Sym::Str(at(t)),
            Sym::Struct(v) => Sym::Struct(v.iter().map(|x| x.select(i)).collect()),
            Sym::Enum(tag, v) => {
                let fields = |v: &Vec<Sym>| v.iter().map(|x| x.select(i)).collect();
                Sym::Enum(at(tag), v.iter().map(fields).collect())
            }
            Sym::List(len, elem) => Sym::List(at(len), elem.clone()),
            other => other.clone(),
        }
    }

    pub(crate) fn each(self, lifted: bool, f: &mut dyn FnMut(&str, &str) -> String) -> Sym {
        let mut leaf = |t: &str, s: Sort| f(t, &sorted(s, lifted));
        match self {
            Sym::Scalar(t, s) => Sym::Scalar(leaf(&t, s), s),
            Sym::Str(t) => Sym::Str(leaf(&t, Sort::Bits(64))),
            Sym::Struct(v) => Sym::Struct(v.into_iter().map(|x| x.each(lifted, f)).collect()),
            Sym::Enum(tag, v) => {
                let tag = leaf(&tag, Sort::Bits(32));
                let mut payload = vec![];
                for fields in v {
                    payload.push(fields.into_iter().map(|x| x.each(lifted, f)).collect());
                }
                Sym::Enum(tag, payload)
            }
            Sym::List(len, elements) => {
                let len = leaf(&len, Sort::Bits(64));
                Sym::List(len, Box::new(elements.each(true, f)))
            }
            other => other,
        }
    }

    pub(crate) fn store(&self, i: &str, value: &Sym) -> Sym {
        let put = |a: &str, v: &str| format!("(store {a} {i} {v})");
        let all = |a: &[Sym], b: &[Sym]| a.iter().zip(b).map(|(a, b)| a.store(i, b)).collect();
        match (self, value) {
            (Sym::Scalar(a, s), Sym::Scalar(v, _)) => Sym::Scalar(put(a, v), *s),
            (Sym::Str(a), Sym::Str(v)) => Sym::Str(put(a, v)),
            (Sym::Struct(a), Sym::Struct(v)) => Sym::Struct(all(a, v)),
            (Sym::Enum(ta, a), Sym::Enum(tv, v)) => {
                let fields = a.iter().zip(v).map(|(a, v)| all(a, v)).collect();
                Sym::Enum(put(ta, tv), fields)
            }
            (Sym::List(a, elem), Sym::List(v, _)) => Sym::List(put(a, v), elem.clone()),
            _ => self.clone(),
        }
    }

    pub(crate) fn merge(&self, other: &Sym, lifted: bool, f: &mut Merge) -> Option<Sym> {
        if self == other {
            return Some(self.clone());
        }
        let sorted = |s: Sort| sorted(s, lifted);
        let all = |a: &[Sym], b: &[Sym], f: &mut Merge| -> Option<Vec<Sym>> {
            a.iter()
                .zip(b)
                .map(|(a, b)| a.merge(b, lifted, f))
                .collect()
        };
        Some(match (self, other) {
            (Sym::Scalar(a, s), Sym::Scalar(b, _)) => Sym::Scalar(f(a, b, &sorted(*s)), *s),
            (Sym::Str(a), Sym::Str(b)) => Sym::Str(f(a, b, &sorted(Sort::Bits(64)))),
            (Sym::Struct(a), Sym::Struct(b)) => Sym::Struct(all(a, b, f)?),
            (Sym::Enum(ta, a), Sym::Enum(tb, b)) => {
                let tag = f(ta, tb, &sorted(Sort::Bits(32)));
                let mut fields = vec![];
                for (a, b) in a.iter().zip(b) {
                    fields.push(all(a, b, f)?);
                }
                Sym::Enum(tag, fields)
            }
            (Sym::List(la, a), Sym::List(lb, b)) => {
                let len = f(la, lb, &sorted(Sort::Bits(64)));
                Sym::List(len, Box::new(a.merge(b, true, f)?))
            }
            (Sym::Unknown(t), _) | (_, Sym::Unknown(t)) => Sym::Unknown(t.clone()),
            _ => return None,
        })
    }
}
