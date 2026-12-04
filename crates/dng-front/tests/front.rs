use dng_ast::{Severity, SourceMap};
use dng_front::{compile, Output, TargetInfo};

fn target(os: &str) -> TargetInfo {
    TargetInfo {
        os: os.into(),
        arch: "x86_64".into(),
    }
}

fn run(name: &str, src: &str, os: &str) -> (SourceMap, Result<Output, Vec<dng_ast::Diag>>) {
    let mut sm = SourceMap::default();
    let f = sm.add(name, src);
    let r = compile(&mut sm, f, &target(os), None);
    (sm, r)
}

fn example(n: &str) -> String {
    std::fs::read_to_string(format!("{}/../../examples/{n}", env!("CARGO_MANIFEST_DIR"))).unwrap()
}

#[test]
fn examples_compile() {
    for n in [
        "01_hello.dng",
        "02_fizzbuzz.dng",
        "03_struct_enum_match.dng",
        "04_ownership.dng",
        "05_result_option.dng",
        "06_generics_traits.dng",
        "07_ref_struct.dng",
        "08_concurrency.dng",
        "10_when_target.dng",
    ] {
        for os in ["linux", "windows"] {
            let (sm, r) = run(n, &example(n), os);
            if let Err(ds) = &r {
                panic!(
                    "{n}: {}",
                    ds.iter().map(|d| d.render(&sm)).collect::<String>()
                );
            }
        }
    }
    let (_, r) = run("10.dng", &example("10_when_target.dng"), "linux");
    let w = r.ok().unwrap().warnings;
    // `@export_python` is an ordinary attribute outside `dng build --python`
    assert!(!w
        .iter()
        .any(|d| d.severity == Severity::Warning && d.msg.contains("export_python")));
}

#[test]
fn unsupported_examples_fail_cleanly() {
    // no header callback: the import itself is the only error
    let (n, want) = ("09_ffi_c.dng", "không nạp được header C \"raylib.h\"");
    let (_, r) = run(n, &example(n), "linux");
    let ds = r.err().expect(n);
    assert!(
        ds.iter().any(|d| d.msg.contains(want)),
        "{n}: {:?}",
        ds.iter().map(|d| &d.msg).collect::<Vec<_>>()
    );
    assert!(
        ds.len() <= 4,
        "{n}: too many cascading errors: {:?}",
        ds.iter().map(|d| &d.msg).collect::<Vec<_>>()
    );
}

#[test]
fn ir_dump_fizzbuzz_and_03() {
    // Eyeball aid: `cargo test -p dng-front ir_dump -- --nocapture`
    for n in ["02_fizzbuzz.dng", "03_struct_enum_match.dng"] {
        let (_, r) = run(n, &example(n), "linux");
        let p = r.ok().unwrap().program;
        assert_eq!(p.funcs[p.entry].name, "main");
        println!("==== {n}\n{:#?}", p.funcs);
    }
}

/// Source must fail with a diagnostic containing `msg`, at 1-based `line`.
fn fails(src: &str, msg: &str, line: usize) {
    let (sm, r) = run("t.dng", src, "linux");
    let ds = match r {
        Ok(_) => panic!("expected error `{msg}`, compiled fine:\n{src}"),
        Err(ds) => ds,
    };
    let all: String = ds.iter().map(|d| d.render(&sm)).collect();
    assert!(
        ds.iter().any(|d| d.severity == Severity::Error
            && d.msg.contains(msg)
            && sm.line_col(d.span.file, d.span.lo).0 == line),
        "expected `{msg}` at line {line}, got:\n{all}"
    );
}

#[test]
fn use_after_move() {
    fails(
        "struct Inv:\n    items: list[str]\n\nfn consume(i: owned Inv) -> int:\n    return 1\n\nfn count(i: Inv) -> int:\n    return 0\n\nfn main():\n    let bag = Inv(items=[])\n    let n = consume(bag)\n    print(count(bag))\n",
        "đã bị move",
        13,
    );
}

#[test]
fn conditional_move_and_loop_move() {
    fails(
        "fn eat(s: owned str):\n    print(s)\n\nfn main():\n    let s = \"a\"\n    if true:\n        eat(s)\n    print(s)\n",
        "đã bị move",
        8,
    );
    fails("fn eat(s: owned str):\n    print(s)\n\nfn main():\n    let s = \"a\"\n    for i in range(0, 3):\n        eat(s)\n", "move trong vòng lặp", 7);
}

#[test]
fn let_to_inout() {
    fails(
        "fn add(v: inout int):\n    v += 1\n\nfn main():\n    let x = 1\n    add(x)\n",
        "khai báo bằng `let`",
        6,
    );
}

