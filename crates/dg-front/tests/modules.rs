//! User modules through a fake `ModuleLoader` (the front end never reads files).
use dg_ast::{Diag, SourceMap};
use dg_front::{compile_with, Loaders, Mode, Output, TargetInfo};

fn run(main: &str, files: &[(&str, &str)]) -> (SourceMap, Result<Output, Vec<Diag>>) {
    let load = |n: &str| -> Result<(String, String), String> {
        files
            .iter()
            .find(|(k, _)| *k == n)
            .map(|(k, v)| (format!("{k}.dg"), v.to_string()))
            .ok_or_else(|| format!("không tìm thấy file `{n}`"))
    };
    let mut sm = SourceMap::default();
    let f = sm.add("main.dg", main);
    let t = TargetInfo {
        os: "linux".into(),
        arch: "x86_64".into(),
    };
    let loaders = Loaders {
        c_headers: None,
        modules: Some(&load),
        python: None,
    };
    let r = compile_with(&mut sm, f, &t, loaders, Mode::Normal);
    (sm, r)
}

fn errors(main: &str, files: &[(&str, &str)]) -> String {
    let (sm, r) = run(main, files);
    r.err()
        .unwrap_or_else(|| panic!("expected errors"))
        .iter()
        .map(|d| d.render(&sm))
        .collect()
}

const UTIL: &str = "struct P:\n    x: int\n\nimpl P:\n    fn get(self) -> int:\n        return self.x\n\nfn mk(a: int) -> P:\n    return P(x=a)\n";

#[test]
fn qualified_use_and_nested_imports() {
    let (sm, r) = run(
        "import util\nimport game.world\n\nfn main():\n    let p: util.P = util.mk(1)\n    print(world.f(p))\n",
        &[
            ("util", UTIL),
            ("game.world", "import util\n\nfn f(p: util.P) -> int:\n    return p.get() + 1\n"),
        ],
    );
    let out =
        r.unwrap_or_else(|ds| panic!("{}", ds.iter().map(|d| d.render(&sm)).collect::<String>()));
    dg_ir::validate::validate(&out.program).unwrap();
}

#[test]
fn bare_names_are_not_imported() {
    let e = errors(
        "import util\n\nfn main():\n    let p = mk(1)\n",
        &[("util", UTIL)],
    );
    assert!(e.contains("mk"), "{e}");
}

#[test]
fn cycle() {
    let e = errors(
        "import a\n\nfn main():\n    a.f()\n",
        &[
            ("a", "import b\n\nfn f():\n    b.g()\n"),
            ("b", "import a\n\nfn g():\n    a.f()\n"),
        ],
    );
    assert!(e.contains("vòng lặp import: a -> b -> a"), "{e}");
}

#[test]
fn missing_file_reports_on_the_import() {
    let e = errors("import nope\n\nfn main():\n    nope.f()\n", &[]);
    assert!(
        e.contains("không nạp được module `nope`") && e.contains("main.dg:1:1"),
        "{e}"
    );
}

#[test]
fn user_module_cannot_use_std_only_attrs() {
    let e = errors(
        "import m\n\nfn main():\n    m.f()\n",
        &[("m", "@extern(\"x\")\nfn f()\n")],
    );
    assert!(e.contains("`@extern` chỉ dùng trong thư viện chuẩn"), "{e}");
}

#[test]
fn user_module_named_like_std_is_rejected() {
    let e = errors(
        "import fs\n\nfn main():\n    fs.f()\n",
        &[("fs", "fn f():\n    return\n")],
    );
    assert!(e.contains("trùng với module thư viện chuẩn"), "{e}");
}

#[test]
fn without_loader_user_imports_are_unsupported() {
    let mut sm = SourceMap::default();
    let f = sm.add("main.dg", "import util\n\nfn main():\n    util.f()\n");
    let t = TargetInfo {
        os: "linux".into(),
        arch: "x86_64".into(),
    };
    let ds = dg_front::compile(&mut sm, f, &t, None).err().unwrap();
    assert!(ds.iter().any(|d| d.msg.contains("ngoài thư viện chuẩn")));
}
