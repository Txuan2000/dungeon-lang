# Dungeon — tham chiếu ngôn ngữ cho AI

Phiên bản đặc tả: khớp compiler 0.1.7. Mục ghi **(đề xuất)** là chưa chốt.

## 1. Tệp và cấu trúc

- File nguồn: `.dg`, mã hóa UTF-8. Điểm vào: `fn main():`.
- Chú thích: `#` đến hết dòng.
- Khối lệnh: dòng mở khối kết thúc bằng `:`, thân thụt vào 4 dấu cách.
- Không có `;`, không có `{ }` cho khối lệnh.
- Project: `dg.toml` (do người viết), `dg.lock` (do `dg` sinh).

## 2. Từ khóa

```
fn  let  var  return  struct  enum  trait  impl  for  in  while  break  continue  pass
if  elif  else  match  when  import  as  unsafe  inout  owned  ref  async  await
and  or  not  true  false
```

## 3. Biến

```dg
let x = 10          # bất biến (mặc định)
var count = 0       # thay đổi được
count += 1
let name: str = "Dung"   # ghi kiểu khi muốn
```

Biến phải được gán trước khi dùng. Không có biến chưa khởi tạo.

## 4. Kiểu

| Nhóm | Kiểu |
| --- | --- |
| Số nguyên | `int` (64-bit), `i8` `i16` `i32` `i64`, `u8` `u16` `u32` `u64` |
| Số thực | `float` (64-bit), `f32` |
| Khác | `bool`, `char`, `str` (UTF-8) |
| Tập hợp | `list[T]`, `dict[K, V]`, `array[T, N]` (cỡ cố định), tuple `(A, B)`; dữ liệu nhị phân là `list[u8]` |
| Lựa chọn | `Option[T]` = `Some(x)` / `None` |
| Lỗi | `Result[T, E]` = `Ok(x)` / `Err(e)` |
| Chia sẻ | `Rc[T]`, `Arc[T]` (luôn tường minh); liên kết ngược: `Weak[Rc[T]]`, `Weak[Arc[T]]` |
| FFI | `ptr[T]` — chỉ dereference trong `unsafe:` |

Generic dùng ngoặc vuông: `list[int]`, `fn max[T: Ord](a: T, b: T) -> T:`.
Tràn số nguyên gây panic ở cả debug và release; muốn quay vòng dùng `wrapping_add` v.v.
Phép bit: `&`, `|`, `^`, `<<`, `>>`; không có `~`, `**`, `//`. Gán gộp chỉ có `+=`, `-=`, `*=`, `/=`, `%=`.

## 5. Hàm

```dg
fn add(a: int, b: int) -> int:
    return a + b

fn greet(name: str):
    print(f"Xin chào {name}")
```

- Kiểu tham số bắt buộc; `-> T` bắt buộc khi có giá trị trả về.
- Trong thân hàm, kiểu được suy luận.
- Lambda: `fn(x): x * 2` hoặc khối `fn(s):` + thân thụt lề. Tham số lambda có thể bỏ kiểu.
  Lambda không thoát: chỉ viết trực tiếp làm đối số cho tham số kiểu `fn(A) -> R`; tham số kiểu `fn`
  chỉ được gọi hoặc truyền thẳng tiếp cho tham số kiểu `fn` khác. Biến bắt từ phạm vi ngoài là mượn
  chỉ đọc. Tham số `owned fn(A) -> R`, biến, field và kết quả trả về kiểu `fn` thì giữ được lambda; khi đó nó bắt theo giá trị. Ví dụ higher-order `map`/`filter`:

```dg
fn map[T, U](xs: list[T], f: fn(T) -> U) -> list[U]:
    var result: list[U] = []
    for x in xs:
        result.push(f(x))
    return result

fn filter[T](xs: list[T], keep: fn(T) -> bool) -> list[T]:
    var result: list[T] = []
    for x in xs:
        if keep(x):
            result.push(x)
    return result

let doubled = map([1, 2, 3], fn(x): x * 2)
let cutoff = 0
let positive = filter([1, -2, 3], fn(x): x > cutoff)
```

- Gọi có tên tham số: `Player(name="Dung", hp=10)`.

## 6. Ownership — quy ước tham số

| Viết | Tương đương Rust | Ý nghĩa |
| --- | --- | --- |
| `p: Player` | `&Player` | Mượn chỉ đọc (mặc định) |
| `p: inout Player` | `&mut Player` | Mượn để sửa; độc quyền trong lúc gọi |
| `p: owned Player` | `Player` | Nhận quyền sở hữu (move) |

Phía gọi không viết thêm ký hiệu: `heal(hero, 5)`. Biến truyền vào `inout` phải là `var`.

Quy tắc:

- Dùng biến sau khi đã move (truyền vào `owned`) là lỗi biên dịch.
- Struct thường không chứa reference. Ngoại lệ: `ref struct`.
- Hàm có đúng một tham số mượn được phép trả về reference vào tham số đó;
  compiler tự suy luận. KHÔNG BAO GIỜ có cú pháp lifetime.
- Bộ nhớ giải phóng khi biến ra khỏi phạm vi (RAII). Không có GC.

### ref struct

```dg
ref struct Tokens:
    src: str          # reference vào chuỗi của người gọi, không copy
    pos: int
```

`ref struct` chỉ sống trên stack: không lưu vào struct thường, không đưa vào `list`,
không chuyển sang thread khác, không làm đối số generic (`Option[Tokens]`, `Result[Tokens, str]` là lỗi). Hàm tạo trả thẳng `Tokens`;
đầu vào có thể sai thì kiểm trước bằng một hàm trả `bool`.

## 7. Struct, enum, trait

