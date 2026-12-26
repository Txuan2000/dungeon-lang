use dg_ir::validate::validate;
use dg_ir::*;

const INT: Ty = Ty::Int(IntTy::I64);

fn r(t: Ty) -> Ty {
    Ty::Ref(Box::new(t))
}
fn list(t: Ty) -> Ty {
    Ty::List(Box::new(t))
}
fn l(i: usize) -> Place {
    Place::Local(i)
}
fn cp(i: usize) -> Operand {
    Operand::Copy(l(i))
}
fn ci(v: i128) -> Operand {
    Operand::Const(Const::Int(v, IntTy::I64))
}
fn cs(s: &str) -> Operand {
    Operand::Const(Const::Str(s.into()))
}
fn set(p: Place, rv: Rvalue) -> Stmt {
    Stmt::Assign(p, rv)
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
fn func(name: &str, params: Vec<usize>, ret: Ty, ls: &[Ty], body: Vec<Stmt>) -> Func {
    Func {
        name: name.into(),
        params,
        ret,
        locals: locals(ls),
        body,
        extern_c: None,
        c_abi: false,
        c_varargs: false,
        captures: vec![],
        read_only: vec![],
    }
}

/// types: 0 = Option[int], 1 = Shape enum [Circle(float), Empty], 2 = Player{name: str, hp: int}
fn types() -> Vec<TypeDef> {
    vec![
        TypeDef {
            c_name: None,
            c_union: false,
            name: "Option[int]".into(),
            kind: TypeDefKind::Enum {
                variants: vec![("Some".into(), vec![INT]), ("None".into(), vec![])],
            },
        },
        TypeDef {
            c_name: None,
            c_union: false,
            name: "Shape".into(),
            kind: TypeDefKind::Enum {
                variants: vec![
                    ("Circle".into(), vec![Ty::Float(FloatTy::F64)]),
                    ("Empty".into(), vec![]),
                ],
            },
        },
        TypeDef {
            c_name: None,
            c_union: false,
            name: "Player".into(),
            kind: TypeDefKind::Struct {
                fields: vec![("name".into(), Ty::Str), ("hp".into(), INT)],
                is_tuple: false,
            },
        },
    ]
}

/// Program whose entry `main` has the given locals and body.
fn main_prog(ls: &[Ty], body: Vec<Stmt>) -> Program {
    Program {
        c_headers: vec![],
        exports: vec![],
        tests: vec![],
        types: types(),
        funcs: vec![func("main", vec![], Ty::Unit, ls, body)],
        entry: 0,
    }
}

fn expect_err(p: &Program, needle: &str) {
    let errs = validate(p).expect_err("expected validation error");
    assert!(
        errs.iter().any(|e| e.contains(needle)),
        "no error containing {needle:?} in {errs:#?}"
    );
}

#[test]
fn valid_program_passes() {
    // fn add(a: int, b: &int) -> int
    let add = func(
        "add",
        vec![0, 1],
        INT,
        &[INT, r(INT), INT],
        vec![
            set(
                l(2),
                Rvalue::Bin(
                    BinOp::Add,
                    cp(0),
                    Operand::Copy(Place::Deref(Box::new(l(1)))),
                ),
            ),
            Stmt::Return(Some(cp(2))),
        ],
    );
    let ls = [
        INT,
        r(INT),
        list(INT),
        r(list(INT)),
        Ty::Adt(0),
        Ty::Str,
        Ty::Adt(2),
        Ty::Bool,
        Ty::Int(IntTy::U32),
        Ty::Adt(1),
    ];
    let body = vec![
        set(l(0), Rvalue::Use(ci(1))),
        set(l(1), Rvalue::Ref(l(0))),
        set(l(0), Rvalue::Call(1, vec![ci(2), cp(1)])),
        set(l(2), Rvalue::List(INT, vec![ci(1), ci(2)])),
        set(l(3), Rvalue::Ref(l(2))),
        Stmt::Eval(Rvalue::Builtin(
            Builtin::ListPush,
            vec![cp(3), ci(3)],
            Ty::Unit,
        )),
        set(
            l(4),
            Rvalue::Builtin(Builtin::ListPop, vec![cp(3)], Ty::Adt(0)),
        ),
        Stmt::Switch {
            scrut: l(4),
            cases: vec![(
                0,
                vec![set(
                    l(0),
                    Rvalue::Use(Operand::Copy(Place::VariantField(Box::new(l(4)), 0, 0))),
                )],
            )],
            default: vec![],
        },
        set(l(8), Rvalue::Tag(l(4))),
        set(
            l(7),
            Rvalue::Bin(BinOp::Eq, cp(8), Operand::Const(Const::Int(1, IntTy::U32))),
        ),
        set(
            l(5),
            Rvalue::Format(vec![FmtPart::Lit("x=".into()), FmtPart::Val(cp(0), INT)]),
        ),
        set(l(6), Rvalue::Struct(2, vec![cp(5), ci(10)])),
        set(l(5), Rvalue::Zero(Ty::Str)),
        set(Place::Field(Box::new(l(6)), 1), Rvalue::Use(ci(3))),
        set(
            l(4),
            Rvalue::Builtin(Builtin::StrParseInt, vec![cs("12")], Ty::Adt(0)),
        ),
        set(l(9), Rvalue::Variant(1, 1, vec![])),
        Stmt::Loop(vec![Stmt::If {
            cond: cp(7),
            then: vec![Stmt::Break],
            els: vec![Stmt::Continue],
        }]),
        set(
            l(0),
            Rvalue::Use(Operand::Copy(Place::Index(Box::new(l(2)), Box::new(ci(0))))),
        ),
        set(l(0), Rvalue::Cast(Operand::Const(Const::Char('a')), INT)),
        Stmt::Eval(Rvalue::Builtin(Builtin::PrintStr, vec![cs("hi")], Ty::Unit)),
        Stmt::Drop(l(2)),
        Stmt::Drop(l(6)),
        Stmt::Return(None),
    ];
    let p = Program {
        c_headers: vec![],
        exports: vec![],
        tests: vec![],
        types: types(),
        funcs: vec![func("main", vec![], Ty::Unit, &ls, body), add],
        entry: 0,
    };
    assert_eq!(validate(&p), Ok(()));
}

#[test]
fn local_out_of_range() {
    expect_err(
        &main_prog(&[INT], vec![set(l(3), Rvalue::Use(ci(1)))]),
        "main: body[0]: LocalId 3 out of range",
    );
}

#[test]
fn unit_local() {
    expect_err(
        &main_prog(&[Ty::Unit], vec![]),
        "main: sig: local 0 `v0`: `unit` not allowed here",
    );
}

#[test]
fn bad_type_and_func_ids() {
    expect_err(&main_prog(&[Ty::Adt(9)], vec![]), "TypeId 9 out of range");
    expect_err(
        &main_prog(&[INT], vec![set(l(0), Rvalue::Call(7, vec![]))]),
        "FuncId 7 out of range",
    );
}

#[test]
fn assign_type_mismatch() {
    expect_err(
        &main_prog(&[INT], vec![set(l(0), Rvalue::Use(cs("x")))]),
        "main: body[0]: assign type mismatch: place is `int`, value is `str`",
    );
}

#[test]
fn call_arg_must_be_ref() {
    let callee = func("f", vec![0], Ty::Unit, &[r(INT)], vec![]);
    let main = func(
        "main",
        vec![],
        Ty::Unit,
        &[INT],
        vec![Stmt::Eval(Rvalue::Call(1, vec![cp(0)]))],
    );
    let p = Program {
        c_headers: vec![],
        exports: vec![],
        tests: vec![],
        types: types(),
        funcs: vec![main, callee],
        entry: 0,
    };
    expect_err(&p, "call `f`: arg 0 must be `&int`, got `int`");
    let main = func(
        "main",
        vec![],
        Ty::Unit,
        &[],
        vec![Stmt::Eval(Rvalue::Call(1, vec![]))],
    );
    let p = Program {
        c_headers: vec![],
        exports: vec![],
        tests: vec![],
        types: types(),
        funcs: vec![main, func("f", vec![0], Ty::Unit, &[r(INT)], vec![])],
        entry: 0,
    };
    expect_err(&p, "call `f`: expected 1 args, got 0");
}

#[test]
fn place_projections() {
    expect_err(
        &main_prog(
            &[INT, INT],
            vec![set(
                l(1),
                Rvalue::Use(Operand::Copy(Place::Deref(Box::new(l(0))))),
            )],
        ),
        "Deref of non-Ref place of type `int`",
    );
    expect_err(
        &main_prog(
            &[Ty::Adt(2), INT],
            vec![set(
                l(1),
                Rvalue::Use(Operand::Copy(Place::Field(Box::new(l(0)), 5))),
            )],
        ),
        "Field 5 out of range for `Player`",
    );
    expect_err(
        &main_prog(
            &[Ty::Adt(2), INT],
            vec![set(
                l(1),
                Rvalue::Use(Operand::Copy(Place::VariantField(Box::new(l(0)), 0, 0))),
            )],
        ),
        "VariantField on non-enum `Player`",
    );
    expect_err(
        &main_prog(
            &[list(INT), INT],
            vec![set(
                l(1),
                Rvalue::Use(Operand::Copy(Place::Index(
                    Box::new(l(0)),
                    Box::new(Operand::Const(Const::Int(0, IntTy::U8))),
                ))),
            )],
        ),
        "Index must be `int`, got `u8`",
    );
    // Field through a Ref needs an explicit Deref.
    expect_err(
        &main_prog(
            &[r(Ty::Adt(2)), INT],
            vec![set(
                l(1),
                Rvalue::Use(Operand::Copy(Place::Field(Box::new(l(0)), 1))),
            )],
        ),
        "Field on non-struct `&Player`",
    );
}

#[test]
fn bin_un_rules() {
    expect_err(
        &main_prog(
            &[Ty::Str],
            vec![set(l(0), Rvalue::Bin(BinOp::Sub, cs("a"), cs("b")))],
        ),
        "Sub not defined for `str`",
    );
    expect_err(
        &main_prog(
            &[Ty::Bool],
            vec![set(
                l(0),
                Rvalue::Bin(
                    BinOp::BitAnd,
                    Operand::Const(Const::Bool(true)),
                    Operand::Const(Const::Bool(false)),
                ),
            )],
        ),
        "BitAnd not defined for `bool`",
    );
    expect_err(
        &main_prog(
            &[INT],
            vec![set(l(0), Rvalue::Bin(BinOp::Lt, ci(1), ci(2)))],
        ),
        "value is `bool`",
    );
    expect_err(
        &main_prog(
            &[INT],
            vec![set(
                l(0),
                Rvalue::Bin(BinOp::Add, ci(1), Operand::Const(Const::Int(1, IntTy::I32))),
            )],
        ),
        "Add operands differ: `int` vs `i32`",
    );
    expect_err(
        &main_prog(&[Ty::Bool], vec![set(l(0), Rvalue::Un(UnOp::Not, ci(1)))]),
        "Not not defined for `int`",
    );
}

#[test]
fn cast_rules() {
    expect_err(
        &main_prog(&[INT], vec![set(l(0), Rvalue::Cast(cs("1"), INT))]),
        "Cast from `str` to `int` not allowed",
    );
    expect_err(
        &main_prog(&[Ty::Bool], vec![set(l(0), Rvalue::Cast(ci(1), Ty::Bool))]),
        "Cast from `int` to `bool` not allowed",
    );
}

#[test]
fn builtin_signatures() {
    // ListPush on a list by value.
    expect_err(
        &main_prog(
            &[list(INT)],
            vec![Stmt::Eval(Rvalue::Builtin(
                Builtin::ListPush,
                vec![cp(0), ci(1)],
                Ty::Unit,
            ))],
        ),
        "ListPush: arg 0 must be `&list[T]`, got `list[int]`",
    );
    // ListPush wrong element type.
    expect_err(
        &main_prog(
            &[r(list(INT))],
            vec![Stmt::Eval(Rvalue::Builtin(
                Builtin::ListPush,
                vec![cp(0), cs("x")],
                Ty::Unit,
            ))],
        ),
        "ListPush: arg 1 must be `int`, got `str`",
    );
    // StrParseInt result must be Option[int].
    expect_err(
        &main_prog(
            &[Ty::Adt(1)],
            vec![set(
                l(0),
                Rvalue::Builtin(Builtin::StrParseInt, vec![cs("1")], Ty::Adt(1)),
            )],
        ),
        "StrParseInt: result must be Option[int]",
    );
    // Wrong arity / declared ret.
    expect_err(
        &main_prog(
            &[INT],
            vec![set(l(0), Rvalue::Builtin(Builtin::StrLen, vec![], INT))],
        ),
        "StrLen: expected 1 args, got 0",
    );
    expect_err(
        &main_prog(
            &[Ty::Str],
            vec![set(
                l(0),
                Rvalue::Builtin(Builtin::StrSplit, vec![cs("a"), cs(",")], Ty::Str),
            )],
        ),
        "StrSplit: result type must be `list[str]`",
    );
}

#[test]
fn constructors() {
    expect_err(
        &main_prog(
            &[Ty::Adt(2)],
            vec![set(l(0), Rvalue::Struct(2, vec![cs("a")]))],
        ),
        "struct `Player`: expected 2 args, got 1",
    );
    expect_err(
        &main_prog(
            &[Ty::Adt(1)],
            vec![set(l(0), Rvalue::Variant(1, 5, vec![]))],
        ),
        "variant 5 out of range for `Shape`",
    );
    expect_err(
        &main_prog(
            &[Ty::Adt(1)],
            vec![set(l(0), Rvalue::Variant(1, 0, vec![ci(1)]))],
        ),
        "variant `Shape.Circle`: arg 0 must be `float`, got `int`",
    );
    expect_err(
        &main_prog(
            &[list(INT)],
            vec![set(l(0), Rvalue::List(INT, vec![ci(1), cs("x")]))],
        ),
        "List element 1 must be `int`, got `str`",
    );
}

#[test]
fn tag_and_switch() {
    expect_err(
        &main_prog(
            &[Ty::Adt(2), Ty::Int(IntTy::U32)],
            vec![set(l(1), Rvalue::Tag(l(0)))],
        ),
        "Tag of non-enum `Player`",
    );
    expect_err(
        &main_prog(&[Ty::Adt(1), INT], vec![set(l(1), Rvalue::Tag(l(0)))]),
        "place is `int`, value is `u32`",
    );
    let sw = |cases: Vec<(u32, Vec<Stmt>)>| {
        main_prog(
            &[Ty::Adt(1)],
            vec![Stmt::Switch {
                scrut: l(0),
                cases,
                default: vec![],
            }],
        )
    };
    expect_err(
        &sw(vec![(2, vec![])]),
        "main: body[0]: Switch case tag 2 out of range (2 variants)",
    );
    expect_err(
        &sw(vec![(0, vec![]), (0, vec![])]),
        "Switch case tag 0 duplicated",
    );
    expect_err(
        &main_prog(
            &[INT],
            vec![Stmt::Switch {
                scrut: l(0),
                cases: vec![],
                default: vec![],
            }],
        ),
        "Switch scrutinee must be an enum, got `int`",
    );
}

#[test]
fn control_flow() {
    expect_err(
        &main_prog(
            &[INT],
            vec![Stmt::If {
                cond: cp(0),
                then: vec![],
                els: vec![],
            }],
        ),
        "If condition must be bool, got `int`",
    );
    expect_err(
        &main_prog(
            &[Ty::Bool],
            vec![Stmt::If {
                cond: cp(0),
                then: vec![Stmt::Break],
                els: vec![],
            }],
        ),
        "main: body[0].then[0]: Break outside of a Loop",
    );
    expect_err(
        &main_prog(&[], vec![Stmt::Return(Some(ci(1)))]),
        "Return with value in function returning `unit`",
    );
    let f = func("f", vec![], INT, &[], vec![Stmt::Return(Some(cs("x")))]);
    let p = Program {
        c_headers: vec![],
        exports: vec![],
        tests: vec![],
        types: types(),
        funcs: vec![func("main", vec![], Ty::Unit, &[], vec![]), f],
        entry: 0,
    };
    expect_err(
        &p,
        "f: body[0]: Return type mismatch: function returns `int`, value is `str`",
    );
}

#[test]
fn discarded_owned_result() {
    let f = func(
        "make",
        vec![],
        Ty::Str,
        &[],
        vec![Stmt::Return(Some(cs("x")))],
    );
    let main = func(
        "main",
        vec![],
        Ty::Unit,
        &[],
        vec![Stmt::Loop(vec![
            Stmt::Eval(Rvalue::Call(1, vec![])),
            Stmt::Break,
        ])],
    );
    let p = Program {
        c_headers: vec![],
        exports: vec![],
        tests: vec![],
        types: types(),
        funcs: vec![main, f],
        entry: 0,
    };
    expect_err(
        &p,
        "main: body[0].loop[0]: owned result discarded (leak): value of type `str`",
    );
}

#[test]
fn extern_and_entry() {
    let mut x = func("raw", vec![], INT, &[], vec![Stmt::Return(Some(ci(0)))]);
    x.extern_c = Some("dg_x".into());
    let p = Program {
        c_headers: vec![],
        exports: vec![],
        tests: vec![],
        types: types(),
        funcs: vec![func("main", vec![], Ty::Unit, &[], vec![]), x],
        entry: 0,
    };
    expect_err(&p, "raw: sig: extern_c function must have an empty body");
    let p = Program {
        c_headers: vec![],
        exports: vec![],
        tests: vec![],
        types: types(),
        funcs: vec![func(
            "main",
            vec![0],
            INT,
            &[INT],
            vec![Stmt::Return(Some(cp(0)))],
        )],
        entry: 0,
    };
    expect_err(
        &p,
        "main: sig: entry function must take no params and return unit",
    );
}

#[test]
fn type_defs() {
    let mut p = main_prog(&[], vec![]);
    p.types.push(TypeDef {
        c_name: None,
        c_union: false,
        name: "Option[str]".into(),
        kind: TypeDefKind::Enum {
            variants: vec![("None".into(), vec![]), ("Some".into(), vec![Ty::Str])],
        },
    });
    p.types.push(TypeDef {
        c_name: None,
        c_union: false,
        name: "Loop".into(),
        kind: TypeDefKind::Struct {
            fields: vec![("me".into(), Ty::Adt(4))],
            is_tuple: false,
        },
    });
    expect_err(&p, "type `Option[str]`: layout must be");
    expect_err(&p, "type `Loop`: contains itself by value");
}

fn dict(k: Ty, v: Ty) -> Ty {
    Ty::Dict(Box::new(k), Box::new(v))
}
fn spec(precision: Option<u32>, kind: Option<char>, zero: bool) -> FmtSpec {
    FmtSpec {
        fill: ' ',
        align: None,
        zero,
        width: 4,
        precision,
        kind,
    }
}

#[test]
fn dict_valid() {
    let dt = dict(Ty::Str, INT);
    let ls = [
        dt.clone(),
        r(dt.clone()),
        Ty::Adt(0),
        INT,
        Ty::Bool,
        list(Ty::Str),
        list(INT),
        Ty::Str,
    ];
    let body = vec![
        set(l(0), Rvalue::Dict(Ty::Str, INT, vec![(cs("a"), ci(1))])),
        set(l(1), Rvalue::Ref(l(0))),
        Stmt::Eval(Rvalue::Builtin(
            Builtin::DictInsert,
            vec![cp(1), cs("b"), ci(2)],
            Ty::Unit,
        )),
        set(
            l(2),
            Rvalue::Builtin(Builtin::DictGet, vec![cp(1), cs("a")], Ty::Adt(0)),
        ),
        Stmt::Drop(l(2)),
        set(
            l(2),
            Rvalue::Builtin(Builtin::DictRemove, vec![cp(1), cs("a")], Ty::Adt(0)),
        ),
        set(
            l(3),
            Rvalue::Builtin(Builtin::DictAt, vec![cp(1), cs("b")], INT),
        ),
        set(l(3), Rvalue::Builtin(Builtin::DictLen, vec![cp(1)], INT)),
        set(
            l(4),
            Rvalue::Builtin(Builtin::DictContains, vec![cp(1), cs("b")], Ty::Bool),
        ),
        set(
            l(5),
            Rvalue::Builtin(Builtin::DictKeys, vec![cp(1)], list(Ty::Str)),
        ),
        set(
            l(6),
            Rvalue::Builtin(Builtin::DictValues, vec![cp(1)], list(INT)),
        ),
        Stmt::Eval(Rvalue::Builtin(Builtin::DictClear, vec![cp(1)], Ty::Unit)),
        set(
            l(7),
            Rvalue::Format(vec![
                FmtPart::Spec(cp(3), INT, spec(None, Some('x'), true)),
                FmtPart::Spec(
                    Operand::Const(Const::Float(1.0, FloatTy::F64)),
                    Ty::Float(FloatTy::F64),
                    spec(Some(2), None, true),
                ),
                FmtPart::Spec(cp(0), dt.clone(), spec(None, None, false)),
            ]),
        ),
    ];
    assert_eq!(validate(&main_prog(&ls, body)), Ok(()));
}

#[test]
fn dict_errors() {
    let fd = dict(Ty::Float(FloatTy::F64), INT);
    expect_err(
        &main_prog(&[fd], vec![]),
        "dict key type must be int/bool/char/str, got `float`",
    );
    let dt = dict(Ty::Str, INT);
    expect_err(
        &main_prog(
            std::slice::from_ref(&dt),
            vec![set(
                l(0),
                Rvalue::Dict(Ty::Str, INT, vec![(cs("a"), cs("b"))]),
            )],
        ),
        "Dict pair 0 must be `str: int`, got `str: str`",
    );
    expect_err(
        &main_prog(
            std::slice::from_ref(&dt),
            vec![Stmt::Eval(Rvalue::Builtin(
                Builtin::DictInsert,
                vec![cp(0), cs("a"), ci(1)],
                Ty::Unit,
            ))],
        ),
        "DictInsert: arg 0 must be `&dict[K, V]`, got `dict[str, int]`",
    );
    let rd = [dt.clone(), r(dt.clone()), Ty::Adt(1), INT];
    expect_err(
        &main_prog(
            &rd,
            vec![Stmt::Eval(Rvalue::Builtin(
                Builtin::DictInsert,
                vec![cp(1), cs("a"), cs("x")],
                Ty::Unit,
            ))],
        ),
        "DictInsert: arg 2 must be `int`, got `str`",
    );
    expect_err(
        &main_prog(
            &rd,
            vec![set(
                l(2),
                Rvalue::Builtin(Builtin::DictGet, vec![cp(1), cs("a")], Ty::Adt(1)),
            )],
        ),
        "DictGet: result must be Option[int]",
    );
    expect_err(
        &main_prog(
            &rd,
            vec![set(
                l(3),
                Rvalue::Builtin(Builtin::DictAt, vec![cp(1), ci(1)], INT),
            )],
        ),
        "DictAt: arg 1 must be `str`, got `int`",
    );
    expect_err(
        &main_prog(
            &rd,
            vec![set(
                l(3),
                Rvalue::Builtin(Builtin::DictKeys, vec![cp(1)], INT),
            )],
        ),
        "DictKeys: result type must be `list[str]`, got `int`",
    );
}

#[test]
fn fmt_spec_errors() {
    let f = |part: FmtPart| main_prog(&[Ty::Str], vec![set(l(0), Rvalue::Format(vec![part]))]);
    expect_err(
        &f(FmtPart::Spec(ci(1), INT, spec(Some(2), None, false))),
        "format spec precision not allowed for `int`",
    );
    expect_err(
        &f(FmtPart::Spec(
            cs("a"),
            Ty::Str,
            spec(None, Some('x'), false),
        )),
        "format spec kind not allowed for `str`",
    );
    expect_err(
        &f(FmtPart::Spec(cs("a"), Ty::Str, spec(None, None, true))),
        "format spec zero flag not allowed for `str`",
    );
    expect_err(
        &f(FmtPart::Spec(ci(1), INT, spec(None, Some('o'), false))),
        "format spec kind `o` must be x, X or b",
    );
    expect_err(
        &f(FmtPart::Spec(cs("a"), INT, spec(None, None, false))),
        "Format value is `str` but part says `int`",
    );
}

// ---------------------------------------------------------------- C FFI (phase 3)

const I32: Ty = Ty::Int(IntTy::I32);
const U8: Ty = Ty::Int(IntTy::U8);

fn ptr(t: Ty) -> Ty {
    Ty::Ptr(Box::new(t))
}
fn bi(b: Builtin, args: Vec<Operand>, ret: Ty) -> Rvalue {
    Rvalue::Builtin(b, args, ret)
}
fn c_fn(name: &str, params: &[Ty], ret: Ty) -> Func {
    let mut f = func(name, (0..params.len()).collect(), ret, params, vec![]);
    f.extern_c = Some(name.into());
    f.c_abi = true;
    f
}

/// types(): 3 = Color (C struct {r: u8, p: ptr[i32]}), 4 = sqlite3 (opaque C struct)
fn ffi_prog(ls: &[Ty], body: Vec<Stmt>, extra: Vec<Func>) -> Program {
    let mut p = main_prog(ls, body);
    p.types.push(TypeDef {
        c_name: Some("Color".into()),
        c_union: false,
        name: "Color".into(),
        kind: TypeDefKind::Struct {
            fields: vec![("r".into(), U8), ("p".into(), ptr(I32))],
            is_tuple: false,
        },
    });
    p.types.push(TypeDef {
        c_name: Some("struct sqlite3".into()),
        c_union: false,
        name: "sqlite3".into(),
        kind: TypeDefKind::Struct {
            fields: vec![],
            is_tuple: false,
        },
    });
    p.funcs.extend(extra);
    p.c_headers = vec!["raylib.h".into()];
    p
}

#[test]
fn ffi_valid() {
    let color = Ty::Adt(3);
    let p = ffi_prog(
        &[
            color.clone(),           // 0
            r(color.clone()),        // 1
            ptr(I32),                // 2
            list(I32),               // 3
            r(list(I32)),            // 4
            I32,                     // 5
            Ty::Bool,                // 6
            ptr(Ty::Adt(4)),         // 7
            Ty::Str,                 // 8
            ptr(U8),                 // 9
            ptr(ptr(color.clone())), // 10
        ],
        vec![
            set(
                l(0),
                Rvalue::Struct(3, vec![Operand::Const(Const::Int(1, IntTy::U8)), cp(2)]),
            ),
            set(l(1), Rvalue::Ref(l(0))),
            Stmt::Eval(Rvalue::Call(1, vec![cp(1), cs("x"), cp(0)])),
            set(l(7), Rvalue::Call(2, vec![cp(2)])),
            set(l(3), Rvalue::List(I32, vec![])),
            set(l(4), Rvalue::Ref(l(3))),
            set(l(2), bi(Builtin::ListAsPtr, vec![cp(4)], ptr(I32))),
            set(l(2), bi(Builtin::PtrOffset, vec![cp(2), ci(1)], ptr(I32))),
            set(l(5), bi(Builtin::PtrRead, vec![cp(2)], I32)),
            Stmt::Eval(bi(Builtin::PtrWrite, vec![cp(2), cp(5)], Ty::Unit)),
            set(l(6), bi(Builtin::PtrIsNull, vec![cp(7)], Ty::Bool)),
            set(l(8), bi(Builtin::PtrToStr, vec![cp(9)], Ty::Str)),
            Stmt::Eval(bi(Builtin::PtrRead, vec![cp(10)], ptr(color.clone()))), // POD discard ok
            Stmt::Drop(l(8)),
            Stmt::Drop(l(3)),
        ],
        vec![
            c_fn("DrawThing", &[r(color.clone()), Ty::Str, color], Ty::Unit),
            c_fn("open_db", &[ptr(I32)], ptr(Ty::Adt(4))),
        ],
    );
    validate(&p).unwrap_or_else(|e| panic!("{e:#?}"));
}

#[test]
fn ffi_type_errors() {
    let p = ffi_prog(&[ptr(Ty::Str)], vec![], vec![]);
    expect_err(
        &p,
        "ptr pointee must be a number/bool/ptr/C struct, got `str`",
    );
    let p = ffi_prog(&[ptr(Ty::Adt(2))], vec![], vec![]);
    expect_err(&p, "got `Player`");
    let mut p = ffi_prog(&[], vec![], vec![]);
    p.types.push(TypeDef {
        c_name: Some("Bad".into()),
        c_union: false,
        name: "Bad".into(),
        kind: TypeDefKind::Struct {
            fields: vec![("s".into(), Ty::Str), ("c".into(), Ty::Adt(3))],
            is_tuple: false,
        },
    });
    p.types.push(TypeDef {
        c_name: Some("E".into()),
        c_union: false,
        name: "E".into(),
        kind: TypeDefKind::Enum { variants: vec![] },
    });
    p.c_headers = vec!["a.h".into(), "a.h".into(), "b\".h".into()];
    expect_err(&p, "type `Bad`: C struct field `s` must be");
    expect_err(&p, "type `E`: c_name only allowed on a (non-tuple) struct");
    expect_err(&p, "duplicate c_header \"a.h\"");
    expect_err(&p, "c_header \"b\\\".h\"");
    let errs = validate(&p).unwrap_err();
    assert!(!errs.iter().any(|e| e.contains("field `c`")), "{errs:#?}");
}

#[test]
fn ffi_c_abi_sig() {
    let mut no_extern = c_fn("f", &[], Ty::Unit);
    no_extern.extern_c = None;
    let p = ffi_prog(
        &[],
        vec![],
        vec![
            no_extern,
            c_fn("g", &[Ty::Char, list(I32), r(I32)], Ty::Str),
            c_fn("h", &[Ty::Adt(2)], Ty::Never),
        ],
    );
    expect_err(&p, "f: sig: c_abi function must be extern_c");
    expect_err(&p, "g: sig: c_abi return type `str` not allowed");
    expect_err(&p, "g: sig: c_abi param 0 type `char` not allowed");
    expect_err(&p, "g: sig: c_abi param 1 type `list[i32]` not allowed");
    expect_err(&p, "g: sig: c_abi param 2 type `&i32` not allowed");
    expect_err(&p, "h: sig: c_abi param 0 type `Player` not allowed");
    expect_err(&p, "h: sig: c_abi return type `never` not allowed");
}

#[test]
fn ffi_builtin_and_pod_errors() {
    let color = Ty::Adt(3);
    let p = ffi_prog(
        &[
            ptr(I32),
            INT,
            Ty::Str,
            list(Ty::Str),
            r(list(Ty::Str)),
            color.clone(),
            ptr(INT),
        ],
        vec![
            set(l(1), bi(Builtin::PtrRead, vec![cp(0)], INT)),
            Stmt::Eval(bi(Builtin::PtrWrite, vec![cp(0), cp(1)], Ty::Unit)),
            set(l(0), bi(Builtin::PtrOffset, vec![cp(0), cp(0)], ptr(I32))),
            set(l(2), bi(Builtin::PtrToStr, vec![cp(0)], Ty::Str)),
            set(l(1), bi(Builtin::PtrIsNull, vec![cp(1)], INT)),
            set(l(6), bi(Builtin::ListAsPtr, vec![cp(4)], ptr(INT))),
            set(l(5), Rvalue::Clone(l(5))),
            Stmt::Drop(l(5)),
        ],
        vec![],
    );
    expect_err(&p, "body[0]: PtrRead: result type must be `i32`, got `int`");
    expect_err(&p, "body[1]: PtrWrite: arg 1 must be `i32`, got `int`");
    expect_err(
        &p,
        "body[2]: PtrOffset: arg 1 must be `int`, got `ptr[i32]`",
    );
    expect_err(
        &p,
        "body[3]: PtrToStr: arg 0 must be `ptr[u8]`, got `ptr[i32]`",
    );
    expect_err(&p, "body[4]: PtrIsNull: arg 0 must be `ptr[T]`");
    expect_err(&p, "body[5]: ListAsPtr: result type must be `ptr[str]`");
    expect_err(&p, "body[6]: Clone of C struct `Color`");
    expect_err(&p, "body[7]: Drop of C struct `Color`");
}

// ---------------------------------------------------------------- phase 4: closures, threads

fn fnty(ps: Vec<Ty>, ret: Ty) -> Ty {
    Ty::Fn(ps, Box::new(ret))
}
fn jh(t: Ty) -> Ty {
    Ty::JoinHandle(Box::new(t))
}

/// funcs: 0 main, 1 `lambda(x: int) -> int` capturing `k: &int`, 2 `hof(f: fn(int) -> int) -> int`.
fn closure_prog(main_ls: &[Ty], main_body: Vec<Stmt>) -> Program {
    let mut lam = func(
        "main.lambda0",
        vec![0],
        INT,
        &[INT, r(INT), INT],
        vec![
            set(
                l(2),
                Rvalue::Bin(
                    BinOp::Add,
                    cp(0),
                    Operand::Copy(Place::Deref(Box::new(l(1)))),
                ),
            ),
            Stmt::Return(Some(cp(2))),
        ],
    );
    lam.captures = vec![1];
    let hof = func(
        "hof",
        vec![0],
        INT,
        &[fnty(vec![INT], INT), INT],
        vec![
            set(l(1), Rvalue::CallFn(cp(0), vec![ci(1)])),
            Stmt::Return(Some(cp(1))),
        ],
    );
    let mut p = main_prog(main_ls, main_body);
    p.funcs.extend([lam, hof]);
    p
}

/// main locals: 0 k: int, 1 rk: &int, 2 c: fn(int) -> int, 3 res: int
fn closure_ls() -> Vec<Ty> {
    vec![INT, r(INT), fnty(vec![INT], INT), INT]
}

fn closure_body(closure: Rvalue, extra: Vec<Stmt>) -> Vec<Stmt> {
    let mut b = vec![
        set(l(0), Rvalue::Use(ci(1))),
        set(l(1), Rvalue::Ref(l(0))),
        set(l(2), closure),
        set(l(3), Rvalue::Call(2, vec![cp(2)])),
        set(l(3), Rvalue::CallFn(cp(2), vec![ci(3)])),
    ];
    b.extend(extra);
    b
}

#[test]
fn closures_valid() {
    let p = closure_prog(
        &closure_ls(),
        closure_body(Rvalue::Closure(1, vec![cp(1)]), vec![]),
    );
    validate(&p).unwrap();
    // A capture-less function is a closure too.
    let mut p = closure_prog(
        &closure_ls(),
        closure_body(Rvalue::Closure(3, vec![]), vec![]),
    );
    p.funcs.push(func(
        "id",
        vec![0],
        INT,
        &[INT],
        vec![Stmt::Return(Some(cp(0)))],
    ));
    validate(&p).unwrap();
}

#[test]
fn closure_errors() {
    let ls = closure_ls();
    let ok = || Rvalue::Closure(1, vec![cp(1)]);
    let cases: Vec<(Rvalue, Vec<Stmt>, &str)> = vec![
        (
            Rvalue::Closure(1, vec![ci(1)]),
            vec![],
            "closure `main.lambda0` captures: arg 0 must be `&int`",
        ),
        (Rvalue::Closure(1, vec![]), vec![], "expected 1 args, got 0"),
        (Rvalue::Closure(9, vec![]), vec![], "FuncId 9 out of range"),
        (
            ok(),
            vec![set(l(3), Rvalue::CallFn(cp(2), vec![cs("x")]))],
            "CallFn: arg 0 must be `int`",
        ),
        (
            ok(),
            vec![set(l(3), Rvalue::CallFn(cp(0), vec![]))],
            "CallFn on a non-`fn` operand",
        ),
        (
            ok(),
            vec![set(l(3), Rvalue::Call(1, vec![ci(1)]))],
            "only called through CallFn",
        ),
    ];
    for (c, extra, needle) in cases {
        expect_err(&closure_prog(&ls, closure_body(c, extra)), needle);
    }
    // closure assigned to a local of another fn type
    let mut ls2 = ls.clone();
    ls2[2] = fnty(vec![], INT);
    expect_err(
        &closure_prog(&ls2, vec![set(l(2), Rvalue::Closure(1, vec![cp(1)]))]),
        "assign type mismatch",
    );
    // bad capture lists
    let base = || closure_prog(&ls, vec![]);
    let mut p = base();
    p.funcs[1].captures = vec![1, 1];
    expect_err(&p, "listed twice");
    let mut p = base();
    p.funcs[1].captures = vec![2];
    expect_err(&p, "capture 0: local 2 `v2` must be a Ref, got `int`");
    let mut p = base();
    p.funcs[1].locals[0].ty = r(INT);
    p.funcs[1].captures = vec![0];
    expect_err(&p, "is a param");
    // tests
    let mut p = base();
    p.tests = vec![("t".into(), 1)];
    expect_err(&p, "main.lambda0: sig: test function must be `fn()`");
    let mut p = base();
    p.tests = vec![("t".into(), 9)];
    expect_err(&p, "test `t`: FuncId 9 out of range");
    let mut p = base();
    p.funcs.push(func("t_ok", vec![], Ty::Unit, &[], vec![]));
    p.tests = vec![("ok".into(), 3)];
    validate(&p).unwrap();
}

/// types() + 3 = (Sender[int], Receiver[int]). funcs: 0 main, 1 scope body, 2 worker.
fn thread_prog() -> Program {
    let tx = Ty::Sender(Box::new(INT));
    let rx = Ty::Receiver(Box::new(INT));
    let ls = [
        fnty(vec![Ty::Scope], INT), // 0 body
        INT,                        // 1 total
        Ty::Adt(3),                 // 2 ch
        r(tx.clone()),              // 3
        r(rx.clone()),              // 4
        Ty::Adt(0),                 // 5 Option[int]
        list(INT),                  // 6
        r(list(INT)),               // 7
        list(INT),                  // 8
    ];
    let field = |n| Place::Field(Box::new(l(2)), n);
    let body = vec![
        set(l(0), Rvalue::Closure(1, vec![])),
        set(l(1), bi(Builtin::ThreadScope, vec![cp(0)], INT)),
        set(l(2), bi(Builtin::ChannelNew, vec![], Ty::Adt(3))),
        set(l(3), Rvalue::Ref(field(0))),
        set(l(4), Rvalue::Ref(field(1))),
        Stmt::Eval(bi(Builtin::ChannelSend, vec![cp(3), ci(1)], Ty::Unit)),
        set(l(1), bi(Builtin::ChannelRecv, vec![cp(4)], INT)),
        set(l(5), bi(Builtin::ChannelTryRecv, vec![cp(4)], Ty::Adt(0))),
        Stmt::Drop(l(2)),
        set(l(6), Rvalue::List(INT, vec![ci(1), ci(2)])),
        set(l(7), Rvalue::Ref(l(6))),
        set(
            l(8),
            bi(Builtin::ListSlice, vec![cp(7), ci(0), ci(1)], list(INT)),
        ),
    ];
    let mut p = main_prog(&ls, body);
    p.types.push(TypeDef {
        c_name: None,
        c_union: false,
        name: "(thread.Sender[int], thread.Receiver[int])".into(),
        kind: TypeDefKind::Struct {
            fields: vec![("0".into(), tx), ("1".into(), rx)],
            is_tuple: true,
        },
    });
    let scope_body = func(
        "main.lambda0",
        vec![0],
        INT,
        &[Ty::Scope, fnty(vec![], INT), jh(INT), r(jh(INT)), INT],
        vec![
            set(l(1), Rvalue::Closure(2, vec![])),
            set(l(2), bi(Builtin::ScopeSpawn, vec![cp(0), cp(1)], jh(INT))),
            Stmt::Eval(bi(Builtin::ScopeSpawn, vec![cp(0), cp(1)], jh(INT))),
            set(l(3), Rvalue::Ref(l(2))),
            set(l(4), bi(Builtin::JoinWait, vec![cp(3)], INT)),
            Stmt::Return(Some(cp(4))),
        ],
    );
    let worker = func(
        "main.lambda1",
        vec![],
        INT,
        &[],
        vec![Stmt::Return(Some(ci(7)))],
    );
    p.funcs.extend([scope_body, worker]);
    p
}

#[test]
fn threads_valid() {
    validate(&thread_prog()).unwrap();
}

#[test]
fn thread_builtin_errors() {
    let cases: Vec<(usize, usize, Stmt, &str)> = vec![
        (
            0,
            1,
            set(l(1), bi(Builtin::ThreadScope, vec![ci(1)], INT)),
            "ThreadScope: expects one `fn(thread.Scope) -> R`",
        ),
        (
            0,
            1,
            Stmt::Eval(bi(Builtin::ThreadScope, vec![cp(0)], Ty::Unit)),
            "ThreadScope: result type must be `int`, got `unit`",
        ),
        (
            0,
            2,
            set(l(2), bi(Builtin::ChannelNew, vec![], Ty::Adt(2))),
            "ChannelNew: result must be a tuple",
        ),
        (
            0,
            5,
            Stmt::Eval(bi(Builtin::ChannelSend, vec![cp(3), cs("x")], Ty::Unit)),
            "ChannelSend: arg 1 must be `int`, got `str`",
        ),
        (
            0,
            6,
            set(l(1), bi(Builtin::ChannelRecv, vec![cp(3)], INT)),
            "ChannelRecv: expects one `&thread.Receiver[T]`",
        ),
        (
            0,
            7,
            set(l(1), bi(Builtin::ChannelTryRecv, vec![cp(4)], INT)),
            "ChannelTryRecv: result must be Option[int]",
        ),
        (
            0,
            11,
            set(
                l(8),
                bi(Builtin::ListSlice, vec![cp(6), ci(0), ci(1)], list(INT)),
            ),
            "ListSlice: expects (&list[T], int, int)",
        ),
        (
            1,
            1,
            set(
                l(2),
                bi(Builtin::ScopeSpawn, vec![cp(0), cp(1)], jh(Ty::Str)),
            ),
            "ScopeSpawn: result type must be `thread.JoinHandle[int]`",
        ),
        (
            1,
            1,
            set(l(2), bi(Builtin::ScopeSpawn, vec![cp(1)], jh(INT))),
            "ScopeSpawn: expects (thread.Scope, fn() -> R)",
        ),
        (
            1,
            4,
            set(l(4), bi(Builtin::JoinWait, vec![cp(2)], INT)),
            "JoinWait: expects one `&thread.JoinHandle[R]`",
        ),
    ];
    for (f, i, s, needle) in cases {
        let mut p = thread_prog();
        p.funcs[f].body[i] = s;
        expect_err(&p, needle);
    }
    let mut p = thread_prog();
    p.funcs[0].locals[3].ty = r(Ty::Sender(Box::new(Ty::Unit)));
    expect_err(&p, "`unit` not allowed here");
}

// ---------------------------------------------------------------- phase 3 completion

fn arr(t: Ty, n: u32) -> Ty {
    Ty::Array(Box::new(t), n)
}
fn c_def(name: &str, fields: Vec<(&str, Ty)>, c_union: bool) -> TypeDef {
    TypeDef {
        c_name: Some(name.into()),
        c_union,
        name: name.into(),
        kind: TypeDefKind::Struct {
            fields: fields.into_iter().map(|(n, t)| (n.into(), t)).collect(),
            is_tuple: false,
        },
    }
}
fn c_func(name: &str, ps: &[Ty], ret: Ty, varargs: bool) -> Func {
    let mut f = func(name, (0..ps.len()).collect(), ret, ps, vec![]);
    f.extern_c = Some(name.into());
    f.c_abi = true;
    f.c_varargs = varargs;
    f
}

#[test]
fn array_rules() {
    let a3 = arr(INT, 3);
    let ok_body = vec![
        set(l(0), Rvalue::Array(INT, vec![ci(1), ci(2), ci(3)])),
        set(
            l(1),
            Rvalue::Use(Operand::Copy(Place::Index(Box::new(l(0)), Box::new(ci(1))))),
        ),
        set(l(2), Rvalue::Zero(a3.clone())),
    ];
    let ls = [a3.clone(), INT, a3.clone()];
    validate(&main_prog(&ls, ok_body)).unwrap();
    // wrong length -> assign mismatch; wrong element type; bad element / zero length
    let short = vec![set(l(0), Rvalue::Array(INT, vec![ci(1), ci(2)]))];
    expect_err(&main_prog(&ls, short), "assign type mismatch");
    let wrong = vec![set(l(0), Rvalue::Array(INT, vec![ci(1), cs("x"), ci(3)]))];
    expect_err(&main_prog(&ls, wrong), "array literal: arg 1");
    expect_err(&main_prog(&[arr(Ty::Str, 2)], vec![]), "array element");
    expect_err(&main_prog(&[arr(INT, 0)], vec![]), "length");
    let idx_str = vec![set(
        l(1),
        Rvalue::Use(Operand::Copy(Place::Index(
            Box::new(l(0)),
            Box::new(cs("a")),
        ))),
    )];
    expect_err(&main_prog(&ls, idx_str), "Index must be `int`");
}

#[test]
fn array_to_str_and_ptr_cast() {
    let u8a = arr(Ty::Int(IntTy::U8), 4);
    let ls = [u8a.clone(), r(u8a.clone()), Ty::Str];
    let body = vec![
        set(l(0), Rvalue::Zero(u8a.clone())),
        set(l(1), Rvalue::Ref(l(0))),
        set(l(2), bi(Builtin::ArrayToStr, vec![cp(1)], Ty::Str)),
        Stmt::Drop(l(2)),
    ];
    validate(&main_prog(&ls, body)).unwrap();
    let ia = arr(INT, 2);
    let ls = [ia.clone(), r(ia), Ty::Str];
    let body = vec![
        set(l(1), Rvalue::Ref(l(0))),
        set(l(2), bi(Builtin::ArrayToStr, vec![cp(1)], Ty::Str)),
    ];
    expect_err(&main_prog(&ls, body), "ArrayToStr");
    // ptr -> ptr cast only
    let (pi, pu) = (
        Ty::Ptr(Box::new(INT)),
        Ty::Ptr(Box::new(Ty::Int(IntTy::U8))),
    );
    let ls = [pi.clone(), pu.clone(), INT];
    let ok = vec![set(l(1), Rvalue::Cast(cp(0), pu.clone()))];
    validate(&main_prog(&ls, ok)).unwrap();
    let bad = vec![set(l(2), Rvalue::Cast(cp(0), INT))];
    expect_err(&main_prog(&ls, bad), "Cast from");
}

#[test]
fn c_struct_array_field_and_union() {
    let mut p = main_prog(&[], vec![]);
    let t = p.types.len();
    p.types.push(c_def(
        "P",
        vec![("name", arr(Ty::Int(IntTy::U8), 8)), ("age", INT)],
        false,
    ));
    p.types.push(c_def("U", vec![("i", INT)], true));
    validate(&p).unwrap();
    // a non-C-able field is still rejected; union literal is not a Struct rvalue
    p.types[t].kind = TypeDefKind::Struct {
        fields: vec![("s".into(), Ty::Str)],
        is_tuple: false,
    };
    expect_err(&p, "C struct field `s`");
    p.types[t] = c_def("P", vec![], false);
    p.types[t + 1].c_name = None;
    expect_err(&p, "c_union requires c_name");
    p.types[t + 1].c_name = Some("U".into());
    p.funcs[0].locals = locals(&[Ty::Adt(t + 1)]);
    p.funcs[0].body = vec![set(l(0), Rvalue::Struct(t + 1, vec![ci(1)]))];
    expect_err(&p, "union");
}

#[test]
fn varargs_rules() {
    let mut p = main_prog(&[Ty::Str, INT], vec![]);
    p.funcs.push(c_func("printf", &[Ty::Str], INT, true));
    p.funcs.push(c_func("puts", &[Ty::Str], INT, false));
    let call = |fid: usize, extra: Vec<Operand>| {
        let mut a = vec![cs("%d")];
        a.extend(extra);
        vec![set(l(1), Rvalue::Call(fid, a))]
    };
    let flt = Operand::Const(Const::Float(1.5, FloatTy::F64));
    p.funcs[0].body = call(1, vec![ci(1), flt, cs("s")]);
    validate(&p).unwrap();
    p.funcs[0].locals = locals(&[Ty::Str, INT, list(INT)]);
    p.funcs[0].body = call(1, vec![cp(2)]);
    expect_err(&p, "varargs arg 0");
    p.funcs[0].body = call(2, vec![ci(1)]);
    expect_err(&p, "expected 1 args, got 2");
}

#[test]
fn cfn_ptr_rules() {
    let cfn = Ty::CFn(vec![INT, INT], Box::new(INT));
    let mut p = main_prog(
        std::slice::from_ref(&cfn),
        vec![set(l(0), Rvalue::CFnPtr(1))],
    );
    p.funcs.push(func(
        "cmp",
        vec![0, 1],
        INT,
        &[INT, INT],
        vec![Stmt::Return(Some(cp(0)))],
    ));
    p.funcs
        .push(c_func("apply", std::slice::from_ref(&cfn), Ty::Unit, false));
    validate(&p).unwrap();
    // captures, c_abi targets and non-C param types are rejected
    p.funcs[1].captures = vec![1];
    p.funcs[1].locals[1].ty = r(INT);
    expect_err(&p, "CFnPtr of `cmp`");
    p.funcs[1].captures.clear();
    p.funcs[1].locals[1].ty = Ty::Str;
    p.funcs[0].body = vec![Stmt::Eval(Rvalue::CFnPtr(1))];
    expect_err(&p, "cfn param/return");
    p.funcs[0].body = vec![set(l(0), Rvalue::CFnPtr(2))];
    expect_err(&p, "not c_abi");
    // CFn params with a list are bad types
    expect_err(
        &main_prog(&[Ty::CFn(vec![list(INT)], Box::new(Ty::Unit))], vec![]),
        "cfn param/return",
    );
}

#[test]
fn exports_signature_checked() {
    let f = |ret: Ty, ps: Vec<Ty>| {
        let locals: Vec<Local> = ps
            .into_iter()
            .map(|ty| Local {
                name: "p".into(),
                ty,
            })
            .collect();
        let body = if ret == Ty::Unit {
            vec![]
        } else {
            vec![Stmt::Return(Some(Operand::Const(Const::Int(
                0,
                IntTy::I64,
            ))))]
        };
        Func {
            name: "e".into(),
            params: (0..locals.len()).collect(),
            ret,
            locals,
            body,
            extern_c: None,
            c_abi: false,
            c_varargs: false,
            captures: vec![],
            read_only: vec![],
        }
    };
    let prog = |func: Func, names: &[&str]| Program {
        c_headers: vec![],
        exports: names.iter().map(|n| (n.to_string(), 0)).collect(),
        tests: vec![],
        types: vec![],
        funcs: vec![func],
        entry: 0,
    };
    let list = |t: Ty| Ty::Ref(Box::new(Ty::List(Box::new(t))));
    // entry need not be `fn()` when exports exist
    let ok = f(
        INT_T,
        vec![INT_T, list(Ty::Str), Ty::Ref(Box::new(Ty::Str))],
    );
    assert!(validate(&prog(ok.clone(), &["e"])).is_ok());
    assert!(validate(&prog(ok.clone(), &["e", "e"])).is_err());
    assert!(validate(&prog(f(Ty::Int(IntTy::I32), vec![]), &["e"])).is_err());
    assert!(validate(&prog(f(Ty::Unit, vec![list(Ty::Int(IntTy::U8))]), &["e"])).is_err());
}

const INT_T: Ty = Ty::Int(IntTy::I64);

#[test]
fn ptr_eq_ne_only() {
    let p = Ty::Ptr(Box::new(INT));
    let cmp = |op| {
        main_prog(
            &[p.clone(), p.clone(), Ty::Bool],
            vec![set(l(2), Rvalue::Bin(op, cp(0), cp(1)))],
        )
    };
    assert_eq!(validate(&cmp(BinOp::Eq)), Ok(()));
    assert_eq!(validate(&cmp(BinOp::Ne)), Ok(()));
    expect_err(&cmp(BinOp::Lt), "Lt not defined for");
    expect_err(&cmp(BinOp::Add), "Add not defined for");
}

#[test]
fn exports_composite_types_checked() {
    let mut tys = types();
    // 3 = (int, str), 4 = Tree{kids: list[Tree]}, 5 = Option[Option[int]], 6 = Pair{a: Player, b: Option[int]}
    tys.push(TypeDef {
        c_name: None,
        c_union: false,
        name: "(int, str)".into(),
        kind: TypeDefKind::Struct {
            fields: vec![("f0".into(), INT), ("f1".into(), Ty::Str)],
            is_tuple: true,
        },
    });
    tys.push(TypeDef {
        c_name: None,
        c_union: false,
        name: "Tree".into(),
        kind: TypeDefKind::Struct {
            fields: vec![("kids".into(), list(Ty::Adt(4)))],
            is_tuple: false,
        },
    });
    tys.push(TypeDef {
        c_name: None,
        c_union: false,
        name: "Option[Option[int]]".into(),
        kind: TypeDefKind::Enum {
            variants: vec![("Some".into(), vec![Ty::Adt(0)]), ("None".into(), vec![])],
        },
    });
    tys.push(TypeDef {
        c_name: None,
        c_union: false,
        name: "Pair".into(),
        kind: TypeDefKind::Struct {
            fields: vec![("a".into(), Ty::Adt(2)), ("b".into(), Ty::Adt(0))],
            is_tuple: false,
        },
    });
    let prog = |param: Ty, ret: Ty| {
        let body = match ret {
            Ty::Unit => vec![],
            _ => vec![Stmt::Return(Some(cp(1)))],
        };
        Program {
            c_headers: vec![],
            exports: vec![("e".into(), 0)],
            tests: vec![],
            types: tys.clone(),
            funcs: vec![func("e", vec![0], ret.clone(), &[param, ret], body)],
            entry: 0,
        }
    };
    let dict = |k: Ty, v: Ty| Ty::Dict(Box::new(k), Box::new(v));
    let ok = |p: Ty, r: Ty| assert_eq!(validate(&prog(p, r)), Ok(()));
    let bad = |p: Ty, r: Ty| expect_err(&prog(p, r), "Python cannot take");
    ok(r(Ty::Adt(2)), Ty::Adt(2)); // struct <-> dict
    ok(r(Ty::Adt(0)), Ty::Adt(0)); // Option[int]
    ok(r(Ty::Adt(3)), Ty::Adt(3)); // tuple
    ok(r(Ty::Adt(6)), Ty::Adt(6)); // nested struct with Option field
    ok(r(dict(INT, list(Ty::Str))), dict(Ty::Str, Ty::Adt(2)));
    ok(r(list(list(INT))), list(list(Ty::Adt(3))));
    bad(r(Ty::Adt(1)), Ty::Unit); // enum other than Option
    bad(r(Ty::Adt(4)), Ty::Unit); // recursive struct
    bad(r(Ty::Adt(5)), Ty::Unit); // Option[Option[_]] is ambiguous with None
    bad(r(dict(Ty::Bool, INT)), Ty::Unit);
    bad(r(dict(Ty::Float(FloatTy::F64), INT)), Ty::Unit);
    bad(INT, Ty::Adt(1));
    bad(Ty::Adt(2), Ty::Unit); // by-value struct param: only borrowed
    bad(r(list(Ty::Int(IntTy::I32))), Ty::Unit);
}