#[test]
fn assign_through_self() {
    fails("struct C:\n    v: int\n\nimpl C:\n    fn bump(self):\n        self.v = 1\n\nfn main():\n    print(1)\n", "trong method mượn đọc", 6);
}

#[test]
fn non_exhaustive() {
    fails(
        "enum Cmd:\n    Heal(int)\n    Rename(str)\n    Quit\n\nfn f(c: Cmd) -> int:\n    match c:\n        Heal(n) => return n\n        Quit => return 0\n\nfn main():\n    print(f(Quit))\n",
        "thiếu nhánh `Rename(_)`",
        7,
    );
}

#[test]
fn type_mismatch() {
    fails(
        "fn main():\n    let x: int = \"text\"\n",
        "không khớp: cần `int`, nhận `str`",
        2,
    );
}

#[test]
fn missing_return() {
    fails(
        "fn f(n: int) -> int:\n    if n > 0:\n        return n\n\nfn main():\n    print(f(1))\n",
        "thiếu đường trả về",
        1,
    );
}

#[test]
fn question_in_int_fn() {
    fails("fn g() -> Option[int]:\n    return None\n\nfn f() -> int:\n    let x = g()?\n    return x\n\nfn main():\n    print(f())\n", "toán tử `?`", 5);
}

#[test]
fn ref_struct_in_list() {
    fails(
        "ref struct V:\n    s: str\n\nfn main():\n    let xs: list[V] = []\n",
        "không làm phần tử `list`",
        5,
    );
    fails(
        "ref struct V:\n    s: str\n\nstruct W:\n    v: V\n\nfn main():\n    print(1)\n",
        "không làm field",
        5,
    );
}

#[test]
fn mutate_while_iterating() {
    fails(
        "fn main():\n    var xs = [1, 2]\n    for x in xs:\n        xs.push(x)\n",
        "đang duyệt",
        4,
    );
}

#[test]
fn unknown_name_suggests() {
    let (_, r) = run(
        "t.dng",
        "fn main():\n    let count = 1\n    print(cuont)\n",
        "linux",
    );
    let ds = r.err().unwrap();
    assert!(ds[0].msg.contains("tên `cuont` chưa xác định"));
    assert_eq!(ds[0].help.as_deref(), Some("có phải ý bạn là `count`?"));
}

#[test]
fn exclusivity() {
    fails("fn f(a: inout list[int], b: list[int]):\n    a.push(b.len())\n\nfn main():\n    var xs = [1]\n    f(xs, xs)\n", "mượn sửa", 6);
    // Copy args are evaluated first: fine
    let (_, r) = run(
        "t.dng",
        "fn main():\n    var xs = [1]\n    xs.push(xs.len())\n",
        "linux",
    );
    assert!(r.is_ok());
}

#[test]
fn unknown_builtin_method() {
    fails(
        "fn main():\n    let s = \"a\"\n    print(s.foo())\n",
        "kiểu `str` không có method `foo`",
        3,
    );
}

#[test]
fn dict_rules() {
    fails(
        "fn main():\n    let bad = {[1, 2]: \"no\"}\n",
        "kiểu khóa của dict",
        2,
    );
    fails(
        "fn main():\n    let d: dict[float, int] = {}\n",
        "kiểu khóa của dict",
        2,
    );
    fails(
        "fn main():\n    var d = {\"a\": [1]}\n    for k in d:\n        d[\"b\"] = [2]\n",
        "đang duyệt",
        4,
    );
    fails(
        "fn main():\n    var d = {\"a\": [1]}\n    d[\"a\"].push(2)\n",
        "phần tử dict",
        3,
    );
    fails(
        "fn main():\n    let d = {\"a\": 1}\n    d[\"a\"] = 2\n",
        "khai báo bằng `let`",
        3,
    );
    let (_, r) = run("t.dng", "fn main():\n    var d: dict[str, int] = {}\n    d[\"x\"] = 1\n    d[\"x\"] += 2\n    print(d, d.get(\"x\"), d.keys())\n", "linux");
    assert!(r.is_ok());
}

#[test]
fn format_specs() {
    fails("fn main():\n    print(f\"{7:.2}\")\n", "precision", 2);
    fails(
        "fn main():\n    print(f\"{1.5:x}\")\n",
        "chỉ dùng cho số nguyên",
        2,
    );
    fails("fn main():\n    print(f\"{1:q}\")\n", "không hợp lệ", 2);
    let (_, r) = run(
        "t.dng",
        "fn main():\n    let s = \"a\"\n    print(f\"{s:>5}|{3.5:08.2}|{255:x}\")\n",
        "linux",
    );
    assert!(r.is_ok());
}