```dg
struct Player:
    name: str
    hp: int

enum Shape:
    Circle(float)
    Rect(float, float)
    Empty

trait Area:
    fn area(self) -> float

impl Area for Shape:
    fn area(self) -> float:
        match self:
            Circle(r) => 3.14159 * r * r
            Rect(w, h) => w * h
            Empty => 0.0
```

Phương thức nằm trong `impl Type:` hoặc `impl Trait for Type:`;
`self` mượn đọc, `inout self` mượn sửa, `owned self` nhận quyền sở hữu.

## 8. Điều khiển luồng

```dg
if hp <= 0:
    print("thua")
elif hp < 10:
    print("yếu")
else:
    print("ổn")

for item in items:
    print(item)

while running:
    tick()

if debug:
    pass          # câu lệnh rỗng; `pass` là từ khóa, không dùng làm tên biến

let label = "chết" if hp <= 0 else "sống"   # biểu thức if: hai nhánh cùng kiểu
```

`match` phải phủ mọi trường hợp; mỗi nhánh dạng `Pattern => biểu_thức`
hoặc `Pattern =>` rồi khối thụt lề. `_` là nhánh mặc định; `A | B => ...` gộp nhiều mẫu.

## 9. Lỗi

```dg
fn load(path: str) -> Result[str, fs.Error]:
    let data = fs.read_text(path)?
    return Ok(data)
```

`?` trả lỗi lên hàm gọi. Không có exception. `panic("...")` chỉ dùng cho lỗi lập trình.

## 10. Biên dịch có điều kiện

```dg
when os == "linux":
    fn open(path: str) -> Result[File, Error]:
        return syscall.openat(path)
when os == "windows":
    fn open(path: str) -> Result[File, Error]:
        return win32.CreateFileW(path)
```

`when` được đánh giá lúc biên dịch. Biến có sẵn: `os`, `arch`.

## 11. Concurrency

```dg
import std.thread

fn sum_parallel(xs: list[int]) -> int:
    let left = xs.slice(0, 2)
    let right = xs.slice(2, xs.len())
    let total = thread.scope(fn(s):
        let a = s.spawn(fn(): sum(left))
        let b = s.spawn(fn(): sum(right))
        return a.join() + b.join()
    )
    return total

let (tx, rx) = thread.channel[str]()
tx.send("xong")
let message = rx.recv()
let next = rx.try_recv()
```

- `thread.scope(body)` chạy body, đợi mọi thread được `spawn` trong scope kết thúc rồi trả kết quả.
  `spawn` trả handle; `join()` đợi và lấy kết quả.
- `thread.channel[T]()` tạo kênh FIFO không giới hạn; `send(v)` gửi và move giá trị,
  `recv()` đợi dữ liệu, `try_recv()` trả `Option[T]` ngay lập tức,
  `next()` đợi như `recv()` nhưng trả `None` khi mọi `Sender` đã bị hủy và kênh đã rỗng.
- `Send`/`Sync` là tính chất ngầm. Kiểu có chúng trừ khi chứa `ptr[T]`, `ref struct`,
  `thread.Scope`, `thread.JoinHandle` hoặc kiểu `fn`. Dữ liệu qua thread và kiểu phần tử kênh
  phải thỏa `Send`/`Sync`. Biến lambda `spawn` bắt phải khai báo ngoài lời gọi `thread.scope(...)`;
  capture chỉ đọc, không thể sửa dữ liệu từ thread.
- `std.thread` không có trên target `wasm32`.
- `async fn` / `await`; không có green thread / goroutine.

### async/await

```dg
import std.task

async fn load(name: str, ms: int) -> str:
    await task.sleep_ms(ms)
    return name

async fn main():
    var running: list[task.Task[str]] = []
    for name in ["a", "b"]:
        running.push(load(name, 50))
    for t in running:
        print(await t)
    let both = await task.group(fn(g):
        let x = g.spawn(load("x", 10))
        let y = g.spawn(load("y", 10))
        return (x, y)
    )
    let n = await task.blocking(fn(): 6 * 7)
    print(await both.0, await both.1, n)
```

- Gọi một `async fn` là nó **chạy ngay**, tới chỗ đợi đầu tiên, và trả `task.Task[T]`; `await` lấy kết quả. Muốn chạy đồng thời thì gọi hết trước,
  giữ các `task.Task[T]` trong list, rồi mới `await` từng cái. `await f(x)` ngay trong vòng lặp là chạy lần lượt. Không có `task.spawn`.
- Không được bỏ kết quả `task.Task`: gán vào biến, `await`, hoặc đăng ký vào nhóm.
- `await task.group(fn(g): ...)` đợi mọi task đã `g.spawn(...)`; một task panic thì cả nhóm bị huỷ. `g.spawn` chỉ có ở `g` của nhóm.
- `await task.blocking(fn(): ...)` chạy việc nặng (tính toán, SQLite, hàm C) trên thread khác. `time.sleep_ms` chặn mọi task; trong `async fn` dùng `await task.sleep_ms(ms)`.
- `await task.on_threads(4, async fn(i): await work(i))` chạy `i` từ 0 tới 3 song song, mỗi cái trên một thread có vòng lặp `async` riêng, trả `list` theo thứ tự `i`. Thân hàm và kết quả phải `Send`. Socket và `TlsConfig` chỉ dùng được ở thread tạo ra chúng (nơi khác là panic); chuyển kết nối bằng `s.detach()`, gửi qua `thread.channel`, rồi `d.attach()` ở thread nhận. Tiến trình con, DTLS, `http.serve` chỉ chạy ở `main`.
- `await http.serve_threads(4, "0.0.0.0:8080", fn(): build(seen))` phục vụ HTTP trên 4 thread; mỗi thread gọi `build` để có `http.App` riêng. `make` chỉ bắt được giá trị `Send`: dữ liệu chung dùng `Arc[T]` (`Rc[T]` là lỗi biên dịch). HTTPS: gọi `app.tls(config)` trong `make`, không dùng `Options.tls`. Cần `Options` hoặc tự dừng thì `http.bind(addr, opt)` rồi `server.run_threads(4, make)`, và gọi `server.drain(ms)` trước khi `main` kết thúc.
- Chỉ `async fn` mới `await` và gọi `async fn` khác được; điểm vào là `async fn main()`. Tham số không được là `inout`.

