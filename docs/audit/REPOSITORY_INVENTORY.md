# REPOSITORY_INVENTORY

Thu thập ngày 2026-12-15 tại commit `c8826f7`. Trạng thái dựa trên mã và test đã chạy, không dựa vào README. Nhãn: **Implemented** (đã triển khai và có kết quả test), **Partial**, **Designed only**, **Not implemented**, **Unknown**.

## 1. Cấu trúc

| Thư mục | Nội dung |
|---|---|
| `crates/` | 13 crate Rust (workspace `members = ["crates/*"]`, version `0.1.0-alpha.2`, edition 2021, resolver 2) |
| `tests/` | Corpus chương trình Dungeon: `run` (126 chương trình + `.out`), `fail` (129 ca chạy trong `run_all`), `panic` (45), `stdin`, `ffi`, `fmt`, `python`, `test_cmd`, `audit`, `msafety/known_holes` |
| `examples/`, `docs/hoc-dungeon/` | Ví dụ (`02_fizzbuzz`, `raylib_game`, `hoc/`…) và hướng dẫn "Học Dungeon trong 30 phút" |
| `bench/` | `fib`, `dictcount`, `sieve`, `nbody`, `strbuild` bằng Dungeon/C/Rust + `run.sh` |
| `fuzz/` | `parse`, `parse_indent` (libFuzzer) + corpus |
| `scripts/` | `check_reproducible.sh`, `check_sanitize.sh`, `check_host_access.sh`, `check_scratch.sh`, `install.sh`, `install.ps1` |
| `npm/` | Đóng gói `@dungeon2k/dng` (+ `-win32-x64`, `-linux-x64`), `pack.sh`, `publish.sh`, `build-linux.sh`, `third_party.py` |
| `editors/` | Tiện ích VS Code (`syntaxes/…`) |
| `docs/` | Đặc tả, kế hoạch giai đoạn 5–8, review/audit an toàn bộ nhớ, bộ AI-harness, `tasks/p8` (runner Qwen) |
| `.github/workflows/` | Chỉ `ci.yml` (chạy tay) |

Không có: `CHANGELOG`, `CONTRIBUTING`, `ROADMAP`, workflow release.

Quy mô (đếm dòng `src/`, VERIFIED): `dng` 10 159, `dng-front` 11 971, `dng-cgen` 3 458 (+ runtime C 3 483 dòng `dng_rt.h`), `dng-link` 2 882, `dng-ir` 2 722, `dng-parse` 2 295, `dng-clif` 1 765, `dng-llvm` 1 698, `dng-jsgen` 1 259 (+ `rt.js` 1 007), `dng-opt` 1 188, `dng-cbind` 924, `dng-fmt` 565, `dng-ast` 559; std `.dng` 1 528 dòng.

## 2. Dependency bên ngoài

Từ `Cargo.toml` các crate, 179 package trong `Cargo.lock` (cả gián tiếp). Trực tiếp: `lsp-server 0.7`, `lsp-types 0.97`, `serde_json`, `ureq 3.5.2`, `sha2 0.11.3`, `tar`, `flate2`, `toml`, `lzma-rs`, `zip 9.9` (chỉ deflate), `ed25519-dalek 2`, `rand_core 0.6`, `base64 0.22`; Cranelift `=0.138.0` (ghim chính xác), `target-lexicon =0.13.6`, `object =0.40.0`. Các crate lõi (`ast`, `ir`, `parse`, `front`, `opt`, `fmt`, `cbind`, `jsgen`, `cgen`) **không** có dependency ngoài ngoài workspace — tốt cho chuỗi cung ứng.

## 3. Bảng thành phần

