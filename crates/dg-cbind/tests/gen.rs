use dg_cbind::{generate, Binding, Opts};

const BASELINE: &str = include_str!("fixtures/baseline.zig");
const SMALL: &str = include_str!("fixtures/small.zig");
const RAYLIB: &str = include_str!("fixtures/raylib.zig");

static STATICS: std::sync::LazyLock<std::collections::HashSet<String>> =
    std::sync::LazyLock::new(|| ["sq".to_string()].into());

fn gen(zig: &str, header: &str) -> Binding {
    generate(
        zig,
        BASELINE,
        &Opts {
            header,
            c_long_bits: 32,
            ptr_bits: 64,
            only: None,
            static_fns: Some(&*STATICS),
            answers: None,
            layouts: None,
        },
    )
}

fn reason<'a>(b: &'a Binding, name: &str) -> &'a str {
    b.skipped
        .iter()
        .find(|s| s.name == name)
        .map(|s| s.why.as_str())
        .unwrap_or("<not skipped>")
}

/// Every line has one of the shapes DESIGN.md shows; `@extern("X")` precedes `fn X(`.
fn check_shape(src: &str) {
    let lines: Vec<&str> = src.lines().collect();
    assert!(lines[0].starts_with("# binding sinh tự động từ \""));
    for (i, l) in lines.iter().enumerate().skip(1) {
        let ok = l.is_empty()
            || *l == "@c_partial"
            || *l == "@c_union"
            || *l == "@c_varargs"
            || (l.starts_with("@c_type(\"") && l.ends_with("\")"))
            || (l.starts_with("    ") && l.trim().split_once(": ").is_some())
            || (l.starts_with("struct ") && !l.contains('('))
            || (l.starts_with("const ") && l.contains(": ") && l.contains(" = "))
            || (l.starts_with("@extern(\"") && {
                let name = l[9..l.len() - 2].trim_start_matches('&');
                let next = if lines[i + 1] == "@c_varargs" { 2 } else { 1 };
                name.contains(':')
                    || [format!("fn {name}("), format!("fn {name}_(")]
                        .iter()
                        .any(|f| lines[i + next].starts_with(f))
            })
            || (l.starts_with("fn ")
                && (lines[i - 1].starts_with("@extern(") || lines[i - 1] == "@c_varargs"));
        assert!(ok, "bad line {}: {l}", i + 1);
    }
    for item in lines.iter().filter_map(|l| {
        ["struct ", "fn ", "const "]
            .iter()
            .find_map(|p| l.strip_prefix(p))
    }) {
        assert!(!item.starts_with('_'), "{item}");
    }
}

#[test]
fn small_snapshot() {
    let b = gen(SMALL, "small.h");
    assert_eq!(b.dg_src, include_str!("fixtures/small.expected.dg"));
    check_shape(&b.dg_src);
    let interesting: Vec<String> = b
        .skipped
        .iter()
        .filter(|s| !s.name.starts_with('_') && !s.why.contains("baseline"))
        .map(|s| format!("{}: {}", s.name, s.why))
        .collect();
    assert_eq!(interesting, ["ld_fn: `long double` rộng 64, 80 hoặc 128 bit tùy nền tảng, `float` của Dungeon luôn 64 bit nên sẽ mất chính xác",
"Tagged: tên trùng với khai báo khác",
"vlog: `va_list` có cấu tạo khác nhau theo nền tảng và chỉ C mới tạo được",
"set_vcb: `va_list` có cấu tạo khác nhau theo nền tảng và chỉ C mới tạo được",
"pair_cb: `long double` rộng 64, 80 hoặc 128 bit tùy nền tảng, `float` của Dungeon luôn 64 bit nên sẽ mất chính xác",
"SQ: macro hàm: tham số và kết quả không có kiểu",
"ColorKind: typedef của C; trong Dungeon viết `i32`",
"Key: typedef của C; trong Dungeon viết `u32`",
"Callback: typedef của C; trong Dungeon viết `cfn(i32)`",
"AudioCb: typedef của C; trong Dungeon viết `cfn(ptr[u8], u32)`",
"Flags: typedef của C; trong Dungeon viết `u32`",
"Mixed.ref: tên field trùng từ khóa Dungeon",]);
    for n in ["_hidden", "_Priv", "_PRIVATE"] {
        assert_eq!(reason(&b, n), "tên bắt đầu bằng `_`");
    }
    assert_eq!(
        reason(&b, "WIN32"),
        "tên có sẵn của trình biên dịch (baseline)"
    );
}

