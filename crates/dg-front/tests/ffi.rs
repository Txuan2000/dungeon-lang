//! Phase 3 (C FFI) frontend: `import c` via a fake header callback returning a hand-written
//! binding in the DESIGN.md format.
use dg_ast::{Diag, Severity, SourceMap};
use dg_front::{analyze, compile, Output, TargetInfo};
use dg_ir::{IntTy, Ty};
use std::cell::RefCell;

const BINDING: &str = r#"# binding sinh tự động từ "raylib.h" bởi zig translate-c 0.17.1 — không sửa tay

@c_type("Color")
struct Color:
    r: u8
    g: u8
    b: u8
    a: u8

@c_type("Vector2")
struct Vector2:
    x: f32
    y: f32

@c_type("Camera3D")
struct Camera3D:
    position: Vector2
    fovy: f32

@c_type("Mesh")
@c_partial
struct Mesh:
    vertexCount: i32

@c_type("struct sqlite3")
struct sqlite3

@extern("InitWindow")
fn InitWindow(width: i32, height: i32, title: str)

@extern("WindowShouldClose")
fn WindowShouldClose() -> bool

@extern("ClearBackground")
fn ClearBackground(color: Color)

@extern("UpdateCamera")
fn UpdateCamera(camera: inout Camera3D, mode: i32)

@extern("GetMonitorName")
fn GetMonitorName(monitor: i32) -> ptr[u8]

@extern("sqlite3_open")
fn sqlite3_open(filename: str, db: ptr[ptr[sqlite3]]) -> i32

const KEY_RIGHT: i32 = 262
const KEY_NULL: i32 = -1
const RAYWHITE: Color = Color(r=245, g=245, b=245, a=255)
const PI_F: f32 = 3.14159
const RAYLIB_VERSION: str = "5.5"
"#;

fn target() -> TargetInfo {
    TargetInfo {
        os: "linux".into(),
        arch: "x86_64".into(),
    }
}

/// Compile with the fake callback; also returns the headers the callback was asked for.
fn run(src: &str) -> (SourceMap, Result<Output, Vec<Diag>>, Vec<String>) {
    let asked = RefCell::new(vec![]);
    let cb = |h: &str| -> Result<dg_front::CBinding, String> {
        asked.borrow_mut().push(h.to_string());
        match h {
            "raylib.h" => Ok(BINDING.into()),
            _ => Err("không tìm thấy file".into()),
        }
    };
    let mut sm = SourceMap::default();
    let f = sm.add("t.dg", src);
    let r = compile(&mut sm, f, &target(), Some(&cb));
    (sm, r, asked.into_inner())
}

fn ok(src: &str) -> Output {
    let (sm, r, _) = run(src);
    r.unwrap_or_else(|ds| panic!("{}", ds.iter().map(|d| d.render(&sm)).collect::<String>()))
}

/// Must fail with an error containing `msg` (and `help` if given) at 1-based `line`.
fn fails(src: &str, msg: &str, help: Option<&str>, line: usize) {
    let (sm, r, _) = run(src);
    let ds = r
        .err()
        .unwrap_or_else(|| panic!("expected `{msg}`, compiled fine:\n{src}"));
    let all: String = ds.iter().map(|d| d.render(&sm)).collect();
    assert!(
        ds.iter().any(|d| d.severity == Severity::Error
            && d.msg.contains(msg)
            && help.is_none_or(|h| d.help.as_deref() == Some(h))
            && sm.line_col(d.span.file, d.span.lo).0 == line),
        "expected `{msg}` at line {line}, got:\n{all}"
    );
}

const PRELUDE: &str = "import c \"raylib.h\"\n";