| Thành phần | Trạng thái | Bằng chứng | Rủi ro |
|---|---|---|---|
| CLI entry (`dng`) | Implemented | `crates/dng/src/main.rs:484-560` `match cmd`; kiểm chạy tay, xem `CLI_AUDIT.md`; 128 test tích hợp `dng` + 54 unit đạt trên Windows | R-03 (test không biên dịch trên Linux), R-13 |
| Parser + AST + lexer thụt lề | Implemented | `dng-parse` 38 test, `dng-ast`; fuzz target `parse`, `parse_indent` (không chạy trong audit) | Fuzz hẹp (R-11) |
| Type checker, resolve, borrowck, match usefulness | Implemented | `dng-front` 91+ test; `tests/fail` 129 ca từ chối lúc biên dịch trong `run_all` | Hợp đồng ownership đơn giản hơn Rust; chi tiết `docs/AN-TOAN-BO-NHO.md` |
| Biểu thức `if`, `pass` (mới 12/12) | Implemented | `check.rs` `if_expr`, parser, test `b73_pass_if_expr`, `fail/if_expr_*`, `fail/pass_as_name` | `pass` là từ khóa mới, phá tên biến `pass` cũ |
| IR + validate + tối ưu (`dng-ir`, `dng-opt`) | Implemented | 39 + 26 test; `release == debug` 122 ca trong `run_all` | `dng-opt` chưa gập số học `f32`, ép float↔int |
| Backend C (`dng-cgen`) + runtime `dng_rt.h` | Implemented | 40+ test; toàn bộ `run_all` | R-01, R-02 trên POSIX |
| Backend Cranelift (`dng-clif`, mặc định cho debug) | Implemented | `clif_diff`, `clif_ops`, `clif_features` đạt | Không có test crate riêng |
| Backend LLVM (`dng-llvm`, release windows-x64) | Partial | `llvm_diff` 1 test; release windows-x64 qua IR; target khác windows-x64 lùi về C | Không có debug info; chỉ 1 target |
| Backend JS (`dng-jsgen`) | Implemented | 110 ca `--target js` trong `run_all` (Windows); corpus 6 test | Không chạy được trên Linux khi thiếu node (R-06); `listen` dùng API nội bộ Node |
| Backend wasm32-wasi | Partial | Build được; chưa chạy trên runtime WASI thật (`TIEN-DO.md`) | NOT_VERIFIED |
| Linker tự viết ELF/PE (`dng-link`) | Partial | 19 test; `link_pe_x86_64` dùng cho windows-x64; ELF static-PIE cho Linux | Chưa IFUNC, DLL, ARM64, Mach-O, PDB |
| Runtime C | Implemented, có lỗi | Panic, bounds, overflow, async, net, thread | **R-01, R-02**; `dng_net_read` cắt UTF-8 (đã biết) |
| Stdlib (`crates/dng-front/std/*.dng`, 15 module) | Partial | `bin`, `crypto`, `fs`, `io`, `json`, `math`, `net`, `os`, `path`, `prelude`, `process`, `random`, `task`, `thread`, `time` | Không có `http`, `ws`, UDP; TLS chỉ Windows/JS (R-10) |
| FFI C (`import c`, `dng-cbind`, `[c-deps]`) | Implemented | `ffi`, `ffi2` (7+7), `lsp_c`, `tests/ffi`; `dng bindgen` chạy được | Callback `void*` cảnh báo với `-pedantic` |
| FFI Rust/Python/C++ (F13, S9) | Not implemented | Không có `import rust`/`py`; `DESIGN.md`: "chưa làm" | Mốc GĐ6 một phần |
| `@export_python` | Implemented | `tests/python` 3 ca + `python.rs` 6+4 test | Chưa thử CPython 3.8–3.13 thật |
| LSP (`dng lsp`) | Implemented | `lsp_features` 11, `lsp_c` 1 | Phân tích lại cả project mỗi lần tham chiếu; R-12 |
| Formatter (`dng-fmt`, `dng fmt`) | Implemented | 14+8 test; CLI `fmt --check` chạy được | — |
| Package manager (`pkg.rs`, `registry.rs`, `add.rs`) | Partial | `packages` 14, `registry` 10 test; MVS; `dng.lock`; `audit --offline` chạy | Chưa `dng publish`, chữ ký chỉ mục; gói chưa dùng `[c-deps]` |
| Build system / toolchain (`toolchain.rs`, `cdeps.rs`, `script.rs`) | Implemented | zig 0.17.1 ghim SHA-256; cache theo hash; `run_limits`, `s11_limits`, `script` test | Còn phụ thuộc zig cho helper C và release |
| Self-update + chữ ký (`release.rs`) | Implemented (logic) | 54 unit test; Ed25519 + sha512 | Đường mạng không test tự động (CODE_INSPECTED) |
| `dng doc` | Implemented | Chạy tạo 16 file Markdown từ std | — |
| Async (`std.task`, `async`/`await`) | Partial | `async_*` test; executor một thread | Chưa dùng chung với thread, chưa closure/trait async |
| Networking (`std.net`) | Partial | TCP, TLS client Windows; 1000 kết nối/thread (Windows) | R-05, R-10; chưa UDP/epoll |
| Test infrastructure | Implemented | `cargo test` 485; `run_all` 553 | R-06 |
| CI/CD | Partial | `ci.yml` đủ job nhưng chỉ chạy tay | R-04, R-08 |
| Tài liệu | Partial | README, DESIGN, đặc tả, TIEN-DO | R-14 |
| HTTP/WebSocket/UDP/executor đa luồng (GĐ7–8) | Designed only | `docs/KE-HOACH-GIAI-DOAN-7.md`, `-8.md`, `docs/tasks/p8`; `crates/dng-front/std/` chưa có `http.dng`, `ws.dng` | Chưa bắt đầu |
| macOS, Linux arm64/riscv64, Windows arm64 | Unknown (chỉ build) | Có trong `TARGETS`, CI `cross` build 1 chương trình; chưa chạy | R-07 |

## 4. Điểm vào thực thi

`dng` (`crates/dng/src/main.rs`): `run`, `build`, `check`, `emit-c`, `test`, `fmt`, `doc`, `add`, `update`, `audit`, `new`, `lsp`, `targets`, `self-update`, `--version`/`version`, `help`; ẩn: `toolchain {install,cc,verify}`, `bindgen`. Không có crate nào khác có `main`.

## 5. Không thể xác minh trong môi trường này

macOS, Linux arm64 chạy thật, Windows arm64, wasi runtime thật, Python 3.8–3.13, GUI raylib, các đường mạng thật của `dng add`/`update`/`self-update`, fuzz, TSan, Miri.
