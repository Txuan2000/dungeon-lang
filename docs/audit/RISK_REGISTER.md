# RISK_REGISTER — Dungeon Lang, Phase 0

Ưu tiên theo tác động và bằng chứng, không theo tên module. P0 = nghiêm trọng (bảo mật, an toàn bộ nhớ, mất dữ liệu, hệ thống không dùng được); P1 = chức năng cốt lõi / build / runtime / release; P2 = thiếu chức năng, tương thích, hiệu năng; P3 = nhỏ.
**Không có phát hiện P0** trong đợt này. Mọi mục P1 đều xảy ra trên Linux và có thể tái hiện bằng lệnh ghi ở cột "Tái hiện".

Tóm tắt:

| ID | P | Tiêu đề | Bằng chứng |
|---|---|---|---|
| R-01 | P1 | Rò rỉ 64 KiB mỗi thread trên POSIX (sigaltstack không `free`) | VERIFIED + CODE_INSPECTED |
| R-02 | P1 | Tràn ngăn xếp trên thread chính ở Linux gây SIGSEGV thay vì panic + 101 | VERIFIED (FAILED) |
| R-03 | P1 | `cargo test --workspace` không biên dịch được trên Linux | VERIFIED (FAILED) |
| R-04 | P1 | CI chỉ chạy tay; hồi quy R-01..R-03 không bị phát hiện; lần chạy cuối trên `main` có job hỏng | VERIFIED (`gh run`) |
| R-05 | P2 | Hiệu năng `std.net` trên POSIX: chi phí mỗi vòng tăng theo số socket rảnh | VERIFIED (FAILED) |
| R-06 | P2 | Vệ sinh test: test hỏng khi thiếu `node`; 42 chỗ tự bỏ qua vẫn tính pass; GUI test opt-in | VERIFIED + CODE_INSPECTED |
| R-07 | P2 | Hỗ trợ nền tảng ngoài Windows/Linux x64 chưa từng chạy thật | CODE_INSPECTED |
| R-08 | P2 | Phát hành thủ công, không tag, không workflow release, không CHANGELOG | VERIFIED (`git ls-remote`) + CODE_INSPECTED |
| R-09 | P2 | Không quét lỗ hổng dependency (thiếu `cargo-audit`/`cargo-deny`) | NOT_VERIFIED |
| R-10 | P2 | TLS client chỉ có trên Windows và JS; POSIX trả `Err` | CODE_INSPECTED |
| R-11 | P2 | Phạm vi fuzz/sanitizer hẹp: fuzz chỉ lexer/parser; không TSan; ASan chỉ trong CI hỏng | CODE_INSPECTED |
| R-12 | P3 | LSP offline không kiểm băm cây gói cho dependency `git` | CODE_INSPECTED |
| R-13 | P3 | `dng emit-c \| head` làm `dng` panic Rust, exit 101 (broken pipe) | VERIFIED |
| R-14 | P3 | Tài liệu lệch: số đo README cũ; lệnh ẩn không có trong USAGE; `TIEN-DO.md` ghi CI "xanh" | VERIFIED + CODE_INSPECTED |
| R-15 | P3 | CI không đặt `permissions`; action ghim theo tag, không theo SHA | CODE_INSPECTED |
| R-16 | P3 | Không có `#![forbid(unsafe_code)]`; `unsafe` Rust chỉ ở `toolchain.rs` (Windows) | CODE_INSPECTED |

---

## R-01 — P1 — Rò rỉ sigaltstack 64 KiB mỗi thread (POSIX)

