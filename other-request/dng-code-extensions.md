# Góp ý từ dng-code: Dungeon làm ngôn ngữ extension

Ngày: 12/12/2026 · Nguồn: dự án `dng-code` (D:\ws\rust\dng-code)

> Ghi theo tên lúc đó: `dng` nay là `dg`, đuôi `.dng` nay là `.dg` (`.dng` vẫn đọc được), `dng_rt.h` nay là `dg_rt.h`.

## Bối cảnh

dng-code dùng Dungeon làm **ngôn ngữ chính thức cho extension mặc định** (`dng-code/extensions/`).
Mỗi extension là một chương trình Dungeon, được dng-code build bằng `dng build` rồi chạy như một tiến trình
riêng, nói chuyện với editor bằng **JSON-RPC 2.0 qua stdio, mỗi thông điệp một dòng** (giống LSP).
SDK nằm ở `dng-code/extensions/sdk/dngcode.dg`; ba extension đã chạy được: `word-count`, `todo-scanner`,
`insert-date`. Kết quả đo: exe khoảng 245 KB, khoảng 4 MB RAM mỗi extension — rất tốt cho mục tiêu tiết kiệm tài nguyên.

Các mục dưới đây là chỗ vướng gặp phải khi viết SDK và extension, xếp theo mức ưu tiên.

---

## 1. `io.flush()` — xả stdout chủ động · Ưu tiên: **Cao** · Trạng thái: Đã xong (nhánh `feat/agy`)

**Hiện trạng.** `print` và `io.write` ghi qua `fwrite` mà không `fflush`
(`crates/dng-cgen/runtime/dng_rt.h`: `dng_print_str`, `dng_io_write`). Khi stdout là **pipe** (không phải
console), C runtime đệm toàn khối, nên thông điệp nằm trong bộ đệm cho tới khi chương trình thoát.
Mọi giao thức hỏi–đáp qua stdio (LSP, JSON-RPC, extension host, worker) vì thế **bị treo**.

**Cách đang lách.** SDK gọi `io.eprint("")` sau mỗi thông điệp, vì `dng_io_eprint` có `fflush(stdout)`
trước khi ghi stderr. Cách này in thêm một dòng trống ra stderr và phụ thuộc chi tiết cài đặt.

**Đề xuất.**
```dng
## Xả bộ đệm stdout (và stderr) ngay.
fn flush()
```
Cài bằng `@extern("dng_io_flush")` → `fflush(stdout); fflush(stderr);`. Tùy chọn thêm: `io.set_line_buffered(true)`
(`setvbuf(stdout, NULL, _IOLBF, 0)`) cho chương trình chạy dài.

**Kiểm tra.** Test: chương trình in một dòng, `io.flush()`, rồi chờ đọc stdin; harness đọc được dòng đó
**trước khi** gửi input (hiện tại sẽ treo).

---

## 2. Câu lệnh rỗng (`pass`) · Ưu tiên: **Trung bình** · Trạng thái: Đã xong (nhánh `feat/agy`)

**Hiện trạng.** Không có câu lệnh rỗng: `_ => pass` báo `tên 'pass' chưa xác định`. Nhánh `match` hay thân
`if` không cần làm gì phải viết vòng (`continue` trong vòng lặp, hoặc tách hàm phụ trả về giá trị).
Ví dụ thực tế trong SDK, chỉ để bỏ qua dòng không phải JSON:

```dng
match json.parse(line):
    Ok(v) => return Some(...)
    Err(_) => continue        # muốn viết: Err(_) => pass
```

**Đề xuất.** Thêm từ khóa `pass` (giống Python) là câu lệnh không làm gì, hợp lệ ở mọi chỗ cần một câu lệnh.

**Kiểm tra.** `match`, `if`, `while`, thân hàm chỉ có `pass` đều biên dịch; sinh C là `;`.

---

