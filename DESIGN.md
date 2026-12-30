# Dungeon compiler — thiết kế triển khai

Đặc tả gốc: `docs/Dungeon-dac-ta-va-yeu-cau.md`, `docs/dungeon-ai-harness/spec/*`. File này ghi các
quyết định triển khai mà đặc tả chưa nói. Mâu thuẫn giữa hai bên → theo đặc tả, sửa file này.

## Workspace

| Crate | Vai trò | API (cố định) |
| --- | --- | --- |
| `dg-ast` | Span, SourceMap, Diag (+render), AST | hợp đồng, không tự ý sửa |
| `dg-ir` | IR đơn hình hóa, kiểu ANF, ownership tường minh | hợp đồng, không tự ý sửa |
| `dg-parse` | lexer INDENT/DEDENT + parser đệ quy | `parse_file(file, src, &mut next_id)` |
| `dg-front` | resolve tên, kiểm tra kiểu, ownership, hạ xuống IR, nhúng `std/*.dg` | `compile(&mut sm, main_file, &target, c_headers)`, `compile_tests(..)`, `analyze(..)` |
| `dg-cgen` | IR → C11 + runtime C nhúng | `emit_c(&program) -> String` |
| `dg-cbind` | Zig do `zig translate-c` in ra → mã nguồn module binding `.dg` (giai đoạn 3) | `generate(zig, baseline, &opts) -> Binding` |
| `dg-fmt` | `dg fmt`: định dạng chuẩn, kiểm AST không đổi (giai đoạn 4) | `format(src) -> Result<String, String>` |
| `dg-opt` | tối ưu IR trước mọi backend release | `optimize(&mut program)` |
| `dg-clif` | IR → object bằng Cranelift, cho bản debug | `compile(&program, target)` |
| `dg-llvm` | IR → LLVM IR, cho `--release` | `compile(&program, target)` |
| `dg-jsgen` | IR → JavaScript | `emit_js(&program)` |
| `dg-link` | linker ELF và PE/COFF tự viết | `link_static(..)`, `link_pe(..)` |
| `dg-verify` | IR → câu hỏi SMT cho `dg verify` | `verify(..)` |
| `dg` | CLI + `toolchain.rs` (tải Zig ghim hash, gọi `zig cc`) | binary `dg` |

Cần sửa hợp đồng (`dg-ast`, `dg-ir`, chữ ký API)? Không tự sửa: ghi vào báo cáo cuối cho người điều phối.

## Phạm vi đã chốt

Làm: thụt lề, `fn`, `let`/`var`, `struct`, `enum` có dữ liệu, `match` đủ trường hợp (kiểm tra bằng
thuật toán usefulness), `if/elif/else`, biểu thức `a if cond else b`, `while`, `for x in list` / `for i in range(a, b)`, `break`,
`continue`, `pass`, f-string (kể cả lồng), tuple, `list[T]`, `dict[K, V]`, generic (đơn hình hóa), `trait` + `impl Trait for T` +
`impl T:`, trait có tham số kiểu, `Option`/`Result`/`?`, `inout`/`owned`, lỗi dùng sau move, `ref struct`, `-> ref T`,
`@unchecked`, `when os/arch`, `unsafe:`, closure thoát, `std.thread.scope` + `channel`, `async`/`await`,
FFI C (`import c`, `ptr[T]`, `@safe`), tràn số panic, kiểm tra biên, chuỗi thô `r"..."`/`r"""..."""`.

Chi tiết các giai đoạn sau (LSP, package, async/net, Cranelift/LLVM/JS/linker) nằm ở các mục tương ứng bên dưới.

## Ngữ nghĩa

**Giá trị (mutable value semantics, như Hylo/Swift).** Gán, khởi tạo field, đưa vào list, truyền
vào `owned` đều tạo bản sao độc lập về mặt ngữ nghĩa. Riêng:
- Truyền **biến cục bộ nguyên vẹn** (không phải field, không phải tham số mượn) vào tham số `owned`
  hoặc receiver `owned self` = **move**: biến gốc bị vô hiệu, dùng lại là lỗi biên dịch
  ("biến `x` đã bị move", note tại chỗ move, help "clone trước khi truyền, hoặc đổi tham số thành mượn").
  Gán lại `var` đã move thì dùng được lại. Move có điều kiện (một nhánh) → sau đó coi như đã move.
  Move trong vòng lặp một biến khai báo ngoài vòng lặp → lỗi.
- `return x` với x là biến cục bộ sở hữu = move (tối ưu, không quan sát được).
- Lần dùng cuối của một biến cục bộ hay tham số `owned` ở chỗ phải sao chép (`[x]`, `xs.push(x)`, `d[k] = x`, `S(f=x)`) = move, ở cả debug lẫn release
  và mọi backend (`dg_opt::move_last_uses`, chạy trên IR trước khi hạ `async`; tắt với `-g` để trình gỡ lỗi còn thấy giá trị).
  **Ngoài `unsafe:` có thể gây UB không? Không:** chỉ đổi `t = clone x` thành `t = x; x = 0` khi trên mọi đường đi sau đó không còn chỗ nào nhắc tới `x`
  hay tới một giá trị có thể đang mượn `x`; `Drop` của số 0 không làm gì, nên không huỷ đôi. Giữ nguyên bản sao khi kiểu có `Rc`, `Weak`, closure, kênh hay
  con trỏ (lúc huỷ nhìn thấy được), khi đã lấy con trỏ C vào `x`, hoặc khi một tham chiếu tới `x` đi vào nơi có thể cất nó (closure, thread, danh sách view).
- Còn lại (field, phần tử, tham số mượn) truyền vào `owned` → clone ngầm.
- Kiểu Copy: số, `bool`, `char`. Còn lại (str, list, struct, enum, tuple chứa non-Copy) không Copy.

**Tham số.** Mặc định = mượn đọc; không được gán/`inout` vào nó hay field của nó. `inout` = mượn sửa;
đối số phải là place gốc `var` / tham số `inout` / `inout self` (không phải `let`, không phải
temporary) — lỗi: "`x` khai báo bằng `let`, không truyền vào `inout` được", help "đổi thành `var x`".
Gán `self.x = ...` trong `fn f(self)` → lỗi, help "dùng `inout self`".

**Độc quyền (S1).** Trong một lời gọi (receiver tính là đối số 0): nếu đối số i có thao tác `inout`
lên gốc R hoặc move R (chính nó, hoặc trong biểu thức con), thì không đối số
j≠i nào được là place mượn non-Copy có gốc R hoặc cũng inout R. Đối số Copy được tính ra giá trị
trước nên không xung đột (`xs.push(xs.len())` hợp lệ).
Cùng luật cho mọi biểu thức giữ kết quả `-> ref` trong lúc tính phần còn lại: vế trái của phép hai ngôi, phần đứng trước `[i]`,
closure được gọi (`first(xs) + wipe(xs)` là lỗi). Place thường (`xs[0] + wipe(xs)`) được đọc lại sau, có kiểm biên, nên không cần.
**Đóng băng.** Trong thân `for x in <place gốc R>`, R bị đóng băng: mọi gán/`inout`/method
`inout self` lên R là lỗi. Trong nhánh `match <place gốc R>` có binding non-Copy, R bị đóng băng. `for`/`match` trên kết quả `-> ref` (kể cả `f(x).field`, `f(x)[i]`) đóng băng gốc của `x`. Kết quả của lời gọi `-> ref` (kể cả lồng nhau hay dạng method) là mượn gốc của đối số nguồn: dùng nó làm đối số mượn cạnh một `inout` cùng gốc (`g(first(v), v)`, `v.push_from(v.first())`) là lỗi như `g(v[0], v)`.

**ref struct.** Không được là kiểu field của struct/enum thường, không là phần tử `list`, không là
đối số generic. (Không cần phân tích lifetime vì runtime str là view có refcount.)

**Binding.** Binding trong `match`/`for`: kiểu Copy → bản sao; non-Copy → mượn (Ref) vào place
được match/duyệt (nếu là temporary thì temporary sống tới hết câu lệnh). Biến `let` không gán lại
được, `var` thì được. Không có biến chưa khởi tạo (`let x` bắt buộc có `=`).

**Trả về ngầm.** Hàm có `-> T`: câu lệnh cuối là biểu thức → được trả về; đệ quy vào nhánh `match`
và `if/else` ở cuối. Hàm có `-> T` mà có đường đi không trả về → lỗi.

**Kiểu & suy luận.** Unification cục bộ trong thân hàm (biến kiểu; biến số nguyên mặc định `int`,
số thực mặc định `float`). Không chuyển kiểu ngầm giữa các kiểu số; dùng `.to_int()`, `.to_u32()`,
`.to_float()`... Literal nguyên kiểm tra vừa kiểu. Generic: thân hàm được kiểm tra theo từng bản
đơn hình hóa (kiểu template C++); bound được kiểm tra lúc khởi tạo. Bound có sẵn: `Ord`
(số, char, str và `list`/tuple/`array` của chúng), `Eq` (mọi kiểu so sánh được). `==`/`!=` so sánh theo cấu trúc: số, bool, char,
str, `ptr`, và `list`, `dict` (không kể thứ tự), tuple, `array`, struct, enum khi mọi phần của nó so sánh được; `fn`, `Rc`, handle,
`ref struct`, union C thì không. `< <= > >=` cho số, char, str và theo thứ tự từ điển cho `list`/tuple/`array`. `NaN` khác chính nó ở mọi
độ sâu. Mỗi kiểu ghép sinh một hàm IR `T.==` chỉ nhận hai tham chiếu, không copy (`crates/dg-front/src/compare.rs`). `+` cho số và str (nối chuỗi). `and/or/not` chỉ cho bool.

**Enum & variant.** Variant gọi trần (`Heal(5)`, `Quit`, `None`) nếu tên duy nhất trong phạm vi;
trùng tên giữa nhiều enum → lỗi, help "ghi rõ `Enum.Variant`". Gọi có tên `Shape.Circle(1.0)` luôn
được. Trait và kiểu của module khác dùng được trong bound và `impl` (`T: shape.Shape`, `impl shape.Shape for shapes.Square`); method riêng
(`impl` không trait) chỉ thêm được ở module khai báo kiểu, và một trait chỉ được impl một lần cho một kiểu trong cả chương trình.
Trong mẫu, variant được tìm theo kiểu của giá trị trước, nên enum của module khác cũng viết trần được (`Str(s) =>` với `toml.Value`).
Mẫu `A(x) | B(x) => ...` khớp một trong các vế; mọi vế phải đặt cùng tên biến, cùng kiểu; lồng được ở mọi chỗ. Mẫu trong `let` và `for` phải luôn
khớp. Struct: `Player(name="Dung", hp=10)` hoặc theo vị trí; phải đủ mọi field, không trùng.
Gọi hàm cũng được dùng đối số có tên.

**`?`.** Trên `Option[T]` trong hàm trả `Option[_]`, trên `Result[T, E]` trong hàm trả `Result[_, E]`
(E phải trùng, không chuyển đổi). Trả lỗi lên trên sau khi drop mọi giá trị sống.

**Module.** `import std.fs` nạp `std/fs.dg` (nhúng `include_str!` trong dg-front); truy cập bằng
`fs.read_text`, kiểu `fs.Error`. Bên trong module, tên của chính module dùng trần. `import` khác
std nạp module của project hoặc của gói trong `[deps]` (xem "Gói Dungeon"); không thấy file → lỗi. `std/prelude.dg` luôn được nạp: `enum Option[T]: Some(T) None` và
`enum Result[T, E]: Ok(T) Err(E)` (thứ tự variant là hợp đồng với IR).
`@extern("sym")` + `fn` không thân chỉ được dùng trong std → `Func::extern_c`.
S7/S1: shim `@extern` tên `*_raw` hoặc `__*` (tin người gọi: biên `off`, NUL cuối `args`...) chỉ gọi được từ module std; mã người dùng gọi → lỗi biên dịch "hàm nội bộ của module std" (`FnDef::is_std_private`, `check.rs`), không có trong gợi ý của LSP/`dg doc`. `@extern` có tên công khai (`math.sin`, `io.write`, `time.now_ms`...) vẫn gọi được. Hàm `## @internal` thuần Dungeon chỉ ẩn khỏi tài liệu: chúng an toàn bộ nhớ nhờ kiểm tra của chính ngôn ngữ, không bị cấm. Runtime C/JS còn kiểm đối số (`dg_net_write`/`dg_tls_write` với `off`, `dg_proc_run` với `args` thiếu NUL) như lớp phòng thủ thứ hai.

`std/fs.dg`:
```dg
enum Error:
    NotFound(str)
    Io(str)

@extern("dg_fs_read_file")
fn read_file_raw(path: str, out: inout str, err: inout str) -> int   # 0 ok, 1 not found, 2 io

fn read_text(path: str) -> Result[str, Error]:
    var data = ""
    var msg = ""
    let code = read_file_raw(path, data, msg)
    if code == 0:
        return Ok(data)
    elif code == 1:
        return Err(NotFound(msg))
    return Err(Io(msg))
```
C runtime cài `int64_t dg_fs_read_file(dg_str path, dg_str* out, dg_str* err)` (str truyền theo
giá trị, mượn — không drop; `inout str` → `dg_str*`, callee drop giá trị cũ trước khi ghi).

**`when`.** Biểu thức chỉ gồm `os`, `arch`, literal chuỗi, `== != and or not`. Nhánh sai không được
kiểm tra kiểu. `os` ∈ linux/windows/macos/wasi/none, `arch` ∈ x86_64/aarch64/riscv64/wasm32.

## Hàm và method có sẵn (danh sách đóng — không thêm khi chưa cập nhật bảng này)

| Gọi | Kiểu | IR |
| --- | --- | --- |
| `print(a, b, ...)` | mọi kiểu, cách nhau 1 dấu cách, xuống dòng | Format + PrintStr |
| `panic(msg: str)` | → never | Builtin Panic |
| `range(n)`, `range(a, b)` | chỉ trong `for` | hạ thành vòng lặp |
| `s.len() s.at(i) s.slice(a,b) s.lines() s.split(sep) s.trim() s.parse_int() s.contains(x) s.starts_with(x) s.ends_with(x) s.chars()` | str | Builtin Str* |
| `s.strip_prefix(x) s.strip_suffix(x) -> Option[str]`, `s.count(x) -> int` | str | viết bằng Dungeon trong `std/prelude.dg` |
| `xs.len() xs.is_empty() xs.at(i) xs.push(x) xs.pop() xs.remove(i) xs.insert(i,x) xs.clear() xs.slice(a,b)` + `xs[i]`, `xs[i] = v` | list (`at` = clone phần tử, `slice` = bản sao `[a, b)`; `push/pop/remove/insert/clear` cần `inout`) | Builtin List* / Place::Index |
| `assert(cond)`, `assert(cond, msg: str)`, `assert_eq(a, b)` | giai đoạn 4, xem "dg test" | If + Panic(Format) |
| `random.secure_int(lo, hi) -> int`, `random.secure_bytes(n) -> list[u8]` (`import std.random`) | CSPRNG của OS (S17), `lo > hi` → panic | `@extern dg_random_secure_int` |
| `random.rng(seed) -> Rng`, `rng.next_int(lo, hi)`, `rng.next_float()` (inout) | splitmix64 tất định, không an toàn mật mã | `@extern dg_rng_int/dg_rng_float` |
| `crypto.constant_time_eq(a: str, b: str) -> bool` (`import std.crypto`) | so sánh hằng thời gian (S17) | `@extern dg_crypto_constant_time_eq` |
| `io.read_line() io.read_all() io.write(s) io.eprint(s) io.flush()`, `os.args() os.env(n) os.exit(c) os.name() os.arch() os.pid() os.temp_dir()`, `fs.read_text/write_text/append_text/read_bytes/write_bytes/append_bytes/stat/exists/is_dir/is_link/real_path/list_dir/entries/walk/glob/create_dir_all/remove/remove_all/rename`, `path.join/parent/file_name/extension/with_extension/is_absolute`, `time.now_ms() unix_ms() sleep_ms(n)` (`import std.io` ...), `os.exe_path()`, `process.run/run_timeout/run_with/start` (`import std.process`) | xem "std.io / os / fs / path / time" và "std.process" | `@extern dg_io_* dg_os_* dg_fs_* dg_time_*` (path: thuần Dungeon) |
| `x.to_int() to_i8..to_i64 to_u8..to_u64 to_float() to_f32() to_char()` | chuyển kiểu số có kiểm tra | Cast |
| `x.wrapping_add(y) wrapping_sub wrapping_mul` | số nguyên | Bin Wrap* |
| `x.abs()`, `f.sqrt()` | số | IntAbs / FloatAbs / FloatSqrt |
| `c.is_digit() c.is_alpha() c.is_space() c.to_int()` | char | Char* / Cast |
| `null_ptr()`, `null_ptr[T]()` | → `ptr[T]` (giai đoạn 3) | `Rvalue::Zero(Ptr)` |
| `null_cfn()` | → `cfn(..)`, chữ ký suy từ ngữ cảnh; chỉ gọi được trong `unsafe:` như mọi `cfn` | `Rvalue::Zero(CFn)` |
| `p.is_null()`; unsafe: `p.read() p.write(v) p.offset(n: int) p.to_str()` (`to_str` chỉ `ptr[u8]`) | `ptr[T]` | Builtin Ptr* |
| `xs.as_ptr()` (unsafe) | `list[T]`, T số/bool/`ptr`/struct C | Builtin ListAsPtr |
| `s.replace(old, new) s.to_upper() s.to_lower() s.find(x) -> Option[int] s.repeat(n) s.split_whitespace() s.parse_float() -> Option[float] s.pad_left(width, fill: char) s.pad_right(width, fill: char)`, `xs.join(sep)` (`list[str]`) | str / list[str] | viết bằng Dungeon trong `std/prelude.dg` (`__str_<m>`, `__list_<m>`; `check.rs` `method_call` gọi chúng khi không có builtin cùng tên) + `@extern dg_sx_find/dg_str_case/dg_str_parse_float`. `find` trả chỉ số byte (`""` → `Some(0)`); `replace` với `old == ""` trả nguyên chuỗi; `to_upper/to_lower`, `is_alpha` theo bảng Unicode 17 đầy đủ, ánh xạ 1-1 (không có `ß`→`SS`); bảng trong `dg_rt.h` và `rt.js` sinh bằng `scripts/gen_unicode.py <thư mục UCD>`; `parse_float` chỉ nhận dạng thập phân (`1`, `-2.5`, `.5`, `1e3`), không khoảng trắng/`inf`/hex; `pad_*` đếm theo ký tự Unicode, không cắt |
| `xs.sort()` (`T: Ord`, ổn định, `inout`), `xs.sort_by(fn(a, b) -> int)` (ổn định: `< 0` = a trước b, `inout`), `xs.reverse()` (`inout`), `xs.extend(other)` (`inout`), `xs.contains(x)` / `xs.index_of(x) -> Option[int]` (`T: Eq`), `xs.map(fn(T) -> U)`, `xs.filter(fn(T) -> bool)`, `xs.reduce(init, fn(acc, T) -> acc)`, `xs.any(f)`, `xs.all(f)` | list | như trên (`__list_<m>`, generic + `fn` không thoát); merge sort tạo list mới rồi gán lại nên bản sao khác không bị ảnh hưởng |
| `math.sin cos tan atan2 exp ln log10 pow floor ceil round` (float → float; `round` làm tròn xa 0), `math.min/max/clamp` (`T: Ord`; `clamp` với `lo > hi` panic), `math.gcd(a, b: int)` (≥ 0, `abs` kiểm tra tràn), `math.PI`, `math.E` (`import std.math`) | số | `std/math.dg`; `@extern dg_math_*` (C: `<math.h>`, JS: `Math`) |

## Biểu diễn runtime (dg-cgen)

- `int`=int64_t, iN/uN tương ứng, `float`=double, f32=float, bool, char=uint32_t.
- `str`: `{const char* ptr; int64_t len; int64_t* rc}`; literal có `rc == NULL` (không giải phóng);
  slice/trim/split chia sẻ buffer (rc++) — đó là "view không copy" của ref struct.
- `list[T]`: `{T* data; int64_t len; int64_t cap}`; clone = sao chép sâu.
- Enum: `{uint32_t tag; union {...} u;}`. Giá trị toàn 0 luôn hợp lệ và Drop bỏ qua.
- Hàm trả Unit/Never → `void` (Never thêm `_Noreturn`). Ref(T) → `T*`.
- Panic: in `panic: <msg>` ra stderr, thoát mã 101. Tràn ngăn xếp (đệ quy vô hạn) cũng thành panic `tràn ngăn xếp (đệ quy quá sâu)` + 101, không unwind (Windows: vectored exception handler; POSIX: sigaltstack; JS: RangeError). Thông báo: "tràn số nguyên", "chia cho 0",
  "chỉ số ngoài phạm vi: <i> (độ dài <n>)", "chuyển kiểu không vừa", "unreachable".
- Windows: `SetConsoleOutputCP(65001)` lúc khởi động để in UTF-8.
- Output không nhúng thời gian/đường dẫn (N3).

## Build (dg)

- Chỉ dùng `zig cc` trong `~/.dg/toolchain/zig-<ver>/`, tự tải lần đầu, kiểm SHA-256 ghim cứng
  (N4, S10). Không bao giờ dùng gcc/clang/cc/CC/CFLAGS của máy (N2). Mọi `Command::new`,
  `env::var`, truy cập mạng chỉ nằm trong `crates/dg/src/toolchain.rs`; lệnh con chạy `env_clear()`.
- Debug (`run`, `build`): `-O0`; release: `-O3`. Luôn `-std=c11 -fno-strict-aliasing -fwrapv`.
  Target mặc định = host. `--target` ánh xạ sang triple zig (linux-x64 → x86_64-linux-musl, ...).
- File thực thi zig cũng có SHA-256 ghim trong `toolchain.rs` (N4), kiểm trước khi dùng. Khớp thì ghi kích thước + mtime
  vào `.dg-exe-ok` cạnh nó; chỉ băm lại khi hai giá trị đó đổi (băm ~190 MB mất 0,5–0,9 s). Mục đích là phát hiện file
  hỏng hoặc bị thay sau khi cài; không chống được kẻ có quyền ghi vào `~/.dg` và giả cả dấu đó. `lib/` của zig không được kiểm.

## Hoàn thiện giai đoạn 1+2 (02/12/2026)

**dict[K, V].** Literal `{k: v, ...}` (kiểu Python; `{` không bao giờ mở khối lệnh), rỗng `{}` (kiểu
suy từ ngữ cảnh). Khóa chỉ được là kiểu nguyên, `bool`, `char`, `str` — khác → lỗi "kiểu khóa của
dict phải là số nguyên, bool, char hoặc str". Giá trị ngữ nghĩa như list (gán = bản sao). Giữ **thứ tự
chèn** (output tái lập). `d[k]` đọc = bản sao, khóa vắng → panic "khóa không tồn tại: <k>";
`d[k] = v` chèn hoặc thay; `d[k] op= v` = **một** lần tra băm (và `if d.contains(k): ... d[k] ...` được dg-opt gộp thành một lần: xem mục dg-opt cuối tệp): IR `DictRef(&dict, key) -> &V` (con trỏ tới ô giá trị, khóa vắng panic như `DictAt`; C `dg_dref_K`, JS `d_ref`) rồi tính tại chỗ qua `Deref` (kiểm tra tràn như `x op= v`). `for k in d:` duyệt khóa theo thứ tự chèn
(dict bị đóng băng trong vòng lặp như list). Hiển thị `{"a": 1, "b": 2}`.
Method (thêm vào bảng đóng): `d.len() d.is_empty() d.get(k) -> Option[V] d.contains(k) d.insert(k, v)
d.remove(k) -> Option[V] d.keys() -> list[K] d.values() -> list[V] d.clear()` (insert/remove/clear cần inout).

**f-string có định dạng.** `{expr:spec}`, spec = `[[fill]align][0][width][.precision][type]`, align `<`
`>` `^`, `0` = đệm số 0 (số), precision chỉ cho float (số chữ số sau dấu chấm), type `x` `X` `b` chỉ
cho số nguyên (hex/nhị phân). Spec sai kiểu → lỗi biên dịch. Mặc định: số căn phải, còn lại căn trái.
Trong `{...}` được dùng literal chuỗi bằng dấu nháy còn lại hoặc cùng loại nháy (như Python 3.12).

**Chuỗi nhiều dòng.** `"""..."""` (cũng `f"""..."""`), escape như chuỗi thường, xuống dòng giữ nguyên.