#[test]
fn generic_bounds_checked_once() {
    fails(
        "fn less[T](a: T, b: T) -> bool:\n    return a < b\n\nfn main():\n    print(1)\n",
        "cần bound `T: Ord`",
        2,
    );
    fails(
        "trait HasName:\n    fn name(self) -> str\ntrait HasValue:\n    fn value(self) -> int\nfn rv[T: HasName](x: T) -> int:\n    return x.value()\nfn main():\n    print(1)\n",
        "không bound nào",
        6,
    );
    let (_, r) = run("t.dng", "fn big[T: Ord](a: T, b: T) -> T:\n    if a < b:\n        return b\n    return a\n\nfn main():\n    print(big(1, 2), big[str](\"a\", \"b\"))\n", "linux");
    assert!(r.is_ok());
}

#[test]
fn recursive_types_rejected() {
    fails(
        "struct Node:\n    value: int\n    next: Node\nfn main():\n    print(1)\n",
        "kích thước vô hạn",
        3,
    );
    fails(
        "enum Tree:\n    Leaf(int)\n    Branch(Option[Tree])\nfn main():\n    print(1)\n",
        "kích thước vô hạn",
        3,
    );
    let (_, r) = run(
        "t.dng",
        "enum Tree:\n    Leaf(int)\n    Node(list[Tree])\nfn main():\n    print(Leaf(1))\n",
        "linux",
    );
    assert!(r.is_ok());
}

#[test]
fn traits_defaults_and_generic_impls() {
    fails("trait S:\n    fn a(self) -> str\n    fn b(self) -> str\nstruct X:\n    v: int\nimpl S for X:\n    fn b(self) -> str:\n        return \"\"\nfn main():\n    print(1)\n", "thiếu method `a`", 6);
    let src = "trait G:
    fn hi(self) -> str:
        return \"hi\"
    fn id(self) -> int
struct Box[T]:
    v: T
impl Box[T]:
    fn get(self) -> T:
        return self.v
impl G for Box[T]:
    fn id(self) -> int:
        return 1
    fn other(self) -> int:
        return 2
fn main():
    let b = Box[int](v=3)
    print(b.get(), b.hi(), b.id())
";
    fails(src, "không có trong trait", 13);
    let ok = src.replace(
        "    fn other(self) -> int:
        return 2
",
        "",
    );
    let (sm, r) = run("t.dng", &ok, "linux");
    if let Err(ds) = r {
        panic!("{}", ds.iter().map(|d| d.render(&sm)).collect::<String>());
    }
}

/// S7 through trait bounds: an unsafe method reached via `T: Tr` (impl method or default method)
/// is callable only inside `unsafe:`; `@safe` lifts it.
#[test]
fn unsafe_methods_through_trait_bounds() {
    let msg = "dùng `unsafe:` mà không có `@safe` nên chỉ gọi được trong `unsafe:`";
    let imp = |attr: &str| {
        format!("trait Tr:\n    fn m(self) -> int\nstruct S:\n    x: int\nimpl Tr for S:\n    {attr}fn m(self) -> int:\n        unsafe:\n            let p = null_ptr[int]()\n        return 1\n")
    };
    let call = "fn f[T: Tr](x: T) -> int:\n    return x.m()\nfn main():\n    print(f(S(1)))\n";
    fails(&format!("{}{call}", imp("")), msg, 11);
    let (_, r) = run("t.dng", &format!("{}{call}", imp("@safe\n    ")), "linux");
    assert!(r.is_ok());
    let inside = "@safe
fn f[T: Tr](x: T) -> int:\n    unsafe:\n        return x.m()\nfn main():\n    print(f(S(1)))\n";
    let (_, r) = run("t.dng", &format!("{}{inside}", imp("")), "linux");
    assert!(r.is_ok());
    // default method
    let def = |attr: &str| {
        format!("trait Tr:\n    {attr}fn m(self) -> int:\n        unsafe:\n            let p = null_ptr[int]()\n        return 1\n    fn n(self) -> int\nstruct S:\n    x: int\nimpl Tr for S:\n    fn n(self) -> int:\n        return 0\n")
    };
    fails(&format!("{}{call}", def("")), msg, 13);
    let (sm, r) = run("t.dng", &format!("{}{call}", def("@safe\n    ")), "linux");
    if let Err(ds) = r {
        panic!("{}", ds.iter().map(|d| d.render(&sm)).collect::<String>())
    }
}
