# BASELINE — Dungeon Lang, Phase 0 audit

Nhãn bằng chứng: **VERIFIED** (đã chạy), **FAILED** (đã chạy, thất bại), **CODE_INSPECTED**, **INFERRED**, **NOT_VERIFIED**.
Log gốc nằm trong [`logs/`](logs/). Không có mã nguồn nào bị sửa; `git status` chỉ có thư mục `docs/audit/` mới.

## 1. Môi trường

| Mục | Windows (máy chính) | Linux (WSL2) |
|---|---|---|
| Hệ điều hành | Windows 11 Home 10.0.26300, x86_64 | Ubuntu 24.04, kernel 6.18.58.1-microsoft-standard-WSL2, x86_64, 12 nhân |
| rustc / cargo | 1.100.1 (20ddd0171) / 1.100.1 | 1.100.1 / 1.100.1 |
| Toolchain Rust | stable-x86_64-pc-windows-gnu | stable (host) |
| zig | 0.17.1 do `dng` tự tải, có sẵn trong `~/.dng/toolchain` | 0.17.1 có sẵn trong cache, không tải thêm |
| node / python | có / có | **không có node**, python3 có |
| gcc | WinLibs (mingw64) | 13 |
| Commit | `c8826f7` (main, sau merge PR #2), nhánh `feedback/chatgpt`, cây sạch | cùng cây, xuất bằng `git archive HEAD` vào `~/dng-audit-src` (target đặt ngoài repo) |
| Ngày đo | 2026-12-15 | 2026-12-15 |

Tất cả lệnh cargo dùng `--locked`, `Cargo.lock` không đổi.
Không có: `cargo-audit`, `cargo-deny`; `cargo-miri` có cài nhưng không chạy (xem §6).

## 2. Build (Windows)

| # | Lệnh | Exit | Thời gian | Kết quả | Log |
|---|---|---:|---:|---|---|
| 1 | `cargo check --workspace --all-targets --locked` | 0 | 11 s | VERIFIED | `01_cargo_check.log` |
| 2 | `cargo build --workspace --locked` | 0 | 13 s | VERIFIED | `02_cargo_build.log` |
| 3 | `cargo build --workspace --release --locked` | 0 | 147 s | VERIFIED | `03_cargo_build_release.log` |
| 4 | `cargo test --workspace --no-fail-fast --locked` | 0 | 825 s | VERIFIED, xem §3 | `04_cargo_test.log` |
| 5 | `cargo clippy --workspace --all-targets --locked` (không `-D warnings`) | 0 | 14 s | VERIFIED, 0 warning | `05_cargo_clippy.log` |
| 6 | `cargo fmt --all -- --check` | 0 | 1 s | VERIFIED, 0 diff | `06_cargo_fmt_check.log` |
| 7 | `bash tests/run_all.sh` | 0 | 130 s | VERIFIED, 553/553 | `07_run_all.log` |
| 8 | `bash scripts/check_sanitize.sh target/debug/dng` | 0 | 163 s | VERIFIED, 177/177 (UBSan) | `08_check_sanitize.log` |
| 9 | `cargo tree --workspace --duplicates --locked` | 0 | 1 s | VERIFIED, xem `BUILD_SYSTEM_AUDIT.md` | `09_cargo_tree_dups.log` |
| 10 | `scripts/check_host_access.sh` | 0 | 1 s | VERIFIED (tĩnh) | `11_check_host_access.log` |
| 11 | `scripts/check_reproducible.sh target/debug/dng` | 0 | — | VERIFIED, 126 chương trình khớp | `12_check_reproducible.log` |

Cảnh báo compiler: không có trong các log 1–3 (đã xem `01`–`03`). Warning không bị coi là lỗi.

## 3. Test (Windows) — số thực tế

`cargo test --workspace`: **485 passed, 0 failed, 0 ignored**, 84 suite (kể cả suite rỗng và doc-test).

| Nhóm (theo crate) | Passed | Failed | Ignored | Ghi chú |
|---|---:|---:|---:|---|
| `dng` integration (CLI, clif, llvm, LSP, packages, registry, net, TLS, script, async, backtrace, installers, milestones, project_root…) | 122 | 0 | 0 | |
| `dng` + `dng-front` (cùng tên file: `modules.rs`, `python.rs`) | 13 | 0 | 0 | không tách được theo crate từ log |
| `dng-front` (checker, borrowck, closure, FFI, hover, traits, thread, std) | 91 | 0 | 0 | |
| `dng-cgen` | 40 (+10 dùng chung với `dng-front`) | 0 | 0 | |
| `dng-ir` (validate…) | 39 | 0 | 0 | |
| `dng-parse` | 38 | 0 | 0 | |
| `dng-opt` | 26 | 0 | 0 | |
| `dng-link` (ELF/PE, hardening) | 19 | 0 | 0 | |
| `dng-fmt` | 14 (+8 dùng chung với `dng-jsgen`, `dng-opt`) | 0 | 0 | |
| `dng-cbind` | 7 | 0 | 0 | |
| Unit test trong `src/` (`dng` bin 54 + lib) | 58 | 0 | 0 | |
| `dng-ast`, `dng-clif`, `dng-llvm` | 0 | — | — | **không có test riêng** (kiểm gián tiếp qua `dng` integration, `clif_diff`, `llvm_diff`) |
| **Tổng** | **485** | **0** | **0** | |

`tests/run_all.sh` (Windows): **553 PASS, 0 FAIL, 0 WARN**, gồm 129 `fail/` (từ chối lúc biên dịch), 126 `run/`, 122 so release với debug, 110 `--target js`, 45 `panic/`, 9 `stdin/`, 3 `python/`, 3 `fmt/`, 3 `ffi/`, 2 `test_cmd/`, 1 `examples/`. Có 2 dòng `SKIP js … (FFI)` (chương trình dùng con trỏ C không có ở JS).

### Test có thật sự chạy không?

- `ignored = 0` ở mọi suite. Nhưng có **42 vị trí test tự `return` sớm** (`skip:` khi thiếu zig, node, python, cửa sổ GUI) mà cargo vẫn tính là *pass* (CODE_INSPECTED bằng `grep`).
- Trên máy này zig có sẵn nên các test cần zig đã chạy thật (CODE_INSPECTED: có `~/.dng/toolchain/zig-0.17.1`).
- `milestones.rs::raylib_game_runs_headless_frames` **bị bỏ qua** (cần `DNG_TEST_GUI=1`, in `SKIP …`), nhưng cargo vẫn báo pass.
- Test dùng mạng thật: `net_tls::live_https_get_example_com` (phụ thuộc môi trường: cần Internet).
- Test dựa thời gian: `run_limits`, `s11_limits`, `net_tasks::per_turn_cost…` — có thể nhạy với tải máy (xem `RISK_REGISTER.md` R-05).
- Không có mock thay cho implementation thật ở mức đáng kể (test chạy `dng` thật hoặc crate thật) — CODE_INSPECTED, mẫu.
- Tính năng quan trọng không có test riêng: `dng-clif`/`dng-llvm` unit; `dng audit` mới kiểm 0 gói trong lần chạy tay; `self-update` đường mạng không test (chỉ logic thuần ở `release.rs`).

## 4. Test và build trên Linux (WSL2, cùng commit)

| Lệnh | Exit | Kết quả | Log |
|---|---:|---|---|
| `cargo build --workspace --locked` | 0 | VERIFIED (39 s) | `linux_01_build.log` |
| `cargo test --workspace --no-fail-fast --locked` | **101** | **FAILED**: `dng` (bin test) không biên dịch: `couldn't find file crates/dng/src/pkg/tests/../../../tests/common/mod.rs` | `linux_02_test.log` |
| Cùng lệnh, loại `dng` bin test: `--exclude dng` + `-p dng --test '*'` | 101 | 423 passed, **2 failed**, 83 suite | `linux_05_test_excl_dngbin.log` |
| `bash tests/run_all.sh` | 1 | **438 PASS, 2 FAIL** (js bị bỏ vì thiếu node) | `linux_03_run_all.log` |
| `scripts/check_reproducible.sh` | 0 | VERIFIED, 126 chương trình | `linux_04_reproducible.log`, `repro-linux.txt` |
| ASan+UBSan (đúng vòng lặp job `sanitize` trong CI, gcc 13) | — | **FAILED**: 0/126 pass; 116 báo rò 65536 byte (LeakSanitizer), 10 chương trình thread báo `failed to deallocate 0x10000` | `linux_07_asan_ubsan.log` |
| Thăm dò stack overflow | — | SIGSEGV (139) ở mọi backend và release | `linux_06_stack_overflow_probe.log` |

Thất bại cụ thể trên Linux (chi tiết và hướng xử lý trong `RISK_REGISTER.md`):

1. `cargo test` — `crates/dng/src/pkg.rs:415` (`#[path = "../../../tests/common/mod.rs"]`) đi qua thư mục `src/pkg/tests/` không tồn tại; Linux giải `..` theo hệ thống tệp thật nên lỗi, Windows thì không. Thêm vào ở commit `3ceb932` (2026-12-07).
2. `tests/panic/ms_stack_overflow.dng` và `ms_stack_overflow_async.dng`: exit 139 thay vì panic + 101. Bản thread (`ms_stack_overflow_thread`) đạt.
3. `net_tasks::per_turn_cost_does_not_grow_with_idle_sockets`: 172 ms (10 socket rảnh) so với 1093 ms (2000 socket rảnh). POSIX vẫn dùng `poll`.
4. `project_root::explicit_file_stays_single_file`: thiếu `node` trong WSL (lỗi môi trường, test không tự bỏ qua).
5. ASan/LSan: `dng_stack_guard_thread` (`dng_rt.h:297-303`) `malloc` 64 KiB làm sigaltstack cho mỗi thread và không bao giờ `free`.

## 5. Phân tích tĩnh

- clippy (không `-D warnings`): 0 warning trên cả workspace. NOT_VERIFIED trên Linux (không chạy).
- fmt: sạch.
- `cargo audit` / `cargo deny`: không có công cụ → **NOT_VERIFIED**. Không tự cài (quy tắc audit).

## 6. Sanitizer và công cụ an toàn bộ nhớ

| Công cụ | Nền | Kết quả |
|---|---|---|
| UBSan + đếm cấp phát (`check_sanitize.sh`) | Windows | 177/177 VERIFIED. **Không có ASan/LSan trên Windows**, nên không bắt được lỗi rò rỉ của Linux |
| ASan + UBSan + LSan (job `sanitize` của CI) | Linux/WSL, gcc 13 | 0/126, lỗi giống nhau ở mọi chương trình (R-01) |
| TSan | — | NOT_VERIFIED: không chạy (chưa có cấu hình trong repo; cần runtime build riêng) |
| Miri | — | NOT_VERIFIED: `cargo-miri` có cài nhưng workspace dùng FFI, Windows API và thread nên không phù hợp; không chạy |
| Fuzz (`fuzz/`: `parse`, `parse_indent`) | — | NOT_VERIFIED: cần nightly + `cargo-fuzz` + Linux; không chạy. Chỉ lexer/parser được fuzz |

## 7. Tổng quan trạng thái

- Windows x64 (nền phát triển chính): build, test, `run_all`, UBSan, tái lập đều xanh tại commit `c8826f7`.
- Linux x64: build được, nhưng **test suite của `dng` không biên dịch được, ASan thất bại hoàn toàn, stack overflow trên thread chính gây SIGSEGV**; 3 lỗi này đều xuất hiện sau lần CI cuối (2026-12-06) và chưa ai thấy vì CI chỉ chạy tay.
- Số liệu `TIEN-DO.md` (485 / 553 / 177) khớp với đo lần này cho Windows; không phản ánh các lỗi Linux.
