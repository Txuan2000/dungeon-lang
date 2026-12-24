//! `@export_python` end to end: Dungeon source -> IR -> C (`-DDG_ALLOC_CHECK`) -> extension module
//! -> real Python. Skips when python or a C compiler is missing.
mod pyharness;
use pyharness::*;

const TYPES: &str = r#"
struct Point:
    x: int
    y: float

struct Player:
    name: str
    pos: Point
    tags: list[str]
    score: Option[int]

@export_python
fn count(d: dict[str, int]) -> int:
    var total = 0
    for k in d.keys():
        total += d[k]
    return total

@export_python
fn invert(d: dict[int, str]) -> dict[str, int]:
    var out: dict[str, int] = {}
    for k in d.keys():
        out.insert(d[k], k)
    return out

@export_python
fn nested(d: dict[str, list[int]]) -> dict[str, list[int]]:
    var out: dict[str, list[int]] = {}
    for k in d.keys():
        var v = d[k]
        v.push(0)
        out.insert(k, v)
    return out

@export_python
fn swap(t: (int, str)) -> (str, int):
    return (t.1, t.0)

@export_python
fn grid(g: list[list[int]]) -> list[list[int]]:
    var out: list[list[int]] = []
    for row in g:
        var r: list[int] = []
        for x in row:
            r.push(x * 2)
        out.push(r)
    return out

@export_python
fn half(n: int) -> Option[int]:
    if n % 2 == 0:
        return Some(n / 2)
    return None

@export_python
fn maybe_len(s: Option[str]) -> int:
    match s:
        Some(v) => return v.len()
        None => return -1
    return 0

@export_python
fn bump(p: Player) -> Player:
    var q = Player(name=p.name + "!", pos=Point(x=p.pos.x + 1, y=p.pos.y * 2.0), tags=p.tags, score=None)
    q.tags.push("bumped")
    return q

@export_python
fn mk(name: str) -> Player:
    return Player(name=name, pos=Point(x=1, y=2.5), tags=["a", "b"], score=Some(7))

@export_python
fn pts(ps: list[Point]) -> dict[str, Point]:
    var out: dict[str, Point] = {}
    for p in ps:
        out.insert(f"{p.x}", Point(x=p.x, y=p.y))
    return out
"#;

const TYPES_SCRIPT: &str = r#"
import sys
sys.path.insert(0, sys.argv[1])
import tmod as m
base = m._dg_live_allocs()
def err(f, *a):
    try:
        print(f(*a))
    except Exception as e:
        print(type(e).__name__, e)
print(m.count({"a": 1, "b": 2}), m.count({}))
print(m.invert({1: "x", 2: "y"}))
print(m.nested({"a": [1, 2]}))
print(m.swap((1, "z")))
print(m.grid([[1, 2], [3], []]))
print(m.half(4), m.half(3))
print(m.maybe_len(None), m.maybe_len("héé"))
p = m.mk("dung")
print(p)
print(m.bump(p))
print(m.pts([{"x": 1, "y": 2.0}, {"x": 3, "y": 4.5}]))
err(m.count, [1])
err(m.swap, (1,))
err(m.swap, [1, "a"])
err(m.bump, {"name": "a"})
err(m.bump, dict(p, extra=1))
q = dict(p); del q["pos"]; err(m.bump, q)
q = dict(p); q["pos"] = {"x": 1}; err(m.bump, q)
q = dict(p); q["pos"] = {"x": 1, "y": 2, "z": 3}; err(m.bump, q)
q = dict(p); q[5] = 1; err(m.bump, q)
for f, a in [(m.count, {"a": "x"}), (m.swap, (1, 2)), (m.maybe_len, 5), (m.grid, [[1], ["x"]]),
             (m.invert, {1: "ok", 2: 3}), (m.bump, dict(p, tags=["a", 5]))]:
    try:
        f(a)
        print("no error")
    except TypeError:
        print("TypeError")
print("leaked", m._dg_live_allocs() - base)
"#;

const TYPES_OUT: &str = "3 0
{'x': 1, 'y': 2}
{'a': [1, 2, 0]}
('z', 1)
[[2, 4], [6], []]
2 None
-1 5
{'name': 'dung', 'pos': {'x': 1, 'y': 2.5}, 'tags': ['a', 'b'], 'score': 7}
{'name': 'dung!', 'pos': {'x': 2, 'y': 5.0}, 'tags': ['a', 'b', 'bumped'], 'score': None}
{'1': {'x': 1, 'y': 2.0}, '3': {'x': 3, 'y': 4.5}}
TypeError cần dict
TypeError tuple cần đúng 2 phần tử
TypeError cần tuple
TypeError thiếu khóa `pos`
TypeError khóa lạ `extra` của `Player`
TypeError thiếu khóa `pos`
TypeError thiếu khóa `y`
TypeError khóa lạ `z` của `Point`
TypeError khóa phải là str, trong `Player`
TypeError
TypeError
TypeError
TypeError
TypeError
TypeError
leaked 0
";

