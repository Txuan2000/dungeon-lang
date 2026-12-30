#![allow(clippy::approx_constant)] // 3.14159 is the display value under test, not PI
//! Hand-built IR programs -> C -> native exe -> check stdout / exit code.
//! C compiler (test harness only): ~/.dg/toolchain/zig-*/zig cc if present, else gcc on PATH.

mod pyharness;

use dg_ir::*;
use std::path::PathBuf;
use std::process::Command;

// ---------------------------------------------------------------- IR builder

const INT: Ty = Ty::Int(IntTy::I64);
const F64: Ty = Ty::Float(FloatTy::F64);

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
fn cf(v: f64) -> Operand {
    Operand::Const(Const::Float(v, FloatTy::F64))
}
fn cs(s: &str) -> Operand {
    Operand::Const(Const::Str(s.into()))
}
fn set(p: Place, rv: Rvalue) -> Stmt {
    Stmt::Assign(p, rv)
}
fn bin(op: BinOp, a: Operand, b: Operand) -> Rvalue {
    Rvalue::Bin(op, a, b)
}
fn bi(b: Builtin, args: Vec<Operand>, ret: Ty) -> Rvalue {
    Rvalue::Builtin(b, args, ret)
}
fn print(o: Operand) -> Stmt {
    Stmt::Eval(bi(Builtin::PrintStr, vec![o], Ty::Unit))
}
fn lit(s: &str) -> FmtPart {
    FmtPart::Lit(s.into())
}
fn val(o: Operand, t: Ty) -> FmtPart {
    FmtPart::Val(o, t)
}
fn if_(c: usize, then: Vec<Stmt>, els: Vec<Stmt>) -> Stmt {
    Stmt::If {
        cond: cp(c),
        then,
        els,
    }
}

#[derive(Default)]
struct F {
    locals: Vec<Local>,
    params: Vec<usize>,
    captures: Vec<usize>,
}
impl F {
    fn var(&mut self, name: &str, ty: Ty) -> usize {
        self.locals.push(Local {
            name: name.into(),
            ty,
        });
        self.locals.len() - 1
    }
    fn param(&mut self, name: &str, ty: Ty) -> usize {
        let i = self.var(name, ty);
        self.params.push(i);
        i
    }
    /// Closure capture: a `Ref(ty)` local filled from the environment.
    fn cap(&mut self, name: &str, ty: Ty) -> usize {
        let i = self.var(name, r(ty));
        self.captures.push(i);
        i
    }
    fn done(self, name: &str, ret: Ty, body: Vec<Stmt>) -> Func {
        Func {
            name: name.into(),
            params: self.params,
            ret,
            locals: self.locals,
            body,
            extern_c: None,
            c_abi: false,
            c_varargs: false,
            captures: self.captures,
            read_only: vec![],
        }
    }
}

/// Builds `print(<s>)` for a temp str local `t` and drops it.
fn print_fmt(t: usize, parts: Vec<FmtPart>) -> Vec<Stmt> {
    vec![
        set(l(t), Rvalue::Format(parts)),
        print(cp(t)),
        Stmt::Drop(l(t)),
    ]
}

fn option_of(t: Ty, name: &str) -> TypeDef {
    TypeDef {
        c_name: None,
        c_union: false,
        name: name.into(),
        kind: TypeDefKind::Enum {
            variants: vec![("Some".into(), vec![t]), ("None".into(), vec![])],
        },
    }
}

fn prog(types: Vec<TypeDef>, funcs: Vec<Func>) -> Program {
    Program {
        c_headers: vec![],
        exports: vec![],
        tests: vec![],
        types,
        funcs,
        entry: 0,
    }
}

// ---------------------------------------------------------------- harness

fn compiler() -> (PathBuf, Vec<String>) {
    let home = std::env::var_os("USERPROFILE")
        .or_else(|| std::env::var_os("HOME"))
        .map(PathBuf::from);
    if let Some(tc) = home.map(|h| h.join(".dg").join("toolchain")) {
        if let Ok(rd) = std::fs::read_dir(&tc) {
            let mut dirs: Vec<_> = rd.flatten().map(|e| e.path()).collect();
            dirs.sort();
            for d in dirs.iter().rev() {
                for exe in ["zig.exe", "zig"] {
                    if d.join(exe).is_file() {
                        return (
                            d.join(exe),
                            vec!["cc".into(), "-Wno-unused-command-line-argument".into()],
                        );
                    }
                }
            }
        }
    }
    ("gcc".into(), vec![])
}

struct Out {
    stdout: String,
    stderr: String,
    code: i32,
}

fn run(name: &str, p: &Program) -> Out {
    exec(&build(name, p, None), &[], None)
}

/// Runs `exe` (through `wrapper`, e.g. `wsl.exe -e`, if given) in its directory.
fn exec(exe: &std::path::Path, args: &[&str], wrapper: Option<&[&str]>) -> Out {
    let dir = exe.parent().unwrap();
    let mut cmd = match wrapper {
        Some(w) => {
            let mut c = Command::new(w[0]);
            c.args(&w[1..])
                .arg(format!("./{}", exe.file_name().unwrap().to_str().unwrap()));
            c
        }
        None => Command::new(exe),
    };
    let o = cmd.args(args).current_dir(dir).output().unwrap();
    Out {
        stdout: String::from_utf8(o.stdout).unwrap().replace("\r\n", "\n"),
        stderr: String::from_utf8(o.stderr).unwrap().replace("\r\n", "\n"),
        code: o.status.code().unwrap_or(-1),
    }
}

/// Validates, emits and compiles `p` for the host, or for zig target `target`.
fn build(name: &str, p: &Program, target: Option<&str>) -> PathBuf {
    if let Err(e) = dg_ir::validate::validate(p) {
        panic!(
            "IR invalid:
{}",
            e.join(
                "
"
            )
        );
    }
    let c = dg_cgen::emit_c(p);
    assert_eq!(c, dg_cgen::emit_c(p), "output must be deterministic");
    let dir = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join("cgen");
    std::fs::create_dir_all(&dir).unwrap();
    let src = dir.join(format!("{name}.c"));
    let exe = dir.join(format!("{name}.exe"));
    std::fs::write(&src, &c).unwrap();
    let (cc, pre) = compiler();
    let mut cmd = Command::new(&cc);
    cmd.args(&pre);
    if let Some(t) = target {
        cmd.args(["-target", t]);
    }
    cmd.args([
        "-std=c11",
        "-fno-strict-aliasing",
        "-fwrapv",
        "-O1",
        "-Wall",
        "-Wextra",
        "-Wno-unused-function",
        "-Wno-unused-parameter",
        "-Wno-unused-variable",
        "-Wno-unused-but-set-variable",
        "-Werror",
        "-DDG_ALLOC_CHECK",
        "-fsanitize=undefined",
        "-fsanitize-undefined-trap-on-error",
    ]);
    cmd.arg(&src).arg("-o").arg(&exe);
    if cfg!(windows) && target.is_none() {
        cmd.arg("-lws2_32");
    }
    let o = cmd.output().expect("run C compiler");
    assert!(
        o.status.success(),
        "C compile failed for {}:\n{}",
        src.display(),
        String::from_utf8_lossy(&o.stderr)
    );
    exe
}

fn ok(name: &str, p: &Program, expect: &str) {
    let o = run(name, p);
    assert_eq!(o.code, 0, "exit code; stderr: {}", o.stderr);
    assert_eq!(o.stdout, expect);
}

fn panics(name: &str, p: &Program, stdout: &str, msg: &str) {
    let o = run(name, p);
    assert_eq!(o.code, 101, "stderr: {}", o.stderr);
    assert_eq!(o.stdout, stdout);
    assert_eq!(o.stderr, format!("panic: {msg}\n"));
}

// ---------------------------------------------------------------- tests

#[test]
fn fizzbuzz() {
    let mut f = F::default();
    let (i, c, m, s) = (
        f.var("i", INT),
        f.var("c", Ty::Bool),
        f.var("m", INT),
        f.var("s", Ty::Str),
    );
    let test = |d: i128, then: Vec<Stmt>, els: Vec<Stmt>| {
        vec![
            set(l(m), bin(BinOp::Mod, cp(i), ci(d))),
            set(l(c), bin(BinOp::Eq, cp(m), ci(0))),
            if_(c, then, els),
        ]
    };
    let s_is = |x: &str| vec![set(l(s), Rvalue::Use(cs(x)))];
    let num = vec![set(l(s), Rvalue::Format(vec![val(cp(i), INT)]))];
    let mut body = vec![
        set(l(c), bin(BinOp::Gt, cp(i), ci(15))),
        if_(c, vec![Stmt::Break], vec![]),
    ];
    body.extend(test(
        15,
        s_is("FizzBuzz"),
        test(3, s_is("Fizz"), test(5, s_is("Buzz"), num)),
    ));
    body.extend([
        print(cp(s)),
        Stmt::Drop(l(s)),
        set(l(i), bin(BinOp::Add, cp(i), ci(1))),
    ]);
    let main = f.done(
        "main",
        Ty::Unit,
        vec![set(l(i), Rvalue::Use(ci(1))), Stmt::Loop(body)],
    );
    ok(
        "fizzbuzz",
        &prog(vec![], vec![main]),
        "1\n2\nFizz\n4\nBuzz\nFizz\n7\n8\nFizz\nBuzz\n11\nFizz\n13\n14\nFizzBuzz\n",
    );
}

#[test]
fn struct_clone_drop() {
    let player = TypeDef {
        c_name: None,
        c_union: false,
        name: "Player".into(),
        kind: TypeDefKind::Struct {
            fields: vec![("name".into(), Ty::Str), ("hp".into(), INT)],
            is_tuple: false,
        },
    };
    let pt = Ty::Adt(0);
    let mut f = F::default();
    let (s, p, q, t) = (
        f.var("s", Ty::Str),
        f.var("p", pt.clone()),
        f.var("q", pt.clone()),
        f.var("t", Ty::Str),
    );
    let mut body = vec![
        set(l(s), Rvalue::Format(vec![lit("Dũng"), lit("!")])),
        set(l(p), Rvalue::Struct(0, vec![cp(s), ci(10)])),
        set(l(s), Rvalue::Zero(Ty::Str)), // move
        set(l(q), Rvalue::Clone(l(p))),
        Stmt::Drop(l(p)),
        Stmt::Drop(l(p)), // second drop of a dropped (zeroed) value must be a no-op
        set(
            Place::Field(Box::new(l(q)), 1),
            bin(
                BinOp::Sub,
                Operand::Copy(Place::Field(Box::new(l(q)), 1)),
                ci(3),
            ),
        ),
    ];
    body.extend(print_fmt(t, vec![val(cp(q), pt.clone())]));
    body.extend(print_fmt(
        t,
        vec![
            lit("name: "),
            val(Operand::Copy(Place::Field(Box::new(l(q)), 0)), Ty::Str),
        ],
    ));
    body.push(Stmt::Drop(l(q)));
    let main = f.done("main", Ty::Unit, body);
    ok(
        "struct_clone_drop",
        &prog(vec![player], vec![main]),
        "Player(name=\"Dũng!\", hp=7)\nname: Dũng!\n",
    );
}

#[test]
fn enum_switch_variant_field() {
    let shape = TypeDef {
        c_name: None,
        c_union: false,
        name: "Shape".into(),
        kind: TypeDefKind::Enum {
            variants: vec![
                ("Circle".into(), vec![F64]),
                ("Rect".into(), vec![F64, F64]),
                ("Empty".into(), vec![]),
            ],
        },
    };
    let st = Ty::Adt(0);
    // fn area(s: &Shape) -> float
    let mut a = F::default();
    let sp = a.param("s", r(st.clone()));
    let (x, y) = (a.var("x", F64), a.var("y", F64));
    let vf = |v, i| {
        Operand::Copy(Place::VariantField(
            Box::new(Place::Deref(Box::new(l(sp)))),
            v,
            i,
        ))
    };
    let area = a.done(
        "Shape.area",
        F64,
        vec![Stmt::Switch {
            scrut: Place::Deref(Box::new(l(sp))),
            cases: vec![
                (
                    0,
                    vec![
                        set(l(x), bin(BinOp::Mul, vf(0, 0), vf(0, 0))),
                        set(l(y), bin(BinOp::Mul, cp(x), cf(3.0))),
                        Stmt::Return(Some(cp(y))),
                    ],
                ),
                (
                    1,
                    vec![
                        set(l(x), bin(BinOp::Mul, vf(1, 0), vf(1, 1))),
                        Stmt::Return(Some(cp(x))),
                    ],
                ),
                (2, vec![Stmt::Return(Some(cf(0.0)))]),
            ],
            default: vec![Stmt::Eval(bi(
                Builtin::Panic,
                vec![cs("unreachable")],
                Ty::Never,
            ))],
        }],
    );
    let mut f = F::default();
    let (s, rf, ar, t, tg) = (
        f.var("s", st.clone()),
        f.var("r", r(st.clone())),
        f.var("a", F64),
        f.var("t", Ty::Str),
        f.var("tag", Ty::Int(IntTy::U32)),
    );
    let mut body = vec![];
    for v in [
        Rvalue::Variant(0, 0, vec![cf(2.0)]),
        Rvalue::Variant(0, 1, vec![cf(1.5), cf(2.0)]),
        Rvalue::Variant(0, 2, vec![]),
    ] {
        body.push(set(l(s), v));
        body.push(set(l(rf), Rvalue::Ref(l(s))));
        body.push(set(l(ar), Rvalue::Call(1, vec![cp(rf)])));
        body.push(set(l(tg), Rvalue::Tag(l(s))));
        body.extend(print_fmt(
            t,
            vec![
                val(cp(tg), Ty::Int(IntTy::U32)),
                lit(" "),
                val(cp(ar), F64),
                lit(" "),
                val(cp(rf), r(st.clone())),
            ],
        ));
        body.push(Stmt::Drop(l(s)));
    }
    let main = f.done("main", Ty::Unit, body);
    ok(
        "enum_switch",
        &prog(vec![shape], vec![main, area]),
        "0 12.0 Circle(2.0)\n1 3.0 Rect(1.5, 2.0)\n2 0.0 Empty\n",
    );
}