## 3. Biểu thức `if` · Ưu tiên: **Trung bình** · Trạng thái: Đã xong (`a if cond else b`, nhánh `feat/agy`)

**Hiện trạng.** `let m = if mp < 10 then mp + 3 else mp - 9` (hay cú pháp tương đương) báo
`cần biểu thức, nhưng gặp 'if'`. Phải viết `var` + `if` gán lại, làm mất `let` bất biến. Gặp ở thuật toán
đổi ngày (`insert-date`, 3 chỗ trong 10 dòng).

**Đề xuất.** Một trong hai dạng (cần chốt cú pháp theo phong cách ngôn ngữ):
```dng
let m = mp + 3 if mp < 10 else mp - 9     # kiểu Python
let m = if mp < 10: mp + 3 else: mp - 9   # kiểu khối một dòng
```
Hai nhánh phải cùng kiểu; kiểm tra kiểu như nhánh của `match`.

---

## 4. Tiện ích truy cập `json.Value` · Ưu tiên: **Trung bình** · Trạng thái: Đã xong (`std/json.dg`, nhánh `feat/agy`)

**Hiện trạng.** `std.json` có `parse`, `to_str`, `describe` nhưng chưa có hàm đọc trường. Lấy một chuỗi
lồng hai cấp (`params.editor.path`) cần hai tầng `match` với `contains`; SDK phải tự viết `field` và
`str_field` (khoảng 20 dòng). Mọi chương trình đọc JSON sẽ lặp lại đoạn này.

**Đề xuất** (trong `std/json.dg`):
```dng
fn get(v: Value, key: str) -> Option[Value]        # Obj -> trường; khác -> None
fn at(v: Value, i: int) -> Option[Value]           # Arr -> phần tử
fn as_str(v: Value) -> Option[str]
fn as_num(v: Value) -> Option[float]
fn as_bool(v: Value) -> Option[bool]
fn obj(pairs: list[(str, Value)]) -> Value         # dựng object gọn
```
Kết hợp với `?` thì đọc lồng chỉ còn một dòng: `json.as_str(json.get(json.get(m, "params")?, "editor")?)`.

---

## 5. Thời gian `dng build` lần đầu · Ưu tiên: **Thấp** · Trạng thái: Mới

**Hiện trạng.** Lần build đầu của một chương trình nhỏ mất khoảng **45 giây** trên Windows x64 (đo ngày 12/12/2026,
`dng 0.1.0 (zig 0.17.1)`), phần lớn là biên dịch runtime C qua Zig; các lần sau nhanh nhờ cache.
dng-code phải build extension ở luồng nền và hiện "đang chuẩn bị extension…".

**Đề xuất.** Biên dịch sẵn runtime (`dng_rt`) thành thư viện tĩnh cho mỗi target trong `dng toolchain install`
(hoặc cache dùng chung giữa các project), để lần build đầu của project mới chỉ còn phần mã người dùng.

---

## 6. Nối `--target js` vào CLI · Ưu tiên: **Thấp** · Trạng thái: Đã có sẵn (`dng run/build/check --target js`)

**Hiện trạng.** `dng-jsgen` đã có nhưng chưa nối vào CLI (README, giai đoạn 6).

**Vì sao dng-code cần.** Khi có `--target js`, cùng một extension Dungeon có thể chạy trong extension host
Node.js của dng-code (dùng chung tiến trình với extension VS Code) — hữu ích cho extension cần API chỉ có
phía JS. Mặc định dng-code vẫn ưu tiên exe native vì nhẹ hơn.

---

## Ghi chú cho người làm

- Mục 1 chặn trực tiếp việc dùng Dungeon cho mọi chương trình kiểu server/worker qua stdio; nên làm trước.
- Khi mục nào xong, cập nhật trạng thái ở đầu mục kèm commit, và báo dng-code để bỏ cách lách
  (`dng-code/extensions/sdk/dngcode.dg`, hàm `send`).
