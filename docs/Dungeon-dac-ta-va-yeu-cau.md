# Dungeon (dg) — Đặc tả & Yêu cầu ngôn ngữ

Cập nhật: 01/12/2026 · Tác giả: Dung

## 1. Tổng quan

Dungeon là ngôn ngữ lập trình biên dịch, viết gọn như Python, chạy nhanh như Rust, và toàn bộ bộ công cụ nằm trong một file thực thi như Go.

| Mục | Giá trị |
| --- | --- |
| Tên | Dungeon |
| Viết tắt / tên lệnh | `dg` |
| Phần mở rộng file | `.dg` |
| File cấu hình | `dg.toml`, `dg.lock` |
| Thư mục dữ liệu | `~/.dg/` (toolchain, cache) |
| Ngôn ngữ viết compiler | Rust |

**Bốn mục tiêu chính:**

1. **Viết gọn như Python:** cú pháp thụt lề, ít ký hiệu, kiểu được suy luận trong thân hàm.
2. **Output tối ưu như Rust:** biên dịch ra mã máy, không GC, an toàn bộ nhớ nhờ ownership.
3. **Toolchain gọn như Go:** một binary `dg` chứa compiler, linker, thư viện chuẩn, formatter, test runner, package manager và LSP. Cross-compile chỉ bằng một cờ `--target`.
4. **Tích hợp được thư viện C/C++, Rust và Python.**

**Phạm vi sử dụng:** ngôn ngữ dùng thật để làm game và tool; về sau là framework web kiểu Angular/SvelteKit.

## 2. Nguyên tắc thiết kế

Mọi quyết định thiết kế được đối chiếu với sáu nguyên tắc sau; khi hai nguyên tắc xung đột, nguyên tắc đứng trước thắng.

1. **Không phụ thuộc máy host.** Kết quả build chỉ phụ thuộc mã nguồn, `dg.toml`/`dg.lock`, phiên bản `dg` và những gì `dg` tự tải về có ghim hash (mục 8).
2. **An toàn bộ nhớ mặc định, không cần ghi lifetime.** Ownership kiểu Rust, nhưng thể hiện qua quy ước tham số thay vì chú thích kiểu (mục 4).
3. **Code gọn hơn Rust.** Ưu tiên ít ký hiệu, thụt lề thay cho ngoặc nhọn, suy luận kiểu cục bộ.
4. **Một binary, một lệnh.** Mọi thao tác thường ngày (`run`, `build`, `test`, `fmt`, `add`) đi qua `dg`, không cần công cụ ngoài.
5. **Cross-compile là tính năng hạng nhất.** Mọi target được hỗ trợ build được từ mọi host.
6. **Lối thoát phải tường minh.** Code không an toàn (`unsafe`) và phụ thuộc host (`[host-deps]`) được phép, nhưng luôn hiện rõ trong code hoặc cấu hình.

## 3. Cú pháp

Cú pháp dựa trên thụt lề như Python, với từ khóa và cấu trúc dữ liệu mượn từ Rust. Đây là bản nháp, các từ khóa còn có thể đổi.

| Thành phần | Cú pháp đề xuất | Ghi chú |
| --- | --- | --- |
| Khối lệnh | Thụt lề + dấu `:` | Không dùng `{}` |
| Hàm | `fn name(a: T) -> R:` | Kiểu tham số và trả về bắt buộc |
| Biến bất biến | `let x = 1` | Mặc định |
| Biến thay đổi được | `var x = 1` | |
| Struct | `struct Player:` + các trường | |
| Enum (sum type) | `enum Shape:` + các biến thể | Có dữ liệu kèm như Rust |
| Pattern matching | `match x:` + `Pattern => ...` | Kiểm tra đủ mọi trường hợp |
| Chuỗi định dạng | `f"{name}: {hp}"` | |
| Chuỗi thô | `r"C:\dir\new"`, `r"""..."""` | Không xử lý escape; không có `rf"..."` |
| Biên dịch có điều kiện | `when os == "linux":` | Đánh giá lúc biên dịch |
| Import | `import std.fs`, `import c "x.h"` | Xem mục 10 |

Ví dụ một chương trình đầy đủ:

```dg
import std.fs

struct Player:
    name: str
    hp: int

enum Command:
    Heal(int)
    Rename(str)
    Quit

fn heal(p: inout Player, amount: int):
    p.hp += amount

fn show(p: Player):
    print(f"{p.name}: {p.hp}")

fn load(path: str) -> Result[str, fs.Error]:
    let data = fs.read_text(path)?
    return Ok(data)

fn main():
    var hero = Player(name="Dung", hp=10)
    heal(hero, 5)
    show(hero)

    match load("save.dat"):
        Ok(data) => print(data)
        Err(e)   => print("lỗi:", e)
```

### 3.1. Cú pháp bổ sung

Các cú pháp sau đã được cài đặt và thuộc về ngôn ngữ, dù chưa có trong bản nháp đầu.

