use dg_cbind::cpp::{generate, CppBinding, CppOpts};
use dg_cbind::Skipped;
use serde_json::{json, Value};
use std::collections::HashMap;

fn bind(decls: Vec<Value>) -> CppBinding {
    bind_with(decls, &HashMap::new())
}

fn bind_with(decls: Vec<Value>, rejected: &HashMap<String, String>) -> CppBinding {
    let ast = json!({"kind": "TranslationUnitDecl", "inner": decls}).to_string();
    let opts = CppOpts {
        header: "x.hpp",
        c_long_bits: 32,
        ptr_bits: 64,
        rejected,
    };
    generate(&ast, &opts).expect("generate")
}

fn ty(q: &str) -> Value {
    json!({ "qualType": q })
}

fn signature(ret: &str, params: &[(&str, &str)], suffix: &str) -> String {
    let types: Vec<&str> = params.iter().map(|(_, t)| *t).collect();
    format!("{ret} ({}){suffix}", types.join(", "))
}

fn param_nodes(params: &[(&str, &str)]) -> Vec<Value> {
    params
        .iter()
        .map(|(n, t)| json!({"kind": "ParmVarDecl", "name": n, "type": ty(t)}))
        .collect()
}

fn function(name: &str, ret: &str, params: &[(&str, &str)]) -> Value {
    json!({
        "kind": "FunctionDecl",
        "name": name,
        "type": ty(&signature(ret, params, "")),
        "inner": param_nodes(params),
    })
}

fn method(name: &str, ret: &str, params: &[(&str, &str)], suffix: &str) -> Value {
    json!({
        "kind": "CXXMethodDecl",
        "name": name,
        "type": ty(&signature(ret, params, suffix)),
        "inner": param_nodes(params),
    })
}

fn constructor(class: &str, params: &[(&str, &str)]) -> Value {
    json!({
        "kind": "CXXConstructorDecl",
        "name": class,
        "type": ty(&signature("void", params, "")),
        "inner": param_nodes(params),
    })
}

fn destructor(class: &str) -> Value {
    json!({"kind": "CXXDestructorDecl", "name": format!("~{class}"), "type": ty("void () noexcept")})
}

fn access(level: &str) -> Value {
    json!({"kind": "AccessSpecDecl", "access": level})
}

fn field(name: &str, t: &str) -> Value {
    json!({"kind": "FieldDecl", "name": name, "type": ty(t)})
}

fn record(tag: &str, name: &str, members: Vec<Value>) -> Value {
    json!({
        "kind": "CXXRecordDecl",
        "name": name,
        "tagUsed": tag,
        "completeDefinition": true,
        "inner": members,
    })
}

fn with_data(mut record: Value, data: Value) -> Value {
    record["definitionData"] = data;
    record
}

fn plain_data() -> Value {
    json!({
        "isAggregate": true,
        "isStandardLayout": true,
        "isTriviallyCopyable": true,
        "hasUserDeclaredConstructor": false,
        "defaultCtor": {"exists": false},
    })
}

fn widget() -> Value {
    record(
        "class",
        "Widget",
        vec![
            access("public"),
            constructor("Widget", &[("v", "int")]),
            method("get", "int", &[], " const"),
            destructor("Widget"),
        ],
    )
}

fn skipped_named<'a>(b: &'a CppBinding, name: &str) -> &'a Skipped {
    b.binding
        .skipped
        .iter()
        .find(|s| s.name == name)
        .unwrap_or_else(|| panic!("`{name}` không bị bỏ qua; skipped = {:?}", names(b)))
}

fn names(b: &CppBinding) -> Vec<&str> {
    b.binding.skipped.iter().map(|s| s.name.as_str()).collect()
}

#[test]
fn class_with_constructor_method_and_destructor() {
    let b = bind(vec![widget()]);
    let dg = &b.binding.dg_src;
    assert!(dg.contains("fn Widget_new(v: i32)"), "{dg}");
    assert!(dg.contains("fn Widget_get(object: ptr[Widget])"), "{dg}");
    assert!(dg.contains("fn Widget_delete(object: ptr[Widget])"), "{dg}");
    assert!(b.wrapper.contains("new ::Widget(v)"), "{}", b.wrapper);
    assert!(b.wrapper.contains(").get()"), "{}", b.wrapper);
    assert!(b.wrapper.contains("delete "), "{}", b.wrapper);
    assert!(b.binding.skipped.is_empty(), "{:?}", names(&b));
}

