use dg_front::TargetInfo;

fn optimized(src: &str) -> String {
    let mut sm = dg_ast::SourceMap::default();
    let id = sm.add("t.dg", src);
    let target = TargetInfo {
        os: "windows".into(),
        arch: "x86_64".into(),
    };
    let Ok(out) = dg_front::compile(&mut sm, id, &target, None) else {
        panic!("compile failed:\n{src}");
    };
    let mut p = out.program;
    dg_ir::asynclower::lower(&mut p);
    dg_opt::optimize(&mut p);
    dg_ir::validate::validate(&p).expect("valid IR after optimization");
    p.funcs
        .iter()
        .filter(|f| f.name == "main" || f.name == "f")
        .map(|f| format!("{:?}\n", f.body))
        .collect()
}

fn checks(src: &str) -> (usize, usize) {
    let ir = optimized(src);
    (
        ir.matches(" Index(").count() + ir.matches("(Index(").count(),
        ir.matches("IndexU(").count(),
    )
}

fn assert_checks(body: &str, checked: usize, unchecked: usize) {
    let src = program(body);
    assert_eq!(
        checks(&src),
        (checked, unchecked),
        "{src}\n{}",
        optimized(&src)
    );
}

fn program(body: &str) -> String {
    let body: String = body.lines().map(|l| format!("    {l}\n")).collect();
    format!(
        "struct Bag:\n    items: list[int]\n\nenum Shape:\n    Dot\n    Line(int)\n\nfn number() -> int:\n    return 1\n\nfn grow(xs: inout list[int]):\n    xs.pop()\n\nfn read(xs: list[int]) -> int:\n    return xs.len()\n\nfn apply(g: fn() -> int) -> int:\n    return g()\n\nfn main():\n    var xs: list[int] = []\n    for k in range(number() + 3):\n        xs.push(k)\n    var ys = [1, 2, 3]\n    var s = 0\n    var i = number()\n{body}    print(s + i + ys.len())\n"
    )
}

#[test]
fn second_access_with_same_index_is_unchecked() {
    assert_checks("s += xs[i]\ns += xs[i]", 1, 1);
    assert_checks("xs[i] = 4\ns += xs[i]\nxs[i] = 5", 1, 2);
    assert_checks(
        "s += xs[i]\nif s > 2:\n    s += xs[i]\nelse:\n    s -= xs[i]",
        1,
        2,
    );
    assert_checks("s += xs[i]\nys.push(4)\nprint(\"a\")\ns += xs[i]", 1, 1);
}

#[test]
fn second_access_stays_checked_when_index_or_list_changed() {
    for change in [
        "i += 1",
        "i = number()",
        "i = -1",
        "xs.pop()",
        "xs.push(1)",
        "xs.clear()",
        "xs.remove(0)",
        "xs.insert(0, 1)",
        "xs.extend(ys)",
        "xs = [1]",
        "xs = ys",
        "xs = []",
    ] {
        assert_checks(&format!("s += xs[i]\n{change}\ns += xs[i]"), 2, 0);
        assert_checks(
            &format!("s += xs[i]\nif s > 2:\n    {change}\ns += xs[i]"),
            2,
            0,
        );
        assert_checks(
            &format!("s += xs[i]\nfor k in range(2):\n    s += xs[i]\n    {change}"),
            2,
            0,
        );
    }
}

#[test]
fn a_list_lent_to_a_function_or_closure_stays_checked() {
    assert_checks("s += xs[i]\ngrow(xs)\ns += xs[i]", 2, 0);
    assert_checks("s += xs[i]\ns += read(xs)\ns += xs[i]", 2, 0);
    assert_checks("grow(xs)\ns += xs[i]\ns += xs[i]\ngrow(xs)", 1, 1);
    assert_checks(
        "for k in range(xs.len()):\n    grow(xs)\n    s += xs[k]",
        1,
        0,
    );
    assert_checks(
        "s += xs[i]\nfor k in range(2):\n    s += xs[i]\n    grow(xs)",
        2,
        0,
    );
    assert_checks("s += xs[i]\ns += apply(fn(): xs.len())\ns += xs[i]", 2, 0);
    assert_checks(
        "s += xs[i]\nlet kept_copy = fn() -> int: xs.len()\ns += kept_copy()\ns += xs[i]",
        1,
        1,
    );
}

