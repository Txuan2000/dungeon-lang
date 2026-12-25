use crate::lower::ProgB;
use crate::resolve::Globals;
use crate::types::Ty;
use dg_ir::{self as ir, BinOp, Builtin, Const, Operand, Place, Rvalue, Stmt};

pub fn comparable(
    g: &Globals,
    t: &Ty,
    ordered: bool,
    param: &dyn Fn(u32) -> bool,
    seen: &mut Vec<Ty>,
) -> bool {
    let mut each = |t: &Ty| comparable(g, t, ordered, param, seen);
    match t {
        Ty::Err | Ty::Never | Ty::Int(_) | Ty::Float(_) | Ty::Char | Ty::Str => true,
        Ty::Bool | Ty::Unit | Ty::Ptr(_) | Ty::CFn(..) => !ordered,
        Ty::Param(i) => param(*i),
        Ty::List(e) | Ty::Array(e, _) => each(e),
        Ty::Tuple(ts) => ts.iter().all(each),
        Ty::Dict(k, v) => !ordered && each(k) && each(v),
        Ty::Adt(a, args) => {
            let ad = &g.adts[*a];
            if ordered || ad.is_ref || ad.opaque || ad.c_union {
                return false;
            }
            if seen.contains(t) {
                return true;
            }
            seen.push(t.clone());
            g.members(*a, args)
                .iter()
                .flatten()
                .all(|m| comparable(g, m, false, param, seen))
        }
        _ => false,
    }
}

pub fn is_primitive(t: &Ty) -> bool {
    matches!(
        t,
        Ty::Int(_)
            | Ty::Float(_)
            | Ty::Char
            | Ty::Str
            | Ty::Bool
            | Ty::Ptr(_)
            | Ty::CFn(..)
    )
}

#[derive(Clone, Copy, PartialEq, Eq, Hash)]
pub enum Cmp {
    Eq,
    Lt,
    Le,
}

struct Body<'a, 'g> {
    pb: &'a mut ProgB<'g>,
    locals: Vec<ir::Local>,
}

const INT: ir::Ty = ir::Ty::Int(ir::IntTy::I64);

fn cp(p: Place) -> Operand {
    Operand::Copy(p)
}

fn give(b: bool) -> Stmt {
    Stmt::Return(Some(Operand::Const(Const::Bool(b))))
}

impl Body<'_, '_> {
    fn local(&mut self, name: &str, ty: ir::Ty) -> Place {
        self.locals.push(ir::Local {
            name: name.into(),
            ty,
        });
        Place::Local(self.locals.len() - 1)
    }

    fn set(&mut self, out: &mut Vec<Stmt>, name: &str, ty: ir::Ty, v: Rvalue) -> Place {
        let l = self.local(name, ty);
        out.push(Stmt::Assign(l.clone(), v));
        l
    }

    fn test(&mut self, out: &mut Vec<Stmt>, op: Cmp, t: &Ty, a: Place, b: Place) -> Place {
        let v = if *t == Ty::Unit {
            Rvalue::Use(Operand::Const(Const::Bool(true)))
        } else if is_primitive(t) {
            let op = match op {
                Cmp::Eq => BinOp::Eq,
                Cmp::Lt => BinOp::Lt,
                Cmp::Le => BinOp::Le,
            };
            Rvalue::Bin(op, cp(a), cp(b))
        } else {
            let f = self.pb.compare_fn(op, t);
            let rt = ir::Ty::Ref(Box::new(self.pb.ir_ty(t)));
            let ra = self.set(out, "ra", rt.clone(), Rvalue::Ref(a));
            let rb = self.set(out, "rb", rt, Rvalue::Ref(b));
            Rvalue::Call(f, vec![cp(ra), cp(rb)])
        };
        self.set(out, "same", ir::Ty::Bool, v)
    }

    fn member(&mut self, out: &mut Vec<Stmt>, op: Cmp, t: &Ty, a: Place, b: Place) {
        let same = self.test(out, Cmp::Eq, t, a.clone(), b.clone());
        let mut els = vec![];
        if op == Cmp::Eq {
            els.push(give(false));
        } else {
            let less = self.test(&mut els, Cmp::Lt, t, a, b);
            els.push(Stmt::Return(Some(cp(less))));
        }
        out.push(Stmt::If {
            cond: cp(same),
            then: vec![],
            els,
        });
    }

