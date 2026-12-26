use crate::exec::Input;
use crate::value::*;
use dg_ir::*;

pub(crate) const SHOWN: u64 = 8;
const LONGEST_REPLAYED: u64 = 4096;
const LONGEST_READ: u64 = 256;

#[derive(Clone, Debug, PartialEq)]
pub enum Value {
    Int(i128, IntTy),
    Float(f64, FloatTy),
    Bool(bool),
    Char(char),
    Str(String),
    List(Ty, Vec<Value>, u64),
    Array(Ty, Vec<Value>),
    Struct(TypeId, Vec<Value>),
    Enum(TypeId, u32, Vec<Value>),
    Zero(Ty),
}

pub(crate) fn asked(inputs: &[Input], items: u64) -> Vec<String> {
    let mut terms = vec![];
    for i in inputs {
        ask(&i.value, items, &mut terms);
    }
    terms
}

fn ask(v: &Sym, items: u64, terms: &mut Vec<String>) {
    match v {
        Sym::Scalar(t, _) => terms.push(t.clone()),
        Sym::Str(t) => {
            terms.push(t.clone());
            terms.push(format!("(strlen {t})"));
        }
        Sym::Struct(v) => v.iter().for_each(|x| ask(x, items, terms)),
        Sym::Enum(tag, v) => {
            terms.push(tag.clone());
            v.iter().flatten().for_each(|x| ask(x, items, terms));
        }
        Sym::List(len, elements) => {
            terms.push(len.clone());
            for i in 0..items {
                ask(&elements.select(&index(i)), items, terms);
            }
        }
        Sym::Ref(_) | Sym::Fun(..) | Sym::Unknown(_) => {}
    }
}

pub(crate) fn small(inputs: &[Input]) -> Vec<String> {
    fn lengths(v: &Sym, out: &mut Vec<String>) {
        match v {
            Sym::Str(t) => out.push(format!("(strlen {t})")),
            Sym::List(len, _) => out.push(len.clone()),
            Sym::Struct(v) => v.iter().for_each(|x| lengths(x, out)),
            Sym::Enum(_, v) => v.iter().flatten().for_each(|x| lengths(x, out)),
            _ => {}
        }
    }
    let mut found = vec![];
    inputs.iter().for_each(|i| lengths(&i.value, &mut found));
    found
        .iter()
        .map(|len| format!("(assert (bvsle {len} {}))", index(SHOWN)))
        .collect()
}

pub(crate) struct Reader<'a> {
    pub(crate) types: &'a [TypeDef],
    pub(crate) strings: &'a [String],
    pub(crate) items: u64,
    pub(crate) answers: std::vec::IntoIter<Bits>,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Bits(pub(crate) u128);

