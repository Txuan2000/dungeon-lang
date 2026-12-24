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
    "    ", "\n", ":", "fn f():", "if x:", "match x:", "A => 1", "(", ")", "[", "]", "fn(s):",
    "\"", "f\"{", "}", "#c", "\t", "\r\n", "x", "1", "=>", "elif y:", "else:", "  ", "\\", "'",
    "\"\"\"", "r\"", "0x", "1e", "..", "->", "@",
];

fn corpus() -> Vec<Vec<u8>> {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let mut files: Vec<PathBuf> = Vec::new();
    for dir in ["fuzz/corpus/parse", "tests/run"] {
        if let Ok(rd) = std::fs::read_dir(root.join(dir)) {
            files.extend(
                rd.flatten()
                    .map(|e| e.path())
                    .filter(|p| p.is_file() && p.extension().is_none_or(|e| e != "out")),
            );
        }
    }
    files.sort();
    let v: Vec<Vec<u8>> = files
        .iter()
        .filter_map(|p| std::fs::read(p).ok())
        .filter(|b| b.len() < 20_000)
        .collect();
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
                let at = rng.below(n);
                let ls = b[..at]
                    .iter()
                    .rposition(|&c| c == b'\n')
                    .map_or(0, |p| p + 1);
                if rng.below(2) == 0 {
                    b.splice(ls..ls, std::iter::repeat_n(b' ', 1 + rng.below(6)));
                } else {
                    let k = b[ls..]
                        .iter()
                        .take(1 + rng.below(6))
                        .take_while(|&&c| c == b' ')
                        .count();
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
    (0..rng.below(80))
        .flat_map(|_| TOKENS[rng.below(TOKENS.len())].bytes())
        .collect()
}
fn check(input: &[u8]) -> Option<String> {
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
            Err(e) if e.contains("lỗi của formatter") => Some(e),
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
    let iters: u64 = std::env::var("DNG_FUZZ_ITERS")
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(3000);
    let seed0: u64 = std::env::var("DNG_FUZZ_SEED")
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(1);
    let corpus = corpus();
    let h = std::thread::Builder::new()
        .stack_size(256 << 20)
        .spawn(move || {
            std::panic::set_hook(Box::new(|_| {}));
            for seed in seed0..seed0 + iters {
                let mut rng = Rng(seed);
                let input = if rng.below(8) == 0 {
                    token_soup(&mut rng)
                } else {
                    mutate(&mut rng, &corpus)
                };
                if let Some(why) = check(&input) {
                    let _ = std::panic::take_hook();
                    let _ = std::fs::write(
                        std::env::temp_dir().join(format!("dng-fuzz-{seed}.dng")),
                        &input,
                    );
                    return Err(format!(
                        "seed {seed}: {why}; input saved to temp dir dng-fuzz-{seed}.dng"
                    ));
                }
            }
            Ok(())
        })
        .unwrap();
    let r = h.join().unwrap();
    if let Err(e) = r {
        panic!("{e}");
    }
}

#[test]
fn regression_carriage_return_ends_the_indentation() {
    let src = "fn main():\n    let a = 1\n    \r   print(a)\n";
    assert_eq!(
        dng_fmt::format(src).unwrap(),
        "fn main():\n    let a = 1\n    print(a)\n"
    );
}

#[test]
fn regression_dedent_between_levels_in_lambda_body_is_an_error() {
    let src = "fn main():\n    let t = f(fn(s):\n        let a = 1\n  let b = 2\n        return a\n    )\n";
    assert!(dng_fmt::format(src).is_err());
}

#[test]
fn regression_bom_after_a_blank_line_is_an_error() {
    assert!(dng_fmt::format("   \n\u{feff}# a\n").is_err());
}

#[test]
fn regression_number_dot_number_is_not_joined_into_a_float() {
    let a = dng_fmt::format("fn main():\n    let t = [4, 5.  6]\n    let u = t1.0\n").unwrap();
    assert!(a.contains("[4, 5. 6]") && a.contains("t1.0"), "{a}");
    assert_eq!(dng_fmt::format(&a).unwrap(), a);
}

#[test]
fn regression_continuation_after_a_lambda_body_stays_outside_the_body() {
    for tail in ["+ b.join()", ", 1"] {
        let src = format!("fn main():\n    let r = f(fn(s):\n        g(s)\n    {tail}\n    )\n");
        assert_eq!(dng_fmt::format(&src).unwrap(), src);
    }
}

#[test]
fn regression_unindented_lambda_body_is_not_pulled_into_a_block() {
    let body_outside = "fn main():\n    f(fn(s):\n   let h = g(1)\n    )\n";
    assert!(dng_fmt::format(body_outside).is_err());
}