**Chuỗi thô.** `r"..."` (một dòng, không chứa `"`) và `r"""..."""` (nhiều dòng): không xử lý escape, `\` là ký tự thường. `r"""` giữ xuống dòng như `"""` (CRLF thành `\n`) và kết thúc ở `"""` đầu tiên. `r` phải dính liền `"`; `r` đứng riêng vẫn là định danh. `rf"..."`/`fr"..."` báo lỗi (chưa hỗ trợ). Giá trị là `str` thường nên backend không đổi.

**Trait.** Method có thân trong `trait` là method mặc định; `impl Trait for T` thiếu method đó thì
dùng thân mặc định (kiểm tra theo từng T, `self` có kiểu T).
**impl cho kiểu generic.** `impl Stack[T]:` / `impl Show for Pair[A, B]:` — mỗi đối số kiểu là
định danh trần không phải kiểu đã biết thì là tham số generic ngầm của impl (không có bound;
bound đặt ở method: `fn f[U: Ord](...)`). Method được đơn hình hóa theo từng instance.
**Tham số kiểu tường minh.** Dạng gọi hàm `name[T, ...](args)`, ví dụ `max[int](a, b)`; parser cho ra Call(Index(...)), frontend đọc phần chỉ số như kiểu.
**Bound được kiểm tra trong thân generic.** Trong thân hàm generic, giá trị kiểu T chỉ được gọi method
của các trait trong bound của T; `< <= > >=` cần `Ord`, `== !=` cần `Eq` (Ord bao gồm Eq).
Vi phạm → lỗi tại chỗ dùng, help "thêm bound `T: Ord`" — báo một lần cho hàm generic, không theo instance.
**Kiểu đệ quy.** Struct/enum chứa chính nó theo giá trị (trực tiếp hoặc qua struct/enum/tuple/Option
khác, không qua `list`/`dict`) → lỗi "kiểu `Node` chứa chính nó, kích thước vô hạn",
help "đặt phần đệ quy trong `list[Node]` hoặc dùng chỉ số". (S1)

## Giai đoạn 3 — FFI C (hợp đồng, 02/12/2026)

Phạm vi: F6 `import c "x.h"` tự sinh binding, F7 `[c-deps]` build từ mã nguồn bằng `zig cc` cho đúng
target, S7 hàm C mặc định unsafe + `@safe`, S8 `ptr[T]` chỉ dereference trong `unsafe:`, S10 hash
trong `dg.lock`, S11 cách build C deps là dữ liệu (không script). Mốc: game nhỏ dùng raylib.
Không làm: `import rust/py`, callback (con trỏ hàm), varargs, union, bitfield, mảng cố định trong
struct, `git = ...` trong `[c-deps]` (chỉ `url` + `path`), đếm khối unsafe (S6, giai đoạn 4).

### Luồng

```
import c "raylib.h"  ──(dg-front gọi callback CHeaders)──▶ dg CLI / toolchain.rs
   zig translate-c -target <triple> -I<dirs> -D<defs> <wrapper.h>   (+ lần nữa với header rỗng = baseline)
   ──▶ dg_cbind::generate(zig_src, baseline, opts) ──▶ mã nguồn .dg của module binding
   ──▶ dg-front parse như module std, tên file ảo `<c>/raylib.h.dg`
```

`wrapper.h` = một dòng `#include "raylib.h"` đặt trong thư mục cache. Thư mục include: thư mục của
file `.dg` chính (chạy một file) hoặc gốc project (có `dg.toml`), cộng `include` của mọi c-dep.
Header hệ thống (`math.h`, `stdlib.h`) lấy từ libc của zig, không cần c-dep.

### Định dạng module binding (dg-cbind sinh, dg-front đọc)

```dg
# binding sinh tự động từ "raylib.h" bởi zig translate-c 0.17.1 — không sửa tay

@c_type("Color")
struct Color:
    r: u8
    g: u8
    b: u8
    a: u8

@c_type("Mesh")
@c_partial                 # có field không ánh xạ được (mảng, con trỏ hàm...) → bị bỏ, không tạo được từ Dungeon
struct Mesh:
    vertexCount: i32

@c_type("struct sqlite3")  # opaque: không field, không thân, chỉ dùng sau ptr[...]
struct sqlite3

@extern("InitWindow")
fn InitWindow(width: i32, height: i32, title: str)

@extern("UpdateCamera")
fn UpdateCamera(camera: inout Camera3D, mode: i32)

@extern("GetMonitorName")
fn GetMonitorName(monitor: i32) -> ptr[u8]

const KEY_RIGHT: i32 = 262
const RAYWHITE: Color = Color(r=245, g=245, b=245, a=255)
const PI_F: f32 = 3.14159
const RAYLIB_VERSION: str = "5.5"
```

Quy tắc sinh (đầu vào là Zig do translate-c in ra):
- Kiểu số: `c_char`→`u8`, `c_short`/`c_ushort`→`i16`/`u16`, `c_int`/`c_uint`→`i32`/`u32`,
  `c_long`/`c_ulong`→`i32`/`u32` hoặc `i64`/`u64` theo `opts.c_long_bits`, `c_longlong`/`c_ulonglong`
  →`i64`/`u64`, `usize`/`isize`→`u64`/`i64` (hoặc 32 theo `opts.ptr_bits`), `u8..u64`/`i8..i64` giữ nguyên,
  `f32`, `f64`→`float`, `bool`. Typedef alias (`pub const KeyboardKey = c_uint;`, `pub const Color =
  struct_Color;`) được thay thẳng; Dungeon không có alias kiểu.
- Con trỏ (`[*c]T`, `?*T`, cả bản `const`): tham số `[*c]const u8` → `str` (backend tạo bản sao kết thúc
  NUL); tham số `[*c]T` không const với T là struct C có field → `inout T`; còn lại → `ptr[T]`
  (`anyopaque` → `ptr[u8]`, con trỏ tới struct opaque → `ptr[sqlite3]`, `[*c][*c]T` → `ptr[ptr[T]]`).
  Kiểu trả về con trỏ luôn → `ptr[T]` (kể cả `const char*` → `ptr[u8]`, đọc bằng `p.to_str()`).
- Tên struct: dùng tên typedef nếu có (`Color`), không thì bỏ tiền tố `struct_` (`struct_sqlite3` →
  `sqlite3`, `@c_type("struct sqlite3")`). `@c_type` luôn là cách viết hợp lệ trong C.
- Hằng: `pub const X: c_int = 65;` (giá trị enum), `pub const X = @as(T, lit);`, chuỗi, và
  `zeroInit(CLITERAL(Color), .{ a, b, c, d })` / `.{ .r = .. }` → struct literal có tên field.
  Số âm giữ dấu. Hằng không rõ kiểu (`@as` thiếu) → `i32`/`float` theo dạng literal.
- Con trỏ tới mảng ở tham số và kết quả (`[*c][4]c_int`, từ `int m[3][4]`) → con trỏ tới phần tử (`ptr[i32]`): cùng địa chỉ, các phần tử liền nhau.
  Tham số `volatile T*` → `ptr[T]`, vì chỉ đưa con trỏ cho C; `volatile` ở kết quả và kiểu `_Atomic` thì không nhập.
- Biến toàn cục `extern T x;` → `@extern("&x") fn x() -> ptr[T]`; backend C sinh `&x`. **Ngoài `unsafe:` có gây UB không? Không**: gọi `x()` là gọi hàm C nên
  phải trong `unsafe:`, đọc ghi qua `ptr` cũng vậy, và `ptr` không phải `Send`.
- Tên trùng từ khóa → thêm `_` (`match` → `match_`), như tên tham số.
- **Hỏi lại trình dịch C** (`Binding::questions` → `Opts::answers`): zig làm mất `volatile` của biến và field, không cho biết căn lề, và không tính được một số macro.
  `cdeps::binding` dịch header lần nữa kèm các `enum { dg_ask_... = ... }` rồi sinh lại binding. Mọi struct có thân đều bị hỏi căn lề, vì
  `typedef struct {..} T __attribute__((aligned(64)))` không để lại dấu vết gì. Không có câu trả lời thì chọn phía an toàn: biến không nhập, struct chỉ dùng sau `ptr`.
- Struct cần căn lề trên 16 byte là opaque: `list`, `Arc`, closure cấp phát bằng `malloc`, chỉ bảo đảm 16, nên giữ nó theo giá trị là UB. Struct packed và struct
  có bitfield giữ được theo giá trị nhưng không có field: mượn `inout` một field lệch căn lề là UB. Struct có field `const` cũng chỉ dùng sau `ptr`, vì C không cho gán nó.
- **Hàm đọc ghi tự sinh** (`access.rs`) cho thứ không thành field được: bitfield, field packed hoặc `_Alignas`, thành viên của struct/union ẩn danh, field trùng từ khóa, field của
  struct chỉ dùng sau `ptr`, biến và field `volatile`. Binding khai báo `@extern("get:.a") fn Bits_get_a(s: Bits) -> u32`, `@extern("bits:.a") fn Bits_set_a(s: inout Bits, value: u32)`,
  `@extern("set:.a")` cho field thường, `@extern("get:x")`/`@extern("set:x")` cho biến, `@extern("zero:") fn Bits_zero() -> Bits`; backend C sinh thẳng `s->a`, `s->a = v`
  (`c_access` trong dg-cgen), nên trình biên dịch C lo dịch bit, căn lề và nghĩa volatile. Field mảng nhận thêm chỉ số. Tên hàm trùng tên trong header thì không sinh và báo lý do.
  - Field của struct mà zig giấu (`opaque {}`) lấy từ `clang -fdump-record-layouts-complete` (`Binding::layouts` → `Opts::layouts`), kiểu và `const` thì hỏi như trên.
  - **Ngoài `unsafe:` có gây UB không? Không**: chúng là hàm C (`c_abi`) nên chỉ gọi được trong `unsafe:`. Trong `unsafe:` vẫn kiểm biên chỉ số và kiểm giá trị vừa bitfield
    (thử trên một bản tạm trước khi ghi), sai thì panic ở cả debug lẫn release. Con trỏ sai vẫn là trách nhiệm của khối `unsafe:`.
- Tham số `T*` của hàm C (`inout T`) nhận cả `ptr[T]`, để đưa lại cho C con trỏ mà C đã trả về. Chỉ áp dụng cho hàm C, tức là chỉ trong `unsafe:`.
- `str` có byte 0 truyền cho `const char*`: C dừng ở byte 0 nên chỉ thấy phần trước nó (đường dẫn `"a.txt\0.png"` thành `"a.txt"`), vì vậy lời gọi panic trước khi sao chuỗi.
  Ngoại lệ: sau chuỗi (hoặc sau các chuỗi liền nhau) là tham số `size_t`, như `strncmp(a, b, n)`; khi đó C nhận độ dài và thấy đủ. Độ dài kiểu `int` không được miễn vì
  không phân biệt được với cờ (`open(path, flags)`): truyền `ptr[u8]`, kiểu mà `const char*` cũng nhận.
  - **Ngoài `unsafe:` có gây UB không? Không**: phép kiểm chỉ đọc `len` byte của `str`; `ptr[u8]` chỉ đưa được vào hàm C, mà hàm C chỉ gọi được trong `unsafe:`.
    Test: `tests/panic/c3_text_with_nul.dg`, `tests/run/c3_binary_text.dg`, `tests/fail/c3_byte_pointer_type.dg`.
- Struct/union không tên làm kiểu của một field có tên → struct tên `<Struct>_<field>`, `@c_type("__typeof__(((Event*)0)->data)")`; đọc field của union vẫn phải trong `unsafe:`.
- Bỏ qua (ghi vào `skipped` kèm nguyên nhân và cách làm, `cause.rs`): tên bắt đầu bằng `_`, tên có trong baseline, tên trùng nhau, hàm có kiểu không ánh xạ được,
  hàm `inline` không `static`, macro hàm. Struct có field không ánh xạ được → giữ field ánh xạ được + `@c_partial`, ghi `Struct.field` vào `skipped`; field tên trùng
  từ khóa cũng vậy. Khai báo lồng trong struct (`pub const X = __root.X;`) bỏ qua. `dg-front` nhận `CBinding { source, skipped }` nên lỗi tại chỗ dùng nói được
  nguyên nhân; `dg build|check|verify` in một dòng ghi chú cho header của project.
- Thứ tự output: struct (theo thứ tự xuất hiện), rồi hàm, rồi const. Kết quả tất định (cùng đầu vào
  → cùng byte).

### Ngôn ngữ (dg-front)

- `import c "x.h"` (alias tùy chọn): gọi callback một lần cho mỗi header khác nhau, parse kết quả
  thành module có quyền binding (được dùng `@extern`, `@c_type`, `@c_partial`, `const`, `struct X`
  không thân). Không alias: mọi tên của binding dùng trần trong module import (item cùng tên khai báo
  tại chỗ được ưu tiên). Có alias `as rl`: `rl.InitWindow`, `rl.Color(...)`, `rl.KEY_RIGHT`.
  Callback `None` hoặc trả `Err(msg)` → lỗi tại import kèm msg. `Program.c_headers` theo thứ tự import.
- `const` chỉ hợp lệ trong binding/std (code thường → lỗi "chưa hỗ trợ"); dùng như giá trị, được
  thay bằng biểu thức tại mỗi chỗ dùng (không có biến toàn cục trong IR).
- Struct C (`@c_type`) là kiểu Copy (POD): không move, không clone. Tạo bằng `Color(r=.., ...)` (đủ field,
  như struct thường) trừ `@c_partial`/opaque (lỗi "struct C `X` không tạo được từ Dungeon"). Đọc/ghi
  field như struct thường. Opaque chỉ được nằm trong `ptr[...]`.
- `ptr[T]`: kiểu Copy, T là số/bool/`ptr`/struct C. Method: `p.is_null() -> bool` (an toàn);
  `p.read() -> T`, `p.write(v)`, `p.offset(n: int) -> ptr[T]`, `p.to_str() -> str` (chỉ `ptr[u8]`) —
  unsafe. `null_ptr() -> ptr[T]` (T suy từ ngữ cảnh hoặc `null_ptr[i32]()`), an toàn.
  `null_cfn()` và `==`/`!=` trên `cfn(..)` cũng an toàn: chỉ tạo và so địa chỉ, không gọi. **Ngoài `unsafe:` có gây UB được
  không? Không**: gọi một `cfn` (kể cả null) vẫn chỉ được trong `unsafe:`.
  `xs.as_ptr() -> ptr[T]` trên `list[T]` (T số/bool/struct C), unsafe. Hiển thị `ptr(0x1a2b)`/`ptr(null)`.
- Truyền đối số cho hàm C: số nguyên literal nhận kiểu tham số như hàm thường; `int` biến phải ép
  `x.to_i32()`. `str` vào tham số `str` của hàm C bình thường (backend lo NUL).
- **S7/S8 — thao tác unsafe:** gọi hàm của binding C; `read`/`write`/`offset`/`to_str`/`as_ptr`; gọi một
  hàm *unsafe của người dùng*. Hàm của người dùng là unsafe khi thân có khối `unsafe:` mà hàm không có
  `@safe` (main không bị ảnh hưởng vì không ai gọi). Thao tác unsafe ngoài `unsafe:` → lỗi, thông báo cố định:
  - ``gọi hàm C `InitWindow` phải nằm trong khối `unsafe:` `` — help ``bọc lời gọi trong `unsafe:` bên trong một hàm `@safe` ``
  - ``thao tác `read` trên con trỏ phải nằm trong khối `unsafe:` `` (tương tự `write`, `offset`, `to_str`, `as_ptr`)
  - ``hàm `f` dùng `unsafe:` mà không có `@safe` nên chỉ gọi được trong `unsafe:` `` — help
    ``thêm `@safe` trước `fn f` nếu hàm đã tự kiểm tra mọi điều kiện an toàn``
  `@safe` trên hàm không có `unsafe:` → cảnh báo ``"`@safe` thừa: hàm không có khối `unsafe:`"``.
- LSP: `analyze` nhận cùng callback (translate-c chỉ đọc header, không chạy code — S15 vẫn giữ).
- Chi tiết triển khai (02/12/2026): `import c` lồng trong `when` chỉ nạp khi điều kiện đúng. Callback
  lỗi → ``không nạp được header C "x.h": <msg>`` và dừng (không báo lỗi dây chuyền). Hàm C chỉ được
  hạ xuống IR khi có chỗ gọi; tên IR của hàm/struct C là tên C trần. Thứ tự tra tên trần: item của
  module → prelude → binding không alias. Giá trị `const`: literal (số nguyên cũng hợp lệ cho kiểu
  float), số âm, struct literal của struct C (đối số có tên hoặc theo vị trí). Opaque = `@c_type` không
  thân và không `@c_partial`; không `read`/`write`/`offset` qua `ptr[opaque]`. `struct X` không thân
  trong code thường → "struct `X` thiếu thân"; `@c_type`/`@c_partial` → "chỉ dùng trong binding C".

### Backend (dg-cgen + validate)

- Sau `#include` runtime: `#include "<h>"` cho mỗi `c_headers` (một lần).
- TypeDef có `c_name`: `typedef <c_name> dg_t<N>;` (hoặc tương đương theo quy ước tên hiện có), không
  sinh định nghĩa; field truy cập bằng tên C; clone = copy, drop = không làm gì, zero = `{0}`; hiển thị
  như struct (`Color(r=245, ...)`); opaque không bao giờ được hiển thị trực tiếp.
- `Ty::Ptr(T)` → `<cty(T)>*`; hiển thị `ptr(0x..)`/`ptr(null)` (tự in hex, không dùng `%p` vì khác nhau giữa libc).
- `Func.c_abi`: gọi thẳng symbol theo prototype của header; đối số `Str` → bản sao kết thúc NUL
  (malloc, copy, NUL) và giải phóng ngay sau lời gọi (đếm trong chế độ kiểm rò `DG_ALLOC_CHECK`);
  `Ref(struct C)` → con trỏ. Không khai báo lại prototype.
- Builtin `Ptr*`: `PtrRead`/`PtrWrite` panic "con trỏ null" nếu null; `PtrToStr` copy đến NUL (null → "").

### Toolchain + CLI (crates/dg, chỉ `toolchain.rs` chạm host)

`dg.toml` (đọc bằng crate `toml`, thay parser dòng cũ):
```toml
[package]
name = "raylib_game"
version = "0.1.0"

[c-deps.raylib]
url = "https://github.com/raysan5/raylib/archive/refs/tags/5.5.tar.gz"   # https bắt buộc; .tar.gz/.tgz/.zip
sha256 = "…"            # tùy chọn; có thì phải khớp. Không có → lấy từ dg.lock; chưa có lock → ghi lock (TOFU, cảnh báo)
include = ["src"]       # tương đối trong mã nguồn (sau khi bỏ thư mục gốc duy nhất của file nén)
sources = ["src/rcore.c", "src/rshapes.c"]
defines = ["PLATFORM_DESKTOP"]   # chỉ NAME hoặc NAME=VALUE; không có cflags tự do (S11)

[c-deps.raylib.windows]          # bảng theo os (linux/windows/macos/wasi), cộng thêm vào phần chung
sources = ["src/rglfw.c"]
libs = ["opengl32", "gdi32", "winmm"]   # chỉ tên → -l<name>

[c-deps.mylib]
path = "csrc"           # mã nguồn cục bộ, tương đối với gốc project, không cần hash
include = ["."]
sources = ["mylib.c"]
```
- `dg.lock` (dg sinh, TOML): `[c-deps.<name>]` với `url`, `sha256`. Sai hash → dừng build (S10).
- Tải qua https (`ureq`), kiểm SHA-256 **trước** khi giải nén, giải nén vào `~/.dg/cache/src/<sha256>/`
  (bỏ thư mục gốc duy nhất). Mọi đường dẫn trong file nén phải nằm trong thư mục đích (chặn `..` và
  đường dẫn tuyệt đối); `path`/`include`/`sources` không được thoát khỏi gốc của nó.
- Build: mỗi source → `zig cc -c -O0|-O2 -target T -I.. -D.. -s` (cwd-relative, `env_clear`), cache
  object theo hash(zig version, target, release, hash mã nguồn, defines, include, tên file); biên dịch
  song song (`std::thread::scope`). Link: `main.c` + mọi object + `-l<libs>`, kèm `-I` các include để
  `#include "raylib.h"` trong main.c tìm thấy.
- **WebAssembly (`wasm32-wasi`)**: executor async chạy trên một thread duy nhất. Khóa và biến điều kiện của runtime là hàm rỗng, `task.blocking` chạy việc ngay tại
  chỗ (các task khác đợi), `task.on_threads` chạy các thân xen kẽ, `os.stop_signal()` không bao giờ báo; chỉ còn đợi tín hiệu dừng thì báo "bế tắc". `std.net`/`std.http` trả lỗi, `std.thread` bị từ chối lúc
  biên dịch. CI chạy `tests/run` trên wasm bằng `node` (`DG_TEST_WASM=1 bash tests/run_all.sh`, `tests/wasi.js`).
- **Nguồn C++** (`.cpp`, `.cc`, `.cxx` trong `sources`): biên dịch bằng `zig c++`, tự link libc++ của zig, luôn dùng đường link của zig. Dungeon chỉ thấy
  header C, nên người dùng viết lớp bọc `extern "C"` (mẫu: `tests/ffi/05_cpp`). Ngoài `unsafe:` có thể gây UB không? Không: mọi hàm bọc vẫn là hàm C nên chỉ gọi
  được trong `unsafe:`. Ngoại lệ C++ không được đi qua ranh giới C: khai báo hàm bọc `noexcept` và bắt ngoại lệ bên trong; sót ngoại lệ thì `noexcept` làm
  chương trình dừng ngay thay vì đi xuyên qua khung hàm Dungeon. Đích wasm32: libc++ của zig không có ngoại lệ, nên file dùng `throw`/`try` bị từ chối lúc biên dịch. `dg` không tự kiểm việc này. Struct bọc `ptr[..]` chép được như mọi giá trị, nên bản chép sau khi
  giải phóng là con trỏ treo: hàm `@safe` bọc nó chịu trách nhiệm.
- **Nguồn C++ đọc thẳng** (`import cpp "x.hpp" as x`, `crates/dg-cbind/src/cpp.rs`, `crates/dg/src/cpp.rs`): không cần viết hàm bọc tay cho các kiểu được hỗ trợ.
  Đường đi: `zig c++ -Xclang -ast-dump=json` đọc header (`zig c++ -E -H` cho biết clang thật sự mở những header nào; header hệ thống trong số đó, như `<string>`, được nạp trước bằng một PCH) → bộ sinh (`dg-cbind`) → ba thứ: header C (`x.hpp.dg.h`),
  `wrapper.cpp` và mã Dungeon. Mỗi hàm C++ có một hàm `extern "C"` trong `wrapper.cpp`, bọc trong `try`/`catch`; ngoại lệ `std::exception` thành `Err(what())`, ngoại lệ khác thành
  `Err("ngoại lệ C++ không rõ kiểu")`. Hàm khai báo `noexcept` và `T_delete` không có `Result`: nếu vẫn có ngoại lệ thì in `panic: ...` và thoát mã 101. Đích wasm32 biên dịch với
  `-fno-exceptions`, không có `try`. Chỉ hàm mà chương trình dùng mới được biên dịch (mỗi hàm bọc nằm trong `#if` theo `-D<ký hiệu>_used`, đối tượng được cache theo tập hàm và debug/release).
  Header được đọc một lần rồi cache ở `~/.dg/cache/cpp/<khóa>` (khóa gồm phiên bản `dg` và zig, đích, tên header, cờ include và `defines`; cache chỉ được dùng khi mọi header mà clang đã mở còn nguyên nội dung và không có header mới nào chen vào đường tìm; header lỗi cũng được nhớ);
  lần đầu đọc một header chậm hơn các lần sau. Sau khi sinh, `wrapper.cpp` được biên dịch thử cả bộ (`-DDGCPP_ALL`); hàm nào clang từ chối thì bị bỏ khỏi binding kèm lý do, struct nào lệch layout (`#pragma pack`, `alignas`) thì thành lớp qua con trỏ,
  rồi sinh lại. Mã của hàm vẫn do `sources` của `[c-deps]` cung cấp; `libc++` tự được thêm vào link. Kiểu, tên và giới hạn: `docs/dungeon-ai-harness/spec/language-reference.md` mục "Import C++".
  Ngoài `unsafe:` có thể gây UB không? **Không.** Mọi hàm sinh ra có thân `unsafe:` mà không có `@safe`, nên trình biên dịch chỉ cho gọi trong `unsafe:`; kiểu trả về
  `ptr[T]` cũng chỉ dereference được trong `unsafe:`. Wrapper tự chặn các lỗi mà nó thấy được: con trỏ null cho tham số tham chiếu (`Err`), chuỗi C++ trả về có byte 0 (`Err`), `str` truyền vào có byte 0 (panic, vì C++ sẽ cắt cụt nó), struct bị lệch layout (`static_assert`
  lúc biên dịch), giá trị `enum` ngoài phạm vi kiểu cho phép (`Err`), ngoại lệ không đi qua ranh giới C. Phần người viết `@safe` còn phải bảo đảm, `dg` không kiểm được:
  - **Đời sống của đối tượng**: `T_new_*` và hàm trả lớp theo giá trị hay `std::unique_ptr` cấp phát bằng `new`; ai gọi `T_delete` đúng một lần là việc của chương trình.
    Con trỏ do hàm trả về (tham chiếu, con trỏ tới thành phần) chỉ sống chừng nào đối tượng chứa nó còn sống.
  - **Không dùng sau khi `delete`**, không `delete` hai lần, không dùng đối tượng sau khi đã đưa cho hàm nhận `std::unique_ptr` (hàm đó nhận quyền sở hữu).
  - **Thread**: trạng thái lỗi và vùng đệm kết quả của wrapper là `thread_local` (trừ wasm, chỉ có một thread), nhưng đối tượng C++ dùng chung giữa các thread thì thread-safe hay không là do thư viện C++.
  - **Tham chiếu do thư viện giữ lại**: chuỗi, `std::vector` và `std::string_view` truyền vào chỉ là bản tạm trong lời gọi; nếu thư viện cất tham chiếu hay `string_view` tới đối số rồi dùng sau lời gọi thì nó treo.
    Con trỏ lớp truyền vào mà thư viện cất lại cũng vậy khi đối tượng bị `delete`.
  - Field `enum` trong struct thuần phải mang giá trị hợp lệ của `enum` đó; wrapper chỉ kiểm `enum` là tham số trực tiếp.
  - Con trỏ phải đúng kiểu: chỉ có hàm nâng kiểu lên lớp cha (`Con_as_Cha`), không có hàm hạ kiểu.
  - Lỗi trong chính mã C++ (tràn bộ đệm, UB của thư viện) nằm ngoài tầm của `dg`; wrapper chỉ biên dịch với các cờ hardening chung.
  Test: `tests/fail/c3_cpp_call_outside_unsafe`, `tests/fail/c3_cpp_unsupported_name`, `tests/ffi/13_import_cpp`, `tests/ffi/14_import_cpp_edges`, `crates/dg-cbind/tests/cpp.rs`.
- Chế độ một file (`dg run x.dg` không có dg.toml): không có c-dep, include = thư mục của file.
- `dg bindgen <header> [--target X]` (lệnh ẩn, gỡ lỗi): in mã binding và danh sách bị bỏ qua.
- Callback `CHeaders` trong `main.rs`/`lsp.rs`: translate-c (cache theo hash header + cờ + target) → dg-cbind.

## Giai đoạn 4 (lõi) — lambda, thread, test, fmt (hợp đồng, 02/12/2026)

Phạm vi: lambda/closure, F15 `std.thread.scope` + `channel`, S5 `Send`/`Sync`, F8 `dg test` / `dg fmt` /
`dg add`, S6 đếm `unsafe:` + `--deny-unsafe`, S16 hardening. Kèm vá giai đoạn 3: `git =` trong
`[c-deps]`, lọc tên header hệ thống khỏi binding, cache translate-c theo header con, hover variant trong
pattern. Không làm: Cranelift, linker tự viết (N1/N6), ký số + `self-update` (S14).

Ép kiểu số luôn là method (`x.to_i32()`, `x.to_f32()`, `x.to_int()`); Dungeon không có `x as T`.

### Lambda / closure

- Cú pháp (đặc tả §ngôn ngữ): `fn(x): x * 2` (một biểu thức trên cùng dòng = giá trị trả về) hoặc
  `fn(s):` xuống dòng + khối thụt lề (dùng `return`; không `return` = unit). Kiểu tham số tùy chọn, suy
  từ kiểu tham số hàm nơi lambda được truyền vào.
- Kiểu hàm `fn(A, B) -> R` (`-> R` bỏ được = unit) chỉ dùng làm **kiểu tham số** (hàm, method, generic:
  `fn map[T, U](xs: list[T], f: fn(T) -> U) -> list[U]`).
- **Không thoát (non-escaping):** lambda chỉ được viết làm đối số trực tiếp cho tham số kiểu `fn`. Giá
  trị kiểu `fn` (tham số) chỉ được gọi `f(x)` hoặc truyền thẳng cho tham số kiểu `fn` khác. Mọi cách dùng
  khác (gán `let`, field, phần tử list, `return`, f-string, so sánh) → lỗi
  ``giá trị hàm chỉ được gọi hoặc truyền thẳng vào tham số kiểu `fn` `` — help
  ``closure không được lưu lại; truyền nó trực tiếp làm đối số``.
- **Bắt biến:** biến (local, tham số, `self`) của hàm/lambda bao ngoài dùng trong thân lambda được bắt
  bằng **mượn chỉ đọc**. Gán, truyền `inout`, gọi method `inout self` lên biến bắt → lỗi
  ``closure chỉ được đọc biến `x` bắt từ bên ngoài`` — help ``trả giá trị mới ra bằng `return`, hoặc gửi qua channel``.
  Truyền biến bắt vào `owned` (tham số, `tx.send`, trả về) → clone ngầm, không bao giờ move khỏi biến bắt hay biến bao ngoài (checker không ghi `moves` khi biến là biến bắt). Độc quyền: lambda trong đối số của một lời
  gọi tính là mượn đọc mọi gốc nó bắt (nên `f(x, fn(): x.len())` với `x` inout là lỗi như cũ).
- Lambda không đệ quy, không generic riêng. Lambda lồng lambda được (bắt xuyên tầng).
- Hạ IR: mỗi lambda → một `Func` tên `"<hàm bao>.lambda<N>"` (N đếm từ 0 trong hàm bao), biến bắt là các
  local `Ref(T)` liệt kê trong `Func.captures`; chỗ viết lambda → `Rvalue::Closure`; gọi tham số `fn` →
  `Rvalue::CallFn`.

### Closure thoát (escaping) và format lồng (giai đoạn 4b)

Gỡ hai giới hạn của phần trên. Các quy tắc "chỉ được gọi hoặc truyền thẳng" bên trên vẫn đúng cho
**tham số `fn` thường** (mượn) và cho lambda viết trực tiếp làm đối số của tham số đó.

- **Hai kiểu trong front:** `Ty::Fn` = tham số `fn(..)` mượn (không sở hữu, Copy, bắt biến bằng mượn
  như cũ); `Ty::Clo` = closure sở hữu: kiểu `fn(A) -> R` ở mọi chỗ khác (`let`, field, phần tử list,
  kiểu trả về, tham số `owned`/`inout`). `Clo` **không Copy**: move như mọi giá trị, clone = tăng
  refcount, drop = giảm refcount. `Fn` và `Clo` unify với nhau; truyền một `Clo` vào tham số `fn` thường
  là mượn (IR `CloView`).
- **Lambda ở đâu là `Clo`:** mọi lambda không phải đối số trực tiếp của tham số `fn` thường
  (`let f = fn(x: int): x + n`, `return fn(..)`, phần tử list, đối số `owned fn`, field struct).
  Tham số/kiểu trả về của lambda không chú thích được suy từ kiểu mong đợi, nếu không có thì suy từ thân.
- **Bắt biến theo GIÁ TRỊ:** lúc tạo, mỗi biến bắt được copy/clone vào environment trên heap (nên
  `var k = 10; let f = fn(): k; k = 99; f()` cho 10). Không có lifetime. Gán/`inout`/method `inout`
  lên biến bắt vẫn là lỗi. Tham số `fn` thường (mượn) không bắt được vào closure thoát — lỗi
  ``closure được lưu lại không bắt được tham số kiểu `fn` `` (dùng `f: owned fn(..)`).
- **Tham chiếu không thoát (S1/F14):** closure thoát (`Ty::Clo`) không được bắt biến có kiểu chứa `ref struct`
  (xuyên tuple/enum/list/struct) hay biến `let r = f(x)` với `f -> ref T` — lỗi ``closure được lưu lại không bắt được tham chiếu``.
  Lambda là đối số trực tiếp của tham số `fn` (mượn) bắt được thoải mái. Vì closure lồng và `async fn`/thread đều
  dựa vào cùng điểm kiểm (bắt biến của lambda thoát), một chỗ chặn được cả trả về, lưu field/list/Option, lồng nhau, qua `await`.
- **Tên hàm và variant làm giá trị:** `xs.map(double)`, `let f = double`, `r.map_err(Bad)`. Nghĩa đúng bằng lambda `fn(x): double(x)`: front-end sinh một
  hàm bọc, đối số `owned` được copy. **An toàn (S1):** không dùng được hàm `inout`, `-> ref`, hàm C, hàm chỉ gọi được trong `unsafe:`, hàm nội bộ của std;
  `async fn` không thành `+ Send`, trừ khi là đối số của `task.on_threads`.
- **Gọi:** `f(x)`, `xs[i](x)`, `make()(x)`, `s.cb(x)` (field kiểu `fn`). Gọi không tiêu thụ closure.
- **So sánh `==`/in `print(f)` / f-string** giá trị `fn` (kể cả trong `list`/tuple/Option) → lỗi.
  (Struct/enum/tuple chứa `fn` cũng bị chặn: xem "Đợt xử lý giới hạn L2b".)
- **S5:** closure thoát `Send` khi mọi biến nó bắt đều `Send`. Chỉ theo dõi được cho biến khai báo
  `let f = fn...` (tra danh sách bắt của lambda đó, đệ quy); mọi giá trị `fn` khác (tham số, trả về của
  hàm, phần tử list) coi là không `Send` trừ khi kiểu là `fn(..) + Send` (xem "Đợt xử lý giới hạn L2b"). `s.spawn(f)` với `f` là `Clo` cho thread một tham chiếu riêng
  (refcount nguyên tử), không vướng quy tắc "khai báo ngoài `thread.scope`".
- **IR (cộng thêm):** `Ty::Clo(params, ret)` (không Copy, Zero = null); `Rvalue::CloNew(func, values)`
  (giá trị bắt, đã clone; `func.captures` vẫn là local `Ref(T)`); `Rvalue::CloView(clo)` → `Ty::Fn`;
  `CallFn` nhận operand `Fn` hoặc `Clo`; `ThreadScope`/`ScopeSpawn` nhận `Fn` hoặc `Clo`
  (`ScopeSpawn` với `Clo` tiêu thụ nó: thread giữ cho tới khi scope kết thúc).
  C: `dg_clo*` = khối heap `{rc, code, drop, env[], envn}` + giá trị bắt (`rc` đếm chủ sở hữu thêm,
  nguyên tử). JS: hàm JS (clone = chính nó). Cranelift cũng dịch `Ty::Clo`/`CloNew`/`CloView`; chỉ hàm C variadic nhận closure mới quay về C.
- **F-string lồng:** `{x:>{w}}`, `{f:.{p}}`, `{x:*^{w}.{p}}`: độ rộng / precision lấy từ biểu thức số
  nguyên (mọi kiểu int) trong `{...}`; fill vẫn là ký tự literal. Biểu thức âm → panic
  ``độ rộng định dạng không được âm: -3`` / ``precision định dạng không được âm: ..``; quá lớn (độ rộng
  > 1000, precision > 100, như dạng literal) → panic. AST `FPart::FmtDyn {expr, spec, spec_span, args}`
  (spec có `{}` thay cho mỗi biểu thức lồng); IR `FmtPart::SpecDyn(val, ty, spec, width_op, prec_op)`,
  toán hạng là `int` đã được front kiểm khoảng nên backend không kiểm lại.

### std.io / os / fs / path / time (bước 5.1)

`import std.io` ... `import std.time`; mọi hàm thô là `@extern("dg_...")` trong `dg_rt.h` (mục
"std.io/os/fs/path/time", C), `rt.js` (JS); `std.path` thuần Dungeon (không có extern). Quy ước: `str` vào là
mượn, `inout str` / `inout list[str]` là ra (list phải rỗng), mã trả về `int` rồi bọc ở phía Dungeon.

| Hàm | Ghi chú |
| --- | --- |
| `io.read_line() -> Option[str]` | một dòng stdin bỏ `\n` / `\r\n`; `None` ở cuối input; không phải UTF-8 → panic |
| `io.read_all() -> str` | phần còn lại của stdin |
| `io.write(s)`, `io.eprint(s)` | stdout không xuống dòng / stderr có xuống dòng (xả stdout trước) |
| `os.args() -> list[str]` | tham số của chương trình, KHÔNG gồm tên chương trình; `dg run f.dg -- a b` → `["a", "b"]`; Windows: UTF-16 → UTF-8 từ `GetCommandLineW`, Linux: `/proc/self/cmdline` |
| `os.env(name) -> Option[str]`, `os.name()`, `os.arch()` | `name` ∈ linux/windows/macos/wasi/unknown, `arch` ∈ x86_64/aarch64/riscv64/wasm32/unknown (cùng tập với `when`) |
| `os.exit(code)` | xả stdout/stderr rồi thoát (C: `exit`; JS: như panic không thông báo, exit code = `code`) |
| `fs.write_text/append_text(path, s)`, `fs.create_dir_all`, `fs.remove`, `fs.rename` | `Result[(), fs.Error]`; `remove` = file hoặc thư mục RỖNG; `rename` ghi đè file đích (Windows: xóa đích trước, không nguyên tử) |
| `fs.list_dir(path) -> Result[list[str], fs.Error]` | tên (không phải đường dẫn) sắp xếp theo byte UTF-8, bỏ `.` và `..` |
| `fs.exists(path)`, `fs.is_dir(path)` | `bool`, theo symlink, đường dẫn hỏng → `false` |
| `path.join/parent/file_name/extension/with_extension/is_absolute` | thuần chuỗi, `/` và `\` đều là dấu phân cách; `join` dùng `/` (trừ khi vế trái chỉ có `\`) |
| `time.now_ms()`, `time.unix_ms()`, `time.sleep_ms(n)` | đơn điệu / epoch UTC / ngủ (`n <= 0` trả về ngay) |

`fs.Error` giữ hai biến thể: `NotFound(path)` (ENOENT) và `Io("path: lý do tiếng Việt")` (EACCES →
"không có quyền truy cập", EEXIST → "đã tồn tại", ENOTDIR, EISDIR, ENOTEMPTY, ...). Windows: đường dẫn/tên
env/tham số là UTF-8 phía Dungeon, UTF-16 (`_wfopen`, `_wmkdir`, `_wfindfirst64`, ...) phía OS; console đặt
UTF-8 cả vào lẫn ra. Backend C/Cranelift dùng chung `dg_rt.h`; JS dùng Node (`fs`, `process`; stdin
`fs.readFileSync(0)`). Test: `tests/run/80..82`, `tests/stdin/*` (`X.in` được pipe vào, `run_all.sh`),
`crates/dg/tests/std_os.rs` (args/exit/stdin/đường dẫn không-ASCII trên C, clif, js).

### std.process (`import std.process`, `os.exe_path`)

Chạy chương trình con, không giới hạn như `std.fs` (chương trình thường không có hệ quyền lúc chạy; script build
có, xem S11 bên dưới). `std/process.dg` + `dg_proc_run` trong `dg_rt.h` (mục "std.process, os.exe_path"),
`x_dg_proc_run` trong `rt.js`; Cranelift gọi qua helper C như các hàm std khác.

| Hàm / kiểu | Ghi chú |
| --- | --- |
| `process.run(cmd, args: list[str]) -> Result[Output, Error]` | chạy đến khi xong; hai ống stdout/stderr đọc SONG SONG (đầu ra lớn không treo) |
| `process.run_timeout(cmd, args, timeout_ms)` | quá hạn: giết tiến trình con cùng mọi tiến trình nó tạo ra, `Err(TimedOut)`; POSIX: con ở nhóm riêng, Ctrl+C / SIGQUIT / SIGHUP gửi tới chương trình được chuyển tiếp cho nhóm đó (`dg_groups`); `timeout_ms <= 0` hết hạn ngay |
| `struct Output: code: int, stdout: str, stderr: str` | mã khác 0 vẫn là `Ok` (người gọi kiểm `code`); bị tín hiệu giết (POSIX, JS) → `128 + số tín hiệu`; Windows: mã thoát không dấu (vd 3221225477) |
| `enum Error: NotFound(str), PermissionDenied(str), TimedOut, Other(str)` | `NotFound(cmd)`; `PermissionDenied("cmd: ...")`; `Other("cmd: lý do tiếng Việt")` |
| `os.exe_path() -> str` | đường dẫn tuyệt đối của chính chương trình (Windows `GetModuleFileNameW`, Linux `/proc/self/exe`, macOS `_NSGetExecutablePath`; wasi `""`); JS: đường dẫn file `.js` |

- KHÔNG qua shell: `cmd` tìm trong PATH (không tìm trong thư mục hiện tại), tham số truyền nguyên văn, stdin của con là
  rỗng (`/dev/null` / `NUL`); muốn gửi dữ liệu vào thì dùng `run_with` hoặc `start`. Tham số chứa NUL → `Other` (đóng gói thành chuỗi kết thúc bằng NUL: `[]` khác `[""]`).
- Đầu ra không phải UTF-8: mỗi đoạn sai thay bằng U+FFFD theo quy tắc "maximal subpart" (giống `Buffer.toString`
  của Node) — khác `fs.read_text` (lỗi) vì stdout của con chỉ là dữ liệu cần xem, không đáng làm hỏng cả kết quả.
- POSIX: `posix_spawnp` + `poll` trên hai ống (`FD_CLOEXEC`), `kill(SIGKILL)` khi quá hạn. Windows: tự tìm chương
  trình (`dir\cmd` + `.exe`, hoặc nguyên tên nếu đã có `.exe`/`.com`; tên có `/ \ :` dùng như đường dẫn),
  `CreateProcessW` với dòng lệnh UTF-16 dựng theo ĐÚNG luật MSVCRT/`CommandLineToArgvW`: một tham số được bao `"..."`
  khi rỗng hoặc có dấu cách / tab / `"`; bên trong, `\` chỉ đặc biệt trước `"` (nhân đôi rồi thêm một `\` thoát dấu
  nháy) và ở cuối tham số được bao (nhân đôi). Đọc ống bằng `PeekNamedPipe` + `ReadFile` (không cần thread).
  Chạy `.bat` / `.cmd` (kể cả `x.cmd.` / `x.cmd ` mà Windows cắt dấu chấm/cách) bị TỪ CHỐI bằng `Error.Other`:
  `CreateProcess` sẽ khởi `cmd.exe` và shell tự phân tích tham số (chèn lệnh); muốn dùng thì gọi thẳng `.exe`.
  `shortcut:` `bInheritHandles` truyền cả các handle kế thừa được khác của tiến trình; một luồng khác cùng lúc
  tạo con có thể làm con kia giữ đầu ghi ống (dùng `PROC_THREAD_ATTRIBUTE_HANDLE_LIST` khi cần).
- JS: `child_process.spawnSync(cmd, args, { shell: false })`, cùng luật từ chối `.bat/.cmd` trên win32; PATH do
  libuv tìm (Windows: libuv tìm cả thư mục hiện tại trước). Chương trình tự chạy lại chính nó
  (`process.run(os.exe_path(), ...)`) chạy `node file.js ...` bằng `process.execPath` — cách test di động.
- Test: `tests/run/std_process.dg`, `std_process_timeout.dg` (chương trình tự chạy lại mình với `--child ...`;
  tham số có dấu cách/tab/nháy/`\`/rỗng/unicode, đầu ra 2×200 KB, NotFound, quá hạn) trên C, clif, JS, release;
  `crates/dg/tests/std_process.rs` (clif/JS, UTF-8 sai qua `node -e`, `.bat/.cmd` trên Windows).

### std.thread (`import std.thread`)

```dg
let total = thread.scope(fn(s):
    let a = s.spawn(fn(): sum(left))
    let b = s.spawn(fn(): sum(right))
    return a.join() + b.join()
)
let (tx, rx) = thread.channel[str]()
```
- `thread.scope(body: fn(thread.Scope) -> R) -> R`: chạy body, rồi đợi mọi thread spawn trên scope
  kết thúc, rồi trả kết quả của body. Panic trong bất kỳ thread nào → cả tiến trình panic (exit 101).
- `s.spawn(f: fn() -> R) -> thread.JoinHandle[R]`; `h.join() -> R` (đợi, trả bản sao kết quả; gọi lại
  được). `thread.Scope` chỉ được dùng làm receiver của `.spawn` ngay trong thân body (không truyền đi,
  không lưu, không bắt trong lambda khác) — lỗi ```thread.Scope` chỉ dùng để gọi `.spawn` trong thân `thread.scope` ``.
- `thread.channel[T]() -> (thread.Sender[T], thread.Receiver[T])`, FIFO không giới hạn.
  `tx.send(v)` (v là `owned`: biến cục bộ nguyên vẹn bị move), `rx.recv() -> T` (chặn đến khi có giá
  trị), `rx.try_recv() -> Option[T]`. Sender/Receiver chia sẻ được (clone = cùng channel).
- Tên kiểu dùng được trong chú thích: `thread.Scope`, `thread.JoinHandle[T]`, `thread.Sender[T]`, `thread.Receiver[T]`.
- **S5 xét cả kiểu bên trong `task.Task[T]` và `array[T, N]`** (từ 0.1.5): thả một `Task` chưa `await` là thả luôn kết quả trong kênh, nên `Task[Rc[..]]` ở thread khác sẽ sửa
  bộ đếm không khóa. Tới 0.1.4 hai kiểu này lọt (vi phạm S1). Test `fail/task_of_rc_not_send`, `fail/array_of_ptr_not_send`.
- **S5:** `Send`/`Sync` là tính chất ngầm (người dùng không viết `impl`): một kiểu thỏa cả hai trừ khi
  chứa `ptr[T]`, `ref struct`, `thread.Scope`, `thread.JoinHandle`, hoặc kiểu `fn`. Kiểm tra: mọi biến
  mà lambda của `spawn` bắt, kiểu kết quả của nó, và `T` của `channel[T]`. Lỗi
  ``kiểu `X` không thỏa `Send` nên không chuyển sang thread khác được``.
  Biến bị lambda của `spawn` bắt phải khai báo **ngoài** lời gọi `thread.scope(...)` — lỗi
  ``thread không được mượn biến `x` khai báo bên trong thân `thread.scope` `` — help
  ``khai báo `x` trước `thread.scope`, hoặc gửi giá trị qua channel``. Vì biến bắt chỉ được đọc, không
  có data race.
- `import std.thread` khi target là `wasm32` → lỗi ```std.thread` không có trên wasm32``.
- Runtime: refcount của `str` (và của channel) dùng atomic C11; thread: `CreateThread` trên Windows,
  pthread trên Linux/macOS.
- Thêm method list `xs.slice(a, b) -> list[T]` (bản sao `[a, b)`, kiểm biên như `s.slice`).
  `examples/08_concurrency.dg` dùng `xs.slice(...)` thay `split_half()`.

### dg test

- `@test` trên `fn tên():` hoặc `async fn tên():` (không tham số, không giá trị trả về, không generic) trong file chính và các module của project mà nó import; bản `async`
  được bọc bằng cùng vòng sự kiện như `async fn main`.
- Builtin dùng ở mọi nơi: `assert(cond)`, `assert(cond, msg: str)`, `assert_eq(a, b)` (cùng kiểu, so được
  bằng `==`). Panic: `assert thất bại`, `assert thất bại: <msg>`, `assert_eq thất bại: <a> != <b>`
  (a, b hiển thị như trong f-string ở cấp ngoài cùng).
- Test trong module có tên kèm đường dẫn (`tests.libs.files.same`), bộ lọc so trên tên đó. Test trong gói `[deps]` được kiểm tra kiểu nhưng không
  chạy (`Loaders::packages`).
- `dg_front::compile_tests` → `Program.tests`; `main` không bắt buộc, không chạy. Backend: `main(argc,
  argv)` chạy `tests[atoi(argv[1])]` rồi exit 0.
- `dg test [file.dg] [lọc]`: build debug một lần, chạy từng test thành một tiến trình riêng, tuần tự;
  in `test <tên> ... ok` / `test <tên> ... LỖI` (kèm stderr của nó thụt 4 dấu cách), cuối cùng
  `kết quả: N đạt, M lỗi` (M > 0 → exit 1). Có dg.toml → `src/main.dg`.
- Mọi lệnh nhận `file.dg`: file nằm dưới `src/` của `dg.toml` gần nhất thì dùng manifest đó (gói, `[c-deps]`, `[host-deps]`), cùng quy tắc với LSP. File
  ngoài `src/` (`examples/*.dg`) không đọc. Tên file ra, thư mục `build/`, nơi tìm module và đường dẫn trong panic không đổi.

### dg fmt (crate `dg-fmt`, `format(src) -> Result<String, String>`)

Một kiểu duy nhất, không tùy chọn:
- LF, không khoảng trắng cuối dòng, đúng một `\n` cuối file, không tab; thụt lề 4 dấu cách mỗi cấp
  (tính lại theo cấu trúc khối).
- Dòng trống: giữa hai item top-level đúng 1 dòng trống (comment đứng ngay trên item đi cùng item);
  trong khối gộp nhiều dòng trống thành 1, bỏ dòng trống ngay sau dòng mở khối và ngay trước
  `elif`/`else`; dòng trống sau khi một khối con kết thúc (trước câu lệnh tiếp theo của khối ngoài) được giữ.
  Comment cả dòng giữ nguyên nội dung, chỉ thụt lề lại.
- Khoảng trắng: 1 dấu cách quanh toán tử hai ngôi, phép gán và gán kép, `->`, `=>`, `and`/`or`; sau `,`
  và sau `:` (chú thích kiểu, dict); không có trước `,` `:` `)` `]`, không có ngay trong ngoặc; `-` một
  ngôi dính liền; đối số có tên `x=1` không dấu cách. Comment cuối dòng: 2 dấu cách trước `#`, 1 sau `#`.
- Literal chuỗi / f-string giữ nguyên từng byte. Không tự xuống dòng theo độ dài; xuống dòng sẵn có
  trong ngoặc được giữ, dòng tiếp theo thụt +4 so với dòng mở ngoặc, ngoặc đóng đứng riêng thì thẳng
  dòng mở.
- An toàn: parse lại kết quả, so AST (bỏ qua span/id) với bản gốc; khác → `Err`, không ghi file.
  Idempotent.
- CLI: `dg fmt [file...]` (không đối số: có dg.toml → mọi `.dg` trong `src/`, không thì mọi `.dg`
  trong thư mục hiện tại), `dg fmt --check [file...]`: in file cần định dạng, exit 1 nếu có.

### Build: S6, S16, `dg add`, vá FFI

- S6: `Output.unsafe_blocks`. `dg build`/`run` in ra stderr khi N > 0: `unsafe: N khối trong <file>`.
  `--deny-unsafe` → mỗi khối là một lỗi (render như diag, span khối), exit 1.
- S16 (cả debug lẫn release, giữ N3 tái lập): Linux `-fPIE -pie` (static-pie với musl nếu zig hỗ trợ,
  nếu không thì ghi rõ trong báo cáo), `-Wl,-z,relro,-z,now`, `-Wl,-z,noexecstack`,
  `-fstack-protector-strong`; Windows `-Wl,--dynamicbase,--nxcompat,--high-entropy-va` (+ stack protector
  nếu mingw của zig link được); macOS: PIE mặc định; wasm: không có. Có test đọc header file output
  (ELF: `ET_DYN`, `PT_GNU_RELRO`, `PT_GNU_STACK` không có X; PE: `DllCharacteristics` có DYNAMIC_BASE,
  NX_COMPAT, HIGH_ENTROPY_VA).
- `dg add <tên>`: danh mục C dep có sẵn trong `dg` (`raylib` 5.5 — bảng đã kiểm, `sqlite` amalgamation —
  url + sha256 tự đo). Thêm bảng `[c-deps.<tên>]` vào cuối dg.toml nếu chưa có (giữ nguyên phần còn lại
  của file), ghi lock. Tên không có trong danh mục → lỗi liệt kê danh mục. Gói Dungeon: `dg add @chủ/tên`,
  `dg add <tên> --path DIR`, `dg add <tên> --git URL --tag TAG` (xem "Gói Dungeon").
- `git = "https://github.com/o/r"` + `tag = "x"` → tải `https://github.com/o/r/archive/refs/tags/x.tar.gz`
  (tương tự với gitlab.com, codeberg.org, git.sr.ht; host khác → lỗi, dùng `url`), luật sha256/lock như `url`.
- Lọc binding: header tìm thấy trong thư mục include của project/c-dep → CLI gom identifier của header đó
  và mọi `#include "..."` tìm được (đệ quy) → `Opts.only`; header hệ thống → `None`. Khóa cache
  translate-c gồm nội dung mọi file đó.

## Hoàn thiện giai đoạn 3 — callback, varargs, union, mảng cố định (hợp đồng, 04/12/2026)

Đặc tả không quy định cú pháp cho bốn phần này; dưới đây là lựa chọn tối giản. Mọi thao tác C vẫn
nằm trong `unsafe:` như giai đoạn 3.

### Binding (dg-cbind)

- **Mảng cố định** `[N]T` trong field struct → `array[T, N]` khi T ánh xạ được thành số, bool, `ptr`,
  struct C hoặc mảng (`[2]Matrix` → `array[Matrix, 2]`, `[32]u8` → `array[u8, 32]`). Tham số mảng
  của hàm vốn đã là con trỏ (`[*c]T`) nên không đổi.
- **Union** `extern union { ... }` → như struct C nhưng thêm `@c_union`:
  ```dg
  @c_type("union U")
  @c_union
  struct U:
      i: i32
      f: f32
  ```
  Union lồng không tên làm kiểu của field `u` trong `Mixed` → `@c_union struct Mixed_u`.
- **Varargs**: hàm có `...` → giữ tham số cố định, thêm `@c_varargs`:
  ```dg
  @extern("TextFormat")
  @c_varargs
  fn TextFormat(text: str) -> ptr[u8]
  ```
  Hàm có tham số `va_list` vẫn bị bỏ.
- **Callback**: tham số kiểu con trỏ hàm `?*const fn (A, B) callconv(.c) R` (thẳng hoặc qua typedef như
  `AudioCallback`) → tham số kiểu `fn(A, B) -> R` của hàm `@extern` (bỏ `-> R` khi void). Kiểu trong
  callback ánh xạ như kiểu trả về (mọi con trỏ → `ptr[T]`, không bao giờ `str`/`inout`). Con trỏ hàm
  có `va_list` hoặc kiểu không ánh xạ được → hàm đó bị bỏ như cũ. Field struct và kết quả trả về kiểu con trỏ hàm → kiểu `cfn(A, B) -> R` (xem "Giá trị con trỏ hàm C").
- **Lọc `only` (sửa)**: kiểu (struct/union) mà một item được giữ tham chiếu tới luôn được giữ, kể cả
  khi tên của nó chỉ có trong header hệ thống (ví dụ `FILE` → `@c_type("FILE") struct FILE` opaque).

### Chia sẻ có kiểm soát: `Rc[T]` / `Arc[T]` (23/12/2026)

- `rc(v)` / `arc(v)` tạo ô nhớ chia sẻ giữ một `T` (biến cục bộ `v` bị move vào). Copy một `Rc` là thêm một chủ của **cùng** ô,
  không copy giá trị. Method: `get()` trả bản copy của `T`; `set(v)`; `replace(v) -> T` đặt giá trị mới và **chuyển** giá trị cũ ra (không copy; đang `update` thì panic như `set`); `update(fn(v: inout T): ...)` sửa tại chỗ; `ptr_eq(r)`.
- **Ngoài `unsafe:` không gây UB vì**: không có thao tác nào trả tham chiếu vào ô; con trỏ tới giá trị chỉ tồn tại trong
  `update`, và mọi thao tác lên ô đang `update` đều panic (`Rc đang được cập nhật`). Lambda của `update` chỉ đọc biến bắt, nên
  không thay được chủ của ô đang mở.
- `Rc` đếm thường, không `Send` (nên không đưa được vào `thread` hay `task.group`). `Arc` đếm nguyên tử + mutex, `Send` khi `T: Send`; cùng thread vào lại thì panic thay vì treo.
- Không chứa được `ref struct`, kết quả `-> ref`, `thread.Scope`, `thread.JoinHandle`, `task.Group` (kiểm sau suy luận kiểu, cho
  từng thể hiện của hàm generic), vì ô sống lâu hơn chủ của chúng.
- Closure được lưu lại cũng không bắt được các handle đó: trước 23/12/2026 closure bắt `JoinHandle` trả ra khỏi
  `thread.scope` đọc bộ nhớ đã giải phóng.
- Không in, không so `==`, không làm khóa dict. JS: ô thường, GC thu hồi.
- **`Weak[Rc[T]]` / `Weak[Arc[T]]` (24/12/2026):** `r.downgrade()` tạo tham chiếu yếu, không giữ giá trị sống; `w.upgrade()` trả
  `Option[Rc[T]]`/`Option[Arc[T]]`, là `None` khi chủ mạnh cuối cùng đã bị hủy. Dùng cho liên kết ngược (con → cha) để không tạo
  chu trình. **Ngoài `unsafe:` không gây UB vì**: `Weak` không có thao tác nào chạm giá trị ngoài `upgrade`; khối nhớ (header) chỉ
  được trả khi hết cả chủ mạnh lẫn yếu; `upgrade` của `Arc` tăng bộ đếm bằng CAS và không bao giờ tăng từ 0. `Weak` là `Send` khi ô
  nó trỏ tới là `Send`. Không có trên JS: GC không cho biết lúc nào giá trị bị hủy, nên là lỗi biên dịch thay vì chạy khác đi.
- **Hủy chuỗi dài:** ô hết chủ được xếp vào danh sách của thread và hủy lần lượt, không đệ quy, nên độ dài chuỗi `Rc`/`Arc` không
  tốn ngăn xếp.
- **Bế tắc giữa các `Arc`:** thread đang giữ một `Arc` mà phải chờ `Arc` khác thì ghi lại việc chờ và dò vòng chờ; thấy vòng thì
  panic thay vì treo. Thread không giữ `Arc` nào thì khóa thẳng, không tốn thêm khóa chung.
- Giới hạn: chu trình toàn tham chiếu mạnh vẫn rò (dùng `Weak` cho một chiều); treo do chờ channel hoặc `join` trong `update` không
  được phát hiện. Cả hai đều không phải UB.

### Giá trị con trỏ hàm C: `cfn(A, B) -> R` (16/12/2026)

- Kiểu mới `cfn(A, B) -> R` (bỏ `-> R` khi void): con trỏ hàm C, chỉ là địa chỉ mã (không có môi trường nên không
  phải closure), Copy, có thể null (`f.is_null()`, không cần `unsafe`). `A`/`R` là kiểu C: số, bool, `ptr`, struct C,
  `cfn`. Khác `fn(..)`: `fn` là closure/callback mượn, không lưu được vào struct C.
- **Tạo** (an toàn): từ tên hàm top-level không generic có đúng chữ ký, tham số mượn, kiểu C — ở các chỗ đã biết kiểu
  mong đợi là `cfn` (`let f: cfn(i32) -> i32 = twice`, gán, đối số, field khi dựng struct C, `return`); chưa có trong
  phần tử của literal list/tuple (viết từng `let` rồi đưa vào). Lambda/closure/chữ ký sai →
  lỗi ``callback C phải là tên một hàm top-level có kiểu `cfn(..)` ``. Hoặc đọc từ field struct C / kết quả hàm C.
- **Dùng**: truyền cho tham số callback `fn(..)` của hàm C (cùng chữ ký), lưu, so null. **Gọi** `f(a, b)` /
  `s.field(a, b)` chỉ trong `unsafe:` (con trỏ có thể null hoặc treo, như `ptr[T]`; S1/S8): lỗi ``gọi con trỏ hàm C
  (`cfn`) phải nằm trong khối `unsafe:` ``.
- IR: `Ty::CFn` (đã có), `Rvalue::CFnPtr` (tạo từ tên hàm), `Rvalue::CallCFn(f, args)` (gọi gián tiếp, đối số theo
  giá trị). C: `((R(*)(A,B))f)(a,b)`; Cranelift/LLVM: wrapper `WrapOp::CallCFn`. `--target js`: lỗi như mọi FFI C.
  Hiển thị: `ptr(0x…)`/`ptr(null)`.
- `cfn` không `Send` (hàm C có thể phụ thuộc thread); panic trong callback Dungeon được ném lại sau khi lời gọi `cfn` trở về.
- `null_cfn()` tạo con trỏ null; `==`/`!=` so địa chỉ hai `cfn`. Cả hai dùng được ngoài `unsafe:` vì không gọi hàm C.

### Ngôn ngữ (dg-front, dg-parse)

- Kiểu `array[T, N]` (N là số nguyên literal > 0) dùng được ở mọi chỗ kiểu (field, tham số, biến). Copy.
  T: số, bool, `ptr`, struct C, mảng. Literal: `[1.0, 2.0, 3.0, 4.0]` khi kiểu mong đợi là `array[f32, 4]`
  (sai số phần tử → lỗi ``mảng `array[f32, 4]` cần đúng 4 phần tử, có 3``). `a[i]` đọc/ghi có kiểm biên
  (panic "chỉ số ngoài phạm vi"; chỉ số là literal hoặc `const` mà ngoài phạm vi thì là lỗi biên dịch), `a.len()` (hằng N), `for x in a:`, hiển thị `[1.0, 2.0]`, `==`/`!=` so từng
  phần tử. `a.to_str()` chỉ cho `array[u8, N]` (đọc tới byte 0) — an toàn.
- Struct `@c_union`: tạo bằng **đúng một** field có tên (`U(i=1)`; khác → lỗi
  ``union C `U` được tạo bằng đúng một field``); ghi field an toàn; **đọc** field phải trong `unsafe:`
  (lỗi ``đọc field `i` của union C phải nằm trong khối `unsafe:` ``). Hiển thị `U(..)`.
- Gọi hàm `@c_varargs`: sau các tham số cố định được thêm đối số kiểu số nguyên, số thực, bool, `ptr`,
  `str`; struct/list/... → lỗi ``đối số varargs của hàm C phải là số, bool, ptr hoặc str``.
- Tham số kiểu `fn(...)` của hàm `@extern` trong binding là **callback C**: đối số phải là tên một hàm
  top-level không generic của người dùng (không lambda, không method) có đúng kiểu tham số/trả về; mọi
  tham số của nó là mượn mặc định (không `inout`/`owned`) và có kiểu ánh xạ C (số, bool, `ptr`, struct C).
  Lỗi ``callback C phải là tên một hàm top-level có kiểu `fn(i32) -> i32` ``. Hạ IR: `Rvalue::CFnPtr`.
  Hàm được dùng làm callback vẫn là code an toàn bình thường; nó có thể bị C gọi từ thread khác
  (audio) — runtime đã an toàn với thread cho str.
- `p.cast[U]() -> ptr[U]` trên `ptr[T]`: đổi kiểu con trỏ (cần cho `void*` trong callback, `qsort`…),
  unsafe (lỗi như các thao tác con trỏ khác). Hạ IR: `Rvalue::Cast(p, Ty::Ptr(U))`.
- `@c_union`, `@c_varargs` ngoài binding → lỗi như `@c_type`.

### Backend (dg-cgen + validate)

- `Ty::Array(T, N)` → `struct { T v[N]; }` riêng của dg (`dg_aN_<key>`); đọc/ghi field mảng của struct C
  bằng `memcpy` giữa `x.field` và `.v`; `Place::Index` → `.v[i]` có kiểm biên; `Rvalue::Array`; hiển thị
  như list; `ArrayToStr`.
- `c_union`: field truy cập như struct; literal = designated initializer một field; hiển thị `Name(..)`.
- `c_varargs`: thêm đối số thừa vào lời gọi (Str → bản sao NUL tạm, giải phóng sau lời gọi; f32 tự
  thăng thành double theo C).
- `CFnPtr(f)`: sinh wrapper `static R dg_cbN(A a, ...)` gọi hàm Dungeon (đúng quy ước tham số của nó),
  giá trị là con trỏ tới wrapper; truyền cho hàm C có ép kiểu thích hợp (không cảnh báo với zig cc).

### Ngoài phạm vi

Bảng raylib cho Linux/macOS: cross-compile cần header X11/OpenGL (Linux) hoặc framework Cocoa (macOS)
không có trong zig — cần `[host-deps]` (giai đoạn 6). Chỉ ghi chú trong README của ví dụ.

## Giai đoạn 4 (phần cuối) — backend debug Cranelift, bản thu hẹp (hợp đồng, 04/12/2026)

Mục tiêu N6 (debug tức thì) và một phần N1: khi chỉ sửa thân hàm, build debug không gọi zig để biên dịch.
Làm từng bước nhỏ (người dùng yêu cầu mỗi lần 1–2 lượt agent).

**Bước A (crate `dg-clif`, cờ ẩn `dg build|run --backend clif`, target = host windows-x64 và linux-x64):**
- Chia mã C hiện có làm hai: *đơn vị helper* = runtime `dg_rt.h` + mọi helper theo kiểu (clone/drop/
  display/so sánh/list/dict/format…) + wrapper C cho mọi phép IR mà Cranelift không tự làm (builtin,
  `Format`, gọi `c_abi`…), tất cả là hàm **không static**, tên ổn định; *thân hàm người dùng* do Cranelift
  sinh (stack slot cho local, điều khiển luồng, gán, truy cập field/variant theo offset, số học có kiểm tra
  tràn → gọi helper panic, gọi hàm).
- Layout struct/enum/list… tính trong Rust theo đúng quy tắc C của target; đơn vị helper chứa
  `_Static_assert(offsetof/sizeof == …)` sinh từ layout Rust nên lệch là lỗi biên dịch, không chạy sai.
- **Cache tự dọn** (`crates/dg/src/cache.rs`): cuối một lệnh có dùng cache, tối đa mỗi ngày một lần, bỏ bản dựng lại được (`build`, `llvm`, `clif`, `obj`,
  `cbind`, `script`) tạo đã quá 14 ngày, rồi bỏ từ cũ nhất tới khi còn dưới 3 GiB; `zig` vượt 2 GiB thì bỏ cả. Không đụng nguồn và gói đã tải (`src`,
  `pkg`, `advisories`) hay bộ công cụ. Mỗi tiến trình `dg` giữ khoá chia sẻ `in-use.lock` khi dùng cache; chỉ dọn khi lấy được khoá riêng, nên không
  xoá thứ tiến trình khác đang đọc. Hệ thống file không hỗ trợ khoá thì không dọn.
- Object helper được cache theo hash nội dung C của nó (`~/.dg/cache/clif/<hash>.o`): sửa thân hàm không
  đổi tập kiểu → không gọi zig để biên dịch, chỉ còn bước link (vẫn bằng zig ở bước A).
- Chương trình dùng gì Cranelift chưa hỗ trợ (struct C opaque theo giá trị, hàm C variadic nhận closure) → `Err` và CLI
  quay về đường C, in một dòng ghi chú.
- Kiểm tra: chạy cả `tests/run` + `tests/panic` bằng cả hai đường, so stdout/stderr/mã thoát từng byte.

**Mở rộng (25/12/2026):** Cranelift cũng là mặc định cho bản debug linux-arm64 (link bằng `dg-link`), macos-x64 và macos-arm64 (link bằng zig).
Giá trị trả về hẹp hơn 32 bit được mở rộng theo dấu, vì clang trên macOS và System V x64 tin rằng hàm được gọi đã làm việc đó. Các đích glibc và module
Python debug cũng đi Cranelift (link bằng zig); hàm nội bộ đặt ẩn nên module chỉ export `PyInit_<module>`. Còn qua C: windows-arm64
(cranelift-object 0.138 chưa ghi được relocation arm64 cho COFF) và linux-riscv64.

**Bước B (xong 04/12/2026, crate `dg-link`; giới hạn xem TIEN-DO.md):** linker ELF tĩnh tự viết cho linux-x64 (object Cranelift + object helper + musl libc.a
+ crt do zig dựng sẵn một lần, cache), thay bước link của zig; khi đó mới bật mặc định cho debug linux.

## Linker PE/COFF (giai đoạn 6, MVP, crate `dg-link`, `src/pe.rs`)

`link_pe(inputs: &[Input], entry: &str, libs: &[ImportLib]) -> Result<Vec<u8>, String>`: linker Windows x64 và arm64
tự viết, thuần (bytes vào, bytes ra), cùng đầu vào cho cùng byte. Kiến trúc lấy từ object đầu tiên, lẫn hai kiến trúc thì `Err`;
mọi thứ chưa hỗ trợ trả `Err` rõ ràng để `toolchain.rs` quay về zig.

- **Đầu vào:** object COFF x64 (`.obj`/`.o`), archive (`.a`/`.lib`, quét tìm tham chiếu chưa định nghĩa theo thứ tự
  dòng lệnh; chỉ mục ký hiệu dựng lại bằng cách đọc bảng ký hiệu từng member nên không cần member `/`, kể cả weak external
  vì llvm-ar cũng lập chỉ mục chúng: `___chkstk_ms` của compiler_rt, alias `.def`), import library dạng ngắn (short import,
  như zig/llvm-dlltool tạo: CODE/DATA, theo tên/ordinal/no-prefix/undecorate) và `ImportLib {dll, symbols}` tổng hợp
  sẵn (mọi hàm nhập theo tên; thunk `jmp [__imp_x]` chỉ sinh khi có tham chiếu tên trần `x`, `__imp_x` thì trỏ thẳng IAT).
  Import library dạng dài (section `.idata$*`), `.rsrc`, bigobj, `.ctors/.dtors` kiểu gcc, ADDR32 (ảnh nền > 4 GB) → `Err`.
- **Section:** gộp theo tên trước `$` (`.text .rdata .data .bss .pdata .xdata .CRT .tls`; lạ thì theo cờ), trong nhóm sắp theo
  tên đầy đủ (`.tls` đứng trước `.tls$x`: `_tls_start` của tlssup phải mở đầu mẫu TLS; `.CRT$XCA < XCU < XCZ`). `.bss` + COMMON nằm
  đuôi `.data`. COMDAT: ANY/SAME_SIZE/EXACT_MATCH giữ bản đầu, LARGEST giữ bản lớn nhất, NODUPLICATES lỗi, ASSOCIATIVE theo
  section cha. Weak external dùng alias khi không ai định nghĩa mạnh. `/alternatename:` trong `.drectve`. `.debug*` bị bỏ.
- **Relocation:** ADDR64 (+ bảng base reloc DIR64), ADDR32NB, REL32 và REL32_1..5, SECTION, SECREL. `.pdata` sắp theo
  BeginAddress sau khi vá (bộ unwinder tìm nhị phân); `.xdata` giữ nguyên → SEH, handler tràn ngăn xếp, unwind đúng.
  TLS: directory (data dir 9) lấy từ `_tls_used` của mingw `tlssup`; callback `.CRT$XL*`. `__CTOR_LIST__`/`__DTOR_LIST__` là
  bảng rỗng `{0, 0}` (chương trình dùng `.ctors` thì `Err`), `__ImageBase`/`__image_base__` do linker định nghĩa.
- **arm64:** relocation dữ liệu quy về loại x64 tương ứng ngay khi đọc object; relocation trong lệnh (BRANCH26/19/14, PAGEBASE_REL21, REL21,
  PAGEOFFSET_12A/12L, SECREL_*) dùng chung phần vá trường lệnh với ELF (`aarch64.rs`), cộng offset đã có sẵn trong lệnh; giá trị không vừa
  thì `Err`, không cắt bớt. Thunk là `adrp; ldr; br` (16 byte), entry `.pdata` 8 byte. Đã đối chiếu 2.292 lệnh của một chương trình C
  (thread, TLS, printf, số thực) với bản lld trên cùng đầu vào: cùng đích, cùng danh sách hàm nhập.
- **Căn lề TLS:** ghi mức căn lề lớn nhất của các section `.tls` vào `Characteristics` của thư mục TLS như lld; thiếu nó, biến
  `_Alignas(64) _Thread_local` của thư viện C có thể nằm lệch.
- **DLL** (`link_dll`): bảng export nằm cuối `.rdata`, tên xếp theo byte vì trình nạp tìm nhị phân; mọi hàm export là gốc của GC section; ảnh nền
  0x180000000, cờ `IMAGE_FILE_DLL`, điểm vào `DllMainCRTStartup` với CRT học từ `zig cc -shared -v`. Dùng cho module Python `--release` trên
  Windows: `python3.dll` được mô tả bằng `ImportLib` nên không cần `zig dlltool`, và chỉ `PyInit_<module>` ra ngoài.
- **Dữ liệu nhập từ DLL** (`ImportLib::data`, import lib loại DATA) chỉ có tên `__imp_x`. Gọi thẳng `x` là lỗi link, vì nếu tạo thunk như với hàm
  thì chương trình sẽ đọc mã máy như dữ liệu.
- **Header:** ảnh nền 0x140000000, DllCharacteristics = `HIGH_ENTROPY_VA | DYNAMIC_BASE | NX_COMPAT | TERMINAL_SERVER_AWARE`
  (0x8160), `LARGE_ADDRESS_AWARE`, subsystem console, stack 16 MB reserve (như `-STACK:16777216` của zig: đệ quy vô hạn thành
  panic chứ không crash). TimeDateStamp = FNV-1a của ảnh (kiểu `/Brepro`). Không có DOS stub; PE header ở 0x40.
- **Không làm (MVP):** debug info/PDB, cookie GS riêng (dùng
  `__stack_chk_*` của thư viện), pseudo-reloc auto-import của mingw cho dữ liệu DLL không `dllimport`.
- **Kiểm tra** (`crates/dg-link/tests/pe.rs`, cần zig đã cài; bỏ qua có thông báo nếu không): đầu vào của các test CRT lấy đúng từ
  dòng `lld-link` mà `zig cc -v` in ra, link bằng linker này rồi chạy EXE và so stdout/stderr/mã thoát với EXE do lld link:
  chương trình tự do chỉ dùng kernel32, mingw CRT (printf/malloc/qsort), `_Thread_local` + `CreateThread`, C sinh ra từ
  `dg emit-c` (`tests/pe_fixtures/*.c`: 01_arithmetic, 51_thread_scope, a56_net_refused với ws2_32, ms_stack_overflow);
  đọc header PE bằng parser riêng (DYNAMICBASE, HIGHENTROPYVA, NXCOMPAT, thư mục reloc/pdata/IAT/TLS), kích thước mẫu TLS bằng lld,
  link hai lần cho cùng byte. Lỗi đã gặp: thứ tự `.tls` sai làm mẫu TLS ngắn → hỏng bộ nhớ chập chờn theo môi trường.

## Đợt xử lý giới hạn L1 (04/12/2026)

- **Module người dùng:** `import util` → `util.dg` cạnh file chính (chạy một file) hoặc `src/util.dg`
  (project); `import game.world` → `game/world.dg`, dùng `world.f`. Frontend nhận callback nạp module
  (`compile_with`/`analyze_with`); `main.rs`/`lsp.rs` đọc file. Lỗi: vòng lặp import, thiếu file, trùng tên std.
- **`ref struct` chứa tham chiếu:** field `item: ref T`; tạo bằng `let v = View(item=first(xs))` (bất biến,
  đối số là lời gọi `-> ref`), khóa gốc của đối số tới lần dùng cuối; field chỉ đọc; không `inout`.
- **Nguồn gốc của view (26/12/2026):** compiler ghi cho mỗi biến giữ view (kiểu chứa field `ref`, kể cả lồng trong `ref struct` khác, tuple, `Task`)
  tập nguồn nó mượn. Một nguồn là *ô nhớ của biến* `x` (view trỏ vào chính `x`) hoặc *xuyên qua view* `x` (view trỏ tới thứ `x` đang mượn).
  - `return v` hợp lệ khi mọi nguồn của `v` là tham số mượn non-Copy duy nhất của hàm; tham số đó là view thì phải *xuyên qua* nó, không trỏ vào field thường
    của nó. Nhờ vậy nơi gọi chỉ cần giữ khóa của nguồn cũ: `d = skip(c, 1)` không khóa `c`, nên `c = d` viết được.
  - `w = v` hợp lệ khi nguồn của `v` nằm trong nguồn của `w` lúc khai báo; khóa của `w` đã phủ chúng tới lần dùng cuối của `w`.
  - View chỉ được tạo hoặc nhận từ lời gọi trong `let`, `return` hoặc phép gán, và nguồn không được sửa hay move trong cùng biểu thức.
  - Lambda, `async fn` và hàm dùng như giá trị không trả được view, vì nơi gọi không biết nguồn.
  - Ngoài `unsafe:` có thể gây UB không? Không: view không sống lâu hơn nguồn (trả về và gán đều kiểm nguồn), nguồn không đổi khi view còn dùng (khóa), và
    trường hợp compiler không biết nguồn thì bị từ chối. Test: `tests/run/b90_*`, `b91_*`, `tests/fail/ms_view_*`, `tests/panic/view_reassigned_to_shorter_list`.
- **Khóa của `let r = f(x)` (25/12/2026):** `x` bị khóa (không sửa, không move) tới hết câu lệnh cuối cùng của khối còn nhắc tới `r` hoặc tới một biến có thể
  giữ tham chiếu lấy từ `r` (`let s = g(r)`, `View(item=..)`, bản chép của `View`); `borrowck::Loan`. Kiểu giữ được tham chiếu là mọi kiểu không chắc chắn
  là dữ liệu thuần; `r` nằm trong lambda, hoặc được gán vào biến có kiểu như vậy, thì khóa tới hết khối. Ngoài `unsafe:` có thể gây UB không? Không: sau câu lệnh
  đó không còn tên nào chạm được tới tham chiếu, và tham chiếu không có mã hủy. Test: `tests/run/b80_*`, `tests/fail/ms_borrow_*`.
- **`xs.split_half() -> (list[T], list[T])`:** nửa đầu `len/2` phần tử (bảng builtin).
- **Panic trong callback C:** wrapper bắt panic, trả 0 cho C, bỏ qua các lần gọi callback sau; khi lời gọi
  `c_abi` bao ngoài trả về thì ném lại panic với thông báo gốc (exit 101).
- **str:** chuỗi heap có header `[rc][cap][bytes]`; `s += x` nối tại chỗ khi sở hữu duy nhất.
- **Linker:** `dg-link` sinh static-PIE (rcrt1.o + `R_X86_64_RELATIVE`, RELRO, BIND_NOW) cho debug linux-x64.
- **Cache:** `~/.dg` nếu ghi được; không thì `dg-<uid>` trong thư mục tạm, phải thuộc chính người dùng và chỉ người đó vào được (Windows: `%TEMP%\dg-cache`); không
  có cả hai thì báo lỗi. Không bao giờ dùng thư mục nằm cạnh mã nguồn: cache được tin tưởng, nên một repo lạ có thể kèm sẵn chương trình cho `dg` chạy.

## Script build + `[host-deps]` (S11, 04/12/2026)

Khóa mới của `dg.toml` (`crates/dg/src/cdeps.rs`, `script.rs`):

```toml
[c-deps.gen]
path = "csrc"
script = "gen.dg"           # tương đối trong thư mục gốc của dep; dg chạy trước khi biên dịch dep
sources = ["user.c", "gen/answer.c"]   # có thể là file do script sinh

[permissions.gen]            # BẮT BUỘC cho mọi dep có script (và `[permissions.build]` cho `[build] script`)
read  = ["in"]               # tương đối trong thư mục gốc của dep, không `..`
write = ["gen"]
env   = ["TARGET_OS"]        # chỉ các biến này tới được script (TARGET_OS luôn do dg đặt)
run   = ["git", "protoc"]    # lệnh `build.run` được chạy: tên trần, so khớp chính xác, không đường dẫn

[build]
script = "tools/gen.dg"     # script mức project (thư mục gốc = project)

[host-deps]                  # dùng header/thư viện của máy host (đặc tả §11)
system   = ["x11", "gl"]     # x11 xrandr xi xinerama xcursor gl m dl pthread rt → -l<lib>
include  = ["/usr/include"]  # đường dẫn tuyệt đối; thêm vào -I của dep và của `import c`
libs     = ["m"]
lib_dirs = ["/usr/lib"]      # -L
```

- Script là chương trình Dungeon biên dịch cho host, chạy như tiến trình con (`toolchain::run_script`:
  `env_clear` + chỉ biến trong `env`, cwd = thư mục gốc của dep, stdin đóng, stdout/stderr in ra stderr).
  Không có API mạng. Nguồn bị kiểm tra chặt: chỉ được `import build` (không `import c`, `std.*`,
  `unsafe:`, `@extern`, `@export_python`); script chỉ gồm một file. `import build` (không phải
  `import std.build`: tránh sửa front end) là module `build` do dg chèn: `read_text(path) -> str`,
  `write_text(path, s)`, `list_dir(path) -> list[str]` (sắp xếp), `env(name) -> str`, `args() -> list[str]`
  (`[target os]`). Mọi thao tác kiểm tra LÚC CHẠY trong C sinh ra (grant nhúng sẵn): chuẩn hóa từ vựng
  (`.`, `//`, `..` lùi một cấp; thoát khỏi gốc, đường dẫn tuyệt đối, `\` và `:` bị từ chối), rồi phải bằng
  hoặc nằm dưới một grant theo từng thành phần; sai → panic `quyền bị từ chối: <thao tác> `<path>` (...)`.
  Symlink: trước khi chạy dg từ chối nếu có symlink trong (hoặc trên đường tới) vùng được cấp quyền;
  script không tạo được symlink.
- `run` (khóa của `[permissions.<x>]`, `run = ["git", "protoc"]`): tên lệnh TRẦN (chữ, số, `_ . + -`, không đường
  dẫn, không `/ \ :`), sai → lỗi dg.toml `` `run` có giá trị không hợp lệ ``. Module `build` có thêm
  `build.run(cmd: str, args: list[str]) -> int` (mã thoát; không phải mã 0 vẫn là giá trị trả về, panic chỉ khi
  không được phép hoặc không chạy được). KIỂM TRA LÚC CHẠY trong C sinh ra (danh sách nhúng sẵn như `read`/`write`):
  `cmd` phải BẰNG một mục (so khớp chính xác; `./git`, `/usr/bin/git`, `git.exe` đều bị từ chối), nếu không panic
  `quyền bị từ chối: chạy `<cmd>` (chưa được cấp quyền | chỉ cho phép: `git` ...)` (động từ tiếng Việt `chạy`,
  như `đọc`/`ghi`). Không qua shell (`posix_spawnp` / `CreateProcessW` với luật trích dẫn MSVCRT như `std.process`;
  `.bat`/`.cmd` bị từ chối trên Windows, PATH không tìm thư mục hiện tại), tiến trình con thừa hưởng cwd và môi
  trường đã bị giới hạn của script (muốn tìm `git` thì phải cấp `env = ["PATH"]`), stdin rỗng, stdout của con đi vào
  stderr như `print` của script. Con chạy trong thời gian của script nên bị tính vào `timeout`. Script
  kết thúc, hết hạn, hoặc `dg` bị dừng (Ctrl+C, SIGTERM, SIGHUP) thì mọi tiến trình script đã tạo đều bị giết: Windows Job Object, POSIX nhóm tiến trình
  (`toolchain::script_group`); con tự tách nhóm (`setsid`) thì thoát được trên POSIX. Cài đặt: `script.rs`
  (`BUILD_DG`, `BUILD_C`, `generate_with_run`), `cdeps.rs` (`Manifest.runs`); test: `script.rs` `run_tests`,
  `cdeps.rs` `run_grant_tests`, `crates/dg/tests/script_run.rs`.
- Dep `url` có script ghi vào bản nguồn trong cache dùng chung (key đối tượng gồm hash script). LSP
  (offline) không chạy script.
- `[host-deps]` đánh dấu project không cross-compile được: build/run/test cho target ≠ host → lỗi
  `project dùng [host-deps]: không còn cross-compile được ...`; cùng host → cảnh báo một lần mỗi lần build.

### Đợt L2b: target glibc, raylib Linux, hoàn thiện S11 (04/12/2026)

- **Target glibc:** `linux-x64-gnu` (`x86_64-linux-gnu.2.31`) và `linux-arm64-gnu` (`aarch64-linux-gnu.2.31`).
  glibc 2.31 (Ubuntu 20.04 / Debian 11) là bản cũ nhất còn phổ biến nên binary chạy được trên mọi distro
  mới hơn. Khác musl: liên kết động (có PT_INTERP, `libc.so.6`), vẫn đủ cờ S16 (PIE, RELRO+BIND_NOW,
  noexecstack, stack-protector). Host mặc định vẫn là target musl. `[host-deps]` coi target cùng os+arch
  với máy chạy dg là "cùng host" (không phân biệt musl/glibc) nên `dg build --target linux-x64-gnu`
  hoạt động trên Linux/WSL; trên Windows/macOS vẫn là lỗi cross-compile.
- **`[host-deps]` theo hệ điều hành:** `[host-deps.linux]` (cũng `windows`, `macos`, `wasi`) có cùng khóa với
  `[host-deps]`, chỉ gộp khi manifest được đọc cho os đó (như `[c-deps.x.linux]`), nên một project đa nền tảng
  như `examples/raylib_game` không bị buộc dùng X11 trên Windows.
- **Header host đặt SAU header zig:** các thư mục `include` của `[host-deps]` được truyền bằng `-idirafter`
  (không phải `-I`): `/usr/include` của host không được che `stdint.h`/`stdio.h` của libc mà zig đi kèm
  (nếu không glibc 2.39 của host kéo theo `__isoc23_*` không có trong glibc 2.31).
- **Script build:** `import std.build` (dg thay bằng module `build` được chèn; `import build` cũ vẫn chạy);
  script `import` được file `.dg` anh em trong cùng thư mục (`import helper`, `import util.nums`), mỗi file
  chịu đúng luật hạn chế như script (không `import c`/`std.*` khác/`unsafe:`; tên không được là
  `std`/`c`/`prelude`/`build`/`script`; chỉ trong thư mục của script, không `..`). Dep `url` có script: dg chép
  cây nguồn từ cache dùng chung sang `<project>/build/c-deps/<dep>-<id>/` rồi chạy script ở đó; cache nguồn
  không bao giờ bị ghi. Giới hạn tiến trình script: `[permissions.x] timeout = <giây>` (mặc định 60) và
  `memory = <MB>` (mặc định 1024); quá giờ thì bị kill ("vượt quá thời gian"), quá bộ nhớ thì lỗi "vượt giới
  hạn bộ nhớ". Windows: Job Object (`PROCESS_MEMORY`, `KILL_ON_JOB_CLOSE`); Linux 64-bit: `RLIMIT_AS`;
  macOS: không có `RLIMIT_AS` thật nên `dg` đo `phys_footprint` của từng tiến trình trong nhóm mỗi 10 ms và giết cả nhóm khi vượt
  (vượt được trong tối đa một nhịp đo).

## Đợt xử lý giới hạn L2b — trait có tham số kiểu, `+ Send`, in giá trị chứa `fn` (04/12/2026)

- **Trait có tham số kiểu:** `trait From[T]: fn from(x: T) -> Self`; `impl From[int] for Meters:`; bound
  `[U: From[int]]`. `Self` dùng được trong chữ ký của trait và của method trong `impl` (là kiểu đang
  `impl`). Một kiểu có thể `impl` cùng trait với nhiều bộ đối số; method của các impl đó được giữ ở
  `AdtDef.gmethods` (tên → danh sách `(trait, đối số, fn)`), không nằm trong `methods`.
  `AdtDef.traits` giờ là `(TraitId, đối số)`; `Bound::Trait(TraitId, Vec<Ty>)`.
- **Nhất quán (coherence):** hai `impl` cùng trait, cùng kiểu, cùng đối số (so bằng nhau theo cấu
  trúc, đối số có thể chứa generic của impl) → lỗi ``X đã được impl cho Y``. Không kiểm chồng lấn giữa
  impl có generic khác nhau. Chữ ký method trong impl của trait có tham số phải đúng bằng chữ ký trait sau
  khi thay `T` và `Self` (kiểu tham số, chế độ, kiểu trả về), nếu không → ``không khớp chữ ký``.
- **Chọn method theo đối số kiểu:** `x.m(..)` / `A.m(..)` / `U.m(..)` (gọi qua tham số generic có bound,
  hoặc `A.m(..)` trực tiếp cho method không có `self`). Thứ tự: (1) trong thân generic đã đơn hình hóa, bound
  của generic mà kiểu đó khởi tạo; (2) kiểu các đối số (thử unify trên bản sao, không ràng buộc gì);
  còn >1 ứng viên → lỗi "mơ hồ" (vd. hai impl chỉ khác kiểu trả về `Conv[int]`/`Conv[str]` mà gọi
  `m.conv()` trực tiếp; qua `fn f[C: Conv[int]](c: C)` thì rõ). Thân generic kiểm một lần với `Param` (chữ
  ký lấy từ trait, thay đối số bound) rồi từng bản đơn hình hóa như cũ, nên đơn hình hóa không đổi.
  (Ba giới hạn từng ghi ở đây, xem mục "Hoàn thiện trait có tham số kiểu" ngay bên dưới, đã được bỏ.)
- **Hoàn thiện trait có tham số kiểu (06/12/2026):** ba giới hạn trên đã bỏ.
  1. *Method mặc định:* method có thân trong `trait Show[T]:` được đơn hình hóa cho từng `impl` không override (như
     trait thường), kèm `FnDef.aliases`: `Self` và tên tham số của trait đứng cho kiểu/đối số của impl, dùng được trong
     chữ ký lẫn thân (`let v: T = ...`, `T.zero()`, `Self.zero()`; `Globals.alias` bật trong `add_fn` và `check_fn`).
     Tên generic riêng của impl bị ẩn (`'T`) vì thân viết trong phạm vi của trait. Thân gọi được method khác của trait
     qua `self.m()`.
  2. *Bound trên tham số của trait:* `trait Sum[T: Num]` (`TraitDef.bounds`). Mỗi đối số trait phải thỏa bound (thay đối số
     vào bound có tham chiếu `T`): kiểm lúc `impl Sum[X] for ..` và ở bound `[S: Sum[X]]` của hàm, sau khi mọi impl đã biết
     (`Globals::bound_ok`, dùng chung với kiểm bound lúc gọi). Lỗi: ``kiểu `X` không thỏa ràng buộc `T: Num` của trait `Sum` ``.
  3. *`impl Trait for W[int]`:* đối số của `impl` phải toàn tên generic mới hoặc toàn kiểu cụ thể (trộn → lỗi; `impl W[int]:`
     không trait vẫn chưa hỗ trợ). `AdtDef.traits` và `gmethods` mang thêm mẫu đối số ADT (rỗng = mọi instance);
     method của impl cụ thể (và method mặc định của chúng) luôn nằm ở `gmethods`, `find_method` lọc theo kiểu đối số của
     receiver (thử unify trên bản sao). Coherence: hai impl cùng trait chồng lấn (đối số trait và mẫu đối số có thể trùng, `Param`
     khớp mọi thứ) → lỗi ``chồng lấn``; trùng hệt vẫn là ``đã được impl``. Hạn chế còn lại: không impl cho instance
     "nửa cụ thể" (`W[int, T]`); chồng lấn xét thô (`W[T, T]` coi như khớp mọi cặp); method tĩnh `W.f()` trên impl cụ thể
     không có receiver nên chỉ chọn được nếu chỉ một impl có `f`.
- **Method trait nhận tham số `fn`:** `fn each(self, f: fn(int))` gọi được qua bound lẫn trên kiểu cụ thể (đối số
  lambda/tên hàm theo luật tham số `fn` mượn); trước đây qua bound lambda bị kiểu hóa như closure thoát.
- **`Send` chính xác cho closure:** kiểu closure có thêm bit Send, viết `fn(A) -> R + Send` (AST
  `TypeExpr::Fn.send`; front `Ty::Clo(params, ret, send)`). `+ Send` gắn vào `fn` gần nhất, bọc ngoặc kiểu
  trong để tránh nhập nhằng. Luật: (a) lambda viết chỗ cần kiểu `+ Send` chỉ được bắt giá trị `Send` (kiểm
  lúc tạo); (b) `let f = fn...` (bất biến) đổi được sang `+ Send` nếu mọi biến nó bắt đều `Send` (đệ quy như
  trước); (c) mọi giá trị khác (tham số, trả về, phần tử list, field) chỉ là `+ Send` khi kiểu tĩnh của nó đã
  là `+ Send`, nếu không là lỗi kiểu (chiều ngược `+ Send` → thường luôn được); (d) `Clo` thường vẫn không
  `Send`; `Clo + Send` `Send`, nên struct có field `+ Send` cũng `Send`. Hai `Clo` unify chỉ khi cùng bit
  (bất biến trong generic/list lồng; chỉ chỗ giá trị gặp kiểu mong đợi mới đổi chiều `Send` → thường, hoặc
  chứng minh `let f`). Đúng đắn: bit chỉ bật được qua (a) hoặc (b), không có đường nào bật bit cho giá trị chưa
  kiểm. Chỉ `let` bất biến được theo dõi (`var f` có thể bị gán lại). Danh sách literal gặp `list[fn(..) + Send]`
  kiểm từng phần tử. `+ Send` không dùng cho tham số `fn` mượn (lỗi). IR không đổi (bit chỉ ở front).
- **In/format giá trị chứa `fn`:** `print`/f-string của struct, enum (payload), tuple, list, dict có `fn` ở
  bất kỳ đâu (đệ quy qua field/variant) là lỗi biên dịch ``không in được giá trị kiểu X``.
- **LSP:** file không có `fn main` (kể cả trong `when`) mở riêng được phân tích bằng `Mode::Library`:
  như `Normal` nhưng thiếu `main` không là lỗi; không bao giờ build/chạy (`Output.program.entry` là giá
  trị giữ chỗ 0).
- **Cộng thêm ngoài front/parse:** `dg-ast`: `TypeExpr::Fn { send }`. Không đổi `dg-ir`.

## std.json và vị trí nguồn trong panic (bước 5.1 / 5.2, 04/12/2026)

### std.json (`import std.json`, `crates/dg-front/std/json.dg`, thuần Dungeon)
- `enum Value: Null, Bool(bool), Num(float), Str(str), Arr(list[Value]), Obj(dict[str, Value])` (đệ quy qua list/dict
  được phép), `struct Error: msg: str, line: int, col: int` (dòng/cột 1-based, cột đếm ký tự Unicode).
- `json.parse(s) -> Result[json.Value, json.Error]`: JSON chuẩn (RFC 8259), `\uXXXX` kể cả cặp surrogate (nửa đơn
  lẻ → lỗi), ký tự điều khiển trần trong chuỗi → lỗi, không nhận `01`, `1.`, `+1`, dấu phẩy thừa; lồng tối đa 512
  tầng (256 trên đích JavaScript và WASM); khóa trùng: giữ vị trí đầu, giá trị cuối. Số là `float` (dùng `str.parse_float`).
- `json.to_str(v) -> str`: gọn (không khoảng trắng), thứ tự khóa = thứ tự chèn; số nguyên giá trị in không có `.0`;
  NaN/inf → `null`; chỉ escape `" \ \n \r \t` và điều khiển < 0x20 (`\u00XX`), còn lại UTF-8 nguyên. `json.describe(e)`
  → "JSON lỗi ở dòng L, cột C: <msg>". Không có pretty-printer.
- Test: `tests/run/90_json_roundtrip`, `91_json_errors`, `92_json_large` (tài liệu > 1 MB), ví dụ `examples/12..14`
  (đếm từ, tổng cột CSV, todo JSON; dữ liệu cố định) được sao vào `tests/run/93..95`.

### Vị trí nguồn trong panic (5.2)
- `ir::Builtin::SetLoc(loc: str literal "file:line:col") -> unit`: **dấu hiệu lúc biên dịch**, không bao giờ chạy và
  không sinh mã (như `Location` của Rust: vị trí là hằng tĩnh, chỉ đi theo đường lỗi). Nó đặt vị trí cho các thao
  tác theo sau trong cùng một đoạn thẳng; đoạn kết thúc ở đầu/cuối mọi khối lồng. Front (`lower.rs`, `Lx::emit`) chèn nó
  trước mọi lệnh có thể panic (số học có kiểm tra, ép kiểu, chỉ số, builtin, gọi hàm, `panic`/`assert`) với span của
  biểu thức/câu lệnh đang hạ; bỏ qua nếu cùng vị trí đã đặt trong cùng đoạn. Đường dẫn được chuẩn hóa (`SourceMap::loc_name`):
  tương đối với gốc project (có `dg.toml`: `src/main.dg`, `src/util/parse.dg`) hoặc với thư mục của file chính
  (file đơn: `x.dg`, `sub/m.dg`), dấu `/`; `<std>/json.dg` cho std — không phụ thuộc cách gõ đường dẫn hay cwd nên
  build tái lập (lỗi biên dịch vẫn in đường dẫn như người dùng gõ). Biến thể IR còn tồn tại (thay vì thêm
  trường vị trí vào từng `Rvalue`/`Place`) chỉ để front và các backend không phải đổi cấu trúc IR.
- Backend nhúng vị trí vào chính thao tác: C truyền chuỗi literal làm đối số cuối `L` của các helper có thể panic
  (`dg_add_i64(a, b, L)`, `dg_idx`, `dg_cast_*`, `dg_str_at`, `dg_remove_K`, `dg_dat_K`, `dg_panic_str`, ...);
  Cranelift: nhánh lạnh của kiểm tra inline gọi `dg_w_panic_*(…, loc)` với con trỏ tới chuỗi trong data, wrapper C của
  Builtin/Bin/Un/Cast/Call nhận `L` cuối; JS: đối số cuối của `i64.add(a, b, L)`, `idx`, `cast_n`, `s_at`, ... Đường
  thành công không ghi gì (đo: fib release C-backend về lại ~1.4x C, trước đó ~2x vì mỗi lệnh ghi hai biến TLS).
- Ngoại lệ có chủ ý: vài hàm runtime không inline panic sâu bên trong mà không có tham số `L` (hàm `extern_c` như
  `random`/`io`, `Channel.recv`, `spawn`). Chỗ gọi chúng (và chỉ chúng) gán `dg_loc_p`/`curLoc` ngay trước lời gọi;
  `dg_panic_bytes`/`dg_panic_cstr` đọc biến đó. `hết bộ nhớ` (`dg_panic_oom`) cũng vậy: lệnh nào cấp phát thì ghi biến đó
  trước khi cấp phát; `push`, `insert`, `extend`, chèn dict và nối chuỗi chỉ ghi ở nhánh phải nới bộ nhớ, nên đường nóng
  không đổi. Khung của `async fn` do hàm khởi tạo cấp phát mà hàm đó không có vị trí riêng, nên nơi gọi (mọi lời gọi trả `Receiver`) ghi biến đó trước.
  Test: `crates/dg/tests/oom_location.rs` (backend C, Cranelift và LLVM, build với `DG_ALLOC_BUDGET`).
- In ra (C `dg_panic_at`, JS `panic`): dòng 1 giữ nguyên `panic: <msg>`, dòng 2 mới `  tại <file>:<line>:<col>`.
  Cùng một runtime cho C, Cranelift, `--release` và JS nên byte-giống nhau.
  Cột = đầu biểu thức/câu lệnh gây panic (chỉ số/trường đọc ngầm trong `return xs[i]` báo đầu câu lệnh).
- Backtrace tên hàm: xem "Backtrace khi panic" bên dưới. Panic trong callback
  C được bắt (lưu cả `L` vào `dg_cb_loc`) và ném lại với đúng vị trí đó khi lời gọi C trở về; Python chỉ báo thông điệp.
- Test: `tests/panic/60..63` (`# expect-panic: .dg:dòng:cột`, hợp cả đường dẫn tuyệt đối của test jsgen), mọi ca cũ trong `tests/panic` giữ nguyên chuỗi con.

## Nợ nhỏ đã trả (06/12/2026)

- **Gốc project:** `dg build/run/test/check/emit-c` không có `file.dg` tìm `dg.toml` gần nhất từ cwd đi lên
  (`enter_project_root` trong `main.rs`: chuyển cwd về gốc, nên `src/`, `build/`, `dg.lock` và vị trí panic đều
  tương đối so với gốc → build từ thư mục con byte-identical với build từ gốc). `-o` tương đối được hiểu theo
  thư mục người dùng đang đứng; chương trình chạy bằng `run`/`test` vẫn chạy ở cwd ban đầu (`exec_path`). Có
  `file.dg` thì chế độ một file như cũ. Test: `crates/dg/tests/project_root.rs`.
- **Lỗi bound của helper prelude:** `xs.sort()` / `contains` / `index_of` với kiểu không `Ord`/`Eq` báo
  "`sort()` trên `list` cần kiểu phần tử so sánh được (`Ord`); `T` không phải `Ord`" (không lộ `__list_sort`),
  kèm help dùng `sort_by`. Test: `tests/fail/s52_*_message.dg` (dòng 2 `# hint:` là nguyên văn thông báo).
- **`fs.rename` nguyên tử trên Windows:** `MoveFileExW(REPLACE_EXISTING | WRITE_THROUGH)` thay cho xóa đích rồi đổi tên
  (POSIX `rename`, JS `renameSync` vốn đã nguyên tử). Test: `tests/run/std_fs_rename_replace.dg`.
- **Đặc tả:** mục 3.1, 9, 10.1, 10.2, 11 và F19–F24 ghi các cú pháp/tính năng đã có nhưng chưa có trong đặc tả.

### Backtrace khi panic (bước 5.2, chuỗi hàm)
- Chỉ **build debug** (`dg run/build/test` không `--release`, cả backend C lẫn Cranelift, và đích JS). `--release` không
  có ngăn xếp bóng: không tốn gì trên đường thành công (đo `bench/run.sh`: tỉ lệ fib/dictcount không đổi, trong nhiễu).
- Sau dòng `  tại <loc>`, mỗi frame một dòng, trong cùng trước:
  ```
  panic: chia cho 0
    tại x.dg:3:12
    trong chia (x.dg:3)          <- hàm đang panic, dòng của vị trí panic
    gọi từ main (x.dg:8)         <- mỗi hàm gọi, dòng của lời gọi đang chạy
  ```
  Tối đa 20 dòng; một dãy frame y hệt nhau (đệ quy) gộp thành một dòng + `  … lặp lại thêm N lần`; phần còn lại
  `  … N khung nữa`. Tên hàm = `ir::Func.name` (`main.lambda0`, `Shape.area`, `largest[Shape]`).
- Cơ chế (C): `DG_BT` do `dg_cgen::emit_c_debug` / `emit_helper_unit` định nghĩa; nếu không, các macro `DG_BT_*` rỗng
  (release dùng `emit_c`, cùng mã). Mỗi thread có vòng 64 phần tử `{tên hàm, call-site}` (TLS) và bộ đếm độ sâu. Hàm gọi
  `DG_BT_ENTER("tên")` ở đầu và `DG_BT_LEAVE()` ở **mọi** `return`/cuối hàm unit; chỗ gọi (`Call`, `CallFn`) gán
  `dg_bt_site_v = "file:line:col"` ngay trước lời gọi (lấy từ `SetLoc` có sẵn), callee `ENTER` đọc rồi xóa nó, nên hàm
  được runtime/C gọi (callback, thread) không có site. Panic không bao giờ trở về nên `?`/break/return sớm luôn cân bằng.
  Chỉ đường panic định dạng (`dg_bt_fmt`). Vòng 64 nghĩa là đệ quy sâu vẫn in đúng 20 dòng trong cùng + số khung còn lại.
- Cranelift: `compile_func` gọi `dg_bt_enter(tên)` ở đầu, `dg_bt_leave()` trước mỗi `return`, `dg_bt_site(loc)` trước
  lời gọi trực tiếp / `CallFn` (hàm bọc không tĩnh trong helper unit); cùng runtime C nên stderr byte-giống (`clif_diff`).
- JS: `bt_in(tên)` / `BT_N--` / `btSite` trong `rt.js`, cùng thuật toán và văn bản như `dg_bt_fmt`.
- Thread: mỗi thread có ngăn xếp riêng nên backtrace panic trong thread dừng ở closure gốc của thread (không có frame của
  thread cha). Callback C: `dg_cb{id}` lưu độ sâu trước `setjmp`, khôi phục sau `longjmp`; backtrace của panic bị bắt được
  định dạng ngay lúc panic (`dg_cb_bt`) và in khi ném lại; frame được gọi từ C không có `(file:line)`. Python
  (`--python`) và build script (`emit_c`) không có backtrace (panic chỉ thành thông điệp / chưa cần).
- shortcut: frame cũ hơn 64 chỉ được đếm, không in tên (không cần cho giới hạn 20 dòng).
- Test: `crates/dg/tests/backtrace.rs` (lồng nhau, đệ quy gộp, đệ quy 10000 tầng, > 20 frame khác nhau, closure,
  early return/`?`/break, thread, release không in), `tests/panic/66,67`, `tests/test_cmd/mixed.expected` (thêm dòng `trong`).

## Gói Dungeon (5.4)

`[deps]` kiểu `path` và `git`. Gói từ registry (`"@chủ/tên" = "^1.2"`), `dg update` và `dg audit`: xem mục registry bên dưới.

- **Khai báo:** `util = { path = "../util" }` (tương đối so với thư mục `dg.toml` khai báo nó) hoặc
  `util = { git = "https://github.com/o/r", tag = "v1.2.0" }` (cùng 4 host và cùng cách ra URL tarball như `[c-deps]`;
  `sha256` ghim tùy chọn). Tên gói: chữ/số/`_`/`-`, không được là `src`.
- **Gói:** thư mục có `dg.toml` (`[package] name` phải bằng khóa trong `[deps]`, `version`) và `src/`.
- **Ánh xạ module** (một không gian tên toàn cục): `import util` → `src/lib.dg`; `import util.parse` →
  `src/parse.dg`; `import util.a.b` → `src/a/b.dg`. Trong gói, module anh em cũng import bằng tên đầy đủ
  (`import util.parse`), module của gói phụ thuộc bằng tên gói đó. Module của project trùng tên gói → lỗi.
- **Bắc cầu:** `[deps]` của gói được giải tiếp (BFS). Cùng tên nhưng khác nguồn (thư mục path khác, hoặc URL/tag khác)
  → lỗi "hai nguồn khác nhau"; chỉ gói registry được chọn phiên bản bằng MVS. Gói từ git chỉ được phụ thuộc gói git, gói registry chỉ được
  phụ thuộc gói registry.
- **`dg.lock`:** mục `[deps.<tên>]` `url` + `sha256` (chỉ gói git, gồm cả gián tiếp), cạnh `[c-deps.*]`; mỗi bên giữ nguyên
  phần của bên kia khi ghi. Lần đầu: cảnh báo TOFU rồi ghi. Tải về sai hash → lỗi cứng trước khi giải nén.
- **Cache:** `~/.dg/cache/pkg/<sha256-của-archive>/`, giải nén an toàn (dùng `toolchain::extract`: không `..`, symlink),
  rồi "niêm phong": file `.dg-tree-sha256` (hash cả cây) + chỉ đọc (unix: cả thư mục). **Mỗi lần build** hash lại cây và
  so với dấu; lệch → lỗi cứng. Không có thư mục gói trong project. Mỗi file tải về tối đa 1 GiB, giải nén tối đa 4 GiB (c-deps cũng vậy).
- **S11:** gói có `[build] script` hoặc `[c-deps]` có `script` cần `[permissions.<gói>]` ở project GỐC (gói không tự cấp:
  `[permissions]` trong dg.toml của gói bị bỏ qua, `[host-deps]` là lỗi); quyền thừa cho gói không có script cũng lỗi. Có quyền:
  script chạy bằng đúng sandbox của c-dep. Gói gián tiếp cũng cấp quyền như vậy; quyền không ứng với gói nào trong đồ thị là lỗi.
  Quyền trùng tên với script của chính project gốc là lỗi (mỗi quyền thuộc một nơi). Gói từ git/registry nằm trong cache niêm phong,
  nên gói có script được chép sang `<project>/build/pkg/<gói>-<sha12>/` mỗi lần build rồi chạy ở đó; cache không bị ghi.
- **`[c-deps]` trong gói:** build như c-dep của project, tên trong `dg.lock` là `"<gói>/<dep>"`; `path` tính từ thư mục gói.
  Hai nơi dùng cùng URL thì biên dịch một lần, cấu hình khác nhau là lỗi.
- **S6:** `dg build` in `unsafe: N khối trong <file chính>` (project) và `unsafe: N khối trong gói <tên>` (mỗi gói N>0);
  `--deny-unsafe` áp dụng cho cả gói (lỗi trỏ vào `<gói>/src/...`).
- **Tái lập:** file của gói có tên ảo `<gói>/src/<đường dẫn trong gói>` (diag và vị trí panic), không có đường dẫn cache/máy.
  Test: build 2 lần, từ thư mục con, và ở thư mục khác → binary giống từng byte.
- **LSP (S15):** `pkg::offline_packages`: gói path và gói git đã có trong cache (qua dg.lock); không tải, không chạy script,
  không ghi lock, không kiểm hash cache. Chưa tải → diag "chưa được tải".
- **Project cũng là gói:** có `src/lib.dg` thì `import <tên-gói>.x` trong chính nó trỏ vào `src/x.dg`, nên gói build và test riêng được.
- **`url`:** `util = { url = "https://.../util-1.0.tar.gz", sha256 = ".." }` cho nơi lưu mã ngoài bốn host của `git`; tải, khóa, niêm phong như gói git.
- `[permissions]` trong dg.toml của gói bị bỏ qua khi nó là phụ thuộc (chỉ dùng khi build riêng gói đó); quyền vẫn chỉ do project gốc cấp.
- **Giới hạn:** tên file gói trong diag là tên ảo (không bấm mở được).

### Gọi thẳng crate Rust (`[rust-deps]`)

```toml
[rust-deps]
semver = "1"
kit = { path = "kit", features = ["fast"] }

[permissions.semver]
run = ["cargo"]
```

`import rust "semver"` đọc mô tả JSON của `rustdoc`, sinh hai nửa: module Dungeon (`<rust>/semver.dg`) và cầu nối viết bằng Rust an toàn, rồi `cargo` build cả hai thành
một thư viện tĩnh. Chỉ hàm chương trình dùng mới vào cầu nối cuối cùng. Mã: `crates/dg-cbind/src/rust/`, `crates/dg/src/rust_crate.rs`, `crates/dg-front/std/foreign.dg`.

- **Ngoài `unsafe:` có thể gây UB không?** Không, với điều kiện crate đúng như Rust hứa (hàm không ghi `unsafe` không gây UB với bất kỳ đối số nào). Hàm Rust `unsafe` không được
  nhập. Hàm bọc sinh ra là `@safe`, vì:
  - Mọi dữ liệu được sao chép qua ranh giới; không tham chiếu Rust nào lọt sang Dungeon. Kiểu mượn (`&str`, `Iter<'_>`, `Match<'_>`) thành bản sao tại lúc gọi.
  - Object Rust nằm trong bảng của thread tạo ra nó; Dungeon chỉ giữ một số. Số sai, đã đóng, đã chuyển đi, khác kiểu, của thread khác, hoặc đưa cùng object hai lần vào một lời gọi
    cần `&mut` đều panic, không đọc bộ nhớ nào.
  - Số được kiểm khoảng ở cả hai chiều; `enum` chỉ nhận giá trị có thật; độ dài mảng được kiểm.
  - Panic trong Rust bị bắt ở cầu nối và thành panic Dungeon, `task.catch_panic` bắt được.
  Phần `unsafe` bên trong crate thì `dg` không kiểm được: mỗi `import rust` được đếm như một khối `unsafe:` và `--deny-unsafe` từ chối.
- **Bộ nhớ:** object sống tới `close()`, tới khi bị chuyển vào một hàm nhận `self`, hoặc tới khi thread kết thúc. Quên `close()` trong vòng lặp dài là giữ bộ nhớ, không phải lỗi bộ nhớ.
- **S10:** `rust.lock` ở gốc project ghi phiên bản và hash (định dạng `Cargo.lock`); đưa nó vào git.
- **S11:** giống `cargo = true` bên dưới: `build.rs` và macro chạy với toàn quyền, nên cần `run = ["cargo"]` cho từng crate. Chỉ project gốc khai báo được `[rust-deps]`.
- **S15:** editor chỉ dùng kết quả đã có từ lần build trước, không chạy cargo.
- **Không nhập được** (lỗi nói rõ lý do khi chương trình dùng tới): hàm `async`, closure, hàm có tham số kiểu không suy ra được, trait, hằng, macro, `u128`. Crate chỉ gồm trait
  (`heck`, `sha2`) thì viết một crate nhỏ gọi nó và nhập bằng `path`.
- Mô tả JSON của `rustdoc` là phần chưa ổn định của Rust: đã thử tới định dạng 61 (Rust 1.100). Bản mới hơn vẫn thử đọc, chỉ báo lỗi khi không đọc được hàm nào.

### Gọi crate Rust qua header C (F13)

```toml
[c-deps.shapes]
path = "shapes"            # hoặc url / git + tag
cargo = true

[permissions.shapes]
run = ["cargo", "cbindgen"]
```

`import rust "shapes"` nhập `shapes.h` dưới tên `shapes` (đổi bằng `as`). `dg` build crate thành thư viện tĩnh cho đúng target (`cargo rustc --locked`), rồi link như mọi c-dep.
Header lấy từ `include` của crate nếu có sẵn `shapes.h`, không thì `cbindgen` sinh vào `build/rust/shapes/`.

- **Ngoài `unsafe:` có thể gây UB không?** Không: hàm Rust đi qua C ABI nên vẫn là hàm C, chỉ gọi được trong `unsafe:`; bọc `@safe` là việc của người viết.
  Panic Rust trong hàm `extern "C"` làm chương trình dừng ngay, không đi xuyên qua khung hàm Dungeon.
- **S11:** cargo chạy `build.rs` và macro của crate với toàn quyền của người dùng, không có sandbox như script build của `dg`. Vì vậy phải cho phép rõ bằng
  `run = ["cargo"]` ở project gốc; thiếu thì dừng trước khi chạy cargo. Editor không chạy cargo (S15), chỉ đọc header đã sinh ở lần build trước.
- **S10:** `--locked`, nên crate phải có `Cargo.lock` (cargo tự kiểm hash trong đó).
- Cần cargo trên máy và `rustup target add <triple>`; Windows x64 dùng `x86_64-pc-windows-gnu`, Windows arm64 dùng `aarch64-pc-windows-gnullvm`, wasm32 dùng `wasm32-wasip1`, Linux dùng musl (hoặc gnu khi chọn target `-gnu`).

### Gọi Python (F13, S9)

`import py "numpy.linalg" as la` sinh một module Dungeon với ba hàm `call(tên, [đối số])`, `call_named(.., {tên: giá trị})` và `get(tên)`, đều trả
`Result[python.Value, python.Error]`. Kiểu dữ liệu nằm trong `import std.python`. File `.py` của project đặt trong `src/` thì import được theo tên.

- **Ngoài `unsafe:` có thể gây UB không?** Phía Dungeon: không. Chỉ dữ liệu được sao chép qua lại (một chuỗi byte mỗi chiều), không có tham chiếu tới
  object Python nào lọt sang, nên không có con trỏ treo, không có đếm tham chiếu do người dùng quản, không rò; `python.Value` là giá trị thường nên thỏa `Send`.
  Trạng thái (model, kết nối...) giữ ở phía Python, trong một file `.py` của project. Mã Python và thư viện C của nó thì `dg` không bảo đảm được: vì vậy phải khai
  báo `[host-deps] python = "python3"`, mỗi lần build có cảnh báo, và mỗi `import py` được đếm như một khối `unsafe:` (`--deny-unsafe` từ chối).
- **Nạp:** lúc build `dg` chạy trình thông dịch đã khai báo (chế độ `-I`, chỉ project gốc khai báo được, tên trần hoặc đường dẫn tuyệt đối) để hỏi đường dẫn
  `libpython` và `sys.path` (kể cả venv), rồi ghi vào chương trình. Lúc chạy `dlopen`/`LoadLibraryExW` ở lần gọi đầu; thiếu thư viện là `Err(load)`, không phải
  lỗi khởi động. `dg check` và editor không chạy Python (S15). Chỉ dùng hàm thuộc stable ABI, Python 3.8 trở lên.
- **Thread:** mỗi lời gọi tự giữ và trả GIL, nên gọi từ `std.thread` hay `task.blocking` đều được; gọi thẳng trong hàm async thì chặn executor như mọi việc nặng.
- **Lỗi:** mọi ngoại lệ (kể cả `SystemExit`, `RecursionError`) thành `Err(Error(kind, msg))`; kết quả không phải dữ liệu là `TypeError`.
- **Tốc độ (windows-x64, Python 3.14):** khoảng 15 µs mỗi lời gọi; mảng một triệu số thực đi và về khoảng 25 ms (`Floats` chép nguyên khối).
- **Linux:** cần libc động, nên project có `python` tự chọn target `-gnu`. Không có ở `js`, `wasm32` và `dg build --python`.

### Registry và `dg audit` (5.4, phần 2)

Gói được tin qua ba lớp: tài khoản GitHub đăng nó (PR vào repo index), sha256 ghi trong index chỉ thêm không sửa, và `dg.lock` của
project. Không thêm chữ ký Ed25519 riêng: người dùng vẫn phải lấy khóa công khai từ chính repo index nên nó không chặn thêm kiểu tấn công nào.

- **Index tĩnh** (một repo GitHub, đọc qua HTTP; mặc định `https://raw.githubusercontent.com/Txuan2000/dungeon-registry/main/`,
  đổi bằng `[registry] index = "https://…/"` trong dg.toml gốc; chỉ https, riêng loopback cho phép http để test):
  - `index/<chủ>/<tên>.json`: `{"versions":[{"version":"1.2.0","url":"https://…tar.gz","sha256":"<64 hex của file tar.gz>",
    "deps":{"@chủ/tên":"^1"},"yanked":false}]}`. `deps` chỉ gồm gói registry và phải trùng `[deps]` trong dg.toml của tarball
    (lệch → lỗi). Tarball: một thư mục gốc, bên trong `dg.toml` (`[package] name` = phần `tên`, `version`) và `src/`.
  - `advisories/<chủ>/<tên>.json`: `{"advisories":[{"id","summary","severity","affected":["<1.2.0"],"fixed":"1.2.0"}]}`
    (`affected`: danh sách khoảng phiên bản, trúng khi một khoảng khớp). `advisories/git.json`: cùng dạng, mỗi mục có thêm
    `"url"` = url tarball trong dg.lock của gói git (khớp url thì báo). 404 = không có advisory.
- **Khai báo:** `"@chủ/tên" = "^1.2"`; dạng yêu cầu: `^1.2`, `1.2` (= `^1.2`), `~1.2`, `=1.2.3`, `>=1.2, <2` (phiên bản
  `x.y.z` số thuần, không pre-release). Tên module khi import là phần `tên`. Tên trần (`json = "1.2"`) vẫn lỗi.
- **MVS:** mỗi vòng gom yêu cầu của gốc, của gói path và của các phiên bản registry đang chọn (chỉ phần đến được), mỗi gói lấy
  phiên bản THẤP NHẤT thỏa mọi yêu cầu, lặp tới khi ổn định (tối đa 64 vòng). Phiên bản yanked bị bỏ qua trừ khi đã khóa trong
  dg.lock và còn thỏa. Không có phiên bản nào → lỗi "xung đột phiên bản" liệt kê từng yêu cầu và bên yêu cầu
  (`project`, `@a/b 1.0.0`) cùng các phiên bản index có. Gói path được phụ thuộc gói registry; gói git thì không; gói registry
  chỉ phụ thuộc gói registry. Hai gói cùng tên module → lỗi.
- **Tải và khóa:** tarball (https) kiểm sha256 của index TRƯỚC khi giải nén, niêm phong vào `~/.dg/cache/pkg/<sha256>/` như gói git.
  dg.lock: `[deps."@chủ/tên"]` `version`, `url`, `sha256`. Build thường dùng bản khóa nếu còn thỏa yêu cầu (không đụng mạng
  khi cache có; deps lấy từ dg.toml trong cache); không bao giờ nâng phiên bản đã khóa.
- **`dg update [@chủ/tên] [--index URL]`:** bỏ khóa (một gói hoặc tất cả) và chọn phiên bản MỚI NHẤT thỏa yêu cầu (khác build
  thường, nhưng vẫn chung ràng buộc của cả đồ thị); ghi lại dg.lock, in `cập nhật <gói>: a -> b`. Không chạy script gói.
- **`dg audit [--offline] [--index URL]`:** chỉ đọc dg.toml + dg.lock, không build, không chạy mã project. In mỗi khớp:
  `<id> [<severity>] <gói> <phiên bản>: <summary> (sửa ở: <fixed>)`, cuối cùng `audit: N lỗ hổng trong M gói` (exit 1) hoặc
  `audit: không có lỗ hổng (M gói đã kiểm)` (exit 0). Online ghi advisories vào `~/.dg/cache/advisories/`; `--offline` đọc
  cache (thiếu → cảnh báo, không tính là khớp).
- **LSP:** `offline_packages` giải gói registry từ dg.lock + cache, không mạng; chưa tải → "chưa được tải".
- **`dg publish @chủ/tên --url URL`** (`crates/dg/src/publish.rs`): kiểm dg.toml như một gói phụ thuộc, từ chối phiên bản đã có trong
  index, ghi `build/publish/<tên>-<bản>.tar.gz` và file index đã thêm mục mới. Không tải gì lên. Chỉ đóng gói dg.toml, `src/`, script build,
  thư mục C cục bộ, README/LICENSE/CHANGELOG, nên `.env` hay khóa để nhầm trong project không lọt ra; cùng nội dung cho cùng từng byte.
  Thêm `--submit` (`crates/dg/src/submit.rs`) thì tải tarball lên bản phát hành GitHub trong `--url` (bản đó phải có sẵn, `dg` không tạo tag), fork registry và mở PR chỉ sửa file index.
  Mọi lời gọi đi qua `gh` của người dùng, nên `dg` không giữ hay đọc token. Chạy lại thì đi tiếp từ chỗ dừng; file đã tải mà khác nội dung thì dừng, không ghi đè.
- File index luôn tải mới khi phải chọn phiên bản (cố ý không cache: build thường dùng dg.lock và không đụng mạng).
- **Kiểm PR đăng gói** (repo `dungeon-registry`, `scripts/check.py`, workflow `Check package`): `@chủ` là tài khoản mở PR hoặc tổ chức có người đó là thành viên công
  khai; phiên bản đã đăng chỉ đổi được `yanked`; tarball đúng sha256, tên, phiên bản, `deps` và không có đường dẫn thoát ra ngoài. Mã kiểm lấy từ `main`, token chỉ đọc.
- **Giới hạn:** workflow chạy theo bản trong PR (GitHub mặc định chặn `pull_request_target` trên repo công khai), nên người gộp phải thấy PR chỉ đụng `index/`; `--index` chỉ dành cho `update`/`audit`/`publish`, build dùng dg.toml.
- **Việc của người duy trì registry (repo `dungeon-registry`):** tạo repo, nhánh `main`, thư mục `index/<chủ>/` và
  `advisories/<chủ>/`, host tarball ở https (vd. GitHub release), ghi sha256 của file tar.gz vào index.

## async/await (5.5)

Bản tối thiểu của F16: ngôn ngữ lõi + executor một thread có timer. `std.net` TCP (mục dưới) cắm vào cùng vòng sự kiện.

### Ngôn ngữ (`import std.task`)
- `async fn f(a: A) -> T` (hàm cấp ngoài cùng hoặc method trong `impl`/`trait`, có hoặc không có thân mặc định; generic được; không async
  closure). Method async của trait: tham số thường là giá trị (như mọi `async fn`), `impl` phải cũng là `async fn`,
  lời gọi qua bound (`s.get(k)` với `S: Store`) chịu cùng luật chỗ gọi (`starts_task`: chỉ trên thread của executor). Test: `b81_*`. Gọi `f(x)` **chạy ngay** (đồng bộ) tới điểm treo đầu tiên như một hàm `async` của JS, rồi trả `task.Task[T]`
  (một "future" đã bắt đầu). `await h` đợi và lấy `T` (tiêu thụ `h`); chỉ viết được trong thân `async fn` (không trong
  lambda của nó). `?` dùng được trong `async fn` (kiểu lỗi theo `T` khai báo); `await f()?` = `(await f())?`.
- Điểm vào: **`async fn main()`** (không có `task.run`). `fn main()` thường vẫn như cũ; một `fn` thường không gọi được
  `async fn` (lỗi), chỉ `async fn` và lambda (cho `task.group`) mới gọi được.
- Tham số của `async fn` luôn **nhận theo giá trị** (task giữ đối số sau lời gọi): tham số không ghi gì được coi như
  `owned`; `inout` là lỗi; tham số kiểu `fn(..)` phải ghi `f: owned fn(..)`.
- `task.sleep_ms(ms: int) -> task.Task[()]`: timer bất đồng bộ.
- `await task.group(fn(g): ...) -> R`: nhóm có cấu trúc. Thân là lambda thường (nhận `g: task.Group`, Copy), có thể
  trả giá trị `R` (kể cả các `task.Task` do `g.spawn` trả về). `g.spawn(t: task.Task[T]) -> task.Task[T]` đăng ký task
  vào nhóm; sau khi thân chạy xong, `await task.group` đợi **mọi** task đã đăng ký (cả task do con đăng ký thêm vào cùng
  `g`) mới trả `R`. Task con không sống lâu hơn nhóm. `g` truyền được cho `async fn` (đệ quy qua spawn). Kết quả của con
  lấy bằng `await h` với handle `h` đã trả ra ngoài (đã xong, không đợi). `task.group` bắt buộc `await` ngay. `g` giống `thread.Scope`: chỉ dùng làm receiver của `g.spawn(..)` ngay trong thân lambda; trả ra, lưu, hoặc bắt vào closure khác là lỗi biên dịch.
- `await h` trên biến mượn (biến của `for h in list`) đợi một bản chia sẻ của cùng future: giá trị lấy một lần.
- Lỗi (tiếng Việt, `tests/fail/a55_*`): `await` ngoài `async fn`; kết quả `task.Task` của lời gọi bị bỏ đi (`work()` đứng
  một mình = **lỗi**, không chỉ cảnh báo); gọi `async fn` trong hàm thường; `task.group` không `await`; `await` giá trị
  không phải `task.Task`; `inout`/`fn` mượn trong tham số async; đối số kiểu không `Send` trong `g.spawn(f(args))`
  (cùng `not_send` như `thread.scope`: `ptr`, `ref struct`, `fn` mượn, `thread.Scope`/`JoinHandle`).
- **Panic và hủy lan truyền**: ngôn ngữ không có cách bắt panic (mọi panic kết thúc tiến trình, mã 101). Panic trong con của
  `task.group` **hủy nhóm**: các con còn lại bị hủy tại điểm treo kế tiếp (không chạy thêm mã người dùng nào; khung của
  chúng được dọn, mọi giá trị chúng sở hữu được giải phóng, nhóm con của chúng được hủy trước), rồi panic (cùng thông điệp +
  vị trí + backtrace của con) được ném lại ở nơi `await task.group`, và cứ thế lên các nhóm bao ngoài (nếu nơi đó lại là con
  của một nhóm). Vì không bắt được panic, "ném lại" = kết thúc tiến trình với mã 101. Panic ở `main` hoặc task rời rạc giữ
  nguyên hành vi cũ (chỉ hủy các nhóm mà chính task đó đang nằm trong). Thông điệp được in **trước** khi hủy; không còn
  đầu ra nào sau nó. Trên JS: `panic()`/`os.exit` đặt cờ `ABORT`; task đang treo thấy cờ sau `await` (`Cancelled`) và
  `return` ngay; panic là promise bị reject mang `PANIC`, lan lên qua `await` tới `main`, task rời rạc bị bắt bởi
  `unhandledRejection` (cũng thoát 101).
- Backtrace trong task: là hàm async đang panic + (khi chạy lần đầu) chuỗi gọi đồng bộ; sau một lần `await` task được
  executor gọi lại, nên thay chuỗi gọi là chuỗi đang đợi nó: `đợi bởi g (file:dòng của await)` (`dg_bt_waiters`, qua kênh kết quả hoặc nhóm).
  Thread và `task.blocking` nối thêm stack của nơi tạo: `tạo từ f (..)` (chép lúc tạo, chỉ bản debug). JS in cùng chuỗi:
  mỗi lời gọi async mang một bản ghi `{tên, dòng await, ai đợi}` (`bt_task`, `bt_wait`, `bt_back`). Callback do C gọi lấy dòng của lời gọi C từ
  frame đã gọi (`c_call`, `DG_BT_CALLBACK`). Không có gì mới chạm tới bộ nhớ của chương trình: chỉ con trỏ tới chuỗi tĩnh, S1 không đổi.

### IR (hợp đồng) và `dg_ir::asynclower`
- Một future là `Receiver[T]` (kết quả `()` đi qua `Receiver[u8]` mang số 0). Hàm async: câu lệnh **đầu tiên** là
  `Builtin::AsyncFn(unit: bool)`, `Func.ret = Receiver[T]` còn toán hạng `Return` có kiểu `T`
  (`dg_ir::validate::async_out`). Builtin mới trước lowering: `Await`, `TaskGroup`, `GroupSpawn`, `Sleep`, `Cancelled` (`() -> bool`: task hiện tại bị hủy); sau lowering
  (chỉ do `asynclower` sinh): `TaskSpawn`, `TaskWait`, `TaskYield`, `GroupNew/Wait/End`, `RunLoop`. Không có kiểu IR mới
  (`Group` dùng `Ty::Scope`), `Func`/`Program` không thêm trường (test cũ giữ nguyên).
- Backend JS **không** chạy `asynclower`: hàm async -> `async function`, `Await` -> `await`, `Sleep` -> heap riêng theo (hạn, thứ tự tạo) với đồng hồ cơ sở như runtime C, một `setTimeout` cho hạn gần nhất
  promise, `TaskGroup` -> `task_group(body)` (đợi `Promise.all` các con); future là Promise (`Ty::Receiver`).
- Backend C / Cranelift: `main.rs` gọi `lower_async` (rồi validate lại) trước `dg_opt`/`emit_c*`/`dg_clif::compile`.
  Mỗi hàm async `f` giữ `FuncId`, thành **constructor** (tạo kênh `(tx, rx)`, một closure heap `CloNew` mà các giá trị bắt
  là *mọi local của thân* — tham số chuyển vào, còn lại khởi tạo bằng `Zero`, hoặc trỏ vào một local giả nếu là `Ref` — rồi
  `TaskSpawn` chạy lần poll đầu và `return rx`) và thêm hàm **poll** (không tham số, trả `bool`: true = xong). Khung của
  task = môi trường của closure: poll thấy mỗi local `Li` là `Deref(Li)`; hết bộ nhớ khi task xong (closure bị drop).
- Hủy: ngay sau mỗi `Await`/`TaskGroup` front end phát `if Cancelled() { <các Drop như một `return`>; return Zero }` (hàm
  `suspend`/`cancel_check` trong `lower.rs`; temp kết quả được `Drop` tường minh rồi mới đăng ký). Task bị hủy được poll lại
  ở điểm treo với cờ hủy: khối b của `await` (`asynclower`) bỏ qua `ChannelTryRecv`, `Zero` kết quả, `Drop` future và nhảy
  tới khối nối tiếp, nơi đoạn kiểm tra trên dọn mọi thứ task còn sở hữu rồi hoàn tất như `return`. (Không thể drop cả
  khung: temp đã bị move không được zero nên sẽ drop đôi.) Khung của poll đặt `Sender` kết quả **đầu tiên** (`env[0]`) để
  runtime biết future nào thuộc task nào.
- Thân poll: `loop { if state==0 {..} if state==1 {..} ... panic }`. Chỉ câu lệnh **chứa điểm treo** (`Await`,
  `TaskGroup`, kể cả lồng trong `If`/`Loop`/`Switch`) bị tách khối; còn lại sao chép nguyên (đã đổi place), `Break`/
  `Continue` của vòng bị tách thành goto (`state = k; continue`), `Return` thành dãy hoàn tất (gửi kết quả vào kênh, ghi
  `Zero` lên các local còn sở hữu để drop của môi trường không drop đôi, `return true`). `SetLoc` được phát lại ở đầu mỗi
  khối nối tiếp nên vị trí panic đúng.
- `await` luôn nhường một lần (như JS): khối a `TaskWait(h)` (future đã có giá trị thì tự đánh thức ngay) + `return false`;
  khối b `ChannelTryRecv`, có giá trị thì đi tiếp, không thì chờ lại. `await task.group`: tạo nhóm, gọi thân, nhường một
  lần (`TaskYield`), rồi `GroupWait` đến khi `pending == 0`.
- shortcut: mọi local nằm trong khung heap (không phân tích sống/chết) — bộ nhớ mỗi task ~ tổng kích thước local; 10 000 task
  ngủ chung ~10 MB (`crates/dg/tests/async_tasks.rs`).
- **Giá trị mượn qua điểm treo** (đã sửa): mọi local (kể cả temp của danh sách đối số) nằm trong khung heap nên `ref`/
  temp mượn sống qua `await`. Ca duy nhất trỏ ra ngoài khung là **môi trường của closure mượn** (`Rvalue::Closure`, ví dụ
  `f(fn(x): x + k, await g())`): giá trị `fn` nằm trong khung nhưng mảng môi trường của nó nằm trên stack C của lần poll đã
  kết thúc. Các capture của nó là con trỏ vào khung (vẫn hợp lệ), nên `asynclower` dựng lại các `Closure` có capture
  (`closure_sites`) ở đầu mỗi khối dùng một giá trị `fn` được gán ở khối khác; khối gán rồi dùng tại chỗ, và khối không đụng
  tới closure, không phải dựng lại. Không có trường hợp nào bị từ chối. Test: `tests/run/a55_async_borrowed_fn`.

### Runtime C (`dg_rt.h`, dưới `DG_THREADS`)
- future = `dg_chan` (kênh có sẵn: drop glue theo kiểu, đếm tham chiếu) thêm `waiter` (task cần đánh thức), `group`
  (nhóm cần báo khi gửi) và `task` (task chưa xong sẽ gửi giá trị; `dg_task_spawn` đọc `Sender` ở `env[0]`).
  `dg_chan_send` đánh thức/báo sau khi gửi.
- Hủy: `dg_task` có `grp` (nhóm mà nó là con, trong danh sách `children` của nhóm), `groups` (nhóm nó đang sở hữu khi
  `await task.group`), `parent` (task gọi nó trong lần poll đầu eager), `waiting` (future đang treo), `cancelled`.
  `dg_panic_at` (khi không có handler callback/Python) in thông điệp rồi gọi `dg_task_cancel_on_panic`: đánh dấu chuỗi
  từ task panic đi lên (`grp->owner`, hoặc `parent` nếu còn trong lần poll eager), với mỗi task trên chuỗi poll cưỡng bức
  mọi con chưa đánh dấu của các nhóm nó sở hữu với `cancelled = true` (đệ quy: nhóm con và task được `await` trực tiếp
  trước), rồi hủy chính các nơi đang đợi nhóm và mọi task còn treo, bỏ hàng đợi sẵn sàng, xả timer còn lại, rồi `exit(101)`.
  Chỉ task đang chạy dở trên stack C giữ nguyên khung (không thể poll lại giữa chừng). Panic lần hai trong lúc dọn thì thoát ngay. Build `DG_ALLOC_CHECK` in thêm `dg: live allocations after cancel: N` (test dùng để chứng minh
  khung bị hủy không rò).
- `main` xong: `dg_tasks_end` hủy cùng cách mọi task còn treo (danh sách `dg_x.suspended`), rồi xả waiter của socket và timer. Từ lúc bắt đầu hủy (`dg_x.closing`),
  `dg_task_wake` không làm gì nữa: hàng đợi sẵn sàng không bao giờ giữ con trỏ tới task vừa giải phóng. Test `tests/run/b88_tasks_left_at_exit` (ASan trong CI).
- Kênh đóng sau khi `main` đã xong (thường vì chính `main` giữ `Sender`): task đợi nó không panic mà nằm yên, rồi `dg_tasks_end` hủy như mọi task còn treo. Task đã sẵn sàng
  thì vẫn chạy tới điểm treo kế tiếp. Kênh đóng khi `main` chưa xong vẫn panic. **Ngoài `unsafe:` có gây UB được không? Không**: không có đường hủy mới, khung của task được
  giải phóng đúng một lần bởi `dg_task_cancel`. Test `tests/run/c27_waiting_when_main_ends`.
- Executor một thread: hàng đợi sẵn sàng FIFO (`dg_task_wake`), `dg_task_spawn(clo, poll)` poll ngay lần đầu,
  `dg_run_loop(rx)` chạy tới khi `rx` có giá trị. Timer: heap nhị phân theo (hạn, thứ tự tạo); `dg_task_sleep(ms)`
  trả kênh; tới hạn thì gửi 0 và drop sender. **Xác định**: mỗi lần chỉ bắn một timer tới hạn rồi chạy hết hàng đợi sẵn
  sàng (như callback timer + microtask của JS); trong lúc task của timer đó chạy, đồng hồ cơ sở của timer mới là *hạn của
  timer đó* (không phải giờ thật), nên thứ tự sự kiện không phụ thuộc máy chậm tới đâu. Cùng hạn: theo thứ tự tạo.
- Không busy-wait: khi chưa có gì chạy, `dg_io_wait(ms)` ngủ tới hạn gần nhất (`Sleep` Windows / `nanosleep` POSIX).
  **`dg_io_wait` là chỗ cắm của `std.net`**: thay bằng `poll` (POSIX) / IOCP (Windows) trên các socket đã đăng ký với timeout đó.
- Không còn gì chạy mà `main` chưa xong -> panic "bế tắc". Task rời rạc (handle bị bỏ, không thuộc nhóm) khi `main` xong
  thì bị bỏ dở (đã chạy tới điểm treo đầu).
- Cranelift: `WrapOp::TaskSpawn` (con trỏ code của closure là stub `void(env, ret, argv)`, như `ScopeSpawn`); các builtin
  còn lại đi qua wrapper chung nên stdout/stderr byte-giống C (`clif_diff`).

### `std.net` (TCP không chặn)
- API (`import std.net`; `std.task` được nạp kèm): `net.listen(addr) -> Result[net.Listener, net.Error]` (`"127.0.0.1:0"`,
  `"[::1]:0"`; cổng 0 = hệ điều hành chọn), `l.local_addr() -> str`, `await l.accept() -> Result[net.Stream, net.Error]`,
  `await net.connect(addr)`, `await s.read(max) -> Result[str, net.Error]` (`""` = EOF; UTF-8, byte sai thành U+FFFD,
  không cắt giữa một ký tự trừ khi `max` nhỏ hơn ký tự đó), `await s.write(data) -> Result[int, net.Error]` (ghi hết),
  `s.close()`, `l.close()`. `net.Error`: `ConnectionRefused | AddrInUse | Closed | TimedOut | Other(str) | Tls(str)`, `e.text()` tiếng Việt.
- `accept`/`connect`/`read`/`write` là hàm thường trả `task.Task[..]` (để `s.read(n)` không move `s`): thân là
  `return async_fn(self.fd, ..)`. Quy tắc mới của checker: `return f(..)` trong hàm thường được gọi `async fn` (chuyển
  future cho người gọi); và kết quả `task.Task` của **mọi** lời gọi hàm bị bỏ đi (`s.read(10)` đứng một mình) là lỗi.
- Runtime C (`dg_net_*` trong `dg_rt.h`, bật bằng `DG_NET` khi chương trình dùng extern `dg_net_*`): socket
  non-blocking; mỗi thao tác thử ngay, chưa sẵn sàng thì trả 10 và vòng lặp trong `net.dg` `await dg_net_wait(fd, ev)`,
  một future (kênh) đăng ký `(fd, ev, chan)` vào mảng waiter (POSIX). `dg_run_loop` có waiter thì gọi `poll` với timeout
  = timer gần nhất (không có timer: vô hạn), gửi vào kênh của fd sẵn sàng theo thứ tự đăng ký rồi chạy hàng đợi như cũ.
  **Windows: IOCP + AFD poll** (cách của libuv/mio/wepoll): **mỗi socket có nhiều nhất một** `IOCTL_AFD_POLL` đang treo, chung cho cả bên đọc lẫn bên ghi
  (`NtDeviceIoControlFile` lấy bằng `GetProcAddress`, trên handle gốc `SIO_BASE_HANDLE` của socket; socket được gắn vào IOCP
  một lần trong `dg_net_prep`); bản ghi poll nằm trên heap và đi cùng gói hoàn tất, nên `dg_net_poll` là
  `GetQueuedCompletionStatusEx` (timeout = timer gần nhất) rồi đánh thức đúng các waiter có gói: O(sự kiện), không quét
  mọi socket. Thứ tự đánh thức là thứ tự hoàn tất của nhân, không phải thứ tự đăng ký. Connect hỏng báo qua
  `CONNECT_FAIL` -> `ConnectionRefused` (không phụ thuộc Windows build 19041 như `WSAPoll`). `close` đánh thức ngay các task đợi
  socket đó và đánh dấu poll đang treo là bỏ đi, vì số handle có thể được dùng lại trước khi gói hoàn tất của nó về.
  **Vì sao một poll mỗi socket** (sửa 25/12/2026): khi một socket có hai poll cùng treo, Windows có thể báo sự kiện của poll này cho poll kia
  (thấy `SEND` về poll chỉ hỏi đọc), nên task còn lại ngủ mãi: ghi nhiều dữ liệu trong lúc task khác đang đợi đọc thì treo. Cần thêm chiều thì hủy
  poll cũ và chỉ đặt poll mới khi gói của poll cũ đã về.
  **Danh sách đợi mỗi socket** (`dg_slot`, Linux và Windows): mỗi chiều là một danh sách nối bằng `dg_chan.net_next`, không cấp phát thêm; có sự kiện thì
  đánh thức cả danh sách. Trước đó trên Linux waiter thứ hai cùng chiều đánh thức waiter thứ nhất, hai task cùng `accept` một cổng đánh thức nhau mãi và
  vòng lặp không bao giờ tới `epoll_wait`. Test: `a58_net_full_duplex`, `a58_net_two_acceptors`.
  Không waiter: `dg_io_wait` ngủ như trước. Không còn timer lẫn waiter -> "bế tắc". `close` đánh thức waiter của fd đó
  (thử lại thấy lỗi). Windows: `WSAStartup` một lần, link `-lws2_32` (toolchain, chỉ khi dùng net). POSIX: `MSG_NOSIGNAL`.
- JS: cùng hợp đồng qua `x_dg_net_*` trong `rt.js`; mỗi socket Node đệm byte nhận, `x_dg_net_wait` là Promise được
  giải phóng mỗi lần trạng thái đổi. `listen` đồng bộ nên dùng handle `tcp_wrap` (`process.binding`), chỉ nhận địa chỉ IP
  (và `localhost`). Cuối `main` (cả khi panic) `net_shutdown()` đóng mọi socket còn mở để Node thoát.
- Tests: `tests/run/a56_net_{echo,errors,concurrent}`, `tests/panic/a56_net_conn_panic`, `tests/fail/a56_net_*`,
  `tests/run/a56_net_refused` (cổng loopback đóng -> `ConnectionRefused`), `crates/dg/tests/net_tasks.rs` (1000 kết nối đồng thời, một thread; bỏ qua nếu giới hạn file mở quá thấp; và đo chi phí: 3000 vòng echo với 10 vs 2000 socket rảnh phải xấp xỉ nhau, ~150 ms mỗi bên trên Windows).
- **Chữ từ hệ điều hành** (26/12/2026): `str` luôn là UTF-8 hợp lệ vì bộ giải mã đọc tiếp theo byte đầu. Mọi chuỗi C đi vào `str` qua `dg_str_copy_n`, hàm này thay byte hỏng bằng U+FFFD.
- **Công bằng giữa các nguồn việc** (26/12/2026): mỗi vòng lặp nhận tín hiệu từ thread đúng một lần, chạy hết hàng đợi, rồi luôn hỏi socket và bắn các bộ hẹn giờ đã tới hạn từ trước vòng đó. Còn tín hiệu chờ thì không ngủ,
  nhưng không bỏ qua hai bước sau. `sleep_ms(0)` tới hạn theo giờ thật, sau mọi bộ hẹn giờ đã quá hạn. Tín hiệu đánh thức được gộp: khi một cái còn nằm trong hàng đợi của hệ điều hành thì không gửi thêm. Test: `tests/run/c12_busy_loop_timers.dg`.
- **Thời hạn từng thao tác** (24/12/2026): `connect_timeout`, `accept_timeout`, `read_timeout`, `write_timeout` (và bản `_bytes`, `tls_*`)
  tính một mốc tuyệt đối (`dg_net_deadline`) rồi truyền vào `dg_net_wait(fd, ev, at)`. Kênh đợi mang chỉ số của nó trong heap timer
  (`dg_chan.timer`), nên socket sẵn sàng trước hạn thì timer bị gỡ ngay O(log n): server nhiều kết nối không tích timer chết. Hết hạn thì
  waiter bị gỡ (poll của socket vẫn treo, lần đợi sau dùng lại) và future trả 1 -> `Err(TimedOut)`; socket vẫn mở.
- **Phân giải tên ở nền**: địa chỉ số xử lý tại chỗ; tên máy chạy `getaddrinfo` trong một thread tách rời, báo về bằng khóa chờ
  gửi vào hộp thư có mutex của executor đã hỏi (`dg_key_post`), nên thread đó không chạm trạng thái executor. Bản ghi tra cứu đếm tham chiếu
  nguyên tử (thread + vòng lặp), hết hạn thì vòng lặp bỏ phần của mình. `connect` thử lần lượt mọi địa chỉ. Tối đa 64 thread tra
  cùng lúc (`DG_DNS_THREADS`), tên thứ 65 xếp hàng. `listen`/`udp_bind` vẫn phân giải đồng bộ.
- **Byte thô**: `read_bytes`/`write_bytes` trên `list[u8]`. `read` (chữ) giữ lại tối đa 3 byte của ký tự dở tới lượt đọc sau, kể cả khi
  mới chỉ có phần đầu của ký tự đó; `U+FFFD` chỉ còn cho byte sai thật hoặc khi hết luồng.
- **UDP**: `net.udp_bind`, `send_to`, `recv_from(max)`; gói dài hơn `max` là `Err`, không cắt âm thầm; gửi tối đa 65507 byte.
- **S1**: không thao tác mới nào cần `unsafe:`. Số hiệu tra tên và cấu hình TLS là chỉ số bảng có kiểm biên, không phải con trỏ; độ lệch ghi
  được kiểm; `list[u8]` do runtime cấp phát đúng kích thước.
- macOS: kqueue, mỗi chiều đọc/ghi là một bộ lọc `EV_ONESHOT`; dùng chung bảng `dg_slots` với epoll. Đăng ký chờ thất bại thì đánh thức task ngay để lần gọi
  lại báo lỗi, không treo.
- Tra cứu tên: tối đa 64 thread (`DG_DNS_THREADS`), yêu cầu sau xếp hàng; yêu cầu đã bị bỏ thì không tra nữa.
- Socket phía Dungeon là `thế hệ << 32 | số hiệu HĐH` (`dg_net_handle`); mọi lời gọi đi qua `dg_net_os`, so thế hệ với ô của số hiệu đó
  trong `dg_slots`. `close` tăng thế hệ, nên bản sao cũ, lần `close` thứ hai hay task đang đợi đều nhận `Closed`, không chạm được kết nối
  mới mang cùng số hiệu. Bảng chỉ thread của executor đọc (gọi từ thread khác thì panic), nên không có data race; S1 giữ nguyên.
- Nợ: JS `listen`/UDP chỉ nhận địa chỉ IP và `localhost`; AFD poll
  là giao diện nhân không công bố.

### TLS (std.net)
- API: `await net.tls_connect(addr, server_name) -> Result[net.TlsStream, net.Error]` và `await net.tls_connect_ca(addr, server_name, ca_pem)`.
  Cả hai: kết nối TCP (đường `connect_addr` cũ) rồi bắt tay TLS 1.2+ với SNI = `server_name`; chứng chỉ máy chủ phải
  được tin cậy **và** khớp tên `server_name`. `tls_connect` tin kho chứng chỉ của hệ điều hành; `tls_connect_ca` chỉ tin
  các CA trong chuỗi PEM (nhiều khối `CERTIFICATE` được; dùng cho CA riêng và test offline), vẫn kiểm tên. Không có chế độ
  "bỏ qua kiểm tra": chứng chỉ sai là `Err`. `TlsStream` có `read(max)`, `write(data)`, `close()` cùng nghĩa với `Stream`
  (UTF-8, `""` = hết luồng, `read` không cắt giữa một ký tự kể cả khi ký tự nằm vắt qua hai bản ghi TLS; `close` gửi
  close_notify cố gắng hết sức rồi đóng socket).
- Lỗi: thêm biến thể `net.Error.Tls(str)` (mã trả về 6 trong C). Đã grep mọi `.dg` (tests/, examples/, std): không chỗ nào
  `match` đầy đủ trên `net.Error` ngoài `Error.text()` trong `net.dg` (đã thêm nhánh), nên thêm biến thể không làm vỡ gì.
  Lỗi TCP trong lúc bắt tay (reset, ...) vẫn là biến thể TCP tương ứng; lỗi bắt tay/chứng chỉ/tên là `Tls(lý do tiếng Việt)`.
- Cùng mô hình với TCP: máy trạng thái TLS nằm trong C (`dg_tls_*`), vòng lặp nằm trong Dungeon. `dg_tls_handshake` /
  `read` / `write` trả 0, 10 (đợi đọc được), 11 (đợi ghi được) hoặc mã lỗi; `net.dg` `await dg_net_wait(fd, 0|1)` tương ứng,
  nên bắt tay, đọc, ghi đều nhường cho task khác (test chạy 6 client đồng thời trong một chương trình). Trạng thái TLS của một
  stream nằm trong bảng của runtime theo số hiệu socket (mảng, tra O(1)).
- **Windows: Schannel (SSPI)**. `AcquireCredentialsHandleW` với `SCH_CREDENTIALS` (Windows 10 1809+, có TLS 1.3), tự rơi về
  `SCHANNEL_CRED` chỉ TLS 1.2 trên bản cũ hơn; tắt SSL2/3, TLS 1.0/1.1; `SCH_USE_STRONG_CRYPTO`; không dùng chứng chỉ máy khách
  mặc định. Bắt tay là vòng `InitializeSecurityContextW` (xử lý `SEC_I_CONTINUE_NEEDED`, `SEC_E_INCOMPLETE_MESSAGE`, dữ liệu
  `SECBUFFER_EXTRA` còn thừa sau bắt tay). Dữ liệu: `EncryptMessage` mỗi lần một bản ghi (<= `cbMaximumMessage`), `DecryptMessage`
  với bộ đệm đọc dở; `SEC_I_CONTEXT_EXPIRED` (close_notify) = hết luồng; `SEC_I_RENEGOTIATE` (TLS 1.3: ticket/key update; TLS
  1.2: thương lượng lại) được xử lý bằng cách đưa phần `EXTRA` qua lại vòng bắt tay.
- **Kiểm tra chứng chỉ do runtime tự làm** (cờ `SCH_CRED_MANUAL_CRED_VALIDATION`), cả hai API cùng một đường: lấy chứng chỉ máy
  chủ (`SECPKG_ATTR_REMOTE_CERT_CONTEXT`), dựng chuỗi bằng `CertGetCertificateChain` (engine mặc định = kho OS; với
  `tls_connect_ca` là engine riêng có `hExclusiveRoot` chứa đúng các CA được đưa), rồi `CertVerifyCertificateChainPolicy(
  CERT_CHAIN_POLICY_SSL)` với `pwszServerName` = `server_name`, `AUTHTYPE_SERVER`, EKU serverAuth. Kiểm tra xong mới trả
  `Ok`, trước khi gửi byte ứng dụng nào. **Thu hồi chứng chỉ: không kiểm tra** (CRL/OCSP tải qua mạng đồng bộ sẽ chặn cả vòng sự
  kiện; đã chọn "không" thay vì chặn); tải chứng chỉ trung gian qua AIA chỉ dùng cache (máy chủ phải gửi đủ chuỗi, như
  phần lớn máy chủ thật). Nâng cấp: tải bất đồng bộ.
- `secur32.dll`/`crypt32.dll` nạp **khi dùng TLS lần đầu** (`LoadLibraryExA`, chỉ System32, con trỏ hàm), không link tĩnh:
  backend C không loại mã chết, nên phụ thuộc link sẽ đè lên mọi chương trình `std.net` (thêm hai DLL lúc khởi động và
  `-lsecur32 -lcrypt32` ở cả linker riêng lẫn zig). Hệ quả: không đổi gì ở `toolchain.rs`; linker PE riêng đã được thử link
  tĩnh hai thư viện này (zig tạo import lib từ `.def`) và chạy được nếu sau này cần.
- **POSIX**: Linux glibc nạp OpenSSL 1.1+/3 của máy bằng `dlopen`; wasm trả `Err(Tls("TLS chưa hỗ trợ trên nền tảng này"))`.
- **Linux tĩnh (musl, đích mặc định `linux-*`) và macOS**: mbedTLS 3.6 LTS được biên dịch và link vào chương trình, chỉ khi chương trình có gọi TLS. `dg` tải mã nguồn
  một lần (URL và SHA-256 ghim trong `crates/dg/src/bundled.rs`), object nằm trong cache như mọi `[c-deps]`. Vì thư viện nằm trong binary, **vá lỗi bảo mật
  của mbedTLS cần bản `dg` mới và build lại chương trình**; muốn dùng OpenSSL do hệ điều hành cập nhật thì build `--target linux-x64-gnu`.
  Kho CA: `SSL_CERT_FILE`, nếu không có thì các đường dẫn quen thuộc trong `/etc` (ảnh container rỗng phải tự có file CA; trên macOS là `/etc/ssl/cert.pem`, chứng chỉ thêm riêng vào Keychain không được dùng). Đã tắt: thương lượng lại,
  PSK, trao đổi khóa RSA tĩnh; DTLS chỉ bật khi chương trình dùng `std.dtls`.
  Ngoài `unsafe:` có gây UB được không? Không: phần C (`runtime/dg_mbedtls.c`) sau cùng hợp đồng với OpenSSL, trạng thái mỗi kết nối tra theo fd ở
  runtime, sau lỗi đầu tiên mọi lời gọi trên kết nối đó chỉ trả lại lỗi. Code Dungeon không thấy con trỏ nào.
- **Tên máy là địa chỉ IP** được so với địa chỉ ghi trong chứng chỉ (SAN kiểu IP), không so như tên DNS, và không gửi SNI ở OpenSSL.
- JS: `tls.connect({socket, servername, ca, minVersion: "TLSv1.2"})` của Node bọc socket TCP đã kết nối (cùng hợp đồng 0/10);
  Node tự kiểm chuỗi và tên (`rejectUnauthorized`), lỗi thành `Tls(thông báo của Node)`. Kho tin cậy của `tls_connect` là kho CA
  gói sẵn của Node (không phải kho OS). `read` giữ lại một ký tự dở đến khi đủ byte.
- **Luồng bị cắt**: bên kia đóng TCP mà chưa gửi close_notify thì `read` trả `Err(Tls(..))` sau khi đã giao hết dữ liệu nhận được, như rustls, để kẻ ở giữa không
  cắt cụt dữ liệu mà chương trình tưởng là hết. Đích JS không phân biệt được (Node báo như kết thúc bình thường).
- **TLS phía máy chủ** (24/12/2026): `net.tls_config(cert_pem, key_pem)` rồi `await s.tls_accept(cfg)`; TLS 1.2+, dùng chung máy trạng thái
  với phía khách. Khóa phải là PEM PKCS#8 không mật khẩu; khóa không khớp chứng chỉ là `Err` lúc nạp. Windows: Schannel chỉ dùng được khóa
  nằm trong kho khóa, nên khóa được nhập với tên ngẫu nhiên và **xóa ngay sau khi lấy credential** (Schannel giữ khóa của nó); tiến
  trình chết đúng giữa hai bước đó có thể để lại một khóa trong hồ sơ người dùng. Schannel dựng chuỗi trong
  tiến trình hệ thống và chỉ đọc kho của Windows, nên chứng chỉ trung gian được thêm vào kho `CA` của người dùng đúng trong lúc
  `AcquireCredentialsHandle` rồi gỡ ra (`dg_tls_chain_show/hide`): chỉ gỡ cái vừa thêm (`CERT_STORE_ADD_NEW`), một mutex giữ các chương trình khởi
  động cùng lúc không gỡ của nhau; không thêm được thì `tls_config` trả lỗi.
- **Chứng chỉ máy khách**: `net.tls_connect_as(addr, name, ca_pem, identity)` dùng lại `TlsConfig` của `tls_config` làm danh tính. OpenSSL chép chứng chỉ, khóa và
  chuỗi sang `SSL_CTX` của kết nối (tự giữ tham chiếu); mbedTLS trỏ vào cấu hình (sống tới hết chương trình); Schannel giữ thêm một credential chiều đi, lấy
  cùng lúc với chiều đến trước khi khóa bị xóa khỏi kho. Ngoài `unsafe:` không có đường gây UB: code Dungeon chỉ giữ số thứ tự, runtime kiểm phạm vi.
- **Máy chủ đòi chứng chỉ máy khách**: `net.tls_config_mutual(cert, key, client_ca_pem)`. Chỉ tin CA được đưa vào (không bao giờ dùng kho hệ điều hành cho máy
  khách), đòi mục đích `clientAuth`, thiếu hoặc sai thì bắt tay thất bại. CA rỗng hoặc hỏng là `Err`, không lặng lẽ thành máy chủ không kiểm. Schannel để
  `dg_tls_verify` tự kiểm chuỗi (cùng hàm với máy khách) và tắt việc ánh xạ chứng chỉ sang tài khoản Windows; Node kiểm `verifyError()` ở sự kiện `secure`.
- **Tên của máy khách**: `TlsStream.peer_certificate()` trả DER; `crypto.certificate_names` đọc tên chung và SAN bằng code Dungeon (có kiểm biên), mỗi tên kèm
  loại (`cn:`, `dns:`, `email:`, `uri:`) để tên loại này không bị nhận nhầm là loại khác. `http.Request.client` là danh sách đó, đọc một lần cho mỗi kết nối.
  `fetch.Request.identity` trình chứng chỉ và bị bỏ khi chuyển hướng sang server khác, như mọi header đã đặt.
- **Chỉ hàm tới được**: sau frontend, `dg_ir::prune` bỏ mọi hàm không tới được từ `main`, test hay hàm xuất, cho mọi backend. Nhờ vậy chương trình chỉ dùng TCP
  không kéo theo mbedTLS.
- ALPN: `std.http` và `fetch.client()` dùng (`h2` rồi `http/1.1`). Chưa có: tái dùng phiên do ta quản lý.
- Tests: `crates/dg/tests/net_tls.rs` (máy chủ rustls + rcgen sinh CA và chứng chỉ `localhost` lúc chạy; dev-dependency của crate
  `dg`, không vào binary): vòng đi về > 64 KB tiếng Việt (Cranelift debug, LLVM release, `--backend c`, JS), sai tên (`example.invalid`,
  không byte nào tới máy chủ), CA lạ, 6 client đồng thời; test trực tiếp tới `example.com` chỉ chạy khi `DG_TEST_LIVE_TLS=1`.
  Ví dụ `examples/https_get.dg`.

### `std.http` (giai đoạn 7, 24/12/2026)
- Viết hoàn toàn bằng Dungeon trên `std.net`/`std.task`, không `unsafe:`, không runtime C riêng. Phần C thêm vào chỉ có `dg_bin_text`
  (kiểm UTF-8 rồi mới tạo `str`), `dg_bin_set`, `dg_fs_read_bytes`, `dg_fs_stat`, `dg_net_finish` (`shutdown` chiều gửi).
- **Mô hình**: `http.app()` → `App` (route + middleware) → `http.serve(addr, app)` hoặc `http.bind(addr, opt)` + `srv.run(app)`. Mỗi kết nối
  là một task giữ bản sao `App` (closure đếm tham chiếu nên bản sao rẻ); trạng thái chung nằm trong `Rc` mà handler bắt.
  Handler là `fn(Request) -> Response` hoặc (`on_async`) `fn(Request) -> task.Task[Response]`. `App.handle(req)` chạy cả chuỗi không
  qua mạng, cho test.
- **Định tuyến**: xét theo thứ tự thêm; `:ten` khớp một đoạn không rỗng, `*ten` ở cuối khớp phần còn lại (kể cả rỗng). Đường dẫn được tách
  ở `/` **trước** khi giải mã `%XX`, nên `%2F` không tạo ra đoạn mới. Khớp đường dẫn mà sai method → 405 kèm `Allow`; `HEAD` dùng
  handler `GET`; `OPTIONS` không có handler → 204 kèm `Allow`.
- **Middleware**: `before` theo thứ tự thêm, trả `Next` / `With(request)` / `Reply(response)`; `after` theo thứ tự ngược lại, chạy cả cho
  404/405 và `Reply`, không chạy cho lỗi giao thức (request chưa đọc được).
- **Giới hạn mặc định** (`http.options()`): header 16 KiB → 431, body 1 MiB → 413 (báo trước khi đọc body), 1024 kết nối (đủ thì ngừng
  `accept`), chờ rảnh 60 giây, header 10 giây và body 30 giây → 408, gửi 30 giây. Thời hạn tính cho cả giai đoạn, không phải cho mỗi lần
  đọc, nên gửi nhỏ giọt không kéo dài được. Lỗi giao thức luôn đóng kết nối.
- **Chống request smuggling**: từ chối (400) `Content-Length` cùng `Transfer-Encoding`, hai `Content-Length`, số có dấu, dòng nối, khoảng
  trắng trước `:`, CR/LF trần và ký tự điều khiển, thiếu hoặc thừa `Host`; `Transfer-Encoding` khác `chunked` → 501.
- **Header trả về** chứa CR/LF hay tên sai → thay bằng 500, không gửi. `Content-Length`, `Connection`, `Transfer-Encoding` của handler bị
  bỏ, server tự tính.
- **File tĩnh** (`app.files(prefix, dir, max_age)`): mỗi đoạn đã giải mã phải là tên thường: cấm rỗng, bắt đầu bằng `.`, kết thúc bằng `.`
  hoặc dấu cách, chứa `/ \ : * ? " < > |` hay ký tự điều khiển, tên thiết bị Windows; mọi hệ điều hành dùng chung luật. Riêng Windows còn từ chối tên
  ngắn 8.3 (đoạn có `~` mà thư mục không có đúng tên đó), vì `GIT~1` cũng là `.git`. ETag từ kích
  thước và giờ sửa (giây), trần 64 MiB mỗi file. Symlink trong thư mục được đi theo. Đọc file là đồng bộ.
- **S1**: không có con trỏ hay thread mới nào ở phía người dùng. Closure `fn(..) -> task.Task[T]` được gọi `async fn` trong giá trị trả về;
  closure lưu trữ loại này không `Send` (`tests/fail/a59_async_closure_to_thread`) và kiểm tra lúc chạy của executor vẫn nằm phía sau.
- **Giới hạn**: handler panic dừng tiến trình; HTTP/2 xem mục riêng bên dưới; không gom lỗi trong
  `accept` (nghỉ 100 ms rồi thử lại, ví dụ khi hết file descriptor).
- Callback C (`fn(..)`/`cfn(..)`) nhận hàm top-level của **mọi module người dùng** (trước đây chỉ file chính), để module bọc thư viện C tự
  chứa đủ; std vẫn bị cấm.

### Thread và async (an toàn executor)
- **`await rx.recv()`** (`rx: thread.Receiver[T]`) treo task tới khi có một giá trị; `rx` không bị tiêu thụ (await giữ một bản
  chia sẻ của đầu nhận, nên `await rx.recv()` lặp lại được). Kênh đóng hết Sender mà không có giá trị: panic `kênh đã đóng`;
  hai task cùng đợi một kênh: panic. Mẫu dùng: task async tạo `thread.channel`, `await rx.recv()` (treo), rồi chạy
  `thread.scope(fn(s): s.spawn(fn(): tx.send(tính_toán())))`; thread gửi kết quả, task được đánh thức khi executor chạy lại.
- **Quy tắc**: mọi trạng thái executor (hàng đợi sẵn sàng, timer, nhóm, `dg_x.cur`) thuộc thread chạy executor đó (`main`, hoặc thread của `task.on_threads`); waiter socket chỉ có ở `main`.
  Thread của `std.thread` chỉ đụng được một đường: `dg_chan_send`/`dg_drop_tx` lên kênh có task đang đợi. Từ thread, việc
  đánh thức đi qua danh sách đánh thức từ xa (mutex, `dg_wake`), executor chuyển vào hàng đợi ở đầu `dg_run_ready`; gửi từ
  chính thread executor giữ đường nhanh (không khóa). `dg_task_wait` đăng ký waiter dưới khóa của kênh; `dg_task_cancel`
  gỡ waiter dưới khóa.
- **Đánh thức vòng lặp từ bên ngoài**: khi có việc nền hoặc `os.stop_signal()`, `dg_wk_init` tạo đường đánh thức (Windows: gói tin IOCP nếu có
  socket, không thì một event; POSIX: self-pipe nằm trong epoll/kqueue). `dg_wake` ghi danh sách và báo hiệu dưới cùng khóa `dg_rmx`, nên không mất
  lần đánh thức nào. "Bế tắc" chỉ được kết luận khi không còn việc nền, không ai đợi tín hiệu dừng, danh sách đánh thức từ xa rỗng, và mọi executor khác cũng đang kẹt.
- **Thứ tự khóa**: khóa kênh rồi tới `dg_rmx`. `dg_wake` chạy khi còn giữ khóa kênh: `dg_task_cancel` gỡ waiter dưới chính khóa đó, nên thread
  không bao giờ xếp hàng một task đã bị giải phóng.
- **Bị từ chối (biên dịch)**: gọi `async fn` hoặc `task.sleep_ms` trong lambda không phải thân `async fn` / lambda của
  `task.group` (đặc biệt trong thân `s.spawn(..)`): "không gọi `async fn f` trong lambda này được: lambda có thể chạy trên
  thread khác" (`tests/fail/a57_thread_calls_async`, `a57_thread_sleeps`). Trước đây lambda nào cũng gọi được. `await` vẫn chỉ trong thân
  `async fn`.
- **Bị chặn (chạy)**: `async fn` hay timer bị khởi động từ thread bằng đường vòng (hàm thường `return f(..)` được gọi trong
  thread) là panic `không gọi được async fn / task.sleep_ms từ trong thread` (`dg_exec_only`); panic trong thread không chạm
  `dg_x.cur`. Hạn chế còn lại: thứ tự đánh thức giữa nhiều thread gửi đồng thời theo thứ tự đến (không xác định).
- **Socket chỉ dùng được trên thread có executor**: mở/đóng socket (`listen`, `udp_bind`, `close`, `tls_config`) từ thread của `std.thread` là panic (`dg_exec_only`). Trước
  0.1.1, hai thread cùng `close()` tranh chấp bảng nội bộ không khóa từ mã an toàn (vi phạm S1).
- **Chốt nhận đúng thread của executor** (`dg_x.on`, bật khi runtime khởi tạo), không phải "không phải thread do Dungeon tạo". Tới 0.1.4, callback C chạy trên
  thread của thư viện C lọt qua chốt: `net.listen` trong đó ghi bảng socket không khóa từ mã an toàn (vi phạm S1). Nay là panic
  (`a_callback_on_a_thread_of_c_stays_off_the_event_loop`); `net.local_ips()` không đụng bảng nên vẫn gọi được.
- **Trạng thái executor thuộc riêng thread** (29/12/2026, bước 1 của `docs/THIET-KE-ASYNC-NHIEU-NHAN.md`): `dg_exec dg_x` (task đang chạy, hàng đợi, timer) và các
  bảng `DG_EXEC_OWN` (socket, TLS, DTLS, tiến trình con, khóa chờ) là thread-local; mỗi task nhớ executor của nó (`home`). Với
  `--python` các bảng dùng chung cho mọi thread Python vì GIL đã tuần tự hóa. Biến toàn cục ghi được còn lại phải khai lý do trong
  `scripts/check_runtime_globals.py`. **Ngoài `unsafe:` có gây UB được không? Không**: không thread nào khác đọc được trạng thái này, và chốt vẫn còn.
- **`task.on_threads(n, body)`** (29/12/2026, bước 2): mỗi `body(i)` chạy trên một thread của nhóm việc nền, trên executor dựng riêng cho nó (`dg_exec_serve`). Task không đổi thread.
  **Ngoài `unsafe:` có gây UB được không? Không**, vì:
  - `body` và `T` phải `Send`; biến bắt chỉ đọc; số đếm của closure, `str` và kênh là nguyên tử. `task.Group` không bắt được; `task.Task` bắt trực tiếp là lỗi biên dịch.
  - Task lọt sang thread khác bằng đường vòng (closure giữ trong biến) thì `await` nó là panic: kênh kết quả mang số của executor đã tạo ra nó (`dg_future_mine`). Vì vậy nhóm, `task` và
    `waiter` của một kết quả `async` chỉ một thread đụng tới, và việc hủy không chạm task của thread khác.
  - Đánh thức từ xa đi vào hộp thư của executor sở hữu task (`dg_inbox`, khóa `dg_rmx`). Hộp thư đếm tham chiếu: executor và mỗi việc nền nó gọi giữ một phần, nên việc của
    `std.pool` còn ngủ sau khi thread kết thúc vẫn trỏ tới hộp thư còn sống (`tests/run/c36_*`). Task bị hủy thì gỡ waiter dưới khóa kênh, nên không ai đánh thức nó nữa.
  - Với `--python`, bảng socket và khóa chờ là biến chung, nên `dg_loop_start` panic ở đó.
  - Tiến trình con, DTLS, tín hiệu, bàn phím chỉ của `main` (`dg_main_only`), nơi khác là panic.
  - Panic ở một thread kết thúc cả chương trình với mã 101 và chỉ dọn task của thread đó.
  Không thêm `unsafe:`. Test: `tests/run/c34_*`, `c35_*`, `c36_*`, `tests/panic/on_threads_*`, `tests/fail/on_threads_*`; ASan và TSan chạy cùng các chương trình đó trong CI.
- **Socket có chủ, chuyển được sang thread khác** (29/12/2026, bước 3): mỗi executor có epoll/kqueue/IOCP, bảng đợi, bảng TLS và cấu hình TLS riêng. `s.detach()` tách kết nối, thread nhận gọi `d.attach()`.
  **Ngoài `unsafe:` có gây UB được không? Không**, vì:
  - Handle là số hiệu hệ điều hành cộng số đời. `dg_net_owners` (nguyên tử, một mục cho mỗi số hiệu trong cả tiến trình) ghi đời đang mở và executor sở hữu. Handle chỉ dùng được khi khớp cả hai;
    đúng đời mà khác chủ là panic, sai đời là `Closed`. Vì số đời là chung, handle cũ của thread này không bao giờ trỏ nhầm sang kết nối của thread khác dù hệ điều hành cấp lại số hiệu.
  - `detach` đổi đời và bỏ chủ, nên handle cũ hết hiệu lực ngay và task đang đợi nó nhận `Closed`. `attach` nhận chủ bằng một phép so-sánh-và-đổi, nên chỉ một thread thắng. Các byte của một ký tự UTF-8
    chưa đủ đi theo trong `Detached`. Kết nối đã bắt tay TLS không tách được. Chứng minh: `proof_net_hand_over_u4`, `proof_net_stale_handle_u4`.
  - Windows gắn socket với một IOCP suốt đời nó, nên `detach` hủy lần đợi đang treo, rút gói báo hủy ra khỏi hàng đợi rồi mới gỡ bằng `FileReplaceCompletionInformation` (từ Windows 8.1). Không gỡ được thì `detach` trả
    `Err` và kết nối vẫn dùng được ở thread cũ.
  - Phân giải tên chạy ở thread nền và chỉ giữ hộp thư (`dg_inbox`, đếm tham chiếu) của executor đã hỏi, không giữ khung của task. Trả lời đến sau khi thread kết thúc thì bị bỏ.
  - Thân kết thúc: `dg_net_end` đóng socket còn mở, bỏ cấu hình TLS, đợi kernel trả hết bộ nhớ của các lần đợi (Windows) rồi mới giải phóng bảng.
    `on_threads` chỉ trả kết quả sau khi mọi thread dọn xong (`dg_loop_end_key`), nên socket và cổng của chúng lúc đó chắc chắn đã đóng.
  - `TlsConfig` mang số của executor; dùng ở thread khác là panic, nên khóa riêng và danh sách thu hồi không bao giờ được hai thread cùng đọc ghi. mbedTLS có trạng thái chung (bộ sinh số ngẫu nhiên, kho khóa
    PSA), nên bản kèm theo dịch với `MBEDTLS_THREADING_PTHREAD` trên Linux và macOS;
    các bảng nó lập ở lần gọi đầu mà không khóa (TSan bắt được ngày 29/12/2026) được lập đúng một lần trong `dgm_ready`, còn bảng AES là hằng. Trên Windows chỉ DTLS dùng mbedTLS, và DTLS chỉ chạy ở `main`.
  Không thêm `unsafe:`. Test: `tests/run/c37_*`, `c38_*`, `tests/panic/on_threads_{socket,child}`, `net_tls` (`threads`, `foreign`); TSan chạy cả TLS trong job `sanitize-tls`.
- **`http.serve_threads(n, addr, make)`, `Server.run_threads(n, make)`** (29/12/2026, bước 4): thread gọi hàm giữ cổng và `accept`, rồi `detach` kết nối và gửi cho một trong `n` thread của `task.on_threads` qua `thread.channel`.
  **Ngoài `unsafe:` có gây UB được không? Không**: phần này viết hoàn toàn bằng Dungeon an toàn trên `on_threads`, kênh, `Arc` và `detach`/`attach`, không thêm dòng C hay `unsafe:` nào.
  - `App` chứa closure không `Send` nên không đi qua thread: mỗi thread gọi `make()` để có `App`, bảng kết nối (`Live`) và cấu hình TLS riêng. `make` bắt `Rc` là lỗi biên dịch. `Options.tls` cùng `run_threads` là panic ngay
    lúc mở, không đợi tới kết nối đầu tiên.
  - Kết nối mới tới thread đang giữ ít kết nối nhất (`Desk.held`, một `Arc[int]` mỗi thread; hòa thì lần lượt). Tổng các số đó là `max_connections` của cả server.
  - Dừng: `close()` đóng cổng, vòng `accept` kết thúc rồi gửi `Close` cho mọi thread sau kết nối cuối cùng, nên không kết nối nào nằm lại trong kênh. `drain(ms)` gửi thêm hạn chót. Thread trả về khi hết request đang xử lý hoặc hết hạn;
    kết nối còn lại của nó bị đóng.
  - `main` kết thúc mà chưa `close()` thì chương trình đợi các thread mãi, như mọi `task.on_threads` chưa xong.
  Test: `tests/run/c39_*`, `c40_*`, `tests/panic/http_threads_*`, `tests/fail/http_threads_rc`, `net_tls` (`spread`), `stop_signal` (`web`).

### `std.fetch`, `std.toml`, `std.regex`, SHA-256, cây thư mục (25/12/2026)

- **`std.gzip`** (25/12/2026): DEFLATE bảng Huffman cố định, chuỗi băm 32 bước, lùi về khối không nén khi dữ liệu không nén được; `unpack` nhận mọi khối, kiểm CRC và
  kích thước, dừng ở `max` byte. `http.gzip` là hàm `after` phải bật tay (BREACH), bỏ qua file ảnh và 206, làm yếu `ETag`. `fetch` gửi `Accept-Encoding: gzip`
  trừ khi người dùng tự đặt header đó hoặc `Range`; trần `max_body` áp cho dữ liệu đã giải nén. Đối chiếu với zlib của Python (mức 1/6/9, 400 file hỏng).
- **An toàn (S1)**: `std.fetch`, `std.gzip`, `std.toml`, `std.regex`, `std.crypto` viết thuần Dungeon, không thêm `unsafe` hay C. Trong `std.fs`, hàm C mới (`dg_fs_write_bytes`,
  `dg_fs_is_link`, `dg_fs_remove_all`) chỉ nhận chuỗi và danh sách có độ dài, nên ngoài `unsafe:` không gây UB.
- `fetch.send`: một thời hạn cho toàn bộ, giới hạn body, tối đa 10 lần chuyển hướng. Sang máy, cổng hoặc giao thức khác thì bỏ mọi header người dùng đặt (trừ
  `Accept`, `User-Agent`) để không lộ khóa; không bao giờ xuống từ `https` sang `http`. Mỗi request một kết nối (`Connection: close`).
- `toml.parse`: đủ TOML 1.0, đạt 717/717 của bộ `toml-lang/toml-test`. Cây dựng trong mảng `nodes` rồi mới thành `Value`; lồng tối đa 128 tầng.
- `regex`: máy Pike (tập luồng theo thứ tự ưu tiên), thời gian O(độ dài mẫu × độ dài văn bản) nên không có ReDoS; mẫu khai triển tối đa 50.000 bước, nhóm lồng tối
  đa 200. Đối chiếu 80.000 cặp mẫu/văn bản ngẫu nhiên với `re` của Python: không lệch. Vòng lặp có thân khớp rỗng (`(a|)*`) theo luật RE2/Rust, khác Python.
- `fs.remove_all` không đi theo liên kết, kể cả khi bị tráo giữa chừng (lỗi loại CVE-2022-21658 của Rust): POSIX dùng `openat(O_NOFOLLOW)` và `unlinkat`; Windows giữ
  handle của thư mục mà không cho chia sẻ quyền xóa trong lúc xóa bên trong. Từ chối thư mục gốc, `.`, `..` trước khi đụng tới hệ thống file; trên Windows
  là mọi tên chỉ gồm dấu chấm và dấu cách (`. `, `...`), vì Windows bỏ các ký tự đó ở cuối tên.

### Thu hồi chứng chỉ máy khách (25/12/2026)

- `TlsConfig.revoke(crl_pem)` đặt danh sách thu hồi (CRL) cho cấu hình của `tls_config_mutual`. Chương trình tự lấy danh sách; runtime không tải gì qua
  mạng, vì OCSP/CRL trực tuyến chặn vòng sự kiện, lộ nơi đang truy cập và thường bị bỏ qua khi lỗi mạng.
- **Đóng khi nghi ngờ:** mỗi chứng chỉ trong chuỗi (trừ gốc) cần một danh sách còn hạn do chính nơi cấp ký; thiếu, hết hạn, sai chữ ký thì từ chối. Danh sách
  hỏng hoặc bị cắt cụt làm `revoke` trả `Err` và giữ danh sách cũ.
- **Từng thư viện:** OpenSSL và Node dùng `CRL_CHECK_ALL`. mbedTLS cho qua khi thiếu danh sách nên có hàm gọi lại `dgm_needs_list` để từ chối. Windows tự tra bằng
  `CertFindCRLInStore` (kiểm chữ ký) sau khi dựng chuỗi, và không nhận danh sách có phần mở rộng bắt buộc (danh sách delta hoặc chỉ phủ một phần).
- **Vé phiên:** kết nối nối lại không kiểm chứng chỉ, nên mỗi lần `revoke` tạo ngữ cảnh TLS mới (OpenSSL, Node) để vé cũ mất hiệu lực; Schannel kiểm lại ở
  mọi kết nối; mbedTLS không phát vé.
- **S1:** không `unsafe:` mới; danh sách chỉ được thay trên thread của executor.
- **Giới hạn:** không ngắt kết nối đang mở.

### Thu hồi chứng chỉ máy chủ (30/12/2026)

- `net.tls_connect_crl(addr, name, ca_pem, crl_pem)` và `fetch.Request.crl_pem` kiểm chứng chỉ của máy chủ theo cùng quy tắc và cùng code với phần máy khách ở
  trên: đóng khi nghi ngờ, cả chuỗi, chưa gửi byte dữ liệu nào khi từ chối. Không đưa danh sách thì hành vi như trước.
- **Không tự tải:** cùng lý do với phần máy khách. `crl_pem` rỗng ở `tls_connect_crl` là `Err`, không lặng lẽ thành kết nối không kiểm.
- `fetch.Client` không dùng chung kết nối giữa request có danh sách khác nhau, nên kết nối mở khi chưa kiểm không được dùng lại cho request đòi kiểm.
- **S1:** không `unsafe:` mới. Danh sách được đọc riêng cho từng kết nối và giải phóng cùng kết nối, nên không có con trỏ dùng chung.
- **Tự tải:** `fetch.Request.check_revoked` (mặc định tắt) bắt tay một lần để lấy chuỗi đã kiểm, tải mọi danh sách mà các chứng chỉ trong chuỗi trỏ tới, rồi mới
  kết nối lại với danh sách đó. Không byte ứng dụng nào đi trước khi kiểm xong; tải hỏng thì trả lỗi. Tải bằng `http://` như nơi cấp quy định: chữ ký trên danh sách
  bảo đảm nội dung. `fetch.Client` giữ danh sách một giờ. Việc quyết định vẫn thuộc thư viện TLS, code Dungeon chỉ đọc địa chỉ.
- **Danh sách chia nhỏ** (Let's Encrypt): OpenSSL và Node tự hiểu. Schannel (phần tự tra) và mbedTLS dùng `dg_crl_covers` trong `dg_crl.h`: phần `IssuingDistributionPoint` phải
  trùng một địa chỉ trong chứng chỉ và đúng loại (người dùng hoặc CA); danh sách gián tiếp, chỉ một số lý do, hoặc lạ thì coi như không có. mbedTLS không nhận phần mở rộng
  bắt buộc, nên cờ bắt buộc được hạ lúc phân tích rồi trả lại trước khi kiểm chữ ký. Test: `broken_lists_are_never_read_past_their_end` (dữ liệu hỏng đặt sát trang cấm đọc).
- **Giới hạn:** server sau bộ cân bằng tải trả chứng chỉ khác nhau giữa hai lần bắt tay thì request bị từ chối; gửi lại là được.

### HTTP/2 phía máy chủ (25/12/2026)

- **Chọn giao thức:** qua TLS, máy chủ mời `h2` rồi `http/1.1` bằng ALPN (Schannel, OpenSSL, mbedTLS, Node). Kết nối nào mở đầu bằng
  `PRI * HTTP/2.0` thì chạy HTTP/2, nên không có TLS vẫn dùng được khi khách biết trước. Không có `Upgrade: h2c`. Handler, middleware,
  `http.stream`, `http.gzip` viết như cũ; WebSocket vẫn đi HTTP/1.1 (trình duyệt tự chọn vậy).
- **Tách lõi khỏi socket:** `std.h2` (nội bộ) nhận byte vào `feed`, trả sự kiện, gom byte cần gửi vào `take`. Nhờ vậy test được từng
  khung trên mọi backend, và fuzz được bằng bản C có UBSan (`tests/fuzz/h2_fuzz.dg`). `std.http` có một task đọc và nhiều nhất một task ghi
  cho mỗi kết nối, mỗi request là một task.
- **S1:** toàn bộ viết bằng Dungeon an toàn, không `unsafe:` mới. Phần C thêm vào chỉ là chọn tên ALPN: hàm gọi lại của OpenSSL kiểm biên
  danh sách của khách trước khi so.
- **Giới hạn chống tấn công:** 100 stream mỗi kết nối, tính cả handler còn chạy sau khi khách đã huỷ (rapid reset, CVE-2023-44487);
  quá 1000 khung vô ích (huỷ, ping, settings, CONTINUATION, DATA rỗng) mà không request nào xong thì ngắt; header nén vượt `max_head` thì ngắt,
  giải nén vượt `max_head` trả 431 mà không giữ dữ liệu (bom HPACK); body đang đợi của mọi stream tối đa 4 lần `max_body`; khách không đọc
  thì stream bị huỷ sau `write_ms`; hàng đợi gửi quá 1 MiB thì ngừng đọc.
- **Header lạ:** tên viết hoa, `Connection`, ký tự điều khiển hoặc byte không phải UTF-8 chỉ làm hỏng request đó, không ngắt kết nối.
- **Giới hạn / nợ:** không server push, bỏ qua độ ưu tiên; response không nén header bằng bảng động hay Huffman.

### `fetch.client()`: giữ kết nối, HTTP/2 phía khách (25/12/2026)

- `fetch.client()` giữ kết nối theo (giao thức, địa chỉ, CA, chứng chỉ máy khách); khác một trong bốn thì không dùng chung. Server chọn `h2` qua ALPN thì mọi
  request đi chung một kết nối, còn lại dùng HTTP/1.1 giữ mở. `fetch.get`/`fetch.send` vẫn mở kết nối riêng, không đổi hành vi.
- **Cùng lõi với máy chủ:** `h2.Conn` có cờ `client`. Phía khách tắt server push, theo `MAX_CONCURRENT_STREAMS` và `HEADER_TABLE_SIZE` của server; body vượt `max_body`
  thì huỷ riêng stream đó.
- **Khi nào dùng lại kết nối HTTP/1.1:** chỉ khi response có độ dài rõ ràng, không thừa byte, là HTTP/1.1, không có `Connection: close`, không vừa `Content-Length` vừa
  `chunked`. Trước khi dùng lại thì thử đọc: đã đóng hoặc có dữ liệu không ai hỏi thì bỏ. Nhờ vậy response không bao giờ lệch sang request sau.
- **Gửi lại:** một lần, và chỉ khi an toàn: method lặp lại được trên kết nối cũ bị đứt, hoặc server báo chưa xử lý (`REFUSED_STREAM`, `GOAWAY`). POST/PATCH chỉ dùng
  kết nối vừa rảnh dưới 2 giây để ít gặp lúc server đang đóng.
- **Đợi không tốn CPU:** `net.park_raw(key, at)` cho task ngủ tới khi `net.unpark_raw(key)` hoặc hết hạn (chỉ dùng trong std). Khóa sai thì panic, không đụng bộ nhớ lạ.
- **Kết nối TCP:** tên có nhiều địa chỉ thì sau 250 ms thử thêm địa chỉ kế tiếp và lấy cái xong trước (RFC 8305); trên Windows, cổng đóng ở chính máy này báo ngay thay vì
  2 giây.
- **S1:** không `unsafe:` mới. C thêm vào là danh sách task đang ngủ, chỉ dùng trên thread của executor, và lời gọi ALPN của từng thư viện TLS.
- **Đo (Windows, bản release, server Node cùng máy, HTTPS):** 500 request nối tiếp: 4801 ms → 101 ms; 2000 request, 50 cùng lúc: 14491 ms → 106 ms (HTTP/2).
- `client.max_connections` (mặc định 64) là số request HTTP/1.1 chạy cùng lúc tới một server; request đến sau xếp hàng theo thứ tự, thời gian đợi tính vào `timeout_ms`.
- **Giới hạn:** không HTTP/2 qua `http://`; WebSocket vẫn dùng HTTP/1.1.

### WebSocket: `std.ws`
- `app.ws(pattern, ws.options(), fn(s, r): talk(s))`: `talk` là `async fn` nhận `ws.Socket`; trả về thì kết nối đóng. `s.recv() -> Option[Message]`
  (`Text`/`Binary`, `None` = đã đóng), `s.send(m) -> bool` xếp hàng rồi trả về ngay, `s.close(code, reason)`. Các `before` chạy trước khi bắt tay.
- **Kiểm tra bắt tay**: `GET`, HTTP/1.1, `Upgrade`, `Connection`, phiên bản 13 (sai → 426), khóa 24 ký tự (sai → 400). `Origin` có mặt mà khác `Host` và
  không nằm trong `Options.origins` → 403, vì trình duyệt không áp dụng CORS cho WebSocket. Khách không gửi `Origin` (không phải trình duyệt) được nhận:
  đăng nhập là việc của `before`.
- **Kiểm tra khung**: thiếu mặt nạ, bit RSV, mã lệnh lạ, khung điều khiển dài hoặc bị cắt, độ dài không tối thiểu → 1002; chữ sai UTF-8 → 1007; thông điệp (kể
  cả ghép mảnh) quá `max_message` → 1009, xét theo độ dài khai báo nên không cấp bộ nhớ trước.
- **Giới hạn (S21)**: thông điệp 1 MiB, hàng đợi gửi 1 MiB (khách đọc chậm bị ngắt thay vì làm phình bộ nhớ), ping sau 30 giây im lặng rồi ngắt sau 30 giây nữa.
  Kết nối WebSocket tính vào `max_connections`.
- **Tốc độ**: các `send` trong cùng một lượt được gộp thành một lần ghi (task `flush` nhường một lượt trước khi lấy hàng đợi); hàng đợi được lấy ra bằng
  `Rc.replace`, không copy.
- **Đóng**: `finish` gửi mã đóng, đợi khách trả lời (tối đa 5 giây), rồi mới đóng fd sau khi task đọc và task ghi đã xong, nên fd không bị dùng lại dưới tay
  chúng. Ngắt ngang dùng `dg_net_abort` (`shutdown`, Windows thêm việc đánh thức thẳng danh sách đợi) để task đang đợi thử lại và thấy lỗi. `Server.drain` gửi 1001 cho mọi WebSocket.
- **Ngoài `unsafe:` có gây UB được không? Không.** Toàn bộ `std.ws` là code Dungeon không có `unsafe:`; `Socket` chứa `Rc` nên không sang thread khác được.
  Hai task cùng `recv` trên một socket thì panic.
- **SHA-1 (ngoại lệ của S17)**: RFC 6455 bắt buộc SHA-1 cho `Sec-WebSocket-Accept`. Nó chỉ xác nhận máy chủ hiểu giao thức, không bảo vệ dữ liệu nào.
  Bản cài đặt nằm trong `std/ws.dg`, đánh dấu nội bộ, kiểm bằng vector FIPS 180 và RFC 6455 (`tests/run/a62_ws_frames`).
- **Phía khách**: `fetch.websocket(r, opt, run)` mở, chạy `run` rồi luôn đóng êm và đóng fd (cùng `finish` với máy chủ), nên không có tay cầm nào phải nhớ đóng.
  Khách che mọi khung bằng 4 byte từ `random.secure_bytes` và từ chối khung có mặt nạ; bắt tay sai khóa, phần mở rộng hay subprotocol không xin → `Err`.
- **Subprotocol**: `Options.protocols`; máy chủ chọn cái đầu tiên trong danh sách của khách mà mình có, kết quả ở `Socket.protocol`.
- **Nén (`permessage-deflate`, RFC 7692)**: `Options.compress`, tắt sẵn. Mỗi thông điệp nén độc lập (`server_no_context_takeover`, `client_no_context_takeover`) nên
  không giữ cửa sổ 32 KiB cho từng kết nối. Thông điệp dưới 256 byte hoặc không nhỏ đi thì gửi nguyên. Giải nén dừng ở `max_message` byte (bom nén → 1009), dữ liệu
  hỏng → 1007; bit RSV1 khi chưa thỏa thuận, trên khung điều khiển hay mảnh tiếp theo → 1002. Đề nghị giới hạn cửa sổ của máy chủ bị bỏ qua.
  Test: `b83_ws_deflate` (ví dụ của RFC, 600 độ dài, dữ liệu ngẫu nhiên), `ws_node.rs` (client Node có nén).

### Response gửi dần: `http.stream`
- `run` nhận `Writer`; mỗi `write` đợi hệ điều hành nhận hết nên khách đọc chậm không làm phình bộ nhớ. HTTP/1.1 dùng `Transfer-Encoding: chunked`, HTTP/1.0 kết
  thúc bằng đóng kết nối, `HEAD` không chạy `run`. `abort()` hay ghi lỗi thì ngắt kết nối thay vì gửi mảnh kết thúc, nên khách thấy body bị thiếu.
- `Writer` giữ lại sau khi `run` xong chỉ trả `false`, không chen được byte nào vào response sau. Hai task cùng ghi thì panic. Ngoài `unsafe:` không có đường gây UB:
  `Writer` chỉ gồm tay cầm socket của `std.net` và ô `Rc`. Test: `b85_http_stream`.
- Test: `tests/run/a62_ws_frames`, `a62_ws_server` (mọi backend), `crates/dg/tests/ws_node.rs` (client WebSocket của Node), `net_tls.rs` (WSS).

### Đồng hồ của vòng lặp
- `task.sleep_ms` tính từ thời điểm đầu lượt của vòng lặp (như Node), nên task tính toán lâu rồi mới ngủ sẽ thức sớm hơn đúng phần thời gian đã tính. Nhịp cố
  định thì lặp `while time.now_ms() < due: await task.sleep_ms(due - time.now_ms())` (xem `examples/game_server`).
- Windows: đồng hồ mặc định chính xác khoảng 15,6 ms. Khi lần đợi kế tiếp ngắn hơn 100 ms, vòng lặp xin độ chính xác 1 ms (`timeBeginPeriod`) và trả lại khi
  đợi lâu hơn, để chương trình rảnh không tốn điện.

### `list.extend`
- `xs.extend(ys)` là builtin `ListExtend`: cấp chỗ một lần (`dg_reserve`, kiểm tràn), kiểu không sở hữu thì `memcpy`, kiểu có sở hữu thì sao chép từng phần
  tử. `xs.extend(xs)` vẫn là lỗi biên dịch (`tests/fail/ms_extend_self`).

### Việc nền: `task.blocking`
- `task.blocking(f: owned fn() -> T + Send) -> T` viết bằng Dungeon trong `std/task.dg`: tạo kênh, builtin `JobStart` chạy closure
  `tx.send(f())` trên pool, rồi `await rx.recv()`. Pool tạo thread theo nhu cầu, tối đa 64; việc dư xếp hàng (không giới hạn độ dài).
- **Ngoài `unsafe:` có gây UB được không? Không.** Closure bắt theo giá trị và chỉ bắt được kiểu `Send`, kết quả cũng phải `Send` (S5 kiểm lúc biên dịch:
  `tests/fail/a61_blocking_rc`, `a61_blocking_ptr`); số đếm của `str`, closure và kênh là nguyên tử; thread nền không chạm trạng thái executor; socket
  từ thread nền panic (`tests/panic/a61_socket_in_job`). `JobStart` chỉ gọi được từ `std/task.dg` (`tests/fail/a61_start_job_is_internal`).
- Panic trong `f` kết thúc tiến trình như panic ở thread khác. `main` trả về thì vòng lặp đợi các việc đang chạy, để không cắt ngang việc ghi dữ liệu; một
  việc không bao giờ xong làm chương trình không thoát. Đích JS chạy `f` ngay tại chỗ.

### Nhóm kết nối: `std.pool`
- `pool.open(size, make, shut)` tạo `size` thread, mỗi thread gọi `make()` và giữ kết nối `C` của mình tới lúc `shut`. `p.run(f)` gửi closure `f` vào kênh chung,
  thread rảnh chạy `f(c)` và gửi kết quả về. Không có thread nào rảnh thì xếp hàng.
- **Ngoài `unsafe:` có gây UB được không? Không.** Kết nối (thường là `ptr` C, không `Send`) sinh ra, được dùng và đóng trên đúng một thread; `f`, `make`, `shut` chỉ bắt
  giá trị `Send` và kết quả của `f` phải `Send`, nên kết nối không trả ra ngoài được (`tests/fail/b86_pool_returns_connection`, `b86_pool_captures_rc`).
- Builtin nội bộ `count_jobs(jobs, threads)` chỉnh hai số đếm dưới khóa của hàng đợi việc nền: thread của pool không tính vào trần 64 của `task.blocking` và lúc rảnh không
  giữ chương trình lại; việc đang chờ hay đang chạy thì có, nên `main` xong vẫn đợi chúng như `task.blocking`.
- Thread đang rảnh được đếm ngay trên kênh việc (`parked`): lúc `Sender` cuối cùng mất, chính lời hủy đó cộng số thread này vào số việc đang chạy, nên chương trình
  đợi `shut` của chúng xong rồi mới thoát, kể cả khi `Pool` chỉ mất vì `main` xong.
- Mọi bản sao của `Pool` bị hủy thì thread tự đóng kết nối và thoát (`rx.next()` trả `None`); `close()` làm việc đó và đợi xong. JS và wasm: một kết nối, chạy tại chỗ.
- `print` giữ khóa của `stdout` cho cả dòng, nên hai thread in cùng lúc không trộn vào nhau.
- Lỗi kiểu phát sinh khi đơn hình hóa một hàm generic của std nay chỉ vào lời gọi trong code người dùng, kèm ghi chú vị trí trong std.

### Tín hiệu dừng: `os.stop_signal`
- Chưa gọi thì tín hiệu giết chương trình như thường. Từ lần gọi đầu, tín hiệu thứ nhất (SIGINT/SIGTERM; Windows: Ctrl+C, Ctrl+Break, đóng console, tắt máy)
  hoàn tất mọi lời đợi và mọi lời gọi về sau; tín hiệu thứ hai giết chương trình. Handler POSIX chỉ dùng thao tác an toàn trong tín hiệu (atomic, `write`,
  `signal`, `raise`). Ngoài `unsafe:` không có đường gây UB: không mã Dungeon nào chạy trong handler.
- `dg run` không chết vì Ctrl+C mà đợi chương trình con. `http.serve` tự đợi tín hiệu, gọi `Server.drain(10000)` rồi trả `Closed`.

### Lambda `async fn`
- `async fn(x): ...` là closure trả về `task.Task[T]`; `await` và `?` dùng được trong thân, kiểu trả về ghi được (`async fn(s: str) -> Result[int, str]: ...`).
- Front-end sinh hai hàm: thân bất đồng bộ (hàm `async` thường, sở hữu bản sao của mọi biến bắt và tham số) và closure chép các giá trị đó rồi khởi động thân. Không có
  IR mới, nên mọi backend chạy như nhau. Mỗi lần gọi là một task riêng với bản sao riêng.
- **Ngoài `unsafe:` có gây UB được không? Không.** Task không giữ con trỏ nào tới người gọi: tham chiếu (`ref struct`, `-> ref`), `fn` mượn, `task.Group`, handle của thread
  đều bị chặn cả ở biến bắt lẫn tham số, kể cả khi lambda là đối số trực tiếp. Không thành `+ Send`, không đưa vào `s.spawn` được; đường vòng còn lại bị executor
  chặn bằng panic. Test: `tests/run/b84_async_lambda`, `tests/fail/b84_*`.
- Kiểu trả về ghi trên lambda thường trước đây bị bỏ qua; nay được kiểm.

### `()` trong container
- `()` nằm trong ô nhớ (phần tử list/kênh/`Rc`, field, biến) hạ thành `u8` 0 (`slot_ty`), giống future trả `()`; kết quả hàm vẫn là `Unit`.

### Giới hạn / nợ
- Hủy chỉ có hiệu lực tới khi tiến trình thoát (không bắt được panic); khung của task đang chạy lúc panic không được dọn; không `task.run` (chỉ `async fn main`); `std.thread` + async: xem "Thread và async".
- Thứ tự `print` giữa các task chỉ bảo đảm khớp C = JS khi dựa vào timer/`await` (JS vi-nhiệm vụ và hàng đợi FIFO của C
  trùng nhau trong các mẫu thông dụng, không bảo đảm khi nhiều task cùng sẵn sàng sau chuỗi `await` dài khác nhau).
- Test: `tests/run/a55_*` (thứ tự timer, kết quả con, nhóm lồng, `?`, đệ quy, `fn` mượn qua `await`), `tests/panic/a55_*`
  (panic con hủy anh em, nhóm lồng, panic eager), `tests/fail/a55_*`, `crates/dg-front/tests/async_ir.rs`,
  `crates/dg/tests/async_tasks.rs` (10 000 task), `crates/dg/tests/async_cancel.rs` (khung bị hủy được giải phóng, đếm
  allocation), `clif_diff` (C = Cranelift).

## LSP giai đoạn 5: member completion, references, rename, definition (06/12/2026)

Code: `crates/dg/src/lsp.rs` (+ `lsp/nav.rs`), front end `dg-front` (`Analysis.refs`, `Analysis.members`).
Test: `crates/dg/tests/lsp_features.rs` (JSON-RPC qua stdio, project tạm hai file). LSP vẫn offline và chỉ đọc:
không chạy build script / script của c-dep (S15); `import c` chỉ dùng cache có sẵn như trước.

### Nguồn dữ liệu: front end báo "tên này trỏ tới khai báo nào"
- `analyze_with` trả thêm `refs: Vec<RefInfo { span, name, def, first, parent }>`. `def` là span khai báo
  (định danh biểu tượng): `FnDecl.span` (hàm, method), span `struct`/`enum`/`trait`, span field / variant, span
  chỗ gắn biến (`let`/`for`/mẫu/tham số/tham số lambda). `span` là đoạn chữ chứa tên; tên là lần xuất hiện
  nguyên-từ đầu (`first`: khai báo, kiểu, đối số có tên) hoặc cuối (`a.b` → `b`). `parent`: enum đứng trước variant
  (`Shape` của `Shape.Circle`).
- Ghi tại chính chỗ checker đã phân giải tên (đã có cho hover): biến (`name_expr`, gán, gọi closure), `call_fn`
  (hàm, method, hàm module), struct ctor, variant (biểu thức, gọi, mẫu), field, đối số có tên (`map_args`), kiểu
  (`resolve_ty_in`, `impl X`, `impl Trait for`, bound `T: Trait`). `Globals.refs` là `RefCell<Option<..>>`: `None`
  khi build bình thường (không tốn gì). Ghi cho mọi file đã nạp (không chỉ file chính); hàm generic ghi cả ở lượt
  kiểm bound nên thân generic chưa dùng vẫn có ref.
- `Analysis.members: Vec<MemberSet { span, items }>`: ở mỗi biểu thức `recv.name` của file chính, các ứng viên của
  `recv`: struct → field + method (inherent, `impl Trait`, `impl Trait[Args]`), str/list/dict/... → `builtin_methods`
  (chữ ký lấy từ `builtin_sig`, hoặc từ hàm `__str_m`/`__list_m` của prelude, in dạng `str.m(..)`), `module.` → hàm/
  struct/enum/const của module, `Enum.` → variant + hàm không `self`. `detail` là chữ ký.

### Tính năng
- **Completion** (`lsp/complete.rs`): từ dưới con trỏ được thay bằng tên giữ chỗ `__dg__` (`dg_front::UNFINISHED_NAME`). Checker gặp tên đó thì ghi mọi tên trong phạm vi
  (biến, tham số, khai báo, module) vào `Analysis.members`; sau dấu chấm thì ghi thành viên của giá trị như cũ. File không đọc được thì dòng đang gõ rút gọn còn `recv.__dg__`,
  từng dòng lỗi khác thay bằng `pass` rồi dòng trống cho tới khi đọc được (tối đa 40 lần). Không biết kiểu của giá trị thì không gợi ý gì sau dấu chấm.
- **Project**: mọi `.dg` dưới thư mục module (`src/` của `dg.toml` gần nhất, nếu không thì thư mục của file;
  bỏ `.`-folder, `target`, `node_modules`, tối đa 1000 file) mỗi file được phân tích như file chính; tài liệu đang
  mở (chưa lưu) đè lên đĩa. Kết quả phân tích từng file được giữ giữa các request và chỉ dùng lại khi chính file đó, mọi module
  và mọi header C nó đã nạp còn nguyên nội dung (`nav::Cache`), nên sửa một file chỉ phân tích lại file đó và nơi import nó.
- **References / rename**: biểu tượng = `(file khai báo, span khai báo)`; kết quả = mọi `Occ` cùng khóa trong file
  người dùng (không bao giờ vào std). Khai báo chưa dùng lấy từ duyệt AST (`collect_decls`).
  Rename từ chối kèm thông báo: từ khóa, tên dựng sẵn (`print`, kiểu nguyên thủy, `Some`...), ký hiệu của std/prelude,
  `self`, method của trait khai báo ngoài project, khai báo nằm trong gói, tên mới không hợp lệ / là từ khóa / đã
  dùng trong phạm vi (biến: bất kỳ tên trùng trong hàm; hàm/kiểu: cùng file + prelude; field/method: cùng kiểu;
  variant: cùng file), file trong project có lỗi cú pháp hoặc không nạp được import. Cuối cùng phân tích lại project
  đã đổi tên: có lỗi mới → từ chối (bắt va chạm tên mà kiểm tĩnh bỏ sót).
  Method của trait đổi cùng khai báo trong trait và mọi `impl`. Tên module ở chỗ dùng (`util.f`) hoặc alias: chỉ đổi trong file này
  (thêm/sửa `as ...`). Đoạn cuối đường dẫn sau `import`: đổi module, tức là đổi tên file, mọi `import` và chỗ dùng; cần editor nhận
  `resourceOperations: rename`, không có thì từ chối.
- **Inlay hint**: kiểu suy ra sau mỗi tên được gắn mà không ghi kiểu (`let`, `for`, mẫu, tham số lambda); bỏ tên bắt đầu bằng `_`
  và kiểu chưa suy ra được. Trong hàm generic hiện tên tham số kiểu (`T`).
- Thân hàm generic: hover, completion và ref theo bound (`x.` với `x: T` liệt kê method của các trait trong bound).
- **Definition**: theo `refs` của file hiện tại (đi qua module người dùng, sang std); `import util` / `import std.x`
  nhảy vào file module; không có thì quay về tra cứu cú pháp trong file như cũ.
- **std chỉ-đọc**: nguồn std nhúng trong binary được ghi một lần ra `~/.dg/std-src/<version>/<mod>.dg` (file
  thật, đặt read-only) rồi trả `file://` đó. Chọn file thay vì tài liệu ảo (`dg-std:` + request riêng) vì mọi
  editor mở được mà không cần phía client; không cần mạng. Không ghi được → định nghĩa trong std trả `null`.

### Giới hạn
- `const` của std không có định nghĩa để nhảy tới.

## Bắt panic theo từng phần việc: `task.catch_panic` (30/12/2026)

- **API:** `await task.catch_panic(work) -> Result[T, str]`; `App.catch_panics()` của `std.http` bọc riêng handler, middleware, hàm stream và hàm WebSocket của người dùng, không bọc mã của server.
  Phải gọi tường minh: chương trình không gọi thì panic vẫn kết thúc tiến trình như trước. Panic luôn được in ra stderr. Lỗi dự tính trước vẫn trả `Result`.
- **Phạm vi:** task gốc của phần việc giữ một `dg_guard`; task con thừa kế nó. Khi panic, `dg_task_catch` gửi thông điệp cho bên chờ, `dg_fr_unwind` dọn các khung hàm, `longjmp` về `dg_task_run`,
  rồi `dg_catch_clean` hủy mọi task đang treo thuộc guard đó. Guard lồng nhau: guard trong cùng còn sống nhận panic.
- **Task dùng chung:** task nền của thư viện mà nhiều phần việc dựa vào (ghi HTTP/2, đọc ghi WebSocket, `fetch.Client`, WebRTC) gọi `apart_next_raw()` nên không thuộc guard nào; nếu không, một handler
  panic sẽ để cờ "đang ghi" bật mãi và treo cả kết nối.
- **Ngoài `unsafe:` có gây UB được không? Không.**
  - *Giải phóng hai lần:* khung task trước đây giữ cả giá trị cũ lẫn mới sau một lần move, vì task luôn chạy tới cuối. `dg_ir::caught::one_owner_at_a_time` xóa ô nguồn ngay khi move, và hàm khởi tạo
    task xóa tham số sau khi giao cho khung. Chỉ làm khi chương trình có `catch_panic`.
  - *Con trỏ treo:* thread của `thread.scope` mượn biến trên stack; khung `dg_scope_abandon` chờ chúng xong trước khi nhảy. Task bị dừng được gỡ khỏi hàng đợi chạy và hộp thư trước khi giải phóng.
  - *Giá trị rỗng:* task bị hủy không gửi kết quả; bên ngoài đang chờ nó thì panic `kênh đã đóng`.
  - *Dữ liệu sửa dở:* `Rc`/`Arc` đang `update` lúc panic giữ trạng thái "đang cập nhật", dùng lại thì panic.
  - *Hàm nội bộ* `catch_next_raw` không gọi được từ mã người dùng (`fail/c49_catch_next_is_internal`).
- **Không bắt được:** tràn ngăn xếp, hết bộ nhớ của khung task khi đang dọn, panic trên thread của `thread.scope`, `Pool` và `task.on_threads`, mọi panic trên `wasm32` (không có `setjmp`). Socket và file mà
  phần việc bị dừng đang mở không tự đóng.
- **JavaScript:** guard gắn vào đối tượng task; task thuộc guard đã dừng ném `STOPPED` ở lần `await` kế tiếp.
- **Ghi sổ dọn dẹp chỉ ở nơi cần** (`crates/dg-cgen/src/panics.rs`, 30/12/2026). Với mỗi hàm, compiler tính biến nào có thể đang giữ giá trị heap ở mỗi điểm có thể panic, và chỉ ghi sổ các biến đó:
  - Không có biến nào thì hàm không ghi sổ.
  - Hàm chỉ panic tại chỗ (tràn số, chia cho 0, chỉ số, ép kiểu, `panic`, `d[khóa]`): bản release qua LLVM ghi sổ trong nhánh lỗi, trên bản sao của biến, nên đường chạy thường không tốn gì.
  - Hàm có gọi hàm khác có thể panic: ghi sổ ngay trước lệnh cấp ngoài cùng đầu tiên cần tới nó.
  - Cranelift dùng chung danh sách biến đã rút gọn nhưng ghi sổ ở đầu hàm; backend C ghi mọi biến ở đầu hàm.
  - Hàm được C hoặc Python gọi vào giữ cách cũ: mọi biến, ở đầu hàm.
  - Bỏ sót một biến thì chỉ rò, không giải phóng hai lần. Hủy giá trị có kênh, luồng, closure hay `Rc` được coi là có thể panic.
- **Hết bộ nhớ thật sự** (hệ điều hành từ chối cấp phát) vẫn bắt được, nhưng biến của các hàm không ghi sổ lúc đó bị rò. Yêu cầu quá lớn như `s.repeat(n)` là lời gọi có thể panic nên không rò.
- **Đo** (release, windows-x64, chương trình không dùng → có dùng `catch_panic`): đếm từ bằng `dict` 356 → 356 ms, dựng và duyệt cây 234 → 233 ms, `fib(40)` 385 → 385 ms, sàng 428 → 426 ms,
  hàm rất nhỏ giữ `str` 0 → 0 ms cho 200 triệu lần gọi. Gọi `async fn` xong ngay 249 → 252 ns, có nhường 703 → 732 ns; mỗi lần bọc thêm khoảng 0,7 µs.
  Trước khi rút gọn: `dict` 377 ms, cây 255 ms, hàm nhỏ 830 ms.
- **Kiểm:** `run/c49`, `c50`, `c51`, `c52` (18 loại panic khi hàm đang giữ giá trị heap) trên C, Cranelift, LLVM và JS; `crates/dg/tests/catch_panic.rs` đếm cấp phát qua 2000 lần panic. Khi phát triển, cả `tests/run_all.sh` đã chạy với phép biến đổi này bật cho
  mọi chương trình (1268 ca đạt).

## Module Python: panic không rò (06/12/2026)

- Trên Windows, `longjmp` của CRT tháo từng khung bằng bảng unwind, mà hàm sinh qua Cranelift và LLVM không có bảng đó. x64 dùng cặp
  `dg_sj_set`/`dg_sj_long` riêng, arm64 dùng `__mingw_setjmp`/`__mingw_longjmp`: chỉ lưu và khôi phục thanh ghi.
- Panic trong `@export_python` (cùng thread) → `RuntimeError("panic: <msg>")` bằng `setjmp`/`longjmp`
  (`dg_py_jmp`). `longjmp` không chạy drop nên mỗi hàm tới được từ một export (hoặc từ callback C, `dg_cb_jmp`) —
  `cleanup_funcs` trong `dg-cgen` — đăng ký một `dg_frame` (`DG_FR_ENTER` .. `DG_FR_LEAVE`) chứa con trỏ tới các
  local sở hữu (tham số, local bị IR drop, tạm đã chuyển đi được zero trước khi đọc) và một hàm `dg_fdN` drop chúng.
- Đường panic (`dg_panic_at`) chép thông điệp trước, rồi `dg_fr_unwind(base)` drop mọi frame trên `base` (giá trị
  `dg_fr_top` lúc vào export / callback) theo thứ tự ngược, rồi `longjmp`. Đối số đã đổi từ Python do wrapper sở hữu và
  được drop ở nhãn `fail:`; hàm đích của export nhận bản sao nên frame của nó drop phần của nó, không trùng.
- Backtrace debug (`DG_BT`): wrapper Python giờ `DG_BT_SAVE()` / `DG_BT_RESTORE()` như wrapper callback, nên vòng
  vẫn cân bằng sau mỗi panic bị bắt (hiện module Python không build với `DG_BT`; macro rỗng).
- Kiểm: `crates/dg-cgen/tests/python.rs` (`panic_unwind_*`: tuple/Option/struct/list/dict/str, phương thức, closure, vòng
  lặp, đệ quy, control không unwind phải rò, `_dg_bt_depth() == 0`), `crates/dg-cgen/tests/run.rs`
  (`python_callback_panic_leaks_nothing`), `tests/python/leak*.{dg,py}` (100k panic, debug + release, đếm bằng
  `_dg_live_allocs()` do `DG_ALLOC_CHECK=1 dg build --python` thêm vào module; chỉ để test).

### Khung dọn trong mã Cranelift và LLVM (25/12/2026)

- Tập hàm, tập local và quy tắc "tạm đã chuyển đi thì zero trước khi dùng" lấy từ một nơi: `dg_cgen::cleanup_frames` và
  `dg_cgen::consumed_temps`, dùng chung cho C, Cranelift và LLVM, nên ba backend không thể lệch nhau về ai drop giá trị nào.
- Ở đầu hàm (sau khi mọi slot đã zero hoặc nhận đối số), mã sinh ra ghi vào stack một mảng cặp `{hàm drop, địa chỉ slot}` kết thúc bằng
  null và một `dg_frame` 24 byte, rồi gọi `dg_w_fr_enter(frame, cặp)`; `dg_w_fr_leave(frame)` đứng trước mọi `return`. Hàm drop là
  wrapper `WrapOp::Drop` có sẵn. Địa chỉ slot thoát ra runtime nên LLVM không được bỏ lệnh ghi zero trước một lời gọi có thể panic.
- Một câu lệnh đọc trọn một tạm: chép sang slot mới không đăng ký, zero slot cũ, rồi mới tính. Từ đó callee là nơi duy nhất drop.
- `panic(msg)` không chuyển `msg` đi: thông điệp được chép trước khi unwind, nên khung của hàm vẫn drop nó.
- `dg-opt` giữ các `Drop` nằm sau một panic khi chương trình có callback C hoặc export Python: chúng không chạy, nhưng cho biết local nào
  là chủ sở hữu. Bỏ chúng thì khung dọn thiếu slot và rò.
- Module Python debug (mọi đích Cranelift hỗ trợ): đơn vị C là helper + glue (`emit_helper_unit_python`), mỗi export có một vỏ C tĩnh mang tên hàm cũ,
  đổi struct theo giá trị sang quy ước con trỏ của `dg-clif` (cùng `clif_target` với callback). `--release` đi đường LLVM. Backend không hỗ trợ chương trình thì mới quay về C.
- **Ngoài `unsafe:` có thể gây UB không?** Không có đường mới từ mã Dungeon: chỉ callback C (gọi trong `unsafe:`) và export mới tới được
  unwind. Drop hai lần bị chặn bằng quy tắc zero ở trên; bản cố ý bỏ lệnh zero làm `callback_ownership` hỏng ở mọi chế độ có giá trị chuyển đi.
- **Trạng thái không phải local (25/12/2026).** Chỉ hai builtin giữ trạng thái trong lúc chạy mã người dùng, và cả hai tự đặt một `dg_frame`:
  `thread.scope` (`dg_scope_begin`; bị bỏ dở thì đợi mọi thread rồi mới tới khung của hàm bao ngoài, nơi biến chúng mượn bị giải phóng) và
  `Arc.update` (`dg_arc_begin`, chỉ sinh khi chương trình có callback C hoặc export; bị bỏ dở thì nhả khóa và đặt `busy`, lần dùng sau panic, như
  mutex bị "poison" của Rust, vì giá trị có thể đang sửa dở). Khung của `update` ngoài cùng nằm trong thread-local, `update` lồng nhau mới cấp phát.
  `Rc.update` bị bỏ dở giữ nguyên `busy`. Hệ quả: thread con chờ một tin mà thân scope chưa kịp gửi thì lời gọi treo, như `std::thread::scope` của Rust;
  thread con đụng `Arc` bị bỏ dở thì panic trên thread đó, tức là kết thúc tiến trình.
- Kiểm: `crates/dg/tests/callback_ownership.rs` (`--alloc-check`: số cấp phát còn sống sau panic trong callback, C = Cranelift, LLVM cùng số).

## Runtime tách riêng cho debug windows-x64 (23/12/2026)

- `dg_cgen::emit_helper_unit_split` trả đơn vị helper (chỉ có khai báo runtime + `static inline`) và mã nguồn runtime.
  `rtsplit` tách cơ học: mỗi mục ở cột 0 bắt đầu bằng `static ` mà không phải `static inline ` thành prototype/`extern` trong
  helper và mất `static` trong runtime. Header phải giữ cách viết đó: `}` của hàm ở cột 0 hoặc cùng dòng, không để `#if`
  chia đôi ngoặc trong thân hàm.
- `link_clif` biên dịch runtime một lần cho mỗi tổ hợp `#define DG_*` (khóa cache = nội dung + cờ biên dịch), rồi link như
  một object thường; `-ffunction-sections` để linker PE bỏ phần không dùng.
- Đo (`33_dungeon_sim`, thêm một struct mới mỗi lần, trung vị 20 lần xen kẽ, máy đang tải): 502 → 474 ms và 442 → 423 ms.
  Chỉ sửa thân hàm thì không đổi (helper đã có cache). Release và các target khác không dùng đường này.

## Backend LLVM IR (giai đoạn 6, MVP mục 3, 07/12/2026)

Mục tiêu: build `--release` nhanh bằng LLVM mà không dựng LLVM riêng. Crate `dg-llvm`
(`compile(&Program, Target) -> Compiled { ir, wraps }`), mặc định của `--release` trên Windows, Linux và macOS, cả x64
lẫn arm64. `linux-riscv64` cũng vậy; `wasm32` và `--backend c` giữ đường C.

- **Cùng khuôn với Cranelift**: lấy IR đã tối ưu + hạ async, sinh LLVM IR dạng chữ cho *thân hàm người dùng*;
  mọi thứ phức tạp (chuỗi, list, dict, kênh, async runtime, closure drop/clone, format, panic) ở *đơn vị
  helper* C (`dg_cgen::emit_helper_unit_release` = như `emit_helper_unit` nhưng không có backtrace, vì build
  release C không có) và được gọi qua đúng các wrapper `dg_w_*` của Cranelift. Layout struct/enum/list… dùng
  `Layouts` chung (C ABI, có `_Static_assert` trong helper). Quy ước gọi giữa hàm người dùng y hệt Cranelift:
  vô hướng theo giá trị, aggregate theo con trỏ tới bản sao của callee, kết quả aggregate qua con trỏ ẩn.
- **Tự làm trong IR**: số học có kiểm tra tràn (`llvm.{s,u}{add,sub,mul}.with.overflow` + nhánh lạnh gọi
  `dg_w_panic_overflow` kèm chuỗi vị trí tĩnh), `/ % << >>`, ép kiểu có kiểm tra, so sánh, điều khiển luồng
  (`br`/`switch`), local (mọi local là `alloca` ở entry; `mem2reg`/SROA đưa vô hướng vào thanh ghi), truy cập
  field/variant theo offset, chỉ số list/mảng có kiểm tra biên, gọi hàm, closure (stub `void(env, ret, argv)`).
  Hàm người dùng là `internal` nên LLVM inline được; thuộc tính `sspstrong` thay cho `-fstack-protector-strong`
  mà đường C nhận từ cờ hardening.
- **Phạm vi / quay về C**: kiểm tra tập con dùng chung với Cranelift (`dg_clif::supported`:
  struct C opaque theo giá trị, hàm C variadic nhận closure) + chế độ test.
  Quay về C in một dòng `ghi chú: backend llvm chưa hỗ trợ (lý do), dùng backend C`.
- **Tự làm thêm cho tốc độ**: `ListLen`/`StrLen` (đọc `len`), nhánh nhanh của `ListPush` (`len < cap`; tăng
  dung lượng vẫn qua wrapper), `FloatSqrt/Abs`, `IntAbs`, `CharIsDigit`, `PtrIsNull`; metadata `!tbaa` cho
  vô hướng theo kiểu LLVM và cho header list/str (`len`/`data`) để LLVM đưa chúng ra khỏi vòng lặp (tắt khi
  chương trình có union C, vì union đọc một vùng nhớ bằng nhiều kiểu).
- **Toolchain** (`toolchain::link_llvm`): helper biên dịch ra bitcode (`-emit-llvm`; `-flto` không dùng được cho macOS), rồi gộp
  vào module của người dùng trước khi tối ưu (xem "Link release" bên dưới), nên wrapper được inline như một translation unit của
  đường C. Không gộp thì dictcount chậm hơn C ~30% (mỗi wrapper là một lời gọi, struct list thoát địa chỉ nên không vào thanh ghi).
- **Số nguyên hẹp qua callback C** (`Target::callers_widen_integers_below`): System V x64 và macOS đòi bên gọi mở rộng `bool`,
  8 và 16 bit lên 32 bit; Windows và AAPCS64 thì không; RISC-V đòi mở rộng mọi số dưới 64 bit, và số 32 bit luôn mở rộng theo dấu kể cả `u32`. Chỉ hàm được truyền cho C mang `signext`/`zeroext`, vì mọi wrapper khác nhận
  giá trị qua con trỏ. Ghi sai thuộc tính này là đọc bit rác, nên `tests/ffi/04_cases` gọi một callback `i8/u16/bool` từ giá trị rộng
  hơn, ở cả debug và release trên mọi máy CI.
- **Kiểm tra**: `crates/dg/tests/llvm_diff.rs` chạy `tests/run` + `tests/panic` bằng `--release --backend c`
  và `--release --backend llvm`, so stdout/stderr/mã thoát từng byte; lùi về C in một dòng ra stderr nên cũng bị tính là khác. Đo tốc độ:
  `BACKEND=llvm bash bench/run.sh` (so với `BACKEND=c`).
- **Giới hạn**: object
  helper là bitcode nên thư viện runtime dựng sẵn (nếu có) cũng phải có bản bitcode để inline; mỗi biểu thức tạm
  có một `alloca` riêng nên khung stack của hàm lớn có thể to hơn bản C.

### Ráp đợt 2 (07/12/2026): mặc định trên windows-x64
- **Release mặc định = LLVM** (`dg build|run --release` không có `--backend`): `try_llvm` chạy khi không `--backend c`/`clif`
  và không `--python`; ngoài tập con (hoặc `dg emit-c`) in một dòng ghi chú rồi dùng C. Target mà `llvm_target` không
  biết ABI: vẫn C, không ghi chú (chỉ `--backend llvm` tường minh mới báo). `import c`/`[c-deps]` vẫn đi đường LLVM (helper
  `#include` header, object c-dep đưa vào lệnh link zig); header lệch layout → lùi về C như clif. `dg test` luôn là
  build debug (không có `--release`).
- **Link debug bằng linker riêng** (`toolchain::own_link_pe`): `link_clif` trên windows-x64 link object người dùng +
  helper đã cache + các mảnh mingw CRT bằng `dg_link::link_pe_x86_64`. Các input CRT (crt2.obj, libmingw32/zigc/
  compiler_rt, các `api-ms-win-crt-*.lib`, kernel32...) học một lần từ `zig cc -v` (dòng `lld-link`) rồi chép vào
  `~/.dg/cache/clif/win-<zig>-<triple>-{plain,net}/` (biến thể `net` thêm `-lws2_32`). Lỗi linker (input không hỗ trợ,
  `[c-deps]` cần import lib dạng dài, thư viện hệ thống `libs`) → in `ghi chú: linker riêng không link được (...), dùng
  zig để link` và link bằng zig. Kiểm tra: `tests/clif_diff.rs`, `tests/llvm_diff.rs` (0 lần lùi về zig trên mọi chương trình không `import c`;
  so với đường C).
- **Link release bằng linker riêng** (`link_llvm`, windows-x64, không `libs`): helper C vẫn
  biên dịch ra bitcode (cache theo nội dung); module `.ll` của người dùng biên dịch lại với
  `-Xclang -mlink-builtin-bitcode -Xclang <helper bitcode>` (không `-flto`, có `-ffunction-sections -fdata-sections`)
  nên cả hai thành MỘT module: clang chỉ kéo vào và internalize phần helper mà module người dùng dùng tới, rồi `-O3`
  tối ưu chung (wrapper vẫn inline như LTO, phần còn lại của helper bị globaldce) và ra MỘT object COFF native, cache
  theo nội dung + tên helper trong `~/.dg/cache/llvm/`. Vì `-mlink-builtin-bitcode` bỏ cái không ai tham chiếu,
  `main` nằm trong module người dùng (forwarder gọi `dg_helper_main` của helper release; bản debug/clif vẫn là `main`).
  Object đó đi qua `own_link_pe` (cùng mảnh mingw CRT như đường debug, `win-<zig>-<triple>-{plain,net}`), nên zig chỉ còn là
  trình biên dịch LLVM. PE ra có `DYNAMIC_BASE|HIGH_ENTROPY_VA|NX_COMPAT` (0x8160), không bảng symbol, giống nhau
  từng byte giữa hai thư mục làm việc (`pe_link.rs`). Lỗi linker → in
  `ghi chú: linker riêng không link được (...), dùng zig để link` và link đúng object đó bằng zig. Target khác cũng gộp như vậy
  và link bằng zig, với cùng cờ bảo vệ của đường C (PIE, RELRO, stack protector). 
- **Link release linux-x64 và linux-arm64 bằng linker riêng** (`dg_link::link_stripped_static_pie`): giữ section nào đi tới được qua relocation từ
  `_start`, từ `.init`/`.fini`/`init_array`/`fini_array`/`preinit_array` và từ section có `SHF_GNU_RETAIN`; nhóm COMDAT sống chết cùng nhau. Bảng
  unwind không giữ hàm sống, nhưng dữ liệu nó trỏ tới (LSDA, personality của C++) thì được giữ. Bỏ luôn symbol và `.debug_*`. Đo trên
  `dictcount`: file chạy 25 KB (zig 24 KB, chưa bỏ section là 1,7 MB), build lại 116 ms so với 255 ms.
  - **Hằng và chuỗi gộp được** (`SHF_MERGE`) cắt thành từng mảnh: chỉ giữ mảnh có relocation trỏ tới, xếp theo nội dung và căn mỗi mảnh theo
    section. Giữ cả section thì file phụ thuộc máy build: thứ tự hằng số trong `libzigc.a` khác nhau giữa Windows và Linux (job
    `repro-compare` bắt được). Relocation qua symbol có tên lấy mảnh tại symbol rồi mới cộng addend, vì lệnh có hằng tức thời đi sau mang addend
    `-5`. Section hằng bị trỏ tới bằng symbol của section kèm relocation tính từ PC thì để nguyên, vì không suy ra được mảnh.
  - **Segment nối liền trong file**: địa chỉ nhảy một trang, còn file không chèn byte 0 (như lld), nên trang 64 KB của arm64 không làm
    phình file. `PT_GNU_STACK` ghi 16 MB như zig: musl lấy số này làm cỡ ngăn xếp cho thread do thư viện C tự tạo.
  - **AArch64** (`aarch64.rs`): TLS descriptor đổi thẳng thành offset cố định. Giá trị không vừa trường lệnh, object lẫn hai kiến trúc hay relocation
    lạ đều là lỗi, rồi lùi về zig. Đã đối chiếu 96.591 lệnh của một chương trình (musl, thread, TLS, số thực) với bản lld: cùng đích.
- **Module Python** (`dg build --python --release`): cùng đường LLVM. Phần dán CPython nằm trong helper bitcode, module IR chỉ xuất
  `PyInit_<tên>`; mọi hàm khác là `internal` hoặc `hidden`, nên hai module nạp chung một tiến trình (kể cả với `RTLD_GLOBAL`) không
  thể gọi nhầm hàm của nhau. Panic vẫn thành `RuntimeError` qua khung dọn chung với callback C. zig link vì linker riêng chưa làm
  thư viện động. Ngoài `unsafe:` có thể gây UB không? Không: chỉ đổi backend, phần dán và luật sở hữu giữ nguyên
  (`tests/python/leak*`, chạy cả debug lẫn release).
- **Debug info** (`-g --release`, `dg_llvm::compile_for_debugger`, `dg-llvm/src/debug.rs`): không có `-g` thì IR không đổi một
  byte. Có `-g`: mỗi hàm có dòng nguồn một `DISubprogram`, mỗi lệnh một `DILocation` lấy từ `SetLoc` gần nhất (biểu thức từ
  file khác dùng `DILexicalBlockFile`), mỗi local một bản ghi biến; kiểu dùng `Layouts` chung nên offset
  field đúng với mã. Enum là struct gồm `tag` và các field `<Biến thể>_<n>`. Biến tạm của front mang tên `$t` khi có `-g` để
  bỏ qua. Stub closure và `dg_clif_entry` cũng có `DISubprogram`, helper biên dịch với `-g`, vì hàm được inline vào nơi không
  có `DISubprogram` sẽ mất dòng. Vẫn `-O3` và vẫn gộp helper bằng `-mlink-builtin-bitcode`; chỉ khác bước link: zig/lld link
  để có `.pdb` (linker riêng chưa viết PDB). Linux dùng cùng metadata nhưng ghi DWARF 4 ngay trong file chạy (zig link, vì linker riêng bỏ `.debug_*` ở bản release). macOS cũng DWARF, nhưng theo cách của Mach-O:
  file chạy chỉ trỏ tới file `.o` trong cache của `dg`, nên xoá cache thì mất debug info. `-g` không
  kèm `--release` và `--backend c` vẫn qua C với `#line`.
  Tránh hiện giá trị sai: CodeView của LLVM ghi `S_CONSTANT` cho cả biến khi một phần của nó từng là hằng (số 0 lúc
  khởi tạo, số 0 sau khi move). Nên vô hướng Copy dùng `#dbg_declare` kèm `#dbg_value(poison)` ngay sau số 0 khởi tạo; các kiểu
  còn lại dùng `#dbg_value(.., DW_OP_deref)` trên địa chỉ: còn trong bộ nhớ thì hiện đúng, bị SROA tách thì mất hẳn.
  An toàn: chỉ thêm metadata, không thêm thao tác bộ nhớ nào, nên không mở đường tới UB ngoài `unsafe:`.
  Giới hạn: `Rc`/`Weak`/kênh/closure hiện là con trỏ trần; mọi biến ở phạm vi hàm (biến trùng tên ở hai khối hiện hai lần); biến vô
  hướng có lúc là hằng sau khi tối ưu vẫn có thể bị LLVM ghi thành `S_CONSTANT`.
- **Gom section không dùng** (`dg-link`, `gc_sections`, như `--gc-sections` của lld; áp dụng cho cả link debug):
  đánh dấu từ entry, `_tls_used`, mọi `.CRT$*`/`.tls*`; section COMDAT liên kết và `.pdata$f` của đúng một hàm sống/chết
  theo hàm (không bao giờ giữ hàm sống); import chỉ mã chết dùng thì bỏ. Không có bước này archive CRT (compiler_rt kéo
  cả 154 KB) làm exe release 220 KB; có thì hello 13 KB, dictcount 17 KB, net echo 97 KB (zig/lld: 74/78/165 KB, vì zig
  không gom `.pdata`/`.xdata` của hàm chết). Giới hạn thật: độ mịn là section, object build không có
  `-ffunction-sections` hoặc `.pdata` gộp nhiều hàm (crt2.obj) giữ nguyên cả cục; chưa tách entry `.pdata`.
  Hàm người dùng nay `align 64` (xem "Căn hàm"): với `align 32` fib chậm ~9% vì hàm rơi vào vị trí 32 mod 64.


### Căn hàm (07/12/2026)
- Hàm người dùng sinh `define ... align 32` (mặc định IR là 16). `bench/fib` (chỉ call/ret) chậm hơn đường C ~7-10% (min-of-15: 476 vs 437 ms) dù mã máy gần như y hệt; nguyên nhân là vị trí hàm so với cửa sổ nạp lệnh, không phải chất lượng codegen. `align 32` và `align 64` đều đưa fib về ngang C (434/435 vs 437 ms), dictcount/sieve/nbody/strbuild không đổi (trong nhiễu). Đây là tinh chỉnh bố cục đo được, không phải bảo đảm: một thay đổi codegen khác có thể làm lệch lại. Sau khi release link bằng linker riêng (ráp đợt 2) fib với `align 32` chậm lại 478 vs 437 ms (vị trí hàm đổi), `align 64` đưa về 434; hiện dùng `align 64`.

### Bản release theo khối (`--release --incremental`, 27/12/2026)

LLVM chiếm gần hết thời gian build release và luôn làm lại từ đầu dù chỉ sửa một dòng. `dg_llvm::split` nhận hai văn bản LLVM IR (chương trình và runtime chưa tối ưu), chia hàm vào 2–32 khối,
mỗi khối là một module dịch và cache riêng theo mã băm nội dung, tối đa một nửa số nhân CPU và có xét RAM trống, rồi liên kết như thường.

- **Khối chỉ đổi khi nội dung của nó đổi.** Hàm, kiểu và hằng số đặt tên theo tên gốc hoặc nội dung thay cho số thứ tự; số của thuộc tính và metadata đánh lại trong từng khối. Chuỗi vị trí `file:dòng:cột`
  nằm hết trong khối dữ liệu, nên chèn một dòng chỉ dịch lại khối đó. Hàm vào khối nào là do mã băm tên, nên thêm hàm chỉ đổi khối chứa nó và khối gọi nó.
- **Giữ tốc độ chạy.** Hàm từ 200 dòng trở xuống được chép kèm vào khối gọi nó dạng `available_externally` (LLVM chèn được rồi bỏ bản chép), ngưỡng giảm dần theo độ sâu. Không chép thì vòng lặp dùng list ngắn hạn
  chậm 26 lần. Đo khi bị chia: 9 trên 11 bài trong ±4%, JSON chậm 8%, xử lý chuỗi `words` chậm 26%.
- **S1:** không đổi ngữ nghĩa. Thân hàm giữ nguyên từng lệnh, chỉ đổi tên và liên kết; kiểm tràn, kiểm biên và `sspstrong` còn nguyên. Tên trùng, biến có dạng lạ hay dòng không nhận ra được thì từ chối chia,
  in ghi chú và dịch cả chương trình như cũ, không đoán.
- **Kiểm:** test đơn vị trong `split.rs`; CI chạy mọi chương trình `tests/run` và `tests/ffi` với khối 300 dòng (cờ ẩn `--incremental=300`) và so từng byte với bản debug.
- Runtime của mọi bản release không `-g` nay dịch với `-g0`: trước đây bitcode mang khoảng 150 nghìn dòng metadata gỡ lỗi không ai dùng (chương trình lớn: 70 giây còn 64).

## Giai đoạn 6 (MVP 5): LSP formatting + code action, `dg add` gói Dungeon

- **LSP `textDocument/formatting`:** cả tài liệu, qua `dg_fmt::format` (cùng ngữ nghĩa `dg fmt`); file không parse
  được hoặc không đổi → không có edit. Extension VS Code bật `editor.formatOnSave` mặc định cho `[dungeon]`.
- **LSP `textDocument/codeAction`** (`crates/dg/src/lsp/actions.rs`, quickfix gắn với diagnostic, khớp đúng
  câu chữ của check.rs): (a) `kiểu không khớp: cần `W`, nhận `G`` với cả hai là kiểu số → thêm `.to_W()` (bọc
  ngoặc nếu biểu thức ghép), chỉ khi method tồn tại trong bảng cast của check.rs (không có `to_f64`); (b) hàm
  C gọi ngoài `unsafe:` → bọc câu lệnh trong `unsafe:`; hàm `unsafe:` không `@safe` → thêm `@safe` trước `fn`
  (nếu định nghĩa nằm trong file này) hoặc bọc `unsafe:`; (c) `tên `x` chưa xác định` với `x` là module std →
  chèn `import std.x` sau import cuối. Cố ý không bọc `let`/`var` (biến sẽ ra khỏi phạm vi, còn kéo cả phần sau vào `unsafe:` thì
  nhiều code không an toàn hơn cần thiết) và không thêm `@safe` vào file khác (dấu đó là lời cam kết, phải đọc hàm trước).
- **`dg add`** (`crates/dg/src/add.rs`): `dg add @chủ/tên[@yêu-cầu]` (mặc định `^X.Y` của bản mới nhất chưa
  yanked), `dg add tên --path DIR`, `dg add tên --git URL --tag T`, `--index URL`. Chèn đúng một dòng vào
  `[deps]` (tạo bảng nếu thiếu; giữ nguyên comment, thứ tự, CRLF), giải bằng `pkg::resolve_with(Unlock::One)`
  (bản mới nhất thỏa yêu cầu, không chạy build script) rồi mới ghi dg.toml; trùng tên → từ chối. Tên không
  `@` và không cờ vẫn là danh mục C dep (`raylib`, `sqlite`).

## dg-opt: gộp tra dict, bỏ kiểm tra thừa trong vòng `range` (giai đoạn 6, MVP mục 4, 07/12/2026)

Module `crates/dg-opt/src/fuse.rs`, chạy trong vòng lặp điểm bất động của `optimize`; ba bộ đếm mới trong `Stats`
(`dict_fused`, `counter_unchecked`, `index_unchecked`). Nền chung là `Env`: đánh số giá trị ký hiệu trên mã thẳng
(gán local thuần, `Ref(Local)`, `ListLen`, sao chép). Mọi câu lệnh khác (gọi hàm, ghi qua place, `Drop`, khối lồng)
xoá sạch hiểu biết, nên một "sự kiện" chỉ dùng được khi mọi câu lệnh giữa hai điểm là gán local thuần. Local bị lấy
địa chỉ hoặc có phép chiếu không được theo dõi (`Unk`, không bằng gì cả).

- **Gộp tra dict.** `c = DictContains(d, k); if c: ... s = DictRef|DictAt(d, k)` (trong nhánh đúng, chỉ có gán local
  thuần ở giữa, `d` và `k` cùng giá trị ở hai điểm) thành `t = DictFind(d, k); c = t >= 0` và `DictSlot(d, t, k)`:
  một lần băm. Hai builtin IR mới, chỉ dg-opt tạo: `DictFind(&dict, key) -> int` (chỉ số ô, -1 nếu vắng; C
  `dg_dfind_K`) và `DictSlot(&dict, int, key) -> &V` (con trỏ tới ô, không tra, không panic; C `&d->vals[i]`).
  `DictAt` thành `DictSlot` + đọc `Use(Copy(*p))`/`Clone(*p)`. JS (Map không có chỉ số): `DictFind` = `has ? 0n : -1n`,
  `DictSlot` = `d_ref` như `DictRef` (nên không nhanh hơn, vẫn đúng). Đúng vì không có insert/remove/clear/gán `d`
  giữa hai điểm nên ô tìm được còn nguyên, và khoá có mặt (nhánh đúng của `contains`) nên `DictRef` không thể panic.
  Backend Cranelift/LLVM không cần mã riêng: builtin đi qua wrapper C chung.
- **Bỏ kiểm tra tràn của biến đếm.** Vòng `for i in range(..)` lowered thành `c < e; if: else break` rồi `c = c + 1`.
  Nếu `c` là local thuần, ghi duy nhất của `c` trong thân là phép cộng 1 ở mức trên cùng, thì sau `c < e` phép
  cộng không thể tràn: đổi `Add` thành `WrapAdd`.
- **Bỏ kiểm tra chỉ số.** Thêm `Place::IndexU` (như `Index` nhưng backend không kiểm tra; chỉ dg-opt tạo). Dùng khi:
  `c` bắt đầu từ hằng >= 0; `e` bằng `ListLen` của list `xs` lấy ngay trước vòng (không câu lệnh nào chen giữa
  ngoài gán thuần), `e` không bị ghi trong thân; trong thân `xs` chỉ được đánh chỉ số hoặc đo `ListLen` (không gán,
  không mượn, không move/clone/drop; mọi bí danh `Ref(xs)` chỉ là đối số đầu của builtin, và trong thân chỉ của
  `ListLen`), nên độ dài cố định; chỉ số là giá trị `c` ngay sau phép so sánh (trước `c + 1`). Khi đó
  `0 <= c < len`. `xs[i + 1]`, `range(3)`, list khác, thân có `push/pop/gán xs` đều giữ kiểm tra (panic y nguyên).
  Hỗ trợ `xs` là list local và tham số `&list`.
- Kiểm: `crates/dg-opt/tests/fuse.rs` (hình dạng được bỏ / được giữ), `tests/run/p6_perf_fusion`,
  `tests/panic/p6_*` (panic còn nguyên chữ + vị trí), corpus `dg-opt` và `clif_diff`/`llvm_diff` (0 khác biệt).

## dg-opt: sự kiện theo đường đi, gập `Switch` và bỏ kiểm biên (25/12/2026)

Module `crates/dg-opt/src/facts.rs`: một lượt đi xuôi theo cấu trúc (`If`, `Loop`, `Switch`), mang theo một `State`. Mỗi local số
nguyên ánh xạ tới một **giá trị bất biến** (số hiệu mới sau mỗi lần ghi), mỗi list ánh xạ tới giá trị độ dài hiện tại. Sự kiện
nói về giá trị, không nói về biến, nên ghi `i` hay đổi `xs` chỉ cần xóa ánh xạ. Hai nhánh gặp nhau thì
lấy giao (cận dưới lấy số nhỏ hơn); nhánh kết thúc bằng `return`/`break`/`continue`/panic không tham gia.

- **`Switch`.** Biết variant của local enum sau `x = Variant(..)`, trong `case k`, sau copy/clone, và sau hai nhánh cùng variant.
  Local từng bị `Ref` hoặc bị closure bắt: mọi lời gọi, builtin lạ, ghi qua place đều xóa. Ghi, `Drop`, `Ref` của chính nó luôn xóa.
- **Kiểm biên.** `xs[i]` thành `IndexU` chỉ khi có cả `i >= 0` và `i < len(xs)`. Nguồn: lần truy cập trước cùng chỉ số, phép so sánh ở
  nhánh bao ngoài (kể cả `and`/`or`/`not`), hằng so với độ dài đã thử, độ dài của list literal. Trong vòng lặp, cận dưới của `i` được giữ
  khi mọi phép ghi `i` trong thân là hằng không nhỏ hơn cận đó, hoặc `+`, `*` **có kiểm tràn** trên toán hạng đủ lớn; không giữ được thì
  thử lại với cận 0. `WrapAdd`, `WrapSub` (`@unchecked`) không tính.
- **Chỉ số lệch một hằng** (`xs[i - 1]`, `xs[i + 1]`, `xs[xs.len() - 1]`). Có ba loại sự kiện: `a - b < k`, `a >= k`, và `n = a + k` cho kết quả
  của `+`, `-` có kiểm tràn với hằng. Phép tính đã qua kiểm tràn nên đẳng thức đúng trên số nguyên toán học, và so sánh `a + 1 < len` chứng minh
  được `xs[a + 1]`. Cận dưới bị chặn ở ±2^65 để chính compiler không tràn `i128`.
- **List được theo dõi**: list local mà mọi bí danh `Ref(xs)` chỉ là đối số đầu của builtin, hoặc đối số của một `Call` mà kiểu của mọi đối
  số và kết quả không chứa được tham chiếu (bí danh hết hạn khi lời gọi trả về); và tham số `&list`. Builtin không nằm trong danh
  sách chỉ đọc, `Call` nhận `xs`, gán, move, `Drop`, `Await` và các điểm treo đều xóa độ dài. Với tham số `&list`, mọi lời gọi đều xóa.
- **List ở sau field hay trong list khác** (`self.items[i]`, `g[i][j]`): độ dài gắn với một **đường dẫn** gồm biến gốc và các bước giải tham
  chiếu, field, payload, phần tử `At(giá trị chỉ số)`. Dùng giá trị chứ không dùng tên biến, nên `g[i]` trước và sau `i += 1` là hai đường dẫn khác
  nhau. `r = &g.items` chỉ ghi nhớ `r` trỏ tới đường dẫn nào. Luật xoá cố ý thô: ghi một giá trị không thể chứa list (số, `bool`,
  `char`, `str`) thì giữ; còn lại, mọi `Call`, builtin lạ, ghi hay move một giá trị có thể chứa list đều xoá **tất cả** đường dẫn. Ngoại lệ: builtin
  trên list local có bí danh theo dõi được chỉ xoá đường dẫn từ list đó. Biến bị closure bắt và biến tham chiếu từng bị `&r` không làm gốc.
  Kiểm bằng chương trình ngẫu nhiên với một bản compiler tạm vẫn chạy mọi kiểm biên đã bỏ và báo nếu có cái nào sai: 500 chương trình, 108.000
  lần chạy, 0 sai; bản cố tình quên xoá sau lời gọi hàm thì bị phát hiện.
- **`array[T, N]`**: độ dài là hằng `N` lấy từ kiểu, nên không có gì để xoá.
- **Vòng lặp đếm lùi**: biến mà mọi phép gán trong thân vòng lặp là `x = x - hằng không âm` thì ở đầu vòng luôn không lớn hơn giá trị lúc vào, nên
  giữ mọi cận trên đã biết. Cận dưới vẫn phải do điều kiện lặp chứng minh.
- **Vế trái** `xs[i] = f(..)`: không bỏ kiểm tra và không học gì khi vế phải có thể đổi list.
- **Chi phí**: mỗi bảng tối đa 256 mục, quá thì quên hết, nên thời gian gần tuyến tính (có test với 2.000 và 16.000 câu lệnh).
- **Ngoài `unsafe:` có thể gây UB không?** Không có thao tác mới cho người dùng; rủi ro duy nhất là chứng minh sai. Mỗi cách làm mất hiệu lực có
  test đếm `Index`/`IndexU` (`tests/facts.rs`, `tests/passes.rs`) và chương trình phải panic (`tests/panic/o1_*`).
- **Chưa làm** (luôn giữ kiểm tra): chỉ số là tổng của hai biến, `match` trên giá trị sau tham chiếu.

## dict: chỉ số bảng băm lấy bit cao (giai đoạn 6, nợ hiệu năng dict, 07/12/2026)

`bench/dictcount` (3M lần tra/tăng, ~100k khoá `dict[int, int]`) chậm hơn bản C viết tay ~1.5x dù dg-opt đã gộp
`contains` + truy cập thành một lần tra (xác nhận trên C sinh ra: một `dg_dfind` mỗi vòng, không còn `dg_dref`).
Đo tách nguyên nhân (khoá ít 1003 thì ngang C; nhiều khoá thì chậm dần) cho thấy không phải chi phí tính toán, kiểm tra
tràn hay bố cục `keys`/`vals`: thử AoS `{key,val}` và bảng "slot nội tuyến" (khoá+giá trị trong bảng, thứ tự qua mảng
`order`) đều không nhanh hơn. Thủ phạm là **gom cụm của thăm dò tuyến tính**: `dg_hash_int` là nhân hằng Fibonacci,
nhưng chỉ số bảng lấy `(hash >> 32) & mask` (bit giữa, nhân hằng cho bit giữa kém ngẫu nhiên), nên chuỗi thăm dò dài.
Sửa (`dg_dfind_*`/`dg_dslot_*` trong `dg-cgen`): chỉ số = `hash >> (64 - log2(icap))` (bit cao, như bản C), thẻ
lọc 32 bit = 32 bit thấp của hash (với khoá int 32 bit nhân hằng lẻ là song ánh nên thẻ phân biệt hoàn toàn; khoá `str`
đã qua trộn splitmix). Ngữ nghĩa, thứ tự chèn, xoá, panic, seed không đổi; chỉ đổi cách chọn bit.

Đo xen kẽ (min của 15, windows-x64, máy dùng chung nên chỉ so trong cùng vòng lặp; ms, cũ -> mới, C viết tay):

| bench | LLVM cũ | LLVM mới | C viết tay | mới/C |
|---|---|---|---|---|
| dictcount | 100 | 72 | 62 | 1.16 |
| dictcount (`--backend c`) | 95 | 72 | 61 | 1.18 |
| fib | 438 | 437 | 303 | 1.44 (không đổi; không dùng dict) |
| sieve | 81 | 82 | 71 | 1.15 (không đổi) |
| nbody | 112 | 112 | 111 | 1.01 |
| strbuild | 55 | 54 | 51 | 1.06 |

dictcount: 1.6x -> 1.16x, đạt mục tiêu <= 1.3x. Phần dư còn lại là chuỗi tải phụ thuộc `idx -> keys/vals` (thiết kế
thứ tự chèn có bảng chỉ số riêng) mà bản C một mảng không có.

## dict: seed ngẫu nhiên và xóa O(1) (24/12/2026)

- **Chống HashDoS.** Mỗi tiến trình lấy 128 bit khóa từ hệ điều hành khi bảng băm đầu tiên được tạo. Khóa `str` dùng SipHash-1-3
  (như `HashMap` của Rust). Khóa số nguyên dùng nhân gập 128 bit `(x ^ k0) * k1`, không phải hàm mật mã: nó chặn tập khóa trùng
  băm tính sẵn, còn kẻ đo được thời gian từng thao tác thì chưa được chứng minh là chặn được. Nếu hệ điều hành không cho số
  ngẫu nhiên thì lùi về địa chỉ ASLR và đồng hồ. JS dùng `Map` của engine, không đổi.
- **Output vẫn tái lập:** duyệt, in, `keys()`, `values()` theo thứ tự chèn, không phụ thuộc hàm băm.
- **`remove` trung bình O(1):** mục bị xóa được đánh dấu trong bitmap `dead` (chỉ cấp phát khi cần), bảng `idx` xóa bằng dời lùi nên
  không có bia mộ; dồn lại khi số mục chết vượt số mục sống (và > 32), hoặc khi đầy mảng mà hơn 1/4 đã chết. `used` là độ dài vùng
  đã dùng, `len` là số mục sống.
- Ngoài `unsafe:` không có đường UB mới: chỉ số ô không lộ ra ngoài (`DictSlot` chỉ do `dg-opt` tạo, không có thao tác xóa ở giữa).
- Đo (release, windows-x64, nhỏ nhất của 8 lần xen kẽ): `dictcount` 76 → 81 ms.

## Chứng minh runtime C trong giới hạn (25/12/2026)

`scripts/check_proofs.sh <dg>` (job CI `proofs`) dùng CBMC 6.11.0 trên đúng `dg_rt.h` và đúng mã C mà `dg emit-c` sinh từ
`tests/proofs/containers.dg`. Mỗi hàm `proof_*` nhận dữ liệu **bất kỳ** trong giới hạn; CBMC duyệt mọi trường hợp và báo lỗi nếu có đọc/ghi
ngoài biên, dùng sau khi giải phóng, giải phóng hai lần, rò bộ nhớ, tràn số có dấu, dịch bit sai, chia cho 0, hoặc sai điều `PROVE`.
Panic được coi là đường dừng hợp lệ, trừ ở `shared.c`, `tasks.c` và `net.c`: ở đó mọi panic (kể cả "bế tắc") là lỗi.

| Phần | Giới hạn của chứng minh |
|---|---|
| cộng, trừ, dịch, đảo dấu số nguyên; chia i64; float sang int; int sang `char` | mọi giá trị |
| nhân | i8, u8 (64 bit: quá nặng cho bộ giải) |
| nới list (phần tử 1, 8, 24 byte), nới chuỗi | mọi kích thước |
| mã hoá, giải mã UTF-8 | mọi ký tự |
| chuỗi: nối, cắt, `[i]`, trim, split, lines, chars | chuỗi bất kỳ: cắt và trim tới 7 byte, `[i]` và chars tới 8, lines tới 5, split tới 4 (dấu tách tới 2); hàm khác 3–16 byte |
| `list[str]`: push, insert, remove, clone, extend; đọc `list[int]` theo chỉ số | tới 3–5 phần tử; đọc theo chỉ số tới 16 phần tử, mọi chỉ số |
| `dict[int, str]`: put, take, has, nới bảng | 3 thao tác trên 3 khoá; nới từ 4 lên 5 phần tử; hàm băm là hàm bất kỳ có 256 giá trị |
| `Rc`/`Weak` | 2 chủ sở hữu, 1 weak, một thread |
| `Rc`/`Arc`/`Weak`: clone, drop, downgrade, upgrade, giá trị lồng nhau | 4 thao tác bất kỳ trên 2 chủ và 2 weak; chuỗi 2 tầng |
| `Arc`: drop đua drop, drop đua `upgrade` | thread kia chạy **trọn** một lần drop ngay trước một thao tác cộng hoặc CAS nguyên tử bất kỳ |
| channel: gửi, nhận, nới vòng đệm, nhận có chờ, đóng, thứ tự drop các đầu | vòng đệm 3 ô ở mọi vị trí; 2 `Sender`, 2 `Receiver` |
| heap hẹn giờ: thêm, lấy ở giữa, chỉ số ngược `timer` của channel | bất biến giữ qua **một** thao tác trên heap đúng bất kỳ: thêm vào 4 phần tử (có nới mảng), lấy đầu trong 5, lấy phần tử thứ tư trong 6 |
| bảng đợi (`park`/`unpark`/hết hạn) | 3 task cùng ô băm, 2 khoá, mọi cách xếp khoá; 2 hạn giờ theo mọi thứ tự |
| task: chạy hết nhóm, huỷ khi panic, huỷ khi `main` xong | 4 task; panic ở chủ nhóm, ở con (chủ đang treo), ở con khi chưa treo lần nào, ở nhóm con, ở task được đợi thẳng |
| danh sách thu hồi chứng chỉ (`dg_crl.h`): đọc một mục, so khớp, phần mở rộng, tên phân phối | một mục cỡ bất kỳ tới 2^40 byte; phần mở rộng 20 byte (kể cả cờ `critical`), là trường đầu tiên và độ dài phần đầu ở dạng ngắn; hai tên 6 byte |
| mạng: tách địa chỉ, `Stream` handle cũ, danh sách đợi và hạn giờ, khoảng gửi, ký tự UTF-8 bị cắt | địa chỉ tới 5 byte; mọi giá trị handle; 2 người đợi; bộ đệm tới 3 MiB; 6 byte |

**Không** được chứng minh: kích thước lớn hơn giới hạn trên; mọi cách xen kẽ thread (CBMC từ chối kiểm con trỏ khi có thread, nên ngoài
kiểu đua `Arc` ghi trong bảng, xen kẽ chỉ do TSan lo); các lời gọi mạng thật, TLS, DNS chạy thread, việc chạy ở thread nền, tệp,
backend Cranelift/LLVM, và chính trình biên dịch. `memmove` và hàm băm được thay bằng mô hình trong `tests/proofs/proof.h`. ASan, UBSan,
TSan và fuzz vẫn cần như cũ.

Chứng minh task dùng thân `poll` viết tay trong `tests/proofs/tasks.c`, theo đúng các bước máy trạng thái sinh ra: khi bị huỷ thì drop future
đang đợi rồi kết thúc, không gửi giá trị. Bản thân máy trạng thái sinh ra không được chứng minh.

Phần của hệ điều hành được thay thế, và điều mỗi phần thay thế giả định:

| Hàm | Giả định |
|---|---|
| `pthread_mutex_*` | một thread; **đòi** không khoá hai lần, chỉ mở khoá đang giữ, không huỷ khoá đang giữ |
| `pthread_cond_wait` | thread kia gửi một giá trị hoặc bỏ `Sender` cuối; trong chứng minh task và mạng thì **đòi** không ai phải chờ thread |
| `clock_gettime`, `nanosleep` | đồng hồ chỉ tăng, ngủ đúng bằng thời gian yêu cầu |
| `send` | gửi từ 0 tới đủ số byte, hoặc báo chưa sẵn sàng; **đòi** vùng nhớ đọc được |
| `epoll_ctl`, `close` | thành công hoặc thất bại tuỳ ý; đếm số lần đóng |
| `malloc` | luôn thành công (hết bộ nhớ là panic, nên không xét) |
| `strlen`, `memchr`, `fprintf` | bản tương đương ngắn cho CBMC; `fprintf` không in |

Hàm hệ điều hành nào không có trong bảng mà đường chạy chạm tới thì CBMC báo lỗi (`no body for callee`).

`tests/proofs/broken.txt` giữ một phép sửa làm hỏng runtime cho mỗi nhóm; script đòi CBMC phải **bắt được** từng bản hỏng, để một chứng
minh rỗng không lọt qua. Hậu tố `_uN` trong tên là số vòng lặp tối đa; vượt quá thì chứng minh hỏng chứ không bỏ qua.

Lỗi đã tìm ra và sửa: `dg_grow` và `dg_sb_reserve` kiểm tràn **sau** khi phép nhân/cộng có dấu đã tràn (UB trong C, chỉ xảy ra ở cỡ
2^62). Không đổi cú pháp hay hành vi nên S1 chỉ chặt hơn.

## N5: "ngang C/Rust" — định nghĩa, đo, nguyên nhân (07/12/2026)

`bench/run.sh` build mỗi `bench/<tên>.dg` cùng bản C (`<tên>.c`, `zig cc -O3`, không kiểm tràn/biên), bản Rust
an toàn idiomatic (`<tên>.rs`, `rustc -C opt-level=3`) và bản Rust `-C overflow-checks=on`; chạy xen kẽ, lấy min
của `RUNS`, so từng byte stdout. Cột: `dungeon_ms c_ms ratio output rust_ms rust_x rustov_ms rustov_x`.

**Mục tiêu "ngang"** (cho mọi bench): (1) Dungeon <= 1.2x Rust có kiểm tràn: đây là phép so công bằng vì release
Dungeon luôn kiểm tràn (S3) và kiểm biên (S2), Rust-ov là đối thủ an toàn tương đương; (2) Dungeon <= 1.5x C viết tay,
trần của chi phí kiểm tra bắt buộc, vì C không có kiểm tra nào (không đo được phần "an toàn" riêng, chỉ chặn
trên). Lý do 1.2/1.5: máy chia sẻ nhiễu ~10% và bố cục mã đổi fib +-8% (xem "Căn hàm").

Kết quả (min-of-15 xen kẽ, ms, nền `dee4cc8`):

| bench | Dungeon | C | Rust | Rust+ov | /C | /Rust | /Rust+ov |
|---|---|---|---|---|---|---|---|
| fib | 466 | 337 | 353 | 524 | 1.38 | 1.32 | 0.89 |
| dictcount | 78 | 65 | 114 | 114 | 1.20 | 0.68 | 0.68 |
| sieve | 99 | 84 | 101 | 103 | 1.18 | 0.98 | 0.96 |
| nbody | 122 | 120 | 123 | 125 | 1.02 | 0.99 | 0.98 |
| strbuild | 53 | 52 | 52 | 52 | 1.02 | 1.02 | 1.02 |

Cả năm đạt cả hai ngưỡng. dictcount của Rust dùng `HashMap` mặc định (SipHash) nên chậm hơn; đó là Rust idiomatic,
không phải so sánh thuật toán băm.

**fib là ngoại lệ so với C (1.38-1.45x), nguyên nhân không nằm ở codegen**: không có kiểm tràn LLVM biến một trong hai
lời gọi đệ quy thành vòng lặp (Rust không ov: 353, C: 337). Phép cộng `fib(n-1) + fib(n-2)` có kiểm tràn thì không
chuyển được. Đối chứng cùng máy, cùng vòng: C viết tay thêm `__builtin_add_overflow` 535 ms, Rust-ov 493-524 ms,
Dungeon 437-471 ms. `n-1`, `n-2` đã được LLVM chứng minh không tràn (n >= 2). Bỏ kiểm cộng là bỏ S3, nên không sửa;
`@unchecked` không dùng trong bench.

## `@no_panic`: chứng minh một hàm không panic (26/12/2026)

`@no_panic` trước một `fn` có thân: compiler báo lỗi cho **mọi** thao tác trong hàm, và trong các hàm nó gọi, mà nó không chứng minh được là không panic.

**Ngoài `unsafe:` có thể gây UB không? Không.** Thuộc tính chỉ làm chương trình bị từ chối nhiều hơn. Không phép kiểm nào bị bỏ vì có nó, mã sinh ra
giống hệt khi không ghi, nên bộ chứng minh sai thì hậu quả là một panic như cũ, không phải lỗi bộ nhớ. Không thêm `unsafe`, không đổi runtime C.

- **Bảo đảm:** hàm trả về mà không tràn số, chia cho 0, vượt biên, chuyển kiểu không vừa, thiếu khóa, `panic`/`assert`, `expect`.
- **Không bảo đảm:** hết bộ nhớ, hết ngăn xếp do chuỗi gọi quá sâu (gọi đệ quy thì bị từ chối), và vòng lặp vô hạn.
- **Chỗ làm:** `dg-opt::panics_in`, gọi từ cuối front end nên `dg check`, `dg build`, `dg test` và editor cùng báo lỗi. Nó chép IR, bỏ thân các hàm không liên
  quan, chạy `optimize`, rồi đi lại từng hàm bằng bộ suy luận của `facts.rs` (`facts/no_panic.rs`). Không có hàm nào được đánh dấu thì không tốn gì.
- **Suy luận thêm so với trình tối ưu:** khoảng giá trị theo kiểu của từng số, cận trên qua chuỗi bất đẳng thức, hiệu của hai số đã so sánh, `!=`, khoảng của kết quả
  phép tính, và khoảng giá trị trả về của hàm được gọi (không phụ thuộc đối số). Phần này chỉ bật khi kiểm `@no_panic`, mã tối ưu không đổi.
- **Danh sách cho phép, không phải danh sách cấm:** thao tác runtime hay hàm `@extern` chưa được liệt kê thì coi là có thể panic. Gọi giá trị hàm, hàm C, `async`,
  luồng, `Rc`/`Arc` đều bị từ chối.
- **`Builtin::Unreachable`:** nhánh mặc định của `match` đã đủ nhánh dùng lệnh riêng, để `panic("unreachable")` do người dùng viết không lọt.
- **Giới hạn:** không theo dõi giá trị trong field và phần tử (chép ra biến cục bộ trước), độ dài `str`, và quan hệ giữa đối số với kết quả của hàm được gọi. Hàm generic
  được kiểm ở từng bản có nơi gọi; chưa có nơi gọi thì compiler cảnh báo là chưa kiểm.
- **Kiểm chứng:** 76.500 hàm `i8`/`u8` sinh ngẫu nhiên, khoảng 9.400 hàm được chấp nhận, mỗi hàm chạy với mọi cặp đầu vào 8 bit trên bốn danh sách, không hàm nào panic. Làm sai cố ý
  ba chỗ trong bộ chứng minh thì cả ba bị phát hiện. `crates/dg-front/tests/no_panic.rs` giữ điều kiện: `main` của mọi chương trình trong `tests/panic` phải bị từ chối.

## Hợp đồng `requires`/`ensures`/`invariant` và `dg verify` (26/12/2026)

```dg
fn at(xs: list[int], i: int) -> int:
    requires i >= 0 and i < xs.len()
    ensures result == xs[i]
    return xs[i]
```

**Ngoài `unsafe:` có thể gây UB không? Không.** Hợp đồng chỉ thêm phép kiểm lúc chạy, và chúng luôn được chạy ở debug lẫn release, mọi backend. Kết quả của
`dg verify` **không** được dùng để bỏ phép kiểm nào, kể cả khi đã chứng minh: bộ chứng minh hay bộ giải sai thì hậu quả là một panic, không phải lỗi bộ nhớ.
Không thêm `unsafe`, không đổi runtime C.

**Ngữ nghĩa**
- `requires`, `ensures` đứng ở đầu thân hàm; `invariant` đứng ở đầu thân vòng lặp. Ba từ này chỉ là từ khóa ở đúng chỗ đó, nơi khác vẫn đặt tên biến được.
- `requires` kiểm lúc vào hàm; `ensures` kiểm ở mọi `return`, kể cả `?`; `invariant` kiểm đầu mỗi vòng và lúc rời vòng do điều kiện sai. Vi phạm thì panic, in đúng dòng của điều kiện.
- Trong `ensures`: `result` là giá trị trả về, `old(x)` là giá trị của `x` lúc vào hàm (chỉ kiểu Copy, nên không có bản sao ngầm). Tham số `owned` chỉ đọc được qua `old`.
- Điều kiện là một biểu thức `bool` chỉ đọc: không move, không truyền `inout`, không `?`, không `await`.
- **Chi phí:** một điều kiện tốn đúng bằng biểu thức của nó. `xs.slice(0, i).all(..)` trong `invariant` chép list ở mỗi vòng, tức O(n²).

**Cách làm:** front end hạ mỗi điều kiện thành `Stmt::Contract(loại, lệnh kiểm)`. `dg_ir::contract::flatten` gỡ lớp bọc trước khi tới backend, nên không backend nào phải biết hợp đồng.
`dg_opt::expose` là phép biến đổi riêng cho chứng minh: trong hàm thì `requires` được giả định; ở nơi gọi thì `requires` phải chứng minh và `ensures` được giả định; vòng lặp thì
`invariant` phải đúng lúc vào và sau mỗi vòng. `@no_panic` dùng nó, nên `requires i < xs.len()` làm `xs[i]` được chấp nhận.

**`dg verify`** (`crates/dg-verify`)
- Kiểm mọi hàm có `requires`, `ensures`, `invariant` hoặc `@no_panic`. Mỗi thao tác có thể panic và mỗi điều kiện thành một câu hỏi SMT-LIB cho Bitwuzla 0.11.1.
- Bitwuzla được tải khi chạy lần đầu, ghim SHA-256 của gói và của file chạy như zig, chạy ở tiến trình riêng với môi trường rỗng, giới hạn 10 giây (`--timeout`) và 2 GB. Chưa có bản cho macOS x86_64
  và Windows ARM64: lệnh báo rõ là không chạy được.
- **Giới hạn RAM:** hệ điều hành ép trần của từng bộ giải (Job Object trên Windows, `RLIMIT_AS` trên Linux, theo dõi rồi dừng trên macOS), vì cờ `-M` của Bitwuzla không giữ được trần đã đặt. Số bộ giải chạy cùng lúc là
  3/4 RAM trống chia cho 2 GB, ít nhất 1, không quá số CPU. RAM trống tính cả giới hạn cgroup v2; trên macOS lấy nửa tổng RAM. Máy còn ít hơn thì chạy một bộ giải với trần thấp hơn (ít nhất 256 MB) và in cảnh báo.
  Bộ giải hết bộ nhớ là `unknown` kèm `"reason": "out_of_memory"`, không bao giờ thành `proven`. RAM trống chỉ đo một lần lúc bắt đầu.
- Số nguyên và số thực được mô tả chính xác từng bit. List là độ dài cộng một mảng; `str` chỉ biết độ dài và bằng nhau. `all`, `any`, `contains` trên list thành lượng từ, được thế vào các chỉ số đang dùng.
- Vòng lặp: chỉ biết điều `invariant` nói, cộng hai điều tự suy ra được cho biến đếm (chỉ tăng hoặc chỉ giảm; không vượt cận của `range`). Hàm được gọi: biết điều `ensures` nói; hàm nhỏ không có
  vòng lặp và không có hợp đồng thì được thay bằng thân của nó.
- **Phản ví dụ được chạy thật:** đầu vào mà bộ giải tìm ra được gọi trong một chương trình riêng, giới hạn 5 giây và 1 GB. Panic thì báo là lỗi thật; không panic thì báo là còn thiếu `invariant` hoặc
  `ensures`. Chỉ chạy khi hàm không chạm file, mạng, tiến trình, thread hay mã C.
- `--json` cho công cụ và agent: từng nghĩa vụ với `status` (`proven`, `refuted`, `unproven`, `unknown`), vị trí, phản ví dụ, kết quả chạy thử. Exit 0 và `"verified": true` chỉ khi có ít nhất một hàm để kiểm và mọi hàm là `proven`.
  `"schema": 1` chỉ tăng khi một trường đổi nghĩa hoặc mất đi. `unsupported_code` là một trong `async`, `no_body`, `captures`, `c_pointer`, `c_function_pointer`, `too_complex`, `not_modelled`, `never_instantiated`;
  nghĩa vụ `unknown` có `reason` là `out_of_memory` hoặc `no_answer`.
- **Trạng thái của hàm:** `proven` (không cần giả định nào), `conditional` (nghĩa vụ của chính hàm đã chứng minh nhưng còn giả định hàm được gọi không panic), `unproven`, `unsupported`. Có hợp đồng
  không có nghĩa là không panic: mọi lời gọi không được thay thân đều là giả định, và chỉ được gỡ khi hàm được gọi là `proven` trong cùng lần chạy. Phép gỡ lặp tới điểm dừng, nên giả định truyền
  ngược qua cả chuỗi gọi. Hàm gọi đệ quy lẫn nhau được chứng minh cùng nhau (đúng theo độ sâu lời gọi); một hàm trong vòng hỏng thì cả vòng mất `proven`.
- **Không bảo đảm:** hàm có kết thúc hay không, hết bộ nhớ, hết ngăn xếp. Báo cáo luôn in câu này (`not_checked` trong JSON), và đánh dấu riêng từng hàm có đệ quy (`recursive`). Hàm chỉ `conditional` thì chưa được chứng minh là không panic; báo cáo liệt kê tên từng hàm được giả định.
- **Chưa kiểm được:** `async fn`, con trỏ C, nội dung `dict`, nội dung `str`, list lồng list (phần bên trong), hàm generic chưa có nơi gọi. Báo cáo nói rõ từng hàm.
- **`dg build --verify`** (hoặc `[build] verify = true` trong dg.toml) chạy đúng phép chứng minh này trên mã của đích đang build, trước khi sinh mã. Chỉ dừng build khi phản ví dụ
  đã được chạy thử và **panic thật**; hết giờ, chưa hỗ trợ, còn giả định, phản ví dụ không xác nhận được, hay máy chưa có bộ giải thì cảnh báo và vẫn build, vì mọi phép kiểm lúc chạy
  vẫn còn (không bỏ phép nào kể cả khi đã chứng minh). Không bật mặc định: một câu hỏi có thể tốn 10 giây và 2 GB, và kết quả hết giờ phụ thuộc máy. Build chéo thì chạy thử phản ví dụ
  bằng bản cho máy đang dùng. `dg run`, `dg test` không đọc khóa này; khóa trong gói `[deps]` bị bỏ qua.
- **`requires` mâu thuẫn** làm mọi thứ thành đúng; `dg verify` hỏi thêm một câu cho mỗi hàm và báo khi không đầu vào nào chạy tới cuối hàm.
- **Kiểm chứng:** `scripts/fuzz_verify.py` so với Python: mọi phép tính và mọi cặp chuyển kiểu số ở giá trị biên, thao tác ngẫu nhiên trên list và struct, hàm ngẫu nhiên có vòng lặp, và hàm ngẫu nhiên gọi
  hàm khác (có hoặc không có hợp đồng, có vòng lặp, thân lớn): bản được chứng minh thì chạy với mọi cặp `i8`. Cài lỗi cố ý vào bộ mã hóa thì bộ này phát hiện. CI chạy nó ở mỗi PR.

### Thư viện cho ứng dụng dòng lệnh dài hơi (26/12/2026)

Mục tiêu: viết lại được một AI agent (gọi API nhận dần, chạy lệnh, terminal tương tác, lưu SQLite, điều khiển từ điện thoại qua WebRTC) mà mã ứng dụng không có `unsafe`.

**Ngoài `unsafe:` có thể gây UB không? Không.** Mọi hàm C mới chỉ gọi được từ std (test `tests/fail/std_extern_*_raw.dg`), và mọi tài nguyên của hệ điều hành hay thư viện C được giữ sau
một **số hiệu có thế hệ** (`thế hệ << 32 | ô`): dùng sau khi đóng, đóng hai lần, hay dùng bản sao cũ sau khi ô được cấp lại đều trả lỗi, không chạm bộ nhớ đã giải phóng.

- **Chương trình con (`process.start`)**: mỗi tiến trình con có thread riêng bơm dữ liệu qua bộ đệm có giới hạn (256 KiB, tăng tới 16 MiB cho một dòng dài), khóa riêng cho từng tiến trình; thread chỉ báo
  cho vòng lặp `async` qua hàng đợi có khóa. Windows dùng job object, POSIX dùng process group, nên giết là giết cả cây.
- **`os.interrupt`**: trình xử lý tín hiệu chỉ đặt cờ nguyên tử và đánh thức vòng lặp.
- **`std.term`**: một thread chỉ *đợi* bàn phím, còn đọc thì thread chính đọc, nên không có dữ liệu dùng chung. Việc trả terminal về chạy ở `atexit`, đường tràn ngăn xếp, trình xử lý tín hiệu và Ctrl+Break;
  nó chỉ gọi `write` và `tcsetattr` (an toàn trong tín hiệu). Bị giết thẳng thì không trả về được. `std.keys`, `std.editor`, `std.width` thuần Dungeon.
- **AES-GCM**: thuần Dungeon, dạng bitslice và nhân GHASH không tra bảng theo khóa, nên thời gian không phụ thuộc khóa hay dữ liệu; thẻ được so bằng `constant_time_eq` và sai thẻ thì không trả dữ liệu nào.
  Khoảng 47 MB/s, đủ cho tin nhắn điều khiển, không dành cho file lớn.
- **TURN trong `std.webrtc`**: ngoài `unsafe:` có thể gây UB không? Không: `std.turn` thuần Dungeon, chỉ dùng socket sẵn có của `std.net`, không thêm C và không thêm `unsafe`. Gói từ máy chủ TURN là dữ liệu không tin được:
  trả lời phải đúng mã giao dịch và đúng HMAC, gói sai bị bỏ, hàng đợi có trần (16 gói cho một đường chưa mở, 128 đường, 1 MiB chờ ghi qua TCP). Máy chủ không đọc được nội dung vì DTLS vẫn chạy giữa hai đầu, và nó giả được trả lời
  cũng chỉ làm mất kết nối. MD5 chỉ dùng cho khóa đăng nhập vì RFC 8656 quy định thế.
- **Đường dẫn dài trên Windows**: ngoài `unsafe:` có thể gây UB không? Không: đường dẫn từ 240 ký tự được Windows đổi ra dạng đầy đủ rồi thêm `\\?\`, bộ đệm được cấp theo độ dài Windows trả về, mọi độ dài được kiểm trước khi chép.
- **`std.dtls`**: mbedTLS 3.6.8 đã ghim, dùng trên cả Windows. Không mở socket và không có đồng hồ riêng: chương trình đưa gói và thời gian vào. Bên kia được nhận bằng fingerprint SHA-256, không bằng CA; sai fingerprint thì
  bắt tay thất bại. Chỉ chạy trên thread của `main`, gọi từ thread khác thì panic.
- **`std.sqlite`**: SQLite được biên dịch vào chương trình khi có dùng. Bảng số hiệu có khóa và đếm lượt dùng, nên `close()` trong lúc thread khác đang truy vấn thì kết nối chỉ được giải phóng khi truy vấn đó xong. Mỗi truy vấn giữ khóa của kết nối
  từ lúc chuẩn bị tới lúc lấy thông báo lỗi. Bật `DEFENSIVE`, tắt `TRUSTED_SCHEMA`, bỏ nạp extension. Lớp bọc cũ trong `examples/web_todo` giữ con trỏ thô trong `struct` chép được, nên dùng bản sao sau `close()` là
  use-after-free; ví dụ đã chuyển sang `std.sqlite` và không còn `unsafe`.
- **Nhường khóa ghi trong `std.sqlite`**: cách chờ có sẵn của SQLite ngủ tới 100 ms mỗi lần dò, nên một kết nối ghi liên tục làm kết nối kia đợi hết 5 giây rồi lỗi. Nay mọi bên dò mỗi 1 ms; bên nào
  đợi quá 500 ms thì ghi "đang bị đói" (một mốc giờ, tự hết hạn sau 100 ms) vào ô của file đó, bên vừa ghi xong và bên mới đợi đứng ngoài tới khi ô được xóa, tối đa 500 ms. Bảng ô nằm trong 4 KiB bộ nhớ dùng
  chung giữa các chương trình của cùng người dùng (`Local\dungeon-sqlite-1` trên Windows, `/dev/shm` trên Linux, `shm_open` trên macOS; không tạo được thì dùng bảng riêng trong chương trình).
  Windows bỏ tên của vùng nhớ khi handle cuối đóng nên handle được giữ tới khi thoát. Trang chỉ chứa mốc giờ đọc ghi bằng thao tác nguyên tử, không có con trỏ hay độ dài: chương trình khác ghi bậy vào
  đó nhiều nhất làm chậm mỗi lần ghi 500 ms, không thể gây lỗi bộ nhớ (S1). Đo: 6 chương trình cùng ghi một file trên Windows, bản cũ 5 rồi 41 lỗi trong hai lượt, bản mới 0 lỗi trong 8 lượt.
- **Thư mục làm việc dài của chương trình con (Windows)**: `CreateProcessW` không nhận quá 258 ký tự dù chương trình đã khai hỗ trợ đường dẫn dài. Khi vượt, runtime dùng tên ngắn 8.3 của ổ đĩa; ổ
  không có tên ngắn thì trả lỗi. Không dùng junction trong thư mục tạm vì công cụ dọn dẹp có thể đi theo nó và xóa dữ liệu thật, và không mượn ký tự ổ đĩa của người dùng.
- **`std.webrtc`**: `std.sdp`, `std.ice`, `std.sctp` thuần Dungeon và không đụng tới socket hay đồng hồ, nên kiểm được bằng mạng giả tất định; `std.webrtc` nối chúng với `std.dtls` và một socket UDP cho mỗi địa chỉ IP.
  Mọi gói tới từ mạng là dữ liệu không tin được: gói sai bị bỏ, bộ nhớ nhận có trần (cửa sổ SCTP 1 MiB, 1024 tin và 256 KiB chờ ứng dụng). Socket luôn được đọc kể cả khi ứng dụng chậm lấy tin; bên kia bị chặn bằng cửa sổ SCTP, vì
  ngừng đọc socket thì mất cả gói xác nhận và hai bên khóa nhau. Kết nối hết thì socket và phiên DTLS được trả ngay, không đợi `close()`.
- **Âm thanh và hình ảnh trong `std.webrtc`**: ngoài `unsafe:` có thể gây UB không? Không. `std.srtp` (AES-128-CTR và HMAC-SHA1-80, RFC 3711) và `std.rtp` (đóng gói Opus, VP8, H.264, xếp lại thứ tự, xin gửi lại, xin
  khung khóa, báo cáo RTCP) thuần Dungeon, không đụng tới socket hay đồng hồ, không thêm `unsafe`. Phần C chỉ thêm việc đọc 60 byte khóa sau khi bắt tay: với DTLS 1.2, bên gửi loạt gói bắt tay cuối
  chưa có `ssl->transform` cho tới khi nhận được dữ liệu của bên kia, và `mbedtls_ssl_export_keying_material` (3.6.8) đọc con trỏ null ở lúc đó, nên khóa được tính ngay trong hàm báo khóa của nó và xóa trắng khi đóng phiên. Mọi gói tới là dữ liệu không tin được: thẻ được so với thời gian không đổi
  trước khi giải mã, gói lặp bị bỏ theo cửa sổ 1024, tối đa 64 nguồn một chiều; độ dài sai thì bỏ gói. Phiên không thương lượng được SRTP thì không gửi track nào, không bao giờ gửi không mã hóa.
  SRTP xử lý khoảng 25 µs mỗi gói 1100 byte mỗi chiều (đo trên máy phát triển, Windows). Module không nén, không giải nén; chưa có simulcast, RTX, FEC, ước lượng băng thông, giãn nhịp gửi và thương lượng lại giữa cuộc gọi.
- **`std.ignore`, `std.globs`, `std.grep`**: thuần Dungeon. Glob chạy bằng máy trạng thái không quay lui nên mẫu hiểm độc không làm treo. `fs.entries` lấy loại và kích thước ngay từ lần liệt kê, thay cho ba lời gọi hệ điều hành mỗi file;
  không đi theo symlink hay junction. `std.grep` không tạo thread khi chạy trên JavaScript.
- **`std.graphics`, `std.font`, `std.image`** (30/12/2026): ngoài `unsafe:` có thể gây UB không? Không. Phần C chỉ mở cửa sổ, đọc bàn phím và chuột (GLFW 3.4 đã ghim) và đưa đỉnh tam giác cho OpenGL 3.3.
  Cửa sổ và ảnh là số hiệu có thế hệ: dùng sau `close()`/`unload()`, hay đưa ảnh sang cửa sổ khác thì panic. Mỗi lời gọi so thread đang chạy với thread đã mở cửa sổ (biến nguyên tử); khác thì panic, vì OpenGL gắn với một thread.
  Tọa độ không hữu hạn hoặc lớn hơn 1e6 bị bỏ hay kẹp trước khi tới driver; số đỉnh của một lượt vẽ có trần và mảng không bao giờ ghi quá. Một chương trình có một cửa sổ tại một thời điểm.
  PNG và TrueType là dữ liệu không tin được nên được đọc bằng Dungeon thuần, có kiểm biên như mọi mã khác: file hỏng trả `Err`, hoặc với glyph hỏng thì hình rỗng.
  Không bọc raylib: `InitWindow` của nó bỏ qua lỗi mở cửa sổ rồi gọi con trỏ hàm OpenGL null, nó giữ trạng thái toàn cục không kiểm thread, và thư viện font đi kèm (stb_truetype) tự ghi là không an toàn với font lạ.
  Phần còn phải tin: GLFW và driver đồ họa. GLFW được tải và biên dịch chỉ khi chương trình dùng tới. Linux cần X11 và liên kết với glibc; WebAssembly và macOS thiếu SDK thì `open` trả `Err` hoặc báo lỗi lúc build.
  Đo trên máy phát triển (Windows, bản release): 200.000 hình chữ nhật 6 ms, 100.000 chữ 3 ms. Chưa có: âm thanh, tay cầm chơi game, vùng cắt, hinting, kerning, font CFF.
- **`fs.read_part`, `fs.lines`** (30/12/2026): ngoài `unsafe:` có thể gây UB không? Không. Mỗi lần gọi mở, đọc một đoạn rồi đóng file, nên không có handle nào để dùng sau khi đóng hay quên đóng. Cái giá là một lần mở file cho mỗi đoạn
  (1 MiB mỗi đoạn: 2,7 GB/s trên máy phát triển), và file bị thay giữa hai lần gọi thì lần sau đọc file mới. `fs.lines` thuần Dungeon.
- **Không có trên WebAssembly và JavaScript**: DTLS, WebRTC, SQLite. Terminal và chương trình con có trên JavaScript, không có trên WebAssembly.
