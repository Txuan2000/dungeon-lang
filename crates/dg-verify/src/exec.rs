use crate::scan::*;
use crate::state::*;
use crate::value::*;
use dg_ir::*;
use std::collections::BTreeSet;

const DEEPEST_INLINE: usize = 6;
const LARGEST_INLINE: usize = 60;
const LOOP_ROUNDS: usize = 24;
const OUT_OF_RANGE: &str = "chỉ số có thể ngoài phạm vi";

pub(crate) struct Unsupported(pub(crate) &'static str, pub(crate) String);
pub(crate) type R<T> = Result<T, Unsupported>;

pub(crate) fn unsupported<T>(what: impl Into<String>) -> R<T> {
    unsupported_as("not_modelled", what)
}

fn unsupported_as<T>(code: &'static str, what: impl Into<String>) -> R<T> {
    Err(Unsupported(code, what.into()))
}

pub(crate) struct Goal {
    pub(crate) what: String,
    pub(crate) loc: Option<String>,
    pub(crate) lines: usize,
    pub(crate) pc: String,
    pub(crate) goal: String,
}

pub(crate) struct Input {
    pub(crate) name: String,
    pub(crate) ty: Ty,
    pub(crate) value: Sym,
}

type Returned = (State, Option<Sym>);

#[derive(Clone, PartialEq, Eq, PartialOrd, Ord, Debug)]
enum Part {
    Field(usize),
    Payload(usize, usize),
    Elements,
}

type Written = (usize, Vec<Part>);

struct Mark {
    lines: usize,
    goals: usize,
    writes: usize,
    returns: usize,
    roots: usize,
    trusted: BTreeSet<String>,
    called: BTreeSet<FuncId>,
}

pub(crate) struct Exec<'a> {
    pub(crate) p: &'a Program,
    pub(crate) has_contract: &'a [bool],
    pub(crate) script: Script,
    pub(crate) goals: Vec<Goal>,
    pub(crate) strings: Vec<String>,
    pub(crate) taken_on_trust: BTreeSet<String>,
    pub(crate) called: BTreeSet<FuncId>,
    pub(crate) loc: Option<String>,
    roots: Vec<Root>,
    base: usize,
    current: FuncId,
    writes: Vec<Written>,
    loops: Vec<Vec<State>>,
    returns: Vec<Vec<Returned>>,
    inlined: Vec<FuncId>,
    called_at: Vec<(String, Option<String>)>,
}

