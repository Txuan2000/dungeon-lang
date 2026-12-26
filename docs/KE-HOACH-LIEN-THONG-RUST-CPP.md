# Kế hoạch liên thông Rust / C++ (F13, S9)

Soạn 16/12/2026. **Trạng thái (25/12/2026):** cả ba phần đã có: C++ qua `[c-deps]` (`tests/ffi/05_cpp`), `import rust` (`crates/dg/tests/rust_deps.rs`), `import py` (`crates/dg/tests/python_call.rs`). Phần dưới là kế hoạch lúc soạn. Yêu cầu trong đặc tả: F13 "Gọi thư viện Rust (cbindgen), Python, C++ tập con", S7 (hàm
nhập từ ngoài mặc định `unsafe`), §10 (mọi thứ quy về C ABI). F13 bị dời từ giai đoạn 6 (xem `TIEN-DO.md`). Python
(Dungeon xuất module) đã xong; phần còn lại ở đây là **Dungeon gọi Rust**, **Dungeon gọi C++**, **Dungeon gọi Python**.

## Đã có sẵn (không làm lại)

`import c "x.h"` qua `zig translate-c`; `dg-cbind` sinh binding; `[c-deps]` (url/git/path, SHA-256 trong `dg.lock`);
`[host-deps]`; `@safe` + `unsafe:`; `@c_type/@c_partial/@c_union/@c_varargs`; `ptr[T]`; zig cc làm trình biên dịch C/C++.

## Nguyên tắc

1. Không thêm đường gọi mới ở tầng ngôn ngữ: Rust và C++ đều **quy về một header C** rồi đi qua `import c` hiện có.
2. Mọi hàm nhập vào là `unsafe` (S7); chỉ wrapper `@safe` do người dùng viết mới gọi được từ code thường.
3. Build tái lập: thư viện Rust/C++ phải ghim bản (hash/tag) trong `dg.lock` như `[c-deps]`.
4. Rust/C++ build sẵn chỉ dùng được cho đúng target đã build (đặc tả §10); khác target với host → cần `[host-deps]`
   hoặc nguồn build được bằng zig.

## Hạng mục

| # | Hạng mục | MVP | Dời (nợ) |
| --- | --- | --- | --- |
| 1 | C++ qua wrapper `extern "C"` | `[c-deps]` cho phép nguồn `.cpp` (zig c++ biên dịch, libc++ của zig); người dùng viết header C bọc; `import c` đọc header đó. Ví dụ `tests/ffi/05_cpp` | Tự sinh wrapper từ header C++ (template, lớp, ngoại lệ) |
| 2 | Rust qua `cbindgen` | Mục `[rust-deps]` (`path`/`git`+`tag`): `dg` chạy `cargo build --release --target <triple>` rồi `cbindgen` ra header, link `.a`/`.lib` vào build; đường zig/clif/llvm đều dùng chung. Khóa hash của `Cargo.lock` + nguồn vào `dg.lock` | Rust không có cargo trên máy: tải toolchain ghim hash; `cdylib` |
| 3 | Ranh giới panic/ngoại lệ | Rust: bắt buộc `panic = "abort"` hoặc wrapper `catch_unwind` (kiểm khi đọc `Cargo.toml`, báo lỗi rõ). C++: wrapper không để ngoại lệ thoát qua C ABI (tài liệu + kiểm bằng lint đơn giản) | Chuyển panic Rust thành `Result` tự động |
| 4 | Cảnh báo `[host-deps]` (S9) | Project dùng `[rust-deps]`/C++ khác target host bị chặn bằng thông báo tường minh, trừ khi nguồn build được cho target đó | Cross-compile Rust tự động bằng `cargo zigbuild` |
| 5 | Dungeon gọi Python (F13, S9) | `import py "mod"` qua `[host-deps]`: nạp `libpython` lúc chạy, gọi hàm bằng stable ABI, đổi `int/float/str/list` hai chiều; mọi lời gọi là `unsafe`, có cảnh báo | numpy/buffer protocol, đối tượng Python giữ lâu |
| 6 | Test + tài liệu | Mỗi hạng mục có `tests/` (đầu ra so từng byte) và mục trong `docs/hoc-dungeon/`; cập nhật đặc tả §10 | |

**Mốc nghiệm thu:** ví dụ Dungeon gọi một crate Rust nhỏ (`add`, chuỗi, struct), một thư viện C++ nhỏ (qua wrapper) và
một hàm Python; build tái lập (hai lần build cho cùng hash), `dg audit` thấy các nguồn ngoài, test đạt trên windows-x64
(Linux khi có WSL).

**Đợt (gợi ý):** 1) C++ qua `[c-deps]` (ít việc nhất, tận dụng zig c++); 2) `[rust-deps]` + cbindgen; 3) ranh giới
panic + chặn khác target; 4) `import py`.

## Rủi ro / câu hỏi mở

- `cargo` và `cbindgen` là công cụ ngoài: phá "một binary" nếu bắt người dùng cài. MVP chấp nhận yêu cầu có `cargo`;
  ghim toolchain là nợ.
- Windows: Rust `msvc` và zig/mingw không cùng ABI/CRT; cần chọn `x86_64-pc-windows-gnu` cho Rust để link với linker
  PE tự viết, hoặc lùi về zig link. Cần thử sớm ở đợt 2.
- Linker tự viết chưa hỗ trợ IFUNC/TLS descriptor (xem giới hạn công cụ): thư viện Rust dùng `std` có thể rơi vào
  đường lùi về zig.