#[test]
fn list_ops_and_option() {
    let opt = option_of(INT, "Option[int]");
    let ot = Ty::Adt(0);
    let lt = list(INT);
    let mut f = F::default();
    let (xs, rx, v, o, t, n) = (
        f.var("xs", lt.clone()),
        f.var("rx", r(lt.clone())),
        f.var("v", INT),
        f.var("o", ot.clone()),
        f.var("t", Ty::Str),
        f.var("n", INT),
    );
    let (ys, ry, s) = (
        f.var("ys", list(Ty::Str)),
        f.var("ry", r(list(Ty::Str))),
        f.var("s", Ty::Str),
    );
    let (zs, zs2, rz) = (
        f.var("zs", list(list(INT))),
        f.var("zs2", list(list(INT))),
        f.var("rz", r(list(list(INT)))),
    );
    let idx = |i: i128| Place::Index(Box::new(l(xs)), Box::new(ci(i)));
    let mut body = vec![
        set(l(xs), Rvalue::List(INT, vec![ci(1), ci(2)])),
        set(l(rx), Rvalue::Ref(l(xs))),
        Stmt::Eval(bi(Builtin::ListPush, vec![cp(rx), ci(3)], Ty::Unit)),
        set(l(v), Rvalue::Use(Operand::Copy(idx(1)))),
        set(idx(0), Rvalue::Use(ci(10))),
        Stmt::Eval(bi(
            Builtin::ListInsert,
            vec![cp(rx), ci(1), ci(5)],
            Ty::Unit,
        )),
        set(l(n), bi(Builtin::ListLen, vec![cp(rx)], INT)),
    ];
    body.extend(print_fmt(
        t,
        vec![
            val(cp(xs), lt.clone()),
            lit(" v="),
            val(cp(v), INT),
            lit(" n="),
            val(cp(n), INT),
        ],
    ));
    body.push(set(l(v), bi(Builtin::ListRemove, vec![cp(rx), ci(0)], INT)));
    for _ in 0..4 {
        body.push(set(l(o), bi(Builtin::ListPop, vec![cp(rx)], ot.clone())));
        body.extend(print_fmt(t, vec![val(cp(o), ot.clone())]));
        body.push(Stmt::Drop(l(o)));
    }
    body.extend([
        set(l(s), Rvalue::Format(vec![lit("b\"\n"), val(ci(1), INT)])),
        set(l(ys), Rvalue::List(Ty::Str, vec![cs("a"), cp(s)])),
        set(l(s), Rvalue::Zero(Ty::Str)),
        set(l(ry), Rvalue::Ref(l(ys))),
        Stmt::Eval(bi(Builtin::ListPush, vec![cp(ry), cs("é")], Ty::Unit)),
    ]);
    body.extend(print_fmt(t, vec![val(cp(ys), list(Ty::Str))]));
    body.extend([
        Stmt::Drop(l(xs)),
        set(l(xs), Rvalue::List(INT, vec![ci(7)])),
    ]);
    body.extend([
        set(l(zs), Rvalue::List(lt.clone(), vec![cp(xs)])),
        set(l(xs), Rvalue::Zero(lt.clone())),
        set(l(zs2), Rvalue::Clone(l(zs))),
        set(l(rz), Rvalue::Ref(l(zs))),
        Stmt::Eval(bi(Builtin::ListClear, vec![cp(rz)], Ty::Unit)),
    ]);
    body.extend(print_fmt(
        t,
        vec![
            val(cp(zs), list(lt.clone())),
            val(cp(zs2), list(lt.clone())),
        ],
    ));
    body.extend([
        Stmt::Drop(l(xs)),
        Stmt::Drop(l(ys)),
        Stmt::Drop(l(zs)),
        Stmt::Drop(l(zs2)),
    ]);
    let main = f.done("main", Ty::Unit, body);
    ok(
        "list_ops",
        &prog(vec![opt], vec![main]),
        "[10, 5, 2, 3] v=2 n=4\nSome(3)\nSome(2)\nSome(5)\nNone\n[\"a\", \"b\\\"\\n1\", \"é\"]\n[][[7]]\n",
    );
}

#[test]
fn overflow_panics() {
    let mut f = F::default();
    let (x, y) = (f.var("x", INT), f.var("y", INT));
    let main = f.done(
        "main",
        Ty::Unit,
        vec![
            print(cs("before")),
            set(l(x), Rvalue::Use(ci(i64::MAX as i128))),
            set(l(y), bin(BinOp::WrapAdd, cp(x), ci(1))),
            set(
                l(x),
                Rvalue::Use(Operand::Const(Const::Int(i64::MIN as i128, IntTy::I64))),
            ),
            Stmt::If {
                cond: Operand::Const(Const::Bool(true)),
                then: vec![],
                els: vec![],
            },
            set(l(y), bin(BinOp::Sub, cp(x), ci(1))),
            print(cs("after")),
        ],
    );
    panics(
        "overflow",
        &prog(vec![], vec![main]),
        "before\n",
        "tràn số nguyên",
    );

    for (name, op, b, msg) in [
        ("div0", BinOp::Div, ci(0), "chia cho 0"),
        ("divmin", BinOp::Div, ci(-1), "tràn số nguyên"),
        ("shl", BinOp::Shl, ci(64), "tràn số nguyên"),
    ] {
        let mut f = F::default();
        let (x, y) = (f.var("x", INT), f.var("y", INT));
        let main = f.done(
            "main",
            Ty::Unit,
            vec![
                set(
                    l(x),
                    Rvalue::Use(Operand::Const(Const::Int(i64::MIN as i128, IntTy::I64))),
                ),
                set(l(y), bin(op, cp(x), b)),
            ],
        );
        panics(name, &prog(vec![], vec![main]), "", msg);
    }

    let mut f = F::default();
    let (x, y) = (f.var("x", INT), f.var("y", Ty::Int(IntTy::U8)));
    let main = f.done(
        "main",
        Ty::Unit,
        vec![
            set(l(x), Rvalue::Use(ci(255))),
            set(l(y), Rvalue::Cast(cp(x), Ty::Int(IntTy::U8))),
            set(l(x), Rvalue::Use(ci(256))),
            set(l(y), Rvalue::Cast(cp(x), Ty::Int(IntTy::U8))),
        ],
    );
    panics(
        "cast",
        &prog(vec![], vec![main]),
        "",
        "chuyển kiểu không vừa",
    );
}

#[test]
fn index_out_of_range_panics() {
    let mut f = F::default();
    let (xs, y) = (f.var("xs", list(INT)), f.var("y", INT));
    let main = f.done(
        "main",
        Ty::Unit,
        vec![
            set(l(xs), Rvalue::List(INT, vec![ci(1), ci(2)])),
            set(
                l(y),
                Rvalue::Use(Operand::Copy(Place::Index(
                    Box::new(l(xs)),
                    Box::new(ci(5)),
                ))),
            ),
        ],
    );
    panics(
        "index",
        &prog(vec![], vec![main]),
        "",
        "chỉ số ngoài phạm vi: 5 (độ dài 2)",
    );
}

#[test]
fn fstring_floats_tuple_char() {
    let tup = TypeDef {
        c_name: None,
        c_union: false,
        name: "(int, str, char)".into(),
        kind: TypeDefKind::Struct {
            fields: vec![
                ("0".into(), INT),
                ("1".into(), Ty::Str),
                ("2".into(), Ty::Char),
            ],
            is_tuple: true,
        },
    };
    let mut f = F::default();
    let (a, b, c, t, tp, x) = (
        f.var("a", F64),
        f.var("b", F64),
        f.var("c", F64),
        f.var("t", Ty::Str),
        f.var("tp", Ty::Adt(0)),
        f.var("x", Ty::Int(IntTy::I32)),
    );
    let mut body = vec![
        set(l(a), Rvalue::Use(cf(0.1))),
        set(l(b), Rvalue::Use(cf(0.2))),
        set(l(c), bin(BinOp::Add, cp(a), cp(b))),
        set(
            l(tp),
            Rvalue::Struct(0, vec![ci(1), cs("a"), Operand::Const(Const::Char('ữ'))]),
        ),
        set(l(x), Rvalue::Cast(cf(-7.9), Ty::Int(IntTy::I32))),
    ];
    body.extend(print_fmt(
        t,
        vec![
            lit("x="),
            val(cf(6.0), F64),
            lit(" "),
            val(cf(3.14159), F64),
            lit(" "),
            val(cp(c), F64),
            lit(" "),
            val(
                Operand::Const(Const::Float(1.5, FloatTy::F32)),
                Ty::Float(FloatTy::F32),
            ),
            lit(" "),
            val(cf(1e300), F64),
            lit(" "),
            val(cf(-0.0), F64),
            lit(" "),
            val(cp(tp), Ty::Adt(0)),
            lit(" "),
            val(Operand::Const(Const::Char('ữ')), Ty::Char),
            lit(" "),
            val(Operand::Const(Const::Bool(true)), Ty::Bool),
            lit(" "),
            val(cp(x), Ty::Int(IntTy::I32)),
            lit(" ?? "),
        ],
    ));
    body.push(Stmt::Drop(l(tp)));
    let main = f.done("main", Ty::Unit, body);
    ok(
        "fstring",
        &prog(vec![tup], vec![main]),
        "x=6.0 3.14159 0.30000000000000004 1.5 1e+300 -0.0 (1, \"a\", 'ữ') ữ true -7 ?? \n",
    );
}

#[test]
fn str_builtins() {
    let opt = option_of(INT, "Option[int]");
    let ot = Ty::Adt(0);
    let ls = list(Ty::Str);
    let mut f = F::default();
    let (s, tr, parts, n, i, c, p, q, o, sum, t) = (
        f.var("s", Ty::Str),
        f.var("tr", Ty::Str),
        f.var("parts", ls.clone()),
        f.var("n", INT),
        f.var("i", INT),
        f.var("c", Ty::Bool),
        f.var("p", Ty::Str),
        f.var("q", Ty::Str),
        f.var("o", ot.clone()),
        f.var("sum", INT),
        f.var("t", Ty::Str),
    );
    let (ch, chars, sl, b) = (
        f.var("ch", Ty::Char),
        f.var("chars", list(Ty::Char)),
        f.var("sl", Ty::Str),
        f.var("b", Ty::Bool),
    );
    let rp = f.var("rp", r(ls.clone()));
    let mut body = vec![
        set(
            l(s),
            Rvalue::Format(vec![lit("  12,-7,x, 40 ,+3,99999999999999999999\n")]),
        ),
        set(l(tr), bi(Builtin::StrTrim, vec![cp(s)], Ty::Str)),
        Stmt::Drop(l(s)), // trimmed view must keep the buffer alive
        set(
            l(parts),
            bi(Builtin::StrSplit, vec![cp(tr), cs(",")], ls.clone()),
        ),
        set(l(rp), Rvalue::Ref(l(parts))),
        set(l(n), bi(Builtin::ListLen, vec![cp(rp)], INT)),
        set(l(i), Rvalue::Use(ci(0))),
        set(l(sum), Rvalue::Use(ci(0))),
        Stmt::Loop(vec![
            set(l(c), bin(BinOp::Ge, cp(i), cp(n))),
            if_(c, vec![Stmt::Break], vec![]),
            set(
                l(p),
                Rvalue::Clone(Place::Index(Box::new(l(parts)), Box::new(cp(i)))),
            ),
            set(l(q), bi(Builtin::StrTrim, vec![cp(p)], Ty::Str)),
            set(l(o), bi(Builtin::StrParseInt, vec![cp(q)], ot.clone())),
            Stmt::Switch {
                scrut: l(o),
                cases: vec![(
                    0,
                    vec![set(
                        l(sum),
                        bin(
                            BinOp::Add,
                            cp(sum),
                            Operand::Copy(Place::VariantField(Box::new(l(o)), 0, 0)),
                        ),
                    )],
                )],
                default: print_fmt(t, vec![lit("bad: "), val(cp(q), Ty::Str)]),
            },
            Stmt::Drop(l(o)),
            Stmt::Drop(l(q)),
            Stmt::Drop(l(p)),
            set(l(i), bin(BinOp::Add, cp(i), ci(1))),
            Stmt::Continue,
        ]),
    ];
    body.extend(print_fmt(
        t,
        vec![
            lit("sum="),
            val(cp(sum), INT),
            lit(" tr="),
            val(cp(tr), Ty::Str),
        ],
    ));
    body.extend([Stmt::Drop(l(parts)), Stmt::Drop(l(tr))]);
    body.push(set(
        l(parts),
        bi(Builtin::StrLines, vec![cs("a\r\nb\n\nc\n")], ls.clone()),
    ));
    body.extend(print_fmt(t, vec![val(cp(parts), ls.clone())]));
    body.push(Stmt::Drop(l(parts)));
    body.extend([
        set(l(s), Rvalue::Format(vec![lit("Dũng")])),
        set(l(chars), bi(Builtin::StrChars, vec![cp(s)], list(Ty::Char))),
        set(l(ch), bi(Builtin::StrAt, vec![cp(s), ci(1)], Ty::Char)),
        set(
            l(sl),
            bi(Builtin::StrSlice, vec![cp(s), ci(1), ci(3)], Ty::Str),
        ),
        set(l(n), bi(Builtin::StrLen, vec![cp(s)], INT)),
        set(
            l(b),
            bi(Builtin::StrContains, vec![cp(s), cs("ũn")], Ty::Bool),
        ),
        set(
            l(c),
            bi(Builtin::StrStartsWith, vec![cp(s), cs("Dx")], Ty::Bool),
        ),
        set(l(tr), bin(BinOp::Add, cp(s), cp(sl))),
    ]);
    body.extend(print_fmt(
        t,
        vec![
            val(cp(chars), list(Ty::Char)),
            lit(" "),
            val(cp(ch), Ty::Char),
            lit(" "),
            val(cp(sl), Ty::Str),
            lit(" "),
            val(cp(n), INT),
            lit(" "),
            val(cp(b), Ty::Bool),
            lit(" "),
            val(cp(c), Ty::Bool),
            lit(" "),
            val(cp(tr), Ty::Str),
        ],
    ));
    body.push(set(l(c), bin(BinOp::Lt, cs("abc"), cs("abd"))));
    body.push(set(l(b), bi(Builtin::CharIsAlpha, vec![cp(ch)], Ty::Bool)));
    body.extend(print_fmt(
        t,
        vec![val(cp(c), Ty::Bool), lit(" "), val(cp(b), Ty::Bool)],
    ));
    body.extend([
        Stmt::Drop(l(s)),
        Stmt::Drop(l(chars)),
        Stmt::Drop(l(sl)),
        Stmt::Drop(l(tr)),
    ]);
    body.push(set(
        l(ch),
        bi(Builtin::StrAt, vec![cs("ũ"), ci(1)], Ty::Char),
    ));
    let main = f.done("main", Ty::Unit, body);
    panics(
        "str_builtins",
        &prog(vec![opt], vec![main]),
        "bad: x\nbad: 99999999999999999999\nsum=48 tr=12,-7,x, 40 ,+3,99999999999999999999\n\
         [\"a\", \"b\", \"\", \"c\"]\n['D', 'ũ', 'n', 'g'] ũ ũ 5 true false Dũngũ\ntrue true\n",
        "chỉ số không nằm ở ranh giới ký tự: 1",
    );
}

#[test]
fn fs_read_file_extern() {
    let fs_err = TypeDef {
        c_name: None,
        c_union: false,
        name: "fs.Error".into(),
        kind: TypeDefKind::Enum {
            variants: vec![
                ("NotFound".into(), vec![Ty::Str]),
                ("Io".into(), vec![Ty::Str]),
            ],
        },
    };
    let mut x = F::default();
    x.param("path", Ty::Str);
    x.param("out", r(Ty::Str));
    x.param("err", r(Ty::Str));
    let mut raw = x.done("fs.read_file_raw", INT, vec![]);
    raw.extern_c = Some("dg_fs_read_file".into());
    let mut f = F::default();
    let (d, m, ro, re, code, t) = (
        f.var("data", Ty::Str),
        f.var("msg", Ty::Str),
        f.var("ro", r(Ty::Str)),
        f.var("re", r(Ty::Str)),
        f.var("code", INT),
        f.var("t", Ty::Str),
    );
    let mut body = vec![set(l(ro), Rvalue::Ref(l(d))), set(l(re), Rvalue::Ref(l(m)))];
    for path in ["xin_chào.txt", "missing.txt"] {
        body.push(set(
            l(code),
            Rvalue::Call(1, vec![cs(path), cp(ro), cp(re)]),
        ));
        body.extend(print_fmt(
            t,
            vec![
                val(cp(code), INT),
                lit(" ["),
                val(cp(d), Ty::Str),
                lit("] "),
                val(cp(m), Ty::Str),
            ],
        ));
    }
    body.extend([Stmt::Drop(l(d)), Stmt::Drop(l(m))]);
    let main = f.done("main", Ty::Unit, body);
    let dir = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join("cgen");
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("xin_chào.txt"), "Xin chào\n").unwrap();
    ok(
        "fs_read",
        &prog(vec![fs_err], vec![main, raw]),
        "0 [Xin chào\n] \n1 [Xin chào\n] missing.txt\n",
    );
}