#[test]
fn access_on_one_path_does_not_prove_the_join() {
    assert_checks("if s > 2:\n    s += xs[i]\ns += xs[i]", 2, 0);
    assert_checks(
        "if s > 2:\n    s += xs[i]\nelse:\n    s += xs[i]\ns += xs[i]",
        3,
        0,
    );
    assert_checks("for k in range(3):\n    s += xs[i]\ns += xs[i]", 2, 0);
}

#[test]
fn guarded_index_is_unchecked() {
    assert_checks("if i >= 0 and i < xs.len():\n    s += xs[i]", 0, 1);
    assert_checks("if i >= 0:\n    if xs.len() > i:\n        s += xs[i]", 0, 1);
    assert_checks(
        "var j = 0\nif s > 1:\n    j = 2\nif j < xs.len():\n    s += xs[j]",
        0,
        1,
    );
    assert_checks("if i < 0 or i >= xs.len():\n    return\ns += xs[i]", 0, 1);
    assert_checks(
        "if s > 9 or i < 0 or i >= xs.len():\n    return\ns += xs[i]",
        0,
        1,
    );
    assert_checks(
        "if s > 9 and i >= 0 and i < xs.len() and xs[i] > 0:\n    s += xs[i]",
        0,
        2,
    );
    assert_checks("if not (i < 0 or i >= xs.len()):\n    s += xs[i]", 0, 1);
    assert_checks(
        "if i < 0:\n    return\nif i >= xs.len():\n    return\ns += xs[i]",
        0,
        1,
    );
}

#[test]
fn guard_that_does_not_prove_the_index_keeps_the_check() {
    for guard in [
        "if i < xs.len():",
        "if i >= 0:",
        "if i >= -1 and i < xs.len():",
        "if i >= 0 and i <= xs.len():",
        "if i >= 0 and i < ys.len():",
        "if i >= 0 or i < xs.len():",
        "if not (i >= 0 and i < xs.len()):",
        "if i >= 0 and i != xs.len():",
        "if i >= 0 or s > 1 or i < xs.len():",
        "if (i >= 0 and i < xs.len()) or s < 1:",
        "if i >= 0 and (i < xs.len() or s < 1):",
    ] {
        assert_checks(&format!("{guard}\n    s += xs[i]"), 1, 0);
    }
    for change in ["i += 1", "i -= 1", "xs.pop()", "xs.clear()", "xs = [1]"] {
        assert_checks(
            &format!("if i >= 0 and i < xs.len():\n    {change}\n    s += xs[i]"),
            1,
            0,
        );
    }
    assert_checks("if i >= 0 and i < xs.len():\n    s += 1\ns += xs[i]", 1, 0);
}

#[test]
fn constant_index_after_length_test() {
    assert_checks("if xs.len() > 2:\n    s += xs[2]\n    s += xs[0]", 0, 2);
    assert_checks("if xs.len() >= 3:\n    s += xs[2]", 0, 1);
    assert_checks("if xs.len() != 0:\n    s += xs[0]", 0, 1);
    assert_checks("if xs.len() == 0:\n    return\ns += xs[0]", 0, 1);
    assert_checks("s += ys[2]", 0, 1);
    assert_checks("s += ys[2]\ns += ys[0]\nys.pop()\ns += ys[0]", 1, 2);
}

