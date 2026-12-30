//! Phase 3 completion frontend: `array[T, N]`, `@c_union`, `@c_varargs`, C callbacks, `p.cast[U]()`.
use dg_ast::{Diag, Severity, SourceMap};
use dg_front::{compile, Output, TargetInfo};
use dg_ir::{Ty, TypeDefKind};

const BINDING: &str = r#"# binding

@c_type("Params")
struct Params:
    scale: f32
    params: array[f32, 4]
    name: array[u8, 8]
    grid: array[array[i32, 2], 2]

@c_type("union U")
@c_union
struct U:
    i: i32
    f: f32

@extern("TextFormat")
@c_varargs
fn TextFormat(text: str) -> ptr[u8]

@extern("SetCb")
fn SetCb(cb: fn(i32) -> i32)

@extern("SetVoidCb")
fn SetVoidCb(cb: fn(ptr[u8], i32))

@extern("Sort")
fn Sort(base: ptr[u8], cmp: fn(ptr[u8], ptr[u8]) -> i32)

@extern("Take")
fn Take(p: Params, u: U)
"#;

fn run(src: &str) -> (SourceMap, Result<Output, Vec<Diag>>) {
    let cb = |h: &str| -> Result<dg_front::CBinding, String> {
        match h {
            "x.h" => Ok(BINDING.into()),
            _ => Err("không tìm thấy file".into()),
        }
    };
    let mut sm = SourceMap::default();
    let f = sm.add("t.dg", format!("import c \"x.h\"\n{src}"));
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

/// Must fail with an error containing `msg` at 1-based `line` of `src` (the import is prepended).
fn fails(src: &str, msg: &str, line: usize) {
    let (sm, r) = run(src);
    let ds = r
        .err()
        .unwrap_or_else(|| panic!("expected `{msg}`, compiled fine:\n{src}"));
    let all: String = ds.iter().map(|d| d.render(&sm)).collect();
    assert!(
        ds.iter().any(|d| d.severity == Severity::Error
            && d.msg.contains(msg)
            && sm.line_col(d.span.file, d.span.lo).0 == line + 1),
        "expected `{msg}` at line {line}, got:\n{all}"
    );
}

fn func<'a>(o: &'a Output, name: &str) -> &'a dg_ir::Func {
    o.program.funcs.iter().find(|f| f.name == name).unwrap()
}