/// S1/A4/A9: the raw entry points validate their arguments before touching the fd / `args`.
#[test]
fn raw_externs_check_bounds() {
    let mut x = F::default();
    for (n, t) in [("fd", INT), ("data", Ty::Str), ("off", INT)] {
        x.param(n, t);
    }
    x.param("n", r(INT));
    x.param("msg", r(Ty::Str));
    let mut wr = x.done("net.write_raw", INT, vec![]);
    wr.extern_c = Some("dg_net_write".into());
    let mut x = F::default();
    x.param("cmd", Ty::Str);
    x.param("args", Ty::Str);
    x.param("timeout", INT);
    for n in ["cwd", "env", "input"] {
        x.param(n, Ty::Str);
    }
    x.param("code", r(INT));
    for n in ["out", "err", "msg"] {
        x.param(n, r(Ty::Str));
    }
    let mut pr = x.done("process.run_raw", INT, vec![]);
    pr.extern_c = Some("dg_proc_run".into());
    let mut f = F::default();
    let (n, m, o, e, code, rc, t) = (
        f.var("n", INT),
        f.var("msg", Ty::Str),
        f.var("o", Ty::Str),
        f.var("e", Ty::Str),
        f.var("code", INT),
        f.var("rc", INT),
        f.var("t", Ty::Str),
    );
    let (rn, rm, ro, re, rcode) = (
        f.var("rn", r(INT)),
        f.var("rm", r(Ty::Str)),
        f.var("ro", r(Ty::Str)),
        f.var("re", r(Ty::Str)),
        f.var("rcode", r(INT)),
    );
    let mut body = vec![
        set(l(rn), Rvalue::Ref(l(n))),
        set(l(rm), Rvalue::Ref(l(m))),
        set(l(ro), Rvalue::Ref(l(o))),
        set(l(re), Rvalue::Ref(l(e))),
        set(l(rcode), Rvalue::Ref(l(code))),
    ];
    for off in [100, -1] {
        body.push(set(
            l(rc),
            Rvalue::Call(1, vec![ci(-1), cs("abc"), ci(off), cp(rn), cp(rm)]),
        ));
        body.extend(print_fmt(
            t,
            vec![
                lit("write "),
                val(cp(rc), INT),
                lit(" "),
                val(cp(m), Ty::Str),
            ],
        ));
    }
    body.push(set(
        l(rc),
        Rvalue::Call(
            2,
            vec![
                cs("no_such_cmd"),
                cs("abc"),
                ci(0),
                cs(""),
                cs(""),
                cs(""),
                cp(rcode),
                cp(ro),
                cp(re),
                cp(rm),
            ],
        ),
    ));
    body.extend(print_fmt(t, vec![lit("run "), val(cp(rc), INT)]));
    body.extend([Stmt::Drop(l(m)), Stmt::Drop(l(o)), Stmt::Drop(l(e))]);
    let main = f.done("main", Ty::Unit, body);
    ok(
        "raw_bounds",
        &prog(vec![], vec![main, wr, pr]),
        "write 5 độ lệch ghi ngoài bộ đệm
write 5 độ lệch ghi ngoài bộ đệm
run 4
",
    );
}

// ---------------------------------------------------------------- dict + format specs

fn dict(k: Ty, v: Ty) -> Ty {
    Ty::Dict(Box::new(k), Box::new(v))
}

/// Tiny parser for `[[fill]align][0][width][.prec][kind]` so tests read like f-strings.
fn spec(o: Operand, t: Ty, s: &str) -> FmtPart {
    let cs: Vec<char> = s.chars().collect();
    let al = |c: char| match c {
        '<' => Some(Align::Left),
        '>' => Some(Align::Right),
        '^' => Some(Align::Center),
        _ => None,
    };
    let (mut fill, mut align, mut i) = (' ', None, 0);
    if cs.len() >= 2 && al(cs[1]).is_some() {
        fill = cs[0];
        align = al(cs[1]);
        i = 2;
    } else if !cs.is_empty() && al(cs[0]).is_some() {
        align = al(cs[0]);
        i = 1;
    }
    let zero = cs.get(i) == Some(&'0');
    if zero {
        i += 1;
    }
    let mut width = 0;
    while i < cs.len() && cs[i].is_ascii_digit() {
        width = width * 10 + cs[i].to_digit(10).unwrap();
        i += 1;
    }
    let mut precision = None;
    if cs.get(i) == Some(&'.') {
        i += 1;
        let mut p = 0;
        while i < cs.len() && cs[i].is_ascii_digit() {
            p = p * 10 + cs[i].to_digit(10).unwrap();
            i += 1;
        }
        precision = Some(p);
    }
    let kind = cs.get(i).copied();
    FmtPart::Spec(
        o,
        t,
        FmtSpec {
            fill,
            align,
            zero,
            width,
            precision,
            kind,
        },
    )
}

#[test]
fn dict_ops() {
    let opt = option_of(INT, "Option[int]");
    let ot = Ty::Adt(0);
    let dt = dict(Ty::Str, INT);
    let mut f = F::default();
    let (d, rd, o, n, b, t, s) = (
        f.var("d", dt.clone()),
        f.var("rd", r(dt.clone())),
        f.var("o", ot.clone()),
        f.var("n", INT),
        f.var("b", Ty::Bool),
        f.var("t", Ty::Str),
        f.var("s", Ty::Str),
    );
    let (d2, rd2, ks, vs) = (
        f.var("d2", dt.clone()),
        f.var("rd2", r(dt.clone())),
        f.var("ks", list(Ty::Str)),
        f.var("vs", list(INT)),
    );
    let pr_o = |body: &mut Vec<Stmt>, rv: Rvalue| {
        body.push(set(l(o), rv));
        body.extend(print_fmt(t, vec![val(cp(o), ot.clone())]));
        body.push(Stmt::Drop(l(o)));
    };
    let mut body = vec![
        set(
            l(d),
            Rvalue::Dict(
                Ty::Str,
                INT,
                vec![
                    (cs("a"), ci(1)),
                    (cs("b"), ci(2)),
                    (cs("a"), ci(3)),
                    (cs("c"), ci(4)),
                ],
            ),
        ),
        set(l(rd), Rvalue::Ref(l(d))),
        set(l(s), Rvalue::Format(vec![lit("dũng")])),
        Stmt::Eval(bi(
            Builtin::DictInsert,
            vec![cp(rd), cp(s), ci(5)],
            Ty::Unit,
        )),
        set(l(s), Rvalue::Zero(Ty::Str)),
        set(l(s), Rvalue::Format(vec![lit("b")])),
        // replace: position kept, the new heap key is dropped
        Stmt::Eval(bi(
            Builtin::DictInsert,
            vec![cp(rd), cp(s), ci(20)],
            Ty::Unit,
        )),
        set(l(s), Rvalue::Zero(Ty::Str)),
    ];
    body.extend(print_fmt(t, vec![val(cp(d), dt.clone())]));
    pr_o(
        &mut body,
        bi(Builtin::DictGet, vec![cp(rd), cs("b")], ot.clone()),
    );
    pr_o(
        &mut body,
        bi(Builtin::DictGet, vec![cp(rd), cs("zz")], ot.clone()),
    );
    body.extend([
        set(l(n), bi(Builtin::DictAt, vec![cp(rd), cs("dũng")], INT)),
        set(
            l(b),
            bi(Builtin::DictContains, vec![cp(rd), cs("c")], Ty::Bool),
        ),
    ]);
    body.extend(print_fmt(
        t,
        vec![val(cp(n), INT), lit(" "), val(cp(b), Ty::Bool)],
    ));
    pr_o(
        &mut body,
        bi(Builtin::DictRemove, vec![cp(rd), cs("a")], ot.clone()),
    );
    pr_o(
        &mut body,
        bi(Builtin::DictRemove, vec![cp(rd), cs("a")], ot.clone()),
    );
    body.extend([
        set(l(d2), Rvalue::Clone(l(d))),
        set(l(rd2), Rvalue::Ref(l(d2))),
        Stmt::Eval(bi(
            Builtin::DictInsert,
            vec![cp(rd2), cs("x"), ci(9)],
            Ty::Unit,
        )),
        Stmt::Eval(bi(
            Builtin::DictInsert,
            vec![cp(rd), cs("a"), ci(1)],
            Ty::Unit,
        )),
        set(l(ks), bi(Builtin::DictKeys, vec![cp(rd)], list(Ty::Str))),
        set(l(vs), bi(Builtin::DictValues, vec![cp(rd2)], list(INT))),
        set(l(n), bi(Builtin::DictLen, vec![cp(rd2)], INT)),
    ]);
    body.extend(print_fmt(
        t,
        vec![
            val(cp(d), dt.clone()),
            lit(" "),
            val(cp(d2), dt.clone()),
            lit(" "),
            val(cp(ks), list(Ty::Str)),
            val(cp(vs), list(INT)),
            lit(" "),
            val(cp(n), INT),
        ],
    ));
    body.extend([
        Stmt::Eval(bi(Builtin::DictClear, vec![cp(rd)], Ty::Unit)),
        set(l(n), bi(Builtin::DictLen, vec![cp(rd)], INT)),
        Stmt::Eval(bi(
            Builtin::DictInsert,
            vec![cp(rd), cs("z"), ci(0)],
            Ty::Unit,
        )),
    ]);
    body.extend(print_fmt(
        t,
        vec![val(cp(d), dt.clone()), lit(" "), val(cp(n), INT)],
    ));
    body.extend([
        Stmt::Drop(l(d)),
        Stmt::Drop(l(d2)),
        Stmt::Drop(l(ks)),
        Stmt::Drop(l(vs)),
    ]);
    let main = f.done("main", Ty::Unit, body);
    ok(
        "dict_ops",
        &prog(vec![opt], vec![main]),
        "{\"a\": 3, \"b\": 20, \"c\": 4, \"dũng\": 5}\nSome(20)\nNone\n5 true\nSome(3)\nNone\n\
         {\"b\": 20, \"c\": 4, \"dũng\": 5, \"a\": 1} {\"b\": 20, \"c\": 4, \"dũng\": 5, \"x\": 9} \
         [\"b\", \"c\", \"dũng\", \"a\"][20, 4, 5, 9] 4\n{\"z\": 0} 0\n",
    );
}

#[test]
fn dict_growth_10k() {
    let opt = option_of(INT, "Option[int]");
    let dt = dict(INT, INT);
    let mut f = F::default();
    let (d, rd, i, c, k, m, o) = (
        f.var("d", dt.clone()),
        f.var("rd", r(dt.clone())),
        f.var("i", INT),
        f.var("c", Ty::Bool),
        f.var("k", INT),
        f.var("m", INT),
        f.var("o", Ty::Adt(0)),
    );
    let (n, ks, t, a, b) = (
        f.var("n", INT),
        f.var("ks", list(INT)),
        f.var("t", Ty::Str),
        f.var("a", INT),
        f.var("b", INT),
    );
    let loop_to = |body: Vec<Stmt>| {
        let mut v = vec![
            set(l(c), bin(BinOp::Ge, cp(i), ci(10000))),
            if_(c, vec![Stmt::Break], vec![]),
        ];
        v.extend(body);
        v.push(set(l(i), bin(BinOp::Add, cp(i), ci(1))));
        vec![set(l(i), Rvalue::Use(ci(0))), Stmt::Loop(v)]
    };
    let mut body = vec![set(l(rd), Rvalue::Ref(l(d)))];
    body.extend(loop_to(vec![
        set(l(k), bin(BinOp::Mul, cp(i), ci(7))),
        Stmt::Eval(bi(
            Builtin::DictInsert,
            vec![cp(rd), cp(k), cp(i)],
            Ty::Unit,
        )),
    ]));
    // remove every even i; the odd ones must keep their insertion order
    body.extend(loop_to(vec![
        set(l(m), bin(BinOp::Mod, cp(i), ci(2))),
        set(l(c), bin(BinOp::Eq, cp(m), ci(0))),
        if_(
            c,
            vec![
                set(l(k), bin(BinOp::Mul, cp(i), ci(7))),
                set(
                    l(o),
                    bi(Builtin::DictRemove, vec![cp(rd), cp(k)], Ty::Adt(0)),
                ),
                Stmt::Drop(l(o)),
            ],
            vec![],
        ),
    ]));
    body.extend([
        set(l(n), bi(Builtin::DictLen, vec![cp(rd)], INT)),
        set(l(a), bi(Builtin::DictAt, vec![cp(rd), ci(7 * 9999)], INT)),
        set(l(ks), bi(Builtin::DictKeys, vec![cp(rd)], list(INT))),
        set(
            l(b),
            Rvalue::Use(Operand::Copy(Place::Index(
                Box::new(l(ks)),
                Box::new(ci(1)),
            ))),
        ),
        set(
            l(c),
            bi(Builtin::DictContains, vec![cp(rd), ci(14)], Ty::Bool),
        ),
    ]);
    body.extend(print_fmt(
        t,
        vec![
            val(cp(n), INT),
            lit(" "),
            val(cp(a), INT),
            lit(" "),
            val(cp(b), INT),
            lit(" "),
            val(cp(c), Ty::Bool),
        ],
    ));
    body.extend([Stmt::Drop(l(d)), Stmt::Drop(l(ks))]);
    let main = f.done("main", Ty::Unit, body);
    ok(
        "dict_10k",
        &prog(vec![opt], vec![main]),
        "5000 9999 21 false\n",
    );
}

#[test]
fn dict_at_missing_panics() {
    let dt = dict(Ty::Str, INT);
    let mut f = F::default();
    let (d, rd, n) = (
        f.var("d", dt.clone()),
        f.var("rd", r(dt.clone())),
        f.var("n", INT),
    );
    let main = f.done(
        "main",
        Ty::Unit,
        vec![
            set(l(d), Rvalue::Dict(Ty::Str, INT, vec![(cs("a"), ci(1))])),
            set(l(rd), Rvalue::Ref(l(d))),
            set(l(n), bi(Builtin::DictAt, vec![cp(rd), cs("Hiệp")], INT)),
        ],
    );
    panics(
        "dict_at",
        &prog(vec![], vec![main]),
        "",
        "khóa không tồn tại: \"Hiệp\"",
    );
}

