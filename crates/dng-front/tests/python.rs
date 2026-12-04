use dng_ast::SourceMap;
use dng_front::{compile, compile_python, TargetInfo};

fn target() -> TargetInfo {
    TargetInfo {
        os: "linux".into(),
        arch: "x86_64".into(),
    }
}

/// Ok(export names) or Err(all messages joined).
fn py(src: &str) -> Result<Vec<String>, String> {
    let mut sm = SourceMap::default();
    let f = sm.add("t.dng", src);
    match compile_python(&mut sm, f, &target(), None) {
        Ok(o) => {
            assert!(o
                .program
                .exports
                .iter()
                .all(|(_, f)| *f < o.program.funcs.len()));
            Ok(o.program.exports.into_iter().map(|(n, _)| n).collect())
        }
        Err(ds) => Err(ds
            .iter()
            .map(|d| d.msg.clone())
            .collect::<Vec<_>>()
            .join("\n")),
    }
}

#[test]
fn exports_are_filled_without_main() {
    let src = "@export_python\nfn a(x: int, y: float, b: bool, s: str, l: list[str]) -> list[int]:\n    return [x]\n\nfn helper() -> int:\n    return 1\n\n@export_python\nfn b():\n    let k = helper()\n    assert(k == 1)\n";
    assert_eq!(py(src).unwrap(), ["a", "b"]);
}

#[test]
fn normal_compile_has_no_exports_and_no_warning() {
    let mut sm = SourceMap::default();
    let f = sm.add(
        "t.dng",
        "@export_python\nfn a(x: int) -> int:\n    return x\n\nfn main():\n    print(a(1))\n",
    );
    let o = compile(&mut sm, f, &target(), None).ok().unwrap();
    assert!(o.program.exports.is_empty());
    assert!(o.warnings.is_empty());
}

/// Nested lists became exportable in wave L2b (new capability; this case used to be in
/// `signature_errors`). Moved here as a positive check.
#[test]
fn nested_list_param_is_exportable() {
    let src = "@export_python\nfn f(x: list[list[int]]) -> int:\n    return 1\n";
    assert_eq!(py(src).unwrap(), ["f"]);
    // tuples too (L2b); this case also moved out of `signature_errors`
    let src = "@export_python\nfn f() -> (int, int):\n    return (1, 2)\n";
    assert_eq!(py(src).unwrap(), ["f"]);
}

#[test]
fn signature_errors() {
    for (src, want) in [
        (
            "fn main():\n    print(1)\n",
            "không có hàm `@export_python` nào",
        ),
        (
            "@export_python\nfn f(x: i32) -> int:\n    return 1\n",
            "tham số `x`",
        ),
        (
            "@export_python\nfn f(x: inout list[int]) -> int:\n    return x.len()\n",
            "inout",
        ),
        (
            "@export_python\nfn f(x: owned str) -> int:\n    return 1\n",
            "inout",
        ),
        (
            "@export_python\nfn f[T](x: T) -> int:\n    return 1\n",
            "không generic",
        ),
    ] {
        let e = py(src).expect_err(src);
        assert!(e.contains(want), "{src}: {e}");
    }
}
