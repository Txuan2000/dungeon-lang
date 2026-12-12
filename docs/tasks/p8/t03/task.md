title: std.bin part 3 - f32/f64 and list[u8] <-> str
allowed:
  crates/dng-front/std/bin.dng
  crates/dng-cgen/runtime/dng_rt.h
  crates/dng-jsgen/runtime/rt.js
  crates/dng-jsgen/src/lib.rs
context:
  crates/dng-front/std/bin.dng @ enum Error: + 12
  crates/dng-front/std/bin.dng @ fn put_u32_le + 4
  crates/dng-front/std/bin.dng @ fn get_u32_le + 3
  crates/dng-front/std/bin.dng @ fn read_u32_le + 3
  crates/dng-cgen/runtime/dng_rt.h @ static void dng_random_fill + 7
  crates/dng-cgen/runtime/dng_rt.h @ static bool dng_utf8_valid + 2
  crates/dng-cgen/runtime/dng_rt.h @ static dng_str dng_str_copy_n + 2
  crates/dng-cgen/runtime/dng_rt.h @ static void dng_set_owned_str + 2
  crates/dng-jsgen/runtime/rt.js @ function x_dng_random_fill + 3
  crates/dng-jsgen/src/lib.rs @ const JS_EXTERNS + 3
checks:
  build
  run_all b7
---
Append to crates/dng-front/std/bin.dng:
```
## Bit của số thực 64 bit (IEEE 754) dưới dạng int.
@extern("dng_bin_f64_bits")
fn f64_bits(x: float) -> int
## Số thực 64 bit từ bit.
@extern("dng_bin_f64_from_bits")
fn f64_from_bits(b: int) -> float
## Làm tròn `x` về f32 rồi trả 32 bit (0..4294967295).
@extern("dng_bin_f32_bits")
fn f32_bits(x: float) -> int
## Số thực từ 32 bit thấp của `b` (đọc như f32).
@extern("dng_bin_f32_from_bits")
fn f32_from_bits(b: int) -> float
## @internal
@extern("dng_bin_from_str")
fn from_str_raw(s: str, out: inout list[u8])
## @internal
@extern("dng_bin_to_str")
fn to_str_raw(b: inout list[u8], out: inout str) -> bool
```
Public pure-Dungeon functions (with `##` docs):
- put_f32_le / put_f32_be(buf: inout list[u8], x: float) = put_u32_* of f32_bits(x); put_f64_le / put_f64_be = put_u64_* of f64_bits(x)
- get_f32_le / get_f32_be / get_f64_le / get_f64_be(buf: list[u8], off: int) -> Result[float, Error]
- Reader methods read_f32_le, read_f32_be, read_f64_le, read_f64_be(inout self) -> Result[float, Error] (same pos rules)
- `fn from_str(s: str) -> list[u8]` (UTF-8 bytes; `var out: list[u8] = []`, call from_str_raw)
- `fn to_str(b: list[u8]) -> Result[str, Error]` (`var c = b`, `var out = ""`, Err(BadUtf8) when to_str_raw returns false)

C (dng_rt.h), add the 6 functions right after `dng_random_fill`; never cast pointers between float and int types, use `memcpy`:
- `static int64_t dng_bin_f64_bits(double x)`; `static double dng_bin_f64_from_bits(int64_t b)`
- `static int64_t dng_bin_f32_bits(double x)` (`float f = (float)x;` -> uint32_t -> return as non-negative int64_t)
- `static double dng_bin_f32_from_bits(int64_t b)` (low 32 bits -> float -> double)
- `static void dng_bin_from_str(dng_str s, void* out)`: copy s.ptr/s.len into the empty list like dng_random_fill
- `static bool dng_bin_to_str(void* b, dng_str* out)`: list layout `struct { uint8_t* data; int64_t len, cap; }`; return false
  unless `dng_utf8_valid`; else `dng_set_owned_str(out, dng_str_copy_n((const char*)data, len))`, return true

JS (rt.js), add right after `x_dng_random_fill`, and add the 6 names (without `x_`) to `JS_EXTERNS`. Dungeon int = BigInt,
float = Number, list[u8] = array of Numbers, inout param = object `{o, k}` (read/write `p.o[p.k]`):
- f64 bits: `const v = new DataView(new ArrayBuffer(8)); v.setFloat64(0, x); return v.getBigInt64(0);` (from_bits: setBigInt64, getFloat64)
- f32 bits: setFloat32 / `BigInt(v.getUint32(0))`; from_bits: `setUint32(0, Number(BigInt.asUintN(32, b)))`, getFloat32
- from_str: `out.o[out.k] = Array.from(Buffer.from(s, "utf8"))`
- to_str: `try { out.o[out.k] = new TextDecoder("utf-8", { fatal: true, ignoreBOM: true }).decode(Uint8Array.from(b.o[b.k])); return true; } catch (e) { return false; }`