#[test]
fn constant_index_out_of_the_tested_length_stays_checked() {
    assert_checks("if xs.len() > 2:\n    s += xs[3]", 1, 0);
    assert_checks("if xs.len() >= 2:\n    s += xs[2]", 1, 0);
    assert_checks("if xs.len() > 2:\n    s += xs[-1]", 1, 0);
    assert_checks("if xs.len() != 3:\n    s += xs[0]", 1, 0);
    assert_checks("if xs.len() < 9:\n    s += xs[0]", 1, 0);
    assert_checks("if xs.len() > 2:\n    s += ys[3]", 1, 0);
    assert_checks("if xs.len() > 2:\n    xs.pop()\n    s += xs[2]", 1, 0);
    assert_checks("s += ys[3]", 1, 0);
}

#[test]
fn increasing_while_loop_is_unchecked() {
    assert_checks(
        "var j = 0\nwhile j < xs.len():\n    s += xs[j]\n    j += 1",
        0,
        1,
    );
    assert_checks(
        "var j = 1\nwhile j < xs.len():\n    xs[j] = xs[j] + 1\n    if s > 3:\n        j += 2\n    j += 1",
        0,
        2,
    );
    assert_checks(
        "var j = 0\nwhile j < xs.len():\n    s += xs[j]\n    xs.pop()\n    j += 1",
        0,
        1,
    );
}

#[test]
fn while_loop_that_may_leave_the_range_stays_checked() {
    for (start, body) in [
        ("0", "s += xs[j]\n    j -= 1"),
        ("0", "s += xs[j]\n    j += i"),
        ("0", "s += xs[j]\n    j = number()"),
        ("0", "j += 1\n    s += xs[j]"),
        ("0", "xs.pop()\n    s += xs[j]\n    j += 1"),
        ("0", "xs = [1]\n    s += xs[j]\n    j += 1"),
        ("0", "s += ys[j]\n    j += 1"),
        ("-1", "s += xs[j]\n    j += 1"),
        ("i", "s += xs[j]\n    j += 1"),
    ] {
        assert_checks(
            &format!("var j = {start}\nwhile j < xs.len():\n    {body}"),
            1,
            0,
        );
    }
    assert_checks(
        "var j = 0\nlet n = xs.len()\nwhile j < n:\n    s += xs[j]\n    xs.pop()\n    j += 1",
        1,
        0,
    );
}

#[test]
fn index_shifted_by_a_constant_is_unchecked() {
    for body in [
        "for k in range(1, xs.len()):\n    s += xs[k - 1]",
        "for k in range(2, xs.len()):\n    s += xs[k - 2]",
        "for k in range(xs.len() - 1):\n    s += xs[k + 1]",
        "if i > 0 and i < xs.len():\n    s += xs[i - 1]",
        "if i > 0:\n    let p = i - 1\n    if i < xs.len():\n        s += xs[p]",
        "if i > 0 and i <= xs.len() - 1:\n    s += xs[i - 1]",
        "if i >= 0 and i + 1 < xs.len():\n    s += xs[i + 1]",
        "if i >= 0 and i + 2 < xs.len():\n    s += xs[i + 1]",
        "if i >= 0 and i < xs.len() - 1:\n    s += xs[i + 1]",
        "if xs.len() > 0:\n    s += xs[xs.len() - 1]",
        "var j = 1\nwhile j < xs.len():\n    s += xs[j - 1]\n    j += 1",
    ] {
        assert_checks(body, 0, 1);
    }
    assert_checks("s += xs[i + 1]\ns += xs[i + 1]", 1, 1);
    assert_checks("s += xs[i - 1]\ns += xs[i]\ns += xs[i - 1]", 2, 1);
}