fn run_module(name: &str, c: &str, script: &str) -> Option<(bool, String, String)> {
    let py = python()?;
    let dir = std::path::PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join(format!("py_{name}"));
    build_module(&dir, name, c)?;
    Some(run_script(py, &dir, script))
}

#[test]
fn types_roundtrip_errors_and_no_leaks() {
    let c = emit_from_source(TYPES, "tmod");
    assert_eq!(c, emit_from_source(TYPES, "tmod"), "deterministic");
    let Some((ok, out, err)) = run_module("tmod", &c, TYPES_SCRIPT) else {
        return;
    };
    assert!(ok, "script failed:\n{out}\n{err}");
    assert_eq!(out, TYPES_OUT);
}

#[test]
fn unsupported_export_types_are_refused() {
    for (sig, what) in [
        ("x: dict[bool, int]", "bool key"),
        ("x: dict[float, int]", "float key"),
        ("x: Option[Option[int]]", "nested option"),
        ("x: Shape", "enum"),
        ("x: Tree", "recursive struct"),
        ("x: list[i32]", "i32"),
        ("x: Result[int, str]", "result"),
    ] {
        let src = format!(
            "enum Shape:\n    Dot\n    Line(int)\n\nstruct Tree:\n    kids: list[Tree]\n\n@export_python\nfn f({sig}) -> int:\n    return 0\n"
        );
        let e = front_errors(&src);
        assert!(
            e.contains("không dùng được với `@export_python`"),
            "{what}: {e}"
        );
    }
    let ok = "struct P:\n    a: int\n\n@export_python\nfn f(x: Option[P], y: dict[int, list[(int, str)]]) -> list[Option[str]]:\n    return []\n";
    assert_eq!(front_errors(ok), "");
}

const LEAK: &str = r#"
fn two(a: owned str, k: int) -> int:
    return a.len() + k

fn inner(s: owned str, xs: owned list[str], n: int) -> int:
    let t = s + "x"
    var ys = xs
    ys.push(t)
    return ys.len() / n

fn middle(s: str, n: int) -> int:
    var xs: list[str] = []
    xs.push(s + "1")
    xs.push(s + "2")
    return inner(s + "!", xs, n) + 1

@export_python
fn deep(s: str, d: dict[str, list[int]], n: int) -> int:
    var m: dict[str, str] = {}
    m.insert(s, s + s)
    let r = middle(s, n) + d.len()
    return r

@export_python
fn pending(s: str, n: int) -> int:
    return two(s + "!", 10 / n)

@export_python
fn crash(xs: list[str], d: dict[str, list[int]], n: int) -> list[str]:
    var out: list[str] = []
    for x in xs:
        out.push(x + x)
    var copy = d
    let t = out.len() + 10 / n
    return out

@export_python
fn fine(xs: list[str], n: int) -> int:
    return deep("ok", {"k": [1, 2]}, n) + crash(xs, {}, n).len()
"#;

const LEAK_SCRIPT: &str = r#"
import sys
sys.path.insert(0, sys.argv[1])
import lmod as m
xs = ["a" * 50, "b" * 50, "c"]
d = {"k": [1, 2, 3], "j": []}
def live():
    return m._dg_live_allocs()
base = live()
def boom(f, *a):
    try:
        f(*a)
    except RuntimeError as e:
        assert str(e).startswith("panic: chia cho 0\n  tại "), e
        return
    raise AssertionError("no panic")
assert m.fine(xs, 2) == 6
assert live() == base
for i in range(1000):
    boom(m.crash, xs, d, 0)
    boom(m.deep, "hello", d, 0)
    boom(m.pending, "hello world", 0)
    boom(m.fine, xs, 0)
print("leaked", live() - base)
"#;

#[test]
fn panicking_export_leaks_nothing() {
    let c = emit_from_source(LEAK, "lmod");
    assert!(
        c.contains("DG_FR_ENTER(dg_fd"),
        "exports register cleanup frames"
    );
    let Some((ok, out, err)) = run_module("lmod", &c, LEAK_SCRIPT) else {
        return;
    };
    assert!(ok, "script failed:\n{out}\n{err}");
    assert_eq!(out, "leaked 0\n");
    // Control: without the unwind the same script leaks (proves the check can see a leak).
    let off = c
        .replace("dg_fr_unwind(dg_py_base);", "dg_fr_top = dg_py_base;")
        .replace("lmod", "lmod_off");
    let script = LEAK_SCRIPT.replace("lmod", "lmod_off");
    let (ok, out, _) = run_module("lmod_off", &off, &script).unwrap();
    assert!(ok);
    assert_ne!(out, "leaked 0\n", "control build must leak");
}