#[test]
fn format_specs() {
    let pair = TypeDef {
        c_name: None,
        c_union: false,
        name: "(int, int)".into(),
        kind: TypeDefKind::Struct {
            fields: vec![("0".into(), INT), ("1".into(), INT)],
            is_tuple: true,
        },
    };
    let i8t = Ty::Int(IntTy::I8);
    let u8t = Ty::Int(IntTy::U8);
    let cdt = dict(Ty::Char, Ty::Bool);
    let mut f = F::default();
    let (t, p, hs, cd) = (
        f.var("t", Ty::Str),
        f.var("p", Ty::Adt(0)),
        f.var("hs", Ty::Str),
        f.var("cd", cdt.clone()),
    );
    let sp = |o: Operand, ty: &Ty, s: &str| spec(o, ty.clone(), s);
    let ch = |c: char| Operand::Const(Const::Char(c));
    let mut body = vec![
        set(l(p), Rvalue::Struct(0, vec![ci(1), ci(2)])),
        set(l(hs), Rvalue::Format(vec![lit("Hiệp sĩ")])),
        set(
            l(cd),
            Rvalue::Dict(
                Ty::Char,
                Ty::Bool,
                vec![(ch('a'), Operand::Const(Const::Bool(true)))],
            ),
        ),
    ];
    let lines: Vec<Vec<FmtPart>> = vec![
        vec![lit("["), sp(ci(42), &INT, ">5"), lit("]")],
        vec![sp(cs("ab"), &Ty::Str, "<5"), lit("|")],
        vec![lit("["), sp(cs("abc"), &Ty::Str, "^7"), lit("]")],
        vec![sp(cs("abcd"), &Ty::Str, "*^9")],
        vec![sp(ci(-42), &INT, "05"), lit(" "), sp(ci(42), &INT, "05")],
        vec![
            sp(cf(3.14159), &F64, ".2"),
            lit(" "),
            sp(cf(2.0), &F64, ".2"),
            lit(" "),
            sp(cf(2.7), &F64, ".0"),
            lit(" "),
            sp(cf(-3.14159), &F64, "08.3"),
        ],
        vec![
            sp(ci(255), &INT, "x"),
            lit(" "),
            sp(ci(255), &INT, "X"),
            lit(" "),
            sp(ci(5), &INT, "b"),
            lit(" "),
            sp(ci(-255), &INT, "x"),
            lit(" "),
            sp(Operand::Const(Const::Int(-128, IntTy::I8)), &i8t, "x"),
            lit(" "),
            sp(Operand::Const(Const::Int(200, IntTy::U8)), &u8t, "010b"),
        ],
        vec![
            lit("["),
            sp(cp(hs), &Ty::Str, ">10"),
            lit("] ["),
            sp(cp(hs), &Ty::Str, "-<9"),
            lit("] ["),
            sp(cp(hs), &Ty::Str, "3"),
            lit("]"),
        ],
        vec![
            lit("["),
            sp(cp(p), &Ty::Adt(0), ">8"),
            lit("] ["),
            sp(cf(3.5), &F64, "6"),
            lit("] ["),
            sp(cs("ab"), &Ty::Str, "6"),
            lit("]"),
        ],
        vec![
            lit("["),
            sp(ch('ữ'), &Ty::Char, "^5"),
            lit("] ["),
            sp(cf(3.14159), &F64, ">8.3"),
            lit("] "),
            val(cp(cd), cdt.clone()),
        ],
    ];
    for parts in lines {
        body.extend(print_fmt(t, parts));
    }
    body.extend([Stmt::Drop(l(hs)), Stmt::Drop(l(cd))]);
    let main = f.done("main", Ty::Unit, body);
    ok(
        "format_specs",
        &prog(vec![pair], vec![main]),
        "[   42]\nab   |\n[  abc  ]\n**abcd***\n-0042 00042\n3.14 2.00 3 -003.142\n\
         ff FF 101 -ff -80 0011001000\n[   Hiệp sĩ] [Hiệp sĩ--] [Hiệp sĩ]\n[  (1, 2)] [   3.5] [ab    ]\n\
         [  ữ  ] [   3.142] {'a': true}\n",
    );
}

// ---------------------------------------------------------------- C FFI (phase 3)

const I32: Ty = Ty::Int(IntTy::I32);
const U64: Ty = Ty::Int(IntTy::U64);
const F32: Ty = Ty::Float(FloatTy::F32);

fn ptr(t: Ty) -> Ty {
    Ty::Ptr(Box::new(t))
}
fn ci32(v: i128) -> Operand {
    Operand::Const(Const::Int(v, IntTy::I32))
}
fn cf32(v: f64) -> Operand {
    Operand::Const(Const::Float(v, FloatTy::F32))
}
fn call(fid: usize, args: Vec<Operand>) -> Rvalue {
    Rvalue::Call(fid, args)
}
/// A `c_abi` binding of header function `sym`.
fn c_fn(sym: &str, params: &[Ty], ret: Ty) -> Func {
    let mut x = F::default();
    for (i, t) in params.iter().enumerate() {
        x.param(&format!("a{i}"), t.clone());
    }
    let mut f = x.done(sym, ret, vec![]);
    f.extern_c = Some(sym.into());
    f.c_abi = true;
    f
}
#[test]
fn text_copied_for_a_c_call_is_freed_before_a_callback_panic_is_raised_again() {
    let mut m = F::default();
    let (s, n) = (m.var("s", Ty::Str), m.var("n", U64));
    let main = m.done(
        "main",
        Ty::Unit,
        vec![
            set(l(s), Rvalue::Format(vec![lit("ab")])),
            set(l(n), call(1, vec![cp(s)])),
            Stmt::Drop(l(s)),
            Stmt::Return(None),
        ],
    );
    let mut p = prog(vec![], vec![main, c_fn("strlen", &[Ty::Str], U64)]);
    p.c_headers = vec!["string.h".into()];
    let c = dg_cgen::emit_c(&p);
    let after_call = &c[c.find("= strlen(").expect("the call")..];
    let (freed, raised) = (
        after_call.find("dg_free(").unwrap(),
        after_call.find("dg_cabi_out()").unwrap(),
    );
    assert!(freed < raised, "{}", &after_call[..200]);
}
fn c_struct(c: &str, fields: &[(&str, Ty)]) -> TypeDef {
    TypeDef {
        c_name: Some(c.into()),
        c_union: false,
        name: c.into(),
        kind: TypeDefKind::Struct {
            fields: fields
                .iter()
                .map(|(n, t)| (n.to_string(), t.clone()))
                .collect(),
            is_tuple: false,
        },
    }
}

#[test]
fn ffi_libc() {
    // types: 0 = div_t {quot, rem}; funcs: 1 strlen, 2 abs, 3 div
    let mut f = F::default();
    let (n, a, d, d2, t, s, i, c, total) = (
        f.var("n", U64),
        f.var("a", I32),
        f.var("d", Ty::Adt(0)),
        f.var("d2", Ty::Adt(0)),
        f.var("t", Ty::Str),
        f.var("s", Ty::Str),
        f.var("i", INT),
        f.var("c", Ty::Bool),
        f.var("total", U64),
    );
    let mut body = vec![
        set(l(n), call(1, vec![cs("xin chào")])),
        set(l(a), call(2, vec![ci32(-5)])),
        set(l(d), call(3, vec![ci32(17), ci32(5)])),
        set(l(d2), Rvalue::Struct(0, vec![ci32(1), ci32(2)])),
        set(l(d2), Rvalue::Use(cp(d))), // POD copy, no move-zeroing
    ];
    body.extend(print_fmt(
        t,
        vec![
            val(cp(n), U64),
            lit(" "),
            val(cp(a), I32),
            lit(" "),
            val(cp(d2), Ty::Adt(0)),
            lit(" "),
            val(Operand::Copy(Place::Field(Box::new(l(d)), 1)), I32),
        ],
    ));
    // leak check (DG_ALLOC_CHECK): one Str -> const char* copy per iteration
    body.extend([
        set(l(s), Rvalue::Format(vec![lit("Dũng")])),
        Stmt::Loop(vec![
            set(l(c), bin(BinOp::Ge, cp(i), ci(1000))),
            if_(c, vec![Stmt::Break], vec![]),
            set(l(n), call(1, vec![cp(s)])),
            set(l(total), bin(BinOp::Add, cp(total), cp(n))),
            set(l(i), bin(BinOp::Add, cp(i), ci(1))),
        ]),
        Stmt::Drop(l(s)),
    ]);
    body.extend(print_fmt(t, vec![val(cp(total), U64)]));
    let main = f.done("main", Ty::Unit, body);
    let mut p = prog(
        vec![c_struct("div_t", &[("quot", I32), ("rem", I32)])],
        vec![
            main,
            c_fn("strlen", &[Ty::Str], U64),
            c_fn("abs", &[I32], I32),
            c_fn("div", &[I32, I32], Ty::Adt(0)),
        ],
    );
    p.c_headers = vec!["string.h".into(), "stdlib.h".into()];
    ok("ffi_libc", &p, "9 5 div_t(quot=3, rem=2) 2\n5000\n");
}

const FFI_H: &str = r#"#pragma once
#include <stddef.h>
#include <string.h>
typedef struct Vec2 { float x; float y; int tag; } Vec2;
static inline void vec2_scale(Vec2* v, float k) { v->x *= k; v->y *= k; v->tag = 7; }
static inline int vec2_tag(Vec2 v) { return v.tag; }
static inline int sum_ints(const int* xs, int n) { int s = 0; for (int i = 0; i < n; i++) s += xs[i]; return s; }
static inline const char* greet(void) { return "chào"; }
static inline char* no_str(void) { return NULL; }
static size_t last_len;
static inline void remember(const char* s) { last_len = strlen(s); }
static inline size_t remembered(void) { return last_len; }
"#;

#[test]
fn ffi_struct_ref_and_ptrs() {
    let dir = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join("cgen");
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("dg_ffi_test.h"), FFI_H).unwrap();
    // types: 0 = Vec2 (C struct, subset x/y), 1 = Holder {v: Vec2, p: ptr[i32]}
    let vec2 = Ty::Adt(0);
    let holder = TypeDef {
        c_name: None,
        c_union: false,
        name: "Holder".into(),
        kind: TypeDefKind::Struct {
            fields: vec![("v".into(), vec2.clone()), ("p".into(), ptr(I32))],
            is_tuple: false,
        },
    };
    let u8p = ptr(Ty::Int(IntTy::U8));
    let mut f = F::default();
    let (v, rv, tag, t, xs, rxs, p, q, x, b, np) = (
        f.var("v", vec2.clone()),
        f.var("rv", r(vec2.clone())),
        f.var("tag", I32),
        f.var("t", Ty::Str),
        f.var("xs", list(I32)),
        f.var("rxs", r(list(I32))),
        f.var("p", ptr(I32)),
        f.var("q", ptr(I32)),
        f.var("x", I32),
        f.var("b", Ty::Bool),
        f.var("np", ptr(I32)),
    );
    let (vs, rvs, vp, vs2, h, h2, cstr, s, n) = (
        f.var("vs", list(vec2.clone())),
        f.var("rvs", r(list(vec2.clone()))),
        f.var("vp", ptr(vec2.clone())),
        f.var("vs2", list(vec2.clone())),
        f.var("h", Ty::Adt(1)),
        f.var("h2", Ty::Adt(1)),
        f.var("cstr", u8p.clone()),
        f.var("s", Ty::Str),
        f.var("n", U64),
    );
    let mut body = vec![
        set(l(v), Rvalue::Struct(0, vec![cf32(1.0), cf32(2.0)])),
        set(l(rv), Rvalue::Ref(l(v))),
        Stmt::Eval(call(1, vec![cp(rv), cf32(2.0)])),
        set(l(tag), call(2, vec![cp(v)])),
        set(l(xs), Rvalue::List(I32, vec![ci32(10), ci32(20), ci32(30)])),
        set(l(rxs), Rvalue::Ref(l(xs))),
        set(l(p), bi(Builtin::ListAsPtr, vec![cp(rxs)], ptr(I32))),
        set(l(q), bi(Builtin::PtrOffset, vec![cp(p), ci(1)], ptr(I32))),
        set(l(x), bi(Builtin::PtrRead, vec![cp(q)], I32)),
        Stmt::Eval(bi(Builtin::PtrWrite, vec![cp(q), ci32(99)], Ty::Unit)),
        set(l(b), bi(Builtin::PtrIsNull, vec![cp(p)], Ty::Bool)),
        set(l(np), Rvalue::Zero(ptr(I32))),
    ];
    body.extend(print_fmt(
        t,
        vec![
            val(cp(v), vec2.clone()),
            lit(" "),
            val(cp(tag), I32),
            lit(" "),
            val(cp(x), I32),
            lit(" "),
            val(cp(xs), list(I32)),
            lit(" "),
            val(cp(b), Ty::Bool),
        ],
    ));
    body.push(set(l(x), call(3, vec![cp(p), ci32(3)])));
    body.push(set(l(b), bi(Builtin::PtrIsNull, vec![cp(np)], Ty::Bool)));
    body.extend(print_fmt(
        t,
        vec![
            val(cp(x), I32),
            lit(" "),
            val(cp(np), ptr(I32)),
            lit(" "),
            val(cp(b), Ty::Bool),
        ],
    ));
    // non-null pointer display (address varies: shape checked below)
    body.extend(print_fmt(t, vec![val(cp(p), ptr(I32))]));
    // list of C structs (+ clone), ptr to C struct, user struct holding a C struct + ptr
    body.extend([
        set(l(vs), Rvalue::List(vec2.clone(), vec![cp(v), cp(v)])),
        set(l(rvs), Rvalue::Ref(l(vs))),
        set(
            l(vp),
            bi(Builtin::ListAsPtr, vec![cp(rvs)], ptr(vec2.clone())),
        ),
        set(
            l(vp),
            bi(Builtin::PtrOffset, vec![cp(vp), ci(1)], ptr(vec2.clone())),
        ),
        set(l(v), Rvalue::Struct(0, vec![cf32(5.0), cf32(6.5)])),
        Stmt::Eval(bi(Builtin::PtrWrite, vec![cp(vp), cp(v)], Ty::Unit)),
        set(l(vs2), Rvalue::Clone(l(vs))),
        Stmt::Drop(l(vs)),
        set(l(h), Rvalue::Struct(1, vec![cp(v), cp(np)])),
        set(l(h2), Rvalue::Clone(l(h))),
        Stmt::Drop(l(h)),
    ]);
    body.extend(print_fmt(
        t,
        vec![
            val(cp(vs2), list(vec2.clone())),
            lit(" "),
            val(cp(h2), Ty::Adt(1)),
        ],
    ));
    body.extend([Stmt::Drop(l(h2)), Stmt::Drop(l(vs2)), Stmt::Drop(l(xs))]);
    // C strings: ptr[u8] -> str, null -> "", Str arg to a void function
    body.extend([
        set(l(cstr), call(4, vec![])),
        set(l(s), bi(Builtin::PtrToStr, vec![cp(cstr)], Ty::Str)),
        print(cp(s)),
        Stmt::Drop(l(s)),
        set(l(cstr), call(5, vec![])),
        set(l(s), bi(Builtin::PtrToStr, vec![cp(cstr)], Ty::Str)),
        print(cp(s)),
        Stmt::Drop(l(s)),
        Stmt::Eval(call(6, vec![cs("Dũng")])),
        set(l(n), call(7, vec![])),
    ]);
    body.extend(print_fmt(t, vec![val(cp(n), U64)]));
    let main = f.done("main", Ty::Unit, body);
    let mut prg = prog(
        vec![c_struct("Vec2", &[("x", F32), ("y", F32)]), holder],
        vec![
            main,
            c_fn("vec2_scale", &[r(vec2.clone()), F32], Ty::Unit),
            c_fn("vec2_tag", &[Ty::Adt(0)], I32),
            c_fn("sum_ints", &[ptr(I32), I32], I32),
            c_fn("greet", &[], u8p.clone()),
            c_fn("no_str", &[], u8p),
            c_fn("remember", &[Ty::Str], Ty::Unit),
            c_fn("remembered", &[], U64),
        ],
    );
    prg.c_headers = vec!["dg_ffi_test.h".into()];
    let o = run("ffi_struct_ref", &prg);
    assert_eq!(o.code, 0, "stderr: {}", o.stderr);
    let lines: Vec<&str> = o.stdout.lines().collect();
    assert_eq!(lines.len(), 7, "{}", o.stdout);
    assert_eq!(lines[0], "Vec2(x=2.0, y=4.0) 7 20 [10, 99, 30] false");
    assert_eq!(lines[1], "139 ptr(null) true");
    let hex = lines[2]
        .strip_prefix("ptr(0x")
        .and_then(|s| s.strip_suffix(')'))
        .unwrap_or_else(|| panic!("ptr display: {}", lines[2]));
    assert!(
        !hex.is_empty() && hex.chars().all(|c| matches!(c, '0'..='9' | 'a'..='f')),
        "{hex}"
    );
    assert_eq!(
        lines[3],
        "[Vec2(x=2.0, y=4.0), Vec2(x=5.0, y=6.5)] Holder(v=Vec2(x=5.0, y=6.5), p=ptr(null))"
    );
    assert_eq!(&lines[4..], ["chào", "", "5"]);
}

