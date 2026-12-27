# Chương 6. Chất lượng và triển khai

## Test với `@test`

Đánh dấu hàm không tham số, không trả giá trị bằng `@test`. Dùng `assert(cond)`, `assert(cond, msg)` và
`assert_eq(a, b)`. `dg test file.dg [lọc]` chạy từng test trong một tiến trình riêng; `main` không bắt buộc.

```dg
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
dg test examples/hoc/13_testing.dg
```

```text
test clamps_high ... ok
test clamps_low ... ok
test keeps_normal ... ok
kết quả: 3 đạt, 0 lỗi
```

## Định dạng mã

`dg fmt` áp dụng một kiểu định dạng duy nhất (không có tùy chọn để bàn cãi). `dg fmt --check` chỉ kiểm tra và
thoát với mã lỗi nếu có file cần định dạng; không tham số thì xử lý cả thư mục/project hiện tại.

```sh
dg fmt examples/hoc/01_hello.dg
dg fmt --check examples/hoc
```

Mọi ví dụ trong hướng dẫn này đã được `dg fmt` định dạng.

## FFI với C

`import c "x.h"` tự sinh binding từ header C (qua Zig). Mọi lời gọi hàm C phải nằm trong khối `unsafe:`. Hàm có
`unsafe:` mà đã tự kiểm tra điều kiện an toàn thì khai báo `@safe` để phần còn lại của chương trình gọi bình
thường; `dg build --deny-unsafe` từ chối mọi khối `unsafe:`. Số `int` của C là `i32` nên phải đổi bằng
`to_i32()` / `to_int()`. Con trỏ là `ptr[T]`: `read()`, `write()`, `cast[U]()` chỉ dùng trong `unsafe:`.
Callback C nhận **tên** một hàm top-level đúng kiểu (không phải lambda).

```dg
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

`dg run` in thêm một dòng `unsafe: 3 khối trong ...` ra stderr. Thư viện C ngoài chuẩn khai báo trong
`dg.toml` bằng `[c-deps.<tên>]` (xem `examples/raylib_game`, hoặc `dg add raylib`). Chương trình đầy đủ:
[`14_ffi_c.dg`](../../examples/hoc/14_ffi_c.dg); cần Zig (do `dg` tự tải) để dịch header, nên chương trình này
không chạy trên đích `js`.

## Xuất hàm sang Python

`@export_python` đánh dấu hàm để `dg build --python` đóng gói thành module CPython (`.pyd` trên Windows, `.so`
nơi khác). Tên module lấy từ tên file nguồn nên file phải đặt tên hợp lệ (chữ ASCII, số, `_`, không bắt đầu
bằng số). Cần Python 3.10+ để import.

```dg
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

Lưu ví dụ đầy đủ ([`15_python.dg`](../../examples/hoc/15_python.dg)) thành `fast_sum.dg`, rồi:

```sh
dg build --python fast_sum.dg -o fast_sum.pyd
python -c "import fast_sum; print(fast_sum.fast_sum([1.5, 2.5, 3.0]), fast_sum.fib(50))"
```

```text
7.0 12586269025
```

Kiểu hỗ trợ ở biên: `int`, `float`, `bool`, `str`, `list`, `dict`, tuple, `Option`, struct; lỗi và panic thành
exception Python.

## Gỡ lỗi bằng debugger

`dg build -g` tạo bản có thông tin gỡ lỗi; trên Windows kèm file `.pdb` cạnh file `.exe`. Đặt breakpoint theo dòng
của file `.dg`:

```sh
dg build -g examples/hoc/01_hello.dg -o hello
gdb hello -ex 'break 01_hello.dg:2' -ex run
```

Debugger thấy tên do trình biên dịch sinh: biến `total` hiện là `l5_total` (số thứ tự khác nhau mỗi biến), hàm `area`
là `dg_f18_area`, field của struct là `f0`, `f1`... theo thứ tự khai báo. Riêng
`dg build -g --release` trên windows-x64 giữ nguyên tên `total`, `area` và tên field; đổi lại, mã đã tối ưu nên một số
biến báo "optimized out" và thứ tự dòng có thể nhảy. Bản có `-g` chứa đường dẫn thư mục nguồn của bạn,
đừng phát hành nó.

## Bản release của chương trình lớn

`dg build --release` tối ưu lại cả chương trình mỗi lần, nên chương trình lớn mất cả phút dù chỉ sửa một dòng. Khi đang
viết mà vẫn cần tốc độ release, thêm `--incremental`: `dg` chia chương trình thành khối và chỉ dịch lại khối đã đổi.

```sh
dg build --release --incremental
```

Kết quả chạy giống hệt, nhưng có đoạn chậm hơn bản thường (0 đến khoảng 30%). Bản đem phát hành thì bỏ `--incremental`.

## Cross-compile

`dg targets` liệt kê đích; `--target` chọn đích. Zig lo trình biên dịch và libc nên không cần cài toolchain
nào khác.

```sh
dg targets
dg build --release --target linux-x64 examples/hoc/01_hello.dg -o hello-linux
dg build --target windows-x64 examples/hoc/01_hello.dg -o hello.exe
dg build --target wasm32 examples/hoc/01_hello.dg -o hello.wasm
```

Các đích: `linux-x64`, `linux-arm64`, `linux-riscv64`, `linux-x64-gnu`, `linux-arm64-gnu`, `windows-x64`,
`windows-arm64`, `macos-x64`, `macos-arm64`, `wasm32`, và `js` (sinh JavaScript, chạy bằng `node`: `dg run
--target js file.dg`). `dg run` chỉ chạy trên máy host (hoặc `js`); với đích khác hãy `build` rồi chạy file
đó trên máy đích. Biên dịch có điều kiện theo đích dùng `when os == "windows":` (xem
[`examples/10_when_target.dg`](../../examples/10_when_target.dg)).

---

Hết 30 phút. Đi tiếp: `dg doc` cho tham chiếu std, [`DESIGN.md`](../../DESIGN.md) cho quyết định thiết kế,
[`docs/dungeon-ai-harness/spec/language-reference.md`](../dungeon-ai-harness/spec/language-reference.md) cho
đặc tả ngắn gọn toàn ngôn ngữ.
