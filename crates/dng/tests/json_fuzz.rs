//! R-11: `std.json` is written in Dungeon, so it is fuzzed through a compiled program: a fixed-seed mutation of
//! valid and invalid documents is fed through stdin, one per line. The program must survive every line (no
//! crash, no panic, no stack overflow) and `to_str` of a parsed value must re-parse to the same text.
//! Needs zig (skipped otherwise).
use std::io::Write;
use std::process::{Command, Stdio};

const PROG: &str = "import std.io
import std.json

fn main():
    var n = 0
    var bad = 0
    var ok = 0
    while true:
        match io.read_line():
            Some(line) =>
                n = n + 1
                match json.parse(line):
                    Ok(v) =>
                        ok = ok + 1
                        let s = json.to_str(v)
                        match json.parse(s):
                            Ok(w) =>
                                if json.to_str(w) != s:
                                    bad = bad + 1
                                    print(\"unstable: \" + s)
                            Err(e) =>
                                bad = bad + 1
                                print(\"reparse failed: \" + s)
                    Err(e) => print(json.describe(e).len() > 0)
            None => break
    print(f\"done {n} {ok} {bad}\")
";

const SEEDS: &[&str] = &[
    r#"{"a":[1,2.5e3,-0.0,true,false,null],"b":{"c":"dé\n😀"},"a":"dup"}"#,
    r#"[[[[{"k":[]}]]],"x",1E+2,{}]"#,
    r#""\ud800 lone surrogate \u12""#,
    r#"{"n":123456789012345678901234567890,"m":1e999,"z":-1e-999}"#,
    "  \t [ 1 , 2 ] ",
    r#"{"é":"ü","日本":["語"]}"#,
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

#[test]
fn json_parse_survives_mutated_input() {
    if !zig_installed() {
        eprintln!("SKIPPED: zig is not installed");
        return;
    }
    let dir = std::path::Path::new(env!("CARGO_TARGET_TMPDIR")).join("json_fuzz");
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("f.dng"), PROG).unwrap();
    let exe = dir.join(format!("f{}", std::env::consts::EXE_SUFFIX));
    let o = Command::new(env!("CARGO_BIN_EXE_dng"))
        .current_dir(&dir)
        .args(["build", "f.dng", "-o"])
        .arg(&exe)
        .output()
        .unwrap();
    assert!(o.status.success(), "{}", String::from_utf8_lossy(&o.stderr));

    let mut seed = 0x2545_F491_4F6C_DD1Du64;
    let mut next = move || {
        seed ^= seed << 13;
        seed ^= seed >> 7;
        seed ^= seed << 17;
        seed
    };
    const JUNK: &[char] = &[
        '{', '}', '[', ']', '"', '\\', ',', ':', '-', '.', 'e', 'u', '0', '9', ' ', 'é', '😀', 't',
        'n',
    ];
    let mut input = String::new();
    let mut lines = 0;
    for s in SEEDS {
        input.push_str(s);
        input.push('\n');
        lines += 1;
    }
    for _ in 0..6000 {
        let mut c: Vec<char> = SEEDS[(next() % SEEDS.len() as u64) as usize]
            .chars()
            .collect();
        for _ in 0..1 + next() % 4 {
            let i = (next() % c.len().max(1) as u64) as usize;
            let j = JUNK[(next() % JUNK.len() as u64) as usize];
            match next() % 3 {
                0 if i < c.len() => c[i] = j,
                1 if i < c.len() => {
                    c.remove(i);
                }
                _ => c.insert(i.min(c.len()), j),
            }
        }
        input.extend(c);
        input.push('\n');
        lines += 1;
    }
    // nesting far deeper than any sane document must be an error, not a stack overflow
    input.push_str(&"[".repeat(200_000));
    input.push('\n');
    input.push_str(&format!("{}{}\n", "[".repeat(100_000), "]".repeat(100_000)));
    lines += 2;

    let mut child = Command::new(&exe)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let mut stdin = child.stdin.take().unwrap();
    let writer = std::thread::spawn(move || {
        let _ = stdin.write_all(input.as_bytes());
    });
    let o = child.wait_with_output().unwrap();
    writer.join().unwrap();
    let out = String::from_utf8_lossy(&o.stdout).replace("\r\n", "\n");
    assert!(
        o.status.success(),
        "{:?}\n{}{}",
        o.status,
        out.lines().last().unwrap_or(""),
        String::from_utf8_lossy(&o.stderr)
    );
    let last = out.lines().last().unwrap_or("");
    let f: Vec<&str> = last.split(' ').collect();
    assert_eq!(f[0], "done", "{last}");
    assert_eq!(f[1], lines.to_string(), "every line was read; {last}");
    assert_eq!(
        f[3],
        "0",
        "unstable round trips:\n{}",
        out.lines()
            .filter(|l| l.contains("unstable") || l.contains("reparse"))
            .take(5)
            .collect::<Vec<_>>()
            .join("\n")
    );
}
