use dg_ir::validate::validate;
use dg_ir::*;

const INT: Ty = Ty::Int(IntTy::I64);

fn l(i: usize) -> Place {
    Place::Local(i)
}
fn cp(i: usize) -> Operand {
    Operand::Copy(l(i))
}
fn locals(ts: &[Ty]) -> Vec<Local> {
    ts.iter()
        .enumerate()
        .map(|(i, t)| Local {
            name: format!("v{i}"),
            ty: t.clone(),
        })
        .collect()
}
fn func(
    name: &str,
    params: Vec<usize>,
    ret: Ty,
    ls: &[Ty],
    body: Vec<Stmt>,
    caps: Vec<usize>,
) -> Func {
    Func {
        name: name.into(),
        params,
        ret,
        locals: locals(ls),
        body,
        extern_c: None,
        c_abi: false,
        c_varargs: false,
        captures: caps,
        read_only: vec![],
    }
}
fn prog(funcs: Vec<Func>) -> Program {
    Program {
        types: vec![],
        funcs,
        entry: 0,
        tests: vec![],
        c_headers: vec![],
        exports: vec![],
    }
}

/// main: x = 5; f = CloNew(lambda, [x]); g = CloView(f); r = CallFn(f, [])
/// lambda(): returns the captured int.
fn clo_prog(view_call: bool, bad_cap: bool) -> Program {
    let lam = func(
        "lam",
        vec![],
        INT,
        &[Ty::Ref(Box::new(INT)), INT],
        vec![
            Stmt::Assign(
                l(1),
                Rvalue::Use(Operand::Copy(Place::Deref(Box::new(l(0))))),
            ),
            Stmt::Return(Some(cp(1))),
        ],
        vec![0],
    );
    let clo = Ty::Clo(vec![], Box::new(INT));
    let fnv = Ty::Fn(vec![], Box::new(INT));
    let cap = if bad_cap {
        Operand::Const(Const::Bool(true))
    } else {
        Operand::Const(Const::Int(5, IntTy::I64))
    };
    let mut body = vec![Stmt::Assign(l(0), Rvalue::CloNew(1, vec![cap]))];
    if view_call {
        body.push(Stmt::Assign(l(1), Rvalue::CloView(cp(0))));
        body.push(Stmt::Assign(l(2), Rvalue::CallFn(cp(1), vec![])));
    } else {
        body.push(Stmt::Assign(l(2), Rvalue::CallFn(cp(0), vec![])));
    }
    body.push(Stmt::Drop(l(0)));
    body.push(Stmt::Return(None));
    let main = func("main", vec![], Ty::Unit, &[clo, fnv, INT], body, vec![]);
    prog(vec![main, lam])
}

#[test]
fn clo_valid() {
    validate(&clo_prog(false, false)).unwrap();
    validate(&clo_prog(true, false)).unwrap();
}

#[test]
fn clo_capture_type_checked() {
    let e = validate(&clo_prog(false, true)).unwrap_err();
    assert!(format!("{e:?}").contains("captures"), "{e:?}");
}

#[test]
fn clo_is_not_copy() {
    assert!(!Ty::Clo(vec![], Box::new(Ty::Unit)).is_copy());
    assert!(Ty::Fn(vec![], Box::new(Ty::Unit)).is_copy());
}

fn fmt_prog(width: Operand, prec: Option<Operand>, ty: Ty, val: Operand) -> Program {
    let spec = FmtSpec {
        fill: ' ',
        align: Some(Align::Right),
        zero: false,
        width: 0,
        precision: None,
        kind: None,
    };
    let body = vec![
        Stmt::Assign(
            l(0),
            Rvalue::Format(vec![FmtPart::SpecDyn(val, ty, spec, Some(width), prec)]),
        ),
        Stmt::Drop(l(0)),
        Stmt::Return(None),
    ];
    prog(vec![func(
        "main",
        vec![],
        Ty::Unit,
        &[Ty::Str],
        body,
        vec![],
    )])
}

#[test]
fn spec_dyn_validation() {
    let c = |v| Operand::Const(Const::Int(v, IntTy::I64));
    let f = Operand::Const(Const::Float(1.5, FloatTy::F64));
    validate(&fmt_prog(c(5), None, INT, c(1))).unwrap();
    validate(&fmt_prog(
        c(5),
        Some(c(2)),
        Ty::Float(FloatTy::F64),
        f.clone(),
    ))
    .unwrap();
    // precision on an int is refused, width must be `int`
    assert!(validate(&fmt_prog(c(5), Some(c(2)), INT, c(1))).is_err());
    let w = Operand::Const(Const::Bool(true));
    assert!(validate(&fmt_prog(w, None, INT, c(1))).is_err());
}
