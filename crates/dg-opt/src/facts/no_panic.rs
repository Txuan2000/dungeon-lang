use super::*;
use std::collections::HashMap;

const LONGEST_LIST: i128 = 1 << 61;
const RELATED_STEPS: usize = 4;
const LAST_CHAR: i128 = 0x10_FFFF;
const SURROGATES: (i128, i128) = (0xD800, 0xDFFF);

pub(crate) type Bounds = (i128, i128);

pub(crate) struct Risk {
    pub(crate) what: String,
    pub(crate) fix: &'static str,
}

fn risk(what: impl Into<String>, fix: &'static str) -> Risk {
    Risk {
        what: what.into(),
        fix,
    }
}

const LIMIT_VALUE: &str = "chặn khoảng giá trị bằng `if` trên biến cục bộ trước phép tính, hoặc dùng `wrapping_add`/`wrapping_sub`/`wrapping_mul`";
const CHECK_INDEX: &str =
    "đọc chỉ số vào biến cục bộ và kiểm `if i >= 0 and i < xs.len():` trước khi dùng";
const CHECK_DIVISOR: &str = "kiểm `if b <= 0:` và trả về trước khi chia";
const MEET_REQUIRES: &str =
    "kiểm điều kiện đó bằng `if` trước khi gọi, hoặc thêm nó vào `requires` của hàm này";
const MEET_ENSURES: &str = "sửa thân hàm cho đúng `ensures`, hoặc viết `ensures` đúng với thân hàm";
const MEET_INVARIANT: &str = "điều kiện phải đúng khi vào vòng lặp và sau mỗi lần lặp; bổ sung `invariant` về các biến mà vòng lặp thay đổi";
const RETURN_INSTEAD: &str = "trả `Option`/`Result` thay cho panic";
const LOOK_UP: &str = "dùng `d.get(khóa)`, nó trả `Option`";
const SPLIT_OUT: &str = "tách phần này ra ngoài hàm `@no_panic`";
const NO_POSITION: &str = "dùng `trim`, `split`, `starts_with`, hoặc duyệt `s.chars()`";
const NAME_FUNCTION: &str = "gọi thẳng hàm theo tên, hoặc viết vòng lặp";
pub(crate) const FIX_CALLEE: &str = "sửa hàm được gọi, hoặc xử lý trường hợp đó trước khi gọi";

#[derive(Clone, Debug, PartialEq)]
pub struct MayPanic {
    pub loc: Option<String>,
    pub what: String,
    pub fix: &'static str,
}

#[derive(Default)]
pub(crate) struct Report {
    pub(crate) found: Vec<MayPanic>,
    pub(crate) calls: Vec<(FuncId, Option<String>)>,
    pub(crate) returns: Option<Bounds>,
}

pub(super) struct Prover<'a> {
    funcs: &'a [Func],
    returns_of: &'a HashMap<FuncId, Bounds>,
    first_bounds: HashMap<usize, Bounds>,
    at: Option<String>,
    report: Report,
}

pub(crate) fn inspect(
    f: FuncId,
    funcs: &[Func],
    types: &[TypeDef],
    never: &[bool],
    returns_of: &HashMap<FuncId, Bounds>,
) -> Report {
    let mut f = funcs[f].clone();
    let mut pass = Pass::new(Shape::new(&mut f, types), never);
    pass.prover = Some(Prover {
        funcs,
        returns_of,
        first_bounds: HashMap::new(),
        at: None,
        report: Report::default(),
    });
    for local in &f.locals {
        if let Some(shared) = shared_part(&local.ty, types, &mut BTreeSet::new()) {
            pass.report(risk(format!("dùng giá trị kiểu {shared}"), SPLIT_OUT));
            break;
        }
    }
    pass.nested(&mut f.body, State::default());
    pass.prover.map(|p| p.report).unwrap_or_default()
}

fn shared_part(t: &Ty, types: &[TypeDef], seen: &mut BTreeSet<TypeId>) -> Option<&'static str> {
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

