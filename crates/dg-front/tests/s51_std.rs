//! step 5.1: str/list methods (std/prelude.dg) and `std.math` type-check, and misuse is rejected.
use dg_ast::{Diag, SourceMap};
use dg_front::{compile, Output, TargetInfo};

fn run(src: &str) -> (SourceMap, Result<Output, Vec<Diag>>) {
    let mut sm = SourceMap::default();
    let f = sm.add("t.dg", src);
    let t = TargetInfo {
        os: "linux".into(),
        arch: "x86_64".into(),
    };
    let r = compile(&mut sm, f, &t, None);
    (sm, r)
}

fn ok(src: &str) {
    let (sm, r) = run(src);
    let out =
        r.unwrap_or_else(|ds| panic!("{}", ds.iter().map(|d| d.render(&sm)).collect::<String>()));
    if let Err(es) = dg_ir::validate::validate(&out.program) {
        panic!("invalid IR:\n{}", es.join("\n"));
    }
}

fn fails(src: &str, msg: &str) {
    let (sm, r) = run(src);
    let ds = r.err().expect("expected a diagnostic");
    let all: String = ds.iter().map(|d| d.render(&sm)).collect();
    assert!(all.contains(msg), "missing `{msg}` in:\n{all}");
}

#[test]
fn str_methods_typecheck() {
    ok("fn main():
    let s = \"a b\"
    let w: list[str] = s.split_whitespace()
    let j: str = w.join(\",\")
    let r: str = j.replace(\",\", \";\").to_upper().to_lower().repeat(2)
    let i: Option[int] = r.find(\"a\")
    let f: Option[float] = r.parse_float()
    print(i, f, r.pad_left(5, ' '), r.pad_right(5, '-'))
");
    fails(
        "fn main():\n    print(\"a\".pad_left(3, \"0\"))\n",
        "kiểu không khớp",
    );
}

#[test]
fn list_methods_typecheck() {
    ok("fn main():
    var xs = [3, 1, 2]
    xs.sort()
    xs.sort_by(fn(a: int, b: int): b - a)
    xs.reverse()
    xs.extend([4])
    let c: bool = xs.contains(1)
    let i: Option[int] = xs.index_of(1)
    let m: list[str] = xs.map(fn(x): f\"{x}\")
    let f: list[int] = xs.filter(fn(x): x > 1)
    let s: int = xs.reduce(0, fn(a, x): a + x)
    print(c, i, m, f, s, xs.any(fn(x): x > 1), xs.all(fn(x): x > 1))
");
}

#[test]
fn list_method_misuse_is_rejected() {
    let p = "struct P:\n    a: int\nfn main():\n    var xs = [P(a=1)]\n";
    fails(&format!("{p}    xs.sort()\n"), "Ord");
    ok(&format!("{p}    print(xs.contains(P(a=1)))\n"));
    fails(
        "fn main():\n    let f: fn(int) -> int = fn(x): x\n    print([f].contains(f))\n",
        "Eq",
    );
    fails(
        "fn main():\n    var xs = [1]\n    xs.sort_by(fn(a: int): a)\n",
        "lambda có 1 tham số",
    );
    fails(
        "fn main():\n    let xs = [1]\n    xs.sort()\n",
        "khai báo bằng `let`",
    );
}

#[test]
fn math_module() {
    ok("import std.math

fn main():
    let x: float = math.sin(math.PI) + math.pow(2.0, 3.0) + math.floor(1.5) + math.min(1.0, 2.0)
    let g: int = math.gcd(12, 18) + math.clamp(5, 0, 3) + math.max(1, 2)
    print(x, g, math.E)
");
}