#[test]
fn ffi_null_read_panics() {
    let mut f = F::default();
    let (p, x) = (f.var("p", ptr(I32)), f.var("x", I32));
    let main = f.done(
        "main",
        Ty::Unit,
        vec![
            print(cs("trước")),
            set(l(p), Rvalue::Zero(ptr(I32))),
            set(l(x), bi(Builtin::PtrRead, vec![cp(p)], I32)),
            print(cs("sau")),
        ],
    );
    panics(
        "ffi_null_read",
        &prog(vec![], vec![main]),
        "trước\n",
        "con trỏ null",
    );
}

// ---------------------------------------------------------------- phase 4: closures, threads

fn fnty(ps: Vec<Ty>, ret: Ty) -> Ty {
    Ty::Fn(ps, Box::new(ret))
}
fn deref(i: usize) -> Place {
    Place::Deref(Box::new(l(i)))
}
fn field(p: Place, n: usize) -> Place {
    Place::Field(Box::new(p), n)
}
fn jh(t: Ty) -> Ty {
    Ty::JoinHandle(Box::new(t))
}
/// `loop { if i >= n: break; <body>; i += 1 }` (c: bool scratch local).
fn count_loop(i: usize, c: usize, n: i128, mut body: Vec<Stmt>) -> Stmt {
    let mut v = vec![
        set(l(c), bin(BinOp::Ge, cp(i), ci(n))),
        if_(c, vec![Stmt::Break], vec![]),
    ];
    v.append(&mut body);
    v.push(set(l(i), bin(BinOp::Add, cp(i), ci(1))));
    Stmt::Loop(v)
}

/// Closures with captures, a HOF passing one on, a capture-less function as a closure.
fn closures_prog() -> Program {
    let fi = fnty(vec![INT], INT);
    let mut f = F::default();
    let (k, s, rk, rs, c, res, t, d, u) = (
        f.var("k", INT),
        f.var("s", Ty::Str),
        f.var("rk", r(INT)),
        f.var("rs", r(Ty::Str)),
        f.var("c", fi.clone()),
        f.var("r", INT),
        f.var("t", Ty::Str),
        f.var("d", fi.clone()),
        f.var("u", fnty(vec![], Ty::Unit)),
    );
    let mut body = vec![
        set(l(k), Rvalue::Use(ci(10))),
        set(l(s), Rvalue::Format(vec![lit("ab"), lit("c")])),
        set(l(rk), Rvalue::Ref(l(k))),
        set(l(rs), Rvalue::Ref(l(s))),
        set(l(c), Rvalue::Closure(3, vec![cp(rk), cp(rs)])),
        set(l(res), call(2, vec![cp(c), ci(1)])),
    ];
    body.extend(print_fmt(t, vec![val(cp(res), INT)]));
    body.extend([
        set(l(d), Rvalue::Closure(4, vec![])),
        set(l(res), call(1, vec![cp(d), ci(5)])),
    ]);
    body.extend(print_fmt(t, vec![val(cp(res), INT)]));
    body.extend([
        set(l(u), Rvalue::Closure(5, vec![cp(rs)])),
        Stmt::Eval(Rvalue::CallFn(cp(u), vec![])),
        set(l(res), call(4, vec![ci(7)])),
    ]);
    body.extend(print_fmt(t, vec![val(cp(res), INT)]));
    body.push(Stmt::Drop(l(s)));
    let main = f.done("main", Ty::Unit, body);

    let mut f = F::default();
    let (g, x, t) = (f.param("f", fi.clone()), f.param("x", INT), f.var("t", INT));
    let apply_twice = f.done(
        "apply_twice",
        INT,
        vec![
            set(l(t), Rvalue::CallFn(cp(g), vec![cp(x)])),
            set(l(t), Rvalue::CallFn(cp(g), vec![cp(t)])),
            Stmt::Return(Some(cp(t))),
        ],
    );
    let mut f = F::default();
    let (g, x, t) = (f.param("f", fi.clone()), f.param("x", INT), f.var("t", INT));
    let pass_on = f.done(
        "pass_on",
        INT,
        vec![
            set(l(t), call(1, vec![cp(g), cp(x)])),
            Stmt::Return(Some(cp(t))),
        ],
    );
    let mut f = F::default();
    let x = f.param("x", INT);
    let (k, s, n, t) = (
        f.cap("k", INT),
        f.cap("s", Ty::Str),
        f.var("n", INT),
        f.var("t", INT),
    );
    let lam0 = f.done(
        "main.lambda0",
        INT,
        vec![
            set(
                l(n),
                bi(Builtin::StrLen, vec![Operand::Copy(deref(s))], INT),
            ),
            set(l(t), bin(BinOp::Mul, cp(x), Operand::Copy(deref(k)))),
            set(l(t), bin(BinOp::Add, cp(t), cp(n))),
            Stmt::Return(Some(cp(t))),
        ],
    );
    let mut f = F::default();
    let (x, t) = (f.param("x", INT), f.var("t", INT));
    let double = f.done(
        "double",
        INT,
        vec![
            set(l(t), bin(BinOp::Mul, cp(x), ci(2))),
            Stmt::Return(Some(cp(t))),
        ],
    );
    let mut f = F::default();
    let s = f.cap("s", Ty::Str);
    let lam1 = f.done(
        "main.lambda1",
        Ty::Unit,
        vec![print(Operand::Copy(deref(s)))],
    );
    prog(vec![], vec![main, apply_twice, pass_on, lam0, double, lam1])
}

#[test]
fn closures_and_hof() {
    ok("closures", &closures_prog(), "133\n20\nabc\n14\n");
}

#[test]
fn thread_scope_join_sum_and_list_slice() {
    let li = list(INT);
    let mut f = F::default();
    let (xs, left, right, rxs, rl, rr, body, total, t) = (
        f.var("xs", li.clone()),
        f.var("left", li.clone()),
        f.var("right", li.clone()),
        f.var("rxs", r(li.clone())),
        f.var("rl", r(li.clone())),
        f.var("rr", r(li.clone())),
        f.var("body", fnty(vec![Ty::Scope], INT)),
        f.var("total", INT),
        f.var("t", Ty::Str),
    );
    let mut b = vec![
        set(l(xs), Rvalue::List(INT, (1..=10).map(ci).collect())),
        set(l(rxs), Rvalue::Ref(l(xs))),
        set(
            l(left),
            bi(Builtin::ListSlice, vec![cp(rxs), ci(0), ci(5)], li.clone()),
        ),
        set(
            l(right),
            bi(Builtin::ListSlice, vec![cp(rxs), ci(5), ci(10)], li.clone()),
        ),
        set(l(rl), Rvalue::Ref(l(left))),
        set(l(rr), Rvalue::Ref(l(right))),
        set(l(body), Rvalue::Closure(2, vec![cp(rl), cp(rr)])),
        set(l(total), bi(Builtin::ThreadScope, vec![cp(body)], INT)),
    ];
    b.extend(print_fmt(t, vec![val(cp(total), INT)]));
    b.extend(print_fmt(t, vec![val(cp(left), li.clone())]));
    b.extend([Stmt::Drop(l(xs)), Stmt::Drop(l(left)), Stmt::Drop(l(right))]);
    let main = f.done("main", Ty::Unit, b);

    // 1: sum(xs: &list[int]) -> int
    let mut f = F::default();
    let (xs, i, n, acc, c) = (
        f.param("xs", r(li.clone())),
        f.var("i", INT),
        f.var("n", INT),
        f.var("acc", INT),
        f.var("c", Ty::Bool),
    );
    let elem = Place::Index(Box::new(deref(xs)), Box::new(cp(i)));
    let mut b = vec![set(l(n), bi(Builtin::ListLen, vec![cp(xs)], INT))];
    b.push(Stmt::Loop(vec![
        set(l(c), bin(BinOp::Ge, cp(i), cp(n))),
        if_(c, vec![Stmt::Break], vec![]),
        set(l(acc), bin(BinOp::Add, cp(acc), Operand::Copy(elem))),
        set(l(i), bin(BinOp::Add, cp(i), ci(1))),
    ]));
    b.push(Stmt::Return(Some(cp(acc))));
    let sum = f.done("sum", INT, b);

    // 2: scope body
    let mut f = F::default();
    let s = f.param("s", Ty::Scope);
    let (left, right) = (f.cap("left", li.clone()), f.cap("right", li.clone()));
    let (fa, ha, hb, hc, rh, rhs, x, y, m) = (
        f.var("fa", fnty(vec![], INT)),
        f.var("ha", jh(INT)),
        f.var("hb", jh(INT)),
        f.var("hc", jh(Ty::Str)),
        f.var("rh", r(jh(INT))),
        f.var("rhs", r(jh(Ty::Str))),
        f.var("x", INT),
        f.var("y", INT),
        f.var("m", Ty::Str),
    );
    let (fc, fu) = (
        f.var("fc", fnty(vec![], Ty::Str)),
        f.var("fu", fnty(vec![], Ty::Unit)),
    );
    let spawn = |fun: usize, t: Ty| bi(Builtin::ScopeSpawn, vec![cp(s), cp(fun)], jh(t));
    let join = |h: usize, t: Ty| bi(Builtin::JoinWait, vec![cp(h)], t);
    let body = f.done(
        "main.lambda0",
        INT,
        vec![
            set(l(fa), Rvalue::Closure(3, vec![cp(left)])),
            set(l(ha), spawn(fa, INT)),
            set(l(fa), Rvalue::Closure(3, vec![cp(right)])),
            set(l(hb), spawn(fa, INT)),
            set(l(fc), Rvalue::Closure(4, vec![])),
            set(l(hc), spawn(fc, Ty::Str)),
            set(l(fu), Rvalue::Closure(5, vec![])),
            Stmt::Eval(spawn(fu, Ty::Unit)),
            set(l(rh), Rvalue::Ref(l(ha))),
            set(l(x), join(rh, INT)),
            set(l(rh), Rvalue::Ref(l(hb))),
            set(l(y), join(rh, INT)),
            set(l(rhs), Rvalue::Ref(l(hc))),
            set(l(m), join(rhs, Ty::Str)),
            print(cp(m)),
            Stmt::Drop(l(m)),
            set(l(m), join(rhs, Ty::Str)), // joining again returns another clone
            print(cp(m)),
            Stmt::Drop(l(m)),
            Stmt::Drop(l(ha)),
            set(l(x), bin(BinOp::Add, cp(x), cp(y))),
            Stmt::Return(Some(cp(x))),
        ],
    );
    // 3: fn(): sum(xs)
    let mut f = F::default();
    let (xs, t) = (f.cap("xs", li.clone()), f.var("t", INT));
    let lam1 = f.done(
        "main.lambda1",
        INT,
        vec![set(l(t), call(1, vec![cp(xs)])), Stmt::Return(Some(cp(t)))],
    );
    // 4: fn(): "từ thread" (heap str result)
    let mut f = F::default();
    let m = f.var("m", Ty::Str);
    let lam2 = f.done(
        "main.lambda2",
        Ty::Str,
        vec![
            set(l(m), Rvalue::Format(vec![lit("từ "), lit("thread")])),
            Stmt::Return(Some(cp(m))),
        ],
    );
    // 5: fn(): unit, allocates and frees in the thread
    let mut f = F::default();
    let m = f.var("m", Ty::Str);
    let lam3 = f.done(
        "main.lambda3",
        Ty::Unit,
        vec![
            set(l(m), Rvalue::Format(vec![lit("x"), val(ci(1), INT)])),
            Stmt::Drop(l(m)),
        ],
    );
    ok(
        "thread_scope",
        &prog(vec![], vec![main, sum, body, lam1, lam2, lam3]),
        "từ thread\ntừ thread\n55\n[1, 2, 3, 4, 5]\n",
    );
}