| Thành phần | Cú pháp | Ghi chú |
| --- | --- | --- |
| Hằng `const` | `const KEY: i32 = 262` | Chỉ là hằng gắn tên (binding), không phải khai báo của người dùng: xuất hiện trong binding C tự sinh. Mã Dungeon thường dùng `let` hoặc hàm trả về giá trị; viết `const` ngoài binding là lỗi |
| Mảng độ dài cố định | `array[T, N]` | `N` là số nguyên literal > 0; kiểu Copy; `a[i]` kiểm biên (chỉ số hằng ngoài phạm vi là lỗi biên dịch), `a.len()`, `for x in a:` |
| Trả về tham chiếu | `fn first(xs: list[int]) -> ref int:` | Kết quả mượn từ tham số duy nhất kiểu reference; không cú pháp lifetime |
| `ref struct` | `ref struct View:` + trường `item: ref T` | Chỉ sống trên stack (mục 4) |
| Biên dịch có điều kiện | `when os == "linux" and arch == "x86_64":` | `os` và `arch` đánh giá lúc biên dịch; dùng ở top-level và trong thân hàm; `arch` nhận `x86_64`, `aarch64`, `riscv64`, `wasm32` |
| Biểu thức `if` | `let y = a if cond else b` | Chọn một trong hai giá trị; hai nhánh phải cùng kiểu, chỉ nhánh được chọn chạy; kết hợp phải (`a if c else b if d else e`); điều kiện không được là biểu thức `if` trần |
| Câu lệnh rỗng | `pass` | Thân khối không làm gì (`if`, `while`, nhánh `match`); `pass` là từ khóa nên không đặt tên biến/hàm là `pass` |
| Tắt kiểm tràn số | `@unchecked` trước `fn` | Hàm đó quay vòng số nguyên thay vì panic (S3) |
| Hàm không panic | `@no_panic` trước `fn` | Compiler từ chối mọi thao tác không chứng minh được là không panic, kể cả trong hàm được gọi; không bao gồm hết bộ nhớ và hết ngăn xếp |
| Hợp đồng của hàm | `requires cond`, `ensures cond` ở đầu thân hàm | Biểu thức `bool` chỉ đọc; luôn kiểm lúc chạy, sai thì panic; `ensures` có `result` và `old(x)`; `dg verify` chứng minh cho mọi đầu vào |
| Bất biến vòng lặp | `invariant cond` ở đầu thân `while`/`for` | Kiểm đầu mỗi vòng và lúc hết vòng; là điều `dg verify` biết về vòng lặp |
| Khối không an toàn | `unsafe:` | Bắt buộc cho thao tác con trỏ thô và hàm C; hàm tự kiểm tra an toàn được đánh dấu `@safe` (mục 10) |
| Test | `@test` trước `fn name():` | Không tham số, không giá trị trả về, không generic; chạy bằng `dg test` |
| Khẳng định | `assert(cond)`, `assert(cond, "lời nhắn")`, `assert_eq(a, b)` | Thất bại thì panic, in cả hai giá trị với `assert_eq` |
| Closure an toàn thread | `fn(A) -> R + Send` | Kiểu closure chỉ bắt giá trị `Send`; tham số nhận phải ghi `f: owned fn(A) -> R + Send` |
| Con trỏ null | `null_ptr()`, `null_ptr[T]()` | Trả `ptr[T]` (mục 10); tạo con trỏ null là an toàn, dereference thì không |
| Đổi kiểu con trỏ | `p.cast[U]()` | `ptr[T]` thành `ptr[U]`, chỉ trong `unsafe:` |

```dg
@test
fn adds():
    assert(1 + 1 == 2)
    assert(true, "luôn đúng")
    assert_eq(2 + 2, 4)

fn first(xs: list[int]) -> ref int:
    return xs[0]

ref struct View:
    item: ref int

@unchecked
fn wrap(a: int) -> int:
    return a * 4611686018427387904 + 1

fn twice(f: owned fn(int) -> int + Send, x: int) -> int:
    return f(f(x))

when os == "linux" and arch == "x86_64":
    fn plat() -> str:
        return "linux-x86_64"

fn main():
    let xs = [1, 2]
    let v = View(item=first(xs))
    let a: array[int, 3] = [1, 2, 3]
    print(v.item, a.len(), wrap(1), twice(fn(x: int) -> int: x + 1, 1))
```

## 4. Mô hình bộ nhớ

Dungeon dùng ownership kiểu Rust nhưng không có lifetime: quyền mượn được khai báo bằng quy ước truyền tham số, theo hướng của Mojo và Hylo.

| Quy ước | Tương đương Rust | Ý nghĩa |
| --- | --- | --- |
| (mặc định) | `&T` | Mượn chỉ đọc |
| `inout` | `&mut T` | Mượn để sửa, độc quyền trong lúc gọi |
| `owned` | `T` (move) | Nhận quyền sở hữu, biến gốc không dùng được nữa |

**Quy tắc cốt lõi:**

- Reference không được lưu vào struct thường. Ngoại lệ duy nhất là ref struct: được chứa reference nhưng chỉ sống trên stack, không đưa vào list, không chuyển sang thread khác. Hàm có đúng một tham số reference được phép trả về reference, compiler tự gắn kết quả với tham số đó. Không bao giờ có cú pháp lifetime.
- Kiểm tra dùng sau khi move và kiểm tra mượn trùng `inout` diễn ra lúc biên dịch.
- Khi cần chia sẻ thật sự, dùng `Rc[T]`/`Arc[T]` một cách tường minh.
- Giải phóng bộ nhớ tự động khi biến ra khỏi phạm vi (RAII, như `Drop` của Rust).
- Không có GC. Thao tác con trỏ thô chỉ được phép trong khối `unsafe:`.

Cách này bao được phần lớn nhu cầu thực tế, và borrow checker đơn giản hơn nhiều so với NLL/Polonius của Rust.

## 5. Hệ kiểu

Kiểu tĩnh, kiểm tra hoàn toàn lúc biên dịch. Chữ ký hàm phải ghi kiểu, còn trong thân hàm thì kiểu được suy luận.

- **Kiểu nguyên thủy:** `int` (64-bit mặc định), `i8`…`i64`, `u8`…`u64`, `float`, `f32`, `bool`, `str`, `char`.
- **Kiểu dữ liệu:** `struct`, `enum` có dữ liệu kèm, tuple, `list[T]`, `dict[K, V]`.
- **Generic:** `fn max[T: Ord](a: T, b: T) -> T:`. Bản cài đặt sinh mã riêng cho từng kiểu (monomorphization) như Rust.
- **Trait:** khai báo hành vi chung; struct cài đặt trait bằng `impl Trait for Type:`.
- **Không có `null`:** dùng `Option[T]` (`Some(x)` / `None`).
- **Xử lý lỗi:** `Result[T, E]` với toán tử `?` để trả lỗi lên trên. Không có exception.
- **`match` phải đủ mọi trường hợp**, nếu thiếu thì compiler báo lỗi.

**Concurrency:** hai lớp. Thread hệ điều hành + `channel` với `std.thread.scope` cho việc nặng CPU; thread trong scope được mượn biến của hàm cha. Sau đó là `async fn`/`await` theo structured concurrency cho I/O và web; trên `wasm32`, `await` dịch sang Promise. Không có green thread.

```dg
fn sum_parallel(xs: list[int]) -> int:
    let (left, right) = xs.split_half()
    thread.scope(fn(s):
        let a = s.spawn(fn(): sum(left))
        let b = s.spawn(fn(): sum(right))
        return a.join() + b.join()
    )
```

## 6. Backend và chế độ build

Dungeon có hai chế độ build: Cranelift cho debug để biên dịch tức thì, và sinh LLVM IR rồi dịch bằng LLVM trong zig cho release. Phần nào hai backend này chưa hỗ trợ thì `dg` lùi về backend sinh C (`zig cc`).