- **Module:** `crates/dng-cgen/runtime/dng_rt.h:297-304` (`dng_stack_guard_thread`), gọi ở `:323` (main) và `:1055` (mỗi thread).
- **Mô tả:** mỗi thread `malloc(64 KiB)` làm vùng stack tín hiệu thay thế rồi không bao giờ `free` (không có `free(ss.ss_sp)` trong toàn file; CODE_INSPECTED).
- **Bằng chứng:** `linux_07_asan_ubsan.log`: 126/126 chương trình `tests/run` thất bại. 116 chương trình báo `Direct leak of 65536 byte(s) in 1 object(s)` (LeakSanitizer, gcc 13). 10 chương trình dùng thread (`51_thread_scope`, `52_channel_slice`, `71_closure_thread`, `a57_thread_await_basic`, `a57_thread_await_many`, `hoc_12_threads`, `l2b_send_closure_types`, `ms_ref_copies_safe`, `ms_thread_send_capture`, `ms_threads_shared_read`) báo `AddressSanitizer failed to deallocate 0x10000 (65536) bytes (error code: 22)` khi thread thoát: vùng sigaltstack cấp bằng `malloc` vẫn đang đăng ký với kernel lúc thread kết thúc. Trên Windows `check_sanitize.sh` chỉ có UBSan nên không bắt được.
- **Tái hiện:** `dng emit-c tests/run/01_arithmetic.dng` → thêm `#define DNG_ALLOC_CHECK 1` → `gcc -fsanitize=address,undefined -g … -lm -pthread` → chạy với `ASAN_OPTIONS=detect_leaks=1`.
- **Tác động:** (a) job `sanitize` của CI sẽ đỏ với mọi chương trình; (b) chương trình tạo nhiều thread (đặc biệt server giai đoạn 8) rò 64 KiB cho mỗi thread kết thúc. Mức (b) là INFERRED từ mã, chưa đo.
- **Nguyên nhân:** xác nhận bằng mã. Thêm ở commit `cecc363` (2026-12-07).
- **Khắc phục đề xuất:** dùng một vùng tĩnh `_Thread_local` hoặc `free` ở cuối thread (`dng_thread_main`) và khi thoát chương trình; gọi `sigaltstack` với `SS_DISABLE` trước khi `free`.
- **Phụ thuộc:** R-04 (CI để phát hiện).
- **Xác nhận đã sửa:** cùng vòng lặp ASan báo 126/126 pass; thêm test tạo 1000 thread rồi kiểm `DNG_ALLOC_CHECK`/RSS không tăng.

## R-02 — P1 — Tràn ngăn xếp trên thread chính ở Linux gây SIGSEGV

- **Module:** `dng_rt.h:249-326` (stack guard POSIX).
- **Bằng chứng:** `linux_03_run_all.log`: `FAIL tests/panic/ms_stack_overflow.dng (exit 139)` và `ms_stack_overflow_async.dng (exit 139)`; `linux_06_stack_overflow_probe.log`: exit 139 với `--backend c`, `--backend clif`, mặc định và `build --release`. `ms_stack_overflow_thread.dng` đạt (thread phụ hoạt động). `ulimit -s` = 8192.
- **Tái hiện (WSL2 Ubuntu 24.04):** `dng run tests/panic/ms_stack_overflow.dng; echo $?` → 139.
- **Tác động:** hành vi đã tài liệu (`panic: tràn ngăn xếp`, exit 101) không đúng trên Linux; chương trình chết bằng tín hiệu thay vì thoát có kiểm soát. Không phải khai thác bộ nhớ (vẫn là fault ở trang bảo vệ), nhưng phá hợp đồng S1–S3 "panic có thể quan sát".
- **Nguyên nhân:** **giả thuyết** (chưa chứng minh): handler `SIGSEGV` chỉ coi là tràn khi địa chỉ lỗi gần `dng_so_lo`; với thread chính trên WSL2, `pthread_getattr_np` có thể trả giới hạn khác thực tế, hoặc sigaltstack của thread chính chưa hiệu lực. Chưa kiểm trên Linux gốc ngoài WSL2.
- **Khắc phục đề xuất:** thêm chẩn đoán in `dng_so_lo`, địa chỉ lỗi, `rlimit` khi biến môi trường debug bật; sửa phép so sánh ngưỡng; chạy lại trên máy Linux thật.
- **Phụ thuộc:** R-04.
- **Xác nhận đã sửa:** hai test panic trên đạt ở Linux (exit 101, đúng thông báo).

## R-03 — P1 — `cargo test --workspace` không biên dịch được trên Linux

