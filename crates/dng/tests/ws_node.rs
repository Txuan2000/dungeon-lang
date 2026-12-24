use std::io::{BufRead, BufReader};
use std::path::Path;
use std::process::{Command, Stdio};

const SERVER: &str = r#"
import std.http
import std.io
import std.ws

async fn talk(s: ws.Socket):
    while true:
        match await s.recv():
            None => return
            Some(m) =>
                match m:
                    ws.Message.Text(t) =>
                        if t == "đóng":
                            s.close(3001, "tạm biệt")
                        else:
                            let sent = s.send(m)
                    ws.Message.Binary(_) =>
                        let sent = s.send(m)

async fn main():
    var app = http.app()
    app.ws("/", ws.options(), fn(s, r): talk(s))
    match http.bind("127.0.0.1:0", http.options()):
        Err(e) => print(e.text())
        Ok(server) =>
            print(server.local_addr())
            io.flush()
            print((await server.run(app)).text())
"#;

const CLIENT: &str = r#"
const addr = process.argv[2];
const open = (opt) => new Promise((ok) => {
  const s = new WebSocket(`ws://${addr}/`, opt);
  s.binaryType = 'arraybuffer';
  s.onopen = () => ok(s);
  s.onerror = () => ok(null);
});
const next = (s) => new Promise((ok) => {
  s.onmessage = (e) => ok(e.data);
  s.onclose = (e) => ok(`close ${e.code} ${e.reason} ${e.wasClean}`);
});
const s = await open();
for (const n of [0, 125, 126, 65535, 65536, 1048576]) {
  const text = 'ă'.repeat(n / 2);
  s.send(text);
  if ((await next(s)) !== text) throw new Error(`text ${n}`);
  const bytes = new Uint8Array(n).map((_, i) => i * 7);
  s.send(bytes);
  if (Buffer.compare(Buffer.from(await next(s)), Buffer.from(bytes)) !== 0) throw new Error(`bytes ${n}`);
}
s.send('đóng');
console.log(await next(s));
const big = await open();
big.send(new Uint8Array(1048577));
console.log(await next(big));
const bye = await open();
const closed = next(bye);
bye.close(4000, 'xong');
console.log(await closed);
console.log(await open({ headers: { origin: 'http://xau.vn' } }));
"#;

#[test]
fn node_websocket_client_agrees_with_the_server() {
    let has_client = Command::new("node")
        .args([
            "-e",
            "process.exit(typeof WebSocket === 'function' ? 0 : 1)",
        ])
        .status()
        .is_ok_and(|s| s.success());
    if !has_client {
        eprintln!("SKIPPED: node with a WebSocket client not found");
        return;
    }
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join("ws_node");
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("srv.dng"), SERVER).unwrap();
    std::fs::write(dir.join("client.mjs"), CLIENT).unwrap();
    let exe = dir.join(format!("srv{}", std::env::consts::EXE_SUFFIX));
    let built = Command::new(env!("CARGO_BIN_EXE_dng"))
        .current_dir(&dir)
        .args(["build", "srv.dng", "-o"])
        .arg(&exe)
        .output()
        .unwrap();
    assert!(
        built.status.success(),
        "{}",
        String::from_utf8_lossy(&built.stderr)
    );
    let mut server = Command::new(&exe).stdout(Stdio::piped()).spawn().unwrap();
    let mut addr = String::new();
    BufReader::new(server.stdout.take().unwrap())
        .read_line(&mut addr)
        .unwrap();
    let got = Command::new("node")
        .arg(dir.join("client.mjs"))
        .arg(addr.trim())
        .output();
    server.kill().unwrap();
    server.wait().unwrap();
    let got = got.unwrap();
    assert_eq!(
        String::from_utf8_lossy(&got.stdout).replace("\r\n", "\n"),
        "close 3001 tạm biệt true\nclose 1009  true\nclose 4000  true\nnull\n",
        "{}",
        String::from_utf8_lossy(&got.stderr)
    );
}
