//! Unit tests on hand-built IR, one or more per pass.
use dng_ir::*;

const I64: Ty = Ty::Int(IntTy::I64);

fn ci(v: i128) -> Operand {
    Operand::Const(Const::Int(v, IntTy::I64))
}
fn cint(v: i128, t: IntTy) -> Operand {
    Operand::Const(Const::Int(v, t))
}
fn cp(i: usize) -> Operand {
    Operand::Copy(Place::Local(i))
}
fn l(i: usize) -> Place {
    Place::Local(i)
}
fn set(i: usize, rv: Rvalue) -> Stmt {
    Stmt::Assign(l(i), rv)
}
fn print(o: Operand) -> Stmt {
    Stmt::Eval(Rvalue::Builtin(Builtin::PrintStr, vec![o], Ty::Unit))
}
fn panic_(msg: &str) -> Stmt {
    Stmt::Eval(Rvalue::Builtin(
        Builtin::Panic,
        vec![Operand::Const(Const::Str(msg.into()))],
        Ty::Never,
    ))
}

/// One function `main` with `n` locals of type `ty` (plus the given extra funcs).
fn prog(ty: Ty, n: usize, body: Vec<Stmt>, extra: Vec<Func>) -> Program {
    let mut funcs = vec![func("main", Ty::Unit, vec![], vec![ty; n], body)];
    funcs.extend(extra);
    Program {
        types: vec![TypeDef {
            name: "E".into(),
            kind: TypeDefKind::Enum {
                variants: vec![("A".into(), vec![]), ("B".into(), vec![I64])],
            },
            c_name: None,
            c_union: false,
        }],
        funcs,
        entry: 0,
        tests: vec![],
        c_headers: vec![],
        exports: vec![],
    }
}

fn func(name: &str, ret: Ty, params: Vec<usize>, locals: Vec<Ty>, body: Vec<Stmt>) -> Func {
    Func {
        name: name.into(),
        params,
        ret,
        locals: locals
            .into_iter()
            .map(|ty| Local {
                name: "t".into(),
                ty,
            })
            .collect(),
        body,
        extern_c: None,
        c_abi: false,
        c_varargs: false,
        captures: vec![],
    }
}

fn run(p: &mut Program) -> dng_opt::Stats {
    validate(p);
    let st = dng_opt::optimize_stats(p);
    validate(p);
    st
}

fn validate(p: &Program) {
    if let Err(e) = dng_ir::validate::validate(p) {
        panic!("invalid IR: {e:?}");
    }
}

fn body(p: &Program) -> String {
    format!("{:?}", p.funcs[0].body)
}

fn bin(op: BinOp, a: Operand, b: Operand) -> Rvalue {
    Rvalue::Bin(op, a, b)
}

/// `f() -> ty { x = rv; return x }` after optimization: its body as Debug text.
fn folded_rv(rv: Rvalue, ty: Ty) -> String {
    let f = func(
        "f",
        ty.clone(),
        vec![],
        vec![ty.clone()],
        vec![set(0, rv), Stmt::Return(Some(cp(0)))],
    );
    let mut p = prog(ty, 0, vec![], vec![f]);
    run(&mut p);
    format!("{:?}", p.funcs[1].body)
}

/// Some(const text) if folded, None if the operation was left in place.
fn folded(op: BinOp, a: Operand, b: Operand, ty: Ty) -> Option<String> {
    folded_rv_opt(bin(op, a, b), ty)
}

fn folded_rv_opt(rv: Rvalue, ty: Ty) -> Option<String> {
    let s = folded_rv(rv, ty);
    if s.contains("Bin(") || s.contains("Un(") || s.contains("Cast(") {
        None
    } else {
        Some(s)
    }
}

