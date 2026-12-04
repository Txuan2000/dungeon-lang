use dng_ast::*;
use dng_parse::parse_file;

fn parts(src: &str) -> Vec<FPart> {
    let mut sm = SourceMap::default();
    let f = sm.add("test.dng", src);
    let mut id = 0;
    let m = parse_file(f, src, &mut id)
        .unwrap_or_else(|ds| panic!("{}", ds.iter().map(|d| d.render(&sm)).collect::<String>()));
    let ItemKind::Fn(fd) = &m.items[0].kind else {
        panic!()
    };
    let StmtKind::Expr(call) = &fd.body.as_ref().unwrap().stmts[0].kind else {
        panic!()
    };
    let ExprKind::Call { args, .. } = &call.kind else {
        panic!()
    };
    let ExprKind::FStr(p) = &args[0].value.kind else {
        panic!()
    };
    p.clone()
}

#[test]
fn nested_width_and_precision() {
    let p = parts("fn main():\n    print(f\"{x:>{w}.{p + 1}}|{y:*^{n}}|{z:5}\")\n");
    let FPart::FmtDyn { spec, args, .. } = &p[0] else {
        panic!("{:?}", p[0])
    };
    assert_eq!(spec, ">{}.{}");
    assert_eq!(args.len(), 2);
    assert!(matches!(&p[1], FPart::Lit(s) if s == "|"));
    let FPart::FmtDyn { spec, args, .. } = &p[2] else {
        panic!()
    };
    assert_eq!((spec.as_str(), args.len()), ("*^{}", 1));
    // a spec without nesting is still the plain variant
    assert!(matches!(&p[4], FPart::Fmt { spec, .. } if spec == "5"));
}

#[test]
fn nested_errors() {
    for src in [
        "fn main():\n    print(f\"{x:{}}\")\n",
        "fn main():\n    print(f\"{x:>{w}\")\n",
    ] {
        let mut sm = SourceMap::default();
        let f = sm.add("test.dng", src);
        let mut id = 0;
        assert!(parse_file(f, src, &mut id).is_err(), "{src}");
    }
}
