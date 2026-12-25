use std::cell::Cell;

const MAX_NEST: u32 = 128;

#[derive(Clone, Copy)]
pub enum Num {
    Int { bits: u32, signed: bool, v: i128 },
    F32(f32),
    F64(f64),
}

impl Num {
    fn int(bits: u32, signed: bool, v: i128) -> Option<Num> {
        let (lo, hi) = if signed {
            (-(1i128 << (bits - 1)), (1i128 << (bits - 1)) - 1)
        } else {
            (0, (1i128 << bits) - 1)
        };
        (lo..=hi)
            .contains(&v)
            .then_some(Num::Int { bits, signed, v })
    }

    fn truth(b: bool) -> Num {
        Num::Int {
            bits: 32,
            signed: true,
            v: i128::from(b),
        }
    }

    fn finite(self) -> Option<Num> {
        let ok = match self {
            Num::Int { .. } => true,
            Num::F32(x) => x.is_finite(),
            Num::F64(x) => x.is_finite(),
        };
        ok.then_some(self)
    }

    fn is_true(self) -> bool {
        match self {
            Num::Int { v, .. } => v != 0,
            Num::F32(x) => x != 0.0,
            Num::F64(x) => x != 0.0,
        }
    }

    fn promoted(self) -> Num {
        match self {
            Num::Int { bits, v, .. } if bits < 32 => Num::Int {
                bits: 32,
                signed: true,
                v,
            },
            n => n,
        }
    }

    fn cast(self, ty: &str, long_bits: u32) -> Option<Num> {
        if ty == "bool" {
            return Some(Num::truth(self.is_true()));
        }
        match (ty, self) {
            ("f32", Num::Int { v, .. }) => return Some(Num::F32(v as f32)),
            ("f32", Num::F32(x)) => return Some(Num::F32(x)),
            ("f32", Num::F64(x)) => return Num::F32(x as f32).finite(),
            ("f64", Num::Int { v, .. }) => return Some(Num::F64(v as f64)),
            ("f64", Num::F32(x)) => return Some(Num::F64(f64::from(x))),
            ("f64", Num::F64(x)) => return Some(Num::F64(x)),
            _ => {}
        }
        let v = match self {
            Num::Int { v, .. } => v,
            Num::F32(x) => x.trunc() as i128,
            Num::F64(x) => x.trunc() as i128,
        };
        let (bits, signed) = match ty {
            "c_char" => return Num::int(8, false, v).filter(|_| v < 128),
            "c_schar" | "i8" => (8, true),
            "c_uchar" | "u8" => (8, false),
            "c_short" | "i16" => (16, true),
            "c_ushort" | "u16" => (16, false),
            "c_int" | "i32" => (32, true),
            "c_uint" | "u32" => (32, false),
            "c_long" => (long_bits, true),
            "c_ulong" => (long_bits, false),
            "c_longlong" | "i64" | "isize" => (64, true),
            "c_ulonglong" | "u64" | "usize" => (64, false),
            _ => return None,
        };
        Num::int(bits, signed, v)
    }

    fn common(a: Num, b: Num) -> Option<(Num, Num)> {
        let (a, b) = (a.promoted(), b.promoted());
        let to = match (a, b) {
            (Num::F64(_), _) | (_, Num::F64(_)) => "f64",
            (Num::F32(_), _) | (_, Num::F32(_)) => "f32",
            (
                Num::Int {
                    bits: x, signed: s, ..
                },
                Num::Int {
                    bits: y, signed: t, ..
                },
            ) => match (
                x.max(y),
                if x == y {
                    s && t
                } else if x > y {
                    s
                } else {
                    t
                },
            ) {
                (32, true) => "i32",
                (32, false) => "u32",
                (_, true) => "i64",
                (_, false) => "u64",
            },
        };
        Some((a.cast(to, 64)?, b.cast(to, 64)?))
    }