## 12. Import và FFI

```dg
import std.fs                 # thư viện chuẩn
import c "raylib.h"           # tự sinh binding từ header C (mặc định unsafe)
import rust "semver"          # crate Rust, khai báo ở [rust-deps]
import py "numpy" as np       # cần [host-deps] python

@export_python
fn fast_sum(xs: list[float]) -> float:
    var total = 0.0
    for x in xs:
        total += x
    return total
```

Crate Rust: khai báo `semver = "1"` trong `[rust-deps]` và `[permissions.semver] run = ["cargo"]` ở `dg.toml`, rồi `import rust "semver"` (tên có `-` thành `_`). Hàm và method gọi trực tiếp, không cần `unsafe:`;
`Result` của Rust thành `Result[T, str]`, `Option` thành `Option`, struct và enum thành kiểu cùng tên (`semver.Version.parse("1.2.3")`). Có thêm `to_text()`, `copy()`, `equals()`, `compare()` khi kiểu đó hỗ trợ.
Object Rust giữ bộ nhớ tới khi gọi `close()` hoặc thread kết thúc, và chỉ dùng được ở thread tạo ra nó. `dg bindgen semver` in mọi chữ ký. Không nhập được: `async`, closure, trait, hằng, macro; khi đó viết một crate nhỏ bọc lại rồi khai báo `kit = { path = "kit" }`.

Thuộc tính: `@export_python`, `@safe` (wrapper an toàn quanh FFI), `@unchecked` (tắt kiểm tra tràn trong một hàm), `@no_panic` (lỗi biên dịch nếu compiler không chứng minh được hàm không panic; đọc `cách sửa` trong lỗi rồi thêm `if` trên biến cục bộ, hoặc trả `Option`/`Result`).

### Hợp đồng và `dg verify`

```dg
fn largest(xs: list[int]) -> int:
    requires xs.len() > 0
    ensures xs.all(fn(x): x <= result)
    var best = xs[0]
    for i in range(1, xs.len()):
        invariant xs.slice(0, i).all(fn(x): x <= best)
        if xs[i] > best:
            best = xs[i]
    return best
```

- `requires`, `ensures` là các dòng đầu tiên của thân hàm; `invariant` là các dòng đầu tiên của thân vòng lặp. Mỗi dòng một biểu thức `bool` chỉ đọc.
- Trong `ensures`: `result` là giá trị trả về, `old(x)` là giá trị lúc vào hàm (kiểu Copy, ví dụ `old(xs.len())`).
- Với `for i in range(..)`, `invariant` dùng được `i`; khi hết vòng `i` bằng cận trên. Với `for x in xs`, không dùng được `x`.
- Hợp đồng luôn được kiểm lúc chạy. Tránh `slice`/`all` trong `invariant` của vòng lặp cần nhanh.

`dg verify file.dg --json` chứng minh cho mọi đầu vào. Exit 0 và `"verified": true` chỉ khi có hàm để kiểm và mọi hàm có `status` là `proven`. `not_checked` liệt kê điều không bao giờ được kiểm
(tính kết thúc, hết ngăn xếp, hết bộ nhớ); hàm có `recursive: true` cần tự xem lại điểm dừng. `status` của hàm:
- `proven`: mọi nghĩa vụ đã chứng minh, không cần giả định nào.
- `conditional`: nghĩa vụ của chính hàm đã chứng minh, nhưng còn *giả định* các hàm trong `assumes_no_panic_in` không panic. Không được coi là đã chứng minh. Thêm hợp đồng hoặc `@no_panic` cho hàm được gọi rồi chứng minh nó.
- `unproven`: còn nghĩa vụ chưa chứng minh. `unsupported`: `dg verify` chưa mô tả được hàm này, lý do ở `unsupported_code`.

Với hàm `unproven`, đọc các nghĩa vụ có `status` khác `proven`:
- `refuted`: `counterexample` làm chương trình panic thật (`panic`). Sửa code, hoặc thêm `requires` nếu đầu vào đó không hợp lệ.
- `unproven` với `replay` là `did_not_panic`: code chưa chắc sai; thêm `invariant` cho vòng lặp hoặc `ensures` cho hàm được gọi.
- `unknown`: bộ giải chưa kết luận được; tách hàm nhỏ hơn hoặc tăng `--timeout` (mili giây cho mỗi câu hỏi, mặc định 10000). Có `"reason": "out_of_memory"` thì bộ giải hết bộ nhớ: tăng `--timeout` không giúp, hãy tách hàm hoặc giải phóng RAM.
- Không làm yếu `ensures` hay thêm `requires` vô lý chỉ để qua; `never_returns: true` nghĩa là `requires` có thể mâu thuẫn.

### Import C

`import c "x.h"` nạp một binding C được sinh từ header. Không có alias, các tên binding
dùng trực tiếp trong module; không để trùng tên cục bộ.

```dg
import c "raylib.h"
InitWindow(800, 450, "Game")

import c "raylib.h" as rl
rl.InitWindow(800, 450, "Game")
let color = rl.RAYWHITE
```

Binding C ánh xạ kiểu theo bảng ngắn sau:

