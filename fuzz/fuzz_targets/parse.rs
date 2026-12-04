#![no_main]

use dng_ast::SourceMap;
use libfuzzer_sys::fuzz_target;

fuzz_target!(|data: &[u8]| {
    let src = String::from_utf8_lossy(data);
    let mut next_id = 0;
    if let Err(diags) = dng_parse::parse_file(0, &src, &mut next_id) {
        let mut sources = SourceMap::default();
        sources.add("<fuzz>", src.as_ref());
        for diag in diags {
            let _ = diag.render(&sources);
        }
    }
});