/// Producer thread sends 5 strs, the scope body receives them; then try_recv None / Some.
fn channel_prog() -> Program {
    let tx = Ty::Sender(Box::new(Ty::Str));
    let rx = Ty::Receiver(Box::new(Ty::Str));
    let tup = TypeDef {
        c_name: None,
        c_union: false,
        name: "(thread.Sender[str], thread.Receiver[str])".into(),
        kind: TypeDefKind::Struct {
            fields: vec![("0".into(), tx.clone()), ("1".into(), rx.clone())],
            is_tuple: true,
        },
    };
    let (ch_t, opt) = (Ty::Adt(0), Ty::Adt(1));
    let mut f = F::default();
    let (ch, body, tr, t, rtx, rrx, rch, x, tx2) = (
        f.var("ch", ch_t.clone()),
        f.var("body", fnty(vec![Ty::Scope], Ty::Unit)),
        f.var("tr", opt.clone()),
        f.var("t", Ty::Str),
        f.var("rtx", r(tx.clone())),
        f.var("rrx", r(rx.clone())),
        f.var("rch", r(ch_t.clone())),
        f.var("x", Ty::Str),
        f.var("tx2", tx.clone()),
    );
    let try_recv = || {
        set(
            l(tr),
            bi(Builtin::ChannelTryRecv, vec![cp(rrx)], opt.clone()),
        )
    };
    let send = |o: Operand| Stmt::Eval(bi(Builtin::ChannelSend, vec![cp(rtx), o], Ty::Unit));
    let mut b = vec![
        set(l(ch), bi(Builtin::ChannelNew, vec![], ch_t.clone())),
        set(l(rch), Rvalue::Ref(l(ch))),
        set(l(body), Rvalue::Closure(1, vec![cp(rch)])),
        Stmt::Eval(bi(Builtin::ThreadScope, vec![cp(body)], Ty::Unit)),
        set(l(rrx), Rvalue::Ref(field(l(ch), 1))),
        try_recv(),
    ];
    b.extend(print_fmt(t, vec![val(cp(tr), opt.clone())]));
    b.extend([
        Stmt::Drop(l(tr)),
        set(l(tx2), Rvalue::Clone(field(l(ch), 0))),
        set(l(rtx), Rvalue::Ref(l(tx2))),
        send(cs("x")),
        Stmt::Drop(l(tx2)),
        try_recv(),
    ]);
    b.extend(print_fmt(t, vec![val(cp(tr), opt.clone())]));
    b.extend([
        Stmt::Drop(l(tr)),
        set(l(rtx), Rvalue::Ref(field(l(ch), 0))),
        set(l(x), Rvalue::Format(vec![lit("còn "), lit("lại")])),
        send(cp(x)), // left in the channel: freed when the last end is dropped
        set(l(x), Rvalue::Zero(Ty::Str)),
        Stmt::Drop(l(ch)),
    ]);
    let main = f.done("main", Ty::Unit, b);

    let mut f = F::default();
    let s = f.param("s", Ty::Scope);
    let ch = f.cap("ch", ch_t.clone());
    let (g, i, c, m, rrx) = (
        f.var("f", fnty(vec![], Ty::Unit)),
        f.var("i", INT),
        f.var("c", Ty::Bool),
        f.var("m", Ty::Str),
        f.var("rrx", r(rx.clone())),
    );
    let body = f.done(
        "main.lambda0",
        Ty::Unit,
        vec![
            set(l(g), Rvalue::Closure(2, vec![cp(ch)])),
            Stmt::Eval(bi(Builtin::ScopeSpawn, vec![cp(s), cp(g)], jh(Ty::Unit))),
            set(l(rrx), Rvalue::Ref(field(deref(ch), 1))),
            count_loop(
                i,
                c,
                5,
                vec![
                    set(l(m), bi(Builtin::ChannelRecv, vec![cp(rrx)], Ty::Str)),
                    print(cp(m)),
                    Stmt::Drop(l(m)),
                ],
            ),
        ],
    );
    let mut f = F::default();
    let ch = f.cap("ch", ch_t.clone());
    let (i, c, m, rtx) = (
        f.var("i", INT),
        f.var("c", Ty::Bool),
        f.var("m", Ty::Str),
        f.var("rtx", r(tx.clone())),
    );
    let producer = f.done(
        "main.lambda1",
        Ty::Unit,
        vec![
            set(l(rtx), Rvalue::Ref(field(deref(ch), 0))),
            count_loop(
                i,
                c,
                5,
                vec![
                    set(l(m), Rvalue::Format(vec![lit("msg "), val(cp(i), INT)])),
                    Stmt::Eval(bi(Builtin::ChannelSend, vec![cp(rtx), cp(m)], Ty::Unit)),
                    set(l(m), Rvalue::Zero(Ty::Str)),
                ],
            ),
        ],
    );
    prog(
        vec![tup, option_of(Ty::Str, "Option[str]")],
        vec![main, body, producer],
    )
}

#[test]
fn channel_across_threads() {
    ok(
        "channel",
        &channel_prog(),
        "msg 0\nmsg 1\nmsg 2\nmsg 3\nmsg 4\nNone\nSome(\"x\")\n",
    );
}

#[test]
fn thread_panic_exits_101() {
    let mut f = F::default();
    let body = f.var("body", fnty(vec![Ty::Scope], Ty::Unit));
    let main = f.done(
        "main",
        Ty::Unit,
        vec![
            print(cs("start")),
            set(l(body), Rvalue::Closure(1, vec![])),
            Stmt::Eval(bi(Builtin::ThreadScope, vec![cp(body)], Ty::Unit)),
            print(cs("never")),
        ],
    );
    let mut f = F::default();
    let (s, g) = (f.param("s", Ty::Scope), f.var("f", fnty(vec![], Ty::Unit)));
    let lam0 = f.done(
        "main.lambda0",
        Ty::Unit,
        vec![
            set(l(g), Rvalue::Closure(2, vec![])),
            Stmt::Eval(bi(Builtin::ScopeSpawn, vec![cp(s), cp(g)], jh(Ty::Unit))),
        ],
    );
    let lam1 = F::default().done(
        "main.lambda1",
        Ty::Unit,
        vec![Stmt::Eval(bi(Builtin::Panic, vec![cs("boom")], Ty::Never))],
    );
    panics(
        "thread_panic",
        &prog(vec![], vec![main, lam0, lam1]),
        "start\n",
        "boom",
    );
}

#[test]
fn list_slice_bounds() {
    let ls = list(Ty::Str);
    let mut f = F::default();
    let (xs, rx, ys, t) = (
        f.var("xs", ls.clone()),
        f.var("rx", r(ls.clone())),
        f.var("ys", ls.clone()),
        f.var("t", Ty::Str),
    );
    let slice = |a, b| {
        set(
            l(ys),
            bi(Builtin::ListSlice, vec![cp(rx), ci(a), ci(b)], ls.clone()),
        )
    };
    let mut b = vec![
        set(
            l(xs),
            Rvalue::List(Ty::Str, vec![cs("a"), cs("b"), cs("c")]),
        ),
        set(l(rx), Rvalue::Ref(l(xs))),
        slice(1, 3),
    ];
    b.extend(print_fmt(t, vec![val(cp(ys), ls.clone())]));
    b.extend([Stmt::Drop(l(ys)), slice(2, 2)]);
    b.extend(print_fmt(t, vec![val(cp(ys), ls.clone())]));
    b.extend([Stmt::Drop(l(ys)), slice(2, 5)]);
    panics(
        "list_slice",
        &prog(vec![], vec![f.done("main", Ty::Unit, b)]),
        "[\"b\", \"c\"]\n[]\n",
        "chỉ số ngoài phạm vi: 5 (độ dài 3)",
    );
}

/// 4 threads clone/drop one heap str 200k times each (atomic refcount; leak check must be clean).
fn str_stress_prog() -> Program {
    let mut f = F::default();
    let (s, rs, body) = (
        f.var("s", Ty::Str),
        f.var("rs", r(Ty::Str)),
        f.var("body", fnty(vec![Ty::Scope], Ty::Unit)),
    );
    let main = f.done(
        "main",
        Ty::Unit,
        vec![
            set(l(s), Rvalue::Format(vec![lit("chia "), lit("sẻ")])),
            set(l(rs), Rvalue::Ref(l(s))),
            set(l(body), Rvalue::Closure(1, vec![cp(rs)])),
            Stmt::Eval(bi(Builtin::ThreadScope, vec![cp(body)], Ty::Unit)),
            print(cp(s)),
            Stmt::Drop(l(s)),
        ],
    );
    let mut f = F::default();
    let sc = f.param("sc", Ty::Scope);
    let s = f.cap("s", Ty::Str);
    let g = f.var("f", fnty(vec![], Ty::Unit));
    let mut b = vec![set(l(g), Rvalue::Closure(2, vec![cp(s)]))];
    for _ in 0..4 {
        b.push(Stmt::Eval(bi(
            Builtin::ScopeSpawn,
            vec![cp(sc), cp(g)],
            jh(Ty::Unit),
        )));
    }
    let lam0 = f.done("main.lambda0", Ty::Unit, b);
    let mut f = F::default();
    let s = f.cap("s", Ty::Str);
    let (i, c, x) = (f.var("i", INT), f.var("c", Ty::Bool), f.var("x", Ty::Str));
    let lam1 = f.done(
        "main.lambda1",
        Ty::Unit,
        vec![count_loop(
            i,
            c,
            200_000,
            vec![set(l(x), Rvalue::Clone(deref(s))), Stmt::Drop(l(x))],
        )],
    );
    prog(vec![], vec![main, lam0, lam1])
}

#[test]
fn str_shared_across_threads() {
    ok("str_stress", &str_stress_prog(), "chia sẻ\n");
}

#[test]
fn test_mode_main_dispatch() {
    let ta = F::default().done("t_a", Ty::Unit, vec![print(cs("A"))]);
    let tb = F::default().done(
        "t_b",
        Ty::Unit,
        vec![Stmt::Eval(bi(
            Builtin::Panic,
            vec![cs("assert thất bại")],
            Ty::Never,
        ))],
    );
    let mut p = prog(vec![], vec![ta, tb]);
    p.tests = vec![("a".into(), 0), ("b".into(), 1)];
    let exe = build("test_mode", &p, None);
    let o = exec(&exe, &["0"], None);
    assert_eq!((o.code, o.stdout.as_str()), (0, "A\n"), "{}", o.stderr);
    let o = exec(&exe, &["1"], None);
    assert_eq!(
        (o.code, o.stderr.as_str()),
        (101, "panic: assert thất bại\n")
    );
    for args in [&["2"][..], &[], &["x"], &["-1"], &["0x"]] {
        let o = exec(&exe, args, None);
        assert_eq!(o.code, 2, "args {args:?}");
        assert_eq!(o.stdout, "");
    }
}

/// Thread program built for x86_64-linux-musl and run under WSL; closure program built for
/// wasm32-wasi (no thread runtime pulled in). Skipped without zig / WSL.
#[test]
fn cross_targets() {
    if !compiler().0.to_string_lossy().contains("zig") {
        eprintln!("skip: no zig toolchain");
        return;
    }
    assert!(!dg_cgen::emit_c(&closures_prog()).contains("#define DG_THREADS"));
    build("closures_wasm", &closures_prog(), Some("wasm32-wasi"));
    let exe = build("channel_musl", &channel_prog(), Some("x86_64-linux-musl"));
    let wsl = std::env::var_os("DG_TEST_WSL").is_some()
        && Command::new("wsl.exe")
            .args(["-e", "true"])
            .output()
            .is_ok_and(|o| o.status.success());
    let runs_here = cfg!(all(target_os = "linux", target_arch = "x86_64"));
    if !wsl && !runs_here {
        eprintln!("SKIPPED: running the Linux program needs WSL");
        return;
    }
    let through: Option<&[&str]> = (!runs_here).then_some(&["wsl.exe", "-e"]);
    let o = exec(&exe, &[], through);
    assert_eq!(o.code, 0, "stderr: {}", o.stderr);
    assert_eq!(
        o.stdout,
        "msg 0\nmsg 1\nmsg 2\nmsg 3\nmsg 4\nNone\nSome(\"x\")\n"
    );
    let exe = build(
        "str_stress_musl",
        &str_stress_prog(),
        Some("x86_64-linux-musl"),
    );
    let o = exec(&exe, &[], through);
    assert_eq!(
        (o.code, o.stdout.as_str()),
        (0, "chia sẻ\n"),
        "{}",
        o.stderr
    );
}

// ---------------------------------------------------------------- phase 3 completion

const ARR_H: &str = r#"#pragma once
#include <stdint.h>
typedef struct Person { char name[8]; int ids[3]; int age; } Person;
typedef union Num { int i; float f; } Num;
typedef int (*binop_fn)(int, int);
static inline int apply(binop_fn f, int a, int b) { return f(a, b); }
static char shared_buf[64];
static inline char* get_buf(void) { return shared_buf; }
typedef void (*each_fn)(int);
static inline void each(each_fn f, int n) { for (int i = 0; i < n; i++) f(i * 10); }
"#;

fn arr_header() {
    static ONCE: std::sync::Once = std::sync::Once::new();
    ONCE.call_once(|| {
        let dir = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join("cgen");
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("dg_arr_test.h"), ARR_H).unwrap();
    });
}
const U8: Ty = Ty::Int(IntTy::U8);
fn arr(t: Ty, n: u32) -> Ty {
    Ty::Array(Box::new(t), n)
}
fn cu8(v: i128) -> Operand {
    Operand::Const(Const::Int(v, IntTy::U8))
}
fn cu64(v: i128) -> Operand {
    Operand::Const(Const::Int(v, IntTy::U64))
}
fn idx(p: Place, i: i128) -> Place {
    Place::Index(Box::new(p), Box::new(ci(i)))
}
fn person() -> TypeDef {
    c_struct(
        "Person",
        &[("name", arr(U8, 8)), ("ids", arr(I32, 3)), ("age", I32)],
    )
}

#[test]
fn ffi_array_field() {
    arr_header();
    let (a8, a3) = (arr(U8, 8), arr(I32, 3));
    let mut f = F::default();
    let (p, a, ra, s, t, x, ids, p2) = (
        f.var("p", Ty::Adt(0)),
        f.var("a", a8.clone()),
        f.var("ra", r(a8.clone())),
        f.var("s", Ty::Str),
        f.var("t", Ty::Str),
        f.var("x", I32),
        f.var("ids", a3.clone()),
        f.var("p2", Ty::Adt(0)),
    );
    let hi = [72, 105, 0, 0, 0, 0, 0, 0].map(cu8).to_vec();
    let bad = [0xff, 0x41, 0, 0x42, 0, 0, 0, 0].map(cu8).to_vec();
    let mut body = vec![
        set(l(p), Rvalue::Zero(Ty::Adt(0))),
        set(l(a), Rvalue::Array(U8, hi)),
        set(field(l(p), 0), Rvalue::Use(cp(a))),
        set(idx(field(l(p), 0), 2), Rvalue::Use(cu8(110))), // "Hin"
        set(l(ra), Rvalue::Ref(field(l(p), 0))),
        set(l(s), bi(Builtin::ArrayToStr, vec![cp(ra)], Ty::Str)),
        print(cp(s)),
        Stmt::Drop(l(s)),
        set(l(ids), Rvalue::Array(I32, vec![ci32(1), ci32(2), ci32(3)])),
        set(field(l(p), 1), Rvalue::Use(cp(ids))),
        set(l(x), Rvalue::Use(Operand::Copy(idx(field(l(p), 1), 1)))),
        // C struct literal with array fields
        set(l(p2), Rvalue::Struct(0, vec![cp(a), cp(ids), ci32(9)])),
        // invalid UTF-8 -> U+FFFD, stops at the first NUL
        set(l(a), Rvalue::Array(U8, bad)),
        set(l(ra), Rvalue::Ref(l(a))),
        set(l(s), bi(Builtin::ArrayToStr, vec![cp(ra)], Ty::Str)),
        print(cp(s)),
        Stmt::Drop(l(s)),
    ];
    body.extend(print_fmt(
        t,
        vec![val(cp(p), Ty::Adt(0)), lit(" "), val(cp(x), I32)],
    ));
    body.extend(print_fmt(
        t,
        vec![val(cp(p2), Ty::Adt(0)), lit(" "), val(cp(ids), a3)],
    ));
    let main = f.done("main", Ty::Unit, body);
    let mut prg = prog(vec![person()], vec![main]);
    prg.c_headers = vec!["dg_arr_test.h".into()];
    ok(
        "ffi_array_field",
        &prg,
        "Hin\n\u{FFFD}A\n\
         Person(name=[72, 105, 110, 0, 0, 0, 0, 0], ids=[1, 2, 3], age=0) 2\n\
         Person(name=[72, 105, 0, 0, 0, 0, 0, 0], ids=[1, 2, 3], age=9) [1, 2, 3]\n",
    );
}

#[test]
fn array_index_out_of_bounds_panics() {
    let a = arr(INT, 4);
    let mut f = F::default();
    let (v, i, x) = (f.var("v", a.clone()), f.var("i", INT), f.var("x", INT));
    let at = Place::Index(Box::new(l(v)), Box::new(cp(i)));
    let main = f.done(
        "main",
        Ty::Unit,
        vec![
            set(l(v), Rvalue::Zero(a)),
            set(l(i), Rvalue::Use(ci(4))),
            print(cs("trước")),
            set(l(x), Rvalue::Use(Operand::Copy(at))),
            print(cs("sau")),
        ],
    );
    panics(
        "array_oob",
        &prog(vec![], vec![main]),
        "trước\n",
        "chỉ số ngoài phạm vi: 4 (độ dài 4)",
    );
}