#[test]
fn long_and_size_follow_target() {
    let b = generate(
        SMALL,
        BASELINE,
        &Opts {
            header: "small.h",
            c_long_bits: 64,
            ptr_bits: 32,
            only: None,
            static_fns: Some(&*STATICS),
            answers: None,
            layouts: None,
        },
    );
    assert!(b
        .dg_src
        .contains("fn ulong_fn(a: i64, b: i64, c: u32) -> u64\n"));
    assert!(b.dg_src.contains("    l: i64\n    ul: u64\n"));
    assert!(b.dg_src.contains("    sz: u32\n"));
}

#[test]
fn raylib() {
    let b = gen(RAYLIB, "raylib.h");
    let src = &b.dg_src;
    check_shape(src);
    for want in [
        "@c_type(\"Color\")\nstruct Color:\n    r: u8\n    g: u8\n    b: u8\n    a: u8\n",
        "@extern(\"InitWindow\")\nfn InitWindow(width: i32, height: i32, title: str)\n",
        "@extern(\"WindowShouldClose\")\nfn WindowShouldClose() -> bool\n",
        "@extern(\"DrawText\")\nfn DrawText(text: str, posX: i32, posY: i32, fontSize: i32, color: Color)\n",
        // `typedef Camera3D Camera;` is substituted.
        "@extern(\"UpdateCamera\")\nfn UpdateCamera(camera: inout Camera3D, mode: i32)\n",
        "@extern(\"GetMonitorName\")\nfn GetMonitorName(monitor: i32) -> ptr[u8]\n",
        "@c_type(\"rAudioBuffer\")\nstruct rAudioBuffer\n",
        "\nconst RAYWHITE: Color = Color(r=245, g=245, b=245, a=255)\n",
        "\nconst KEY_RIGHT: i32 = 262\n",
        "\nconst RAYLIB_VERSION: str = \"5.5\"\n",
        "\nconst PI: f32 = 3.14159265358979323846\n",
    ] {
        assert!(src.contains(want), "missing:\n{want}");
    }
    assert!(!src.contains("struct Camera\n") && !src.contains("struct Camera:"));
    for want in [
        "    params: array[f32, 4]\n",
        "    name: array[u8, 32]\n",
        "@extern(\"TextFormat\")\n@c_varargs\nfn TextFormat(text: str) -> ptr[u8]\n",
        "@extern(\"TraceLog\")\n@c_varargs\nfn TraceLog(logLevel: i32, text: str)\n",
        "fn SetAudioStreamCallback(stream: AudioStream, callback: fn(ptr[u8], u32))\n",
    ] {
        assert!(src.contains(want), "missing:\n{want}");
    }
    assert!(reason(&b, "SetTraceLogCallback").contains("va_list"));
    assert_eq!(gen(RAYLIB, "raylib.h").dg_src, *src, "not deterministic");
}

#[test]
fn only_filters_non_project_names() {
    let only: std::collections::HashSet<String> = [
        "Vec2", "init", "move_vec", "MAX_X", "_hidden", "match", "log_to", "use_sys",
    ]
    .iter()
    .map(|s| s.to_string())
    .collect();
    let b = generate(
        SMALL,
        BASELINE,
        &Opts {
            header: "small.h",
            c_long_bits: 32,
            ptr_bits: 64,
            only: Some(&only),
            static_fns: None,
            answers: None,
            layouts: None,
        },
    );
    check_shape(&b.dg_src);
    for want in [
        "struct Vec2:\n",
        "fn init(width: i32, height: i32, title: str)\n",
        "fn move_vec(v: inout Vec2, by: ptr[Vec2])\n",
        "const MAX_X: i32 = 42\n",
        // referenced types stay although their names are not in `only`
        "@c_type(\"FILE\")\nstruct FILE\n",
        "@c_type(\"Sys\")\nstruct Sys:\n    fd: i32\n    size: Size\n",
        "@c_type(\"Size\")\nstruct Size:\n",
        "fn log_to(f: ptr[FILE], msg: str)\n",
    ] {
        assert!(b.dg_src.contains(want), "missing {want}\n{}", b.dg_src);
    }
    for gone in ["get_name", "Matrix", "Rig", "NAME", "WIN32", "_PRIVATE"] {
        assert!(!b.dg_src.contains(gone), "{gone}");
        assert_eq!(reason(&b, gone), dg_cbind::R_NOT_PROJECT);
    }
    // project names still get their own reasons
    assert_eq!(reason(&b, "_hidden"), "tên bắt đầu bằng `_`");
    assert!(b.dg_src.contains("@extern(\"match\")\nfn match_("));
}

