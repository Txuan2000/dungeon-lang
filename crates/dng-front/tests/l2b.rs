//! Language limits removed in L2b: traits with type parameters, trait methods taking `fn`
//! parameters, `+ Send` closure types, printing values that hold a `fn`, library files.
use dng_ast::{Diag, Severity, SourceMap};
use dng_front::{compile_with, Loaders, Mode, Output, TargetInfo};

fn run_mode(src: &str, mode: Mode) -> (SourceMap, Result<Output, Vec<Diag>>) {
    let mut sm = SourceMap::default();
    let f = sm.add("t.dng", src);
    let t = TargetInfo {
        os: "linux".into(),
        arch: "x86_64".into(),
    };
    let r = compile_with(&mut sm, f, &t, Loaders::default(), mode);
    (sm, r)
}

fn ok(src: &str) -> Output {
    let (sm, r) = run_mode(src, Mode::Normal);
    let out =
        r.unwrap_or_else(|ds| panic!("{}", ds.iter().map(|d| d.render(&sm)).collect::<String>()));
    if let Err(es) = dng_ir::validate::validate(&out.program) {
        panic!("invalid IR:\n{}", es.join("\n"));
    }
    out
}

fn fails(src: &str, msg: &str, line: usize) {
    let (sm, r) = run_mode(src, Mode::Normal);
    let ds = r
        .err()
        .unwrap_or_else(|| panic!("expected `{msg}`, compiled fine:\n{src}"));
    let all: String = ds.iter().map(|d| d.render(&sm)).collect();
    assert!(
        ds.iter().any(|d| d.severity == Severity::Error
            && d.msg.contains(msg)
            && sm.line_col(d.span.file, d.span.lo).0 == line),
        "no error `{msg}` at line {line}:\n{all}"
    );
}

const FROM: &str = "trait From[T]:
    fn from(x: T) -> Self

struct Meters:
    v: int

impl From[int] for Meters:
    fn from(x: int) -> Meters:
        return Meters(v=x)

impl From[str] for Meters:
    fn from(x: str) -> Self:
        return Meters(v=x.len())
";