#[test]
fn folds_arithmetic_and_wrapping() {
    let t = IntTy::U8;
    let has = |r: Option<String>, e: &str| {
        let r = r.expect("not folded");
        assert!(r.contains(e), "{r} lacks {e}");
    };
    has(folded(BinOp::Add, ci(2), ci(3), I64), "Int(5, I64)");
    has(
        folded(BinOp::WrapAdd, cint(250, t), cint(10, t), Ty::Int(t)),
        "Int(4, U8)",
    );
    let min = cint(i64::MIN as i128, IntTy::I64);
    has(
        folded(BinOp::WrapMul, min, ci(-1), I64),
        &format!("Int({}, I64)", i64::MIN),
    );
    has(
        folded(BinOp::Shl, cint(0x81, t), cint(1, t), Ty::Int(t)),
        "Int(2, U8)",
    );
    has(folded(BinOp::Shr, ci(-8), ci(1), I64), "Int(-4, I64)");
    has(folded(BinOp::Lt, ci(1), ci(2), Ty::Bool), "Bool(true)");
    has(folded(BinOp::Mod, ci(-7), ci(3), I64), "Int(-1, I64)");
    has(
        folded_rv_opt(Rvalue::Un(UnOp::Neg, ci(5)), I64),
        "Int(-5, I64)",
    );
}

#[test]
fn does_not_fold_would_panic_ops() {
    let (u8t, u64t, i64m) = (IntTy::U8, IntTy::U64, i64::MIN as i128);
    let u64m = cint(u64::MAX as i128, u64t);
    let cases = [
        (BinOp::Add, cint(255, u8t), cint(1, u8t), Ty::Int(u8t)),
        (BinOp::Sub, cint(0, u8t), cint(1, u8t), Ty::Int(u8t)),
        (BinOp::Mul, ci(i64::MAX as i128), ci(2), I64),
        (BinOp::Mul, u64m.clone(), u64m, Ty::Int(u64t)),
        (BinOp::Div, ci(1), ci(0), I64),
        (BinOp::Mod, ci(1), ci(0), I64),
        (BinOp::Div, ci(i64m), ci(-1), I64),
        (BinOp::Mod, ci(i64m), ci(-1), I64),
        (BinOp::Shl, ci(1), ci(64), I64),
        (BinOp::Shr, ci(1), ci(-1), I64),
    ];
    for (op, a, b, ty) in cases {
        let r = folded(op, a.clone(), b.clone(), ty);
        assert!(r.is_none(), "{op:?} {a:?} {b:?} was folded to {r:?}");
    }
    let f64c = |v| Operand::Const(Const::Float(v, FloatTy::F64));
    let rvs = [
        (Rvalue::Un(UnOp::Neg, ci(i64m)), I64),
        (Rvalue::Cast(ci(300), Ty::Int(u8t)), Ty::Int(u8t)),
        (
            Rvalue::Cast(ci(-1), Ty::Int(IntTy::U32)),
            Ty::Int(IntTy::U32),
        ),
        (Rvalue::Cast(ci(0xD800), Ty::Char), Ty::Char),
        (
            bin(BinOp::Div, f64c(1.0), f64c(0.0)),
            Ty::Float(FloatTy::F64),
        ),
    ];
    for (rv, ty) in rvs {
        let r = folded_rv_opt(rv.clone(), ty);
        assert!(r.is_none(), "{rv:?} was folded to {r:?}");
    }
}

#[test]
fn folds_ok_casts() {
    let mut p = prog(
        Ty::Int(IntTy::U8),
        1,
        vec![
            set(0, Rvalue::Cast(ci(200), Ty::Int(IntTy::U8))),
            Stmt::Return(None),
        ],
        vec![],
    );
    let st = run(&mut p);
    assert_eq!(st.folded, 1);
}

#[test]
fn branch_folds_const_if() {
    let mut p = prog(
        Ty::Bool,
        1,
        vec![
            Stmt::If {
                cond: Operand::Const(Const::Bool(true)),
                then: vec![print(Operand::Const(Const::Str("t".into())))],
                els: vec![print(Operand::Const(Const::Str("e".into())))],
            },
            Stmt::If {
                cond: Operand::Const(Const::Bool(false)),
                then: vec![print(Operand::Const(Const::Str("t2".into())))],
                els: vec![print(Operand::Const(Const::Str("e2".into())))],
            },
        ],
        vec![],
    );
    run(&mut p);
    let s = body(&p);
    assert!(
        s.contains("\"t\"")
            && s.contains("\"e2\"")
            && !s.contains("\"e\"")
            && !s.contains("\"t2\"")
    );
    assert!(!s.contains("If"));
}