#[test]
fn arrays_ok() {
    let o = ok(r#"
fn sum(a: array[f32, 4]) -> f32:
    var t: f32 = 0.0
    for x in a:
        t = t + x
    return t

fn main():
    var a: array[f32, 4] = [1.0, 2.0, 3.0, 4.0]
    a[1] = 5.0
    let n = a.len()
    var m = Params(scale=1.0, params=[1.0, 2.0, 3.0, 4.0], name=[104, 105, 0, 0, 0, 0, 0, 0], grid=[[1, 2], [3, 4]])
    m.params[0] = 9.0
    m.params = [1.0, 2.0, 3.0, 4.0]
    m.grid[1][0] = 7
    let q = m.params[2]
    let b = a
    print(a, n, q, sum(b), m.grid[1][0])
    print(m.name.to_str())
"#);
    let m = format!("{:?}", o.program.funcs[o.program.entry]);
    for needle in [
        "Array(Float(F32)",
        "Index(Field(Local(",
        "ArrayToStr",
        "Array(Int(I32), 2)",
    ] {
        assert!(m.contains(needle), "missing {needle} in {m}");
    }
    assert!(!m.contains("Clone("));
    let sum = format!("{:?}", func(&o, "sum"));
    assert!(sum.contains("Int(4, I64)"), "{sum}"); // for-loop bound is the constant N
    let p = o.program.types.iter().find(|t| t.name == "Params").unwrap();
    let TypeDefKind::Struct { fields, .. } = &p.kind else {
        panic!()
    };
    assert_eq!(
        fields[1].1,
        Ty::Array(Box::new(Ty::Float(dg_ir::FloatTy::F32)), 4)
    );
}

#[test]
fn array_errors() {
    fails(
        "fn main():\n    let a: array[f32, 4] = [1.0, 2.0, 3.0]\n    print(a)\n",
        "mảng `array[f32, 4]` cần đúng 4 phần tử, có 3",
        2,
    );
    fails(
        "fn main():\n    let a: array[str, 2] = [\"a\", \"b\"]\n",
        "phần tử chỉ là số, bool, `ptr`, struct C hoặc mảng",
        2,
    );
    fails(
        "fn f(a: array[f32, 0]):\n    print(1)\nfn main():\n    print(1)\n",
        "độ dài mảng",
        1,
    );
    fails(
        "fn f(a: array[f32]):\n    print(1)\nfn main():\n    print(1)\n",
        "array[T, N]",
        1,
    );
    fails(
        "fn main():\n    let a: array[int, 2] = [1, 2]\n    let b: array[int, 2] = [1, 2]\n    print(a + b)\n",
        "không dùng được cho kiểu `array[int, 2]`",
        4,
    );
    fails(
        "fn main():\n    let a: array[int, 2] = [1, 2]\n    print(a.to_str())\n",
        "không có method `to_str`",
        3,
    );
    fails(
        "fn main():\n    let a: array[int, 2] = [1, 2]\n    a[0] = 5\n",
        "không gán được",
        3,
    );
}

#[test]
fn unions() {
    let o = ok(r#"
@safe
fn rd(u: U) -> i32:
    unsafe:
        return u.i

fn main():
    var u = U(i=1)
    u.f = 2.0
    print(rd(u))
"#);
    let m = format!("{:?}", o.program.funcs[o.program.entry]);
    let td = o.program.types.iter().find(|t| t.name == "U").unwrap();
    assert!(td.c_union);
    assert!(m.contains("Zero(Adt("), "{m}");
    assert!(!m.contains("Struct("), "{m}");
    let one = "union C `U` được tạo bằng đúng một field";
    fails(
        "fn main():\n    let u = U(i=1, f=2.0)\n    print(1)\n",
        one,
        2,
    );
    fails("fn main():\n    let u = U()\n    print(1)\n", one, 2);
    fails("fn main():\n    let u = U(1)\n    print(1)\n", one, 2);
    fails(
        "fn main():\n    let u = U(i=1)\n    print(u.i)\n",
        "đọc field `i` của union C phải nằm trong khối `unsafe:`",
        3,
    );
}

#[test]
fn varargs() {
    let o = ok(r#"
@safe
fn f():
    unsafe:
        let p = TextFormat("%d %s %f %p", 5, "s", 1.5, null_ptr[u8]())
        let q = TextFormat("plain")
        print(p.to_str(), q.to_str())

fn main():
    f()
"#);
    let tf = func(&o, "TextFormat");
    assert!(tf.c_varargs && tf.c_abi);
    assert_eq!(tf.params.len(), 1);
    let f = format!("{:?}", func(&o, "f"));
    assert!(f.contains("Str(\"s\")"));
    let bad = "đối số varargs của hàm C phải là số, bool, ptr hoặc str";
    fails(
        "fn main():\n    unsafe:\n        TextFormat(\"a\", [1])\n",
        bad,
        3,
    );
    fails(
        "fn main():\n    unsafe:\n        TextFormat(\"a\", U(i=1))\n",
        bad,
        3,
    );
    fails(
        "fn main():\n    unsafe:\n        TextFormat()\n",
        "thiếu tham số",
        3,
    );
}

#[test]
fn callbacks() {
    let o = ok(r#"
fn twice(x: i32) -> i32:
    return x * 2

fn unused_cb(p: ptr[u8], n: i32):
    print(n)

fn cmp(a: ptr[u8], b: ptr[u8]) -> i32:
    return 0

@safe
fn f():
    unsafe:
        SetCb(twice)
        SetVoidCb(unused_cb)
        Sort(null_ptr[u8](), cmp)

fn main():
    f()
"#);
    let m = format!("{:?}", func(&o, "f"));
    assert_eq!(m.matches("CFnPtr(").count(), 3, "{m}");
    let set = func(&o, "SetCb");
    assert_eq!(
        set.locals[set.params[0]].ty,
        Ty::CFn(
            vec![Ty::Int(dg_ir::IntTy::I32)],
            Box::new(Ty::Int(dg_ir::IntTy::I32))
        )
    );
    let svc = func(&o, "SetVoidCb");
    assert!(matches!(&svc.locals[svc.params[0]].ty, Ty::CFn(_, r) if **r == Ty::Unit));
    // a callback nothing else calls is still lowered
    assert!(o.program.funcs.iter().any(|f| f.name == "unused_cb"));
    let want = "callback C phải là tên một hàm top-level có kiểu `fn(i32) -> i32`";
    let call =
        |defs: &str, arg: &str| format!("{defs}fn main():\n    unsafe:\n        SetCb({arg})\n");
    fails(&call("", "fn(x: i32): x"), want, 3);
    fails(&call("fn g(x: int) -> int:\n    return x\n", "g"), want, 5);
    fails(&call("fn g(x: i32):\n    print(x)\n", "g"), want, 5);
    fails(
        &call("fn g(x: inout i32) -> i32:\n    return x\n", "g"),
        want,
        5,
    );
    fails(
        &call("fn g[T](x: i32) -> i32:\n    return x\n", "g"),
        want,
        5,
    );
    fails(&call("", "undefined_fn"), want, 3);
    fails(&call("fn g(x: str) -> i32:\n    return 1\n", "g"), want, 5);
}

#[test]
fn ptr_cast() {
    let o = ok(r#"
@safe
fn f():
    unsafe:
        let p = null_ptr[u8]()
        let q = p.cast[i32]()
        let r = q.cast[u8]()
        print(q.is_null(), r.is_null())

fn main():
    f()
"#);
    let f = format!("{:?}", func(&o, "f"));
    assert!(f.contains("Cast(Copy(Local("), "{f}");
    assert!(f.contains("Ptr(Int(I32))"), "{f}");
    fails(
        "fn main():\n    let p = null_ptr[u8]()\n    let q = p.cast[i32]()\n    print(1)\n",
        "thao tác `cast` trên con trỏ phải nằm trong khối `unsafe:`",
        3,
    );
}

#[test]
fn binding_attrs_rejected_in_user_code() {
    for (a, src) in [
        (
            "c_union",
            "@c_union\nstruct S:\n    x: int\nfn main():\n    print(1)\n",
        ),
        (
            "c_varargs",
            "@c_varargs\nfn g():\n    print(1)\nfn main():\n    print(1)\n",
        ),
    ] {
        let (sm, r) = run(src);
        let all: String = r
            .err()
            .expect("must fail")
            .iter()
            .map(|d| d.render(&sm))
            .collect();
        assert!(
            all.contains(&format!("`@{a}` chỉ dùng trong binding C")),
            "{all}"
        );
    }
}