- **Module:** `crates/dng/src/pkg.rs:415` (`#[path = "../../../tests/common/mod.rs"]` trong `mod tests`).
- **Bằng chứng:** `linux_02_test.log`: `error: couldn't find file crates/dng/src/pkg/tests/../../../tests/common/mod.rs`; thư mục `crates/dng/src/pkg/` không tồn tại. Windows giải `..` theo chuỗi nên không lỗi (Windows: test chạy).
- **Tái hiện:** `cargo test --workspace --locked` trên Linux.
- **Tác động:** toàn bộ test crate `dng` (54 unit + mọi bin test) không chạy được trên Linux; job `test-linux` của CI sẽ đỏ.
- **Nguyên nhân:** xác nhận; thêm ở commit `3ceb932` (2026-12-07), sau lần CI cuối (2026-12-06).
- **Khắc phục:** khai báo module dùng chung ở cấp file (`#[cfg(test)] #[path = "../tests/common/mod.rs"] mod common;` ngoài `mod tests`) hoặc chuyển helper vào `src/`.
- **Xác nhận:** `cargo test --workspace` xanh trên Linux (không còn lỗi biên dịch).

## R-04 — P1 — CI chỉ chạy tay; lần chạy cuối có job hỏng

- **Module:** `.github/workflows/ci.yml` (`on: workflow_dispatch` duy nhất; chú thích "Actions minutes used up").
- **Bằng chứng:** `13_ci_release_status.log`: 8 lần chạy gần nhất đều ngày 2026-12-06; run `47713137118` trên `main`: `test-windows (run_all)` = failure, `repro-windows`/`repro-compare` bị bỏ qua; run trước đó (`47705969333`) mới là lần thành công gần nhất. `TIEN-DO.md` ghi "đã xanh toàn bộ (06/12/2026)": **không khớp** với run mới nhất trên `main`.
- **Tác động:** mọi hồi quy sau 06/12 (R-01, R-02, R-03, R-05) không bị chặn. Đây là nguyên nhân gốc khiến Linux lệch pha.
- **Nguyên nhân:** giới hạn phút Actions (xác nhận qua chú thích workflow).
- **Khắc phục:** chạy lại CI trước khi merge (thủ công theo quy trình), hoặc chạy `scripts/` tương đương trong WSL; khi có phút, khôi phục `push`/`pull_request`. Giai đoạn 1 nên làm lại một lần chạy CI đầy đủ để lấy baseline chính thức.
- **Xác nhận:** một run CI xanh trên `main` sau khi sửa R-01..R-03.

## R-05 — P2 — `std.net` trên POSIX: chi phí tăng theo số socket rảnh

- **Module:** `dng_rt.h` (poll trên POSIX, IOCP trên Windows); test `crates/dng/tests/net_tasks.rs:284`.
- **Bằng chứng:** `linux_05_test_excl_dngbin.log`: "3000 round trips: 10 idle = 172 ms, 2000 idle = 1093 ms" → `cost grows with idle sockets`. Test pass trên Windows.
- **Tác động:** mục tiêu N9 (1000 kết nối, tick ổn định) khó đạt trên Linux, nền mục tiêu của giai đoạn 8. Đã được ghi là nợ ("POSIX vẫn `poll`, chưa epoll/kqueue") trong `TIEN-DO.md`; nay có số đo.
- **Khắc phục:** epoll (Linux), kqueue (macOS) trong runtime.
- **Xác nhận:** test này pass trên Linux (đồng thời chạy lại nhiều lần để loại nhiễu).

## R-06 — P2 — Vệ sinh test

- `project_root::explicit_file_stays_single_file` **FAILED** khi không có `node` (`linux_05_…log`): test không tự bỏ qua. Bản chất là lỗi môi trường, nhưng làm `cargo test` đỏ.
- 42 chỗ tự `return` khi thiếu zig/node/python/GUI (CODE_INSPECTED): cargo báo pass dù test không chạy. Ví dụ `milestones.rs:58` (cần `DNG_TEST_GUI=1`).
- `net_tls::live_https_get_example_com` cần Internet thật.
- **Khắc phục:** một helper `skip!()` ghi rõ số test bị bỏ qua vào đầu ra; đánh dấu `#[ignore]` có lý do cho test cần GUI/mạng.
- **Xác nhận:** báo cáo test liệt kê số bị bỏ qua; Linux không có node vẫn xanh.

## R-07 — P2 — Nền tảng ngoài Windows/Linux x64 chưa chạy thật

