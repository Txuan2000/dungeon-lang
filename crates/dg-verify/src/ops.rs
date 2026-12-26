use crate::exec::*;
use crate::state::State;
use crate::value::*;
use dg_ir::*;

impl Exec<'_> {
    fn term(&mut self, sort: Sort, term: String) -> Sym {
        Sym::Scalar(self.script.define(&sort.text(), term), sort)
    }

    pub(crate) fn binary(&mut self, op: BinOp, a: &Operand, b: &Operand, st: &mut State) -> R<Sym> {
        let Some(ty) = self.operand_type(a) else {
            return unsupported("phép tính trên kiểu chưa rõ");
        };
        let (x, y) = (self.scalar(a, st)?, self.scalar(b, st)?);
        match ty {
            Ty::Int(t) => self.integers(op, t, &x, &y, st),
            Ty::Float(t) => self.floats(op, t, &x, &y),
            Ty::Str if op == BinOp::Add => {
                let r = self.fresh(&Ty::Str)?;
                if let Sym::Str(r) = &r {
                    let total = format!("(bvadd (strlen {x}) (strlen {y}))");
                    self.script.assume(st, &format!("(= (strlen {r}) {total})"));
                }
                Ok(r)
            }
            Ty::Str if !matches!(op, BinOp::Eq | BinOp::Ne) => {
                Ok(Sym::Scalar(self.any_bool()?, Sort::Bool))
            }
            Ty::Str | Ty::Bool | Ty::Char => {
                let Some(term) = compared(op, false, &x, &y) else {
                    return unsupported("phép tính trên kiểu này");
                };
                if ty == Ty::Bool && !matches!(op, BinOp::Eq | BinOp::Ne) {
                    return Ok(Sym::Scalar(self.any_bool()?, Sort::Bool));
                }
                Ok(self.term(Sort::Bool, term))
            }
            _ => unsupported("phép tính trên kiểu này"),
        }
    }

    fn integers(&mut self, op: BinOp, t: IntTy, x: &str, y: &str, st: &State) -> R<Sym> {
        let (w, signed) = (t.bits(), t.signed());
        let pick = |s: &'static str, u: &'static str| if signed { s } else { u };
        if let Some(term) = compared(op, signed, x, y) {
            return Ok(self.term(Sort::Bool, term));
        }
        let (name, sign, overflow) = match op {
            BinOp::Add => ("bvadd", "+", Some(pick("bvsaddo", "bvuaddo"))),
            BinOp::Sub => ("bvsub", "-", Some(pick("bvssubo", "bvusubo"))),
            BinOp::Mul => ("bvmul", "*", Some(pick("bvsmulo", "bvumulo"))),
            BinOp::Div => (pick("bvsdiv", "bvudiv"), "/", None),
            BinOp::Mod => (pick("bvsrem", "bvurem"), "%", None),
            BinOp::WrapAdd => ("bvadd", "", None),
            BinOp::WrapSub => ("bvsub", "", None),
            BinOp::WrapMul => ("bvmul", "", None),
            BinOp::BitAnd => ("bvand", "", None),
            BinOp::BitOr => ("bvor", "", None),
            BinOp::BitXor => ("bvxor", "", None),
            BinOp::Shl => ("bvshl", "<<", None),
            BinOp::Shr => (pick("bvashr", "bvlshr"), ">>", None),
            _ => return unsupported("phép tính số nguyên này"),
        };
        if let Some(overflow) = overflow {
            let fits = format!("(not ({overflow} {x} {y}))");
            self.prove(st, format!("phép `{sign}` có thể tràn số"), fits);
        }
        if matches!(op, BinOp::Div | BinOp::Mod) {
            let not_zero = format!("(not (= {y} {}))", bits(0, w));
            self.prove(st, format!("số chia của `{sign}` có thể bằng 0"), not_zero);
            if signed {
                let least = bits(-(1i128 << (w - 1)), w);
                let fits = format!("(not (and (= {x} {least}) (= {y} {})))", bits(-1, w));
                self.prove(st, format!("`{sign}` có thể tràn"), fits);
            }
        }
        if matches!(op, BinOp::Shl | BinOp::Shr) {
            let fits = format!("(bvult {y} {})", bits(w as i128, w));
            let what = format!("số bit dịch của `{sign}` có thể ngoài 0..{w}");
            self.prove(st, what, fits);
        }
        Ok(self.term(Sort::Bits(w), format!("({name} {x} {y})")))
    }

    fn floats(&mut self, op: BinOp, t: FloatTy, x: &str, y: &str) -> R<Sym> {
        let name = match op {
            BinOp::Add => "fp.add RNE",
            BinOp::Sub => "fp.sub RNE",
            BinOp::Mul => "fp.mul RNE",
            BinOp::Div => "fp.div RNE",
            BinOp::Mod => return self.fresh(&Ty::Float(t)),
            BinOp::Eq => "fp.eq",
            BinOp::Ne => return Ok(self.term(Sort::Bool, format!("(not (fp.eq {x} {y}))"))),
            BinOp::Lt => "fp.lt",
            BinOp::Le => "fp.leq",
            BinOp::Gt => "fp.gt",
            BinOp::Ge => "fp.geq",
            _ => return unsupported("phép tính số thực này"),
        };
        let sort = match name.ends_with("RNE") {
            true => Sort::Float(t),
            false => Sort::Bool,
        };
        Ok(self.term(sort, format!("({name} {x} {y})")))
    }

    pub(crate) fn unary(&mut self, op: UnOp, o: &Operand, st: &mut State) -> R<Sym> {
        let ty = self.operand_type(o);
        let x = self.scalar(o, st)?;
        Ok(match (op, ty) {
            (UnOp::Not, _) => self.term(Sort::Bool, not(&x)),
            (UnOp::Neg, Some(Ty::Int(t))) => {
                let w = t.bits();
                let fits = format!("(not (bvnego {x}))");
                self.prove(st, "phép `-` có thể tràn số", fits);
                self.term(Sort::Bits(w), format!("(bvneg {x})"))
            }
            (UnOp::Neg, Some(Ty::Float(t))) => self.term(Sort::Float(t), format!("(fp.neg {x})")),
            _ => return unsupported("phép `-` trên kiểu này"),
        })
    }

    pub(crate) fn cast(&mut self, o: &Operand, to: &Ty, st: &mut State) -> R<Sym> {
        let Some(from) = self.operand_type(o) else {
            return unsupported("chuyển kiểu chưa rõ");
        };
        let x = self.scalar(o, st)?;
        let whole = |t: &Ty| match t {
            Ty::Int(t) => Some((t.bits(), t.signed())),
            Ty::Char => Some((32, false)),
            _ => None,
        };
        const WHAT: &str = "chuyển kiểu có thể không vừa";
        match (&from, to, whole(&from), whole(to)) {
            (.., Some((w, signed)), Some((into, into_signed))) => {
                let wide = w.max(into) + 2;
                let extend = if signed { "sign_extend" } else { "zero_extend" };
                let big = format!("((_ {extend} {}) {x})", wide - w);
                let big = self.script.define(&Sort::Bits(wide).text(), big);
                let (low, high) = match (into_signed, to) {
                    (_, Ty::Char) => (0, 0x11_0000),
                    (true, _) => (-(1i128 << (into - 1)), 1i128 << (into - 1)),
                    (false, _) => (0, 1i128 << into),
                };
                let mut fits = between(&bits(low, wide), &big, &bits(high, wide));
                if *to == Ty::Char {
                    let hole = between(&bits(0xD800, wide), &big, &bits(0xE000, wide));
                    fits = and(&fits, &not(&hole));
                }
                self.prove(st, WHAT, fits);
                let term = format!("((_ extract {} 0) {big})", into - 1);
                Ok(self.term(Sort::Bits(into), term))
            }
            (Ty::Bool, _, _, Some((into, _))) => {
                let term = format!("(ite {x} {} {})", bits(1, into), bits(0, into));
                Ok(self.term(Sort::Bits(into), term))
            }
            (_, Ty::Float(t), Some((_, signed)), _) => {
                let name = if signed { "to_fp" } else { "to_fp_unsigned" };
                let term = format!("((_ {name} {}) RNE {x})", precision(*t));
                Ok(self.term(Sort::Float(*t), term))
            }
            (Ty::Float(_), Ty::Float(t), ..) => {
                let term = format!("((_ to_fp {}) RNE {x})", precision(*t));
                Ok(self.term(Sort::Float(*t), term))
            }
            (Ty::Float(f), Ty::Int(t), ..) => {
                let (w, signed) = (t.bits(), t.signed());
                let (low, high) = match signed {
                    true => (-(1i128 << (w - 1)), 1i128 << (w - 1)),
                    false => (0, 1i128 << w),
                };
                let below_is_exact = w <= 16 || (*f == FloatTy::F64 && w <= 32);
                let above_low = match below_is_exact || !signed {
                    true => format!("(fp.gt {x} {})", float((low - 1) as f64, *f)),
                    false => format!("(fp.geq {x} {})", float(low as f64, *f)),
                };
                let below_high = format!("(fp.lt {x} {})", float(high as f64, *f));
                self.prove(st, WHAT, and(&above_low, &below_high));
                let name = if signed { "fp.to_sbv" } else { "fp.to_ubv" };
                Ok(self.term(Sort::Bits(w), format!("((_ {name} {w}) RTZ {x})")))
            }
            _ => unsupported("phép chuyển kiểu này"),
        }
    }
}

fn precision(t: FloatTy) -> &'static str {
    match t {
        FloatTy::F32 => "8 24",
        FloatTy::F64 => "11 53",
    }
}

fn compared(op: BinOp, signed: bool, x: &str, y: &str) -> Option<String> {
    let name = match (op, signed) {
        (BinOp::Eq, _) => "=",
        (BinOp::Ne, _) => return Some(format!("(not (= {x} {y}))")),
        (BinOp::Lt, true) => "bvslt",
        (BinOp::Le, true) => "bvsle",
        (BinOp::Gt, true) => "bvsgt",
        (BinOp::Ge, true) => "bvsge",
        (BinOp::Lt, false) => "bvult",
        (BinOp::Le, false) => "bvule",
        (BinOp::Gt, false) => "bvugt",
        (BinOp::Ge, false) => "bvuge",
        _ => return None,
    };
    Some(format!("({name} {x} {y})"))
}
