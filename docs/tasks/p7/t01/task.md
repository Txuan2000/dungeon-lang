title: std.bin part 1 - write integers into list[u8]
allowed:
  crates/dng-front/std/bin.dng
  crates/dng-front/src/lib.rs
  crates/dng/src/doc.rs
context:
  crates/dng-front/std/random.dng
  crates/dng-front/src/lib.rs @ const NET_SRC + 1
  crates/dng-front/src/lib.rs @ "net" => Some(NET_SRC) + 2
  crates/dng/src/doc.rs @ ("net", include_str! + 2
checks:
  build
  run_all b70
---
Create the new std module `std.bin` (file crates/dng-front/std/bin.dng, pure Dungeon, no @extern) and register it:
- crates/dng-front/src/lib.rs: add `const BIN_SRC: &str = include_str!("../std/bin.dng");` after the `NET_SRC` line,
  and the arm `"bin" => Some(BIN_SRC),` after the `"net" => Some(NET_SRC),` arm.
- crates/dng/src/doc.rs: add `("bin", include_str!("../../dng-front/std/bin.dng")),` after the `("net", ...)` entry.

bin.dng starts with a `##` module comment (Vietnamese, e.g. `## Ghi/đọc số dạng nhị phân trên list[u8] (little-endian `_le`, big-endian `_be`).`)
followed by an empty line. Public functions (each with a `##` doc line), all append bytes to the end of `buf`:
- put_u8(buf: inout list[u8], v: int)                range 0..255
- put_u16_le, put_u16_be (same params)                range 0..65535
- put_u32_le, put_u32_be                              range 0..4294967295
- put_u64_le, put_u64_be                              any int (64-bit two's complement)
- put_i8                                              range -128..127
- put_i16_le, put_i16_be                              range -32768..32767
- put_i32_le, put_i32_be                              range -2147483648..2147483647
- put_i64_le, put_i64_be                              any int
Out of range: `panic(f"bin.{name}: {v} ngoài phạm vi [{lo}, {hi}]")` (name like `put_u16_le`).

Suggested helpers (each with `## @internal`):
- `fn check(name: str, v: int, lo: int, hi: int)` panics as above when v < lo or v > hi.
- `fn push_le(buf: inout list[u8], v: int, n: int)`: for i in range(0, n): `buf.push(((v >> (8 * i)) & 255).to_u8())`.
- `fn push_be(...)`: the same bytes, i from n - 1 down to 0 (use `var i = n - 1` and a `while i >= 0` loop).
`>>` is arithmetic and `&` works on negative ints, so signed values come out as two's complement.