#[test]
fn union_array_and_callback_shapes() {
    let src = gen(SMALL, "small.h").dg_src;
    for want in [
        "@c_type(\"union U\")\n@c_union\nstruct U:\n    i: i32\n    f: f32\n",
        "@c_type(\"Num\")\n@c_union\nstruct Num:\n",
        "    n: Num\n    k: i32\n",
        "    mats: array[Matrix, 2]\n    tag: array[u8, 32]\n",
        "    grid: array[array[Vec2, 2], 3]\n",
        "@extern(\"log_msg\")\n@c_varargs\nfn log_msg(level: i32, fmt: str)\n",
        "fn set_cb(cb: fn(i32))\n",
        "fn on_event(cb: fn(i32, ptr[u8]))\n",
        "fn sort_with(cmp: fn(ptr[u8], ptr[u8]) -> i32, items: inout Vec2, n: i32) -> i32\n",
        "fn set_audio(h: i32, cb: fn(ptr[u8], u32))\n",
    ] {
        assert!(src.contains(want), "missing:\n{want}");
    }
    assert!(!src.contains("union_unnamed"));
    assert!(src.contains("    u: Mixed_u\n"));
    assert!(src.contains("@c_type(\"__typeof__(((Mixed*)0)->u)\")\n@c_union\nstruct Mixed_u:\n"));
}

#[test]
fn referenced_struct_named_like_a_function_is_renamed() {
    let zig = "pub const struct_stat = extern struct {\n    size: c_int = 0,\n};\n\
               pub extern fn stat(path: [*c]const u8, buf: [*c]struct_stat) c_int;\n";
    let only: std::collections::HashSet<String> = ["stat".to_string()].into();
    let b = generate(
        zig,
        BASELINE,
        &Opts {
            header: "s.h",
            c_long_bits: 32,
            ptr_bits: 64,
            only: Some(&only),
            static_fns: None,
            answers: None,
            layouts: None,
        },
    );
    assert!(
        b.dg_src
            .contains("fn stat(path: str, buf: inout stat_struct) -> i32\n"),
        "{}",
        b.dg_src
    );
    assert!(
        b.dg_src
            .contains("@c_type(\"struct stat\")\nstruct stat_struct:\n"),
        "{}",
        b.dg_src
    );
    assert!(
        b.skipped.iter().all(|s| s.name != "stat"),
        "{}",
        reason(&b, "stat")
    );
}

#[test]
fn const_struct_literal_with_array_fields() {
    let zig = "pub const struct_Mat = extern struct {\n    m: [4]f32 = @import(\"std\").mem.zeroes([4]f32),\n    id: c_int = 0,\n};\n\
               pub const Mat = struct_Mat;\n\
               pub const struct_Grid = extern struct {\n    g: [2][2]c_int = @import(\"std\").mem.zeroes([2][2]c_int),\n};\n\
               pub const Grid = struct_Grid;\n\
               pub const IDENT = @import(\"std\").mem.zeroInit(Mat, .{ .{ @as(f32, 1.0), @as(f32, 0.0), @as(f32, 0.0), @as(f32, 1.0) }, @as(c_int, 7) });\n\
               pub const HALF = @import(\"std\").mem.zeroInit(Mat, .{ .m = [_]f32{ @as(f32, 0.5) }, .id = @as(c_int, 1) });\n\
               pub const G = @import(\"std\").mem.zeroInit(Grid, .{ .{ .{ @as(c_int, 1), @as(c_int, 2) }, .{ @as(c_int, 3), @as(c_int, 4) } } });\n\
               pub const TOO_MANY = @import(\"std\").mem.zeroInit(Mat, .{ .{ @as(f32, 1.0), @as(f32, 0.0), @as(f32, 0.0), @as(f32, 1.0), @as(f32, 2.0) }, @as(c_int, 7) });\n";
    let src = gen(zig, "m.h").dg_src;
    for want in [
        "const IDENT: Mat = Mat(m=[1.0, 0.0, 0.0, 1.0], id=7)\n",
        "const HALF: Mat = Mat(m=[0.5, 0.0, 0.0, 0.0], id=1)\n",
        "const G: Grid = Grid(g=[[1, 2], [3, 4]])\n",
    ] {
        assert!(src.contains(want), "missing:\n{want}\nin:\n{src}");
    }
    assert!(!src.contains("TOO_MANY"));
}