#[test]
fn overloads_get_different_dungeon_names() {
    let b = bind(vec![
        function("add", "int", &[("a", "int"), ("b", "int")]),
        function("add", "double", &[("x", "double")]),
    ]);
    let dg = &b.binding.dg_src;
    assert!(dg.contains("fn add_i32_i32("), "{dg}");
    assert!(dg.contains("fn add_float("), "{dg}");
    assert!(!dg.contains("fn add("), "{dg}");
}

#[test]
fn plain_struct_passed_by_value() {
    let point = with_data(
        record(
            "struct",
            "Point",
            vec![field("x", "int"), field("y", "double")],
        ),
        plain_data(),
    );
    let b = bind(vec![point, function("norm", "double", &[("p", "Point")])]);
    let dg = &b.binding.dg_src;
    assert!(
        dg.contains("struct Point:\n    x: i32\n    y: float\n"),
        "{dg}"
    );
    assert!(dg.contains("fn norm(p: Point)"), "{dg}");
    assert!(
        b.wrapper.contains("dgcpp_same<::Point>(p)"),
        "{}",
        b.wrapper
    );
}

#[test]
fn struct_with_user_constructor_is_not_plain() {
    let boxed = with_data(
        record(
            "struct",
            "Boxed",
            vec![
                access("public"),
                constructor("Boxed", &[("v", "int")]),
                field("v", "int"),
            ],
        ),
        json!({
            "isAggregate": true,
            "isStandardLayout": true,
            "isTriviallyCopyable": true,
            "hasUserDeclaredConstructor": true,
            "defaultCtor": {"exists": false},
        }),
    );
    let b = bind(vec![boxed, function("size_of", "int", &[("b", "Boxed")])]);
    let dg = &b.binding.dg_src;
    assert!(!dg.contains("struct Boxed:"), "{dg}");
    assert!(dg.contains("struct Boxed\n"), "{dg}");
    assert!(dg.contains("fn size_of(b: ptr[Boxed])"), "{dg}");
    assert!(!b.wrapper.contains("dgcpp_same<::Boxed>"), "{}", b.wrapper);
}

#[test]
fn double_is_float_and_int64_is_i64() {
    let b = bind(vec![function(
        "scale",
        "double",
        &[("x", "double"), ("n", "int64_t")],
    )]);
    let dg = &b.binding.dg_src;
    assert!(
        dg.contains("fn scale(x: float, n: i64) -> Result[float, str]"),
        "{dg}"
    );
}

#[test]
fn std_string_parameter_and_return() {
    let b = bind(vec![function(
        "greet",
        "std::string",
        &[("who", "std::string")],
    )]);
    let dg = &b.binding.dg_src;
    assert!(
        dg.contains("fn greet(who: str) -> Result[str, str]"),
        "{dg}"
    );
    let refuses_nul = dg.find("if who.contains(\"\\0\"):").expect("NUL check");
    assert!(refuses_nul < dg.rfind("unsafe:").unwrap(), "{dg}");
    assert!(b.wrapper.contains("std::string(who)"), "{}", b.wrapper);
    assert!(
        b.wrapper.contains("dgcpp_give(std::string("),
        "{}",
        b.wrapper
    );
}

#[test]
fn enum_constants_and_parameter() {
    let color = json!({
        "kind": "EnumDecl",
        "name": "Color",
        "fixedUnderlyingType": ty("int"),
        "inner": [
            {"kind": "EnumConstantDecl", "name": "Red"},
            {"kind": "EnumConstantDecl", "name": "Green", "inner": [{"kind": "IntegerLiteral", "value": "5"}]},
        ],
    });
    let b = bind(vec![color, function("paint", "Color", &[("c", "Color")])]);
    let dg = &b.binding.dg_src;
    assert!(dg.contains("const Red: i32 = 0"), "{dg}");
    assert!(dg.contains("const Green: i32 = 5"), "{dg}");
    assert!(dg.contains("fn paint(c: i32) -> Result[i32, str]"), "{dg}");
    assert!(
        b.wrapper.contains("static_cast<::Color>(c)"),
        "{}",
        b.wrapper
    );
}

