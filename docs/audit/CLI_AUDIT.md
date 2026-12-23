# CLI_AUDIT

Danh sách lệnh lấy từ `crates/dng/src/main.rs:484-560` (`match cmd`) và `USAGE` (`:129-151`). Chạy thử trong thư mục tạm **ngoài repo** (`%TEMP%\cliaudit.*`) bằng `target/debug/dng` ở commit `c8826f7`; log: `logs/10_cli_audit.log`. Không chạy lệnh có thể ghi vào hệ thống hoặc tải mã: `add`, `update`, `self-update`, `toolchain install/cc`.

Phân loại: **Fully functional** (đã chạy đủ đường thành công và thất bại), **Partially functional**, **Stub**, **Documentation only**, **Broken**, **Not verified**.

| Lệnh | Phân loại | Đường thành công (đã chạy) | Đường thất bại (đã chạy) | Exit | Test tự động liên quan |
|---|---|---|---|---:|---|
| `--version`, `version` | Fully functional | In `dng 0.1.0-alpha.2 (zig 0.17.1)` | — | 0 | `cli.rs` |
| `help`, `--help`, `-h` | Fully functional | In USAGE | — | 0 | `cli.rs` |
| (không đối số) | Fully functional | In USAGE | — | 2 | — |
| lệnh lạ (`bogus`) | Fully functional | — | "lệnh không tồn tại" + USAGE | 2 | — |
| `targets` | Fully functional | 11 target, đánh dấu `(host)` | — | 0 | `installers.rs` |
| `new <tên>` | Fully functional | Tạo `dng.toml` + `src/main.dng` | `dng new` thiếu tên → thông báo cách dùng | 0 / 1 | `cli.rs` |
| `check [file]` | Fully functional | Project mới: exit 0 | `let x: int = "a"` → "kiểu không khớp: cần `int`, nhận `str`" kèm vị trí | 0 / 1 | `front` 91+ test, `fail/` 129 ca |
| `run [file]` | Fully functional | In "Xin chào từ proj1!" | panic chỉ số: `panic: chỉ số ngoài phạm vi: 10 (độ dài 3)` kèm vị trí và backtrace | 0 / 101 | `run_all`, `backtrace.rs` |
| `run --target js` | Fully functional (cần node) | Chạy qua node, đầu ra đúng | Thiếu node: lỗi rõ ràng (đã thấy ở WSL) | 0 / 1 | 110 ca JS trong `run_all` |
| `build [-o out] [--release]` | Fully functional | Debug và `--release` đều tạo file chạy được, in đúng | — | 0 | `llvm_diff`, `clif_*`, `pe_link_diff`, 122 ca release==debug |
| `build --python` | Not verified | Không chạy (cần Python) | — | — | `python.rs` (10 test đạt) |
| `emit-c` | Partially functional | `emit-c > file` ra 175 860 byte, exit 0 | `emit-c \| head -1` → panic Rust "failed printing to stdout" (**R-13**) | 0 / 101 | `dng-cgen` golden |
| `test [file] [lọc]` | Fully functional | `@test` đạt in `ok`, lỗi in `LỖI` + panic + vị trí; tóm tắt `1 đạt, 1 lỗi` | Có test lỗi → exit 1 | 1 | `testmode.rs`, `tests/test_cmd` |
| `fmt [--check] [path…]` | Fully functional | `fmt` ghi file; `--check` sạch exit 0 | `--check` trên file lệch → in tên file, exit 1 | 0 / 1 | `dng-fmt`, `tests/fmt` |
| `doc [--out dir]` | Fully functional | Sinh 16 file `.md` từ std | — | 0 | `tests/doc` |
| `bindgen <h>` (ẩn) | Fully functional | `int f(int)` + `#define A 1` → `fn f(x: i32) -> i32`, `const A: i32 = 1` | — | 0 | `dng-cbind` 7 test, `ffi.rs` |
| `audit [--offline]` | Partially functional | "không có lỗ hổng (0 gói đã kiểm)", exit 0 | Chưa thử với gói có advisory | 0 | `registry.rs` (10) |
| `add <tên> \| @chủ/tên …` | Not verified | Không chạy (ghi `dng.toml`, tải mạng) | `dng add` trần: cách dùng đầy đủ (`@chủ/tên[@ver]`, `--path`, `--git … --tag …`) | 1 | `packages.rs` (14) |
| `update [@chủ/tên]` | Not verified | Không chạy (mạng) | — | — | `registry.rs` |
| `lsp` | Fully functional (qua test) | Không chạy tay (cần client); test giao thức `lsp_features` 11 + `lsp_c` 1 đạt | — | — | có |
| `self-update [--check]` | Not verified | Không chạy (mạng, thay binary) | `self-update bogus` → cách dùng, exit 1 | 1 | `release.rs` unit (logic thuần: so sánh phiên bản, sha512, Ed25519) |
| `toolchain install\|cc\|verify` (ẩn) | Partially verified | `verify` không đối số: cách dùng đúng | — | 1 | `installers.rs` (8) |

## Nhận xét

- Mọi lỗi người dùng đã thử đều trả thông báo tiếng Việt kèm vị trí; lỗi nội bộ không có đường panic nào trong lần thử, ngoại trừ `emit-c` khi pipe đóng (R-13).
- Exit code nhất quán: 0 thành công; 1 lỗi biên dịch/kiểm tra/test thất bại; 2 lệnh sai; 101 panic của chương trình người dùng.
- Lệch tài liệu: `USAGE` không có `toolchain` và `bindgen`; dòng `dng add <tên>` trong USAGE thiếu các dạng `@chủ/tên`, `--path`, `--git`; README gọi `dng toolchain verify` (có thật) nhưng không mô tả. Xem R-14.
- `dng run` không hỗ trợ `--target X` ngoài `js`; README nói rõ điều này (đúng).
- Trên Linux (WSL), `run_all` cho 438/440 lệnh chạy được; hai lệnh `run` thất bại do R-02.
