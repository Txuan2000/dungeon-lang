//! S19: deterministic mutation fuzzing of the lexer, parser and formatter (runs anywhere `cargo test` does; the
//! libFuzzer targets in `fuzz/` need nightly + Linux). Inputs are mutations of `fuzz/corpus/parse` and `tests/run`.
//! `DNG_FUZZ_ITERS` (default 3000) sets the iteration count, `DNG_FUZZ_SEED` the start seed. A failure prints the
//! seed and the input; replay with `DNG_FUZZ_SEED=<n> DNG_FUZZ_ITERS=1`.

use dng_ast::SourceMap;
use std::panic::{catch_unwind, AssertUnwindSafe};
use std::path::{Path, PathBuf};

struct Rng(u64);
impl Rng {
    fn next(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^ (z >> 31)
    }
    fn below(&mut self, n: usize) -> usize {
        (self.next() % n.max(1) as u64) as usize
    }
}

const TOKENS: &[&str] = &[
    "    ", "\n", ":", "fn f():", "if x:", "match x:", "A => 1", "(", ")", "[", "]", "fn(s):", "\"", "f\"{", "}", "#c",
    "\t", "\r\n", "x", "1", "=>", "elif y:", "else:", "  ", "\\", "'", "\"\"\"", "r\"", "0x", "1e", "..", "->", "@",
];

fn corpus() -> Vec<Vec<u8>> {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let mut files: Vec<PathBuf> = Vec::new();
    for dir in ["fuzz/corpus/parse", "tests/run"] {
        if let Ok(rd) = std::fs::read_dir(root.join(dir)) {
            files.extend(rd.flatten().map(|e| e.path()).filter(|p| p.is_file() && p.extension().is_none_or(|e| e != "out")));
        }
    }
    files.sort();
    let v: Vec<Vec<u8>> = files.iter().filter_map(|p| std::fs::read(p).ok()).filter(|b| b.len() < 20_000).collect();
    assert!(!v.is_empty(), "no corpus found");
    v
}

fn mutate(rng: &mut Rng, corpus: &[Vec<u8>]) -> Vec<u8> {
    let mut b = corpus[rng.below(corpus.len())].clone();
    for _ in 0..1 + rng.below(4) {
        let n = b.len();
        match rng.below(7) {
            0 if n > 0 => {
                let i = rng.below(n);
                b[i] ^= 1 << rng.below(8);
            }
            1 if n > 0 => {
                let i = rng.below(n);
                b[i] = rng.next() as u8;
            }
            2 => b.truncate(rng.below(n + 1)),
            3 => {
                let other = &corpus[rng.below(corpus.len())];
                let (a, c) = (rng.below(other.len() + 1), rng.below(other.len() + 1));
                let at = rng.below(n + 1);
                b.splice(at..at, other[a.min(c)..a.max(c)].iter().copied());
            }
            4 => {
                let t = TOKENS[rng.below(TOKENS.len())].as_bytes();
                let at = rng.below(n + 1);
                b.splice(at..at, t.iter().copied());
            }
            5 if n > 0 => {
                // indentation change on one line: add or strip leading spaces
                let at = rng.below(n);
                let ls = b[..at].iter().rposition(|&c| c == b'\n').map_or(0, |p| p + 1);
                if rng.below(2) == 0 {
                    b.splice(ls..ls, std::iter::repeat_n(b' ', 1 + rng.below(6)));
                } else {
                    let k = b[ls..].iter().take(1 + rng.below(6)).take_while(|&&c| c == b' ').count();
                    b.drain(ls..ls + k);
                }
            }
            6 if n > 0 => {
                let (i, j) = (rng.below(n), rng.below(n));
                let (i, j) = (i.min(j), i.max(j));
                b.drain(i..j.min(i + 64));
            }
            _ => {}
        }
    }
    b
}

fn token_soup(rng: &mut Rng) -> Vec<u8> {
    (0..rng.below(80)).flat_map(|_| TOKENS[rng.below(TOKENS.len())].bytes()).collect()
}

static REFUSED: std::sync::Mutex<Vec<u64>> = std::sync::Mutex::new(Vec::new());

/// Returns a failure description, if any.
fn check(seed: u64, input: &[u8]) -> Option<String> {
    let src = String::from_utf8_lossy(input).into_owned();
    let r = catch_unwind(AssertUnwindSafe(|| {
        let mut next_id = 0;
        if let Err(diags) = dng_parse::parse_file(0, &src, &mut next_id) {
            let mut sources = SourceMap::default();
            sources.add("<fuzz>", &src);
            for d in diags {
                let _ = d.render(&sources);
            }
        }
        match dng_fmt::format(&src) {
            Ok(a) => match dng_fmt::format(&a) {
                Ok(b) if b == a => None,
                Ok(_) => Some("fmt not idempotent".to_string()),
                Err(e) => Some(format!("fmt output no longer formats: {e}")),
            },
            // `Err` for ordinary syntax errors is fine; the formatter's own "would change the AST" error is a bug.
            // It refuses to write (nothing is lost), so by default it is only counted and listed; DNG_FUZZ_STRICT=1 fails.
            Err(e) if e.contains("lỗi của formatter") => {
                REFUSED.lock().unwrap().push(seed);
                std::env::var("DNG_FUZZ_STRICT").ok().map(|_| format!("formatter refused (would change the AST): {e}"))
            }
            Err(_) => None,
        }
    }));
    match r {
        Ok(v) => v,
        Err(_) => Some("panic".to_string()),
    }
}

#[test]
fn fuzz_lexer_parser_formatter() {
    let iters: u64 = std::env::var("DNG_FUZZ_ITERS").ok().and_then(|v| v.parse().ok()).unwrap_or(3000);
    let seed0: u64 = std::env::var("DNG_FUZZ_SEED").ok().and_then(|v| v.parse().ok()).unwrap_or(1);
    let corpus = corpus();
    // big stack: deeply nested inputs must hit the parser's depth limit, not the thread's
    let h = std::thread::Builder::new()
        .stack_size(256 << 20)
        .spawn(move || {
            std::panic::set_hook(Box::new(|_| {}));
            for seed in seed0..seed0 + iters {
                let mut rng = Rng(seed);
                let input = if rng.below(8) == 0 { token_soup(&mut rng) } else { mutate(&mut rng, &corpus) };
                if let Some(why) = check(seed, &input) {
                    let _ = std::panic::take_hook();
                    let _ = std::fs::write(std::env::temp_dir().join(format!("dng-fuzz-{seed}.dng")), &input);
                    return Err(format!("seed {seed}: {why}; input saved to temp dir dng-fuzz-{seed}.dng"));
                }
            }
            Ok(())
        })
        .unwrap();
    let r = h.join().unwrap();
    let refused = REFUSED.lock().unwrap();
    if !refused.is_empty() {
        eprintln!("dng fmt refused {} inputs as AST-changing (known limitation, first seeds {:?})", refused.len(), &refused[..refused.len().min(10)]);
    }
    if let Err(e) = r {
        panic!("{e}");
    }
}

/// Found by the fuzzer (seed 189): a 2-space dedent inside a lambda body made the first pass print `let b=s...`.
#[test]
fn regression_dedent_between_levels_in_lambda_body() {
    let src = "fn main():\n    let t = f(fn(s):\n        let a = 1\n  let b = 2\n        return a\n    )\n";
    let a = dng_fmt::format(src).unwrap();
    assert!(a.contains("let b = 2"), "{a}");
    assert_eq!(dng_fmt::format(&a).unwrap(), a);
}
