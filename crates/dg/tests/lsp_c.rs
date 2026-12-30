//! `dg lsp` over stdio with `import c`: no error diagnostics, hover on a C function and on a
//! local. Skipped when the zig toolchain is not installed (the LSP never downloads it).

use serde_json::{json, Value};
use std::io::{BufRead, BufReader, Write};
use std::process::{Command, Stdio};

fn zig_installed() -> bool {
    #[allow(deprecated)]
    let Some(home) = std::env::home_dir() else {
        return false;
    };
    std::fs::read_dir(home.join(".dg").join("toolchain"))
        .map(|d| {
            d.flatten()
                .any(|e| e.file_name().to_string_lossy().starts_with("zig-"))
        })
        .unwrap_or(false)
}

fn send(w: &mut impl Write, v: Value) {
    let s = v.to_string();
    write!(w, "Content-Length: {}\r\n\r\n{s}", s.len()).unwrap();
    w.flush().unwrap();
}

fn read(r: &mut impl BufRead) -> Value {
    let mut len = 0;
    loop {
        let mut line = String::new();
        assert!(r.read_line(&mut line).unwrap() > 0, "server closed");
        match line.trim().strip_prefix("Content-Length: ") {
            Some(n) => len = n.parse().unwrap(),
            None if line.trim().is_empty() => break,
            None => {}
        }
    }
    let mut buf = vec![0; len];
    r.read_exact(&mut buf).unwrap();
    serde_json::from_slice(&buf).unwrap()
}

#[test]
fn import_c_diagnostics_and_hover() {
    if !zig_installed() {
        eprintln!("SKIPPED: zig toolchain not installed");
        return;
    }
    let dir = std::env::temp_dir().join(format!("dg_lsp_c_{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let file = dir.join("a.dg");
    let src = "import c \"stdlib.h\"\n\n@safe\nfn absolute(value: int) -> int:\n    unsafe:\n        let c_value = value.to_i32()\n        let result = abs(c_value)\n        return result.to_int()\n\nfn main():\n    print(absolute(-17))\n";
    std::fs::write(&file, src).unwrap();
    let uri = format!("file:///{}", file.to_string_lossy().replace('\\', "/"));

    let mut child = Command::new(env!("CARGO_BIN_EXE_dg"))
        .arg("lsp")
        .current_dir(&dir)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .expect("spawn dg lsp");
    let mut tx = child.stdin.take().unwrap();
    let mut rx = BufReader::new(child.stdout.take().unwrap());

    send(
        &mut tx,
        json!({"jsonrpc":"2.0","id":1,"method":"initialize","params":{"capabilities":{}}}),
    );
    assert_eq!(read(&mut rx)["id"], 1);
    send(
        &mut tx,
        json!({"jsonrpc":"2.0","method":"initialized","params":{}}),
    );
    send(
        &mut tx,
        json!({"jsonrpc":"2.0","method":"textDocument/didOpen","params":{"textDocument":{"uri":uri,"languageId":"dg","version":1,"text":src}}}),
    );
    let diags = loop {
        let m = read(&mut rx);
        if m["method"] == "textDocument/publishDiagnostics" {
            break m["params"]["diagnostics"].clone();
        }
    };
    let errors: Vec<&Value> = diags
        .as_array()
        .unwrap()
        .iter()
        .filter(|d| d["severity"] == 1)
        .collect();
    assert!(errors.is_empty(), "error diagnostics: {errors:?}");

    let precise = src.replace("abs(c_value)", "strtold(c_value)");
    send(
        &mut tx,
        json!({"jsonrpc":"2.0","method":"textDocument/didOpen","params":{"textDocument":{"uri":uri.replace("a.dg", "b.dg"),"languageId":"dg","version":1,"text":precise}}}),
    );
    let reported = loop {
        let m = read(&mut rx);
        if m["method"] == "textDocument/publishDiagnostics"
            && m["params"]["uri"].as_str().unwrap().ends_with("b.dg")
        {
            break m["params"]["diagnostics"].to_string();
        }
    };
    assert!(
        reported.contains("`strtold` của header C") && reported.contains("`long double`"),
        "{reported}"
    );

    let mut hover = |id: u32, line: u32, ch: u32| {
        send(
            &mut tx,
            json!({"jsonrpc":"2.0","id":id,"method":"textDocument/hover","params":{"textDocument":{"uri":uri},"position":{"line":line,"character":ch}}}),
        );
        loop {
            let m = read(&mut rx);
            if m["id"] == id {
                break m["result"]["contents"]["value"]
                    .as_str()
                    .unwrap_or("")
                    .to_string();
            }
        }
    };
    let abs = hover(2, 6, 22);
    assert!(abs.contains("abs"), "hover on abs: {abs:?}");
    let local = hover(3, 5, 13);
    assert!(
        local.contains("c_value") && local.contains("i32"),
        "hover on local: {local:?}"
    );

    send(&mut tx, json!({"jsonrpc":"2.0","id":9,"method":"shutdown"}));
    read(&mut rx);
    send(&mut tx, json!({"jsonrpc":"2.0","method":"exit"}));
    assert!(child.wait().unwrap().success());
    let _ = std::fs::remove_dir_all(&dir);
}