    fn arith(op: &str, a: Num, b: Num) -> Option<Num> {
        let (a, b) = Num::common(a, b)?;
        match (a, b) {
            (Num::F64(x), Num::F64(y)) => Num::F64(match op {
                "+" => x + y,
                "-" => x - y,
                "*" => x * y,
                "/" => x / y,
                _ => return None,
            }),
            (Num::F32(x), Num::F32(y)) => Num::F32(match op {
                "+" => x + y,
                "-" => x - y,
                "*" => x * y,
                "/" => x / y,
                _ => return None,
            }),
            (Num::Int { bits, signed, v: x }, Num::Int { v: y, .. }) => {
                let v = match op {
                    "+" => x.checked_add(y),
                    "-" => x.checked_sub(y),
                    "*" => x.checked_mul(y),
                    "/" => x.checked_div(y),
                    "%" => x.checked_rem(y),
                    "&" => Some(x & y),
                    "^" => Some(x ^ y),
                    "|" => Some(x | y),
                    _ => None,
                };
                Num::int(bits, signed, v?)?
            }
            _ => return None,
        }
        .finite()
    }

    fn shift(left: bool, a: Num, b: Num) -> Option<Num> {
        let (Num::Int { bits, signed, v }, Num::Int { v: by, .. }) = (a.promoted(), b) else {
            return None;
        };
        let by = u32::try_from(by).ok().filter(|n| *n < bits)?;
        if v < 0 {
            return None;
        }
        Num::int(bits, signed, if left { v << by } else { v >> by })
    }

    fn compare(op: &str, a: Num, b: Num) -> Option<Num> {
        let order = match Num::common(a, b)? {
            (Num::Int { v: x, .. }, Num::Int { v: y, .. }) => x.partial_cmp(&y),
            (Num::F32(x), Num::F32(y)) => x.partial_cmp(&y),
            (Num::F64(x), Num::F64(y)) => x.partial_cmp(&y),
            _ => None,
        }?;
        Some(Num::truth(match op {
            "==" => order.is_eq(),
            "!=" => order.is_ne(),
            "<=" => order.is_le(),
            ">=" => order.is_ge(),
            "<" => order.is_lt(),
            _ => order.is_gt(),
        }))
    }

    fn negated(self) -> Option<Num> {
        match self.promoted() {
            Num::Int { bits, signed, v } => Num::int(bits, signed, -v),
            Num::F32(x) => Some(Num::F32(-x)),
            Num::F64(x) => Some(Num::F64(-x)),
        }
    }

    fn inverted(self) -> Option<Num> {
        let Num::Int { bits, signed, v } = self.promoted() else {
            return None;
        };
        let flipped = if signed {
            !v
        } else {
            !v & ((1i128 << bits) - 1)
        };
        Num::int(bits, signed, flipped)
    }

    pub fn zig_type_literal_is_float(self) -> (String, String, bool) {
        match self {
            Num::Int { bits, signed, v } => (
                format!("{}{bits}", if signed { 'i' } else { 'u' }),
                v.to_string(),
                false,
            ),
            Num::F32(x) => ("f32".into(), format!("{x:?}"), true),
            Num::F64(x) => ("f64".into(), format!("{x:?}"), true),
        }
    }
}

pub struct Names<'a> {
    pub find: &'a dyn Fn(&str) -> Option<String>,
    pub left: Cell<u32>,
    pub long_bits: u32,
}

pub fn eval(src: &str, names: &Names, nest: u32) -> Option<Num> {
    let mut p = Parser {
        rest: src,
        nest,
        names,
    };
    let v = p.expr()?;
    p.rest.trim().is_empty().then_some(v)
}

struct Parser<'a> {
    rest: &'a str,
    nest: u32,
    names: &'a Names<'a>,
}