#[test]
fn shifted_index_that_may_leave_the_list_stays_checked() {
    for body in [
        "for k in range(xs.len()):\n    s += xs[k - 1]",
        "for k in range(1, xs.len()):\n    s += xs[k - 2]",
        "for k in range(xs.len()):\n    s += xs[k + 1]",
        "for k in range(xs.len() - 1):\n    s += xs[k + 2]",
        "for k in range(1, xs.len() + 1):\n    s += xs[k]",
        "for k in range(-1, xs.len()):\n    s += xs[k]",
        "if i >= 0 and i < xs.len():\n    s += xs[i - 1]",
        "if i > 0:\n    s += xs[i - 1]",
        "if i > 0 and i <= xs.len():\n    s += xs[i]",
        "if i >= 0 and i + 1 < xs.len():\n    s += xs[i + 2]",
        "if i + 1 < xs.len():\n    s += xs[i + 1]",
        "if i > 0 and i < xs.len():\n    xs.pop()\n    s += xs[i - 1]",
        "if i > 0 and i < xs.len():\n    i -= 1\n    s += xs[i - 1]",
        "if i > 0 and i < xs.len():\n    s += ys[i - 1]",
        "s += xs[xs.len() - 1]",
        "if xs.len() > 1:\n    s += xs[xs.len() - 3]",
        "var j = 1\nwhile j < xs.len():\n    s += xs[j - 1]\n    j -= 1",
        "var j = 1\nwhile j < xs.len():\n    s += xs[j - 1]\n    j = 0",
        "var j = 3\nfor k in range(2):\n    if j < xs.len():\n        s += xs[j - 1]\n    j = k",
    ] {
        assert_checks(body, 1, 0);
    }
}

#[test]
fn a_value_doubled_many_times_does_not_overflow_the_compiler() {
    for start in ["if i > 0:", "if i >= -5:"] {
        let doubling = "    i += i\n".repeat(200);
        assert_checks(&format!("{start}\n{doubling}    s += xs[i]"), 1, 0);
    }
}

#[test]
fn wrapping_counter_in_unchecked_function_stays_checked() {
    let src = |mark: &str| {
        format!(
            "{mark}fn f(xs: list[int]) -> int:\n    var s = 0\n    var j = 0\n    while j < xs.len():\n        s = xs[j]\n        j += 4611686018427387904\n    return s\n\nfn main():\n    print(f([1]))\n"
        )
    };
    assert_eq!(checks(&src("")), (0, 1));
    assert_eq!(checks(&src("@unchecked\n")), (1, 0));
}

#[test]
fn borrowed_list_parameter_follows_the_same_rules() {
    let f = |params: &str, body: &str| {
        format!("fn number() -> int:\n    return 1\n\nfn grow(xs: inout list[int]):\n    xs.pop()\n\nfn f({params}) -> int:\n    var s = 0\n    var j = 0\n{body}    return s\n\nfn main():\n    print(1)\n")
    };
    let read = "xs: list[int], i: int";
    let write = "xs: inout list[int], i: int";
    assert_eq!(
        checks(&f(
            read,
            "    while j < xs.len():\n        s += xs[j]\n        j += 1\n"
        )),
        (0, 1)
    );
    assert_eq!(checks(&f(read, "    s += xs[i]\n    s += xs[i]\n")), (1, 1));
    for change in [
        "grow(xs)",
        "xs.pop()",
        "xs.clear()",
        "xs = [1]",
        "s += number()",
    ] {
        assert_eq!(
            checks(&f(
                write,
                &format!("    s += xs[i]\n    {change}\n    s += xs[i]\n")
            )),
            (2, 0),
            "{change}"
        );
    }
}

#[test]
fn suspension_forgets_everything() {
    let src = |between: &str| {
        format!("import std.task as task\n\nasync fn f(i: int) -> int:\n    var xs = [1, 2, 3]\n    var s = xs[i]\n{between}    s += xs[i]\n    return s\n\nasync fn main():\n    print(await f(1))\n")
    };
    let ir = optimized(&src("    await task.sleep_ms(1)\n"));
    assert!(!ir.contains("IndexU("), "{ir}");
}

fn switches(body: &str) -> usize {
    optimized(&program(body)).matches("Switch {").count()
}

