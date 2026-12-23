title: std.bin part 2 - read integers (Result) and a sequential Reader
allowed:
  crates/dng-front/std/bin.dng
context:
  crates/dng-front/std/bin.dng @ fn push_le + 12
  crates/dng-front/std/net.dng @ ## Lỗi: kết nối bị từ chối + 8
  crates/dng-front/std/net.dng @ impl Error: + 15
  crates/dng-front/std/random.dng @ struct Rng: + 20
checks:
  build
  run_all b7
---
Append to crates/dng-front/std/bin.dng (do not change the existing put_* functions). Every public item gets a `##`
Vietnamese doc line, helpers get `## @internal`.

```
## Lỗi khi đọc dữ liệu nhị phân.
enum Error:
    TooShort
    BadUtf8

impl Error:
    ## Mô tả tiếng Việt.
    fn text(self) -> str        # TooShort -> "không đủ byte", BadUtf8 -> "UTF-8 không hợp lệ"
```
Free functions, `off` = byte offset of the first byte, all return `Result[int, Error]`:
get_u8, get_u16_le, get_u16_be, get_u32_le, get_u32_be, get_u64_le, get_u64_be,
get_i8, get_i16_le, get_i16_be, get_i32_le, get_i32_be, get_i64_le, get_i64_be  (signature `(buf: list[u8], off: int)`).
- `off < 0` or `off + size > buf.len()` -> `Err(TooShort)`.
- Unsigned: 0..2^bits-1 (u64 = the 64 bits as an int, same value as i64).
- Signed 8/16/32: sign-extend (if v >= 2^(bits-1) then v - 2^bits); i64 needs nothing.
Suggested helpers: `get_le(buf: list[u8], off: int, n: int) -> Result[int, Error]` (bounds check, then
`v = v | (buf[off + i].to_int() << (8 * i))`) and `get_be` (most significant byte first). `<<` wraps silently into
the sign bit for 64-bit values (no panic).

```
## Đọc tuần tự từ đầu một list[u8].
struct Reader:
    buf: list[u8]
    pos: int

fn reader(buf: list[u8]) -> Reader          # Reader(buf=buf, pos=0)
impl Reader:
    fn remaining(self) -> int               # self.buf.len() - self.pos
    fn read_u8(inout self) -> Result[int, Error]
    # ... and read_u16_le ... read_i64_be: the same 14 names as get_* with `read_` instead of `get_`
    fn read_bytes(inout self, n: int) -> Result[list[u8], Error]    # the next n bytes (self.buf.slice(pos, pos + n))
```
Each read_* calls the matching get_* at `self.pos`; on `Ok` advance `pos` by the size; on `Err` do not move `pos`.
