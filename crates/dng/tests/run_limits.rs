//! End-to-end (needs zig, skipped otherwise): `ref struct` view fields, `split_half`, and the
//! out-of-range panic for a `u64` index above `i64::MAX`.
use std::path::{Path, PathBuf};
use std::process::Command;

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

fn run(name: &str, src: &str) -> (String, String, Option<i32>) {
    let dir: PathBuf = Path::new(env!("CARGO_TARGET_TMPDIR")).join(format!("lim_{name}"));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("main.dng"), src).unwrap();
    let o = Command::new(env!("CARGO_BIN_EXE_dng"))
        .current_dir(&dir)
        .args(["run", "main.dng"])
        .output()
        .unwrap();
    (
        String::from_utf8_lossy(&o.stdout).replace("\r\n", "\n"),
        String::from_utf8_lossy(&o.stderr).into_owned(),
        o.status.code(),
    )
}

#[test]
fn view_field_reads_through_the_borrow() {
    if !zig_installed() {
        return;
    }
    let (out, err, code) = run(
        "view",
        "fn first(xs: list[int]) -> ref int:\n    return xs[0]\n\nref struct View:\n    item: ref int\n    label: str\n\nfn show(v: View):\n    print(f\"{v.label}={v.item}\")\n\nfn main():\n    var xs = [7, 8]\n    let v = View(item=first(xs), label=\"a\")\n    show(v)\n    let w = v\n    print(w.item + 1)\n",
    );
    assert_eq!((out.as_str(), code), ("a=7\n8\n", Some(0)), "{err}");
}

#[test]
fn split_half_runs() {
    if !zig_installed() {
        return;
    }
    let (out, err, code) = run(
        "half",
        "fn main():\n    let (a, b) = [1, 2, 3, 4, 5].split_half()\n    print(a)\n    print(b)\n    let e: list[int] = []\n    let (c, d) = e.split_half()\n    print(c.len() + d.len())\n",
    );
    assert_eq!(
        (out.as_str(), code),
        ("[1, 2]\n[3, 4, 5]\n0\n", Some(0)),
        "{err}"
    );
}

#[test]
fn huge_u64_index_panics_as_out_of_range() {
    if !zig_installed() {
        return;
    }
    let (_, err, code) = run(
        "big",
        "fn main():\n    let xs = [1, 2, 3]\n    let k: u64 = 18446744073709551615\n    print(xs[k])\n",
    );
    assert_eq!(code, Some(101));
    assert!(
        err.contains("chỉ số ngoài phạm vi: 18446744073709551615 (độ dài 3)"),
        "{err}"
    );
}
