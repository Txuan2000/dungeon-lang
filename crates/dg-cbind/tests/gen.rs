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
        },
    )
}

fn reason<'a>(b: &'a Binding, name: &str) -> &'a str {
    b.skipped
        .iter()
        .find(|(n, _)| n == name)
        .map(|(_, r)| r.as_str())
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
                let name = &l[9..l.len() - 2];
                let next = if lines[i + 1] == "@c_varargs" { 2 } else { 1 };
                lines[i + next].starts_with(&format!("fn {name}("))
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
        .filter(|(n, _)| !n.starts_with('_') && !reason(&b, n).contains("baseline"))
        .map(|(n, r)| format!("{n}: {r}"))
        .collect();
    assert_eq!(
        interesting,
        [
            "match: tên trùng từ khóa Dungeon",
            "ld_fn: kiểu không ánh xạ được: `c_longdouble`",
            "Tagged: tên trùng với khai báo khác",
            "vlog: kiểu không ánh xạ được: `va_list`",
            "set_vcb: kiểu không ánh xạ được: `VCallback`",
            "pair_cb: kiểu không ánh xạ được: `?*const fn (v: Vec2, p: [*c]Vec2, x: c_longdouble) callconv(.c) void`",
            "SQ: macro hàm",
            "as: tên trùng từ khóa Dungeon",
        ]
    );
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
    assert!(reason(&b, "SetTraceLogCallback").contains("TraceLogCallback"));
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
    assert_eq!(reason(&b, "match"), "tên trùng từ khóa Dungeon");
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
    assert!(!src.contains("union_unnamed") && !src.contains("    u: "));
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
        b.skipped.iter().all(|(n, _)| n != "stat"),
        "{:?}",
        b.skipped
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
            },
        )
    };
    assert!(with(Some(&*STATICS)).dg_src.contains("fn sq("));
    assert!(!with(None).dg_src.contains("fn sq("));
    assert!(!with(Some(&std::collections::HashSet::new()))
        .dg_src
        .contains("fn sq("));
}