| Chế độ | Lệnh | Backend | Ưu tiên |
| --- | --- | --- | --- |
| Debug | `dg run`, `dg build` | Cranelift, nhúng sẵn trong binary | Tốc độ biên dịch |
| Release | `dg build --release` | Sinh LLVM IR, dịch bằng zig | Tốc độ chạy của chương trình |

- Cranelift sinh mã x86_64 và aarch64 cho Windows x64, Linux và macOS; các target khác dùng backend sinh C ở bản debug. Linker tự viết dùng cho Windows x64 và Linux x64/arm64 (musl) khi không có thư viện hệ thống; còn lại link bằng zig.
- zig được tự tải về `~/.dg/toolchain/` ở lần build đầu tiên (cả debug cũng cần, để dịch phần runtime viết bằng C), với phiên bản và hash SHA-256 ghim cứng theo phiên bản `dg`.
- Giai đoạn 1 chỉ dùng backend sinh C để sớm có ngôn ngữ chạy được. Cranelift được thêm ở giai đoạn 4.

## 7. Cross-compile

Mọi target được chọn bằng một cờ, từ bất kỳ máy host nào: `dg build --target linux-arm64`. Lệnh `dg targets` liệt kê các target được hỗ trợ.

| Target | Độ khó | Ghi chú |
| --- | --- | --- |
| Linux x64 / arm64 / riscv64 | Dễ | Link tĩnh, gọi syscall trực tiếp hoặc dùng musl |
| WebAssembly (`wasm32`) | Dễ | Luôn qua backend sinh C (`zig cc`), cả debug lẫn release |
| Windows x64 / arm64 | Vừa | Tự sinh import stub cho `kernel32`/`ucrt`, không cần Visual Studio |
| macOS arm64 / x64 | Vừa | Cần ký ad-hoc để chạy được trên Apple Silicon |
| Nhúng, không OS | Vừa | Chế độ `--no-std`, chưa có |
| Android / iOS | Khó | Cần NDK/SDK, làm sau cùng |

**Thư viện chuẩn chia lớp theo target** bằng `when os == ...`, nên code người dùng chỉ gọi `std.os` mà không phải tự rẽ nhánh.

**Thư viện C được build từ mã nguồn cho đúng target** bằng `zig cc`, không lấy bản có sẵn trên máy. Đây là điều kiện để cross-compile có FFI C vẫn dễ như Go.

Hai giới hạn chấp nhận: gọi Python luôn cần `libpython` của máy đích; thư viện Rust hoặc C++ đã build sẵn chỉ dùng được cho đúng target đã build.

**Web:** `wasm32` là target web đầu tiên, đủ cho game và tool chạy trong trình duyệt. Target `js` (backend sinh JavaScript) dành cho tầng UI; logic nặng vẫn chạy bằng wasm.

## 8. Nguyên tắc không phụ thuộc máy host

Kết quả của `dg build --target X` chỉ được phụ thuộc vào danh sách cho phép; mọi thứ khác trên máy bị coi như không tồn tại.

| Được phép | Không được phép |
| --- | --- |
| Mã nguồn của project | `gcc`, `clang`, `ld`, `link.exe` trong PATH |
| `dg.toml` + `dg.lock` | `/usr/include`, `/usr/lib`, Windows SDK, Xcode |
| Binary `dg` (phiên bản cụ thể) | `pkg-config`, `cmake`, `make` |
| Những gì `dg` tự tải, ghim phiên bản và hash | Biến môi trường `CC`, `CFLAGS`, `LIBRARY_PATH` |
| | Python cài trên máy; phiên bản OS, locale, múi giờ, giờ hệ thống |

**Cách ép trong code compiler:**

- Mọi truy cập ra bên ngoài chỉ nằm trong module `src/toolchain.rs`. Mọi lệnh con chạy với `env_clear()`.
- CI chặn `Command::new` và `env::var` nằm ngoài module đó.
- Output không nhúng thời gian build hay đường dẫn tuyệt đối (reproducible build).

**Cách kiểm chứng:**

- CI chạy `dg` trong container `FROM scratch` (chỉ thêm chứng chỉ CA) và build cho mọi target.
- Build cùng project trên runner Linux và Windows, so sánh hash file output; phải giống nhau từng byte.

**Lối thoát:** khai báo `[host-deps]` trong `dg.toml` cho SDK độc quyền, Python, driver GPU. Khi đó `dg` cảnh báo project không còn cross-compile được.

## 9. Toolchain một binary

Toàn bộ công cụ nằm trong file `dg`. Thư viện chuẩn và runtime được nhúng bằng `include_str!`/`include_bytes!`.

| Lệnh | Chức năng |
| --- | --- |
| `dg new <tên>` | Tạo project mới |
| `dg run [file.dg]` | Biên dịch debug và chạy ngay |
| `dg build [--release] [--target X]` | Biên dịch ra file thực thi |
| `dg test` | Chạy test |
| `dg fmt` | Định dạng code theo một chuẩn duy nhất, không chỉnh được kiểu; `--check` chỉ kiểm tra |
| `dg add <gói>` | Thêm thư viện vào `dg.toml` |
| `dg targets` | Liệt kê các target được hỗ trợ |
| `dg lsp` | Chạy language server cho VS Code và các editor khác |

Quy ước chung của các lệnh: không có `file.dg` thì `dg` dùng project, tức `dg.toml` gần nhất tìm từ thư mục hiện tại đi lên (như cargo); mã nguồn là `src/main.dg`, đường dẫn trong thông báo panic tính từ thư mục gốc project nên build từ thư mục con vẫn cho file giống từng byte. Có `file.dg` thì chạy file đó; file nằm trong `src/` của một project vẫn dùng `dg.toml` của project ấy.

Các lệnh bổ sung đã có:

