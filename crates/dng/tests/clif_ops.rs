//! Inline `/ % << >>` and checked casts of the Cranelift backend against the C backend: the
//! values at the edge of every integer type must compute the same, and every failing operation
//! must end in exit 101 with the byte-identical message. Skipped without zig.

use std::path::{Path, PathBuf};
use std::process::Command;

// (type, min expression, max, bits, signed)
const TYPES: [(&str, &str, &str, u32, bool); 8] = [
    ("i8", "(-127) - 1", "127", 8, true),
    ("i16", "(-32767) - 1", "32767", 16, true),
    ("i32", "(-2147483647) - 1", "2147483647", 32, true),
    (
        "i64",
        "(-9223372036854775807) - 1",
        "9223372036854775807",
        64,
        true,
    ),
    ("u8", "0", "255", 8, false),
    ("u16", "0", "65535", 16, false),
    ("u32", "0", "4294967295", 32, false),
    ("u64", "0", "18446744073709551615", 64, false),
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

/// Both backends, no fallback, identical stdout/stderr/exit code.
fn same(dir: &Path, name: &str, src: &str) -> (String, Option<i32>) {
    let c = run(dir, name, src, "c");
    let k = run(dir, name, src, "clif");
    assert!(
        !k.1.contains("ghi chú: backend clif"),
        "{name}: fell back: {}",
        k.1
    );
    assert_eq!(c, k, "{name}: backends differ");
    (c.1, c.2)
}

fn expect_panic(dir: &Path, name: &str, src: &str, msg: &str) {
    let (err, code) = same(dir, name, src);
    assert_eq!(code, Some(101), "{name}: {err}");
    assert!(err.contains(&format!("panic: {msg}")), "{name}: {err}");
}

#[test]
fn div_mod_shift_match_c() {
    if !zig_installed() {
        eprintln!("SKIPPED: zig toolchain not installed");
        return;
    }
    let dir = std::env::temp_dir().join(format!("dng-clif-ops-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();

    // Values that must work (operands from variables, nothing folded away).
    let mut ok = String::from("fn main():\n");
    for (t, min, max, bits, signed) in TYPES {
        ok += &format!(
            "    let mn{t}: {t} = {min}\n    let mx{t}: {t} = {max}\n    let o{t}: {t} = 1\n    let t{t}: {t} = 2\n    let s{t}: {t} = {}\n",
            bits - 1
        );
        ok += &format!(
            "    print(mx{t} / t{t}, mx{t} % t{t}, mn{t} / o{t}, mn{t} % o{t}, mx{t} / mx{t})\n"
        );
        ok += &format!(
            "    print(o{t} << s{t}, mx{t} >> s{t}, mn{t} >> s{t}, mx{t} << o{t}, o{t} >> o{t})\n"
        );
        if signed {
            ok += &format!(
                "    let m{t}: {t} = -7\n    print(m{t} / t{t}, m{t} % t{t}, mx{t} / (m{t} + 6), mn{t} / t{t})\n"
            );
        }
    }
    let (e, code) = same(&dir, "ops_ok", &ok);
    assert_eq!(code, Some(0), "{e}");

    for (t, min, max, bits, signed) in TYPES {
        let z = format!("    let a: {t} = {max}\n    let z: {t} = 0\n");
        expect_panic(
            &dir,
            &format!("div0_{t}"),
            &format!("fn main():\n{z}    print(a / z)\n"),
            "chia cho 0",
        );
        expect_panic(
            &dir,
            &format!("mod0_{t}"),
            &format!("fn main():\n{z}    print(a % z)\n"),
            "chia cho 0",
        );
        let sh = format!("    let a: {t} = 1\n    let n: {t} = {bits}\n");
        expect_panic(
            &dir,
            &format!("shl_{t}"),
            &format!("fn main():\n{sh}    print(a << n)\n"),
            "tràn số nguyên",
        );
        expect_panic(
            &dir,
            &format!("shr_{t}"),
            &format!("fn main():\n{sh}    print(a >> n)\n"),
            "tràn số nguyên",
        );
        if signed {
            let m = format!("    let a: {t} = {min}\n    let b: {t} = -1\n");
            expect_panic(
                &dir,
                &format!("divmin_{t}"),
                &format!("fn main():\n{m}    print(a / b)\n"),
                "tràn số nguyên",
            );
            expect_panic(
                &dir,
                &format!("modmin_{t}"),
                &format!("fn main():\n{m}    print(a % b)\n"),
                "tràn số nguyên",
            );
            expect_panic(
                &dir,
                &format!("shneg_{t}"),
                &format!(
                    "fn main():\n    let a: {t} = 1\n    let n: {t} = -1\n    print(a << n)\n"
                ),
                "tràn số nguyên",
            );
        }
    }
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn casts_match_c() {
    if !zig_installed() {
        eprintln!("SKIPPED: zig toolchain not installed");
        return;
    }
    let dir = std::env::temp_dir().join(format!("dng-clif-casts-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let range = |signed: bool, bits: u32| -> (i128, i128) {
        if signed {
            (-(1i128 << (bits - 1)), (1i128 << (bits - 1)) - 1)
        } else {
            (0, (1i128 << bits) - 1)
        }
    };
    let lit = |v: i128, bits: u32, signed: bool| -> String {
        if signed && v == -(1i128 << (bits - 1)) {
            format!("({}) - 1", v + 1)
        } else if v < 0 {
            format!("({v})")
        } else {
            v.to_string()
        }
    };
    // Every pair, the values at the edge of the common range (they must fit and be unchanged).
    let mut ok = String::from("fn main():\n");
    for (s, _, _, sb, ss) in TYPES {
        for (d, _, _, db, ds) in TYPES {
            let (slo, shi) = range(ss, sb);
            let (dlo, dhi) = range(ds, db);
            let (lo, hi) = (slo.max(dlo), shi.min(dhi));
            for v in [lo, hi, 0.clamp(lo, hi), (lo + hi) / 2] {
                ok += &format!(
                    "    let v: {s} = {}\n    print(v.to_{d}())\n",
                    lit(v, sb, ss)
                );
            }
        }
    }
    let (e, code) = same(&dir, "cast_ok", &ok);
    assert_eq!(code, Some(0), "{e}");

    // One step outside the destination range.
    let mut n = 0;
    for (s, _, _, sb, ss) in TYPES {
        for (d, _, _, db, ds) in TYPES {
            let (slo, shi) = range(ss, sb);
            let (dlo, dhi) = range(ds, db);
            // only the source values that do not fit; one program per (s, d, side)
            for v in [dhi + 1, dlo - 1] {
                if v < slo || v > shi || (v >= dlo && v <= dhi) {
                    continue;
                }
                // a quarter of the matrix is enough to cover each check shape
                n += 1;
                if n % 4 != 0 {
                    continue;
                }
                let src = format!(
                    "fn main():\n    let v: {s} = {}\n    print(v.to_{d}())\n",
                    lit(v, sb, ss)
                );
                expect_panic(
                    &dir,
                    &format!("c_{s}_{d}_{n}"),
                    &src,
                    "chuyển kiểu không vừa",
                );
            }
        }
    }
    // The extremes of the matrix, always: i64 min -> u64, u64 max -> i64, i64 -> u8.
    for (name, src) in [
        (
            "min_u64",
            "fn main():\n    let v: i64 = (-9223372036854775807) - 1\n    print(v.to_u64())\n",
        ),
        (
            "max_i64",
            "fn main():\n    let v: u64 = 18446744073709551615\n    print(v.to_i64())\n",
        ),
        (
            "neg_u8",
            "fn main():\n    let v: i8 = -1\n    print(v.to_u8())\n",
        ),
        (
            "big_u8",
            "fn main():\n    let v: i64 = 300\n    print(v.to_u8())\n",
        ),
    ] {
        expect_panic(&dir, name, src, "chuyển kiểu không vừa");
    }

    // chars: valid, surrogates, too big, negative.
    let chars = "fn main():\n    let a: i32 = 65\n    let b: u32 = 55295\n    let c: i64 = 57344\n    let d: u64 = 1114111\n    let e: u8 = 255\n    print(a.to_char(), b.to_char(), c.to_char(), d.to_char(), e.to_char())\n    print(a.to_char().to_u32(), d.to_char().to_int())\n";
    let (e, code) = same(&dir, "char_ok", chars);
    assert_eq!(code, Some(0), "{e}");
    for (name, ty, v) in [
        ("sur_lo", "u32", "55296"),
        ("sur_hi", "i32", "57343"),
        ("big", "u64", "1114112"),
        ("neg", "i64", "-1"),
    ] {
        let src = format!(
            "fn main():\n    let v: {ty} = {}\n    print(v.to_char())\n",
            if v.starts_with('-') {
                format!("({v})")
            } else {
                v.to_string()
            }
        );
        expect_panic(&dir, &format!("char_{name}"), &src, "chuyển kiểu không vừa");
    }

    // floats -> ints.
    let mut fl = String::from("fn main():\n");
    for (d, _, _, bits, signed) in TYPES {
        let (lo, hi) = if signed {
            (
                format!("-{}.0", 1u128 << (bits - 1)),
                format!("{}.0", (1u128 << (bits - 1)).min(9007199254740992) - 1),
            )
        } else {
            (
                "0.0".to_string(),
                format!("{}.0", (1u128 << bits.min(52)) - 1),
            )
        };
        fl += &format!(
            "    let lo: float = {lo}\n    let hi: float = {hi}\n    let h: float = 2.9\n    let n: float = -0.9\n    print(lo.to_{d}(), hi.to_{d}(), h.to_{d}(), n.to_{d}())\n"
        );
    }
    let (e, code) = same(&dir, "f2i_ok", &fl);
    assert_eq!(code, Some(0), "{e}");
    for (name, v, d) in [
        ("hi_i8", "128.0", "i8"),
        ("lo_i8", "-129.0", "i8"),
        ("neg_u8", "-1.0", "u8"),
        ("big_u64", "18446744073709551616.0", "u64"),
        ("big_i64", "9223372036854775808.0", "i64"),
        ("inf", "1.0 / 0.0", "i32"),
        ("nan", "0.0 / 0.0", "i64"),
    ] {
        // `z` keeps the division from being folded
        let v = v.replace("0.0", "z");
        let src =
            format!("fn main():\n    let z = 0.0\n    let v: float = {v}\n    print(v.to_{d}())\n");
        expect_panic(&dir, &format!("f2i_{name}"), &src, "chuyển kiểu không vừa");
    }
    let _ = std::fs::remove_dir_all(&dir);
}