#[test]
fn operators_and_templates_are_skipped_with_reason() {
    let gadget = record(
        "class",
        "Gadget",
        vec![
            access("public"),
            method("operator==", "bool", &[("o", "Gadget")], " const"),
        ],
    );
    let b = bind(vec![
        gadget,
        function("operator+", "int", &[("a", "int"), ("b", "int")]),
        json!({"kind": "FunctionTemplateDecl", "name": "maxof"}),
    ]);
    assert!(skipped_named(&b, "operator+").why.contains("toán tử"));
    assert!(skipped_named(&b, "Gadget.operator==")
        .why
        .contains("toán tử"));
    assert!(skipped_named(&b, "maxof").why.contains("template"));
    assert!(
        !b.binding.dg_src.contains("fn Gadget_operator"),
        "{}",
        b.binding.dg_src
    );
}

#[test]
fn private_method_is_not_bound() {
    let secretive = record(
        "class",
        "Secretive",
        vec![
            access("private"),
            method("hidden", "int", &[], ""),
            access("public"),
            method("visible", "int", &[], ""),
        ],
    );
    let b = bind(vec![secretive]);
    let dg = &b.binding.dg_src;
    assert!(!dg.contains("Secretive_hidden"), "{dg}");
    assert!(
        dg.contains("fn Secretive_visible(object: ptr[Secretive])"),
        "{dg}"
    );
    assert!(!b.wrapper.contains("hidden"), "{}", b.wrapper);
}

#[test]
fn rejected_name_is_skipped() {
    let rejected = HashMap::from([("legacy".to_string(), "không khớp kiểu".to_string())]);
    let b = bind_with(vec![function("legacy", "void", &[("n", "int")])], &rejected);
    assert!(skipped_named(&b, "legacy")
        .why
        .contains("trình biên dịch C++ từ chối lời gọi"));
    assert!(
        !b.binding.dg_src.contains("fn legacy("),
        "{}",
        b.binding.dg_src
    );
}

fn mixed_binding() -> CppBinding {
    bind(vec![
        widget(),
        function("add", "int", &[("a", "int"), ("b", "int")]),
        function("add", "double", &[("x", "double")]),
        function("greet", "std::string", &[("who", "std::string")]),
        function("scale", "double", &[("x", "double"), ("n", "int64_t")]),
    ])
}

#[test]
fn every_wrapper_function_is_guarded_by_its_used_macro() {
    let b = mixed_binding();
    let mut guard: Option<String> = None;
    let mut guarded = 0;
    for line in b.wrapper.lines() {
        if let Some(rest) = line.strip_prefix("#if defined(DGCPP_ALL) || defined(") {
            assert!(rest.ends_with("_used)"), "{line}");
            guard = Some(rest.trim_end_matches("_used)").to_string());
        } else if line == "#endif" {
            guard = None;
        } else if line.starts_with("extern \"C\"") {
            let defined = line
                .split('(')
                .next()
                .and_then(|head| head.split_whitespace().last())
                .unwrap_or("");
            let plumbing = defined.contains("_error") || defined.contains("_count");
            match (&guard, plumbing) {
                (Some(symbol), false) => {
                    assert!(line.contains(&format!(" {symbol}(")), "{line}\n{symbol}");
                    guarded += 1;
                }
                (None, true) => {}
                other => panic!("hàm không có macro bảo vệ: {line} ({other:?})"),
            }
        }
    }
    assert_eq!(guarded, 7, "{}", b.wrapper);
    assert_eq!(b.functions_at.len(), 7);
}

#[test]
fn dungeon_functions_that_call_c_are_unsafe_and_never_safe() {
    let b = mixed_binding();
    let dg = &b.binding.dg_src;
    assert!(!dg.contains("@safe"), "{dg}");
    let lines: Vec<&str> = dg.lines().collect();
    let mut bodies = 0;
    for (i, line) in lines.iter().enumerate() {
        if !line.starts_with("fn ") || lines[i - 1].starts_with("@extern(") {
            continue;
        }
        let body: Vec<&str> = lines[i + 1..]
            .iter()
            .take_while(|l| l.is_empty() || l.starts_with(' '))
            .copied()
            .collect();
        assert!(
            body.iter().any(|l| l.trim() == "unsafe:"),
            "hàm gọi C không có `unsafe`: {line}"
        );
        bodies += 1;
    }
    assert_eq!(bodies, 7, "{dg}");
}

#[test]
fn skipped_declarations_are_not_bound_in_wrapper() {
    let b = bind(vec![function("operator+", "int", &[("a", "int")])]);
    assert!(
        b.wrapper.lines().all(|l| !l.contains("operator")),
        "{}",
        b.wrapper
    );
    assert!(b.functions_at.is_empty());
}