#[test]
fn match_on_a_known_variant_is_folded() {
    let twice = "match a:\n    Dot => s += 1\n    Line(n) => s += n";
    assert_eq!(
        switches(&format!(
            "let a = Line(4)\nprint(\"x\")\ns += number()\n{twice}"
        )),
        0
    );
    assert_eq!(
        switches(&format!(
            "var a = Dot\nif i > 3:\n    a = Line(1)\nelse:\n    a = Line(2)\n{twice}"
        )),
        0
    );
    assert_eq!(
        switches(&format!("var a = Dot\nif i > 3:\n    a = Line(1)\n{twice}")),
        1
    );
    assert_eq!(
        switches(&format!(
            "var a = Dot\nfor k in range(3):\n    {}\n    a = Line(k)",
            twice.replace('\n', "\n    ")
        )),
        1
    );
}

fn checks_on_a_shelf(body: &str) -> (usize, usize) {
    let body: String = body.lines().map(|l| format!("    {l}\n")).collect();
    checks(&format!(
        "struct Shelf:\n    items: list[int]\n    rows: list[list[int]]\n    n: int\n    name: str\n\nfn empty() -> Shelf:\n    return Shelf(items=[], rows=[], n=0, name=\"\")\n\nfn cut(b: inout Shelf):\n    b.items.pop()\n\nfn grow(xs: inout list[int]):\n    xs.pop()\n\nfn number() -> int:\n    return 1\n\nfn f(b: inout Shelf, other: inout Shelf, i: int, j: int) -> int:\n    var s = 0\n{body}    return s\n\nfn main():\n    print(1)\n"
    ))
}

#[test]
fn a_list_inside_a_struct_is_measured_like_any_other() {
    for body in [
        "for k in range(b.items.len()):\n    s += b.items[k]",
        "for k in range(b.items.len()):\n    b.items[k] = s",
        "for k in range(b.items.len()):\n    b.n = k\n    b.name = \"x\"\n    s += b.items[k]",
        "if i >= 0 and i < b.items.len():\n    s += b.items[i]",
    ] {
        assert_eq!(checks_on_a_shelf(body), (0, 1), "{body}");
    }
    let nested = "for k in range(b.rows.len()):\n    for m in range(b.rows[k].len()):\n        s += b.rows[k][m]";
    assert_eq!(checks_on_a_shelf(nested), (0, 3));
    assert_eq!(
        checks_on_a_shelf("s += b.rows[i][j]\ns += b.rows[i][j]"),
        (1, 2)
    );
    assert_eq!(
        checks_on_a_shelf(
            "s += b.items[i]\ns += other.items[i]\ns += b.rows[i][j]\ns += b.rows[j][i]"
        ),
        (4, 0),
        "different lists have different lengths"
    );
}

#[test]
fn a_list_inside_a_struct_that_may_have_changed_stays_checked() {
    for change in [
        "b.items.pop()",
        "b.items.push(1)",
        "b.items.clear()",
        "b.items = [1]",
        "b.items = other.items",
        "b = empty()",
        "b = other",
        "cut(b)",
        "cut(other)",
        "grow(b.items)",
        "s += number()",
        "other = empty()",
        "other.items.pop()",
    ] {
        let twice = format!("s += b.items[i]\n{change}\ns += b.items[i]");
        assert_eq!(checks_on_a_shelf(&twice), (2, 0), "{change}");
        let on_one_path = format!("s += b.items[i]\nif s > 2:\n    {change}\ns += b.items[i]");
        assert_eq!(checks_on_a_shelf(&on_one_path), (2, 0), "{change}");
        let in_a_loop =
            format!("s += b.items[i]\nfor k in range(2):\n    s += b.items[i]\n    {change}");
        assert_eq!(checks_on_a_shelf(&in_a_loop), (2, 0), "{change}");
    }
}