#[test]
fn folds_condition_through_propagation() {
    // c = 1 < 2; if c { print } else { panic }  ->  print
    let mut p = prog(
        Ty::Bool,
        1,
        vec![
            set(0, bin(BinOp::Lt, ci(1), ci(2))),
            Stmt::If {
                cond: cp(0),
                then: vec![print(Operand::Const(Const::Str("ok".into())))],
                els: vec![panic_("no")],
            },
        ],
        vec![],
    );
    let st = run(&mut p);
    let s = body(&p);
    assert!(
        s.contains("ok") && !s.contains("no") && !s.contains("If"),
        "{s}"
    );
    assert!(st.folded >= 1 && st.propagated >= 1);
    assert_eq!(p.funcs[0].body.len(), 1, "dead `c = true` removed: {s}");
}

#[test]
fn switch_on_known_variant() {
    let mk = |tag: u32| {
        prog(
            Ty::Adt(0),
            1,
            vec![
                set(
                    0,
                    Rvalue::Variant(0, tag, if tag == 1 { vec![ci(7)] } else { vec![] }),
                ),
                Stmt::Switch {
                    scrut: l(0),
                    cases: vec![
                        (0, vec![print(Operand::Const(Const::Str("A".into())))]),
                        (1, vec![print(Operand::Const(Const::Str("B".into())))]),
                    ],
                    default: vec![panic_("unreachable")],
                },
            ],
            vec![],
        )
    };
    let mut p = mk(1);
    run(&mut p);
    let s = body(&p);
    assert!(
        s.contains("\"B\"") && !s.contains("\"A\"") && !s.contains("Switch"),
        "{s}"
    );
    // Variant not covered by any case -> default.
    let mut p = mk(0);
    if let Stmt::Switch { cases, .. } = &mut p.funcs[0].body[1] {
        cases.remove(0);
    }
    run(&mut p);
    let s = body(&p);
    assert!(s.contains("unreachable") && !s.contains("Switch"), "{s}");
}

#[test]
fn switch_not_folded_when_not_adjacent() {
    let mut p = prog(
        Ty::Adt(0),
        1,
        vec![
            set(0, Rvalue::Variant(0, 0, vec![])),
            print(Operand::Const(Const::Str("between".into()))),
            Stmt::Switch {
                scrut: l(0),
                cases: vec![(0, vec![])],
                default: vec![],
            },
        ],
        vec![],
    );
    run(&mut p);
    assert!(body(&p).contains("Switch"));
}

#[test]
fn dead_code_after_terminators() {
    let pr = || print(Operand::Const(Const::Str("x".into())));
    let mut p = prog(
        Ty::Bool,
        0,
        vec![
            Stmt::Loop(vec![pr(), Stmt::Break, pr(), pr()]),
            Stmt::Loop(vec![Stmt::Continue, pr()]),
            panic_("boom"),
            pr(),
        ],
        vec![],
    );
    run(&mut p);
    assert_eq!(p.funcs[0].body.len(), 3);
    let Stmt::Loop(b) = &p.funcs[0].body[0] else {
        panic!()
    };
    assert_eq!(b.len(), 2);
    let Stmt::Loop(b) = &p.funcs[0].body[1] else {
        panic!()
    };
    assert_eq!(b.len(), 1);
}

#[test]
fn dead_code_after_never_call() {
    let die = func("die", Ty::Never, vec![], vec![], vec![panic_("d")]);
    let mut p = prog(
        Ty::Bool,
        0,
        vec![
            Stmt::Eval(Rvalue::Call(1, vec![])),
            print(Operand::Const(Const::Str("x".into()))),
        ],
        vec![die],
    );
    run(&mut p);
    assert_eq!(p.funcs[0].body.len(), 1);
}

#[test]
fn removes_unused_pure_assign_but_keeps_panicking_and_calls() {
    let mut p = prog(
        I64,
        4,
        vec![
            set(0, Rvalue::Use(ci(1))),                // dead, pure -> removed
            set(1, bin(BinOp::WrapAdd, cp(0), ci(1))), // dead after 0's removal chain
            set(2, bin(BinOp::Div, ci(1), ci(0))),     // can panic -> kept
            set(3, Rvalue::Call(1, vec![])),           // call -> kept
        ],
        vec![func(
            "f",
            I64,
            vec![],
            vec![],
            vec![Stmt::Return(Some(ci(1)))],
        )],
    );
    let st = run(&mut p);
    assert_eq!(p.funcs[0].body.len(), 2, "{}", body(&p));
    assert!(st.unused_stmts >= 2);
}

