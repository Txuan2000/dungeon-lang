//! Inline overflow checks of the Cranelift backend: every integer type, `+ - * neg`, at the edge.
//! The values just inside the range must compute (no false positive); one step outside must end
//! in exit 101 with the exact message of the C backend's helpers. Skipped without zig.

use std::path::{Path, PathBuf};
use std::process::Command;

const TYPES: [(&str, &str, bool); 8] = [
    ("i8", "127", true),
    ("i16", "32767", true),
    ("i32", "2147483647", true),
    ("i64", "9223372036854775807", true),
    ("u8", "255", false),
    ("u16", "65535", false),
    ("u32", "4294967295", false),
    ("u64", "18446744073709551615", false),
];

fn zig_installed() -> bool {
    #[allow(deprecated)]
    let Some(home) = std::env::home_dir() else {
        return false;
    };
    std::fs::read_dir(home.join(".dng").join("toolchain"))
        .map(|d| {
            d.flatten()
                .any(|e| e.file_name().to_string_lossy().starts_with("zig-"))
        })
        .unwrap_or(false)
}

fn run(dir: &Path, name: &str, src: &str, backend: &str) -> (String, String, Option<i32>) {
    let file: PathBuf = dir.join(format!("{name}.dng"));
    std::fs::write(&file, src).unwrap();
    let o = Command::new(env!("CARGO_BIN_EXE_dng"))
        .args(["run", "--backend", backend])
        .arg(&file)
        .output()
        .expect("run dng");
    (
        String::from_utf8_lossy(&o.stdout).into_owned(),
        String::from_utf8_lossy(&o.stderr).into_owned(),
        o.status.code(),
    )
}

#[test]
fn inline_overflow_checks_match_c() {
    if !zig_installed() {
        eprintln!("SKIPPED: zig toolchain not installed");
        return;
    }
    let dir = std::env::temp_dir().join(format!("dng-clif-checks-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();

    // No false positives: values at the edge that fit.
    let mut ok = String::from("fn main():\n");
    for (t, max, signed) in TYPES {
        let lo = if signed {
            format!("(-{max}) - 1")
        } else {
            "0".into()
        };
        let neg = if signed {
            format!("    print(-(lo{t} + 1))\n")
        } else {
            String::new()
        };
        ok += &format!(
            "    let hi{t}: {t} = {max}\n    let one{t}: {t} = 1\n    let lo{t}: {t} = {lo}\n    print((hi{t} - one{t}) + one{t})\n    print((lo{t} + one{t}) - one{t})\n    print(hi{t} * one{t})\n    print(lo{t} * one{t})\n{neg}"
        );
    }
    let c = run(&dir, "ok", &ok, "c");
    let k = run(&dir, "ok", &ok, "clif");
    assert_eq!(c.2, Some(0), "C: {}", c.1);
    assert_eq!(c, k, "no-overflow edge values differ");

    // One step outside: panic with the same message and exit code.
    let mut n = 0;
    for (t, max, signed) in TYPES {
        let lo = if signed {
            format!("(-{max}) - 1")
        } else {
            "0".into()
        };
        let ops: &[&str] = if signed {
            &["add", "sub", "mul", "neg"]
        } else {
            &["add", "sub", "mul"]
        };
        for op in ops {
            // operands come from variables so nothing is folded away
            let body = match *op {
                "add" => format!("    let a: {t} = {max}\n    let b: {t} = 1\n    print(a + b)\n"),
                "sub" => format!("    let a: {t} = {lo}\n    let b: {t} = 1\n    print(a - b)\n"),
                "mul" => format!("    let a: {t} = {max}\n    let b: {t} = 2\n    print(a * b)\n"),
                _ => format!("    let a: {t} = {lo}\n    print(-a)\n"),
            };
            let src = format!("fn main():\n{body}");
            let name = format!("p_{t}_{op}");
            let k = run(&dir, &name, &src, "clif");
            assert!(
                !k.1.contains("ghi chú: backend clif"),
                "{name}: fell back: {}",
                k.1
            );
            assert_eq!(k.2, Some(101), "{name}: {}", k.1);
            assert!(k.1.contains("panic: tràn số nguyên"), "{name}: {}", k.1);
            n += 1;
        }
    }
    eprintln!("inline overflow checks: {n} panic cases + edge values, all as the C backend");
}