impl<'a> Exec<'a> {
    pub(crate) fn new(p: &'a Program, has_contract: &'a [bool]) -> Exec<'a> {
        Exec {
            p,
            has_contract,
            script: Script::new(),
            goals: vec![],
            strings: vec![String::new()],
            taken_on_trust: BTreeSet::new(),
            called: BTreeSet::new(),
            loc: None,
            roots: vec![],
            base: 0,
            current: 0,
            writes: vec![],
            loops: vec![],
            returns: vec![],
            inlined: vec![],
            called_at: vec![],
        }
    }

    pub(crate) fn function(&mut self, f: FuncId, inputs: &mut Vec<Input>) -> R<String> {
        let func = &self.p.funcs[f];
        if is_async(func) {
            return unsupported_as("async", "hàm `async`");
        }
        if func.extern_c.is_some() {
            return unsupported_as("no_body", "hàm không có thân");
        }
        if !func.captures.is_empty() {
            return unsupported_as("captures", "lambda dùng biến bên ngoài");
        }
        let mut st = State {
            pc: "true".into(),
            vals: vec![],
        };
        let mut args = vec![];
        for x in &func.params {
            let l = &func.locals[*x];
            let (ty, by_ref) = match &l.ty {
                Ty::Ref(t) => ((**t).clone(), true),
                t => (t.clone(), false),
            };
            let value = self.fresh(&ty)?;
            args.push(match by_ref {
                true => Sym::Ref(self.ghost(&ty, value.clone(), true, &mut st)),
                false => value.clone(),
            });
            inputs.push(Input {
                name: l.name.clone(),
                ty,
                value,
            });
        }
        let ends = self.body_of(f, args, &mut st)?;
        Ok(ends
            .iter()
            .fold("false".to_string(), |r, (s, _)| or(&r, &s.pc)))
    }

    fn body_of(&mut self, f: FuncId, args: Vec<Sym>, st: &mut State) -> R<Vec<Returned>> {
        let func = &self.p.funcs[f];
        let (base, current) = (self.base, self.current);
        let loops = std::mem::take(&mut self.loops);
        self.base = self.roots.len();
        self.current = f;
        for l in &func.locals {
            self.roots.push(Root {
                ty: l.ty.clone(),
                writable: true,
            });
        }
        let mut inside = st.clone();
        for x in 0..func.locals.len() {
            inside.set(self.base + x, None);
        }
        for (x, v) in func.captures.iter().chain(&func.params).zip(args) {
            inside.set(self.base + x, Some(v));
        }
        self.inlined.push(f);
        self.returns.push(vec![]);
        let end = self.block(&func.body, inside);
        let mut ends = self.returns.pop().unwrap_or_default();
        self.inlined.pop();
        self.loops = loops;
        self.base = base;
        self.current = current;
        if let Some(end) = end? {
            ends.push((end, None));
        }
        Ok(ends)
    }

    fn ghost(&mut self, ty: &Ty, v: Sym, writable: bool, st: &mut State) -> Target {
        let root = self.roots.len();
        self.roots.push(Root {
            ty: ty.clone(),
            writable,
        });
        st.set(root, Some(v));
        Target {
            root,
            steps: vec![],
        }
    }

    pub(crate) fn fresh(&mut self, ty: &Ty) -> R<Sym> {
        let v = self.shape(ty, false, &mut vec![])?;
        self.well_formed(&v, "true");
        Ok(v)
    }

    pub(crate) fn any_bool(&mut self) -> R<String> {
        self.leaf(Sort::Bool, false)
    }

    fn leaf(&mut self, sort: Sort, lifted: bool) -> R<String> {
        let name = self.script.declare(&sorted(sort, lifted));
        name.ok_or_else(|| {
            Unsupported(
                "too_complex",
                "điều kiện quá phức tạp trong `all`/`any`".into(),
            )
        })
    }

    fn shape(&mut self, ty: &Ty, lifted: bool, inside: &mut Vec<TypeId>) -> R<Sym> {
        if let Some(sort) = scalar_sort(ty) {
            return Ok(Sym::Scalar(self.leaf(sort, lifted)?, sort));
        }
        Ok(match ty {
            Ty::Str => Sym::Str(self.leaf(Sort::Bits(64), lifted)?),
            Ty::List(t) => {
                let len = self.leaf(Sort::Bits(64), lifted)?;
                Sym::List(len, Box::new(self.elements(t, lifted, inside)?))
            }
            Ty::Array(t, n) if !lifted => {
                let elements = self.elements(t, false, inside)?;
                Sym::List(index(*n as u64), Box::new(elements))
            }
            Ty::Adt(id) if !inside.contains(id) => {
                inside.push(*id);
                let v = match &self.p.types[*id].kind {
                    TypeDefKind::Struct { fields, .. } => {
                        let types = fields.iter().map(|(_, t)| t);
                        Sym::Struct(self.shapes(types, lifted, inside)?)
                    }
                    TypeDefKind::Enum { variants } => {
                        let tag = self.leaf(Sort::Bits(32), lifted)?;
                        let mut payload = vec![];
                        for (_, types) in variants {
                            payload.push(self.shapes(types.iter(), lifted, inside)?);
                        }
                        Sym::Enum(tag, payload)
                    }
                };
                inside.pop();
                v
            }
            t => Sym::Unknown(t.clone()),
        })
    }

    fn shapes<'t>(
        &mut self,
        types: impl Iterator<Item = &'t Ty>,
        lifted: bool,
        inside: &mut Vec<TypeId>,
    ) -> R<Vec<Sym>> {
        types.map(|t| self.shape(t, lifted, inside)).collect()
    }

    fn elements(&mut self, t: &Ty, lifted: bool, inside: &mut Vec<TypeId>) -> R<Sym> {
        if lifted {
            return Ok(Sym::Unknown(t.clone()));
        }
        self.shape(t, true, inside)
    }

    fn any_elements(&mut self, t: &Ty) -> R<Sym> {
        self.elements(t, false, &mut vec![])
    }

    fn well_formed(&mut self, v: &Sym, pc: &str) {
        let when = |fact: String| or(&not(pc), &fact);
        match v {
            Sym::Scalar(..) | Sym::Ref(_) | Sym::Fun(..) | Sym::Unknown(_) => {}
            Sym::Str(id) => {
                let len = format!("(strlen {id})");
                let empty = format!("(= (= {len} {zero}) (= {id} {zero}))", zero = index(0));
                self.script.always(when(and(&is_length(&len), &empty)));
            }
            Sym::Struct(v) => v.iter().for_each(|x| self.well_formed(x, pc)),
            Sym::Enum(tag, payload) => {
                let n = bits(payload.len() as i128, 32);
                self.script.always(when(format!("(bvult {tag} {n})")));
                payload
                    .iter()
                    .flatten()
                    .for_each(|x| self.well_formed(x, pc));
            }
            Sym::List(len, _) => self.script.always(when(is_length(len))),
        }
    }

    fn zero(&mut self, ty: &Ty) -> R<Sym> {
        if let Some(sort) = scalar_sort(ty) {
            let term = match sort {
                Sort::Bits(w) => bits(0, w),
                Sort::Bool => "false".into(),
                Sort::Float(t) => float(0.0, t),
            };
            return Ok(Sym::Scalar(term, sort));
        }
        Ok(match ty {
            Ty::Str => Sym::Str(index(0)),
            Ty::List(t) => {
                let elements = match self.script.bound {
                    Some(_) => Sym::Unknown((**t).clone()),
                    None => self.any_elements(t)?,
                };
                Sym::List(index(0), Box::new(elements))
            }
            Ty::Adt(id) => match &self.p.types[*id].kind {
                TypeDefKind::Struct { fields, .. } => {
                    Sym::Struct(self.zeros(fields.iter().map(|(_, t)| t))?)
                }
                TypeDefKind::Enum { variants } => {
                    let mut payload = vec![];
                    for (_, types) in variants {
                        payload.push(self.zeros(types.iter())?);
                    }
                    Sym::Enum(bits(0, 32), payload)
                }
            },
            t => Sym::Unknown(t.clone()),
        })
    }

    fn zeros<'t>(&mut self, types: impl Iterator<Item = &'t Ty>) -> R<Vec<Sym>> {
        types.map(|t| self.zero(t)).collect()
    }

    pub(crate) fn prove(&mut self, st: &State, what: impl Into<String>, goal: String) {
        if goal == "true" || st.pc == "false" {
            return;
        }
        let what = self.said_from_outside(what.into());
        if let Some(b) = &mut self.script.bound {
            b.goals.push((what, or(&not(&st.pc), &goal)));
            return;
        }
        let loc = match self.called_at.first() {
            Some((_, at)) => at.clone(),
            None => self.loc.clone(),
        };
        self.goals.push(Goal {
            what,
            loc,
            lines: self.script.lines.len(),
            pc: st.pc.clone(),
            goal: goal.clone(),
        });
        self.script.assume(st, &goal);
    }

    fn said_from_outside(&self, what: String) -> String {
        let Some((name, _)) = self.called_at.first() else {
            return what;
        };
        if name.contains(".lambda") {
            return format!("trong lambda: {what}");
        }
        let place = self.loc.as_ref().map(|l| format!(" ({l})"));
        format!("gọi `{name}`: {what}{}", place.unwrap_or_default())
    }

    fn string(&mut self, s: &str) -> Sym {
        let at = self.strings.iter().position(|x| x == s);
        let at = at.unwrap_or_else(|| {
            self.strings.push(s.to_string());
            self.strings.len() - 1
        });
        Sym::Str(index(at as u64))
    }

    fn target(&mut self, p: &Place, st: &mut State) -> R<Target> {
        Ok(match p {
            Place::Local(x) => Target {
                root: self.base + x,
                steps: vec![],
            },
            Place::Deref(q) => {
                let at = self.target(q, st)?;
                self.pointed_by(&at, st)?
            }
            Place::Field(q, i) => self.step(q, Step::Field(*i), st)?,
            Place::VariantField(q, v, i) => self.step(q, Step::Payload(*v, *i), st)?,
            Place::Index(q, i) | Place::IndexU(q, i) => {
                let i = self.scalar(i, st)?;
                let mut at = self.target(q, st)?;
                let Sym::List(len, _) = self.read(&at, st)? else {
                    return unsupported("đọc theo chỉ số trên giá trị chưa mô tả được");
                };
                self.prove(st, OUT_OF_RANGE, between(&index(0), &i, &len));
                at.steps.push(Step::At(i));
                at
            }
        })
    }

    fn step(&mut self, q: &Place, step: Step, st: &mut State) -> R<Target> {
        let mut at = self.target(q, st)?;
        at.steps.push(step);
        Ok(at)
    }

    fn pointed_by(&mut self, at: &Target, st: &mut State) -> R<Target> {
        match self.read(at, st)? {
            Sym::Ref(t) => Ok(t),
            Sym::Unknown(Ty::Ref(t)) => {
                let v = self.fresh(&t)?;
                let to = self.ghost(&t, v, false, st);
                if at.steps.is_empty() {
                    st.set(at.root, Some(Sym::Ref(to.clone())));
                }
                Ok(to)
            }
            _ => unsupported("tham chiếu chưa mô tả được"),
        }
    }

    fn read(&mut self, at: &Target, st: &State) -> R<Sym> {
        let Some(mut v) = st.get(at.root).cloned() else {
            return unsupported("đọc biến chưa có giá trị trên mọi đường đi");
        };
        for step in &at.steps {
            v = self.expanded(v)?;
            v = match (step, &v) {
                (Step::Field(i), Sym::Struct(fields)) => fields[*i].clone(),
                (Step::Payload(k, i), Sym::Enum(_, payload)) => payload[*k][*i].clone(),
                (Step::At(i), Sym::List(_, elements)) => self.element(elements, i, st),
                _ => return unsupported("đọc một phần của giá trị chưa mô tả được"),
            };
        }
        self.expanded(v)
    }

    fn expanded(&mut self, v: Sym) -> R<Sym> {
        match v {
            Sym::Unknown(t) if !matches!(t, Ty::Ref(_)) => self.fresh(&t),
            v => Ok(v),
        }
    }

    fn element(&mut self, elements: &Sym, i: &str, st: &State) -> Sym {
        self.script.point(i);
        let v = self.named(elements.select(i), false);
        self.well_formed(&v, &st.pc);
        v
    }

    fn named(&mut self, v: Sym, lifted: bool) -> Sym {
        let script = &mut self.script;
        v.each(lifted, &mut |t, sort| script.define(sort, t.to_string()))
    }

    fn write(&mut self, at: &Target, v: Sym, st: &mut State) -> R<()> {
        if !self.roots[at.root].writable {
            return unsupported("ghi qua tham chiếu chưa biết trỏ tới đâu");
        }
        let whole = match (at.steps.is_empty(), st.get(at.root).cloned()) {
            (true, _) => v,
            (false, Some(old)) => self.replaced(old, &at.steps, v)?,
            (false, None) => return unsupported("sửa biến chưa có giá trị trên mọi đường đi"),
        };
        let mut parts = vec![];
        for step in &at.steps {
            parts.push(match step {
                Step::Field(i) => Part::Field(*i),
                Step::Payload(k, i) => Part::Payload(*k, *i),
                Step::At(_) => Part::Elements,
            });
            if matches!(step, Step::At(_)) {
                break;
            }
        }
        self.writes.push((at.root, parts));
        st.set(at.root, Some(whole));
        Ok(())
    }

    fn replaced(&mut self, old: Sym, steps: &[Step], v: Sym) -> R<Sym> {
        let Some((first, rest)) = steps.split_first() else {
            return Ok(v);
        };
        Ok(match (first, old) {
            (_, Sym::Unknown(t)) => Sym::Unknown(t),
            (Step::Field(i), Sym::Struct(mut fields)) => {
                fields[*i] = self.replaced(fields[*i].clone(), rest, v)?;
                Sym::Struct(fields)
            }
            (Step::Payload(k, i), Sym::Enum(tag, mut payload)) => {
                payload[*k][*i] = self.replaced(payload[*k][*i].clone(), rest, v)?;
                Sym::Enum(tag, payload)
            }
            (Step::At(i), Sym::List(len, elements)) => {
                let one = self.replaced(elements.select(i), rest, v)?;
                Sym::List(len, Box::new(self.stored(&elements, i, &one)))
            }
            _ => return unsupported("sửa một phần của giá trị chưa mô tả được"),
        })
    }

    fn stored(&mut self, elements: &Sym, i: &str, v: &Sym) -> Sym {
        self.script.point(i);
        self.named(elements.store(i, v), true)
    }

    fn operand(&mut self, o: &Operand, st: &mut State) -> R<Sym> {
        Ok(match o {
            Operand::Copy(p) => {
                let at = self.target(p, st)?;
                let v = self.read(&at, st)?;
                if let (Sym::Scalar(t, _), Some(Ty::Char)) = (&v, self.type_of(&at)) {
                    self.script.assume(st, &is_char(t));
                }
                v
            }
            Operand::Const(c) => match c {
                Const::Int(v, t) => Sym::Scalar(bits(*v, t.bits()), Sort::Bits(t.bits())),
                Const::Float(v, t) => Sym::Scalar(float(*v, *t), Sort::Float(*t)),
                Const::Bool(b) => Sym::Scalar(b.to_string(), Sort::Bool),
                Const::Char(c) => Sym::Scalar(bits(*c as i128, 32), Sort::Bits(32)),
                Const::Str(s) => self.string(s),
            },
        })
    }

    fn operands(&mut self, v: &[Operand], st: &mut State) -> R<Vec<Sym>> {
        v.iter().map(|o| self.operand(o, st)).collect()
    }

    pub(crate) fn scalar(&mut self, o: &Operand, st: &mut State) -> R<String> {
        match self.operand(o, st)? {
            Sym::Scalar(t, _) | Sym::Str(t) => Ok(t),
            _ => unsupported("phép tính trên giá trị chưa mô tả được"),
        }
    }

    fn type_of(&self, at: &Target) -> Option<Ty> {
        let mut ty = self.roots[at.root].ty.clone();
        for step in &at.steps {
            ty = self.part_type(&ty, step)?;
        }
        Some(ty)
    }

    fn part_type(&self, ty: &Ty, step: &Step) -> Option<Ty> {
        let kind = |id: &TypeId| &self.p.types[*id].kind;
        match (step, ty) {
            (Step::Field(i), Ty::Adt(id)) => match kind(id) {
                TypeDefKind::Struct { fields, .. } => Some(fields.get(*i)?.1.clone()),
                _ => None,
            },
            (Step::Payload(k, i), Ty::Adt(id)) => match kind(id) {
                TypeDefKind::Enum { variants } => variants.get(*k)?.1.get(*i).cloned(),
                _ => None,
            },
            (Step::At(_), Ty::List(t) | Ty::Array(t, _)) => Some((**t).clone()),
            _ => None,
        }
    }

    pub(crate) fn operand_type(&self, o: &Operand) -> Option<Ty> {
        Some(match o {
            Operand::Const(Const::Int(_, t)) => Ty::Int(*t),
            Operand::Const(Const::Float(_, t)) => Ty::Float(*t),
            Operand::Const(Const::Bool(_)) => Ty::Bool,
            Operand::Const(Const::Char(_)) => Ty::Char,
            Operand::Const(Const::Str(_)) => Ty::Str,
            Operand::Copy(p) => self.place_type(p)?,
        })
    }

    fn place_type(&self, p: &Place) -> Option<Ty> {
        match p {
            Place::Local(x) => Some(self.roots[self.base + x].ty.clone()),
            Place::Deref(q) => match self.place_type(q)? {
                Ty::Ref(t) => Some(*t),
                _ => None,
            },
            Place::Field(q, i) => self.part_type(&self.place_type(q)?, &Step::Field(*i)),
            Place::VariantField(q, k, i) => {
                self.part_type(&self.place_type(q)?, &Step::Payload(*k, *i))
            }
            Place::Index(q, _) | Place::IndexU(q, _) => {
                self.part_type(&self.place_type(q)?, &Step::At(String::new()))
            }
        }
    }

    fn joined(&mut self, a: Returned, b: Returned) -> R<Returned> {
        let ((mut a, va), (b, vb)) = (a, b);
        let pc = a.pc.clone();
        for root in 0..a.vals.len().max(b.vals.len()) {
            let v = match (a.get(root).cloned(), b.get(root).cloned()) {
                (Some(x), Some(y)) => self.either(&pc, x, y, &mut a, &b)?,
                _ => None,
            };
            a.set(root, v);
        }
        let value = match (va, vb) {
            (Some(x), Some(y)) => self.either(&pc, x, y, &mut a, &b)?,
            _ => None,
        };
        let pc = or(&a.pc, &b.pc);
        a.pc = self.script.define("Bool", pc);
        Ok((a, value))
    }

    fn either(&mut self, when: &str, x: Sym, y: Sym, a: &mut State, b: &State) -> R<Option<Sym>> {
        if x == y {
            return Ok(Some(x));
        }
        let (Sym::Ref(at_x), Sym::Ref(at_y)) = (&x, &y) else {
            return Ok(self.chosen(when, &x, &y));
        };
        let Some(t) = self.type_of(at_x) else {
            return Ok(None);
        };
        let (Ok(x), Ok(y)) = (self.read(at_x, a), self.read(at_y, b)) else {
            return Ok(None);
        };
        let v = self.chosen(when, &x, &y);
        Ok(v.map(|v| Sym::Ref(self.ghost(&t, v, false, a))))
    }

    fn chosen(&mut self, when: &str, x: &Sym, y: &Sym) -> Option<Sym> {
        let script = &mut self.script;
        x.merge(y, false, &mut |x, y, sort| match x == y {
            true => x.to_string(),
            false => script.define(sort, format!("(ite {when} {x} {y})")),
        })
    }

    fn all_joined(&mut self, states: Vec<Returned>) -> R<Option<Returned>> {
        let mut states = states.into_iter().filter(|(s, _)| s.pc != "false");
        let Some(mut all) = states.next() else {
            return Ok(None);
        };
        for s in states {
            all = self.joined(all, s)?;
        }
        Ok(Some(all))
    }

    fn arm(&mut self, st: &State, cond: &str, body: &[Stmt]) -> R<(String, Option<State>)> {
        let pc = and(&st.pc, cond);
        let pc = self.script.define("Bool", pc);
        let inside = State {
            pc: pc.clone(),
            vals: st.vals.clone(),
        };
        Ok((pc, self.block(body, inside)?))
    }

    fn after_arms(&mut self, before: &str, arms: Vec<(String, Option<State>)>) -> R<Option<State>> {
        let every_arm_goes_on = arms
            .iter()
            .all(|(pc, end)| end.as_ref().is_some_and(|e| e.pc == *pc));
        let ends = arms.into_iter().filter_map(|(_, end)| Some((end?, None)));
        let joined = self.all_joined(ends.collect())?;
        Ok(joined.map(|(mut st, _)| {
            if every_arm_goes_on {
                st.pc = before.to_string();
            }
            st
        }))
    }

    fn block(&mut self, body: &[Stmt], mut st: State) -> R<Option<State>> {
        for s in body {
            if st.pc == "false" {
                return Ok(None);
            }
            let next = match s {
                Stmt::Assign(d, rv) => {
                    let v = self.rvalue(rv, &mut st)?;
                    if st.pc != "false" {
                        let Some(v) = v else {
                            return unsupported("gán kết quả của phép không có giá trị");
                        };
                        let at = self.target(d, &mut st)?;
                        self.write(&at, v, &mut st)?;
                    }
                    Some(st)
                }
                Stmt::Eval(rv) => {
                    self.rvalue(rv, &mut st)?;
                    Some(st)
                }
                Stmt::Drop(_) => Some(st),
                Stmt::If { cond, then, els } => {
                    let c = self.scalar(cond, &mut st)?;
                    let arms = vec![self.arm(&st, &c, then)?, self.arm(&st, &not(&c), els)?];
                    self.after_arms(&st.pc, arms)?
                }
                Stmt::Switch {
                    scrut,
                    cases,
                    default,
                } => {
                    let at = self.target(scrut, &mut st)?;
                    let Sym::Enum(tag, _) = self.read(&at, &st)? else {
                        return unsupported("`match` trên giá trị chưa mô tả được");
                    };
                    let mut arms = vec![];
                    let mut others = "true".to_string();
                    for (k, body) in cases {
                        let is = format!("(= {tag} {})", bits(*k as i128, 32));
                        others = and(&others, &not(&is));
                        arms.push(self.arm(&st, &is, body)?);
                    }
                    arms.push(self.arm(&st, &others, default)?);
                    self.after_arms(&st.pc, arms)?
                }
                Stmt::Loop(body) => self.repeat(body, st)?,
                Stmt::Break => {
                    if let Some(l) = self.loops.last_mut() {
                        l.push(st);
                    }
                    None
                }
                Stmt::Continue => None,
                Stmt::Return(v) => {
                    let v = match v {
                        Some(o) => Some(self.operand(o, &mut st)?),
                        None => None,
                    };
                    if let Some(r) = self.returns.last_mut() {
                        r.push((st, v));
                    }
                    None
                }
                Stmt::Contract(..) => return unsupported("hợp đồng chưa được trải ra"),
            };
            match next {
                Some(next) => st = next,
                None => return Ok(None),
            }
        }
        Ok((st.pc != "false").then_some(st))
    }

    fn mark(&self) -> Mark {
        Mark {
            lines: self.script.lines.len(),
            goals: self.goals.len(),
            writes: self.writes.len(),
            returns: self.returns.last().map_or(0, Vec::len),
            roots: self.roots.len(),
            trusted: self.taken_on_trust.clone(),
            called: self.called.clone(),
        }
    }

    fn undo(&mut self, mark: &Mark) {
        self.script.undo_to(mark.lines);
        self.goals.truncate(mark.goals);
        self.writes.truncate(mark.writes);
        if let Some(r) = self.returns.last_mut() {
            r.truncate(mark.returns);
        }
        self.roots.truncate(mark.roots);
        self.taken_on_trust = mark.trusted.clone();
        self.called = mark.called.clone();
    }

    fn repeat(&mut self, body: &[Stmt], st: State) -> R<Option<State>> {
        if self.script.bound.is_some() {
            return unsupported_as("too_complex", "vòng lặp trong điều kiện của `all`/`any`");
        }
        let mark = self.mark();
        let mut changed: BTreeSet<Written> = BTreeSet::new();
        for _ in 0..LOOP_ROUNDS {
            let head = self.at_any_iteration(&st, &changed, body)?;
            self.loops.push(vec![]);
            self.block(body, head)?;
            let left = self.loops.pop().unwrap_or_default();
            let new: Vec<Written> = self.writes[mark.writes..]
                .iter()
                .filter(|(root, _)| *root < mark.roots && st.get(*root).is_some())
                .filter(|w| !changed.iter().any(|c| covers(c, w)))
                .cloned()
                .collect();
            if new.is_empty() {
                self.writes.extend(changed);
                let ends = left.into_iter().map(|s| (s, None)).collect();
                return Ok(self.all_joined(ends)?.map(|(s, _)| s));
            }
            self.undo(&mark);
            changed.extend(new);
        }
        unsupported_as("too_complex", "vòng lặp sửa quá nhiều chỗ khác nhau")
    }

    fn at_any_iteration(
        &mut self,
        entry: &State,
        changed: &BTreeSet<Written>,
        body: &[Stmt],
    ) -> R<State> {
        let mut st = entry.clone();
        for w in changed {
            if changed.iter().any(|c| c != w && covers(c, w)) {
                continue;
            }
            let (root, parts) = w;
            if let Some(old) = st.get(*root).cloned() {
                let ty = self.roots[*root].ty.clone();
                let v = self.unknown_part(old, &ty, parts)?;
                st.set(*root, Some(v));
            }
        }
        self.counters_move_one_way(entry, &st, body);
        Ok(st)
    }

    fn unknown_part(&mut self, old: Sym, ty: &Ty, parts: &[Part]) -> R<Sym> {
        let Some((first, rest)) = parts.split_first() else {
            return self.fresh(ty);
        };
        let step = match first {
            Part::Field(i) => Step::Field(*i),
            Part::Payload(k, i) => Step::Payload(*k, *i),
            Part::Elements => Step::At(String::new()),
        };
        let Some(t) = self.part_type(ty, &step) else {
            return self.fresh(ty);
        };
        Ok(match (step, old) {
            (_, Sym::Unknown(t)) => Sym::Unknown(t),
            (Step::Field(i), Sym::Struct(mut fields)) => {
                fields[i] = self.unknown_part(fields[i].clone(), &t, rest)?;
                Sym::Struct(fields)
            }
            (Step::Payload(k, i), Sym::Enum(tag, mut payload)) => {
                payload[k][i] = self.unknown_part(payload[k][i].clone(), &t, rest)?;
                Sym::Enum(tag, payload)
            }
            (Step::At(_), Sym::List(len, _)) => Sym::List(len, Box::new(self.any_elements(&t)?)),
            _ => self.fresh(ty)?,
        })
    }

    fn counters_move_one_way(&mut self, entry: &State, head: &State, body: &[Stmt]) {
        let func = &self.p.funcs[self.current];
        let borrowed = borrowed_locals(&func.body);
        let term = |st: &State, x: LocalId| match st.get(self.base + x) {
            Some(Sym::Scalar(t, _)) => Some(t.clone()),
            _ => None,
        };
        let mut facts = vec![];
        for (x, l) in func.locals.iter().enumerate() {
            let Ty::Int(t) = l.ty else {
                continue;
            };
            let (Some(first), Some(now)) = (term(entry, x), term(head, x)) else {
                continue;
            };
            if first == now || borrowed.contains(&x) {
                continue;
            }
            let less = if t.signed() { "bvsle" } else { "bvule" };
            let steps = steps_of(x, body);
            if !steps.is_empty() && steps.iter().all(|s| s.is_some_and(|k| k >= 0)) {
                facts.push(format!("({less} {first} {now})"));
            }
            if !steps.is_empty() && steps.iter().all(|s| s.is_some_and(|k| k <= 0)) {
                facts.push(format!("({less} {now} {first})"));
            }
            let end = limit_of_range(x, body).filter(|_| steps == [Some(1)]);
            let end = end
                .and_then(|end| term(head, end).filter(|e| term(entry, end).as_ref() == Some(e)));
            if let Some(end) = end {
                facts.push(format!("(or (= {now} {first}) ({less} {now} {end}))"));
            }
        }
        for f in facts {
            self.script.assume(head, &f);
        }
    }

    fn rvalue(&mut self, rv: &Rvalue, st: &mut State) -> R<Option<Sym>> {
        Ok(Some(match rv {
            Rvalue::Use(o) => self.operand(o, st)?,
            Rvalue::Ref(p) => Sym::Ref(self.target(p, st)?),
            Rvalue::Clone(p) => {
                let at = self.target(p, st)?;
                self.read(&at, st)?
            }
            Rvalue::Tag(p) => {
                let at = self.target(p, st)?;
                match self.read(&at, st)? {
                    Sym::Enum(tag, _) => Sym::Scalar(tag, Sort::Bits(32)),
                    _ => return unsupported("đọc nhãn của giá trị chưa mô tả được"),
                }
            }
            Rvalue::Bin(op, a, b) => self.binary(*op, a, b, st)?,
            Rvalue::Un(op, o) => self.unary(*op, o, st)?,
            Rvalue::Cast(o, to) => self.cast(o, to, st)?,
            Rvalue::Struct(_, v) => Sym::Struct(self.operands(v, st)?),
            Rvalue::Variant(id, k, v) => {
                let given = self.operands(v, st)?;
                let Sym::Enum(_, mut payload) = self.zero(&Ty::Adt(*id))? else {
                    return unsupported("giá trị enum chưa mô tả được");
                };
                payload[*k as usize] = given;
                Sym::Enum(bits(*k as i128, 32), payload)
            }
            Rvalue::List(t, v) | Rvalue::Array(t, v) => {
                let items = self.operands(v, st)?;
                let mut elements = self.any_elements(t)?;
                for (i, x) in items.iter().enumerate() {
                    elements = self.stored(&elements, &index(i as u64), x);
                }
                Sym::List(index(items.len() as u64), Box::new(elements))
            }
            Rvalue::Dict(k, v, pairs) => {
                for (k, v) in pairs {
                    self.operand(k, st)?;
                    self.operand(v, st)?;
                }
                Sym::Unknown(Ty::Dict(Box::new(k.clone()), Box::new(v.clone())))
            }
            Rvalue::Format(parts) => {
                for part in parts {
                    if let FmtPart::Val(o, _) | FmtPart::Spec(o, ..) | FmtPart::SpecDyn(o, ..) =
                        part
                    {
                        self.operand(o, st)?;
                    }
                }
                self.fresh(&Ty::Str)?
            }
            Rvalue::Zero(t) => self.zero(t)?,
            Rvalue::Closure(f, caps) => Sym::Fun(*f, self.operands(caps, st)?),
            Rvalue::CloNew(f, caps) => {
                self.operands(caps, st)?;
                let f = &self.p.funcs[*f];
                let params = f.params.iter().map(|x| f.locals[*x].ty.clone()).collect();
                Sym::Unknown(Ty::Clo(params, Box::new(f.ret.clone())))
            }
            Rvalue::CloView(o) => match self.operand_type(o) {
                Some(Ty::Clo(a, r)) => Sym::Unknown(Ty::Fn(a, r)),
                _ => return unsupported("hàm lưu được"),
            },
            Rvalue::Builtin(b, args, ret) => return self.builtin(*b, args, ret, st),
            Rvalue::Call(f, args) => return self.call(*f, args, st),
            Rvalue::CallFn(o, args) => return self.call_value(o, args, st),
            Rvalue::CFnPtr(_) | Rvalue::CallCFn(..) => {
                return unsupported_as("c_function_pointer", "con trỏ hàm C")
            }
        }))
    }

    fn call_value(&mut self, o: &Operand, args: &[Operand], st: &mut State) -> R<Option<Sym>> {
        let f = self.operand(o, st)?;
        let args = self.operands(args, st)?;
        if let Sym::Fun(f, caps) = f {
            if self.fits_inline(f) {
                let all = caps.into_iter().chain(args).collect();
                return self.inline(f, all, st);
            }
        }
        let Some(Ty::Fn(_, ret) | Ty::Clo(_, ret)) = self.operand_type(o) else {
            return unsupported("gọi hàm chưa rõ kiểu");
        };
        self.taken_on_trust.insert("hàm truyền vào qua biến".into());
        self.unknown_changes(&args, &[], st)?;
        self.result(&ret, st)
    }

    fn result(&mut self, ret: &Ty, st: &mut State) -> R<Option<Sym>> {
        Ok(match ret {
            Ty::Unit => None,
            Ty::Never => {
                self.prove(st, "gọi hàm luôn panic", "false".into());
                st.pc = "false".into();
                None
            }
            Ty::Ref(t) => {
                let v = self.fresh(t)?;
                Some(Sym::Ref(self.ghost(t, v, false, st)))
            }
            t => Some(self.fresh(t)?),
        })
    }

    fn unknown_changes(&mut self, args: &[Sym], read_only: &[bool], st: &mut State) -> R<()> {
        for (i, arg) in args.iter().enumerate() {
            let (Sym::Ref(at), false) = (arg, read_only.get(i) == Some(&true)) else {
                continue;
            };
            let Some(t) = self.type_of(at) else {
                return unsupported("hàm sửa một giá trị chưa mô tả được");
            };
            let v = self.fresh(&t)?;
            self.write(at, v, st)?;
        }
        Ok(())
    }

    fn fits_inline(&self, f: FuncId) -> bool {
        let func = &self.p.funcs[f];
        func.extern_c.is_none()
            && !self.has_contract[f]
            && !is_async(func)
            && !self.inlined.contains(&f)
            && self.inlined.len() < DEEPEST_INLINE
            && size_without_loops(&func.body).is_some_and(|n| n <= LARGEST_INLINE)
    }

    fn inline(&mut self, f: FuncId, args: Vec<Sym>, st: &mut State) -> R<Option<Sym>> {
        let name = self.p.funcs[f].name.clone();
        let loc = self.loc.clone();
        self.called_at.push((name, loc.clone()));
        let ends = self.body_of(f, args, st);
        self.called_at.pop();
        self.loc = loc;
        let end = self.all_joined(ends?)?;
        Ok(match end {
            Some((end, v)) => {
                *st = end;
                v
            }
            None => {
                st.pc = "false".into();
                None
            }
        })
    }

    fn call(&mut self, f: FuncId, args: &[Operand], st: &mut State) -> R<Option<Sym>> {
        let func = &self.p.funcs[f];
        let args = self.operands(args, st)?;
        if let Some(r) = self.quantified(f, &args, st)? {
            return Ok(Some(r));
        }
        if self.fits_inline(f) {
            return self.inline(f, args, st);
        }
        if self.script.bound.is_some() {
            return unsupported_as(
                "too_complex",
                "gọi hàm có vòng lặp trong điều kiện của `all`/`any`",
            );
        }
        self.called.insert(f);
        if args.iter().any(|a| matches!(a, Sym::Fun(..))) {
            let what = format!("hàm truyền cho {}", func.name);
            self.taken_on_trust.insert(what);
        }
        if func.ret == Ty::Never && func.extern_c.is_some() {
            st.pc = "false".into();
            return Ok(None);
        }
        let read_only: Vec<bool> = func
            .params
            .iter()
            .map(|x| func.read_only.contains(x))
            .collect();
        self.unknown_changes(&args, &read_only, st)?;
        self.result(&func.ret, st)
    }

    fn quantified(&mut self, f: FuncId, args: &[Sym], st: &mut State) -> R<Option<Sym>> {
        let name = &self.p.funcs[f].name;
        let all = name.starts_with("__list_all[");
        let any = name.starts_with("__list_any[") || name.starts_with("__list_contains[");
        let [Sym::Ref(at), test] = args else {
            return Ok(None);
        };
        if !(all || any) || self.script.bound.is_some() {
            return Ok(None);
        }
        let Sym::List(len, elements) = self.read(at, st)? else {
            return Ok(None);
        };
        let k = self.script.name("k");
        let roots = self.roots.len();
        self.script.bound = Some(Bound::default());
        let holds = self.holds_at(&elements, &k, test, st);
        let bound = self.script.bound.take().unwrap_or_default();
        self.roots.truncate(roots);
        let Ok(Some(holds)) = holds else {
            return Ok(None);
        };
        let inside = between(&index(0), &k, &len);
        let premise = bound.premise.iter().fold(inside, |a, b| and(&a, b));
        for (what, goal) in bound.goals {
            let some = self.leaf(Sort::Bits(64), false)?;
            self.script.point(&some);
            let goal = or(&not(&premise), &goal).replace(&k, &some);
            self.prove(st, what, goal);
        }
        let r = self.any_bool()?;
        let w = self.leaf(Sort::Bits(64), false)?;
        self.script.point(&w);
        let (every, some) = match all {
            true => (holds.clone(), not(&holds)),
            false => (not(&holds), holds),
        };
        let (when_every, when_some) = match all {
            true => (r.clone(), not(&r)),
            false => (not(&r), r.clone()),
        };
        let every = or(&not(&premise), &every);
        self.script.always_for_every(when_every, &k, every);
        let witness = and(&premise, &some).replace(&k, &w);
        self.script.always(format!("(=> {when_some} {witness})"));
        Ok(Some(Sym::Scalar(r, Sort::Bool)))
    }

    fn holds_at(&mut self, elements: &Sym, k: &str, test: &Sym, st: &State) -> R<Option<String>> {
        let one = elements.select(k);
        self.well_formed(&one, "true");
        let mut inside = State {
            pc: "true".into(),
            vals: st.vals.clone(),
        };
        let Sym::Fun(f, caps) = test else {
            let test = match test {
                Sym::Ref(at) => self.read(at, &inside)?,
                v => v.clone(),
            };
            return Ok(match (&one, &test) {
                (Sym::Scalar(a, Sort::Float(_)), Sym::Scalar(b, _)) => {
                    Some(format!("(fp.eq {a} {b})"))
                }
                (Sym::Scalar(a, _), Sym::Scalar(b, _)) | (Sym::Str(a), Sym::Str(b)) => {
                    Some(format!("(= {a} {b})"))
                }
                _ => None,
            });
        };
        if !self.fits_inline(*f) {
            return Ok(None);
        }
        let func = &self.p.funcs[*f];
        let arg = match &func.locals[func.params[0]].ty {
            Ty::Ref(t) => Sym::Ref(self.ghost(t, one, false, &mut inside)),
            _ => one,
        };
        let args = caps.iter().cloned().chain([arg]).collect();
        Ok(match self.inline(*f, args, &mut inside)? {
            Some(Sym::Scalar(t, Sort::Bool)) => Some(t),
            _ => None,
        })
    }

    fn list_at(&mut self, o: &Operand, st: &mut State) -> R<(Target, String, Sym, Ty)> {
        let (Sym::Ref(at), Some(Ty::Ref(t))) = (self.operand(o, st)?, self.operand_type(o)) else {
            return unsupported("list chưa mô tả được");
        };
        match (self.read(&at, st)?, *t) {
            (Sym::List(len, elements), Ty::List(t)) => Ok((at, len, *elements, *t)),
            _ => unsupported("list chưa mô tả được"),
        }
    }

    fn set_list(&mut self, at: &Target, len: String, elements: Sym, st: &mut State) -> R<()> {
        let len = self.script.define(INDEX, len);
        self.script.assume(st, &is_length(&len));
        self.write(at, Sym::List(len, Box::new(elements)), st)
    }

    fn shifted(&mut self, elements: &Sym, t: &Ty, from: &str, len: &str) -> R<Sym> {
        let part = self.any_elements(t)?;
        let k = self.script.name("k");
        let there = format!("(bvadd {from} {k})");
        let mut same = "true".to_string();
        let (ours, theirs) = (part.select(&k), elements.select(&there));
        ours.merge(&theirs, false, &mut |x, y, _| {
            same = and(&same, &format!("(= {x} {y})"));
            String::new()
        });
        let inside = between(&index(0), &k, len);
        let holds = or(&not(&inside), &same);
        self.script.always_for_every("true".into(), &k, holds);
        Ok(part)
    }

    fn builtin(
        &mut self,
        b: Builtin,
        args: &[Operand],
        ret: &Ty,
        st: &mut State,
    ) -> R<Option<Sym>> {
        use Builtin::*;
        let one = index(1);
        Ok(Some(match b {
            SetLoc => {
                if let Some(Operand::Const(Const::Str(loc))) = args.first() {
                    self.loc = Some(loc.clone());
                }
                return Ok(None);
            }
            Panic => {
                let what = match args.first() {
                    Some(Operand::Const(Const::Str(m))) if m.starts_with("vi phạm `") => {
                        format!("có thể {m}")
                    }
                    Some(Operand::Const(Const::Str(m))) => {
                        format!("có thể chạy tới `panic`: {m}")
                    }
                    _ => "có thể chạy tới `panic`".to_string(),
                };
                self.prove(st, what, "false".into());
                st.pc = "false".into();
                return Ok(None);
            }
            Unreachable => {
                self.script.assume(st, "false");
                st.pc = "false".into();
                return Ok(None);
            }
            PrintStr => {
                self.operands(args, st)?;
                return Ok(None);
            }
            ListLen => Sym::Scalar(self.list_at(&args[0], st)?.1, Sort::Bits(64)),
            ListPush => {
                let v = self.operand(&args[1], st)?;
                let (at, len, elements, _) = self.list_at(&args[0], st)?;
                let elements = self.stored(&elements, &len, &v);
                self.set_list(&at, format!("(bvadd {len} {one})"), elements, st)?;
                return Ok(None);
            }
            ListPop => {
                let (at, len, elements, _) = self.list_at(&args[0], st)?;
                let empty = format!("(= {len} {})", index(0));
                let last = self.script.define(INDEX, format!("(bvsub {len} {one})"));
                let v = self.element(&elements, &last, st);
                let v = self.expanded(v)?;
                self.set_list(&at, format!("(ite {empty} {len} {last})"), elements, st)?;
                let tag = format!("(ite {empty} {} {})", bits(1, 32), bits(0, 32));
                let tag = self.script.define(&Sort::Bits(32).text(), tag);
                Sym::Enum(tag, vec![vec![v], vec![]])
            }
            ListRemove => {
                let i = self.scalar(&args[1], st)?;
                let (at, len, elements, t) = self.list_at(&args[0], st)?;
                self.prove(st, OUT_OF_RANGE, between(&index(0), &i, &len));
                let v = self.element(&elements, &i, st);
                let v = self.expanded(v)?;
                let rest = self.any_elements(&t)?;
                self.set_list(&at, format!("(bvsub {len} {one})"), rest, st)?;
                v
            }
            ListInsert => {
                let i = self.scalar(&args[1], st)?;
                let v = self.operand(&args[2], st)?;
                let (at, len, _, t) = self.list_at(&args[0], st)?;
                let longer = format!("(bvadd {len} {one})");
                self.prove(st, OUT_OF_RANGE, between(&index(0), &i, &longer));
                let rest = self.any_elements(&t)?;
                let rest = self.stored(&rest, &i, &v);
                self.set_list(&at, longer, rest, st)?;
                return Ok(None);
            }
            ListExtend => {
                let more = self.list_at(&args[1], st)?.1;
                let (at, len, _, t) = self.list_at(&args[0], st)?;
                let rest = self.any_elements(&t)?;
                self.set_list(&at, format!("(bvadd {len} {more})"), rest, st)?;
                return Ok(None);
            }
            ListClear => {
                let (at, _, elements, _) = self.list_at(&args[0], st)?;
                self.set_list(&at, index(0), elements, st)?;
                return Ok(None);
            }
            ListSlice => {
                let (a, b) = (self.scalar(&args[1], st)?, self.scalar(&args[2], st)?);
                let (_, len, elements, t) = self.list_at(&args[0], st)?;
                let zero = index(0);
                let ok = format!("(and (bvsle {zero} {a}) (bvsle {a} {b}) (bvsle {b} {len}))");
                self.prove(st, OUT_OF_RANGE, ok);
                let n = self.script.define(INDEX, format!("(bvsub {b} {a})"));
                self.script.assume(st, &is_length(&n));
                let part = match a == zero {
                    true => elements,
                    false => self.shifted(&elements, &t, &a, &n)?,
                };
                Sym::List(n, Box::new(part))
            }
            StrLen => {
                let s = self.scalar(&args[0], st)?;
                let len = self.script.define(INDEX, format!("(strlen {s})"));
                Sym::Scalar(len, Sort::Bits(64))
            }
            StrChars => {
                let s = self.scalar(&args[0], st)?;
                let v = self.fresh(ret)?;
                if let Sym::List(n, _) = &v {
                    self.script.assume(st, &format!("(bvsle {n} (strlen {s}))"));
                }
                v
            }
            StrAt | StrSlice => {
                self.operands(args, st)?;
                let ok = self.any_bool()?;
                self.prove(st, "đọc `str` theo vị trí byte", ok);
                self.fresh(ret)?
            }
            DictAt | DictRef => {
                self.operands(args, st)?;
                let ok = self.any_bool()?;
                self.prove(st, "đọc `d[khóa]` khi chưa chắc có khóa", ok);
                match ret {
                    Ty::Ref(t) => {
                        let v = self.fresh(t)?;
                        Sym::Ref(self.ghost(t, v, true, st))
                    }
                    t => self.fresh(t)?,
                }
            }
            DictLen => {
                self.operands(args, st)?;
                let n = self.leaf(Sort::Bits(64), false)?;
                self.script.always(is_length(&n));
                Sym::Scalar(n, Sort::Bits(64))
            }
            IntAbs => {
                let x = self.scalar(&args[0], st)?;
                let Ty::Int(t) = ret else {
                    return unsupported("`abs` trên kiểu lạ");
                };
                let w = t.bits();
                if t.signed() {
                    let least = bits(-(1i128 << (w - 1)), w);
                    self.prove(st, "`abs` có thể tràn", format!("(not (= {x} {least}))"));
                    let abs = format!("(ite (bvslt {x} {}) (bvneg {x}) {x})", bits(0, w));
                    let abs = self.script.define(&Sort::Bits(w).text(), abs);
                    Sym::Scalar(abs, Sort::Bits(w))
                } else {
                    Sym::Scalar(x, Sort::Bits(w))
                }
            }
            FloatAbs | FloatSqrt => {
                let x = self.scalar(&args[0], st)?;
                let Some(sort) = scalar_sort(ret) else {
                    return unsupported("phép số thực trên kiểu lạ");
                };
                let term = match b {
                    FloatAbs => format!("(fp.abs {x})"),
                    _ => format!("(fp.sqrt RNE {x})"),
                };
                Sym::Scalar(self.script.define(&sort.text(), term), sort)
            }
            CharIsDigit => {
                let c = self.scalar(&args[0], st)?;
                let (zero, nine) = (bits('0' as i128, 32), bits('9' as i128, 32));
                let term = format!("(and (bvule {zero} {c}) (bvule {c} {nine}))");
                Sym::Scalar(self.script.define("Bool", term), Sort::Bool)
            }
            AsyncFn | Await | TaskGroup | GroupSpawn | Sleep | Cancelled => {
                return unsupported_as("async", "`async`")
            }
            PtrRead | PtrWrite | PtrOffset | PtrToStr | ListAsPtr => {
                return unsupported_as("c_pointer", "con trỏ C")
            }
            _ => {
                if !dg_opt::never_panics(b) {
                    let what = format!("thao tác {b:?} của thư viện chạy");
                    self.taken_on_trust.insert(what);
                }
                let args = self.operands(args, st)?;
                self.unknown_changes(&args, &[], st)?;
                return self.result(ret, st);
            }
        }))
    }
}

fn covers(wide: &Written, w: &Written) -> bool {
    wide.0 == w.0 && w.1.starts_with(&wide.1)
}