#[test]
fn macro_expressions() {
    let zig = "\
pub const A = @as(c_uint, 0xF0) | @as(c_uint, 0x0F);
pub const B = (A + @as(c_int, 1)) << @as(c_int, 2);
pub const C = -(@as(c_int, 2) + @as(c_int, 3)) * @as(c_int, 4);
pub const D = @as(c_int, 7) / @as(c_int, 2);
pub const E = @as(c_int, 7) % @as(c_int, 4);
pub const F = ~@as(c_uint, 0) & @as(c_uint, 0xFFFF);
pub const G = '\\n';
pub const WIDE = @as(c_ulong, 0xFFFFFFFF) * @as(c_ulong, 2);
pub const DIV0 = @as(c_int, 1) / @as(c_int, 0);
pub const SHL = @as(c_int, 1) << @as(c_int, 200);
pub const UNKNOWN = NOT_DEFINED + @as(c_int, 1);
pub const LOOP1 = LOOP2 + @as(c_int, 1);
pub const LOOP2 = LOOP1 + @as(c_int, 1);
pub const TRAIL = @as(c_int, 1) @as(c_int, 2);
pub const MIXED = -@as(c_int, 4) / @as(c_uint, 2);
pub const NOCOMMA = @as(c_int);
pub const WRAP = (@as(c_uint, 0x1F) << @as(c_int, 28)) >> @as(c_int, 28);
pub const HALF = __helpers.div(@as(c_int, 7), @as(c_int, 2));
pub const REM = __helpers.rem(@as(c_int, 7), @as(c_int, 4));
pub const BIG = __helpers.promoteIntLiteral(c_int, 0x7FFFFFFF, .hex);
pub const ASPECT = __helpers.div(__helpers.cast(f32, @as(c_int, 800)), @as(c_int, 450));
pub const UHALF = __helpers.div(~@as(c_uint, 0), @as(c_uint, 2));
pub const NARROW = @as(c_int, 1) + __helpers.cast(u8, @as(c_int, 300));
pub const BOOLSUM = @as(c_int, 1) + __helpers.cast(bool, @as(c_int, 5));
pub const DEEP = ((((((((((((((((((((((((((((((((((((((((((((((((((((((((((((((((((((((((((((@as(c_int, 1))))))))))))))))))))))))))))))))))))))))))))))))))))))))))))))))))))))))))))));
";
    let b = gen(zig, "m.h");
    for want in [
        "const A: u32 = 255\n",
        "const C: i32 = -20\n",
        "const D: i32 = 3\n",
        "const E: i32 = 3\n",
        "const F: u32 = 65535\n",
        "const G: i32 = 10\n",
        "const HALF: i32 = 3\n",
        "const UHALF: u32 = 2147483647\n",
        "const REM: i32 = 3\n",
        "const BIG: i32 = 2147483647\n",
        "const B: u32 = 1024\n",
        "const ASPECT: f32 = 1.7777778\n",
        "const BOOLSUM: i32 = 2\n",
    ] {
        assert!(b.dg_src.contains(want), "{want}\n{}", b.dg_src);
    }
    for gone in [
        "WIDE", "DIV0", "SHL", "UNKNOWN", "LOOP1", "LOOP2", "TRAIL", "MIXED", "NOCOMMA", "WRAP",
        "DEEP", "NARROW",
    ] {
        assert!(!b.dg_src.contains(&format!("const {gone}:")), "{gone}");
        assert_eq!(reason(&b, gone), "hằng/macro không dịch được", "{gone}");
    }
}

/// A function pointer in a struct field or as a result becomes `cfn(..)`; as a parameter it stays a callback `fn(..)`.
#[test]
fn macros_with_floats_comparisons_and_choices() {
    let zig = "\
pub const VER = @as(c_int, 3);
pub const PI = @as(f64, 3.14159);
pub const F1 = @as(f64, 1.5) * @as(c_int, 2);
pub const F2 = __helpers.div(@as(f32, 3.0), @as(c_int, 2));
pub const F3 = -F1 + @as(c_int, 1);
pub const F5 = __helpers.cast(f32, @as(c_int, 1) << @as(c_int, 3));
pub const TWOPI = @as(c_int, 2) * PI;
pub const C1 = VER >= @as(c_int, 3);
pub const C2 = (VER > @as(c_int, 2)) and (VER < @as(c_int, 3));
pub const C3 = !(VER != 0);
pub const C4 = if (__helpers.cast(bool, VER > @as(c_int, 2))) @as(c_int, 10) else @as(c_int, 20);
pub const C5 = if (__helpers.cast(bool, VER > @as(c_int, 5))) @as(f64, 1.5) else @as(c_int, 2);
pub const C6 = (VER == @as(c_int, 4)) or (PI > @as(c_int, 3));
pub const C7 = @intFromBool(VER > @as(c_int, 2)) + @as(c_int, 1);
pub const C12 = __helpers.cast(c_int, PI);
pub const EXP = @as(f64, 1e-3) * @as(c_int, 2);
pub const FDIV0 = __helpers.div(@as(f64, 1.0), @as(c_int, 0));
pub const SIGNS = -@as(c_int, 1) < @as(c_uint, 1);
pub const MIXSIGN = if (__helpers.cast(bool, VER)) @as(c_uint, 1) else -@as(c_int, 1);
pub const TOOBIG = __helpers.cast(c_int, @as(f64, 1e10));
pub const FMOD = @as(f64, 1.5) % @as(c_int, 1);
pub const FBITS = @as(f64, 1.5) | @as(c_int, 1);
pub const NOELSE = if (VER) @as(c_int, 1);
pub const NEGSHIFT = -@as(c_int, 8) >> @as(c_int, 1);
";
    let b = gen(zig, "m.h");
    for want in [
        "const F1: float = 3.0\n",
        "const F2: f32 = 1.5\n",
        "const F3: float = -2.0\n",
        "const F5: f32 = 8.0\n",
        "const TWOPI: float = 6.28318\n",
        "const C1: i32 = 1\n",
        "const C2: i32 = 0\n",
        "const C3: i32 = 0\n",
        "const C4: i32 = 10\n",
        "const C5: float = 2.0\n",
        "const C6: i32 = 1\n",
        "const C7: i32 = 2\n",
        "const C12: i32 = 3\n",
        "const EXP: float = 0.002\n",
    ] {
        assert!(b.dg_src.contains(want), "{want}\n{}", b.dg_src);
    }
    for gone in [
        "FDIV0", "SIGNS", "MIXSIGN", "TOOBIG", "FMOD", "FBITS", "NOELSE", "NEGSHIFT",
    ] {
        assert!(!b.dg_src.contains(&format!("const {gone}:")), "{gone}");
        assert_eq!(reason(&b, gone), "hằng/macro không dịch được", "{gone}");
    }
}

