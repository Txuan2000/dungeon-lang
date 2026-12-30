use crate::model::Value;
use crate::scan::each_statement;
use dg_ir::*;

const HARMLESS: &[&str] = &[
    "dg_math_",
    "dg_str_",
    "dg_bin_",
    "dg_rng_",
    "dg_time_now_ms",
    "dg_time_unix_ms",
    "dg_io_write",
    "dg_io_eprint",
    "dg_io_flush",
    "dg_os_exit",
    "dg_os_name",
    "dg_os_arch",
];

pub fn only_computes(p: &Program, f: FuncId) -> bool {
    let mut seen = vec![false; p.funcs.len()];
    let mut todo = vec![f];
    let mut harmless = true;
    while let Some(f) = todo.pop() {
        if std::mem::replace(&mut seen[f], true) {
            continue;
        }
        let func = &p.funcs[f];
        if let Some(name) = &func.extern_c {
            harmless &= !func.c_abi && HARMLESS.iter().any(|h| name.starts_with(h));
        }
        each_statement(&func.body, &mut |s| {
            let (Stmt::Assign(_, rv) | Stmt::Eval(rv)) = s else {
                return;
            };
            match rv {
                Rvalue::Call(f, _) | Rvalue::Closure(f, _) | Rvalue::CloNew(f, _) => todo.push(*f),
                Rvalue::CFnPtr(_) | Rvalue::CallCFn(..) => harmless = false,
                Rvalue::Builtin(b, ..) => {
                    use Builtin::*;
                    harmless &= !matches!(
                        b,
                        PtrRead
                            | PtrWrite
                            | PtrOffset
                            | PtrToStr
                            | ListAsPtr
                            | ThreadScope
                            | ScopeSpawn
                            | ChannelRecv
                            | ChannelNext
                            | AsyncFn
                            | Await
                            | TaskGroup
                            | JobStart
                    );
                }
                _ => {}
            }
        });
    }
    harmless
}

pub fn replay_program(p: &Program, cases: &[(FuncId, &[Value])]) -> Program {
    let mut p = p.clone();
    contract::flatten(&mut p);
    p.tests.clear();
    p.exports.clear();
    for (i, (f, args)) in cases.iter().enumerate() {
        let name = format!("replay{i}");
        let func = calling(&p, name.clone(), *f, args);
        p.tests.push((name, p.funcs.len()));
        p.funcs.push(func);
    }
    if let Some((_, first)) = p.tests.first() {
        p.entry = *first;
    }
    prune::prune(&mut p);
    p
}

struct Main {
    locals: Vec<Local>,
    body: Vec<Stmt>,
}

impl Main {
    fn local(&mut self, ty: Ty, rv: Rvalue) -> LocalId {
        self.locals.push(Local {
            name: "input".into(),
            ty,
        });
        let x = self.locals.len() - 1;
        self.body.push(Stmt::Assign(Place::Local(x), rv));
        x
    }

    fn moved(&mut self, x: LocalId) -> Operand {
        Operand::Copy(Place::Local(x))
    }

    fn all(&mut self, v: &[Value]) -> Vec<Operand> {
        v.iter().map(|x| self.operand(x)).collect()
    }

    fn operand(&mut self, v: &Value) -> Operand {
        let (ty, rv) = match v {
            Value::Int(v, t) => return Operand::Const(Const::Int(*v, *t)),
            Value::Float(v, t) => return Operand::Const(Const::Float(*v, *t)),
            Value::Bool(b) => return Operand::Const(Const::Bool(*b)),
            Value::Char(c) => return Operand::Const(Const::Char(*c)),
            Value::Str(s) => return Operand::Const(Const::Str(s.clone())),
            Value::List(t, v, len) => {
                let mut items = self.all(v);
                for _ in items.len() as u64..*len {
                    let blank = self.operand(&Value::Zero(t.clone()));
                    items.push(blank);
                }
                let ty = Ty::List(Box::new(t.clone()));
                (ty, Rvalue::List(t.clone(), items))
            }
            Value::Array(t, v) => {
                let items = self.all(v);
                let ty = Ty::Array(Box::new(t.clone()), items.len() as _);
                (ty, Rvalue::Array(t.clone(), items))
            }
            Value::Struct(id, v) => (Ty::Adt(*id), Rvalue::Struct(*id, self.all(v))),
            Value::Enum(id, k, v) => (Ty::Adt(*id), Rvalue::Variant(*id, *k as _, self.all(v))),
            Value::Zero(t) => (t.clone(), Rvalue::Zero(t.clone())),
        };
        let x = self.local(ty, rv);
        self.moved(x)
    }
}

fn calling(p: &Program, name: String, f: FuncId, args: &[Value]) -> Func {
    let callee = &p.funcs[f];
    let mut main = Main {
        locals: vec![],
        body: vec![],
    };
    let mut given = vec![];
    let mut held = vec![];
    for (x, v) in callee.params.iter().zip(args) {
        let o = main.operand(v);
        let ty = &callee.locals[*x].ty;
        given.push(match ty {
            Ty::Ref(t) => {
                let x = main.local((**t).clone(), Rvalue::Use(o));
                held.push(x);
                let r = main.local(ty.clone(), Rvalue::Ref(Place::Local(x)));
                main.moved(r)
            }
            _ => o,
        });
    }
    let call = Rvalue::Call(f, given);
    match callee.ret {
        Ty::Unit | Ty::Never => main.body.push(Stmt::Eval(call)),
        _ => held.push(main.local(callee.ret.clone(), call)),
    }
    let ends = held.into_iter().map(|x| Stmt::Drop(Place::Local(x)));
    main.body.extend(ends);
    main.body.push(Stmt::Return(None));
    Func {
        name,
        params: vec![],
        ret: Ty::Unit,
        locals: main.locals,
        body: main.body,
        extern_c: None,
        c_abi: false,
        c_varargs: false,
        captures: vec![],
        read_only: vec![],
    }
}