| C | Dungeon | Ghi chú |
| --- | --- | --- |
| `int`, `unsigned int` | `i32`, `u32` | Giá trị `int` biến phải ép `x.to_i32()` |
| `short` / `long long` | `i16` / `i64` | Theo quy tắc ánh xạ width C |
| `float` / `double` | `f32` / `float` | Ép biến bằng `x.to_f32()` khi tham số yêu cầu |
| `bool` | `bool` | |
| struct C | struct có `@c_type("TênC")` | Tạo bằng named argument |
| `const char*` / `char*` | tham số `str` hoặc `ptr[u8]`; kết quả trả pointer | `str` có byte 0 thì panic, trừ khi theo sau là `size_t` |
| con trỏ C | `ptr[T]` | Đọc ghi chỉ trong `unsafe:` |
| `int m[3][4]` (tham số) | `ptr[i32]` | Con trỏ tới phần tử đầu, xếp theo hàng: `m[i][j]` là phần tử `i * 4 + j` |
| `volatile int*` (tham số) | `ptr[i32]` | Chỉ để đưa cho C; kết quả `volatile` không nhập |
| tham số `T*` với `T` là struct có field | `inout T` | Nhận biến `var`, hoặc `ptr[T]` do C trả về |
| bitfield, field packed, thành viên struct ẩn danh | `T_get_f(s)`, `T_set_f(s, v)` | `s` là giá trị hoặc `ptr[T]`; không vừa bitfield thì panic; `T_zero()` tạo struct toàn 0 |
| biến `volatile int irq;` | `irq_get()`, `irq_set(v)` | Mảng thêm chỉ số: `irq_get(i)` |
| field kiểu struct/union không tên | struct `T_field` | `e.data.key`; đọc field của union trong `unsafe:` |
| biến `extern int counter;` | hàm `counter() -> ptr[i32]` | Con trỏ tới biến |
| tên trùng từ khóa (`match`) | thêm `_` (`match_`) | |

Biến toàn cục C đọc ghi qua con trỏ, trong `unsafe:`; mảng toàn cục cho con trỏ tới phần tử đầu:

```dg
import c "engine.h" as e

@safe
fn bump() -> int:
    unsafe:
        e.counter().write(e.counter().read() + 1)
        return e.table().offset(2).read().to_int()
```

Khai báo C không dùng được từ Dungeon (`long double`, `__int128`, số phức, SIMD, `va_list`, `_Atomic`, macro hàm, con trỏ `volatile` do C trả về...) thì
lỗi biên dịch tại chỗ dùng nói nguyên nhân và mẫu hàm bọc C. `dg build`, `check`, `verify` in một dòng ghi chú khi header của project có khai báo như vậy;
`dg bindgen x.h` liệt kê tất cả kèm cách làm.
`import c` chỉ đọc header C. Header C++ nhập bằng `import cpp` (mục sau); gặp kiểu `import cpp` chưa hỗ trợ thì viết hàm bọc `extern "C"` và `import c` header C đó.

### Import C++

`import cpp "x.hpp" as x` đọc thẳng một header C++ và sinh binding (hàm, lớp, struct, `enum`). Phải có `as`. Header nằm cạnh file chính hoặc trong `include` của `[c-deps]`;
mã của hàm lấy từ `sources` của `[c-deps]`, `libc++` tự được link. Lần đầu đọc một header thì chậm hơn, các lần sau dùng cache trong `~/.dg/cache/cpp`.
Chỉ hàm chương trình dùng mới được biên dịch.

```dg
import cpp "shapes.hpp" as geo

@safe
fn area(side: float) -> Result[float, str]:
    unsafe:
        let sq = geo.Square_new_float(side)?
        let a = geo.Square_area(sq)
        geo.Square_delete(sq)
        return a

@safe
fn total() -> Result[float, str]:
    unsafe:
        let mid = geo.middle(geo.Point(x=2, y=1.0), geo.Point(x=6, y=4.0))
        return geo.sum([mid.y, 2.5])
```

`dg.toml` của ví dụ (`tests/ffi/13_import_cpp`):

```toml
[c-deps.shapes]
path = "cpp"
include = ["."]
sources = ["shapes.cpp"]
```

Quy tắc:
- Mọi hàm sinh ra chỉ gọi được trong `unsafe:`. Lớp là `ptr[Lop]`; đọc, ghi và giải phóng là việc của hàm `@safe` bọc nó.
- Hàm C++ có thể ném ngoại lệ thì trả `Result[T, str]`: ngoại lệ được bắt trong lớp bọc và thành `Err(what())`, không bao giờ đi vào Dungeon. Hàm `noexcept` và `Lop_delete` trả thẳng `T`; ngoại lệ lọt ra thì chương trình in `panic:` và thoát mã 101.
- Tên: `Lop_phuongthuc`, hàm tĩnh cùng dạng, hàm tự do giữ tên (tên namespace bị bỏ; hai hàm cùng tên khác namespace thì dùng đường dẫn đầy đủ nối bằng `_`, ví dụ `geo_parse` và `other_parse`).
  Hàm nạp chồng thêm kiểu tham số vào cuối tên (`Square_new_float`, `Square_new_float_str`). Constructor là `Lop_new`, hàm hủy là `Lop_delete` (khi destructor là public). Hằng của `enum` là `const` (`Kind_Round` với `enum class Kind`, `GREEN` với `enum` thường).
- Phương thức có cả bản thường và bản `const` với cùng tham số thì bản `const` thêm đuôi `_const` (`Cell_at`, `Cell_at_const`). Tên trùng nhau thêm `_2`; tên trùng kiểu hay hàm có sẵn của Dungeon thêm `_` (`Result_`, `panic_`).
  `long` là `i32` trên Windows và `i64` nơi khác, nên đuôi tên của hàm nạp chồng nhận `long` khác nhau giữa các nền tảng.