#[test]
fn ffi_union() {
    arr_header();
    let num = TypeDef {
        c_union: true,
        ..c_struct("Num", &[("i", I32), ("f", F32)])
    };
    let mut f = F::default();
    let (n, x, t) = (f.var("n", Ty::Adt(0)), f.var("x", I32), f.var("t", Ty::Str));
    let mut body = vec![
        set(l(n), Rvalue::Zero(Ty::Adt(0))),
        set(field(l(n), 1), Rvalue::Use(cf32(1.0))),
        set(l(x), Rvalue::Use(Operand::Copy(field(l(n), 0)))),
    ];
    body.extend(print_fmt(
        t,
        vec![val(cp(n), Ty::Adt(0)), lit(" "), val(cp(x), I32)],
    ));
    let main = f.done("main", Ty::Unit, body);
    let mut prg = prog(vec![num], vec![main]);
    prg.c_headers = vec!["dg_arr_test.h".into()];
    ok("ffi_union", &prg, "Num(..) 1065353216\n");
}

#[test]
fn ffi_varargs_snprintf() {
    arr_header();
    let u8p = ptr(U8);
    let mut f = F::default();
    let (b, n, s, i, c) = (
        f.var("b", u8p.clone()),
        f.var("n", I32),
        f.var("s", Ty::Str),
        f.var("i", INT),
        f.var("c", Ty::Bool),
    );
    let mut snprintf = c_fn("snprintf", &[u8p.clone(), U64, Ty::Str], I32);
    snprintf.c_varargs = true;
    let main = f.done(
        "main",
        Ty::Unit,
        vec![
            set(l(b), call(1, vec![])),
            set(
                l(n),
                call(
                    2,
                    vec![
                        cp(b),
                        cu64(64),
                        cs("%d|%.1f|%s|%d"),
                        ci32(42),
                        cf(3.5),
                        cs("xin"),
                        Operand::Const(Const::Bool(true)),
                    ],
                ),
            ),
            set(l(s), bi(Builtin::PtrToStr, vec![cp(b)], Ty::Str)),
            print(cp(s)),
            Stmt::Drop(l(s)),
            // leak check: the temporary NUL copies of str args are freed
            Stmt::Loop(vec![
                set(l(c), bin(BinOp::Ge, cp(i), ci(500))),
                if_(c, vec![Stmt::Break], vec![]),
                set(l(n), call(2, vec![cp(b), cu64(64), cs("%s"), cs("x")])),
                set(l(i), bin(BinOp::Add, cp(i), ci(1))),
            ]),
        ],
    );
    let mut prg = prog(vec![], vec![main, c_fn("get_buf", &[], u8p), snprintf]);
    prg.c_headers = vec!["dg_arr_test.h".into(), "stdio.h".into()];
    ok("ffi_varargs", &prg, "42|3.5|xin|1\n");
}

#[test]
fn ffi_callbacks_qsort_and_apply() {
    arr_header();
    let u8p = ptr(U8);
    let cmpty = Ty::CFn(vec![u8p.clone(), u8p.clone()], Box::new(I32));
    let addty = Ty::CFn(vec![I32, I32], Box::new(I32));
    // funcs: 0 main, 1 qsort, 2 apply, 3 cmp, 4 add
    let mut c = F::default();
    let (a, b) = (c.param("a", u8p.clone()), c.param("b", u8p.clone()));
    let (pa, pb, x, y, k) = (
        c.var("pa", ptr(I32)),
        c.var("pb", ptr(I32)),
        c.var("x", I32),
        c.var("y", I32),
        c.var("k", Ty::Bool),
    );
    let cmp = c.done(
        "cmp",
        I32,
        vec![
            set(l(pa), Rvalue::Cast(cp(a), ptr(I32))),
            set(l(pb), Rvalue::Cast(cp(b), ptr(I32))),
            set(l(x), bi(Builtin::PtrRead, vec![cp(pa)], I32)),
            set(l(y), bi(Builtin::PtrRead, vec![cp(pb)], I32)),
            set(l(k), bin(BinOp::Lt, cp(x), cp(y))),
            if_(k, vec![Stmt::Return(Some(ci32(-1)))], vec![]),
            set(l(k), bin(BinOp::Gt, cp(x), cp(y))),
            if_(k, vec![Stmt::Return(Some(ci32(1)))], vec![]),
            Stmt::Return(Some(ci32(0))),
        ],
    );
    let mut ad = F::default();
    let (p, q) = (ad.param("p", I32), ad.param("q", I32));
    let sum = ad.var("r", I32);
    let add = ad.done(
        "add",
        I32,
        vec![
            set(l(sum), bin(BinOp::Add, cp(p), cp(q))),
            Stmt::Return(Some(cp(sum))),
        ],
    );
    let mut f = F::default();
    let (xs, rxs, bp, bu, cb, ab, n, t) = (
        f.var("xs", list(I32)),
        f.var("rxs", r(list(I32))),
        f.var("bp", ptr(I32)),
        f.var("bu", u8p.clone()),
        f.var("cb", cmpty.clone()),
        f.var("ab", addty.clone()),
        f.var("n", I32),
        f.var("t", Ty::Str),
    );
    let mut body = vec![
        set(
            l(xs),
            Rvalue::List(I32, vec![ci32(5), ci32(3), ci32(9), ci32(1)]),
        ),
        set(l(rxs), Rvalue::Ref(l(xs))),
        set(l(bp), bi(Builtin::ListAsPtr, vec![cp(rxs)], ptr(I32))),
        set(l(bu), Rvalue::Cast(cp(bp), u8p.clone())),
        set(l(cb), Rvalue::CFnPtr(3)),
        Stmt::Eval(call(1, vec![cp(bu), cu64(4), cu64(4), cp(cb)])),
        set(l(ab), Rvalue::CFnPtr(4)),
        set(l(n), call(2, vec![cp(ab), ci32(3), ci32(4)])),
    ];
    body.extend(print_fmt(
        t,
        vec![val(cp(xs), list(I32)), lit(" "), val(cp(n), I32)],
    ));
    body.push(Stmt::Drop(l(xs)));
    let main = f.done("main", Ty::Unit, body);
    let mut prg = prog(
        vec![],
        vec![
            main,
            c_fn("qsort", &[u8p.clone(), U64, U64, cmpty], Ty::Unit),
            c_fn("apply", &[addty, I32, I32], I32),
            cmp,
            add,
        ],
    );
    prg.c_headers = vec!["dg_arr_test.h".into(), "stdlib.h".into()];
    ok("ffi_callbacks", &prg, "[1, 3, 5, 9] 7\n");
}

/// A panic in a C callback does not exit inside C: the wrapper returns 0 to `qsort`, and the panic is
/// re-raised (same message, exit 101) when `qsort` returns to Dungeon, so the print after it never runs.
#[test]
fn ffi_callback_panic_reraised_after_c_returns() {
    arr_header();
    let u8p = ptr(U8);
    let cmpty = Ty::CFn(vec![u8p.clone(), u8p.clone()], Box::new(I32));
    // funcs: 0 main, 1 qsort, 2 cmp
    let mut c = F::default();
    let (a, b) = (c.param("a", u8p.clone()), c.param("b", u8p.clone()));
    let (pa, pb, x, y, k) = (
        c.var("pa", ptr(I32)),
        c.var("pb", ptr(I32)),
        c.var("x", I32),
        c.var("y", I32),
        c.var("k", Ty::Bool),
    );
    let cmp = c.done(
        "cmp",
        I32,
        vec![
            set(l(pa), Rvalue::Cast(cp(a), ptr(I32))),
            set(l(pb), Rvalue::Cast(cp(b), ptr(I32))),
            set(l(x), bi(Builtin::PtrRead, vec![cp(pa)], I32)),
            set(l(y), bi(Builtin::PtrRead, vec![cp(pb)], I32)),
            set(l(k), bin(BinOp::Eq, cp(x), ci32(9))),
            if_(
                k,
                vec![Stmt::Eval(bi(
                    Builtin::Panic,
                    vec![cs("cb boom")],
                    Ty::Never,
                ))],
                vec![],
            ),
            set(l(k), bin(BinOp::Eq, cp(y), ci32(9))),
            if_(
                k,
                vec![Stmt::Eval(bi(
                    Builtin::Panic,
                    vec![cs("cb boom")],
                    Ty::Never,
                ))],
                vec![],
            ),
            Stmt::Return(Some(ci32(0))),
        ],
    );
    let mut f = F::default();
    let (xs, rxs, bp, bu, cb) = (
        f.var("xs", list(I32)),
        f.var("rxs", r(list(I32))),
        f.var("bp", ptr(I32)),
        f.var("bu", u8p.clone()),
        f.var("cb", cmpty.clone()),
    );
    let main = f.done(
        "main",
        Ty::Unit,
        vec![
            set(
                l(xs),
                Rvalue::List(I32, vec![ci32(5), ci32(3), ci32(9), ci32(1), ci32(7)]),
            ),
            set(l(rxs), Rvalue::Ref(l(xs))),
            set(l(bp), bi(Builtin::ListAsPtr, vec![cp(rxs)], ptr(I32))),
            set(l(bu), Rvalue::Cast(cp(bp), u8p.clone())),
            set(l(cb), Rvalue::CFnPtr(2)),
            print(cs("before")),
            Stmt::Eval(call(1, vec![cp(bu), cu64(5), cu64(4), cp(cb)])),
            print(cs("after")),
        ],
    );
    let mut prg = prog(
        vec![],
        vec![
            main,
            c_fn("qsort", &[u8p.clone(), U64, U64, cmpty], Ty::Unit),
            cmp,
        ],
    );
    prg.c_headers = vec!["dg_arr_test.h".into(), "stdlib.h".into()];
    panics(
        "ffi_callback_panic",
        &prg,
        "before
",
        "cb boom",
    );
}

#[test]
fn ffi_callback_returning_unit() {
    arr_header();
    let cbty = Ty::CFn(vec![I32], Box::new(Ty::Unit));
    // funcs: 0 main, 1 each, 2 show
    let mut c = F::default();
    let (v, t) = (c.param("v", I32), c.var("t", Ty::Str));
    let show = c.done(
        "show",
        Ty::Unit,
        print_fmt(t, vec![lit("v="), val(cp(v), I32), lit(";")]),
    );
    let mut f = F::default();
    let cb = f.var("cb", cbty.clone());
    let main = f.done(
        "main",
        Ty::Unit,
        vec![
            set(l(cb), Rvalue::CFnPtr(2)),
            Stmt::Eval(call(1, vec![cp(cb), ci32(3)])),
        ],
    );
    let mut prg = prog(
        vec![],
        vec![main, c_fn("each", &[cbty, I32], Ty::Unit), show],
    );
    prg.c_headers = vec!["dg_arr_test.h".into()];
    ok(
        "ffi_callback_unit",
        &prg,
        "v=0;
v=10;
v=20;
",
    );
}

// ---------------------------------------------------------------- runtime/backend gaps

const CLOSED_MSG: &str = "kênh đã đóng: mọi Sender đã bị hủy";

fn chan_tuple() -> TypeDef {
    TypeDef {
        c_name: None,
        c_union: false,
        name: "(thread.Sender[str], thread.Receiver[str])".into(),
        kind: TypeDefKind::Struct {
            fields: vec![
                ("0".into(), Ty::Sender(Box::new(Ty::Str))),
                ("1".into(), Ty::Receiver(Box::new(Ty::Str))),
            ],
            is_tuple: true,
        },
    }
}

/// main: ch = channel[str]; tx2 = ch.0.clone(); send "a" via tx2; drop ch.0; recv -> "a" (the
/// clone keeps the channel open); drop tx2; try_recv -> None; recv -> panics.
#[test]
fn channel_recv_after_all_senders_dropped_panics() {
    let tx = Ty::Sender(Box::new(Ty::Str));
    let rx = Ty::Receiver(Box::new(Ty::Str));
    let opt = Ty::Adt(1);
    let mut f = F::default();
    let (ch, tx2, rtx, rrx, x, tr, t) = (
        f.var("ch", Ty::Adt(0)),
        f.var("tx2", tx.clone()),
        f.var("rtx", r(tx.clone())),
        f.var("rrx", r(rx.clone())),
        f.var("x", Ty::Str),
        f.var("tr", opt.clone()),
        f.var("t", Ty::Str),
    );
    let mut b = vec![
        set(l(ch), bi(Builtin::ChannelNew, vec![], Ty::Adt(0))),
        set(l(tx2), Rvalue::Clone(field(l(ch), 0))),
        set(l(rtx), Rvalue::Ref(l(tx2))),
        set(l(x), Rvalue::Use(cs("a"))),
        Stmt::Eval(bi(Builtin::ChannelSend, vec![cp(rtx), cp(x)], Ty::Unit)),
        set(l(x), Rvalue::Zero(Ty::Str)),
        Stmt::Drop(field(l(ch), 0)),
        set(l(rrx), Rvalue::Ref(field(l(ch), 1))),
        set(l(x), bi(Builtin::ChannelRecv, vec![cp(rrx)], Ty::Str)),
        print(cp(x)),
        Stmt::Drop(l(x)),
        Stmt::Drop(l(tx2)),
        set(
            l(tr),
            bi(Builtin::ChannelTryRecv, vec![cp(rrx)], opt.clone()),
        ),
    ];
    b.extend(print_fmt(t, vec![val(cp(tr), opt.clone())]));
    b.extend([
        Stmt::Drop(l(tr)),
        set(l(x), bi(Builtin::ChannelRecv, vec![cp(rrx)], Ty::Str)),
        print(cs("never")),
    ]);
    let main = f.done("main", Ty::Unit, b);
    panics(
        "chan_closed",
        &prog(
            vec![chan_tuple(), option_of(Ty::Str, "Option[str]")],
            vec![main],
        ),
        "a\nNone\n",
        CLOSED_MSG,
    );
}