#[test]
fn programs_without_exports_or_callbacks_register_nothing() {
    let src = "fn f(s: str) -> str:\n    return s + s\n\nfn main():\n    print(f(\"a\"))\n";
    let mut sm = dg_ast::SourceMap::default();
    let id = sm.add("t.dg", src);
    let t = dg_front::TargetInfo {
        os: std::env::consts::OS.to_string(),
        arch: std::env::consts::ARCH.to_string(),
    };
    let out = dg_front::compile(&mut sm, id, &t, None).unwrap_or_else(|_| panic!("compile"));
    let c = dg_cgen::emit_c(&out.program);
    assert!(!c.contains("DG_FR_ENTER(dg_fd"));
}

/// Every argument shape and several frame shapes (methods, closures, loops, match payloads, early
/// return, nested calls) abort with a panic; live allocations must return to the baseline.
const SHAPES: &str = r#"
struct Player:
    name: str
    tags: list[str]
    score: Option[int]

impl Player:
    fn tagged(self, n: int) -> str:
        let t = self.name + "-" + self.tags[0]
        return t + f"{10 / n}"

fn deep(s: owned str, k: int, n: int) -> int:
    let t = s + "!"
    if k == 0:
        return t.len() + 10 / n
    return deep(t, k - 1, n)

@export_python
fn tup(t: (int, str), o: Option[str], n: int) -> int:
    let a = t.1 + "x"
    match o:
        Some(v) => return v.len() + a.len() + 10 / n
        None => return a.len() + 10 / n
    return 0

@export_python
fn strct(p: Player, n: int) -> int:
    let s = p.tagged(n)
    return s.len()

@export_python
fn looped(xs: list[str], d: dict[int, str], n: int) -> int:
    var total = 0
    var i = 0
    while i < 50:
        let s = xs[0] + f"{i}"
        var acc: list[str] = [s, s + s]
        for x in xs:
            acc.push(x + s)
            if i == 40:
                total += 10 / n
        total += acc.len()
        i += 1
        if i == 45:
            break
    return total + d.len()

@export_python
fn clos(xs: list[str], n: int) -> int:
    let pre = xs[0] + "p"
    let f = fn(x: str): x + pre + f"{10 / n}"
    var t = 0
    for x in xs:
        t += f(x).len()
    return t

@export_python
fn nest(s: str, n: int) -> list[str]:
    let r = deep(s, 5, n)
    return [s, f"{r}"]

@export_python
fn early(xs: list[str], n: int) -> int:
    if n == 1:
        return xs.len()
    let c = xs
    return c.len() + 10 / n
"#;

const SHAPES_SCRIPT: &str = r#"
import sys
sys.path.insert(0, sys.argv[1])
import smod as m
live = m._dg_live_allocs
p = {"name": "dung", "tags": ["t1", "t2"], "score": 3}
xs = ["a" * 40, "b" * 40]
d = {1: "x" * 30, 2: "y"}
calls = [
    lambda n: m.tup((1, "q" * 20), "opt", n),
    lambda n: m.tup((1, "q" * 20), None, n),
    lambda n: m.strct(p, n),
    lambda n: m.looped(xs, d, n),
    lambda n: m.clos(xs, n),
    lambda n: m.nest("hello", n),
    lambda n: m.early(xs, n),
]
for c in calls:
    c(1); c(2)
base = live()
for c in calls:
    c(1); c(2)
assert live() == base, "ok calls leak"
for i in range(300):
    for c in calls:
        if c is not calls[-1] or i % 2:
            try:
                c(0)
            except RuntimeError as e:
                assert str(e).startswith("panic: chia cho 0\n  tại "), e
            else:
                raise AssertionError("no panic")
print("leaked", live() - base)
"#;

#[test]
fn panic_unwind_covers_every_argument_and_frame_shape() {
    let c = emit_from_source(SHAPES, "smod");
    let Some((ok, out, err)) = run_module("smod", &c, SHAPES_SCRIPT) else {
        return;
    };
    assert!(ok, "script failed:\n{out}\n{err}");
    assert_eq!(out, "leaked 0\n");
}

#[test]
fn panic_unwind_controls_and_backtrace_balance() {
    let c = emit_from_source(SHAPES, "smodc");
    // Control: without the unwind the same script leaks (the check can see a leak).
    let off = c.replace("dg_fr_unwind(dg_py_base);", "dg_fr_top = dg_py_base;");
    let script = SHAPES_SCRIPT.replace("smod", "smodc");
    let Some((ok, out, _)) = run_module("smodc", &off, &script) else {
        return;
    };
    assert!(ok);
    assert_ne!(out, "leaked 0\n", "control build must leak");
    // Debug-build shadow stack (`DG_BT`): balanced again after every caught panic.
    let bt = format!("#define DG_BT 1\n{c}").replace("smodc", "smodb");
    let script = SHAPES_SCRIPT.replace("smod", "smodb") + "print('bt', m._dg_bt_depth())\n";
    let (ok, out, err) = run_module("smodb", &bt, &script).unwrap();
    assert!(ok, "script failed:\n{out}\n{err}");
    assert_eq!(out, "leaked 0\nbt 0\n");
}