impl Reader<'_> {
    pub(crate) fn input(&mut self, i: &Input) -> Option<Value> {
        self.value(&i.value, &i.ty)
    }

    fn next(&mut self) -> Option<u128> {
        self.answers.next().map(|b| b.0)
    }

    fn all<'t>(&mut self, v: &[Sym], types: impl Iterator<Item = &'t Ty>) -> Option<Vec<Value>> {
        v.iter().zip(types).map(|(x, t)| self.value(x, t)).collect()
    }

    fn value(&mut self, v: &Sym, ty: &Ty) -> Option<Value> {
        Some(match (v, ty) {
            (Sym::Scalar(..), Ty::Bool) => Value::Bool(self.next()? != 0),
            (Sym::Scalar(..), Ty::Char) => {
                let c = u32::try_from(self.next()?).ok();
                Value::Char(c.and_then(char::from_u32).unwrap_or('?'))
            }
            (Sym::Scalar(..), Ty::Int(t)) => {
                let (raw, w) = (self.next()? as i128, t.bits());
                let negative = t.signed() && raw >> (w - 1) & 1 == 1;
                Value::Int(if negative { raw - (1i128 << w) } else { raw }, *t)
            }
            (Sym::Scalar(..), Ty::Float(FloatTy::F64)) => {
                Value::Float(f64::from_bits(self.next()? as u64), FloatTy::F64)
            }
            (Sym::Scalar(..), Ty::Float(FloatTy::F32)) => {
                let v = f32::from_bits(self.next()? as u32);
                Value::Float(f64::from(v), FloatTy::F32)
            }
            (Sym::Str(_), _) => {
                let (id, len) = (self.next()?, self.next()?);
                Value::Str(self.string(id, len as u64))
            }
            (Sym::List(_, elements), Ty::List(t) | Ty::Array(t, _)) => {
                let len = self.next()? as u64;
                let mut items = vec![];
                for i in 0..self.items {
                    items.push(self.value(&elements.select(&index(i)), t)?);
                }
                match ty {
                    Ty::Array(_, n) => {
                        items.resize(*n as usize, Value::Zero((**t).clone()));
                        Value::Array((**t).clone(), items)
                    }
                    _ => {
                        items.truncate(len.min(self.items) as usize);
                        Value::List((**t).clone(), items, len)
                    }
                }
            }
            (Sym::Struct(v), Ty::Adt(id)) => match &self.types[*id].kind {
                TypeDefKind::Struct { fields, .. } => {
                    Value::Struct(*id, self.all(v, fields.iter().map(|(_, t)| t))?)
                }
                _ => return None,
            },
            (Sym::Enum(_, v), Ty::Adt(id)) => match &self.types[*id].kind {
                TypeDefKind::Enum { variants } => {
                    let tag = self.next()? as usize;
                    let mut given = vec![];
                    for (k, (_, types)) in variants.iter().enumerate() {
                        let fields = self.all(&v[k], types.iter())?;
                        if k == tag {
                            given = fields;
                        }
                    }
                    Value::Enum(*id, tag as u32, given)
                }
                _ => return None,
            },
            _ => Value::Zero(ty.clone()),
        })
    }

    fn string(&self, id: u128, len: u64) -> String {
        if let Some(s) = self.strings.get(usize::try_from(id).unwrap_or(usize::MAX)) {
            return s.clone();
        }
        let len = len.min(LONGEST_REPLAYED) as usize;
        let mut rest = id;
        let mut letters = String::new();
        while letters.len() < len {
            letters.push(char::from(b'a' + (rest % 26) as u8));
            rest /= 26;
        }
        letters
    }
}

pub(crate) fn answers(text: &str) -> Option<Vec<Bits>> {
    let mut out = vec![];
    let (list, _) = parse(text.trim_start())?;
    let Node::List(pairs) = list else {
        return None;
    };
    for p in pairs {
        let Node::List(pair) = p else {
            return None;
        };
        out.push(Bits(literal(pair.last()?)?));
    }
    Some(out)
}

enum Node {
    Atom(String),
    List(Vec<Node>),
}

fn parse(text: &str) -> Option<(Node, &str)> {
    let mut open: Vec<Vec<Node>> = vec![];
    let mut rest = text;
    loop {
        rest = rest.trim_start();
        let node = if let Some(r) = rest.strip_prefix('(') {
            open.push(vec![]);
            rest = r;
            continue;
        } else if let Some(r) = rest.strip_prefix(')') {
            rest = r;
            Node::List(open.pop()?)
        } else {
            let end = rest.find(|c: char| c.is_whitespace() || c == '(' || c == ')');
            let end = end.unwrap_or(rest.len());
            if end == 0 {
                return None;
            }
            let atom = rest[..end].to_string();
            rest = &rest[end..];
            Node::Atom(atom)
        };
        match open.last_mut() {
            Some(l) => l.push(node),
            None => return Some((node, rest)),
        }
    }
}

fn literal(n: &Node) -> Option<u128> {
    let atoms = match n {
        Node::Atom(a) if a == "true" => return Some(1),
        Node::Atom(a) if a == "false" => return Some(0),
        Node::Atom(a) => {
            return match (a.strip_prefix("#b"), a.strip_prefix("#x")) {
                (Some(b), _) => u128::from_str_radix(b, 2).ok(),
                (_, Some(x)) => u128::from_str_radix(x, 16).ok(),
                _ => None,
            }
        }
        Node::List(v) => v.iter().map(|n| match n {
            Node::Atom(a) => Some(a.as_str()),
            Node::List(_) => None,
        }),
    };
    let atoms: Vec<&str> = atoms.collect::<Option<_>>()?;
    match atoms.as_slice() {
        ["fp", sign, exp, frac] => {
            let all = [*sign, *exp, *frac].map(|b| b.trim_start_matches("#b"));
            u128::from_str_radix(&all.concat(), 2).ok()
        }
        ["_", special, e, m] => {
            let (e, m): (u32, u32) = (e.parse().ok()?, m.parse().ok()?);
            let infinite = ((1u128 << e) - 1) << (m - 1);
            let negative = 1u128 << (e + m - 1);
            Some(match *special {
                "+zero" => 0,
                "-zero" => negative,
                "+oo" => infinite,
                "-oo" => infinite | negative,
                "NaN" => infinite | 1 << (m - 2),
                _ => return None,
            })
        }
        ["_", bits, _] => bits.strip_prefix("bv")?.parse().ok(),
        _ => None,
    }
}

