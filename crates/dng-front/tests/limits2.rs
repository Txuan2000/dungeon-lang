//! `ref struct` fields holding `-> ref T` results, lambda arguments of user methods,
//! `split_half`, `u64` indexes, const C struct literals with array fields.
use dng_ast::{Diag, Severity, SourceMap};
use dng_front::{compile, Output, TargetInfo};

const BINDING: &str = r#"# binding

@c_type("Mat")
struct Mat:
    m: array[f32, 4]
    id: i32

const IDENT: Mat = Mat(m=[1.0, 0.0, 0.0, 1.0], id=7)
"#;

fn run(src: &str) -> (SourceMap, Result<Output, Vec<Diag>>) {
    let cb = |h: &str| -> Result<String, String> {
        match h {
            "m.h" => Ok(BINDING.into()),
            _ => Err("không tìm thấy file".into()),
        }
    };
    let mut sm = SourceMap::default();
    let f = sm.add("t.dng", src);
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
    if let Err(es) = dng_ir::validate::validate(&out.program) {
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
        "expected `{msg}` on line {line}, got:\n{all}"
    );
}

const VIEW: &str = "fn first(xs: list[int]) -> ref int:
    return xs[0]

ref struct View:
    item: ref int
    label: str

fn show(v: View):
    print(v.item)
";

#[test]
fn view_holds_a_real_reference() {
    let o = ok(&format!(
        "{VIEW}
fn main():
    var xs = [7, 8]
    let v = View(item=first(xs), label=\"a\")
    show(v)
    print(v.item + 1)
"
    ));
    // the field is stored as a borrow, not a copy
    let ref_field = o.program.types.iter().any(|t| match &t.kind {
        dng_ir::TypeDefKind::Struct { fields, .. } => {
            t.name == "View" && matches!(fields[0].1, dng_ir::Ty::Ref(_))
        }
        _ => false,
    });
    assert!(ref_field);
}

#[test]
fn view_freezes_the_source() {
    fails(
        &format!(
            "{VIEW}
fn main():
    var xs = [7, 8]
    let v = View(item=first(xs), label=\"a\")
    xs.push(3)
    print(v.item)
"
        ),
        "đóng băng",
        14,
    );
}

#[test]
fn view_restrictions() {
    let main = "fn main():\n    var xs = [1]\n";
    fails(
        &format!("{VIEW}\n{main}    var w = View(item=first(xs), label=\"a\")\n"),
        "chỉ tạo được bằng `let v = View(...)`",
        13,
    );
    fails(
        &format!("{VIEW}\n{main}    let w = View(item=xs[0], label=\"a\")\n"),
        "chỉ nhận kết quả của hàm `-> ref T`",
        13,
    );
    fails(
        &format!("{VIEW}\n{main}    let w = View(item=first(xs), label=\"a\")\n    w.item = 3\n"),
        "field `ref` chỉ đọc",
        14,
    );
    fails(
        &format!("{VIEW}\nfn mk(xs: list[int]) -> View:\n    return View(item=first(xs), label=\"a\")\nfn main():\n    print(1)\n"),
        "không trả được `ref struct` có field `ref`",
        11,
    );
    fails(
        "struct S:\n    x: ref int\nfn main():\n    print(1)\n",
        "field `ref` chỉ dùng được trong `ref struct`",
        2,
    );
}

#[test]
fn outside_ref_struct_results_are_still_copies() {
    ok("fn first(xs: list[int]) -> ref int:
    return xs[0]
struct W:
    x: int
fn main():
    var xs = [7]
    let w = W(x=first(xs))
    xs.push(1)
    print(w.x)
");
}

#[test]
fn lambda_argument_of_a_method_is_checked_last() {
    ok("struct B:
    v: int

impl B:
    fn fold[U](self, f: fn(U, int) -> U, init: U) -> U:
        return f(init, self.v)

fn main():
    let b = B(v=3)
    print(b.fold(fn(a, v): a + v, 10))
    print(b.fold(fn(a, v): f\"{a}{v}\", \"s\"))
");
}

#[test]
fn split_half_types_and_odd_lengths() {
    ok("fn main():
    let (a, b) = [1, 2, 3, 4, 5].split_half()
    let c: list[int] = a
    let d: list[int] = b
    print(c.len() + d.len())
");
    fails(
        "fn main():\n    let (a, b) = [1].split_half()\n    let c: list[str] = a\n    print(c.len() + b.len())\n",
        "kiểu không khớp",
        3,
    );
}

#[test]
fn u64_index_is_range_checked_before_the_cast() {
    let o = ok("fn main():
    let xs = [1, 2, 3]
    let i: u64 = 1
    print(xs[i])
");
    let main = o.program.funcs.iter().find(|f| f.name == "main").unwrap();
    let dump = format!("{main:?}");
    assert!(
        dump.contains("Gt") && dump.contains("chỉ số ngoài phạm vi"),
        "{dump}"
    );
}

#[test]
fn const_with_array_field_binding() {
    ok("import c \"m.h\"
fn main():
    let m = IDENT
    print(m.id)
    print(m.m[0])
");
}