#[test]
fn function_pointer_fields_and_results() {
    let zig = "\
pub const BinOp = ?*const fn (c_int, c_int) callconv(.c) c_int;
pub const Visit = ?*const fn (c_int, ?*anyopaque) callconv(.c) void;
pub const struct_Ops = extern struct {
    add: BinOp = null,
    each: Visit = null,
    calls: c_int = 0,
};
pub const Ops = struct_Ops;
pub extern fn c_ops() Ops;
pub extern fn c_pick(which: c_int) BinOp;
pub extern fn c_use(o: Ops, f: BinOp) c_int;
pub const struct_Table = extern struct {
    handlers: [4]BinOp = @import(\"std\").mem.zeroes([4]BinOp),
    n: c_int = 0,
};
";
    let b = gen(zig, "o.h");
    for want in [
        "    add: cfn(i32, i32) -> i32\n",
        "    each: cfn(i32, ptr[u8])\n",
        "fn c_ops() -> Ops\n",
        "fn c_pick(which: i32) -> cfn(i32, i32) -> i32\n",
        "fn c_use(o: Ops, f: fn(i32, i32) -> i32) -> i32\n",
    ] {
        assert!(b.dg_src.contains(want), "{want}\n{}", b.dg_src);
    }
    // an array of function pointers is not a mappable field: no `array[cfn(..), N]` may be emitted
    assert!(!b.dg_src.contains("array[cfn"), "{}", b.dg_src);
}

/// A function translated with a body is bound only when the project's header declares it `static`:
/// a plain `inline` has no external symbol in C99.
#[test]
fn body_function_needs_static() {
    let with = |statics: Option<&std::collections::HashSet<String>>| {
        generate(
            SMALL,
            BASELINE,
            &Opts {
                header: "small.h",
                c_long_bits: 32,
                ptr_bits: 64,
                only: None,
                static_fns: statics,
                answers: None,
                layouts: None,
            },
        )
    };
    assert!(with(Some(&*STATICS)).dg_src.contains("fn sq("));
    assert!(!with(None).dg_src.contains("fn sq("));
    assert!(!with(Some(&std::collections::HashSet::new()))
        .dg_src
        .contains("fn sq("));
}

const GLOBALS: &str = "\
pub extern var counter: c_int;
pub extern const limit: c_int;
pub extern var interrupts: c_int;
pub extern threadlocal var per_thread: c_int;
pub extern var grid: [2][3]c_int;
pub const open_table: [*c]c_int = @extern([*c]c_int, .{
    .name = \"open_table\",
});
pub extern const names: [3][*c]const u8;
pub extern var hook: ?*const fn (c_int) callconv(.c) void;
pub extern var ref: c_int;
pub var local_state: c_int = 3;
";

fn answered(zig: &str, answers: Option<&str>) -> Binding {
    generate(
        zig,
        BASELINE,
        &Opts {
            header: "g.h",
            c_long_bits: 32,
            ptr_bits: 64,
            only: None,
            static_fns: None,
            answers,
            layouts: None,
        },
    )
}

#[test]
fn a_global_is_bound_only_when_it_is_known_not_to_be_volatile() {
    let first = answered(GLOBALS, None);
    assert!(!first.dg_src.contains("counter"), "{}", first.dg_src);
    assert!(reason(&first, "counter").contains("không xác định được"));
    let asked = first.questions.concat();
    assert_eq!(first.questions.len(), 8, "{asked}");
    assert!(
        asked.contains("&(grid[0][0])") && asked.contains("&(open_table[0])"),
        "{asked}"
    );
    let answers = "\
pub const dg_ask_volatile_counter: c_int = 0;
pub const dg_ask_volatile_limit: c_int = 0;
pub const dg_ask_volatile_interrupts: c_int = 1;
pub const dg_ask_volatile_per_thread: c_int = 0;
pub const dg_ask_volatile_grid: c_int = 0;
pub const dg_ask_volatile_open_table: c_int = 0;
pub const dg_ask_volatile_names: c_int = 0;
pub const dg_ask_volatile_ref: c_int = 0;
";
    let b = answered(GLOBALS, Some(answers));
    check_shape(&b.dg_src);
    for want in [
        "@extern(\"&counter\")\nfn counter() -> ptr[i32]\n",
        "fn limit() -> ptr[i32]\n",
        "fn per_thread() -> ptr[i32]\n",
        "fn grid() -> ptr[i32]\n",
        "fn open_table() -> ptr[i32]\n",
        "fn names() -> ptr[ptr[u8]]\n",
        "@extern(\"&ref\")\nfn ref_() -> ptr[i32]\n",
    ] {
        assert!(b.dg_src.contains(want), "{want}\n{}", b.dg_src);
    }
    assert!(reason(&b, "interrupts").starts_with("biến toàn cục `volatile`"));
    for want in [
        "@extern(\"get:interrupts\")\nfn interrupts_get() -> i32\n",
        "@extern(\"set:interrupts\")\nfn interrupts_set(value: i32)\n",
    ] {
        assert!(b.dg_src.contains(want), "{want}\n{}", b.dg_src);
    }
    let read_only = format!("{answers}pub const dg_ask_const_volatile_interrupts: c_int = 1;\n");
    let b = answered(GLOBALS, Some(&read_only));
    assert!(b.dg_src.contains("fn interrupts_get()"));
    assert!(!b.dg_src.contains("fn interrupts_set("), "{}", b.dg_src);
    assert!(reason(&b, "hook").contains("con trỏ hàm"));
    assert!(reason(&b, "local_state").contains("`static`"));
}

#[test]
fn a_struct_that_dungeon_cannot_store_safely_stays_behind_a_pointer() {
    let zig = "\
pub const struct_Wide = extern struct {
    first: c_int align(64) = 0,
    second: c_int = 0,
};
pub const Wide = struct_Wide;
// g.h:3:9: warning: struct demoted to opaque type - has bitfield
pub const struct_Bits = opaque {};
pub const Bits = struct_Bits;
pub extern fn wide_make() Wide;
pub extern fn wide_read(w: [*c]const Wide) c_int;
pub extern fn bits_make() Bits;
";
    let with = |wide: &str| {
        answered(
            zig,
            Some(&format!("{wide}pub const dg_ask_align_Bits: c_int = 4;\n")),
        )
    };
    let small = with("pub const dg_ask_align_Wide: c_int = 16;\n");
    assert!(small.dg_src.contains("fn wide_make() -> Wide\n"));
    assert!(small.dg_src.contains("@c_partial\nstruct Bits\n"));
    assert!(small.dg_src.contains("fn bits_make() -> Bits\n"));
    for wide in ["pub const dg_ask_align_Wide: c_int = 64;\n", ""] {
        let b = with(wide);
        assert!(b.dg_src.contains("@c_type(\"Wide\")\nstruct Wide\n"));
        assert!(!b.dg_src.contains("wide_make"), "{}", b.dg_src);
        assert!(b.dg_src.contains("fn wide_read(w: ptr[Wide]) -> i32\n"));
        assert!(reason(&b, "wide_make").contains("`ptr[Wide]`"));
    }
}