#[test]
fn bindings_lower_to_c_abi_ir() {
    let out = ok(r#"import c "raylib.h"

@safe
fn open(w: int, title: str):
    unsafe:
        InitWindow(w.to_i32(), 450, title)

fn take(c: owned Color) -> u8:
    return c.r

fn main():
    open(800, "x")
    var cam = Camera3D(position=Vector2(x=1.0, y=2.0), fovy=45.0)
    cam.fovy = 50.0
    let c = RAYWHITE
    let r = take(c)
    print(c, r, KEY_RIGHT, KEY_NULL, PI_F, RAYLIB_VERSION, cam.position.x)
    var p: ptr[i32] = null_ptr()
    let db = null_ptr[sqlite3]()
    var xs = [1, 2, 3]
    print(p.is_null(), db.is_null())
    unsafe:
        UpdateCamera(cam, KEY_RIGHT)
        ClearBackground(RAYWHITE)
        let name = GetMonitorName(0).to_str()
        p = xs.as_ptr()
        p.write(5)
        let v = p.offset(1).read()
        print(name, v)
"#);
    let p = &out.program;
    if let Err(es) = dg_ir::validate::validate(p) {
        panic!(
            "invalid IR:
{}",
            es.join(
                "
"
            )
        );
    }
    assert_eq!(p.c_headers, ["raylib.h"]);
    // only the C functions that are called are lowered
    let c_fns: Vec<_> = p.funcs.iter().filter(|f| f.c_abi).collect();
    let mut names: Vec<_> = c_fns.iter().map(|f| f.name.as_str()).collect();
    names.sort();
    assert_eq!(
        names,
        [
            "ClearBackground",
            "GetMonitorName",
            "InitWindow",
            "UpdateCamera"
        ]
    );
    let init = c_fns.iter().find(|f| f.name == "InitWindow").unwrap();
    assert_eq!(init.extern_c.as_deref(), Some("InitWindow"));
    let pty: Vec<_> = init.params.iter().map(|l| &init.locals[*l].ty).collect();
    assert_eq!(pty, [&Ty::Int(IntTy::I32), &Ty::Int(IntTy::I32), &Ty::Str]);
    let upd = c_fns.iter().find(|f| f.name == "UpdateCamera").unwrap();
    assert!(matches!(&upd.locals[upd.params[0]].ty, Ty::Ref(t) if matches!(**t, Ty::Adt(_))));
    let clear = c_fns.iter().find(|f| f.name == "ClearBackground").unwrap();
    assert!(matches!(clear.locals[clear.params[0]].ty, Ty::Adt(_)));
    let gm = c_fns.iter().find(|f| f.name == "GetMonitorName").unwrap();
    assert_eq!(gm.ret, Ty::Ptr(Box::new(Ty::Int(IntTy::U8))));
    let c_types: Vec<_> = p.types.iter().filter_map(|t| t.c_name.as_deref()).collect();
    for n in ["Color", "Vector2", "Camera3D"] {
        assert!(c_types.contains(&n), "{c_types:?}");
    }
    let main = format!("{:?}", p.funcs[p.entry]);
    for needle in [
        "PtrIsNull",
        "PtrRead",
        "PtrWrite",
        "PtrOffset",
        "PtrToStr",
        "ListAsPtr",
        "Zero(Ptr(Int(I32)))",
        "Int(262, I32)",
        "Int(-1, I32)",
        "Float(3.14159, F32)",
        "Str(\"5.5\")",
        "Int(245, U8)",
    ] {
        assert!(main.contains(needle), "missing {needle} in main IR");
    }
    // C structs are Copy: never cloned or dropped
    let m = &p.funcs[p.entry];
    let c_locals: Vec<_> = (0..m.locals.len())
        .filter(|l| matches!(m.locals[*l].ty, Ty::Adt(t) if p.types[t].c_name.is_some()))
        .collect();
    assert!(!c_locals.is_empty());
    for l in c_locals {
        assert!(
            !main.contains(&format!("Drop(Local({l}))")),
            "C struct local {l} dropped"
        );
    }
    assert!(!main.contains("Clone("));
}

#[test]
fn alias_and_bare_names() {
    let out = ok(r#"import c "raylib.h" as rl
import c "raylib.h"

fn main():
    let c: rl.Color = rl.RAYWHITE
    let d = rl.Color(r=1, g=2, b=3, a=rl.RAYWHITE.a)
    unsafe:
        rl.ClearBackground(c)
        ClearBackground(d)
    print(rl.KEY_RIGHT + KEY_RIGHT, RAYWHITE.r)
"#);
    assert_eq!(out.program.c_headers, ["raylib.h"]);
    let (_, _, asked) =
        run("import c \"raylib.h\" as rl\nimport c \"raylib.h\"\nfn main():\n    print(1)\n");
    assert_eq!(asked, ["raylib.h"], "callback once per distinct header");
    // alias only: bare names are not visible
    fails(
        "import c \"raylib.h\" as rl\nfn main():\n    print(KEY_RIGHT)\n",
        "tên `KEY_RIGHT` chưa xác định",
        None,
        3,
    );
    // local items win over bare binding names (and are not C calls)
    ok(&format!(
        "{PRELUDE}fn InitWindow():\n    print(1)\n\nfn main():\n    InitWindow()\n"
    ));
}

#[test]
fn unsafe_rules() {
    let c_help = "bọc lời gọi trong `unsafe:` bên trong một hàm `@safe`";
    fails(
        &format!("{PRELUDE}fn main():\n    InitWindow(1, 2, \"x\")\n"),
        "gọi hàm C `InitWindow` phải nằm trong khối `unsafe:`",
        Some(c_help),
        3,
    );
    fails(
        &format!("{PRELUDE}import c \"raylib.h\" as rl\nfn main():\n    let b = rl.WindowShouldClose()\n"),
        "gọi hàm C `WindowShouldClose` phải nằm trong khối `unsafe:`",
        Some(c_help),
        4,
    );
    for (op, call) in [
        ("read", "p.read()"),
        ("write", "p.write(1)"),
        ("offset", "p.offset(1)"),
        ("to_str", "q.to_str()"),
        ("as_ptr", "xs.as_ptr()"),
    ] {
        fails(
            &format!("{PRELUDE}fn main():\n    let p: ptr[i32] = null_ptr()\n    let q: ptr[u8] = null_ptr()\n    let xs = [1]\n    let x = {call}\n"),
            &format!("thao tác `{op}` trên con trỏ phải nằm trong khối `unsafe:`"),
            None,
            6,
        );
    }
    let unsafe_fn = "fn f():\n    unsafe:\n        print(1)\n\n";
    fails(
        &format!("{unsafe_fn}fn main():\n    f()\n"),
        "hàm `f` dùng `unsafe:` mà không có `@safe` nên chỉ gọi được trong `unsafe:`",
        Some("thêm `@safe` trước `fn f` nếu hàm đã tự kiểm tra mọi điều kiện an toàn"),
        6,
    );
    ok(&format!(
        "{unsafe_fn}fn main():\n    unsafe:\n        f()\n"
    ));
    ok(&format!("@safe\n{unsafe_fn}fn main():\n    f()\n"));
    // the rule is lexical: nested blocks inside `unsafe:` count, code after it does not
    fails(
        &format!("{PRELUDE}fn main():\n    unsafe:\n        if true:\n            InitWindow(1, 2, \"x\")\n    InitWindow(1, 2, \"x\")\n"),
        "gọi hàm C",
        None,
        6,
    );
    // redundant @safe: warning only
    let out = ok("@safe\nfn g():\n    print(1)\n\nfn main():\n    g()\n");
    assert!(out
        .warnings
        .iter()
        .any(|d| d.severity == Severity::Warning
            && d.msg == "`@safe` thừa: hàm không có khối `unsafe:`"));
}

#[test]
fn c_struct_rules() {
    fails(
        &format!("{PRELUDE}fn main():\n    let m = Mesh(vertexCount=1)\n"),
        "struct C `Mesh` không tạo được từ Dungeon",
        None,
        3,
    );
    fails(
        &format!("{PRELUDE}fn main():\n    let s = sqlite3()\n"),
        "struct C `sqlite3` không tạo được từ Dungeon",
        None,
        3,
    );
    fails(
        &format!("{PRELUDE}fn f(db: sqlite3):\n    print(1)\n\nfn main():\n    print(1)\n"),
        "struct C `sqlite3` là kiểu opaque, chỉ dùng được sau `ptr[...]`",
        Some("viết `ptr[sqlite3]`"),
        2,
    );
    fails(
        &format!("{PRELUDE}fn main():\n    let c = Color(r=1, g=2, b=3)\n"),
        "thiếu field `a`",
        None,
        3,
    );
    fails(
        &format!("{PRELUDE}fn main():\n    let p: ptr[str] = null_ptr()\n"),
        "con trỏ chỉ trỏ tới số, bool, `ptr` hoặc struct C",
        None,
        3,
    );
    fails(
        &format!("{PRELUDE}fn main():\n    let p = null_ptr()\n"),
        "không suy luận được kiểu",
        None,
        3,
    );
    fails(
        &format!("{PRELUDE}fn main():\n    let db = null_ptr[sqlite3]()\n    unsafe:\n        let x = db.read()\n"),
        "`sqlite3` là kiểu opaque",
        None,
        5,
    );
    // opaque behind ptr: fine, and passes to C
    ok(&format!("{PRELUDE}fn main():\n    var db = null_ptr[sqlite3]()\n    var slot = [db]\n    unsafe:\n        let rc = sqlite3_open(\"a.db\", slot.as_ptr())\n"));
}

#[test]
fn binding_only_syntax_rejected_in_user_code() {
    fails(
        "const X: int = 1\nfn main():\n    print(1)\n",
        "`const` chưa hỗ trợ trong mã Dungeon",
        None,
        1,
    );
    fails(
        "@c_type(\"Color\")\nstruct Color:\n    r: u8\nfn main():\n    print(1)\n",
        "`@c_type` chỉ dùng trong binding C",
        None,
        1,
    );
    fails(
        "struct Foo\nfn main():\n    print(1)\n",
        "struct `Foo` thiếu thân",
        None,
        1,
    );
    fails(
        "@extern(\"puts\")\nfn puts(s: str) -> i32\nfn main():\n    print(1)\n",
        "`@extern` chỉ dùng trong thư viện chuẩn",
        None,
        1,
    );
}

#[test]
fn header_callback_errors() {
    fails(
        "import c \"nope.h\"\nfn main():\n    print(1)\n",
        "không nạp được header C \"nope.h\": không tìm thấy file",
        None,
        1,
    );
    let mut sm = SourceMap::default();
    let f = sm.add(
        "t.dg",
        "fn main():\n    print(1)\n\nimport c \"raylib.h\"\n",
    );
    let ds = compile(&mut sm, f, &target(), None).err().unwrap();
    assert_eq!(ds.len(), 1);
    assert!(ds[0].msg.contains("không nạp được header C \"raylib.h\""));
    assert_eq!(sm.line_col(f, ds[0].span.lo).0, 4);
}

#[test]
fn hover_on_c_function() {
    let src = format!("{PRELUDE}fn main():\n    unsafe:\n        InitWindow(1, 2, \"x\")\n");
    let cb = |_: &str| -> Result<dg_front::CBinding, String> { Ok(BINDING.into()) };
    let mut sm = SourceMap::default();
    let f = sm.add("h.dg", src.clone());
    let a = analyze(&mut sm, f, &target(), Some(&cb));
    assert!(a.diags.iter().all(|d| d.severity != Severity::Error));
    assert!(a.hovers.iter().any(
        |h| &src[h.span.lo as usize..h.span.hi as usize] == "InitWindow"
            && h.text == "fn InitWindow(width: i32, height: i32, title: str)"
    ));
}