    fn unless(&mut self, out: &mut Vec<Stmt>, v: Rvalue, els: Vec<Stmt>) {
        let c = self.set(out, "c", ir::Ty::Bool, v);
        out.push(Stmt::If {
            cond: cp(c),
            then: vec![],
            els,
        });
    }

    fn count_up(
        &mut self,
        out: &mut Vec<Stmt>,
        n: &[Operand],
        body: impl FnOnce(&mut Self, &mut Vec<Stmt>, Place),
    ) {
        let zero = Rvalue::Use(Operand::Const(Const::Int(0, ir::IntTy::I64)));
        let i = self.set(out, "i", INT, zero);
        let mut inner = vec![];
        for n in n {
            let more = Rvalue::Bin(BinOp::Lt, cp(i.clone()), n.clone());
            self.unless(&mut inner, more, vec![Stmt::Break]);
        }
        body(self, &mut inner, i.clone());
        let one = Operand::Const(Const::Int(1, ir::IntTy::I64));
        inner.push(Stmt::Assign(i.clone(), Rvalue::Bin(BinOp::Add, cp(i), one)));
        out.push(Stmt::Loop(inner));
    }

    fn compare(&mut self, out: &mut Vec<Stmt>, op: Cmp, t: &Ty, ra: Place, rb: Place) {
        let a = Place::Deref(Box::new(ra.clone()));
        let b = Place::Deref(Box::new(rb.clone()));
        let item =
            |p: &Place, i: &Place| Place::Index(Box::new(p.clone()), Box::new(cp(i.clone())));
        match t {
            Ty::Tuple(ts) => {
                for (i, t) in ts.iter().enumerate() {
                    let f = |p: &Place| Place::Field(Box::new(p.clone()), i);
                    self.member(out, op, t, f(&a), f(&b));
                }
                out.push(give(op != Cmp::Lt));
            }
            Ty::List(e) => {
                let len = |r: &Place| Rvalue::Builtin(Builtin::ListLen, vec![cp(r.clone())], INT);
                let n = self.set(out, "n", INT, len(&ra));
                let m = self.set(out, "m", INT, len(&rb));
                if op == Cmp::Eq {
                    let same_len = Rvalue::Bin(BinOp::Eq, cp(n.clone()), cp(m.clone()));
                    self.unless(out, same_len, vec![give(false)]);
                }
                let bounds = [cp(n.clone()), cp(m.clone())];
                self.count_up(out, &bounds, |s, out, i| {
                    s.member(out, op, e, item(&a, &i), item(&b, &i))
                });
                let last = match op {
                    Cmp::Eq => return out.push(give(true)),
                    Cmp::Lt => BinOp::Lt,
                    Cmp::Le => BinOp::Le,
                };
                let r = self.set(out, "r", ir::Ty::Bool, Rvalue::Bin(last, cp(n), cp(m)));
                out.push(Stmt::Return(Some(cp(r))));
            }
            Ty::Array(e, n) => {
                let n = Operand::Const(Const::Int(*n as i128, ir::IntTy::I64));
                self.count_up(out, &[n], |s, out, i| {
                    s.member(out, op, e, item(&a, &i), item(&b, &i))
                });
                out.push(give(op != Cmp::Lt));
            }
            Ty::Dict(k, v) => {
                let len = |r: &Place| Rvalue::Builtin(Builtin::DictLen, vec![cp(r.clone())], INT);
                let n = self.set(out, "n", INT, len(&ra));
                let m = self.set(out, "m", INT, len(&rb));
                self.unless(
                    out,
                    Rvalue::Bin(BinOp::Eq, cp(n.clone()), cp(m)),
                    vec![give(false)],
                );
                let kit = self.pb.ir_ty(&Ty::List(k.clone()));
                let keys = Rvalue::Builtin(Builtin::DictKeys, vec![cp(ra.clone())], kit.clone());
                let keys = self.set(out, "keys", kit, keys);
                let yes = Rvalue::Use(Operand::Const(Const::Bool(true)));
                let all = self.set(out, "all", ir::Ty::Bool, yes);
                let stop = || {
                    let no = Rvalue::Use(Operand::Const(Const::Bool(false)));
                    vec![Stmt::Assign(all.clone(), no), Stmt::Break]
                };
                let slot = ir::Ty::Ref(Box::new(self.pb.slot_ty(v)));
                self.count_up(out, &[cp(n)], |s, out, i| {
                    let key = cp(item(&keys, &i));
                    let has = vec![cp(rb.clone()), key.clone()];
                    s.unless(
                        out,
                        Rvalue::Builtin(Builtin::DictContains, has, ir::Ty::Bool),
                        stop(),
                    );
                    let at = |r: &Place| {
                        Rvalue::Builtin(
                            Builtin::DictRef,
                            vec![cp(r.clone()), key.clone()],
                            slot.clone(),
                        )
                    };
                    let va = s.set(out, "va", slot.clone(), at(&ra));
                    let vb = s.set(out, "vb", slot.clone(), at(&rb));
                    let d = |p: Place| Place::Deref(Box::new(p));
                    let same = s.test(out, Cmp::Eq, v, d(va), d(vb));
                    out.push(Stmt::If {
                        cond: cp(same),
                        then: vec![],
                        els: stop(),
                    });
                });
                out.push(Stmt::Drop(keys));
                out.push(Stmt::Return(Some(cp(all))));
            }
            Ty::Adt(id, args) => {
                let members = self.pb.globals().members(*id, args);
                if !self.pb.globals().adts[*id].is_enum {
                    for (i, t) in members.iter().flatten().enumerate() {
                        let f = |p: &Place| Place::Field(Box::new(p.clone()), i);
                        self.member(out, op, t, f(&a), f(&b));
                    }
                    return out.push(give(true));
                }
                let tag = ir::Ty::Int(ir::IntTy::U32);
                let ta = self.set(out, "ta", tag.clone(), Rvalue::Tag(a.clone()));
                let tb = self.set(out, "tb", tag, Rvalue::Tag(b.clone()));
                self.unless(
                    out,
                    Rvalue::Bin(BinOp::Eq, cp(ta), cp(tb)),
                    vec![give(false)],
                );
                let mut cases = vec![];
                for (k, ts) in members.iter().enumerate().filter(|(_, ts)| !ts.is_empty()) {
                    let mut case = vec![];
                    for (i, t) in ts.iter().enumerate() {
                        let f = |p: &Place| Place::VariantField(Box::new(p.clone()), k, i);
                        self.member(&mut case, op, t, f(&a), f(&b));
                    }
                    cases.push((k as u32, case));
                }
                if !cases.is_empty() {
                    out.push(Stmt::Switch {
                        scrut: a,
                        cases,
                        default: vec![],
                    });
                }
                out.push(give(true));
            }
            _ => unreachable!("compared by an operator of the backend"),
        }
    }
}

impl ProgB<'_> {
    pub fn compare_fn(&mut self, op: Cmp, t: &Ty) -> ir::FuncId {
        if let Some(&f) = self.compares.get(&(op, t.clone())) {
            return f;
        }
        let k = self.lambdas.len();
        let id = self.funcs.len() + k;
        self.lambdas.push(None);
        self.compares.insert((op, t.clone()), id);
        let word = match op {
            Cmp::Eq => "==",
            Cmp::Lt => "<",
            Cmp::Le => "<=",
        };
        let name = format!("{}.{word}", self.globals().ty_name(t));
        let rt = ir::Ty::Ref(Box::new(self.ir_ty(t)));
        let mut b = Body {
            pb: self,
            locals: vec![],
        };
        let ra = b.local("a", rt.clone());
        let rb = b.local("b", rt);
        let mut body = vec![];
        b.compare(&mut body, op, t, ra, rb);
        let locals = b.locals;
        self.lambdas[k] = Some(ir::Func {
            name,
            params: vec![0, 1],
            ret: ir::Ty::Bool,
            locals,
            body,
            extern_c: None,
            c_abi: false,
            c_varargs: false,
            captures: vec![],
        });
        id
    }
}