#[test]
fn a_reference_to_a_unique_ptr_never_takes_the_object() {
    for t in [
        "const std::unique_ptr<Widget> &",
        "std::unique_ptr<Widget> &",
    ] {
        let b = bind(vec![widget(), function("peek", "int", &[("p", t)])]);
        assert!(skipped_named(&b, "peek").why.contains("unique_ptr"));
        assert!(!b.wrapper.contains("std::unique_ptr<::Widget>("), "{t}");
    }
}

#[test]
fn a_const_overload_has_its_own_name_and_is_called_on_a_const_object() {
    let cell = record(
        "class",
        "Cell",
        vec![
            access("public"),
            method("which", "int", &[], " const"),
            method("which", "int", &[], ""),
        ],
    );
    let b = bind(vec![cell]);
    let dg = &b.binding.dg_src;
    assert!(dg.contains("fn Cell_which(object"), "{dg}");
    assert!(dg.contains("fn Cell_which_const(object"), "{dg}");
    assert!(
        b.wrapper.contains("static_cast<const ::Cell&>("),
        "{}",
        b.wrapper
    );
}

#[test]
fn an_unnamed_member_record_is_left_alone() {
    let unnamed = json!({"kind": "CXXRecordDecl", "tagUsed": "union", "completeDefinition": true});
    let b = bind(vec![record("struct", "Holder", vec![unnamed])]);
    assert!(b.binding.dg_src.contains("struct Holder\n"));
}

#[test]
fn an_enum_without_a_type_gets_the_one_clang_picks_and_a_range_check() {
    let flags = json!({
        "kind": "EnumDecl",
        "name": "Flags",
        "inner": [
            {"kind": "EnumConstantDecl", "name": "Low", "inner": [{"kind": "ConstantExpr", "value": "2"}]},
            {"kind": "EnumConstantDecl", "name": "High", "inner": [{"kind": "ConstantExpr", "value": "2147483648"}]},
        ],
    });
    let b = bind(vec![flags, function("set", "void", &[("f", "Flags")])]);
    assert!(b.binding.dg_src.contains("const High: u32 = 2147483648"));
    assert!(
        b.wrapper
            .contains("dgcpp_enum<::Flags>(f, 0LL, 4294967295LL)"),
        "{}",
        b.wrapper
    );
}

#[test]
fn a_struct_clang_refuses_becomes_a_pointer_and_keeps_its_functions() {
    let point = with_data(
        record("struct", "Point", vec![field("x", "int")]),
        plain_data(),
    );
    let decls = vec![point, function("norm", "int", &[("p", "const Point &")])];
    let line = bind(decls.clone()).functions_at;
    assert!(line.values().any(|name| name == "::Point"));
    let rejected = HashMap::from([("::Point".to_string(), "layout".to_string())]);
    let b = bind_with(decls, &rejected);
    let dg = &b.binding.dg_src;
    assert!(dg.contains("fn norm(p: ptr[Point])"), "{dg}");
    assert!(!b.wrapper.contains("static_assert(sizeof(dgcpp_x"));
}

#[test]
fn names_never_clash_with_each_other_or_with_dungeon() {
    let space = |name: &str, inner: Vec<Value>| json!({"kind": "NamespaceDecl", "name": name, "inner": inner});
    let f = || function("f", "int", &[]);
    let b = bind(vec![
        space("c", vec![space("d", vec![f()])]),
        space("c_d", vec![f()]),
        record("struct", "Result", vec![]),
        function("panic", "int", &[]),
    ]);
    let dg = &b.binding.dg_src;
    for name in ["fn c_d_f(", "fn c_d_f_2(", "struct Result_\n", "fn panic_("] {
        assert_eq!(dg.matches(name).count(), 1, "{name}\n{dg}");
    }
}

#[test]
fn header_names_that_differ_only_in_punctuation_get_different_symbols() {
    let symbols = |header: &str| {
        let ast = json!({"kind": "TranslationUnitDecl", "inner": []}).to_string();
        let opts = CppOpts {
            header,
            c_long_bits: 32,
            ptr_bits: 64,
            rejected: &HashMap::new(),
        };
        generate(&ast, &opts).expect("generate").c_header
    };
    assert_ne!(symbols("a/b.hpp"), symbols("a_b.hpp"));
}

#[test]
fn prototypes_carry_no_cpp_parameter_names() {
    let b = bind(vec![function("f", "int", &[("restrict", "int")])]);
    assert!(!b.c_header.contains("restrict"), "{}", b.c_header);
}