impl Parser<'_> {
    fn eat(&mut self, t: &str) -> bool {
        match self.rest.trim_start().strip_prefix(t) {
            Some(r) => {
                self.rest = r;
                true
            }
            None => false,
        }
    }

    fn need(&mut self, t: &str) -> Option<()> {
        self.eat(t).then_some(())
    }

    fn word(&mut self) -> String {
        let s = self.rest.trim_start();
        let end = s
            .find(|c: char| !(c.is_ascii_alphanumeric() || c == '_'))
            .unwrap_or(s.len());
        self.rest = &s[end..];
        s[..end].to_string()
    }

    fn eat_word(&mut self, w: &str) -> bool {
        let before = self.rest;
        if self.word() == w {
            return true;
        }
        self.rest = before;
        false
    }

    fn any(&mut self, ops: &[&'static str]) -> Option<&'static str> {
        ops.iter().copied().find(|op| self.eat(op))
    }

    fn expr(&mut self) -> Option<Num> {
        self.nest += 1;
        let v = (self.nest <= MAX_NEST).then(|| self.choice()).flatten();
        self.nest -= 1;
        v
    }

    fn choice(&mut self) -> Option<Num> {
        if !self.eat_word("if") {
            return self.either();
        }
        self.need("(")?;
        let test = self.expr()?;
        self.need(")")?;
        let yes = self.expr()?;
        self.eat_word("else").then_some(())?;
        let no = self.expr()?;
        let (yes, no) = Num::common(yes, no)?;
        Some(if test.is_true() { yes } else { no })
    }

    fn either(&mut self) -> Option<Num> {
        let mut l = self.both()?;
        while self.eat_word("or") {
            let r = self.both()?;
            l = Num::truth(l.is_true() || r.is_true());
        }
        Some(l)
    }

    fn both(&mut self) -> Option<Num> {
        let mut l = self.relation()?;
        while self.eat_word("and") {
            let r = self.relation()?;
            l = Num::truth(l.is_true() && r.is_true());
        }
        Some(l)
    }

    fn relation(&mut self) -> Option<Num> {
        let l = self.bits()?;
        match self.any(&["==", "!=", "<=", ">=", "<", ">"]) {
            Some(op) => Num::compare(op, l, self.bits()?),
            None => Some(l),
        }
    }

    fn bits(&mut self) -> Option<Num> {
        let mut l = self.shifts()?;
        while let Some(op) = self.any(&["&", "^", "|"]) {
            l = Num::arith(op, l, self.shifts()?)?;
        }
        Some(l)
    }

    fn shifts(&mut self) -> Option<Num> {
        let mut l = self.sum()?;
        while let Some(op) = self.any(&["<<", ">>"]) {
            l = Num::shift(op == "<<", l, self.sum()?)?;
        }
        Some(l)
    }

    fn sum(&mut self) -> Option<Num> {
        let mut l = self.product()?;
        while let Some(op) = self.any(&["+", "-"]) {
            l = Num::arith(op, l, self.product()?)?;
        }
        Some(l)
    }

    fn product(&mut self) -> Option<Num> {
        let mut l = self.unary()?;
        while let Some(op) = self.any(&["*", "/", "%"]) {
            l = Num::arith(op, l, self.unary()?)?;
        }
        Some(l)
    }

    fn unary(&mut self) -> Option<Num> {
        self.nest += 1;
        let v = (self.nest <= MAX_NEST)
            .then(|| match self.any(&["-", "~", "!"]) {
                Some("-") => self.unary()?.negated(),
                Some("~") => self.unary()?.inverted(),
                Some(_) => Some(Num::truth(!self.unary()?.is_true())),
                None => self.atom(),
            })
            .flatten();
        self.nest -= 1;
        v
    }

    fn atom(&mut self) -> Option<Num> {
        if self.eat("(") {
            let v = self.expr()?;
            return self.eat(")").then_some(v);
        }
        for (head, op) in [("__helpers.div(", "/"), ("__helpers.rem(", "%")] {
            if self.eat(head) {
                let a = self.expr()?;
                self.need(",")?;
                let b = self.expr()?;
                self.need(")")?;
                return Num::arith(op, a, b);
            }
        }
        if self.eat("@intFromBool(") {
            let v = self.expr()?;
            return self.eat(")").then_some(v);
        }
        if self.eat("@as(") || self.eat("__helpers.cast(") {
            let ty = self.word();
            self.need(",")?;
            let v = self.expr()?;
            self.need(")")?;
            return v.cast(&ty, self.names.long_bits);
        }
        if self.eat("__helpers.promoteIntLiteral(") {
            let ty = self.word();
            self.need(",")?;
            let v = self.expr()?;
            self.need(",")?;
            self.need(".")?;
            let base = self.word();
            self.need(")")?;
            return self.widened(&ty, v, base != "decimal");
        }
        let s = self.rest.trim_start();
        match s.bytes().next()? {
            b'\'' => self.character(&s[1..]),
            b'0'..=b'9' => self.number(s),
            _ => self.name(),
        }
    }

    fn widened(&self, ty: &str, v: Num, may_be_unsigned: bool) -> Option<Num> {
        let long = self.names.long_bits;
        let only_unsigned = ty.starts_with("c_u");
        let from = match ty {
            "c_int" | "c_uint" => 32,
            "c_long" | "c_ulong" => long,
            _ => 64,
        };
        let Num::Int { v, .. } = v else {
            return None;
        };
        [32, 64].into_iter().filter(|b| *b >= from).find_map(|b| {
            let signed = (!only_unsigned).then(|| Num::int(b, true, v)).flatten();
            let unsigned = (only_unsigned || may_be_unsigned)
                .then(|| Num::int(b, false, v))
                .flatten();
            signed.or(unsigned)
        })
    }

    fn character(&mut self, s: &str) -> Option<Num> {
        let (v, n) = match s.as_bytes() {
            [b'\\', c, b'\'', ..] => (
                match c {
                    b'n' => 10,
                    b't' => 9,
                    b'0' => 0,
                    b'\\' | b'\'' => *c,
                    _ => return None,
                },
                3,
            ),
            [c, b'\'', ..] if *c != b'\\' && c.is_ascii() => (*c, 2),
            _ => return None,
        };
        let skipped = self.rest.len() - s.len();
        self.rest = &self.rest[skipped + n..];
        Num::int(32, true, i128::from(v))
    }

    fn number(&mut self, s: &str) -> Option<Num> {
        let b = s.as_bytes();
        let hex = s.starts_with("0x");
        let end = (0..b.len())
            .find(|&i| {
                let exponent = !hex && i > 0 && matches!(b[i - 1], b'e' | b'E');
                !(b[i].is_ascii_alphanumeric()
                    || matches!(b[i], b'_' | b'.')
                    || (exponent && matches!(b[i], b'+' | b'-')))
            })
            .unwrap_or(b.len());
        let skipped = self.rest.len() - s.len();
        self.rest = &self.rest[skipped + end..];
        let t = s[..end].to_ascii_lowercase();
        let radix = |t: &str, r| i128::from_str_radix(t, r).ok();
        let whole = if let Some(h) = t.strip_prefix("0x") {
            radix(h, 16)
        } else if let Some(o) = t.strip_prefix("0o") {
            radix(o, 8)
        } else if let Some(b) = t.strip_prefix("0b") {
            radix(b, 2)
        } else {
            radix(&t, 10)
        };
        if let Some(v) = whole {
            return [(32, true), (64, true), (64, false)]
                .into_iter()
                .find_map(|(bits, signed)| Num::int(bits, signed, v));
        }
        Num::F64(t.parse().ok()?).finite()
    }

    fn name(&mut self) -> Option<Num> {
        let name = self.word();
        let left = self.names.left.get();
        if name.is_empty() || left == 0 {
            return None;
        }
        self.names.left.set(left - 1);
        eval(&(self.names.find)(&name)?, self.names, self.nest)
    }
}
