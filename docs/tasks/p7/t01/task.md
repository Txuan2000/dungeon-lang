title: std.bin part 1 - write integers into list[u8]
allowed:
  crates/dng-front/std/bin.dng
  crates/dng-front/src/lib.rs
  crates/dng/src/doc.rs
context:
  crates/dng-front/std/random.dng @ ## Bộ sinh splitmix64 + 12
checks:
  build
  run_all b70
---
Create the new std module `std.bin` in crates/dng-front/std/bin.dng (pure Dungeon, no @extern) and register it.

GIVEN EDITS (copy these three calls into your answer unchanged):
```
    edit.insert_after("crates/dng-front/src/lib.rs", r"""const NET_SRC: &str = include_str!("../std/net.dng");""", r"""
const BIN_SRC: &str = include_str!("../std/bin.dng");""")
    edit.insert_after("crates/dng-front/src/lib.rs", r"""        "net" => Some(NET_SRC),""", r"""
        "bin" => Some(BIN_SRC),""")
    edit.insert_after("crates/dng/src/doc.rs", r"""    ("net", include_str!("../../dng-front/std/net.dng")),""", r"""
    ("bin", include_str!("../../dng-front/std/bin.dng")),""")
```

GIVEN CODE: bin.dng must start exactly with this (module comment, then the three helpers), then your public functions:
```
## Ghi/đọc số dạng nhị phân trên list[u8] (little-endian `_le`, big-endian `_be`).

## @internal
fn check(name: str, v: int, lo: int, hi: int):
    if v < lo or v > hi:
        panic(f"bin.{name}: {v} ngoài phạm vi [{lo}, {hi}]")

## @internal
fn push_le(buf: inout list[u8], v: int, n: int):
    for i in range(0, n):
        buf.push(((v >> (8 * i)) & 255).to_u8())

## @internal
fn push_be(buf: inout list[u8], v: int, n: int):
    var i = n - 1
    while i >= 0:
        buf.push(((v >> (8 * i)) & 255).to_u8())
        i -= 1
```

YOUR PART: 15 public functions, each with a `##` Vietnamese doc line, each = one `check(...)` call (skipped for the
64-bit ones) followed by one `push_le(buf, v, BYTES)` or `push_be(buf, v, BYTES)` call. Always pass `v` itself.

| function | check(name, v, lo, hi) | then |
| --- | --- | --- |
| put_u8(buf: inout list[u8], v: int) | check("put_u8", v, 0, 255) | push_le(buf, v, 1) |
| put_u16_le / put_u16_be | lo 0, hi 65535 | push_le / push_be with 2 |
| put_u32_le / put_u32_be | lo 0, hi 4294967295 | 4 bytes |
| put_u64_le / put_u64_be | NO check (every int is valid) | 8 bytes |
| put_i8 | lo -128, hi 127 | push_le(buf, v, 1) |
| put_i16_le / put_i16_be | lo -32768, hi 32767 | 2 bytes |
| put_i32_le / put_i32_be | lo -2147483648, hi 2147483647 | 4 bytes |
| put_i64_le / put_i64_be | NO check | 8 bytes |
The `name` passed to check is the function's own name (e.g. "put_u16_le").
