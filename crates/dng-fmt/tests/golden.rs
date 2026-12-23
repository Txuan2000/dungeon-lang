//! Messy input → canonical output, one case per group of rules.
use dng_fmt::format;

#[track_caller]
fn check(input: &str, expected: &str) {
    let got = format(input).unwrap_or_else(|e| panic!("format failed: {e}\n{input}"));
    assert_eq!(
        got, expected,
        "\n--- got ---\n{got}--- expected ---\n{expected}"
    );
    assert_eq!(format(&got).unwrap(), got, "not idempotent");
}

#[test]
fn indentation_two_spaces_and_tabs() {
    check(
        "fn main():\n  let x = 1\n  if x == 1:\n\t\tprint(x)\n\t\twhile x < 3:\n\t\t   x = x + 1\n  print(x)\r\n",
        "fn main():\n    let x = 1\n    if x == 1:\n        print(x)\n        while x < 3:\n            x = x + 1\n    print(x)\n",
    );
}

#[test]
fn operator_comma_colon_spacing() {
    check(
        "struct P :\n    x : int\n    y:list[ int ]\nfn f[T:Ord]( a:int,b : int )->int:\n    var z=-a+b*-3\n    z+=1\n    z = (z- -1)%2\n    if z>=3 and not(a==b) or z<<1!=0:\n        return -z\n    let t=( 1 , 2 , )\n    let d = {\"a\":1, \"b\" : t.0}\n    return foo( a )?.b[ 0 ]\n",
        "struct P:\n    x: int\n    y: list[int]\n\nfn f[T: Ord](a: int, b: int) -> int:\n    var z = -a + b * -3\n    z += 1\n    z = (z - -1) % 2\n    if z >= 3 and not (a == b) or z << 1 != 0:\n        return -z\n    let t = (1, 2,)\n    let d = {\"a\": 1, \"b\": t.0}\n    return foo(a)?.b[0]\n",
    );
}

#[test]
fn named_args_arrows_match() {
    check(
        "fn main():\n    let h = Hero(name = \"An\" , hp=30)\n    match h.hp :\n        -1=>print( \"neg\" )\n        _ =>  print(h.name)\n",
        "fn main():\n    let h = Hero(name=\"An\", hp=30)\n    match h.hp:\n        -1 => print(\"neg\")\n        _ => print(h.name)\n",
    );
}

#[test]
fn comments() {
    check(
        "# header\nimport std.fs\n# about f\n@safe\nfn f(x: int) -> int:     #trailing\n    # inside\n    return x   #   spaced\n        # deeper comment\n",
        "# header\nimport std.fs\n\n# about f\n@safe\nfn f(x: int) -> int:  # trailing\n    # inside\n    return x  # spaced\n    # deeper comment\n",
    );
}

#[test]
fn blank_lines() {
    check(
        "\n\nimport std.fs\nimport std.fmt\n\n\nimport std.os\nstruct A:\n    x: int\nfn f():\n\n\n    let a = 1\n\n\n\n    if a == 1:\n\n        print(a)\n\n    print(a)\n\n\n\nfn g():\n    pass_it()\n\n\n",
        "import std.fs\nimport std.fmt\n\nimport std.os\n\nstruct A:\n    x: int\n\nfn f():\n    let a = 1\n\n    if a == 1:\n        print(a)\n\n    print(a)\n\nfn g():\n    pass_it()\n",
    );
}

#[test]
fn multiline_brackets() {
    check(
        "fn main():\n    let xs=[\n            1,2,\n\n              3,\n         ]\n    print(foo(xs,\n  bar(1,\n    2)))\n    var h = Hero(\n        name=\"An\",\n        inventory=[Sword(2)]\n        )\n",
        "fn main():\n    let xs = [\n        1, 2,\n\n        3,\n    ]\n    print(foo(xs,\n        bar(1,\n            2)))\n    var h = Hero(\n        name=\"An\",\n        inventory=[Sword(2)]\n    )\n",
    );
}

#[test]
fn strings_untouched() {
    check(
        "fn main():\n    let s=\"a  #  b:c ,x\"\n    let t =  f\"{a+b:>8}  # x {d[\"k\"]} ,y\"\n    let c=  '#'\n    let u  =  \"\"\"keep   \n   this  ,  # not a comment\n\"\"\"\n    print(f\"\"\"x  {u}\n  y\"\"\" ,s)\n",
        "fn main():\n    let s = \"a  #  b:c ,x\"\n    let t = f\"{a+b:>8}  # x {d[\"k\"]} ,y\"\n    let c = '#'\n    let u = \"\"\"keep   \n   this  ,  # not a comment\n\"\"\"\n    print(f\"\"\"x  {u}\n  y\"\"\", s)\n",
    );
}

#[test]
fn lambda_block_in_brackets() {
    check(
        "import std.thread\nfn main():\n  let r = thread.scope(fn(s):\n      let h = s.spawn(fn(): sum( xs ))\n      return h.join()\n  )\n  print(r)\n",
        "import std.thread\n\nfn main():\n    let r = thread.scope(fn(s):\n        let h = s.spawn(fn(): sum(xs))\n        return h.join()\n    )\n    print(r)\n",
    );
}

#[test]
fn unparseable_is_err() {
    for src in [
        "fn main(:\n",
        "fn main():\n    let s = \"unterminated\n",
        "fn main():\n    let x = 1 $ 2\n",
        "fn main():\n        x = 1\n    y = 2\n  z = 3\n",
        "fn main():\n\tlet x = (\n",
        "    let x = 1\n",
        "let f = f\"{x\n",
        "x = '\n",
    ] {
        assert!(format(src).is_err(), "expected Err for {src:?}");
    }
    assert_eq!(format("").unwrap(), "");
}

#[test]
fn comment_between_attr_and_fn() {
    check(
        "@safe\n# why\nfn f():\n    pass_it()\n@test\n   # a\n\n# b\nfn g():\n    pass_it()\n",
        "@safe\n# why\nfn f():\n    pass_it()\n\n@test\n# a\n\n# b\nfn g():\n    pass_it()\n",
    );
}

#[test]
fn fstring_nested_braces_and_strings() {
    check(
        "fn main():\n    let a =  f\"{ {\"k\":1}[\"k\"] }  {fmt(\"}\",x)} {{lit}}  #z\"\n",
        "fn main():\n    let a = f\"{ {\"k\":1}[\"k\"] }  {fmt(\"}\",x)} {{lit}}  #z\"\n",
    );
}

#[test]
fn fstring_nested_format_spec_is_kept() {
    // nested format specs are valid since 2026-12-04 (user-approved change of this test):
    // the formatter must keep them byte for byte
    let src = "fn main():\n    let b = f\"{d:>{w}}\"\n";
    assert_eq!(format(src).as_deref(), Ok(src));
}

#[test]
fn raw_strings_kept_verbatim() {
    let s = r#"fn main():
    let a = r"a\nb\"
    let b = r"""x\ y
  {z}   "q"
"""
    let r = 1
"#;
    assert_eq!(format(s).as_deref(), Ok(s));
}

#[test]
fn utf8_bom_is_kept() {
    check(
        "\u{feff}fn main():\n  print( 1 )\n",
        "\u{feff}fn main():\n    print(1)\n",
    );
}
