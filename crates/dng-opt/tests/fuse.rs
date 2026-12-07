//! Fused dict lookups and removed range-loop checks: removed in the proven shapes, kept otherwise.
use dng_front::TargetInfo;

/// Compiles `src`, optimizes it and returns (stats of the user code, `Debug` text of its `main`).
/// The std prelude is part of every program, so its own stats are subtracted.
fn opt(src: &str) -> (dng_opt::Stats, String) {
    let (all, text) = opt_all(src);
    let (base, _) = opt_all(
        "fn main():
    print(0)
",
    );
    let st = dng_opt::Stats {
        dict_fused: all.dict_fused - base.dict_fused,
        counter_unchecked: all.counter_unchecked - base.counter_unchecked,
        index_unchecked: all.index_unchecked - base.index_unchecked,
        ..all
    };
    (st, text)
}

fn opt_all(src: &str) -> (dng_opt::Stats, String) {
    let mut sm = dng_ast::SourceMap::default();
    let id = sm.add("t.dng", src);
    let t = TargetInfo {
        os: "windows".into(),
        arch: "x86_64".into(),
    };
    let Ok(out) = dng_front::compile(&mut sm, id, &t, None) else {
        panic!("compile failed");
    };
    let mut p = out.program;
    let st = dng_opt::optimize_stats(&mut p);
    dng_ir::validate::validate(&p).expect("valid IR after optimization");
    let text = p
        .funcs
        .iter()
        .filter(|f| f.name == "main" || f.name == "f")
        .map(|f| format!("{:?}", f.body))
        .collect();
    (st, text)
}

#[test]
fn index_check_removed_for_range_len() {
    let (st, ir) = opt("fn main():\n    let xs = [1, 2, 3]\n    var s = 0\n    for i in range(xs.len()):\n        s += xs[i]\n    print(s)\n");
    assert_eq!((st.index_unchecked, st.counter_unchecked), (1, 1), "{ir}");
    assert!(
        ir.contains("IndexU(") && !ir.contains("Copy(Index("),
        "{ir}"
    );
}

#[test]
fn index_check_removed_for_ref_param_and_nested() {
    let (st, ir) = opt("fn f(xs: list[int]) -> int:\n    var s = 0\n    for i in range(xs.len()):\n        if xs[i] > 1:\n            s += xs[i]\n    return s\n\nfn main():\n    print(f([1, 2, 3]))\n");
    assert_eq!(st.index_unchecked, 2, "{ir}");
}

#[test]
fn index_check_kept_when_list_mutated_or_index_shifted_or_end_unrelated() {
    let kept = |body: &str| {
        let (st, ir) = opt(&format!(
            "fn main():\n    var xs = [1, 2, 3]\n    var s = 0\n{body}\n    print(s)\n"
        ));
        assert_eq!(st.index_unchecked, 0, "{body}\n{ir}");
        assert!(!ir.contains("IndexU("), "{body}");
        st
    };
    // list changes inside the loop
    kept("    for i in range(xs.len()):\n        xs.pop()\n        s += xs[i]");
    kept("    for i in range(xs.len()):\n        xs.push(1)\n        s += xs[i]");
    // index is not the counter
    kept("    for i in range(xs.len()):\n        s += xs[i + 1]");
    // the range is not tied to the list's length
    kept("    for i in range(3):\n        s += xs[i]");
    let other = "    let ys = [1]\n    for i in range(ys.len()):\n        s += xs[i]";
    kept(other);
    // the list is reassigned in the body
    kept("    for i in range(xs.len()):\n        xs = [1]\n        s += xs[i]");
    // counter overflow check still goes where the end bounds it, even when the index check stays
    let st = kept("    for i in range(3):\n        s += xs[i]");
    assert_eq!(st.counter_unchecked, 1);
}

#[test]
fn counter_check_removed_for_plain_range() {
    let (st, ir) =
        opt("fn main():\n    var s = 0\n    for i in range(10):\n        s += i\n    print(s)\n");
    assert_eq!(st.counter_unchecked, 1, "{ir}");
}

#[test]
fn dict_contains_then_read_is_one_lookup() {
    let (st, ir) = opt("fn main():\n    var d: dict[int, int] = {}\n    let k = 3\n    if d.contains(k):\n        d[k] += 1\n    else:\n        d[k] = 1\n    print(d[k])\n");
    assert_eq!(st.dict_fused, 1, "{ir}");
    assert!(ir.contains("DictFind") && ir.contains("DictSlot"), "{ir}");
    assert!(
        !ir.contains("DictContains") && !ir.contains("DictRef"),
        "{ir}"
    );
    // reading (clone) form too
    let (st, _) = opt("fn main():\n    var d: dict[int, str] = {1: \"a\"}\n    if d.contains(1):\n        print(d[1])\n");
    assert_eq!(st.dict_fused, 1);
}

#[test]
fn dict_lookup_kept_when_dict_or_key_may_differ() {
    let kept = |body: &str| {
        let (st, ir) = opt(&format!(
            "fn main():\n    var d: dict[int, int] = {{1: 1, 2: 2}}\n    var k = 1\n{body}\n"
        ));
        assert_eq!(st.dict_fused, 0, "{body}\n{ir}");
        assert!(ir.contains("DictContains"), "{body}");
    };
    kept("    if d.contains(k):\n        d.remove(k)\n        print(d[k])");
    kept("    if d.contains(k):\n        d.clear()\n        d[k] = 5\n        print(d[k])");
    kept("    if d.contains(k):\n        k = 2\n        print(d[k])");
    kept("    if d.contains(k):\n        print(d[2])");
    kept("    if d.contains(k):\n        print(d.len())\n        d.insert(7, 7)\n        print(d[k])");
}
