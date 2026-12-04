# Chương 1. Cơ bản

## Biến và kiểu

`let` tạo biến bất biến, `var` tạo biến đổi được. Kiểu được suy luận; ghi kiểu khi muốn.

```dng
fn main():
    let x = 10
    var count = 0
    count += 1
    count += x
    let pi: float = 3.14159
    let small: u8 = 200
    let ok = true
    let letter = 'D'
    print(x, count, pi, small, ok, letter)
```

```text
10 11 3.14159 200 true D
```

Các kiểu có sẵn: `int` (64-bit), `i8..i64`, `u8..u64`, `float` (64-bit), `f32`, `bool`, `char`, `str` (UTF-8).
Phép chia `int` cắt phần thập phân. Đổi kiểu số phải viết ra và được kiểm tra (`to_int()`, `to_float()`,
`to_u8()`...). Tràn số gây panic ở cả debug lẫn release; muốn quay vòng dùng `wrapping_add`, `wrapping_sub`,
`wrapping_mul`.

```dng
    print(7 / 2, 7 % 2, 7.0 / 2.0)
    print(small.to_int() + 100)
    print(x.to_float() / 4.0)
    let big: int = 9223372036854775807
    print(big.wrapping_add(1))
```

```text
3 1 3.5
300
2.5
-9223372036854775808
```

Chương trình đầy đủ: [`02_variables.dng`](../../examples/hoc/02_variables.dng).

## Hàm

Kiểu tham số bắt buộc; `-> T` bắt buộc khi hàm trả giá trị. Gọi hàm hoặc dựng struct có thể dùng tên tham số.

```dng
fn add(a: int, b: int) -> int:
    return a + b

fn factorial(n: int) -> int:
    if n <= 1:
        return 1
    return n * factorial(n - 1)

fn greet(name: str, greeting: str):
    print(f"{greeting}, {name}!")
```

`if / elif / else`, `while` và `for` theo kiểu Python; `for` duyệt `range(a, b)` hoặc một `list`.

```dng
fn sign(n: int) -> str:
    if n < 0:
        return "âm"
    elif n == 0:
        return "không"
    else:
        return "dương"

fn main():
    print(add(2, 3))
    print(factorial(10))
    greet("Lan", "Chào")
    for i in range(1, 4):
        print(i, sign(i - 2))
    var n = 0
    while n < 3:
        n += 1
    print(n)
```

```text
5
3628800
Chào, Lan!
1 âm
2 không
3 dương
3
```

Chương trình đầy đủ: [`03_functions.dng`](../../examples/hoc/03_functions.dng).

## Định dạng chuỗi

F-string `f"{biểu_thức:spec}"` được kiểm tra lúc biên dịch. `spec` có dạng
`[[fill]align][0][width][.precision][type]`: `<` trái, `>` phải, `^` giữa; `.2` hai chữ số thập phân; `x`, `X`, `b`
cho số nguyên. Chuỗi `"""..."""` giữ nguyên xuống dòng.

```dng
fn main():
    print(f"|{7:>5}|{7:<5}|{7:^5}|{7:*^9}|{-42:05}|")
    print(f"{3.14159:.2} {255:x} {255:X} {10:b}")
    let name = "An"
    print(f"""Xin chào {name}
Tạm biệt {name}""")
    for row in [("kiếm", 30), ("khiên", 5)]:
        print(f"{row.0:<8}{row.1:>4}")
```

```text
|    7|7    |  7  |****7****|-0042|
3.14 ff FF 1010
Xin chào An
Tạm biệt An
kiếm      30
khiên      5
```

Chương trình đầy đủ: [`16_formatting.dng`](../../examples/hoc/16_formatting.dng).

Tiếp theo: [Chương 2. Kiểu dữ liệu](02-kieu-du-lieu.md).