#[test]
fn keeps_assign_whose_local_is_read_or_borrowed() {
    // x = 1; r = &x; (x still live through r)
    let mut p = prog(I64, 1, vec![set(0, Rvalue::Use(ci(1)))], vec![]);
    p.funcs[0].locals.push(Local {
        name: "r".into(),
        ty: Ty::Ref(Box::new(I64)),
    });
    p.funcs[0].body.push(Stmt::Eval(Rvalue::Builtin(
        Builtin::PrintStr,
        vec![Operand::Const(Const::Str("a".into()))],
        Ty::Unit,
    )));
    p.funcs[0].body.insert(1, set(1, Rvalue::Ref(l(0))));
    p.funcs[0].body.push(Stmt::Eval(Rvalue::Use(cp(1))));
    run(&mut p);
    assert!(body(&p).contains("Ref"), "{}", body(&p));
}

#[test]
fn does_not_remove_non_copy_assign() {
    let mut p = prog(
        Ty::Str,
        1,
        vec![set(0, Rvalue::Use(Operand::Const(Const::Str("s".into()))))],
        vec![],
    );
    run(&mut p);
    assert_eq!(p.funcs[0].body.len(), 1);
}

#[test]
fn copy_prop_only_single_assignment() {
    // x assigned twice: no propagation.  y assigned once: propagated into the print arg.
    let mut p = prog(
        I64,
        3,
        vec![
            set(0, Rvalue::Use(ci(1))),
            set(0, Rvalue::Use(ci(2))),
            set(1, Rvalue::Use(ci(5))),
            set(2, bin(BinOp::Add, cp(0), cp(1))),
            Stmt::Return(None),
        ],
        vec![],
    );
    // 2 = x + y can panic so stays; y must be replaced by 5, x must remain a local read.
    let st = run(&mut p);
    let s = body(&p);
    assert_eq!(st.propagated, 1, "{s}");
    assert!(s.contains("Local(0)") && s.contains("Int(5, I64)"), "{s}");
}

#[test]
fn copy_prop_not_for_params_or_into_earlier_stmts() {
    // read of x textually before the assignment (second loop iteration) must stay a read.
    let mut p = prog(
        I64,
        2,
        vec![
            set(0, Rvalue::Use(ci(0))),
            Stmt::Loop(vec![
                set(1, bin(BinOp::Add, cp(0), ci(1))),
                set(0, Rvalue::Use(ci(9))),
                Stmt::Break,
            ]),
            Stmt::Return(None),
        ],
        vec![],
    );
    run(&mut p);
    // x has two writes, so nothing is propagated and `x + 1` still reads Local(0).
    assert!(body(&p).contains("Copy(Local(0))"), "{}", body(&p));
}

#[test]
fn leaves_extern_funcs_alone() {
    let mut p = prog(I64, 0, vec![Stmt::Return(None)], vec![]);
    let mut e = func("e", Ty::Unit, vec![], vec![], vec![]);
    e.extern_c = Some("sym".into());
    p.funcs.push(e);
    run(&mut p);
    assert!(p.funcs[1].body.is_empty() && p.funcs[1].extern_c.is_some());
}

fn cf(v: f64, t: FloatTy) -> Operand {
    Operand::Const(Const::Float(v, t))
}

#[test]
fn folds_f32_arithmetic_exactly() {
    let f32t = Ty::Float(FloatTy::F32);
    // 16777216 + 1 is not representable in f32: result must be 16777216 (an f64 add would give ..217).
    let s = folded(
        BinOp::Add,
        cf(16777216.0, FloatTy::F32),
        cf(1.0, FloatTy::F32),
        f32t.clone(),
    )
    .expect("f32 add folds");
    assert!(s.contains("Float(16777216.0, F32)"), "{s}");
    // 0.1f32 * 3.0f32 differs from the f64 product rounded later.
    let want = (0.1f32 * 3.0f32) as f64;
    let s = folded(
        BinOp::Mul,
        cf(0.1f32 as f64, FloatTy::F32),
        cf(3.0, FloatTy::F32),
        f32t.clone(),
    )
    .unwrap();
    assert!(
        s.contains(&format!("Float({want:?}, F32)")),
        "{s} vs {want:?}"
    );
    // Overflow to inf, 0/0 and -0.0 stay for the runtime.
    for (op, a, b) in [
        (BinOp::Mul, f32::MAX as f64, 2.0),
        (BinOp::Div, 0.0, 0.0),
        (BinOp::Mul, -1.0, 0.0),
    ] {
        let r = folded(op, cf(a, FloatTy::F32), cf(b, FloatTy::F32), f32t.clone());
        assert!(r.is_none(), "{op:?} {a} {b} folded to {r:?}");
    }
}