| Lệnh | Chức năng |
| --- | --- |
| `dg check [file.dg] [--json]` | Chỉ kiểm tra lỗi, không cần Zig |
| `dg test [file.dg] [lọc]` | Chạy các hàm `@test` của file và các module của project mà nó import, mỗi test một tiến trình |
| `dg verify [file.dg] [--json] [--timeout ms]` | Chứng minh hợp đồng và `@no_panic` cho mọi đầu vào; exit 0 chỉ khi có hàm để kiểm và mọi hàm được chứng minh mà không cần giả định; không kiểm tính kết thúc và hết ngăn xếp; hàm còn dựa vào hàm được gọi chưa chứng minh thì báo riêng và exit 1 |
| `dg build --verify` | Như `dg verify` rồi build; chỉ dừng khi có phản ví dụ làm panic thật, còn lại cảnh báo. Khóa `[build] verify = true` bật cho cả project |
| `dg emit-c [file.dg] [--release]` | In mã C sinh ra |
| `dg build --release --incremental` | Chương trình lớn: dịch lại nhanh hơn, chạy có thể chậm hơn 0–30% |
| `dg build -g` | Kèm thông tin gỡ lỗi cho gdb, lldb, Visual Studio |
| `dg symbols <file.dg> --json` | Các hàm, kiểu và field của một file |
| `dg bindgen <header.h>` | In binding Dungeon sinh từ header C |
| `dg update`, `dg audit`, `dg publish` | Giải lại phiên bản, tra lỗ hổng, đóng gói cho registry |
| `dg toolchain install` | Tải zig trước khi cần |
| `dg build --python` | Sinh module CPython từ các hàm `@export_python` |
| `dg doc [--out thư mục]` | Sinh tài liệu Markdown của thư viện chuẩn |
| `dg self-update [--check]` | Cập nhật `dg` sau khi kiểm tra checksum và chữ ký số (S14) |

Cài đặt = tải một file về và đặt vào PATH. Không có bước cài đặt thứ hai.

## 10. Tích hợp thư viện ngoài (FFI)

Mọi giao tiếp với ngôn ngữ khác đi qua C ABI. FFI C là nền tảng và được làm trước; Rust và C++ đều quy về C.

| Nguồn | Độ khó | Cách làm |
| --- | --- | --- |
| C | Dễ | Đọc header `.h` để tự sinh binding, gọi qua C ABI |
| Rust | Vừa | Rust không có ABI ổn định; dùng hàm `extern "C"` + header do `cbindgen` sinh ra |
| C++ | Khó | `import cpp "x.hpp" as x` đọc header bằng clang và sinh lớp bọc `extern "C"` cho một tập con (số, `bool`, `enum`, `std::string`, `std::vector` của số, struct thuần, lớp qua `ptr[..]`; ngoại lệ thành `Err`); phần còn lại (template, toán tử, `std::map`...) viết wrapper `extern "C"` tay |
| Python gọi Dungeon | Vừa | Xuất module `.so`/`.pyd` theo C API của Python (giống PyO3) |
| Dungeon gọi Python | Vừa | Nạp `libpython` lúc chạy; cần khai báo `[host-deps]` |

```dg
import c "raylib.h"           # tự sinh binding từ header C
import rust "mycrate"         # đọc thẳng crate qua [rust-deps], hoặc header do cbindgen sinh ra
import py "numpy" as np       # nạp libpython lúc chạy

@export_python                # biên dịch thành module Python
fn fast_sum(xs: list[float]) -> float:
    ...
```

Module Python là động nên lời gọi viết rõ tên hàm và giá trị, kết quả luôn là `Result`:

```dg
import std.python
import py "math" as math

fn main():
    match math.call("sqrt", [python.Value.Float(2.0)]):
        Ok(v) => print(v)
        Err(e) => print(f"{e.kind}: {e.msg}")
```

### 10.1. Thuộc tính của binding C

Binding sinh từ header là mã Dungeon bình thường cộng các thuộc tính chỉ hợp lệ trong binding (dùng ngoài binding là lỗi). Người dùng không viết tay chúng, nhưng cần biết ý nghĩa:

| Thuộc tính | Ý nghĩa |
| --- | --- |
| `@extern("sym")` | Hàm C có tên `sym`; mặc định là `unsafe` (S7) |
| `@c_type("Color")` | Struct (hoặc `union`) ánh xạ đúng kiểu C đó; kiểu Copy (POD) |
| `@c_partial` | Struct C có trường không ánh xạ được (bị bỏ): không tạo được từ Dungeon, vẫn truyền được qua con trỏ |
| `@c_union` | Union C: tạo bằng đúng một trường, ghi an toàn, đọc phải trong `unsafe:` |
| `@c_varargs` | Hàm C có `...`: sau tham số cố định thêm được số, bool, `ptr`, `str` |
| `const` | Hằng của header (`#define`, giá trị enum) |
| `array[T, N]` | Trường mảng cố định của struct C (`[32]u8` thành `array[u8, 32]`) |

Hàm của người dùng tự kiểm tra mọi điều kiện an toàn thì bọc lời gọi trong `unsafe:` và gắn `@safe` để code thường gọi được. Con trỏ có kiểu `ptr[T]`: `null_ptr[T]()` tạo con trỏ null, `p.cast[U]()` đổi kiểu (cần cho `void*`). Tham số kiểu `fn(...)` của hàm C là callback: đối số phải là tên một hàm top-level.

```dg
import c "ex.h" as ex       # ex.h: #define LIMIT 64, struct Rec, union U, int add(int, int), ...

@safe
fn call_add(a: int, b: int) -> int:
    unsafe:
        return ex.add(a.to_i32(), b.to_i32()).to_int()

fn cb(x: i32) -> i32:
    return x + 1

@safe
fn demo():
    unsafe:
        let p: ptr[i32] = null_ptr()
        let q = p.cast[u8]()
        let r = ex.Rec(n=1, m=[1.0, 2.0, 3.0, 4.0], name=[0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0])
        let u = ex.U(i=1)
        ex.each(3, cb)
        ex.TextFmt("x", 1)

fn main():
    print(ex.LIMIT, call_add(1, 2))
```

### 10.2. `std.process`

`import std.process` chạy chương trình con, không qua shell: `process.run(cmd, args)` trả `Result[Output, Error]`, `Output` gồm `code`, `stdout`, `stderr`; `process.run_timeout(cmd, args, ms)` giết tiến trình khi quá hạn. Mã thoát khác 0 vẫn là `Ok`. Lỗi: `NotFound`, `PermissionDenied`, `TimedOut`, `Other`. `process.start(cmd, args, process.launch())` chạy chương trình con song song với các task `async`: ghi stdin, đọc stdout/stderr dần, đợi có hạn, giết cả cây tiến trình. Ống không ai đọc sẽ đầy và làm tiến trình con đứng lại, nên đầu ra không cần thì đặt `process.Wiring.Nothing`.

```dg
import std.process

fn main():
    match process.run("git", ["--version"]):
        Ok(o) => print(o.code, o.stdout)
        Err(process.Error.NotFound(c)) => print("không thấy", c)
        Err(e) => print("lỗi khác")
```

