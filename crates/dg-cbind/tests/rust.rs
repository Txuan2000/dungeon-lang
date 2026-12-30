use dg_cbind::rust::{generate, RustBinding, RustOpts};
use std::collections::{BTreeSet, HashMap};

fn described(format: u64, items: &str) -> String {
    format!(
        r#"{{"root":0,"format_version":{format},"paths":{{}},"index":{{
"0":{{"id":0,"crate_id":0,"name":"tiny","visibility":"public","inner":{{"module":{{"items":[1,2]}}}}}}{items}}}}}"#
    )
}

fn function(id: u32, name: &str, header: &str) -> String {
    format!(
        r#","{id}":{{"id":{id},"crate_id":0,"name":"{name}","visibility":"public","inner":{{"function":{{
"sig":{{"inputs":[["a",{{"primitive":"i32"}}]],"output":{{"primitive":"i32"}}}},
"generics":{{"params":[],"where_predicates":[]}},"header":{header}}}}}}}"#
    )
}

fn tiny(rejected: &[(&str, &str)]) -> RustBinding {
    let plain = r#"{"is_async":false,"is_unsafe":false}"#;
    let raw = r#"{"is_async":false,"is_unsafe":true}"#;
    let items = function(1, "twice", plain) + &function(2, "raw", raw);
    let rejected: HashMap<String, String> = rejected
        .iter()
        .map(|(n, w)| (n.to_string(), w.to_string()))
        .collect();
    let opts = RustOpts {
        rejected: &rejected,
    };
    generate(&described(57, &items), &opts).unwrap()
}

#[test]
fn a_safe_function_is_wrapped_and_an_unsafe_one_is_explained() {
    let made = tiny(&[]);
    assert!(made
        .binding
        .dg_src
        .contains("@safe\nfn twice(a: i32) -> i32:"));
    assert!(made.bridge.contains("::tiny::twice(p0)"));
    assert!(!made.bridge.contains("::tiny::raw"));
    let skipped = &made.binding.skipped;
    assert_eq!(skipped.len(), 1);
    assert!(skipped[0].name == "raw" && skipped[0].why.contains("unsafe"));
}

#[test]
fn the_compiler_has_the_last_word() {
    let made = tiny(&[("twice", "mismatched types")]);
    assert!(!made.bridge.contains("::tiny::twice"));
    let why = made.binding.skipped.iter().find(|s| s.name == "twice");
    assert!(why.unwrap().why.contains("mismatched types"));
}

#[test]
fn every_function_is_found_from_its_line_and_kept_only_when_called() {
    let made = tiny(&[]);
    let (line, name) = &made.functions_at[0];
    let text = made.bridge.lines().nth(line - 1).unwrap();
    assert!(name == "twice" && text.contains("::tiny::twice"));
    let symbol = "dgrs_tiny_0";
    assert!(text.contains(symbol));
    assert_eq!(made.only(&BTreeSet::from([symbol])), made.bridge);
    assert!(!made.only(&BTreeSet::new()).contains("extern"));
}

#[test]
fn a_description_of_another_shape_is_refused() {
    let none = HashMap::new();
    let refused = |json: &str| {
        let opts = RustOpts { rejected: &none };
        generate(json, &opts).err().unwrap()
    };
    assert!(refused(&described(20, "")).contains("rustup update"));
    assert!(refused(&described(999, "")).contains("mới hơn bản `dg` đã thử"));
    assert!(refused("{\"format_version\":57}").contains("thiếu"));
    assert!(refused("<html>").contains("rustdoc"));
}