#[test]
fn macro_values_that_only_c_can_compute_come_from_the_answers() {
    let zig = "\
pub const WRAPPED = @as(c_uint, 0) - @as(c_uint, 1);
pub const LOWEST = @compileError(\"unable to translate macro: x\");
pub const LONG = @compileError(\"unable to translate macro: x\");
pub const TEXT = \"a\" ++ \"b \\\"q\\\"\";
pub const BROKEN = \"a\" ++ NAME;
";
    let answers = "\
pub const dg_ask_kind_WRAPPED: c_int = 2;
pub const dg_ask_low_WRAPPED: c_int = 2147483647;
pub const dg_ask_mid_WRAPPED: c_int = 1;
pub const dg_ask_high_WRAPPED: c_int = 0;
pub const dg_ask_kind_LOWEST: c_int = 5;
pub const dg_ask_low_LOWEST: c_int = 0;
pub const dg_ask_mid_LOWEST: c_int = 0;
pub const dg_ask_high_LOWEST: c_int = 2;
pub const dg_ask_kind_LONG: c_int = 3;
pub const dg_ask_low_LONG: c_int = 7;
pub const dg_ask_mid_LONG: c_int = 0;
pub const dg_ask_high_LONG: c_int = 0;
";
    let b = answered(zig, Some(answers));
    for want in [
        "const WRAPPED: u32 = 4294967295\n",
        "const LOWEST: i64 = -9223372036854775808\n",
        "const LONG: i32 = 7\n",
        "const TEXT: str = \"ab \\\"q\\\"\"\n",
    ] {
        assert!(b.dg_src.contains(want), "{want}\n{}", b.dg_src);
    }
    assert_eq!(reason(&b, "BROKEN"), "hằng/macro không dịch được");
}

#[test]
fn arrays_and_volatile_in_parameters_become_plain_pointers() {
    let zig = "\
pub const Row = [4]c_int;
pub extern fn sum(m: [*c][4]c_int) c_int;
pub extern fn sum_rows(m: [*c]Row) c_int;
pub extern fn cube(m: [*c][3][4]f32) void;
pub extern fn words(w: [*c]const [8]u8, n: c_int) void;
pub extern fn row() [*c][4]c_int;
pub extern fn set(p: [*c]volatile c_int) void;
pub extern fn get(p: [*c]const volatile u8) c_int;
pub extern fn device() [*c]volatile c_int;
pub const struct_S = extern struct {
    n: c_int = 0,
    m: [*c][4]c_int = null,
};
pub const S = struct_S;
";
    let b = answered(zig, None);
    for want in [
        "fn sum(m: ptr[i32]) -> i32\n",
        "fn sum_rows(m: ptr[i32]) -> i32\n",
        "fn cube(m: ptr[f32])\n",
        "fn words(w: ptr[u8], n: i32)\n",
        "fn row() -> ptr[i32]\n",
        "fn set(p: ptr[i32])\n",
        "fn get(p: ptr[u8]) -> i32\n",
    ] {
        assert!(b.dg_src.contains(want), "{want}\n{}", b.dg_src);
    }
    assert!(reason(&b, "device").starts_with("con trỏ `volatile`"));
    assert!(reason(&b, "S.m").contains("con trỏ tới mảng"));
}

#[test]
fn every_dropped_name_says_what_to_do_instead() {
    let zig = "\
pub extern fn f_ld(x: c_longdouble) c_longdouble;
pub extern fn f_wide() i128;
pub extern fn f_va(f: [*c]const u8, ap: va_list) void;
pub const struct___va_list_tag_1 = extern struct {
    gp_offset: c_uint = 0,
};
pub extern fn f_va_linux(f: [*c]const u8, ap: [*c]struct___va_list_tag_1) void;
pub extern fn f_cb(cb: ?*const fn ([*c]const u8, ...) callconv(.c) void) void;
pub const v4 = @Vector(4, f32);
pub extern fn f_v4(a: v4) v4;
// g.h:1:1: warning: unsupported type: '_Complex double'

// g.h:1:1: warning: unsupported function proto return type
pub const f_cx = @compileError(\"unable to resolve prototype of function\");
pub const atomic_int = @compileError(\"unable to resolve typedef child type\");
pub extern fn f_at(p: [*c]atomic_int) void;
pub inline fn ADD(a: anytype, b: anytype) @TypeOf(a + b) {
    return a + b;
}
pub const Count = c_int;
";
    let b = answered(zig, None);
    for (name, why, fix) in [
        ("f_ld", "`long double`", "(double)f_ld(x)"),
        ("f_wide", "`i128`", "(uint64_t)f_wide()"),
        ("f_va", "`va_list`", "`va_list` trong C"),
        ("f_va_linux", "`va_list`", "`va_list` trong C"),
        ("f_cb", "callback có `...`", "vsnprintf"),
        ("f_v4", "vector SIMD", "f_v4_ptr"),
        ("f_cx", "`_Complex`", "creal(z)"),
        ("f_at", "`_Atomic`", "atomic_load"),
        (
            "ADD",
            "macro hàm",
            "int ADD_int(int a, int b) { return ADD(a, b); }",
        ),
        ("Count", "typedef", "viết `i32` thay cho `Count`"),
    ] {
        let s = b.skipped.iter().find(|s| s.name == name).unwrap();
        assert!(s.why.contains(why), "{name}: {}", s.why);
        assert!(s.fix.contains(fix), "{name}: {}", s.fix);
    }
    let noted = |n: &str| b.skipped.iter().any(|s| s.name == n && s.noted);
    assert!(noted("f_ld") && noted("ADD"));
    assert!(!noted("Count") && !noted("v4") && !noted("atomic_int"));
}

const PORT: &str = "\
// g.h:3:9: warning: struct demoted to opaque type - has bitfield
pub const struct_Port = opaque {};
pub const Port = struct_Port;
pub extern fn Port_get_taken() c_int;
";

const PORT_LAYOUT: &str = "\
*** Dumping AST Record Layout
         0 | struct dg_layout_Port
         0 |   struct Port v
     0:0-2 |     unsigned int speed
     0:3-3 |     const unsigned int fixed
     1:0-3 |     int 
         4 |     int[2] pins
        12 |     union Port::(anonymous at g.h:7:5) 
        12 |       int code
        12 |       struct Port::(unnamed at g.h:9:5) half
        12 |         short low
        14 |         short high
        16 |     int taken
        20 |     Point at
        20 |       int x
        24 |     int[] rest
           | [sizeof=24, align=4]
*** Dumping AST Record Layout
         0 | struct Other
         0 |   int ignored
           | [sizeof=4, align=4]
";

fn port(answers: Option<&str>, layouts: Option<&str>) -> Binding {
    let only = ["Port", "Port_get_taken"].map(str::to_string).into();
    generate(
        PORT,
        BASELINE,
        &Opts {
            header: "g.h",
            c_long_bits: 32,
            ptr_bits: 64,
            only: Some(&only),
            static_fns: None,
            answers,
            layouts,
        },
    )
}

#[test]
fn members_zig_hides_are_read_and_written_through_functions() {
    let first = port(None, None);
    assert_eq!(first.layouts.len(), 1);
    assert!(first.layouts[0].starts_with("struct dg_layout_Port { Port v; };"));
    let asked = port(None, Some(PORT_LAYOUT)).questions.concat();
    assert!(
        asked.contains("->v.half.low) dg_ask_type_Port__half__low;"),
        "{asked}"
    );
    assert!(asked.contains("->pins[0])"), "{asked}");
    assert!(
        !asked.contains("ignored") && !asked.contains("at.x"),
        "{asked}"
    );
    let answers = "\
pub const dg_ask_align_Port: c_int = 4;
pub const dg_ask_type_Port__speed = c_uint;
pub const dg_ask_type_Port__fixed = c_uint;
pub const dg_ask_const_Port__fixed: c_int = 1;
pub const dg_ask_type_Port__pins = [2]c_int;
pub const dg_ask_type_Port__code = c_int;
pub const dg_ask_type_Port__half__low = c_short;
pub const dg_ask_type_Port__half__high = c_short;
pub const dg_ask_type_Port__taken = c_int;
pub const dg_ask_type_Port__rest = [*c]c_int;
";
    let b = port(Some(answers), Some(PORT_LAYOUT));
    check_shape(&b.dg_src);
    for want in [
        "@extern(\"get:.speed\")\nfn Port_get_speed(s: Port) -> u32\n",
        "@extern(\"bits:.speed\")\nfn Port_set_speed(s: inout Port, value: u32)\n",
        "fn Port_get_fixed(s: Port) -> u32\n",
        "@extern(\"set:.pins\")\nfn Port_set_pins(s: inout Port, i: int, value: i32)\n",
        "fn Port_get_code(s: Port) -> i32\n",
        "@extern(\"get:.half.low\")\nfn Port_get_half_low(s: Port) -> i16\n",
        "@extern(\"zero:\")\nfn Port_zero() -> Port\n",
    ] {
        assert!(b.dg_src.contains(want), "{want}\n{}", b.dg_src);
    }
    assert!(!b.dg_src.contains("fn Port_set_fixed("));
    assert!(reason(&b, "Port.taken").contains("trùng tên `Port_get_taken`"));
    assert!(reason(&b, "Port.rest").contains("không ghi độ dài"));
    assert!(reason(&b, "Port.half").contains("không tên"));
    let unusable: Vec<&str> = b
        .skipped
        .iter()
        .filter(|s| s.noted)
        .map(|s| s.name.as_str())
        .collect();
    assert_eq!(unusable, ["Port.taken", "Port.at", "Port.rest"]);
}

#[test]
fn a_struct_c_refuses_to_assign_or_over_aligned_is_read_through_a_pointer() {
    let answers = "\
pub const dg_ask_align_Port: c_int = 4;
pub const dg_ask_type_Port__speed = c_uint;
";
    let refused = format!(
        "{PORT_LAYOUT}wrapper.h:2:9: error: cannot assign to lvalue with const-qualified data member 'fixed'\n    2 | struct dg_layout_Port {{ Port v; }}; static void dg_assign_Port(Port *a, Port *b) {{ *a = *b; }}\n"
    );
    let wide = answers.replace("= 4", "= 64");
    for b in [
        port(Some(answers), Some(&refused)),
        port(Some(&wide), Some(PORT_LAYOUT)),
    ] {
        for want in [
            "@c_type(\"Port\")\nstruct Port\n",
            "fn Port_get_speed(s: ptr[Port]) -> u32\n",
            "fn Port_set_speed(s: ptr[Port], value: u32)\n",
        ] {
            assert!(b.dg_src.contains(want), "{want}\n{}", b.dg_src);
        }
        assert!(!b.dg_src.contains("Port_zero"));
        assert!(reason(&b, "Port").contains("`ptr[...]`"));
    }
}