## 11. Package và cấu hình

Mỗi project có một `dg.toml` do người viết và một `dg.lock` do `dg` sinh ra, ghi phiên bản và hash chính xác của từng gói.

```toml
[package]
name    = "first_game"
version = "0.1.0"

[deps]
shapes     = { path = "../shapes" }    # hoặc { git = "https://...", tag = "..." }
"@chu/ten" = "^1.2"                    # gói từ registry

[c-deps]          # tải mã nguồn, build bằng zig cc cho đúng target
sdl2   = { git = "https://github.com/libsdl-org/SDL", tag = "release-2.30.0" }
sqlite = { url = "https://sqlite.org/.../sqlite-amalgamation.zip" }

[host-deps]       # lối thoát: project không còn cross-compile được
python = "python3"
```

Các khóa bổ sung của `dg.toml`:

```toml
[c-deps.gen]
path    = "csrc"
script  = "gen.dg"            # script build viết bằng Dungeon, chạy trước khi biên dịch dep
sources = ["user.c", "gen/answer.c"]

[permissions.gen]              # bắt buộc cho mọi dep có script (S11)
read  = ["in"]
write = ["gen"]
env   = ["TARGET_OS"]
run   = ["git", "protoc"]      # chỉ tên lệnh trần được chạy

[build]                        # script mức project; cần [permissions.build]
script = "tools/gen.dg"

[host-deps]                    # theo hệ điều hành: [host-deps.linux], [host-deps.windows]...
system   = ["x11", "gl"]
include  = ["/usr/include"]
libs     = ["m"]
lib_dirs = ["/usr/lib"]
frameworks = ["Cocoa"]         # chỉ macOS; `dg` tự tìm SDK của Command Line Tools hoặc Xcode
```

- Script build không có API mạng, chỉ đọc/ghi trong các thư mục đã cấp quyền và chạy các lệnh đã khai báo trong `run`.
- `[host-deps]` đánh dấu project không còn cross-compile được: build cho target khác host là lỗi.

- Gói được lưu trong `~/.dg/cache/` theo hash nội dung.
- Toolchain phụ (Zig) nằm trong `~/.dg/toolchain/`, kiểm tra hash trước mỗi lần dùng.

## 12. Kiến trúc compiler

Compiler viết bằng Rust, gồm một frontend chung đến IR và hai backend tách biệt cho debug và release.

```
Mã nguồn .dg ──▶ Lexer ──▶ Parser ──▶ Kiểm tra kiểu
(+ stdlib)       (INDENT/   (tạo AST)  (ownership, borrow)
                  DEDENT)                     │
                                              ▼
                                       IR trung gian
                                  (dùng chung cho 2 backend)
                          ┌───────────────────┴───────────────────┐
                          ▼                                       ▼
          Debug · dg run, dg build             Release · dg build --release
          Cranelift ──▶ Linker tự viết           Sinh LLVM IR ──▶ zig
          (x64, arm64)   (ELF, PE; còn lại       (tối ưu qua   (tự tải,
                          link bằng zig)          LLVM)         ghim hash)
                          └───────────────────┬───────────────────┘
                                              ▼
                                File thực thi cho target
                             (một file, không phụ thuộc host)
```

Mọi bước đến IR dùng chung; chỉ backend khác nhau. Target hay tính năng mà Cranelift hoặc LLVM IR chưa hỗ trợ thì đi qua backend sinh C. Mọi truy cập ra bên ngoài (tải Zig, gọi `zig cc`, đọc cache) chỉ nằm trong `src/toolchain.rs`.

| Việc | Crate Rust đề xuất |
| --- | --- |
| Lexer | `logos`, hoặc tự viết để xử lý INDENT/DEDENT |
| Parser | Tự viết parser đệ quy để kiểm soát thông báo lỗi |
| Thông báo lỗi | `ariadne` hoặc `miette` |
| Backend debug | `cranelift-codegen`, `cranelift-object` |
| Ghi file ELF/PE/Mach-O | `object` |
| Language server | `tower-lsp` |

## 13. Lộ trình

Tám giai đoạn, mỗi giai đoạn kết thúc bằng một mốc chạy được. Nguyên tắc không phụ thuộc host áp dụng ngay từ giai đoạn 1.

1. **Lõi ngôn ngữ.** Lexer hiểu thụt lề, parser ra AST, kiểu cơ bản, hàm, `struct`, `enum`, `match`; backend sinh C.
    - Mốc: `dg run fizzbuzz.dg` chạy đúng.
2. **Hệ kiểu.** Generic, trait, suy luận kiểu cục bộ, `Option`/`Result`, `?`, quy ước `inout`/`owned`, kiểm tra ownership, ref struct.
    - Mốc: compiler báo lỗi khi dùng biến sau khi move.
3. **FFI C.** `import c "x.h"`, build C deps từ mã nguồn bằng `zig cc`.
    - Mốc: một game nhỏ dùng SDL2 hoặc raylib.
4. **Toolchain một binary.** `build`/`test`/`fmt`/`targets`, Cranelift cho debug, linker tự viết (ELF trước), nhúng stdlib, thread.scope + channel.
    - Mốc: CI build trong container `FROM scratch` cho Linux x64 và arm64.
5. **Trải nghiệm lập trình.** `@export_python`, `dg lsp`, thông báo lỗi dễ đọc, package manager, async/await.
    - Mốc: gọi một hàm Dungeon từ Python; có gợi ý code trong VS Code.
6. **Mở rộng.** Rust qua cbindgen, gọi Python, C++ tập con, Windows/macOS bằng backend tự viết, backend sinh JS cho tầng UI web, các pass tối ưu riêng trên IR.
    - Mốc: cùng một project build giống từng byte trên host Linux và Windows.
7. **Backend web.** Bộ công cụ dựng ứng dụng web phía server: HTTP server, định tuyến và handler, request/response
    JSON, middleware, cấu hình, phục vụ file tĩnh và kết nối cơ sở dữ liệu qua pool. Tận dụng `std.task`, `std.net`
    và backend JS/wasm đã có; có hướng dẫn triển khai ứng dụng.
    - Mốc: ứng dụng web mẫu có REST API, lưu dữ liệu, phục vụ trang tĩnh và chạy được trên target được hỗ trợ.