- Phương thức nhận đối tượng làm tham số đầu (`object`). Phương thức của lớp cha gọi qua `Con_as_Cha(p)` trả `ptr[Cha]` (chỉ có chiều lên lớp cha).
- Tham số mặc định của C++ phải truyền đủ: `int plain(int a, int b = 2)` gọi là `plain(1, 2)`.
- Chuỗi, `std::vector` và `str`/`list` được chép qua ranh giới: bản trong C++ là bản tạm của lời gọi. Chuỗi trả về có byte 0 thì `Err`; `str` truyền vào có byte 0 thì panic. Tham số tham chiếu nhận `ptr` null thì `Err`.
- Lớp trả về theo giá trị hay `std::unique_ptr` là đối tượng cấp phát bằng `new`: gọi `Lop_delete(p)` đúng một lần. Dùng sau khi giải phóng, giải phóng hai lần, thư viện cất tham chiếu tới đối số, đối tượng dùng chung giữa thread: `dg` không kiểm; xem `DESIGN.md`.

| C++ | Dungeon |
| --- | --- |
| `bool` | `bool` |
| `char`, `unsigned char`, `uint8_t` / `signed char`, `int8_t` | `u8` / `i8` |
| `short`, `int16_t` / `unsigned short`, `uint16_t` | `i16` / `u16` |
| `int`, `int32_t` / `unsigned`, `uint32_t` | `i32` / `u32` |
| `long` / `unsigned long` | `i32` / `u32` trên Windows và wasm32-wasi, `i64` / `u64` nơi khác |
| `long long`, `int64_t` / `unsigned long long`, `uint64_t` | `i64` / `u64` |
| `size_t`, `uintptr_t` / `ptrdiff_t`, `intptr_t` | `u64` / `i64` (`u32` / `i32` trên wasm32) |
| `float` / `double` | `f32` / `float` |
| `enum`, `enum class` | số của kiểu nền; `enum` không ghi kiểu nền dùng kiểu nhỏ nhất từ `i32` chứa được mọi hằng, giá trị ngoài phạm vi thì `Err` |
| `std::string`, `std::string_view`, `const char*` (tham số) | `str` |
| `std::string`, `std::string_view` (trả về) | `str` (bản chép) |
| `char*`, `const char*` (trả về), `T*` với `T` là số, `void*` | `ptr[u8]`, `ptr[T]`, `ptr[u8]` |
| `std::vector<T>`, `const std::vector<T>&` với `T` là số (không phải `bool`) | `list[T]` |
| `struct` thuần (aggregate, chỉ có field số, `enum` hoặc struct thuần) | struct cùng field; truyền và trả theo giá trị; `P&` thành `inout P` |
| lớp, `Lop&`, `const Lop&`, `Lop*` | `ptr[Lop]` |
| `std::unique_ptr<Lop>` | `ptr[Lop]`; tham số thì hàm C++ nhận quyền sở hữu |
| `T&` không `const` với `T` là số | `ptr[T]` |
| `const T&` với `T` là số, `enum` hoặc struct thuần | `T` (truyền theo giá trị) |
| `void` (trả về) | `()` |

Không dùng được (lỗi biên dịch tại chỗ dùng, kèm nguyên nhân và cách bọc; `dg bindgen x.hpp` liệt kê hết):
- template (hàm và lớp), toán tử, toán tử đổi kiểu, phương thức chỉ gọi trên giá trị tạm (`&&`), hàm `...`, biến (toàn cục và `static`), field của lớp (struct thuần thì có).
- kiểu `std::map`, `std::function`, `std::vector<std::string>`, `std::vector<bool>`, `std::array`..., con trỏ hàm, mảng C, tham chiếu tới `std::unique_ptr`, tham chiếu không `const` tới `std::string` hay `std::vector`, tham chiếu tới con trỏ, kiểu trả về `&&`.
- thành viên `private` và `protected`; hàm `= delete` không được sinh.
- Hai header cùng khai báo một lớp thì cho hai kiểu riêng, không trộn con trỏ được.
- `--target js` chưa hỗ trợ. Đích wasm32 biên dịch không có ngoại lệ C++.

### ptr[T]

`ptr[T]` là kiểu con trỏ. `p.is_null()` an toàn; `p.read()`, `p.write(v)`,
`p.offset(n)`, và `p.to_str()` với `ptr[u8]` đều unsafe. `xs.as_ptr()` trên
`list[T]` cũng unsafe. `null_ptr()` an toàn và có thể suy kiểu từ ngữ cảnh:

```dg
let p: ptr[i32] = null_ptr()
let n = p.is_null()
```

## 13. unsafe

```dg
fn first_byte(p: ptr[u8]) -> u8:
    unsafe:
        return p.read()
```

Mọi lời gọi binding C đều phải nằm trong khối `unsafe:`. Một hàm có khối `unsafe:`:
phải khai báo `@safe` nếu hàm đó được game/business logic gọi bình thường. `@safe`
cho biết hàm đã tự kiểm tra điều kiện an toàn xung quanh thao tác unsafe.

```dg
import c "raylib.h" as rl

@safe
fn init_window(width: i32, height: i32):
    unsafe:
        rl.InitWindow(width, height, "Game")
```

Hàm có `unsafe:` nhưng không `@safe` chỉ được gọi trong khối `unsafe:`. `@safe`
không cho phép bỏ `unsafe:`; nó chỉ che việc unsafe ở ranh giới wrapper an toàn.

Hoàn thiện FFI (cú pháp riêng của dg, đặc tả chưa quy định):