#[test]
fn folds_float_int_casts_that_cannot_fail() {
    let cast = |rv: Operand, ty: Ty| folded_rv_opt(Rvalue::Cast(rv, ty.clone()), ty);
    let f64t = Ty::Float(FloatTy::F64);
    let f32t = Ty::Float(FloatTy::F32);
    // i64 -> f32 rounds once from the integer (double rounding would give 2^60).
    let v = (1i128 << 60) + (1 << 36) + 1;
    let s = cast(ci(v), f32t.clone()).expect("folds");
    assert!(
        s.contains(&format!("Float({:?}, F32)", (v as f32) as f64)),
        "{s}"
    );
    assert!(cast(ci(3), f64t).unwrap().contains("Float(3.0, F64)"));
    // float -> int truncates toward zero when it fits.
    assert!(cast(cf(-2.9, FloatTy::F64), Ty::Int(IntTy::I32))
        .unwrap()
        .contains("Int(-2, I32)"));
    assert!(cast(cf(-0.5, FloatTy::F64), Ty::Int(IntTy::U8))
        .unwrap()
        .contains("Int(0, U8)"));
    // ...and not when the C runtime would panic, or for non-finite input.
    for (v, t) in [
        (-1.0, IntTy::U8),
        (256.0, IntTy::U8),
        (9.3e18, IntTy::I64),
        (f64::NAN, IntTy::I32),
        (f64::INFINITY, IntTy::I32),
    ] {
        assert!(
            cast(cf(v, FloatTy::F64), Ty::Int(t)).is_none(),
            "{v} as {t:?}"
        );
    }
}

#[test]
fn folds_str_concat_of_literals() {
    let s = |x: &str| Operand::Const(Const::Str(x.into()));
    let r = folded(BinOp::Add, s("ab"), s("cd"), Ty::Str).expect("folds");
    assert!(r.contains("Str(\"abcd\")"), "{r}");
}

fn switch_prog(mid: Vec<Stmt>, n: usize) -> Program {
    let mut body = vec![set(0, Rvalue::Variant(0, 1, vec![ci(7)]))];
    body.extend(mid);
    body.push(Stmt::Switch {
        scrut: l(0),
        cases: vec![
            (0, vec![print(Operand::Const(Const::Str("A".into())))]),
            (1, vec![print(Operand::Const(Const::Str("B".into())))]),
        ],
        default: vec![panic_("unreachable")],
    });
    let mut p = prog(Ty::Adt(0), n, body, vec![]);
    for lc in &mut p.funcs[0].locals[1..] {
        lc.ty = I64;
    }
    p
}

#[test]
fn switch_folds_across_unrelated_assignments() {
    let mut p = switch_prog(
        vec![set(1, Rvalue::Use(ci(1))), set(2, Rvalue::Use(ci(2)))],
        3,
    );
    run(&mut p);
    let s = body(&p);
    assert!(
        s.contains("\"B\"") && !s.contains("\"A\"") && !s.contains("Switch"),
        "{s}"
    );
}

#[test]
fn switch_not_folded_after_write_or_borrow() {
    // x reassigned, written through a reference, or a call in between (which could write through a borrow).
    let other = Rvalue::Zero(Ty::Adt(0)); // unknown tag
    let variants: Vec<Vec<Stmt>> = vec![
        vec![set(0, other.clone())],
        vec![Stmt::Assign(
            Place::Deref(Box::new(l(1))),
            Rvalue::Variant(0, 0, vec![]),
        )],
        vec![set(1, Rvalue::Call(1, vec![]))],
    ];
    for (i, mid) in variants.into_iter().enumerate() {
        let mut p = switch_prog(mid, 2);
        if i == 1 {
            p.funcs[0].locals[1].ty = Ty::Ref(Box::new(Ty::Adt(0)));
        }
        p.funcs.push(func(
            "g",
            I64,
            vec![],
            vec![],
            vec![Stmt::Return(Some(ci(0)))],
        ));
        run(&mut p);
        assert!(body(&p).contains("Switch"), "{}", body(&p));
    }
}
