//! Language gaps: `-> ref T` (F14), `@unchecked`, lambda argument order, lambda hovers,
//! any-integer indexes, union array member writes.
use dg_ast::{Diag, Severity, SourceMap};
use dg_front::{compile, Output, TargetInfo};
use dg_ir::{BinOp, Func, Rvalue, Stmt, Ty, UnOp};

const BINDING: &str = r#"# binding

@c_type("union V")
@c_union
struct V:
    arr: array[i32, 2]
    f: f32
"#;

fn run(src: &str) -> (SourceMap, Result<Output, Vec<Diag>>) {
    let cb = |h: &str| -> Result<dg_front::CBinding, String> {
        match h {
            "v.h" => Ok(BINDING.into()),
            _ => Err("không tìm thấy file".into()),
        }
    };
    let mut sm = SourceMap::default();
    let f = sm.add("t.dg", src);
    let t = TargetInfo {
        os: "linux".into(),
        arch: "x86_64".into(),
    };
    let r = compile(&mut sm, f, &t, Some(&cb));
    (sm, r)
}

fn ok(src: &str) -> Output {
    let (sm, r) = run(src);
    let out =
        r.unwrap_or_else(|ds| panic!("{}", ds.iter().map(|d| d.render(&sm)).collect::<String>()));
    if let Err(es) = dg_ir::validate::validate(&out.program) {
        panic!("invalid IR:\n{}", es.join("\n"));
    }
    out
}

fn fails(src: &str, msg: &str, line: usize) {
    let (sm, r) = run(src);
    let ds = r
        .err()
        .unwrap_or_else(|| panic!("expected `{msg}`, compiled fine:\n{src}"));
    let all: String = ds.iter().map(|d| d.render(&sm)).collect();
    assert!(
        ds.iter().any(|d| d.severity == Severity::Error
            && d.msg.contains(msg)
            && sm.line_col(d.span.file, d.span.lo).0 == line),
        "expected `{msg}` at line {line}, got:\n{all}"
    );
}

fn func<'a>(o: &'a Output, name: &str) -> &'a Func {
    o.program.funcs.iter().find(|f| f.name == name).unwrap()
}

fn rvalues(body: &[Stmt], out: &mut Vec<Rvalue>) {
    for s in body {
        match s {
            Stmt::Assign(_, rv) | Stmt::Eval(rv) => out.push(rv.clone()),
            Stmt::If { then, els, .. } => {
                rvalues(then, out);
                rvalues(els, out);
            }
            Stmt::Loop(b) => rvalues(b, out),
            _ => {}
        }
    }
}

fn rv_of(o: &Output, name: &str) -> Vec<Rvalue> {
    let mut v = vec![];
    rvalues(&func(o, name).body, &mut v);
    v
}

const REF_FNS: &str = "struct Box:
    items: list[str]

impl Box:
    fn first(self) -> ref str:
        return self.items[0]

fn first(xs: list[int]) -> ref int:
    return xs[0]

fn pick(xs: list[int], i: int) -> ref int:
    return first(xs)

";

