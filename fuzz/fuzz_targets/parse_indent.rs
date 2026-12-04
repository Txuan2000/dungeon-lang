#![no_main]

use dng_ast::SourceMap;
use libfuzzer_sys::fuzz_target;

const TOKENS: &[&str] = &[
    "    ", "\n", ":", "fn f():", "if x:", "match x:", "A => 1", "(", ")", "[", "]",
    "fn(s):", "\"", "f\"{", "}", "#c", "\t", "\r\n", "x", "1", "=>", "elif y:", "else:",
];

fuzz_target!(|data: &[u8]| {
    let mut src = String::new();
    for byte in data {
        src.push_str(TOKENS[*byte as usize % TOKENS.len()]);
    }

    let mut next_id = 0;
    if let Err(diags) = dng_parse::parse_file(0, &src, &mut next_id) {
        let mut sources = SourceMap::default();
        sources.add("<fuzz-indent>", &src);
        for diag in diags {
            let _ = diag.render(&sources);
        }
    }
});