impl Value {
    pub fn text(&self, types: &[TypeDef]) -> String {
        let all = |v: &[Value]| -> Vec<String> { v.iter().map(|x| x.text(types)).collect() };
        match self {
            Value::Int(v, _) => v.to_string(),
            Value::Float(v, _) => format!("{v:?}"),
            Value::Bool(b) => b.to_string(),
            Value::Char(c) => format!("{c:?}"),
            Value::Str(s) => format!("{s:?}"),
            Value::List(_, v, len) => {
                let shown = all(&v[..v.len().min(SHOWN as usize)]).join(", ");
                match *len > SHOWN {
                    true => format!("[{shown}, ...] ({len} phần tử)"),
                    false => format!("[{shown}]"),
                }
            }
            Value::Array(_, v) => format!("[{}]", all(v).join(", ")),
            Value::Struct(id, v) => match &types[*id].kind {
                TypeDefKind::Struct {
                    fields,
                    is_tuple: false,
                } => {
                    let fields = fields.iter().zip(all(v));
                    let fields: Vec<String> =
                        fields.map(|((n, _), v)| format!("{n}={v}")).collect();
                    format!("{}({})", types[*id].name, fields.join(", "))
                }
                _ => format!("({})", all(v).join(", ")),
            },
            Value::Enum(id, k, v) => {
                let name = match &types[*id].kind {
                    TypeDefKind::Enum { variants } => match variants.get(*k as usize) {
                        Some((name, _)) => name.as_str(),
                        None => "?",
                    },
                    _ => "?",
                };
                match v.is_empty() {
                    true => name.to_string(),
                    false => format!("{name}({})", all(v).join(", ")),
                }
            }
            Value::Zero(_) => "<giá trị bất kỳ>".to_string(),
        }
    }

    pub(crate) fn items_left_out(&self) -> Option<u64> {
        match self {
            Value::List(_, v, len) => {
                let inside = v.iter().filter_map(Value::items_left_out).max();
                let cut = *len > v.len() as u64 && *len <= LONGEST_READ;
                inside.max(cut.then_some(*len))
            }
            Value::Array(_, v) | Value::Struct(_, v) | Value::Enum(_, _, v) => {
                v.iter().filter_map(Value::items_left_out).max()
            }
            _ => None,
        }
    }

    pub(crate) fn can_be_replayed(&self) -> bool {
        match self {
            Value::List(_, v, len) => {
                *len <= LONGEST_REPLAYED && v.iter().all(Value::can_be_replayed)
            }
            Value::Array(_, v) | Value::Struct(_, v) | Value::Enum(_, _, v) => {
                v.iter().all(Value::can_be_replayed)
            }
            Value::Zero(t) => !matches!(
                t,
                Ty::Ref(_) | Ty::Fn(..) | Ty::Clo(..) | Ty::CFn(..) | Ty::Ptr(_) | Ty::Scope
            ),
            _ => true,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn answers_of_the_solver_are_read_bit_by_bit() {
        let text = "((c!1! #b00000101) (c!2! true) ((select c!3! (_ bv0 64)) (_ bv7 64))
            (c!4! (fp #b1 #b10000000000 #b1000000000000000000000000000000000000000000000000000))
            (c!5! (_ +oo 11 53)) (c!6! (_ -zero 8 24)) (c!7! (_ NaN 11 53)) (c!8! #xff))";
        let read: Vec<u128> = answers(text).unwrap().iter().map(|b| b.0).collect();
        assert_eq!(read[..3], [5, 1, 7]);
        assert_eq!(f64::from_bits(read[3] as u64), -3.0);
        assert_eq!(f64::from_bits(read[4] as u64), f64::INFINITY);
        assert_eq!(read[5], 1 << 31);
        assert!(f64::from_bits(read[6] as u64).is_nan());
        assert_eq!(read[7], 255);
    }

    #[test]
    fn a_broken_answer_is_not_a_model() {
        for text in [
            "",
            "(",
            "((x #b1)",
            "((x y))",
            "((x (_ foo 1 2)))",
            "x",
            "((x #b))",
        ] {
            assert_eq!(answers(text), None, "{text}");
        }
    }
}