#[test]
fn ref_return_ok() {
    let o = ok(&format!(
        "{REF_FNS}fn main():
    var xs = [10, 20]
    print(first(xs) + 1, pick(xs, 0))
    let a = first(xs)
    print(a)
    let b = Box(items=[\"hi\"])
    let s = b.first()
    print(s, s.len())
"
    ));
    assert!(matches!(func(&o, "first").ret, Ty::Ref(_)));
    assert!(matches!(func(&o, "pick").ret, Ty::Ref(_)));
}

#[test]
fn ref_return_needs_one_borrowed_param() {
    let m = "phải có đúng một tham số mượn non-Copy";
    fails(
        "fn f(a: list[int], b: list[int]) -> ref int:\n    return a[0]\nfn main():\n    print(1)\n",
        m,
        1,
    );
    fails(
        "fn f(a: int) -> ref int:\n    return a\nfn main():\n    print(1)\n",
        m,
        1,
    );
}

#[test]
fn ref_return_must_derive_from_param() {
    let m = "giá trị trả về kiểu `ref` phải lấy từ tham số `xs`";
    fails(
        "fn f(xs: list[int]) -> ref int:\n    return 5\nfn main():\n    print(1)\n",
        m,
        2,
    );
    fails("fn f(xs: list[int]) -> ref int:\n    let t = xs[0]\n    return t\nfn main():\n    print(1)\n", m, 3);
}

#[test]
fn ref_local_freezes_argument() {
    let pre = format!("{REF_FNS}fn main():\n    var xs = [1, 2]\n    let a = first(xs)\n");
    fails(
        &format!("{pre}    xs.push(3)\n    print(a)\n"),
        "`xs` bị đóng băng",
        17,
    );
    fails(
        &format!("{pre}    xs = [3]\n    print(a)\n"),
        "`xs` bị đóng băng",
        17,
    );
    // after the block of the borrow, xs is usable again
    ok(&format!(
        "{REF_FNS}fn main():\n    var xs = [1, 2]\n    if true:\n        let a = first(xs)\n        print(a)\n    xs.push(3)\n"
    ));
    // using the result directly never freezes
    ok(&format!(
        "{REF_FNS}fn main():\n    var xs = [1, 2]\n    print(first(xs))\n    xs.push(3)\n"
    ));
}

#[test]
fn unchecked_wraps() {
    let o = ok("@unchecked
fn w(a: int, b: int) -> int:
    var c = a + b * 2 - -a
    c += 1
    return c

fn n(a: int, b: int) -> int:
    return a + b * 2 - -a

fn d(a: int, b: int) -> int:
    return a / b

fn main():
    print(w(1, 2), n(1, 2), d(4, 2))
");
    let w = rv_of(&o, "w");
    let has = |v: &[Rvalue], f: &dyn Fn(&Rvalue) -> bool| v.iter().any(f);
    assert!(has(&w, &|r| matches!(r, Rvalue::Bin(BinOp::WrapAdd, ..))));
    assert!(has(&w, &|r| matches!(r, Rvalue::Bin(BinOp::WrapSub, ..))));
    assert!(has(&w, &|r| matches!(r, Rvalue::Bin(BinOp::WrapMul, ..))));
    assert!(!has(&w, &|r| matches!(
        r,
        Rvalue::Bin(BinOp::Add | BinOp::Sub | BinOp::Mul, ..) | Rvalue::Un(UnOp::Neg, _)
    )));
    let n = rv_of(&o, "n");
    assert!(has(&n, &|r| matches!(r, Rvalue::Bin(BinOp::Add, ..))));
    assert!(!has(&n, &|r| matches!(r, Rvalue::Bin(BinOp::WrapAdd, ..))));
    assert!(has(&rv_of(&o, "d"), &|r| matches!(
        r,
        Rvalue::Bin(BinOp::Div, ..)
    )));
}

#[test]
fn lambda_after_plain_args() {
    ok("fn map[T, U](f: fn(T) -> U, xs: list[T]) -> list[U]:
    var out: list[U] = []
    for x in xs:
        out.push(f(x))
    return out

fn main():
    let xs = [1, 2, 3]
    print(map(fn(x): x * 2, xs))
");
}

#[test]
fn index_with_any_integer_type() {
    let o = ok("fn main():
    let xs = [1, 2, 3]
    let a: array[int, 2] = [4, 5]
    let i: u8 = 1
    let j: i32 = 0
    print(xs[i], a[j])
");
    let r = rv_of(&o, "main");
    assert!(r
        .iter()
        .any(|r| matches!(r, Rvalue::Cast(_, Ty::Int(dg_ir::IntTy::I64)))));
    fails(
        "fn main():\n    let xs = [1]\n    print(xs[1.5])\n",
        "kiểu không khớp",
        3,
    );
}

#[test]
fn union_array_member_write() {
    ok("import c \"v.h\"
fn main():
    var v = V(arr=[1, 2])
    v.arr[0] = 5
    v.f = 1.0
");
    fails(
        "import c \"v.h\"\nfn main():\n    var v = V(arr=[1, 2])\n    v.arr[0] += 5\n",
        "đọc field `arr` của union C phải nằm trong khối `unsafe:`",
        4,
    );
    fails(
        "import c \"v.h\"\nfn main():\n    var v = V(arr=[1, 2])\n    print(v.arr[0])\n",
        "đọc field `arr` của union C phải nằm trong khối `unsafe:`",
        4,
    );
}