#[test]
fn an_inner_list_that_may_have_moved_stays_checked() {
    for change in [
        "b.rows.remove(0)",
        "b.rows.insert(0, [1])",
        "b.rows[0] = []",
        "b.rows[i].pop()",
        "b.rows = [[1]]",
        "other.rows[j] = [1]",
    ] {
        let body = format!("if i >= 0 and i < b.rows.len() and j >= 0 and j < b.rows[i].len():\n    {change}\n    s += b.rows[i][j]");
        let (_, unchecked) = checks_on_a_shelf(&body);
        let only_the_guards_own_accesses = 1;
        let row_count_survives = usize::from(change.contains("rows[i].pop"));
        assert!(
            unchecked <= only_the_guards_own_accesses + row_count_survives,
            "{change}: {unchecked}"
        );
    }
    assert_checks(
        "var g = [[1, 2], [3]]\nif i < 2 and i >= 0 and s < g[i].len() and s >= 0:\n    g = [[], []]\n    s += g[i][s]",
        1,
        2,
    );
}

#[test]
fn a_loop_that_only_counts_down_stays_below_the_length() {
    for body in [
        "var k = xs.len() - 1\nwhile k >= 0:\n    s += xs[k]\n    k -= 1",
        "var k = xs.len() - 1\nwhile k > 0:\n    s += xs[k]\n    k -= 2",
        "if i < xs.len():\n    while i >= 0:\n        s += xs[i]\n        i -= 1",
        "if i + 1 < xs.len():\n    while i >= 0:\n        s += xs[i + 1]\n        i -= 1",
    ] {
        assert_checks(body, 0, 1);
    }
}

#[test]
fn a_loop_that_may_count_past_either_end_stays_checked() {
    for body in [
        "var k = xs.len()\nwhile k >= 0:\n    s += xs[k]\n    k -= 1",
        "var k = xs.len() - 1\nwhile s < 9:\n    s += xs[k]\n    k -= 1",
        "var k = xs.len() - 1\nwhile k >= -1:\n    s += xs[k]\n    k -= 1",
        "var k = xs.len() - 1\nwhile k >= 0:\n    s += xs[k]\n    k -= s",
        "var k = xs.len() - 1\nwhile k >= 0:\n    s += xs[k]\n    k -= -1",
        "var k = xs.len() - 1\nwhile k >= 0:\n    s += xs[k]\n    if s > 2:\n        k += 2\n    k -= 1",
        "var k = xs.len() - 1\nwhile k >= 0:\n    s += xs[k]\n    xs.pop()\n    k -= 1",
        "if i < xs.len():\n    while i >= 0:\n        s += xs[i + 1]\n        i -= 1",
    ] {
        assert_checks(body, 1, 0);
    }
}

#[test]
fn an_array_is_as_long_as_its_type_says() {
    let with_array = |body: &str| format!("var a: array[int, 4] = [1, 2, 3, 4]\n{body}");
    for body in [
        "for k in range(4):\n    a[k] = s",
        "for k in range(3):\n    s += a[k + 1]",
        "s += a[3]",
        "if i >= 0 and i < 4:\n    grow(xs)\n    s += a[i]",
    ] {
        assert_checks(&with_array(body), 0, 1);
    }
    for body in [
        "s += a[i]",
        "for k in range(5):\n    s += a[k]",
        "for k in range(4):\n    s += a[k + 1]",
        "if i < 4:\n    s += a[i]",
        "for k in range(xs.len()):\n    s += a[k]",
    ] {
        assert_checks(&with_array(body), 1, 0);
    }
}

#[test]
fn a_change_to_any_list_forgets_lengths_read_through_a_returned_reference() {
    let function = |change: &str| {
        format!(
            "fn same(xs: list[int]) -> ref list[int]:\n    return xs\n\nfn f(xs: list[int], ys: list[int], i: int) -> int:\n    var zs = ys\n    let r = same(xs)\n    if i >= 0 and i < r.len():\n        {change}\n        return r[i]\n    return zs.len()\n\nfn main():\n    print(f([1, 2], [3], 1))\n"
        )
    };
    assert_eq!(checks(&function("pass")), (0, 1));
    assert_eq!(checks(&function("zs.pop()")), (1, 0));
}