- macOS x64/arm64, Linux arm64/riscv64, Windows arm64, wasm32-wasi: có trong `TARGETS` (`main.rs:20-100`). CI `cross` chỉ dựng **một** chương trình (`01_arithmetic`) cho mọi target và chỉ chạy linux-arm64 dưới QEMU (CODE_INSPECTED `ci.yml`). macOS không bao giờ được thực thi; raylib macOS chưa có bảng (`TIEN-DO.md`). Trong audit này không cross-build lại → NOT_VERIFIED (xem `CROSS_PLATFORM_AUDIT.md`).
- **Khắc phục:** ghi rõ "đã build / chưa chạy" trong tài liệu; chạy bộ test trên linux-arm64 qua QEMU.

## R-08 — P2 — Phát hành thủ công

- Không workflow release; không tag nào trên remote (`git ls-remote --tags origin` rỗng); không `CHANGELOG`/`CONTRIBUTING`/`ROADMAP`; phát hành qua `npm/publish.sh` và khóa ký cục bộ (người dùng báo đã sao lưu ngoại tuyến; NOT_VERIFIED).
- npm: `@dungeon2k/dng` `latest` = `0.1.0-alpha.2` khớp `Cargo.toml` và `npm/*/package.json` (VERIFIED, `13_ci_release_status.log`).
- **Khắc phục:** gắn tag `v0.1.0-alpha.2` đúng commit đã phát hành, thêm CHANGELOG, tài liệu hóa quy trình phát hành và khôi phục khóa.

## R-09 — P2 — Không quét lỗ hổng dependency

- `cargo-audit`/`cargo-deny` không có; không chạy. 9 crate có hai phiên bản cùng lúc (`base64` 0.22/0.23, `block-buffer`, `cpufeatures`, `crypto-common`, `digest`, `getrandom`, `hashbrown`, `sha2` 0.10/0.11, `syn` 2/3) là thông tin, không phải lỗ hổng (VERIFIED `09_cargo_tree_dups.log`).
- **Khắc phục:** cài và chạy `cargo audit` trong CI hoặc local, ghi vào BASELINE.

## R-10 — P2 — TLS client chỉ Windows và JS

- `dng_rt.h:3017` trả `Err(Tls("TLS chưa hỗ trợ trên nền tảng này"))` trên POSIX/macOS/wasm (CODE_INSPECTED). Chưa TLS server. Ảnh hưởng giai đoạn 7/8.

## R-11 — P2 — Phạm vi fuzz và sanitizer hẹp

- Fuzz chỉ `parse`, `parse_indent`; không fuzz checker, runtime, `std.json`, tar/zip extractor. Không có TSan. UBSan trên Windows không có ASan. NOT_VERIFIED: chưa chạy fuzz trong audit.

## R-12 — P3 — LSP offline không kiểm băm cho dependency git

- `pkg.rs:214-224` (nhánh `offline`, PkgSource::Git) không gọi `verify`; nhánh registry gọi `verify(&dir,&name)` ở `:309` cho cả offline. CODE_INSPECTED. `TIEN-DO.md` ghi chung "LSP không kiểm hash cache" — **chỉ đúng với dependency git**.
- Tác động thấp: cây cache được niêm phong chỉ đọc; LSP chỉ đọc nguồn, không chạy mã (S15).
- Khắc phục: gọi `verify` ở nhánh offline cho git.

## R-13 — P3 — Broken pipe gây panic Rust

- `dng emit-c | head -1` → `thread 'main' panicked … failed printing to stdout: The pipe has been ended (os error 109)`, exit 101 (VERIFIED, `10_cli_audit.log` và lần chạy lại). `emit-c > file` exit 0.
- Nguyên nhân: `println!`/`print!` panic khi stdout đóng. Khắc phục: dùng `writeln!` và bỏ qua `BrokenPipe`.

## R-14 — P3 — Tài liệu lệch

- `README.md:84`: "Đo ngày 04/12/2026: 356/356, 317/317" — đo hiện tại 485 / 553.
- `USAGE` (`main.rs:129-151`) không liệt kê `dng toolchain …` (README gọi `dng toolchain verify` ở phần cài đặt, lệnh có thật) và `dng bindgen`; dòng `dng add <tên>` trong USAGE không nhắc dạng `@chủ/tên`, `--path`, `--git` mà thông báo lỗi của `dng add` có.
- `TIEN-DO.md` "CI xanh toàn bộ (06/12/2026)" mâu thuẫn với run cuối (xem R-04).
- Thiếu `CHANGELOG`, `CONTRIBUTING`, `ROADMAP`.