- Mảng cố định `array[T, N]` (field mảng của struct C, hoặc biến): literal `[1.0, 2.0, 3.0, 4.0]` khi kiểu mong
  đợi là mảng, `a[i]` có kiểm biên (chỉ số hằng ngoài phạm vi là lỗi biên dịch), `a.len()`, `for x in a:`, `a.to_str()` cho `array[u8, N]`.
- Union C (`@c_union` trong binding): tạo bằng đúng một field `Num(i=7)`, ghi field an toàn, đọc field
  trong `unsafe:`, hiển thị `Num(..)`.
- Hàm C varargs (`@c_varargs`): thêm đối số số, bool, `ptr`, `str` sau tham số cố định.
- Callback: tham số `fn(A) -> R` của hàm C nhận **tên** một hàm top-level có đúng kiểu (không lambda).
- `p.cast[U]()` đổi kiểu con trỏ (unsafe), ví dụ đọc `i32` từ `ptr[u8]` của `void*`.

```dg
import c "stdlib.h"

@safe
fn by_value(a: ptr[u8], b: ptr[u8]) -> i32:
    unsafe:
        return a.cast[i32]().read() - b.cast[i32]().read()

@safe
fn sort_i32(xs: inout list[i32]):
    unsafe:
        qsort(xs.as_ptr().cast[u8](), xs.len().to_u64(), 4, by_value)
```

`ptr[T]` thêm các thao tác: `p.read() -> T`, `p.write(v)`, `p.offset(n) -> ptr[T]`,
`p.to_str() -> str` cho `ptr[u8]`, và `xs.as_ptr() -> ptr[T]`. Các thao tác này
ngoại trừ `is_null()` đều unsafe.

## 14. Chuỗi

`"..."` UTF-8; f-string `f"{name}: {hp}"` kiểm tra lúc biên dịch.

## 15. dg.toml

```toml
[package]
name    = "first_game"
version = "0.1.0"

[deps]
shapes = { path = "../shapes" }    # hoặc { git = "https://github.com/o/r", tag = "v1.2" }
# "@chu/ten" = "^1.2"              # gói từ registry: tên luôn có dạng "@chủ/tên"

[c-deps.raylib]
url = "https://github.com/raysan5/raylib/archive/refs/tags/5.5.tar.gz"
sha256 = "..."       # tùy chọn: có thì build kiểm tra hash
# path = "csrc"      # thay cho url cho mã nguồn C cục bộ
include = ["src"]
sources = ["src/rcore.c", "src/rshapes.c"]
defines = ["PLATFORM_DESKTOP_GLFW", "GRAPHICS_API_OPENGL_33"]
libs = ["m"]

[c-deps.raylib.windows]
sources = ["src/rglfw.c"]
libs = ["opengl32", "gdi32", "winmm"]

[host-deps]       # project không còn cross-compile được
python = "python3"   # tên lệnh hoặc đường dẫn tuyệt đối tới trình thông dịch
```

Gói không được chạy code tùy ý lúc build. Script build viết bằng Dungeon (`script = "gen.dg"` trong `[c-deps.<name>]`,
hoặc trong `[build]` cho cả project) và crate Rust (`cargo = true`) chỉ chạy khi `[permissions.<name>]`
cho phép rõ bằng `read`, `write`, `env`, `run`; script không có mạng.

Mỗi mục `[c-deps.<name>]` mô tả một dependency C: `url` lấy mã nguồn nén (`.tar.gz`, `.tgz`, `.zip`) qua HTTPS,
`sha256` kiểm tra nội dung nếu được khai báo, `path` dùng mã nguồn cục bộ thay cho
`url`. `include` là thư mục header tương đối, `sources` là file C hoặc C++ cần biên dịch,
`defines` là macro dạng `NAME` hoặc `NAME=VALUE`, `libs` là tên thư viện nối link.
Với `import cpp "x.hpp" as x`, `include` phải chứa thư mục của header (hoặc header nằm cạnh file chính) và `sources` chứa file `.cpp`/`.cc`/`.cxx` cài đặt các hàm; `defines` và `include` cũng được dùng khi clang đọc header.
Trong `[c-deps.<name>]`, có thể dùng `git = "https://github.com/o/r"` cùng `tag = "x"`
thay cho `url`; hỗ trợ `github.com`, `gitlab.com`, `codeberg.org` và `git.sr.ht`.

Các bảng con theo hệ điều hành bổ sung hoặc cộng cấu hình cho phần chung:
`[c-deps.<name>.linux]`, `[c-deps.<name>.windows]`,
`[c-deps.<name>.macos]`, `[c-deps.<name>.wasi]`.

## 16. Lệnh CLI

`dg new` · `dg check [--json]` · `dg run` · `dg build [--release] [--target X]` · `dg test` · `dg verify` ·
`dg fmt` · `dg symbols <file.dg> --json` · `dg doc` · `dg add` · `dg update` · `dg audit` · `dg bindgen` ·
`dg targets` · `dg lsp`; `dg --help` in đủ mọi lệnh.

`dg build --release --incremental` dành cho chương trình lớn: lần dịch lại nhanh hơn, chương trình có thể chạy chậm hơn 0–30%.

`dg add raylib` và `dg add sqlite` thêm cấu hình C dependency có sẵn; `dg add @chủ/tên[@phiên-bản]`,
`dg add <tên> --path <thư mục>` và `dg add <tên> --git <url> --tag <tag>` thêm gói Dungeon. `dg build --deny-unsafe`
và `dg run --deny-unsafe` báo lỗi nếu chương trình có khối `unsafe:`. `dg build --verify` (hoặc `[build] verify = true` trong
`dg.toml`) chứng minh hợp đồng trước khi build: phản ví dụ làm panic thật thì dừng, điều chưa kết luận được thì cảnh báo.

### Kiểm thử

