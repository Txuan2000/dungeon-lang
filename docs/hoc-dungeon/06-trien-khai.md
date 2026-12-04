# Chương 6. Chất lượng và triển khai

## Test với `@test`

Đánh dấu hàm không tham số, không trả giá trị bằng `@test`. Dùng `assert(cond)`, `assert(cond, msg)` và
`assert_eq(a, b)`. `dng test file.dng [lọc]` chạy từng test trong một tiến trình riêng; `main` không bắt buộc.

```dng
fn clamp_hp(hp: int, max: int) -> int:
    if hp > max:
        return max
    if hp < 0:
        return 0
    return hp

@test
fn clamps_high():
    assert_eq(clamp_hp(150, 100), 100)

@test
fn clamps_low():
    assert(clamp_hp(-5, 100) == 0, "hp không được âm")

@test
fn keeps_normal():
    assert_eq(clamp_hp(42, 100), 42)
```

```sh
dng test examples/hoc/13_testing.dng
```

```text
test clamps_high ... ok
test clamps_low ... ok
test keeps_normal ... ok
kết quả: 3 đạt, 0 lỗi
```

## Định dạng mã

`dng fmt` áp dụng một kiểu định dạng duy nhất (không có tùy chọn để bàn cãi). `dng fmt --check` chỉ kiểm tra và
thoát với mã lỗi nếu có file cần định dạng; không tham số thì xử lý cả thư mục/project hiện tại.

```sh
dng fmt examples/hoc/01_hello.dng
dng fmt --check examples/hoc
```

Mọi ví dụ trong hướng dẫn này đã được `dng fmt` định dạng.

## FFI với C

`import c "x.h"` tự sinh binding từ header C (qua Zig). Mọi lời gọi hàm C phải nằm trong khối `unsafe:`. Hàm có
`unsafe:` mà đã tự kiểm tra điều kiện an toàn thì khai báo `@safe` để phần còn lại của chương trình gọi bình
thường; `dng build --deny-unsafe` từ chối mọi khối `unsafe:`. Số `int` của C là `i32` nên phải đổi bằng
`to_i32()` / `to_int()`. Con trỏ là `ptr[T]`: `read()`, `write()`, `cast[U]()` chỉ dùng trong `unsafe:`.
Callback C nhận **tên** một hàm top-level đúng kiểu (không phải lambda).

```dng
import c "stdlib.h"

@safe
fn absolute(value: int) -> int:
    unsafe:
        let r = abs(value.to_i32())
        return r.to_int()

@safe
fn by_value(a: ptr[u8], b: ptr[u8]) -> i32:
    unsafe:
        let x = a.cast[i32]().read()
        let y = b.cast[i32]().read()
        if x < y:
            return -1
        if x > y:
            return 1
        return 0

@safe
fn sort_i32(xs: inout list[i32]):
    unsafe:
        qsort(xs.as_ptr().cast[u8](), xs.len().to_u64(), 4, by_value)

fn main():
    print(absolute(-17))
    var xs: list[i32] = [5, 3, 9, 1, 7]
    sort_i32(xs)
    print(xs)
```

```text
17
[1, 3, 5, 7, 9]
```

`dng run` in thêm một dòng `unsafe: 3 khối trong ...` ra stderr. Thư viện C ngoài chuẩn khai báo trong
`dng.toml` bằng `[c-deps.<tên>]` (xem `examples/raylib_game`, hoặc `dng add raylib`). Chương trình đầy đủ:
[`14_ffi_c.dng`](../../examples/hoc/14_ffi_c.dng); cần Zig (do `dng` tự tải) để dịch header, nên chương trình này
không chạy trên đích `js`.

## Xuất hàm sang Python

`@export_python` đánh dấu hàm để `dng build --python` đóng gói thành module CPython (`.pyd` trên Windows, `.so`
nơi khác). Tên module lấy từ tên file nguồn nên file phải đặt tên hợp lệ (chữ ASCII, số, `_`, không bắt đầu
bằng số). Cần Python 3.10+ để import.

```dng
@export_python
fn fast_sum(xs: list[float]) -> float:
    var total = 0.0
    for x in xs:
        total += x
    return total

@export_python
fn fib(n: int) -> int:
    var a = 0
    var b = 1
    for i in range(n):
        let t = a + b
        a = b
        b = t
    return a
```

Lưu ví dụ đầy đủ ([`15_python.dng`](../../examples/hoc/15_python.dng)) thành `fast_sum.dng`, rồi:

```sh
dng build --python fast_sum.dng -o fast_sum.pyd
python -c "import fast_sum; print(fast_sum.fast_sum([1.5, 2.5, 3.0]), fast_sum.fib(50))"
```

```text
7.0 12586269025
```

Kiểu hỗ trợ ở biên: `int`, `float`, `bool`, `str`, `list`, `dict`, tuple, `Option`, struct; lỗi và panic thành
exception Python.

## Cross-compile

`dng targets` liệt kê đích; `--target` chọn đích. Zig lo trình biên dịch và libc nên không cần cài toolchain
nào khác.

```sh
dng targets
dng build --release --target linux-x64 examples/hoc/01_hello.dng -o hello-linux
dng build --target windows-x64 examples/hoc/01_hello.dng -o hello.exe
dng build --target wasm32 examples/hoc/01_hello.dng -o hello.wasm
```

Các đích: `linux-x64`, `linux-arm64`, `linux-riscv64`, `linux-x64-gnu`, `linux-arm64-gnu`, `windows-x64`,
`windows-arm64`, `macos-x64`, `macos-arm64`, `wasm32`, và `js` (sinh JavaScript, chạy bằng `node`: `dng run
--target js file.dng`). `dng run` chỉ chạy trên máy host (hoặc `js`); với đích khác hãy `build` rồi chạy file
đó trên máy đích. Biên dịch có điều kiện theo đích dùng `when os == "windows":` (xem
[`examples/10_when_target.dng`](../../examples/10_when_target.dng)).

---

Hết 30 phút. Đi tiếp: `dng doc` cho tham chiếu std, [`DESIGN.md`](../../DESIGN.md) cho quyết định thiết kế,
[`docs/dungeon-ai-harness/spec/language-reference.md`](../dungeon-ai-harness/spec/language-reference.md) cho
đặc tả ngắn gọn toàn ngôn ngữ.