/// A spawned producer owns the only Sender, sends 3 messages and drops it; the receiver reads
/// them, then its next `recv` panics instead of blocking forever.
#[test]
fn channel_spawned_sender_finishes_then_recv_panics() {
    let tx = Ty::Sender(Box::new(Ty::Str));
    let rx = Ty::Receiver(Box::new(Ty::Str));
    let ch_t = Ty::Adt(0);
    // 0 main, 1 scope body, 2 producer
    let mut f = F::default();
    let (ch, tx2, rch, rtx2, body) = (
        f.var("ch", ch_t.clone()),
        f.var("tx2", tx.clone()),
        f.var("rch", r(ch_t.clone())),
        f.var("rtx2", r(tx.clone())),
        f.var("body", fnty(vec![Ty::Scope], Ty::Unit)),
    );
    let main = f.done(
        "main",
        Ty::Unit,
        vec![
            set(l(ch), bi(Builtin::ChannelNew, vec![], ch_t.clone())),
            set(l(tx2), Rvalue::Clone(field(l(ch), 0))),
            Stmt::Drop(field(l(ch), 0)), // only the clone handed to the thread remains
            set(l(rch), Rvalue::Ref(l(ch))),
            set(l(rtx2), Rvalue::Ref(l(tx2))),
            set(l(body), Rvalue::Closure(1, vec![cp(rch), cp(rtx2)])),
            Stmt::Eval(bi(Builtin::ThreadScope, vec![cp(body)], Ty::Unit)),
        ],
    );
    let mut f = F::default();
    let s = f.param("s", Ty::Scope);
    let ch = f.cap("ch", ch_t.clone());
    let tx2 = f.cap("tx2", tx.clone());
    let (g, i, c, m, rrx) = (
        f.var("f", fnty(vec![], Ty::Unit)),
        f.var("i", INT),
        f.var("c", Ty::Bool),
        f.var("m", Ty::Str),
        f.var("rrx", r(rx.clone())),
    );
    let body = f.done(
        "main.lambda0",
        Ty::Unit,
        vec![
            set(l(g), Rvalue::Closure(2, vec![cp(tx2)])),
            Stmt::Eval(bi(Builtin::ScopeSpawn, vec![cp(s), cp(g)], jh(Ty::Unit))),
            set(l(rrx), Rvalue::Ref(field(deref(ch), 1))),
            count_loop(
                i,
                c,
                3,
                vec![
                    set(l(m), bi(Builtin::ChannelRecv, vec![cp(rrx)], Ty::Str)),
                    print(cp(m)),
                    Stmt::Drop(l(m)),
                ],
            ),
            set(l(m), bi(Builtin::ChannelRecv, vec![cp(rrx)], Ty::Str)),
            print(cs("never")),
        ],
    );
    let mut f = F::default();
    let tx2 = f.cap("tx2", tx.clone());
    let (i, c, m) = (f.var("i", INT), f.var("c", Ty::Bool), f.var("m", Ty::Str));
    let producer = f.done(
        "main.lambda1",
        Ty::Unit,
        vec![
            count_loop(
                i,
                c,
                3,
                vec![
                    set(l(m), Rvalue::Format(vec![lit("msg "), val(cp(i), INT)])),
                    Stmt::Eval(bi(Builtin::ChannelSend, vec![cp(tx2), cp(m)], Ty::Unit)),
                    set(l(m), Rvalue::Zero(Ty::Str)),
                ],
            ),
            Stmt::Drop(deref(tx2)), // the thread's Sender ends with the thread
        ],
    );
    panics(
        "chan_spawned_closed",
        &prog(vec![chan_tuple()], vec![main, body, producer]),
        "msg 0\nmsg 1\nmsg 2\n",
        CLOSED_MSG,
    );
}

/// A C header that itself includes <windows.h> (without WIN32_LEAN_AND_MEAN/NOMINMAX) compiles
/// together with the thread runtime.
#[cfg(windows)]
#[test]
fn threads_with_windows_h_header() {
    let dir = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join("cgen");
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(
        dir.join("dg_win_test.h"),
        "#pragma once\n#include <windows.h>\nstatic inline DWORD dg_win_pid(void) { return GetCurrentProcessId(); }\n",
    )
    .unwrap();
    let mut p = channel_prog();
    p.c_headers = vec!["dg_win_test.h".into()];
    let c = dg_cgen::emit_c(&p);
    assert!(c.contains("#define DG_THREADS 1"));
    ok(
        "threads_windows_h",
        &p,
        "msg 0\nmsg 1\nmsg 2\nmsg 3\nmsg 4\nNone\nSome(\"x\")\n",
    );
}

/// The runtime no longer defines NOMINMAX, so a C header using the Windows `max`/`min` macros compiles.
#[cfg(windows)]
#[test]
fn threads_with_windows_minmax_macros() {
    let dir = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join("cgen");
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(
        dir.join("dg_win_minmax.h"),
        "#pragma once
#include <windows.h>
static inline int dg_win_max(int a, int b) { return max(a, b); }
static inline int dg_win_min(int a, int b) { return min(a, b); }
",
    )
    .unwrap();
    let mut p = channel_prog();
    p.c_headers = vec!["dg_win_minmax.h".into()];
    assert!(!dg_cgen::emit_c(&p).contains("define NOMINMAX"));
    ok(
        "threads_windows_minmax",
        &p,
        "msg 0
msg 1
msg 2
msg 3
msg 4
None
Some(\"x\")
",
    );
}

/// `_Static_assert`s tie each C array field's length to the header's.
#[test]
fn ffi_array_length_mismatch_is_compile_error() {
    arr_header();
    let dir = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join("cgen");
    std::fs::write(
        dir.join("dg_arr_bad.h"),
        "#pragma once\ntypedef struct Person { char name[4]; int ids[3]; int age; } Person;\n",
    )
    .unwrap();
    let main = F::default().done("main", Ty::Unit, vec![]);
    let mut p = prog(vec![person()], vec![main]);
    p.c_headers = vec!["dg_arr_test.h".into()];
    let c = dg_cgen::emit_c(&p);
    assert!(c.contains("_Static_assert(sizeof(((Person*)0)->name) == 8 * sizeof(uint8_t)"));
    assert!(c.contains("_Static_assert(sizeof(((Person*)0)->ids) == 3 * sizeof(int32_t)"));
    build("arr_len_ok", &p, None);
    p.c_headers = vec!["dg_arr_bad.h".into()];
    let src = dir.join("arr_len_bad.c");
    std::fs::write(&src, dg_cgen::emit_c(&p)).unwrap();
    let (cc, pre) = compiler();
    let o = Command::new(cc)
        .args(pre)
        .args(["-std=c11", "-c"])
        .arg(&src)
        .arg("-o")
        .arg(dir.join("arr_len_bad.o"))
        .output()
        .unwrap();
    assert!(!o.status.success());
    assert!(String::from_utf8_lossy(&o.stderr).contains("array length differs from the header"));
}

#[test]
fn python_glue_converts_panics_and_leaves_code_page_alone() {
    let mut f = F::default();
    let n = f.param("n", INT);
    let r_ = f.var("r", INT);
    let func = f.done(
        "boom",
        INT,
        vec![
            set(l(r_), bin(BinOp::Div, ci(10), cp(n))),
            Stmt::Return(Some(cp(r_))),
        ],
    );
    let mut p = prog(vec![], vec![func]);
    p.exports = vec![("boom".into(), 0)];
    let c = dg_cgen::emit_c_python(&p, "m", true);
    assert!(c.contains("#define DG_PYEXT 1"));
    assert!(c.contains("PyErr_SetString(PyExc_RuntimeError, dg_py_msg)"));
    let init = &c[c.find("PyInit_m(void)").unwrap()..];
    assert!(!init.contains("dg_rt_init"));
}

#[test]
fn dict_str_hash_is_siphash13() {
    use std::hash::Hasher;
    let empty = F::default().done("main", Ty::Unit, vec![]);
    let c = dg_cgen::emit_c(&prog(vec![], vec![empty]));
    let (runtime, _) = c.split_once("int main(void)").unwrap();
    let dir = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join("cgen");
    std::fs::create_dir_all(&dir).unwrap();
    let src = dir.join("siphash.c");
    std::fs::write(
        &src,
        format!(
            "{runtime}int main(void) {{ unsigned char b[64]; for (int i = 0; i < 64; i++) b[i] = (unsigned char)(i * 37);
for (int n = 0; n <= 63; n++) printf(\"%016llx\\n\", (unsigned long long)dg_siphash13(b + 1, n, 0, 0)); return 0; }}"
        ),
    )
    .unwrap();
    let exe = dir.join(format!("siphash{}", std::env::consts::EXE_SUFFIX));
    let (cc, pre) = compiler();
    let mut cmd = Command::new(cc);
    cmd.args(pre)
        .args(["-std=c11", "-O1"])
        .arg(&src)
        .arg("-o")
        .arg(&exe);
    if cfg!(windows) {
        cmd.arg("-lws2_32");
    } else {
        cmd.args(["-lm", "-pthread"]);
    }
    let o = cmd.output().unwrap();
    assert!(o.status.success(), "{}", String::from_utf8_lossy(&o.stderr));
    let out = Command::new(&exe).output().unwrap().stdout;
    let bytes: Vec<u8> = (0..64u32).map(|i| (i * 37) as u8).collect();
    let want: Vec<String> = (0..=63)
        .map(|n| {
            let mut h = std::collections::hash_map::DefaultHasher::new();
            h.write(&bytes[1..1 + n]);
            format!("{:016x}", h.finish())
        })
        .collect();
    let got = String::from_utf8(out).unwrap();
    assert_eq!(got.lines().collect::<Vec<_>>(), want);
}

#[test]
fn ptr_eq_ne_compare() {
    let p = ptr(I32);
    let mut f = F::default();
    let (xs, rxs, a, b, c, n, n2, ys, t) = (
        f.var("xs", list(I32)),
        f.var("rxs", r(list(I32))),
        f.var("a", p.clone()),
        f.var("b", p.clone()),
        f.var("c", p.clone()),
        f.var("n", p.clone()),
        f.var("n2", p.clone()),
        f.var("ys", list(I32)),
        f.var("t", Ty::Str),
    );
    let (e1, e2, e3, e4) = (
        f.var("e1", Ty::Bool),
        f.var("e2", Ty::Bool),
        f.var("e3", Ty::Bool),
        f.var("e4", Ty::Bool),
    );
    let mut body = vec![
        set(l(xs), Rvalue::List(I32, vec![ci32(1), ci32(2)])),
        set(l(rxs), Rvalue::Ref(l(xs))),
        set(l(a), bi(Builtin::ListAsPtr, vec![cp(rxs)], p.clone())),
        set(l(b), bi(Builtin::ListAsPtr, vec![cp(rxs)], p.clone())),
        set(l(ys), Rvalue::List(I32, vec![ci32(3)])),
        set(l(rxs), Rvalue::Ref(l(ys))),
        set(l(c), bi(Builtin::ListAsPtr, vec![cp(rxs)], p.clone())), // other buffer
        set(l(n), Rvalue::Zero(p.clone())),
        set(l(n2), Rvalue::Zero(p.clone())),
        set(l(e1), bin(BinOp::Eq, cp(a), cp(b))),
        set(l(e2), bin(BinOp::Ne, cp(a), cp(c))),
        set(l(e3), bin(BinOp::Eq, cp(a), cp(n))),
        set(l(e4), bin(BinOp::Ne, cp(n), cp(n2))),
    ];
    body.extend(print_fmt(
        t,
        vec![
            val(cp(e1), Ty::Bool),
            lit(" "),
            val(cp(e2), Ty::Bool),
            lit(" "),
            val(cp(e3), Ty::Bool),
            lit(" "),
            val(cp(e4), Ty::Bool),
        ],
    ));
    body.push(Stmt::Drop(l(xs)));
    body.push(Stmt::Drop(l(ys)));
    let main = f.done("main", Ty::Unit, body);
    let c = dg_cgen::emit_c(&prog(vec![], vec![main.clone()]));
    assert!(c.contains(" == ") && c.contains(" != "));
    ok(
        "ptr_eq",
        &prog(vec![], vec![main]),
        "true true false false\n",
    );
}

/// A Python export that calls `qsort` with a comparator which owns a str and panics: the callback's
/// wrapper drops the aborted callback's frame, the re-raise in the export drops its list, and Python
/// sees a RuntimeError. 1000 such calls leak nothing (`DG_ALLOC_CHECK`), unlike a build without unwind.
#[test]
fn python_callback_panic_leaks_nothing() {
    let u8p = ptr(U8);
    let cmpty = Ty::CFn(vec![u8p.clone(), u8p.clone()], Box::new(I32));
    // funcs: 0 go, 1 qsort, 2 cmp
    let mut c = F::default();
    let (a, b) = (c.param("a", u8p.clone()), c.param("b", u8p.clone()));
    let (pa, pb, x, y, k, s) = (
        c.var("pa", ptr(I32)),
        c.var("pb", ptr(I32)),
        c.var("x", I32),
        c.var("y", I32),
        c.var("k", Ty::Bool),
        c.var("s", Ty::Str),
    );
    let boom = |v: usize| {
        vec![
            set(l(k), bin(BinOp::Eq, cp(v), ci32(9))),
            if_(
                k,
                vec![Stmt::Eval(bi(
                    Builtin::Panic,
                    vec![cs("cb boom")],
                    Ty::Never,
                ))],
                vec![],
            ),
        ]
    };
    let mut body = vec![
        set(l(pa), Rvalue::Cast(cp(a), ptr(I32))),
        set(l(pb), Rvalue::Cast(cp(b), ptr(I32))),
        set(l(x), bi(Builtin::PtrRead, vec![cp(pa)], I32)),
        set(l(y), bi(Builtin::PtrRead, vec![cp(pb)], I32)),
        set(l(s), Rvalue::Format(vec![lit("cb"), val(cp(x), I32)])),
    ];
    body.extend(boom(x));
    body.extend(boom(y));
    body.extend([Stmt::Drop(l(s)), Stmt::Return(Some(ci32(0)))]);
    let cmp = c.done("cmp", I32, body);
    let mut f = F::default();
    let (xs, rxs, bp, bu, cb) = (
        f.var("xs", list(I32)),
        f.var("rxs", r(list(I32))),
        f.var("bp", ptr(I32)),
        f.var("bu", u8p.clone()),
        f.var("cb", cmpty.clone()),
    );
    let go = f.done(
        "go",
        INT,
        vec![
            set(
                l(xs),
                Rvalue::List(I32, vec![ci32(5), ci32(3), ci32(9), ci32(1), ci32(7)]),
            ),
            set(l(rxs), Rvalue::Ref(l(xs))),
            set(l(bp), bi(Builtin::ListAsPtr, vec![cp(rxs)], ptr(I32))),
            set(l(bu), Rvalue::Cast(cp(bp), u8p.clone())),
            set(l(cb), Rvalue::CFnPtr(2)),
            Stmt::Eval(call(1, vec![cp(bu), cu64(5), cu64(4), cp(cb)])),
            Stmt::Drop(l(xs)),
            Stmt::Return(Some(ci(1))),
        ],
    );
    let mut prg = prog(
        vec![],
        vec![
            go,
            c_fn("qsort", &[u8p.clone(), U64, U64, cmpty], Ty::Unit),
            cmp,
        ],
    );
    prg.c_headers = vec!["stdlib.h".into()];
    prg.exports = vec![("go".into(), 0)];
    if let Err(e) = validate::validate(&prg) {
        panic!("IR invalid: {e:?}");
    }
    let c = dg_cgen::emit_c_python(&prg, "cbmod", true);
    let script = "import sys
sys.path.insert(0, sys.argv[1])
import cbmod as m
base = m._dg_live_allocs()
for i in range(1000):
    try:
        m.go()
        raise AssertionError('no panic')
    except RuntimeError as e:
        assert str(e).startswith('panic: cb boom'), e
print('leaked', m._dg_live_allocs() - base)
";
    let Some(py) = pyharness::python() else {
        return;
    };
    let run = |name: &str, c: &str, script: &str| {
        let dir = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join(format!("py_{name}"));
        pyharness::build_module(&dir, name, c).map(|_| pyharness::run_script(py, &dir, script))
    };
    let Some((ok, out, err)) = run("cbmod", &c, script) else {
        return;
    };
    assert!(
        ok,
        "{out}
{err}"
    );
    assert_eq!(
        out,
        "leaked 0
"
    );
    let off = c
        .replace("dg_fr_unwind(dg_cb_base);", "dg_fr_top = dg_cb_base;")
        .replace("cbmod", "cbmod_off");
    let (ok, out, _) = run("cbmod_off", &off, &script.replace("cbmod", "cbmod_off")).unwrap();
    assert!(ok);
    assert_ne!(
        out,
        "leaked 0
",
        "without the callback unwind the callback's str leaks"
    );
}