Đánh dấu hàm không tham số, không trả giá trị bằng `@test`. Dùng `assert(cond)`,
`assert(cond, msg)` và `assert_eq(a, b)`. Chạy `dg test [file] [lọc]`: gồm test của file
đó và của các module trong project mà nó import (tên có dạng `libs.files.ten_test`), không gồm test của gói `[deps]`. Mỗi test được chạy riêng,
in `test <tên> ... ok` hoặc `test <tên> ... LỖI` (stderr thụt vào 4 dấu cách), rồi tổng kết
`kết quả: N đạt, M lỗi`.

### Định dạng

`dg fmt` áp dụng một kiểu định dạng duy nhất; `dg fmt --check` chỉ kiểm tra và thoát lỗi nếu
có file cần định dạng.

Target: `linux-x64`, `linux-arm64`, `linux-riscv64`, `linux-x64-gnu`, `linux-arm64-gnu`, `windows-x64`,
`windows-arm64`, `macos-arm64`, `macos-x64`, `wasm32`, `js` (chạy bằng node).

## Hàm và method có sẵn (đã cài đặt)

| Gọi | Kiểu | IR |
| --- | --- | --- |
| `print(a, b, ...)` | mọi kiểu, cách nhau 1 dấu cách, xuống dòng | Format + PrintStr |
| `panic(msg: str)` | → never | Builtin Panic |
| `range(n)`, `range(a, b)` | chỉ trong `for` | hạ thành vòng lặp |
| `s.len() s.at(i) s.slice(a,b) s.lines() s.split(sep) s.trim() s.parse_int() s.contains(x) s.starts_with(x) s.ends_with(x) s.chars()` | str | Builtin Str* |
| `xs.len() xs.is_empty() xs.at(i) xs.slice(a, b) xs.push(x) xs.pop() xs.remove(i) xs.insert(i,x) xs.clear()` + `xs[i]`, `xs[i] = v` | list (`at` = clone phần tử; `slice` sao chép đoạn `[a, b)`; `push/pop/remove/insert/clear` cần `inout`) | Builtin List* / Place::Index |
| `x.to_int() to_i8..to_i64 to_u8..to_u64 to_float() to_f32() to_char()` | chuyển kiểu số có kiểm tra | Cast |
| `x.wrapping_add(y) wrapping_sub wrapping_mul` | số nguyên | Bin Wrap* |
| `x.abs()`, `f.sqrt()` | số | IntAbs / FloatAbs / FloatSqrt |
| `c.is_digit() c.is_alpha() c.is_space() c.to_int()` | char | Char* / Cast |

## Thư viện chuẩn

`import std.<tên>`, không cần khai báo trong `dg.toml`. Chữ ký và ví dụ của từng hàm: chạy `dg doc` rồi đọc `dg-doc/<tên>.md`; không đoán tên hàm.

| Việc cần làm | Module |
| --- | --- |
| File, thư mục, đường dẫn | `fs` (`entries` trả loại, kích thước, giờ sửa trong một lần gọi), `path` |
| Duyệt mã nguồn, tìm trong file | `ignore` (theo `.gitignore`), `globs`, `grep`, `regex` |
| Tiến trình, môi trường, giờ | `process` (`run`, `run_timeout`, `start(cmd, args, process.launch())` để đọc và ghi dần; phải đọc cả `out` lẫn `err`, hoặc đặt đầu ra không cần thành `process.Wiring.Nothing`, vì ống đầy sẽ làm tiến trình con đứng lại), `os`, `time` |
| Dòng lệnh tương tác | `term`, `keys`, `editor`, `width`, `io` |
| Đồ họa | `graphics` (cửa sổ, hình, chữ, ảnh, phím, chuột), `image` (PNG), `font` (TrueType) |
| Dữ liệu | `json`, `yaml`, `toml`, `base64`, `bin`, `gzip`, `sqlite` (có FTS5) |
| Văn bản | `diff`, `qr`, `html` (tạo HTML đã escape), `unicode` (tập ký tự theo loại, hệ chữ) |
| Mạng | `fetch` (HTTP client, `stream` cho SSE), `http` (server), `ws`, `net` (TCP, UDP, TLS), `webrtc` (kênh dữ liệu, âm thanh và hình ảnh đã nén) |
| Chạy đồng thời | `task` (`async`), `thread`, `pool` |
| Mật mã, số ngẫu nhiên, toán | `crypto`, `random`, `math` |
| Gọi Python | `python` (dùng qua `import py`) |

Chữ ký hay dùng (module khác: xem `dg doc`):

```text
import std.json
enum Value: Null | Bool(bool) | Num(float) | Str(str) | Arr(list[Value]) | Obj(dict[str, Value])
fn parse(s: str) -> Result[Value, Error]
fn to_str(v: Value) -> str
fn describe(e: Error) -> str
fn get(v: Value, key: str) -> Option[Value]
fn at(v: Value, i: int) -> Option[Value]
fn as_str(v: Value) -> Option[str]
fn as_num(v: Value) -> Option[float]
fn as_bool(v: Value) -> Option[bool]
fn obj(pairs: list[(str, Value)]) -> Value

import std.fs
fn read_text(path: str) -> Result[str, Error]
fn write_text(path: str, text: str) -> Result[(), Error]
fn append_text(path: str, text: str) -> Result[(), Error]
fn exists(path: str) -> bool
fn list_dir(path: str) -> Result[list[str], Error]
fn create_dir_all(path: str) -> Result[(), Error]
fn remove(path: str) -> Result[(), Error]

import std.os
fn args() -> list[str]
fn env(name: str) -> Option[str]
fn exit(code: int)

import std.time
fn now_ms() -> int
fn unix_ms() -> int
fn sleep_ms(n: int)
```