## R-15 — P3 — Cấu hình CI

- `ci.yml` không có khối `permissions:` (token mặc định theo cấu hình repo); `actions/checkout@v5`, `dtolnay/rust-toolchain@stable`, `Swatinem/rust-cache@v2` ghim theo tag/nhánh, không theo SHA.
- Khắc phục: thêm `permissions: contents: read`; ghim SHA.

## R-16 — P3 — `unsafe` Rust

- Chỉ `crates/dng/src/toolchain.rs:1597-1656` (Windows Job Object, `CloseHandle`, `AssignProcessToJobObject`). Không crate nào có `#![forbid(unsafe_code)]` hoặc `deny`. Khắc phục: thêm `forbid(unsafe_code)` cho 12 crate còn lại.

---

## Vấn đề đã biết từ `TIEN-DO.md`, **không kiểm lại** trong đợt này (NOT_VERIFIED)

Giới hạn async (chưa dùng chung với `std.thread`, task tách rời bị bỏ), TLS/UDP/DNS bất đồng bộ, `[c-deps]` trong gói, registry (`dng publish`, chữ ký chỉ mục), LSP phân tích lại toàn project mỗi lần tìm tham chiếu, `dng_net_read` cắt UTF-8 giữa hai gói TCP, `dng_dremove` O(n), seed hash cố định (HashDoS), `std.process` thừa kế handle trên Windows, Python 3.8–3.13 chưa thử, WASI chưa chạy runtime thật. Giữ nguyên trong danh sách nợ giai đoạn sau.

## Cập nhật trạng thái (16/12/2026)

| ID | Trạng thái |
|---|---|
| R-01 | ĐÃ SỬA (2d2fb0e, 3aea0cc) |
| R-02 | ĐÃ SỬA (musl: giới hạn ngăn xếp lấy từ RLIMIT_STACK; WSL: 3 chương trình tràn ngăn xếp exit 101) |
| R-03 | ĐÃ SỬA (2d2fb0e) |
| R-04 | MỞ (chưa có phút Actions; đã thêm permissions + ghim SHA + job audit). 17/12/2026: chủ dự án quyết định không tính là nợ của giai đoạn; rủi ro vẫn mở, kiểm chứng tại máy bằng `make verify` |
| R-05 | ĐÃ SỬA phần Linux (epoll; 2000 socket rảnh 172 ms so với 1093 ms); macOS còn poll |
| R-06 | ĐÃ SỬA một phần (project_root không cần node; dòng SKIPPED: đếm được) |
| R-07 | ĐÃ SỬA một phần (`scripts/check_qemu.sh`: cả 128 chương trình `tests/run` chạy thật dưới QEMU linux-arm64 và linux-riscv64, 128/128 mỗi bên; macOS, Windows arm64 và wasm32-wasi vẫn chưa chạy) |
| R-08 | ĐÃ SỬA một phần (CHANGELOG, CONTRIBUTING; chưa gắn tag) |
| R-09 | ĐÃ SỬA (cargo audit trong CI; serde_json cập nhật; curve25519-dalek: backend serial) |
| R-10 | ĐÃ SỬA một phần (POSIX glibc/macOS nạp OpenSSL bằng `dlopen`; test vòng 64 KB, sai tên máy, CA lạ, 6 client đồng thời đều đạt trên Linux x64 glibc; musl tĩnh và wasm vẫn `Err`; macOS chưa thử; chưa TLS server) |
| R-11 | ĐÃ SỬA phần lớn (test đột biến cố định seed cho `std.json` và cho giải nén tar.gz/zip; `scripts/check_tsan.sh`: 22 chương trình có thread sạch; ASan+UBSan 128/128 sau các thay đổi runtime; chưa có cargo-fuzz/libFuzzer chạy dài) |
| R-12 | ĐÃ SỬA |
| R-13 | ĐÃ SỬA |
| R-14 | ĐÃ SỬA |
| R-15 | ĐÃ SỬA |
| R-16 | ĐÃ SỬA |

Linux (WSL2 Ubuntu 24.04, không có `node`): `cargo test --workspace` 481/481, `run_all.sh` 444/444. Windows: `run_all.sh` 558/558.