#[test]
fn trait_with_type_parameter_resolves_by_argument() {
    let src = format!(
        "{FROM}
fn make[U: From[int]](n: int) -> U:
    return U.from(n)

fn main():
    let a = Meters.from(3)
    let b = Meters.from(\"abc\")
    let c: Meters = make(7)
    print(a.v + b.v + c.v)
"
    );
    ok(&src);
}

#[test]
fn bound_with_wrong_trait_argument_is_rejected() {
    let src = format!(
        "{FROM}
fn make[U: From[float]](n: float) -> U:
    return U.from(n)

fn main():
    let c: Meters = make(1.5)
    print(c.v)
"
    );
    fails(&src, "không thỏa ràng buộc `U: From[float]`", 19);
}

#[test]
fn duplicate_impl_for_same_arguments_is_rejected() {
    let src = format!(
        "{FROM}
impl From[int] for Meters:
    fn from(x: int) -> Meters:
        return Meters(v=0)

fn main():
    print(1)
"
    );
    fails(&src, "`From[int]` đã được impl cho `Meters`", 15);
}

#[test]
fn generic_trait_arity_and_signature_are_checked() {
    let few = "trait From[T]:
    fn from(x: T) -> Self

struct M:
    v: int

impl From for M:
    fn from(x: int) -> M:
        return M(v=x)

fn main():
    print(1)
";
    fails(few, "cần 1 tham số kiểu", 7);
    let sig = "trait From[T]:
    fn from(x: T) -> Self

struct M:
    v: int

impl From[int] for M:
    fn from(x: str) -> M:
        return M(v=1)

fn main():
    print(1)
";
    fails(sig, "không khớp chữ ký", 8);
}

#[test]
fn overload_chosen_only_by_return_type_is_ambiguous() {
    let src = "trait Conv[T]:
    fn conv(self) -> T

struct M:
    v: int

impl Conv[int] for M:
    fn conv(self) -> int:
        return self.v

impl Conv[str] for M:
    fn conv(self) -> str:
        return \"m\"

fn main():
    let m = M(v=1)
    let n: int = m.conv()
    print(n)
";
    fails(src, "mơ hồ", 17);
}

#[test]
fn bound_picks_the_matching_overload_inside_a_generic() {
    let src = "trait Conv[T]:
    fn conv(self) -> T

struct M:
    v: int

impl Conv[int] for M:
    fn conv(self) -> int:
        return self.v

impl Conv[str] for M:
    fn conv(self) -> str:
        return \"m\"

fn as_int[C: Conv[int]](c: C) -> int:
    return c.conv()

fn as_str[C: Conv[str]](c: C) -> str:
    return c.conv()

fn main():
    let m = M(v=1)
    print(as_int(m))
    print(as_str(m))
";
    ok(src);
}

#[test]
fn trait_method_may_take_fn_parameters() {
    ok("trait Visitor:
    fn each(self, f: fn(int))

struct Bag:
    xs: list[int]

impl Visitor for Bag:
    fn each(self, f: fn(int)):
        for x in self.xs:
            f(x)

fn walk[V: Visitor](v: V, g: fn(int)):
    v.each(g)
    v.each(fn(x: int): print(x))

fn main():
    let b = Bag(xs=[1, 2])
    b.each(fn(x): print(x))
    walk(b, fn(x): print(-x))
");
}

#[test]
fn send_closure_types() {
    // a `+ Send` closure may cross to a thread from a list element / return / field
    ok("import std.thread

struct Job:
    run: fn() -> int + Send

fn make(n: int) -> fn() -> int + Send:
    return fn(): n * 2

fn main():
    let fs: list[fn() -> int + Send] = [make(1), fn(): 40]
    let j = Job(run=make(3))
    let r = thread.scope(fn(s):
        let a = s.spawn(fs[0])
        let b = s.spawn(j.run)
        return a.join() + b.join()
    )
    print(r)
");
    // a plain `fn` value is not Send, wherever it comes from
    fails(
        "import std.thread

fn main():
    let fs = [fn(): 1]
    thread.scope(fn(s):
        s.spawn(fs[0])
    )
",
        "không thỏa `Send`",
        6,
    );
    // plain -> `+ Send` needs a proof: a parameter closure has none
    fails(
        "fn keep(f: owned fn(int) -> int) -> fn(int) -> int + Send:
    return f

fn main():
    print(1)
",
        "sai kiểu trả về",
        2,
    );
    // a lambda made for a `+ Send` type captures only Send values
    fails(
        "fn wrap(g: owned fn(int) -> int) -> fn(int) -> int + Send:
    return fn(x: int): g(x)

fn main():
    print(1)
",
        "không thỏa `Send`",
        2,
    );
    // `let f = fn...` is provably Send when its captures are
    ok("import std.thread

fn call_send(f: owned fn() -> int + Send) -> int:
    return f()

fn main():
    let k = 4
    let f = fn(): k + 1
    print(call_send(f))
");
}

#[test]
fn values_holding_a_fn_cannot_be_printed() {
    let hook = "struct Hook:
    cb: fn(int) -> int

enum A:
    Run(fn() -> int)
    Idle
";
    for use_ in [
        "print(h)",
        "print(f\"{[h]}\")",
        "print(f\"{(1, h)}\")",
        "print(a)",
    ] {
        let src = format!(
            "{hook}
fn main():
    let h = Hook(cb=fn(x: int): x)
    let a = A.Run(fn(): 1)
    {use_}
"
        );
        fails(&src, "không in được giá trị kiểu", 11);
    }
}

#[test]
fn file_without_main_checks_as_library() {
    let src = "fn helper(a: int) -> int:\n    return a + 1\n";
    let (_, r) = run_mode(src, Mode::Library);
    assert!(r.is_ok());
    let (_, r) = run_mode(src, Mode::Normal);
    assert!(r.is_err());
    let (sm, r) = run_mode("fn helper() -> int:\n    return \"x\"\n", Mode::Library);
    let ds = r.err().expect("type error is still an error");
    assert!(ds[0].render(&sm).contains("kiểu"));
}