Số JSON luôn là `float` (`json.Value.Num`), không có variant số nguyên: lấy số nguyên bằng `json.as_num(v)` rồi `.to_int()`. Lỗi của `json` in bằng
`json.describe(e)`; lỗi của `fs` là `fs.Error.NotFound(đường dẫn)` hoặc `fs.Error.Io(thông báo)`.

`dtls`, `srtp`, `rtp`, `ice`, `turn`, `sctp`, `sdp`, `h2` là phần lõi mà `webrtc`, `http` và `fetch` dùng; ứng dụng thường không gọi trực tiếp.

## Ngữ nghĩa giá trị

Gán tạo bản sao độc lập về mặt ngữ nghĩa. Truyền nguyên một biến cục bộ vào tham số
`owned` sẽ move biến đó; `return` một biến cục bộ sở hữu cũng move biến đó.

## 17. Dict, định dạng chuỗi và kiểu generic

### Dict

`dict[K, V]` là bảng ánh xạ giữ thứ tự chèn. Literal dùng `{khóa: giá_trị, ...}`; `{}` cần suy
kiểu từ ngữ cảnh. Dấu ngoặc nhọn trong biểu thức không mở khối lệnh.

```dg
var scores = {"Lan": 10, "Minh": 8}
scores["Lan"] += 1
scores["Dung"] = 7
scores.insert("Minh", 9)
print(scores["Lan"])
print(scores.get("Minh"))
print(scores.contains("Dung"))
print(scores.remove("Lan"))
print(scores.keys())
print(scores.values())
```

Khóa chỉ được là kiểu nguyên, `bool`, `char` hoặc `str`; kiểu khác như `list` là lỗi kiểu. Dict có
value semantics: sao chép dict tạo giá trị độc lập; gán giá trị mới không làm thay đổi bản sao khác.
`d[k]` trả bản sao của giá trị, khóa không tồn tại gây panic `khóa không tồn tại: <khóa>`.
`d[k] = v` chèn hoặc thay giá trị; thay khóa đã có không đổi vị trí của khóa. `insert`, `remove` và
`clear` cần `inout`. `get(k)` trả `Option[V]`; `remove(k)` cũng trả `Option[V]` và giữ thứ tự các
khóa còn lại. `keys()` và `values()` trả list theo thứ tự chèn. `len()`, `is_empty()` và `contains(k)`
là thao tác đọc. In dict dùng dạng `{"a": 1, "b": 2}`; giá trị chuỗi bên trong composite được đặt
trong dấu nháy. `for k in d:` duyệt khóa theo thứ tự chèn và đóng băng dict trong vòng lặp.

### F-string có format spec và chuỗi nhiều dòng

`f"{expr:spec}"` chấp nhận `spec` dạng `[[fill]align][0][width][.precision][type]`. `align` là
`<` (trái), `>` (phải), `^` (giữa); `fill` là ký tự đệm tùy chọn. Cờ `0` đệm số bằng số 0 sau dấu
âm. `width` là độ rộng tối thiểu tính theo ký tự Unicode. `precision` chỉ dùng cho float, là số chữ
số sau dấu chấm; `type` chỉ dùng cho số nguyên: `x` (hex thường), `X` (hex hoa), `b` (nhị phân).
Spec không hợp kiểu là lỗi biên dịch. Mặc định số căn phải, kiểu khác căn trái.

```dg
print(f"|{7:>5}| {7:*^9} {-42:05}")
print(f"{3.14159:.2} {255:X} {-10:b}")
```

Chuỗi `"""..."""` giữ nguyên xuống dòng; thêm tiền tố `f` để nội suy trong chuỗi nhiều dòng:

```dg
let name = "An"
print(f"""Xin chào {name}
Tạm biệt {name}""")
```

Chuỗi thô `r"..."` và `r"""..."""` không xử lý escape (`\n` giữ nguyên hai ký tự); `r"..."` không chứa `"`, `r"""..."""` kết thúc ở `"""` đầu tiên. Không có `rf"..."`.

### Trait mặc định, impl generic và tham số kiểu tường minh

Method có thân trong `trait` là method mặc định. `impl Trait for Type` có thể bỏ qua method mặc định;
method được định nghĩa lại trong impl sẽ ghi đè thân mặc định. Method không có thân là bắt buộc và
mọi impl phải cung cấp method đó.

Impl cho kiểu generic khai báo các tham số kiểu bằng định danh trần:

```dg
struct Stack[T]:
    items: list[T]

impl Stack[T]:
    fn push(inout self, value: T):
        self.items.push(value)
```

Mọi định danh kiểu mới trong `impl Type[A, B]:` là tham số generic ngầm của impl, không có bound;
bound có thể khai báo trên method. Lời gọi hàm có thể chỉ rõ tham số kiểu bằng `name[T, ...](args)`,
ví dụ `pick[int](1, 2)`.

Trong thân generic, method được gọi trên `T` phải thuộc trait nằm trong bound của `T`; không suy
luận bound từ các kiểu cụ thể được truyền vào. Các phép `<`, `<=`, `>`, `>=` cần `Ord`; `==` và `!=`
cần `Eq` (`Ord` bao gồm `Eq`). Vi phạm được báo tại chỗ dùng trong thân generic; thêm bound tương
ứng vào `T`.

### Kiểu đệ quy

Struct hoặc enum không được chứa chính nó theo giá trị, trực tiếp hoặc gián tiếp qua struct, enum,
tuple hay `Option`; kiểu như vậy có kích thước vô hạn và lỗi được báo tại field/variant gây đệ quy.
`list` và `dict` ngắt đệ quy vì lưu phần tử gián tiếp. Đặt phần đệ quy trong `list[Node]` hoặc dùng
chỉ số/handle.