8. **Server game.** Dữ liệu nhị phân qua mạng (`list[u8]`, đọc/ghi số nguyên theo thứ tự byte), executor async đa
    luồng, HTTP/1.1 server tối thiểu + WebSocket, tắt êm khi nhận tín hiệu dừng, giới hạn mặc định chống DoS. Cần
    trước: nợ mạng của giai đoạn 5–6 (UDP, timeout từng thao tác, DNS không chặn, epoll/kqueue, TLS trên
    Linux/macOS và TLS phía server). Kế hoạch: `docs/KE-HOACH-GIAI-DOAN-8.md`.
    - Mốc: một server game mẫu (phòng nhiều người chơi, tick cố định 20–60 Hz, client trình duyệt qua WebSocket và
      client native qua UDP) chạy trên Linux x64, chịu 1000 người chơi giả lập trên một máy, tắt êm bằng Ctrl+C.

## 14. Danh sách yêu cầu

Mã `F` là yêu cầu chức năng, `N` là yêu cầu phi chức năng; cột Giai đoạn khớp với mục 13.

| Mã | Yêu cầu | Giai đoạn |
| --- | --- | --- |
| F1 | Cú pháp thụt lề, file `.dg` | 1 |
| F2 | `struct`, `enum` có dữ liệu, `match` đủ trường hợp | 1 |
| F3 | Kiểu tĩnh, suy luận cục bộ, generic, trait | 2 |
| F4 | `Option`, `Result`, toán tử `?`, không có `null` và exception | 2 |
| F5 | Ownership với quy ước mặc định/`inout`/`owned`, không cú pháp lifetime | 2 |
| F14 | `ref struct` chỉ sống trên stack, suy luận lifetime cho hàm một tham số reference | 2 |
| F6 | `import c "x.h"` tự sinh binding | 3 |
| F7 | `[c-deps]` build từ mã nguồn cho đúng target | 3 |
| F8 | Lệnh `new`, `run`, `build`, `test`, `fmt`, `add`, `targets` | 4 |
| F9 | `--target` cho Linux x64/arm64/riscv64 | 4 |
| F15 | `std.thread.scope` + `channel` | 4 |
| F10 | `@export_python` xuất module Python | 5 |
| F11 | `dg lsp` cho VS Code | 5 |
| F16 | `async fn`/`await`, structured concurrency; `await` dịch sang Promise trên wasm | 5 |
| F12 | `--target` cho Windows, macOS, wasm32 | 6 |
| F13 | Gọi thư viện Rust (cbindgen), Python, C++ tập con | 6 |
| F17 | Target `js`: backend sinh JavaScript cho tầng UI web | 6 |
| F18 | Pass tối ưu riêng trên IR, tiến tới backend release tự viết | 6 |
| F19 | `const` trong binding, `array[T, N]`, `@c_type`, `@c_partial`, `@c_union`, `@c_varargs`, `null_ptr()`, `p.cast[U]()`, chuỗi thô `r"..."`/`r"""..."""` (mục 3.1, 10.1) | 3 |
| F20 | `@test`, `assert`, `assert_eq`; `dg test` | 4 |
| F21 | `-> ref T`, `@unchecked`, `@safe`, `when os/arch` trong thân hàm, closure `fn(A) -> R + Send` (mục 3.1) | 2 |
| F22 | `std.process`: chạy chương trình con không qua shell (mục 10.2) | 4 |
| F23 | `[permissions]`, `[build]`, `[host-deps]` theo hệ điều hành trong `dg.toml` (mục 11) | 3 |
| F24 | `dg build/run/test/check` không tham số tìm `dg.toml` gần nhất từ thư mục hiện tại đi lên | 4 |
| F25 | Dữ liệu nhị phân là `list[u8]`; `std.net` (TCP/UDP/TLS) đọc/ghi `list[u8]`; `std.bin` đọc/ghi số nguyên và số thực theo little/big-endian | 8 |
| F26 | Executor async đa luồng: task chạy trên nhiều nhân CPU, chỉ task thỏa `Send` mới được chuyển thread | 8 |
| F27 | HTTP/1.1 server tối thiểu và WebSocket (RFC 6455) phía server, trên TCP và TLS | 8 |
| F28 | Bắt tín hiệu dừng (Ctrl+C, SIGTERM) thành sự kiện async để tắt server êm | 8 |
| F29 | Bộ công cụ backend web: HTTP server (`std.http`), định tuyến, JSON, middleware, file tĩnh và truy cập cơ sở dữ liệu trả `Result`, qua pool bất đồng bộ (`std.pool`) | 7 |
| N1 | Toàn bộ toolchain trong một file thực thi | 4 |
| N2 | Không phụ thuộc bất kỳ thứ gì cài trên máy host | 1 |
| N3 | Reproducible build: cùng đầu vào, cùng output từng byte | 4 |
| N4 | Mọi công cụ phụ tải về đều ghim phiên bản và hash | 1 |
| N5 | Build release có tốc độ chạy ngang C/Rust | 1 |
| N6 | Build debug đủ nhanh để `dg run` có cảm giác tức thì | 4 |
| N7 | Thông báo lỗi chỉ rõ dòng, cột và cách sửa | 5 |
| N8 | IR không phụ thuộc con trỏ thô, để dịch được sang C, mã máy và JS | 1 |
| N9 | Server mạng: 1000 kết nối đồng thời trên một máy Linux x64, độ trễ tick ổn định ở 20–60 Hz | 8 |

### 14.1. Yêu cầu bảo mật

Bảo mật được đặt ở bốn tầng: ngôn ngữ, FFI, chuỗi cung ứng (package + toolchain) và file output. Mặc định luôn an toàn; mọi chỗ nới lỏng phải được khai báo tường minh và hiện được khi kiểm tra.