pub(crate) fn runtime_function_never_panics(symbol: &str) -> bool {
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

fn type_bounds(t: &Ty) -> Option<Bounds> {
    match t {
        Ty::Int(t) => Some((int_min(*t), int_max(*t))),
        Ty::Char => Some((0, LAST_CHAR)),
        Ty::Bool => Some((0, 1)),
        _ => None,
    }
}

fn within(inner: Bounds, outer: Bounds) -> bool {
    outer.0 <= inner.0 && inner.1 <= outer.1
}

fn widest(corners: [i128; 4]) -> Bounds {
    let low = corners.iter().copied().fold(i128::MAX, i128::min);
    let high = corners.iter().copied().fold(i128::MIN, i128::max);
    (low, high)
}

fn result_bounds(op: BinOp, a: Bounds, b: Bounds) -> Option<Bounds> {
    let both_nonneg = a.0 >= 0 && b.0 >= 0;
    match op {
        BinOp::Add | BinOp::WrapAdd => Some((a.0 + b.0, a.1 + b.1)),
        BinOp::Sub | BinOp::WrapSub => Some((a.0 - b.1, a.1 - b.0)),
        BinOp::Mul | BinOp::WrapMul => Some(widest([
            a.0.saturating_mul(b.0),
            a.0.saturating_mul(b.1),
            a.1.saturating_mul(b.0),
            a.1.saturating_mul(b.1),
        ])),
        BinOp::Div if b.0 > 0 => Some(widest([a.0 / b.0, a.0 / b.1, a.1 / b.0, a.1 / b.1])),
        BinOp::Div => {
            let furthest = a.0.abs().max(a.1.abs());
            Some((-furthest, furthest))
        }
        BinOp::Mod => {
            let furthest = b.0.abs().max(b.1.abs()) - 1;
            if a.0 >= 0 && b.0 > 0 {
                Some((0, furthest.min(a.1)))
            } else {
                Some((-furthest, furthest))
            }
        }
        BinOp::BitAnd if both_nonneg => Some((0, a.1.min(b.1))),
        BinOp::BitAnd if a.0 >= 0 => Some((0, a.1)),
        BinOp::BitAnd if b.0 >= 0 => Some((0, b.1)),
        BinOp::BitOr | BinOp::BitXor if both_nonneg => {
            let bits = 128 - a.1.max(b.1).leading_zeros();
            Some((0, (1i128 << bits) - 1))
        }
        BinOp::Shr if both_nonneg && b.0 < 64 => Some((0, a.1 >> b.0)),
        _ => None,
    }
}

fn symbol_of(op: BinOp) -> &'static str {
    match op {
        BinOp::Add => "+",
        BinOp::Sub => "-",
        BinOp::Mul => "*",
        BinOp::Div => "/",
        BinOp::Mod => "%",
        BinOp::Shl => "<<",
        BinOp::Shr => ">>",
        _ => "?",
    }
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

fn risk_of(b: Builtin) -> Risk {
    use Builtin::*;
    match b {
        Panic => risk("lệnh `panic` hoặc `assert`", RETURN_INSTEAD),
        StrAt | StrSlice => risk("đọc `str` theo vị trí byte", NO_POSITION),
        DictAt | DictRef => risk("đọc `d[khóa]` khi chưa chắc có khóa", LOOK_UP),
        PtrRead | PtrWrite | PtrOffset | PtrToStr | ListAsPtr => {
            risk("thao tác con trỏ C", SPLIT_OUT)
        }
        AsyncFn | Await | TaskGroup | GroupSpawn | Sleep => risk("`async`", SPLIT_OUT),
        _ => risk("thao tác của thư viện chạy có thể panic", SPLIT_OUT),
    }
}

fn risk_of_panic(args: &[Operand]) -> Risk {
    let Some(Operand::Const(Const::Str(msg))) = args.first() else {
        return risk_of(Builtin::Panic);
    };
    let fix = match msg.strip_prefix("vi phạm `") {
        Some(clause) if clause.starts_with("requires") => MEET_REQUIRES,
        Some(clause) if clause.starts_with("ensures") => MEET_ENSURES,
        Some(clause) if clause.starts_with("invariant") => MEET_INVARIANT,
        _ => return risk_of(Builtin::Panic),
    };
    risk(format!("có thể {msg}"), fix)
}

fn own_places(s: &mut Stmt, f: &mut dyn FnMut(&mut Place)) {
    let mut each = |n: Node| {
        if let Node::Place(p) = n {
            each_projection(p, f);
        }
    };
    match s {
        Stmt::Assign(d, rv) => {
            walk_place(d, &mut each);
            walk_rv(rv, &mut each);
        }
        Stmt::Eval(rv) => walk_rv(rv, &mut each),
        Stmt::Drop(p) | Stmt::Switch { scrut: p, .. } => walk_place(p, &mut each),
        Stmt::If { cond: o, .. } | Stmt::Return(Some(o)) => walk_op(o, &mut each),
        Stmt::Return(None) | Stmt::Loop(_) | Stmt::Contract(..) | Stmt::Break | Stmt::Continue => {}
    }
}

impl State {
    fn is_apart(&self, v: Val, k: i128) -> bool {
        let (base, offset) = self.split(v);
        base.is_some_and(|n| self.apart.contains(&(n, k - offset)))
    }

    fn least_difference(&self, a: Val, b: Val) -> Option<i128> {
        let ((base_a, offset_a), (base_b, offset_b)) = (self.split(a), self.split(b));
        let between_offsets = offset_a - offset_b;
        if base_a == base_b {
            return Some(between_offsets);
        }
        self.differences_below
            .iter()
            .filter(|(x, y, _)| *x == base_b && *y == base_a)
            .map(|(.., limit)| 1 - limit + between_offsets)
            .max()
    }
}

impl Pass<'_> {
    fn report(&mut self, Risk { what, fix }: Risk) {
        if let Some(prover) = &mut self.prover {
            let loc = prover.at.clone();
            let found = MayPanic { loc, what, fix };
            if !prover.report.found.contains(&found) {
                prover.report.found.push(found);
            }
        }
    }

    pub(super) fn note_first_bounds(&mut self, v: Val, bounds: Bounds) {
        if let (Some(prover), Val::Num(n)) = (&mut self.prover, v) {
            prover.first_bounds.entry(n).or_insert(bounds);
        }
    }

    pub(super) fn note_length(&mut self, v: Val) {
        self.note_first_bounds(v, (0, LONGEST_LIST));
    }

    pub(super) fn note_read(&mut self, x: LocalId, v: Val, st: &State) {
        let is_sum_of_another = matches!(v, Val::Num(n) if st.sums.contains_key(&n));
        if self.prover.is_none() || is_sum_of_another {
            return;
        }
        if let Some(bounds) = type_bounds(&self.shape.local_types[x]) {
            self.note_first_bounds(v, bounds);
        }
    }

    fn first_bounds_of(&self, n: usize) -> Bounds {
        self.prover
            .as_ref()
            .and_then(|p| p.first_bounds.get(&n).copied())
            .unwrap_or((-BEYOND_ANY_INTEGER, BEYOND_ANY_INTEGER))
    }

    fn high(&self, v: Val, st: &State, steps: usize) -> i128 {
        let (base, offset) = st.split(v);
        let Some(n) = base else {
            return offset;
        };
        let mut high = self.first_bounds_of(n).1;
        for (_, above, limit) in st.differences_below.iter().filter(|d| d.0 == base) {
            let above = match above {
                None => 0,
                Some(m) if steps > 0 => self.high(Val::Num(*m), st, steps - 1),
                Some(m) => self.first_bounds_of(*m).1,
            };
            high = high.min(above + limit - 1);
        }
        high + offset
    }

    fn low(&self, v: Val, st: &State, steps: usize) -> i128 {
        let (base, offset) = st.split(v);
        let Some(n) = base else {
            return offset;
        };
        let known = st.low(Val::Num(n)).unwrap_or(-BEYOND_ANY_INTEGER);
        let mut low = self.first_bounds_of(n).0.max(known);
        for (below, _, limit) in st.differences_below.iter().filter(|d| d.1 == base) {
            let below = match below {
                None => 0,
                Some(m) if steps > 0 => self.low(Val::Num(*m), st, steps - 1),
                Some(m) => self.first_bounds_of(*m).0,
            };
            low = low.max(below - limit + 1);
        }
        low + offset
    }

    fn bounds_of_value(&self, v: Val, st: &State) -> Bounds {
        let mut low = self.low(v, st, RELATED_STEPS);
        let mut high = self.high(v, st, RELATED_STEPS);
        while low < high && st.is_apart(v, low) {
            low += 1;
        }
        while low < high && st.is_apart(v, high) {
            high -= 1;
        }
        (low, high)
    }

    fn type_of_operand(&self, o: &Operand) -> Option<Ty> {
        Some(match o {
            Operand::Copy(p) => self.shape.type_of(p)?.clone(),
            Operand::Const(Const::Int(_, t)) => Ty::Int(*t),
            Operand::Const(Const::Float(_, t)) => Ty::Float(*t),
            Operand::Const(Const::Bool(_)) => Ty::Bool,
            Operand::Const(Const::Char(_)) => Ty::Char,
            Operand::Const(Const::Str(_)) => Ty::Str,
        })
    }

    fn bounds(&mut self, o: &Operand, st: &mut State) -> Option<Bounds> {
        if let Operand::Const(Const::Char(c)) = o {
            return Some((*c as i128, *c as i128));
        }
        let of_type = type_bounds(&self.type_of_operand(o)?)?;
        let Some(v) = self.value(o, st) else {
            return Some(of_type);
        };
        let (low, high) = self.bounds_of_value(v, st);
        let narrowed = (low.max(of_type.0), high.min(of_type.1));
        let is_unreachable_here = narrowed.0 > narrowed.1;
        Some(if is_unreachable_here {
            of_type
        } else {
            narrowed
        })
    }

    fn excludes(&mut self, o: &Operand, k: i128, st: &mut State) -> bool {
        let outside = self
            .bounds(o, st)
            .is_some_and(|(low, high)| k < low || high < k);
        outside || self.value(o, st).is_some_and(|v| st.is_apart(v, k))
    }

    fn at_least_apart(&mut self, above: Val, below: Val, by: i128, st: &State) -> bool {
        st.least_difference(above, below) >= Some(by)
            || self.bounds_of_value(above, st).0 - self.bounds_of_value(below, st).1 >= by
            || (by == 1 && st.is_less(below, above))
            || (by == 0 && st.is_less(below, above))
    }

    pub(super) fn decide(&self, c: Cond, st: &State) -> Option<bool> {
        self.prover.as_ref()?;
        let (a, b) = (self.bounds_of_value(c.a, st), self.bounds_of_value(c.b, st));
        let least = |x: Val, y: Val| st.least_difference(x, y).unwrap_or(i128::MIN);
        let low = least(c.a, c.b).max(a.0 - b.1);
        let high = (a.1 - b.0).min(least(c.b, c.a).saturating_neg());
        let differ = low > 0
            || high < 0
            || matches!(c.b, Val::Int(k) if st.is_apart(c.a, k))
            || matches!(c.a, Val::Int(k) if st.is_apart(c.b, k));
        let answer = |yes: bool, no: bool| (yes || no).then_some(yes);
        match c.op {
            BinOp::Lt => answer(high < 0, low >= 0),
            BinOp::Le => answer(high <= 0, low > 0),
            BinOp::Gt => answer(low > 0, high <= 0),
            BinOp::Ge => answer(low >= 0, high < 0),
            BinOp::Eq => answer(low == 0 && high == 0, differ),
            BinOp::Ne => answer(differ, low == 0 && high == 0),
            _ => None,
        }
    }

    fn in_range(&mut self, index: &Operand, len: Option<Val>, end: i128, st: &mut State) -> bool {
        let Some((low, high)) = self.bounds(index, st) else {
            return false;
        };
        let Some(len) = len.filter(|_| low >= 0) else {
            return false;
        };
        if high <= self.bounds_of_value(len, st).0 - 1 + end {
            return true;
        }
        self.value(index, st)
            .is_some_and(|i| self.at_least_apart(len, i, 1 - end, st))
    }

    fn arithmetic(&mut self, op: BinOp, a: &Operand, b: &Operand, st: &mut State) -> Bounds {
        let unknown = (-BEYOND_ANY_INTEGER, BEYOND_ANY_INTEGER);
        let (Some(x), Some(y)) = (self.bounds(a, st), self.bounds(b, st)) else {
            return unknown;
        };
        let (mut low, mut high) = result_bounds(op, x, y).unwrap_or(unknown);
        if op == BinOp::Sub {
            if let (Some(a), Some(b)) = (self.value(a, st), self.value(b, st)) {
                low = low.max(st.least_difference(a, b).unwrap_or(low));
                high = high.min(st.least_difference(b, a).map_or(high, |d| -d));
            }
        }
        (low, high)
    }

    fn risk_of_bin(&mut self, op: BinOp, a: &Operand, b: &Operand, st: &mut State) -> Option<Risk> {
        let checked = matches!(
            op,
            BinOp::Add
                | BinOp::Sub
                | BinOp::Mul
                | BinOp::Div
                | BinOp::Mod
                | BinOp::Shl
                | BinOp::Shr
        );
        if !checked {
            return None;
        }
        let sign = symbol_of(op);
        let t = match self.type_of_operand(a) {
            Some(Ty::Int(t)) => t,
            Some(Ty::Float(_) | Ty::Str) => return None,
            _ => return Some(risk(format!("phép `{sign}` chưa rõ kiểu"), SPLIT_OUT)),
        };
        match op {
            BinOp::Shl | BinOp::Shr => {
                let bits = i128::from(t.bits());
                let fits = self
                    .bounds(b, st)
                    .is_some_and(|by| within(by, (0, bits - 1)));
                (!fits).then(|| {
                    let what = format!("số bit dịch của `{sign}` có thể ngoài 0..{bits}");
                    risk(what, LIMIT_VALUE)
                })
            }
            BinOp::Div | BinOp::Mod if !self.excludes(b, 0, st) => Some(risk(
                format!("số chia của `{sign}` có thể bằng 0"),
                CHECK_DIVISOR,
            )),
            BinOp::Div | BinOp::Mod => {
                let can_overflow =
                    t.signed() && !self.excludes(b, -1, st) && !self.excludes(a, int_min(t), st);
                can_overflow.then(|| {
                    let what = format!("`{sign}` có thể tràn (số nhỏ nhất của kiểu chia cho -1)");
                    risk(what, CHECK_DIVISOR)
                })
            }
            _ => {
                let result = self.arithmetic(op, a, b, st);
                let fits = within(result, (int_min(t), int_max(t)));
                (!fits).then(|| risk(format!("phép `{sign}` có thể tràn số"), LIMIT_VALUE))
            }
        }
    }

    fn risk_of_cast(&mut self, o: &Operand, to: &Ty, st: &mut State) -> Option<Risk> {
        let from = self.type_of_operand(o);
        let fits = match (&from, to) {
            (Some(Ty::Ptr(_)), Ty::Ptr(_)) => true,
            (Some(Ty::Int(_) | Ty::Float(_)), Ty::Float(_)) => true,
            (Some(Ty::Int(_)), Ty::Char) => self.bounds(o, st).is_some_and(|b| {
                within(b, (0, SURROGATES.0 - 1)) || within(b, (SURROGATES.1 + 1, LAST_CHAR))
            }),
            (Some(Ty::Int(_) | Ty::Char | Ty::Bool), Ty::Int(t)) => self
                .bounds(o, st)
                .is_some_and(|b| within(b, (int_min(*t), int_max(*t)))),
            _ => false,
        };
        (!fits).then(|| risk("chuyển kiểu có thể không vừa", LIMIT_VALUE))
    }

    fn risk_of_builtin(&mut self, b: Builtin, args: &[Operand], st: &mut State) -> Option<Risk> {
        let safe = match b {
            Builtin::IntAbs => match self.type_of_operand(&args[0]) {
                Some(Ty::Int(t)) => !t.signed() || self.excludes(&args[0], int_min(t), st),
                _ => false,
            },
            Builtin::ListRemove | Builtin::ListInsert => {
                let len = self.measured_length(&args[0], st);
                let end = i128::from(b == Builtin::ListInsert);
                self.in_range(&args[1], len, end, st)
            }
            Builtin::ListSlice => {
                let len = self.measured_length(&args[0], st);
                let (from, to) = (self.value(&args[1], st), self.value(&args[2], st));
                self.in_range(&args[1], len, 1, st)
                    && self.in_range(&args[2], len, 1, st)
                    && from
                        .zip(to)
                        .is_some_and(|(from, to)| self.at_least_apart(to, from, 0, st))
            }
            b => never_panics(b),
        };
        if safe {
            return None;
        }
        Some(match b {
            Builtin::IntAbs => risk("`abs` có thể tràn", LIMIT_VALUE),
            Builtin::ListRemove | Builtin::ListInsert | Builtin::ListSlice => {
                risk("chỉ số có thể ngoài phạm vi", CHECK_INDEX)
            }
            Builtin::Panic => risk_of_panic(args),
            b => risk_of(b),
        })
    }

    fn risk_of_rvalue(&mut self, rv: &Rvalue, st: &mut State) -> Option<Risk> {
        match rv {
            Rvalue::Bin(op, a, b) => self.risk_of_bin(*op, a, b, st),
            Rvalue::Un(UnOp::Neg, o) => match self.type_of_operand(o) {
                Some(Ty::Float(_)) => None,
                Some(Ty::Int(t)) if self.excludes(o, int_min(t), st) => None,
                _ => Some(risk("phép đổi dấu có thể tràn số", LIMIT_VALUE)),
            },
            Rvalue::Cast(o, to) => self.risk_of_cast(o, to, st),
            Rvalue::Builtin(b, args, _) => self.risk_of_builtin(*b, args, st),
            Rvalue::CallFn(..) => Some(risk(
                "gọi hàm truyền qua tham số, compiler không biết là hàm nào",
                NAME_FUNCTION,
            )),
            Rvalue::CallCFn(..) => Some(risk("gọi hàm C", SPLIT_OUT)),
            Rvalue::Call(..)
            | Rvalue::Use(_)
            | Rvalue::Ref(_)
            | Rvalue::Un(UnOp::Not, _)
            | Rvalue::Struct(..)
            | Rvalue::Variant(..)
            | Rvalue::List(..)
            | Rvalue::Dict(..)
            | Rvalue::Clone(_)
            | Rvalue::Closure(..)
            | Rvalue::CloNew(..)
            | Rvalue::CloView(_)
            | Rvalue::CFnPtr(_)
            | Rvalue::Array(..)
            | Rvalue::Tag(_)
            | Rvalue::Format(_)
            | Rvalue::Zero(_) => None,
        }
    }

    pub(super) fn look_for_panics(&mut self, s: &mut Stmt, st: &mut State) {
        let Some(prover) = &mut self.prover else {
            return;
        };
        if let Stmt::Eval(Rvalue::Builtin(Builtin::SetLoc, args, _)) = s {
            if let Some(Operand::Const(Const::Str(loc))) = args.first() {
                prover.at = Some(loc.clone());
            }
            return;
        }
        if let Stmt::Assign(_, Rvalue::Call(f, _)) | Stmt::Eval(Rvalue::Call(f, _)) = s {
            prover.report.calls.push((*f, prover.at.clone()));
        }
        if let Stmt::Return(Some(o)) = s {
            if let Some((low, high)) = self.bounds(o, st) {
                let returns = self.prover.as_mut().map(|p| &mut p.report.returns);
                if let Some(returns) = returns {
                    let before = returns.unwrap_or((low, high));
                    *returns = Some((before.0.min(low), before.1.max(high)));
                }
            }
        }
        let target_is_read_later =
            matches!(s, Stmt::Assign(d, rv) if has_index(d) && !changes_only_its_target(rv));
        let mut out_of_range = target_is_read_later;
        own_places(s, &mut |p| {
            if let Place::Index(list, index) = p {
                let len = self.length_at(list, st);
                out_of_range |= !self.in_range(index, len, 0, st);
            }
        });
        if out_of_range {
            self.report(risk("chỉ số có thể ngoài phạm vi", CHECK_INDEX));
        }
        if let Stmt::Assign(_, rv) | Stmt::Eval(rv) = s {
            if let Some(risk) = self.risk_of_rvalue(rv, st) {
                self.report(risk);
            }
        }
    }

    pub(super) fn assume_condition(&mut self, c: Cond, st: &mut State) {
        st.assume(c);
        if self.prover.is_none() {
            return;
        }
        match (c.op, c.a, c.b) {
            (BinOp::Eq, a, b) => {
                st.assume_at_most(a, b);
                st.assume_at_most(b, a);
            }
            (BinOp::Ne, v, Val::Int(k)) | (BinOp::Ne, Val::Int(k), v) => {
                if let (Some(n), offset) = st.split(v) {
                    st.apart.insert((n, k - offset));
                }
            }
            _ => {}
        }
    }

    pub(super) fn learn_bounds(&mut self, rv: &Rvalue, st: &mut State, learned: &mut Learned) {
        if self.prover.is_none() {
            return;
        }
        let (bounds, of_type) = match rv {
            Rvalue::Bin(op, a, b) => {
                let Some(Ty::Int(t)) = self.type_of_operand(a) else {
                    return;
                };
                let of_type = (int_min(t), int_max(t));
                let exact = self.arithmetic(*op, a, b, st);
                let wraps = matches!(op, BinOp::WrapAdd | BinOp::WrapSub | BinOp::WrapMul);
                if wraps && !within(exact, of_type) {
                    return;
                }
                (exact, of_type)
            }
            Rvalue::Cast(o, Ty::Int(t)) => {
                learned.val = self.value(o, st);
                let Some(from) = self.bounds(o, st) else {
                    return;
                };
                let of_type = (int_min(*t), int_max(*t));
                ((from.0.max(of_type.0), from.1.min(of_type.1)), from)
            }
            Rvalue::Call(f, _) => {
                let returns = self.prover.as_ref().and_then(|p| p.returns_of.get(f));
                let Some(returns) = returns else {
                    return;
                };
                (*returns, (i128::MIN, i128::MAX))
            }
            Rvalue::Builtin(Builtin::StrLen | Builtin::DictLen, ..) => {
                ((0, LONGEST_LIST), (i128::MIN, i128::MAX))
            }
            Rvalue::Builtin(Builtin::IntAbs, args, _) => {
                let Some((low, high)) = self.bounds(&args[0], st) else {
                    return;
                };
                ((0, low.abs().max(high.abs())), (i128::MIN, i128::MAX))
            }
            _ => return,
        };
        let v = match learned.val {
            Some(v) => v,
            None => self.fresh(),
        };
        learned.val = Some(v);
        if bounds.0 > of_type.0 {
            st.assume_low(v, bounds.0);
        }
        if bounds.1 < of_type.1 {
            st.assume_at_most(v, Val::Int(bounds.1));
        }
        if let Rvalue::Bin(op, a, b) = rv {
            self.learn_order(*op, a, b, v, st);
        }
    }

    fn learn_order(&mut self, op: BinOp, a: &Operand, b: &Operand, result: Val, st: &mut State) {
        let (Some(x), Some(y)) = (self.bounds(a, st), self.bounds(b, st)) else {
            return;
        };
        let (Some(a), Some(b)) = (self.value(a, st), self.value(b, st)) else {
            return;
        };
        match op {
            BinOp::Sub if y.0 > 0 => st.assume_less(result, a),
            BinOp::Sub if y.0 == 0 => st.assume_at_most(result, a),
            BinOp::Mod if x.0 >= 0 && y.0 > 0 => {
                st.assume_less(result, b);
                st.assume_at_most(result, a);
            }
            BinOp::Div if x.0 >= 0 && y.0 > 0 => st.assume_at_most(result, a),
            BinOp::Shr | BinOp::BitAnd if x.0 >= 0 && y.0 >= 0 => st.assume_at_most(result, a),
            _ => {}
        }
    }

    pub(super) fn only_reads_its_arguments(&self, rv: &Rvalue) -> bool {
        let (Some(prover), Rvalue::Call(f, _)) = (&self.prover, rv) else {
            return false;
        };
        let f = &prover.funcs[*f];
        f.params.iter().all(|x| {
            f.read_only.contains(x)
                || matches!(
                    f.locals[*x].ty,
                    Ty::Int(_) | Ty::Float(_) | Ty::Bool | Ty::Char | Ty::Str
                )
        })
    }

    pub(super) fn default_is_unreachable(&self, scrut: &Place, covered: usize) -> bool {
        self.prover.is_some()
            && matches!(self.shape.definition(scrut),
                Some(TypeDefKind::Enum { variants }) if variants.len() == covered)
    }
}

fn has_index(p: &Place) -> bool {
    match p {
        Place::Local(_) => false,
        Place::Index(..) | Place::IndexU(..) => true,
        Place::Deref(q) | Place::Field(q, _) | Place::VariantField(q, ..) => has_index(q),
    }
}
