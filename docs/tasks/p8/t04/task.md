title: std.net TCP read_bytes/write_bytes (C runtime)
allowed:
  crates/dng-front/std/net.dng
  crates/dng-cgen/runtime/dng_rt.h
context:
  crates/dng-front/std/net.dng @ @extern("dng_net_read") + 5
  crates/dng-front/std/net.dng @ async fn read_fd + 28
  crates/dng-front/std/net.dng @ impl Stream: + 14
  crates/dng-cgen/runtime/dng_rt.h @ static int64_t dng_net_read(int64_t fd, int64_t max, dng_str* o, + 2
  crates/dng-cgen/runtime/dng_rt.h @ static int64_t dng_net_read(int64_t fd, int64_t max, dng_str* out, + 35
  crates/dng-cgen/runtime/dng_rt.h @ static void dng_random_fill + 7
checks:
  build
  run_all a56_net
---
`Stream.read`/`write` use `str` and turn invalid UTF-8 into U+FFFD; binary protocols need raw bytes. Add
`Stream.read_bytes` / `Stream.write_bytes` (native backends; the JS part is task t05, so the new test is not run by
the checks here: the reviewer runs it natively).

C (dng_rt.h):
- Right after the real `dng_net_write` (the long one after `dng_net_read(int64_t fd, int64_t max, dng_str* out, ...`):
  - `static int64_t dng_net_read_bytes(int64_t fd, int64_t max, void* out, dng_str* msg)`: like `dng_net_read` but
    WITHOUT `MSG_PEEK` and WITHOUT the UTF-8 trimming: clamp max to 1..65536, one `recv` into a local buffer; error ->
    `dng_net_again(e) ? 10 : dng_net_fail(e, msg)`; success -> copy the n bytes into the empty list like
    `dng_random_fill` (n == 0 leaves it empty = end of stream), return 0.
  - `static int64_t dng_net_write_bytes(int64_t fd, void* data, int64_t off, int64_t* n, dng_str* msg)`: exactly
    `dng_net_write`, but the bytes are the list's `data + off` and the length its `len - off` (list layout
    `struct { uint8_t* data; int64_t len, cap; }`).
- Right after the one-line wasm32 stub of `dng_net_write` (the line after the stub `dng_net_read(... dng_str* o, ...)`),
  add one-line stubs for both new functions returning `dng_net_fail_str(msg, "std.net không có trên wasm32")`.

Dungeon (net.dng), after the `write_raw` declaration:
```
@extern("dng_net_read_bytes")
fn read_bytes_raw(fd: int, max: int, out: inout list[u8], msg: inout str) -> int   # 0 ok (empty = end of stream), 10 not ready

@extern("dng_net_write_bytes")
fn write_bytes_raw(fd: int, data: inout list[u8], off: int, n: inout int, msg: inout str) -> int   # 0 ok (n > 0 bytes), 10 not ready
```
- `## @internal` `async fn read_bytes_fd(fd: int, max: int) -> Result[list[u8], Error]`: copy of `read_fd` with `var out: list[u8] = []`.
- `## @internal` `async fn write_bytes_fd(fd: int, data: list[u8]) -> Result[int, Error]`: copy of `write_fd`, starting with `var d = data` (the extern needs an inout list) and `let total = d.len()`.
- In `impl Stream`, after `write`:
  - `## Đọc tối đa `max` byte thô; list rỗng = bên kia đã đóng.` `fn read_bytes(self, max: int) -> task.Task[Result[list[u8], Error]]` returning `read_bytes_fd(self.fd, max)`
  - `## Ghi hết `data`, trả số byte đã ghi.` `fn write_bytes(self, data: list[u8]) -> task.Task[Result[int, Error]]` returning `write_bytes_fd(self.fd, data)`