| Mã | Tầng | Yêu cầu | Giai đoạn |
| --- | --- | --- | --- |
| S1 | Ngôn ngữ | Code ngoài `unsafe:` không có undefined behavior: không use-after-free, double free, con trỏ treo | 2 |
| S2 | Ngôn ngữ | Kiểm tra biên khi truy cập `list`, slice, chuỗi; compiler chỉ được bỏ kiểm tra khi chứng minh được là an toàn | 1 |
| S3 | Ngôn ngữ | Tràn số nguyên gây panic ở cả debug và release; muốn quay vòng phải dùng hàm tường minh (`wrapping_add`…) | 1 |
| S4 | Ngôn ngữ | Không có biến chưa khởi tạo: compiler bắt buộc gán trước khi dùng | 1 |
| S5 | Ngôn ngữ | Không có data race: kiểu dữ liệu muốn chuyển sang thread khác phải thỏa trait `Send`/`Sync`; `ref struct` không bao giờ qua thread | 4 |
| S6 | Ngôn ngữ | `dg build` in ra số khối `unsafe:` của project và của từng gói phụ thuộc; `--deny-unsafe` biến chúng thành lỗi | 4 |
| S7 | FFI | Mọi hàm nhập từ C/C++/Rust mặc định là `unsafe`; chỉ wrapper được đánh dấu `@safe` mới gọi được từ code thường | 3 |
| S8 | FFI | Con trỏ từ C có kiểu riêng `ptr[T]`, chỉ dereference được trong `unsafe:` | 3 |
| S9 | FFI | Gọi Python bị coi là ranh giới tin cậy: chỉ bật được qua `[host-deps]` và có cảnh báo | 6 |
| S10 | Chuỗi cung ứng | Mọi thứ tải về (gói, mã nguồn C, Zig) đi qua HTTPS và được kiểm tra SHA-256 trong `dg.lock`; sai hash thì dừng build | 1 |
| S11 | Chuỗi cung ứng | Gói không được chạy code tùy ý lúc build (không có `build.rs` như Rust). Cách build C deps khai báo dạng dữ liệu; gói nào cần script phải được cấp quyền trong `[permissions]` và chạy trong sandbox | 3 |
| S12 | Chuỗi cung ứng | Registry: phiên bản đã đăng không sửa được, chỉ yank được; tên gói theo namespace để chống giả mạo tên; mỗi PR đăng gói được kiểm tự động (chủ, sha256, phiên bản cũ không đổi) | 5 |
| S13 | Chuỗi cung ứng | `dg audit` đối chiếu `dg.lock` với cơ sở dữ liệu lỗ hổng | 5 |
| S14 | Chuỗi cung ứng | Bản phát hành `dg` có chữ ký số và checksum; `dg self-update` kiểm tra chữ ký và phiên bản trước khi thay binary | 4 |
| S15 | Công cụ | Mở project bằng editor (`dg lsp`) không bao giờ chạy code của project hay của gói phụ thuộc | 5 |
| S16 | Output | File release bật sẵn PIE/ASLR, NX, RELRO, stack canary trên các target có hỗ trợ | 4 |
| S17 | Stdlib | `std.random.secure_int`/`secure_bytes` lấy từ nguồn ngẫu nhiên của hệ điều hành; so sánh hằng thời gian cho dữ liệu bí mật; mật mã chỉ dùng thư viện đã được kiểm định, không tự viết. Ngoại lệ duy nhất: SHA-1 nội bộ của `std.ws` cho bắt tay WebSocket (RFC 6455 bắt buộc, không bảo vệ dữ liệu), không lộ ra cho người dùng, kiểm bằng vector FIPS | 5 |
| S18 | Web | HTML tạo bằng `std.html` tự escape theo ngữ cảnh (chống XSS); code JS sinh ra không dùng `eval`, chạy được dưới CSP chặt | 6 |
| S19 | Quy trình | Fuzz lexer, parser và stdlib trong CI; chạy sanitizer cho runtime viết bằng C | 2 |
| S20 | Quy trình | Có `SECURITY.md`, kênh báo lỗi riêng tư và quy trình công bố lỗ hổng | 4 |
| S21 | Mạng | Server mặc định có giới hạn: kích thước header HTTP, frame/message WebSocket, gói UDP, số kết nối và timeout nhàn rỗi; muốn nới phải cấu hình tường minh | 8 |

S3 (panic khi tràn số ở release) chặt hơn Rust và tốn một ít hiệu năng; nếu đo thấy ảnh hưởng lớn, có thể cho tắt theo từng hàm bằng `@unchecked`.

## 15. Câu hỏi mở và rủi ro

**Đã chốt (01/12/2026):**

- **Mục đích:** ngôn ngữ dùng thật, cho game, tool, và về sau là framework web kiểu Angular/SvelteKit. Hệ quả: target `wasm32` và FFI C được ưu tiên cao hơn.
- **Từ khóa:** giữ theo đề xuất ở mục 3 và 4 (`fn`, `let`/`var`, `struct`, `enum`, `match`, `when`, `inout`/`owned`).
- **Backend release:** giai đoạn đầu dùng bên thứ ba (`zig cc`); mục tiêu cuối cùng là backend tối ưu tự viết. Hệ quả: IR của Dungeon phải được thiết kế để sau này chạy các pass tối ưu riêng (inline, gập hằng, loại code chết), không chỉ để dịch sang C.
- **Reference trong struct:** phương án C. Không có cú pháp lifetime; thêm `ref struct` chỉ sống trên stack và suy luận lifetime cho hàm có một tham số reference (15.1).
- **Concurrency:** thread + channel với `std.thread.scope` trước (giai đoạn 4), `async`/`await` theo structured concurrency sau (giai đoạn 5). Không làm green thread (15.2).
- **Web:** `wasm32` trước; backend sinh JS cho tầng UI khi bắt đầu làm framework web. IR không phụ thuộc con trỏ thô (15.3).

**Phân tích các câu hỏi (đã chốt cả ba):**

### 15.1. Reference trong struct: có lifetime hay không?

Đề xuất: không bao giờ có cú pháp lifetime `'a`, nhưng thêm `ref struct` để có view không copy cho các trường hợp cần hiệu năng.

| Phương án | Ưu điểm | Nhược điểm |
| --- | --- | --- |
| A. Không lifetime (hiện tại) | Borrow checker đơn giản, thông báo lỗi dễ hiểu, code gọn, học nhanh | Không có view không copy: parser không giữ được `str` trỏ vào buffer, iterator khó viết; phải dùng index, handle hoặc `Rc`, tốn thêm copy |
| B. Lifetime đầy đủ như Rust | Không copy, hiệu năng tối đa, biểu đạt được mọi API | Phức tạp, lỗi khó hiểu, đi ngược mục tiêu "gọn như Python" |
| C. Lifetime giới hạn, tự suy luận (đề xuất) | Có view không copy cho iterator, slice, parser; người viết không phải ghi lifetime | Compiler phức tạp hơn A; một số kiến trúc vẫn phải dùng `Rc` |

Cách làm phương án C:

- `ref struct` được phép chứa reference, nhưng chỉ sống trên stack: không lưu vào struct thường, không đưa vào `list`, không chuyển sang thread khác. Ý tưởng tương tự `ref struct` của C#.
- Hàm trả về reference khi chỉ có một tham số là reference; compiler tự gắn kết quả với tham số đó (giống quy tắc elision của Rust).
- Theo từng mục đích: game thường dùng handle/index (ECS) nên phương án A đã đủ; tool (parser, xử lý văn bản) hưởng lợi nhiều nhất từ `ref struct`; web UI chia sẻ state qua `Rc`/signal.

- [x] Chốt: phương án C?

### 15.2. Concurrency: mô hình nào tối ưu hơn?

Không có mô hình nào tối ưu cho mọi việc. Đề xuất dùng hai lớp: thread + channel cho việc nặng CPU, async/await cho việc chờ I/O và cho web.

| Mô hình | Hợp với | Ưu điểm | Nhược điểm |
| --- | --- | --- | --- |
| Thread hệ điều hành + channel | Việc nặng CPU: game, xử lý file, build | Đơn giản, không cần runtime, không chia hàm thành hai loại | Mỗi thread tốn stack cỡ MB; không chạy hàng chục nghìn kết nối được; không có trên wasm trình duyệt |
| async/await stackless (như Rust) | Server, network, web | Rất nhẹ, mỗi task vài trăm byte; chạy được trên wasm và ánh xạ thẳng sang Promise của JS | Hàm bị chia thành `async` và thường; cần executor; kết hợp với borrow khó |
| Green thread / goroutine (như Go) | Server nhiều kết nối | Không chia hàm, code tuần tự dễ đọc | Runtime lớn; gọi FFI C chậm và phức tạp (như cgo); rất khó trên wasm |

Lý do loại green thread: nó xung đột trực tiếp với hai ưu tiên đã chốt là FFI C và `wasm32`.

Đề xuất cụ thể:

- **Giai đoạn 2–4:** `std.thread.scope` + `channel`. Thread trong `scope` được mượn biến của hàm cha mà không cần lifetime, vì scope đảm bảo mọi thread kết thúc trước khi hàm trả về.
- **Giai đoạn 5 trở đi:** `async fn` / `await` trong ngôn ngữ, executor mặc định trong stdlib, theo mô hình structured concurrency (task con không sống lâu hơn task cha). Trên `wasm32`, `await` dịch sang Promise.

- [x] Chốt: thread + channel trước, async/await sau?

### 15.3. Web: WebAssembly hay backend sinh JavaScript?

Với framework kiểu Angular/SvelteKit, kích thước bundle và tốc độ thao tác DOM quan trọng nhất; điểm này nghiêng về sinh JavaScript cho tầng UI.

| Tiêu chí | WebAssembly + lớp JS | Backend sinh JavaScript |
| --- | --- | --- |
| Công sức làm compiler | Thấp: dùng lại đường sinh C + `zig cc` | Cao: thêm một backend phải bảo trì |
| Ngữ nghĩa so với bản native | Giống hệt (số nguyên 64-bit, bộ nhớ, ownership) | Lệch: số của JS chỉ chính xác tới 53 bit, `int` 64-bit phải dùng BigInt chậm; RAII phải ánh xạ lên GC |
| Tốc độ tính toán | Cao | Thấp hơn với tính toán nặng |
| Thao tác DOM | Phải đi qua lớp JS, tốn chi phí chuyển đổi chuỗi và object | Gọi trực tiếp |
| Kích thước bundle | Lớn hơn: phải kèm allocator và runtime | Nhỏ, chỉ có code đã dùng |
| Debug | Khó hơn | Source map, DevTools quen thuộc |
| Dùng thư viện npm | Qua lớp JS | Tự nhiên |
| FFI C, dùng chung code với game | Được | Không |
| SSR (render trên server) | Cần runtime wasm trên server (Node, Cloudflare Workers đều chạy được wasm) | Chạy thẳng trên Node |

Các ngôn ngữ Gleam, ReScript và Kotlin đã làm backend sinh JS thành công; Svelte cũng biên dịch component thành JS thuần.

Đề xuất theo giai đoạn:

1. **Trước mắt:** chỉ làm `wasm32`, vì nó gần như miễn phí từ backend sinh C. Đủ cho game và tool chạy trong trình duyệt.
2. **Khi bắt đầu làm framework web:** thêm backend sinh JS từ cùng IR, chỉ áp dụng cho tầng UI. Logic tính toán nặng vẫn biên dịch ra wasm và được gọi từ phần JS.
3. **Thiết kế IR ngay từ đầu** sao cho không phụ thuộc vào con trỏ thô, để sau này dịch sang JS được.

- [x] Chốt: wasm trước, backend JS cho tầng UI khi làm framework?

**Rủi ro:**

| Rủi ro | Ảnh hưởng | Cách giảm |
| --- | --- | --- |
| Phạm vi quá lớn cho một người | Dự án không bao giờ "xong" | Bám sát mốc từng giai đoạn; FFI C sớm để dùng được ngay |
| Borrow checker đơn giản hóa không đủ linh hoạt | Người viết phải dùng `Rc` nhiều, chậm hơn | Viết thử chương trình thật sớm để đo |
| Phụ thuộc Zig | Zig đổi CLI giữa các bản | Ghim phiên bản Zig theo từng bản `dg` |
| C++ và Python phá vỡ nguyên tắc host | Mất cross-compile sạch | Giới hạn bằng `[host-deps]`, cảnh báo rõ |
| Cú pháp thụt lề khó parse khi lỗi | Thông báo lỗi khó hiểu | Lexer sinh token INDENT/DEDENT riêng, parser tự viết |

## 16. Ngôn ngữ tham khảo

| Ngôn ngữ | Học điều gì |
| --- | --- |
| Nim | Cú pháp kiểu Python, sinh C, tích hợp Python qua `nimpy` |
| Mojo | Quy ước tham số thay cho lifetime, gọi Python trực tiếp |
| Hylo | Mutable value semantics |
| Zig | Cross-compile, đóng gói libc, `zig cc`, đọc header C |
| Go | Toolchain một binary, linker tự viết, `GOOS`/`GOARCH` |
| Rust | Ownership, `enum`/`match`, trait, `Result`, cargo |
| Vale, Austral | Các cách đơn giản hóa an toàn bộ nhớ |

Các nhận định về những ngôn ngữ này dựa trên hiểu biết chung, chưa đối chiếu tài liệu mới nhất của từng dự án.

Bộ harness để AI hiểu Dungeon: xem file `AI-Harness.md` và thư mục `dungeon-ai-harness/`.
