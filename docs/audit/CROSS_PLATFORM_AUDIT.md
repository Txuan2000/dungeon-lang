# CROSS_PLATFORM_AUDIT

> Báo cáo ngày 15/12/2026, giữ nguyên làm hồ sơ. Các phát hiện R-xx và S-xx đã sửa tới đâu: xem "Cập nhật trạng thái" trong `RISK_REGISTER.md`.

Phân biệt: **RAN** (đã chạy thật trong audit), **CROSS-BUILT** (cross-compile thành công, chưa chạy), **SOURCE_ONLY** (chỉ kiểm bằng đọc mã), **NO_ENV** (không có môi trường). Không tuyên bố hỗ trợ chỉ vì có target trong mã.

## 1. Ma trận

| Nền tảng | Trạng thái trong audit | Bằng chứng | Giới hạn |
|---|---|---|---|
| **Windows x86_64** (host chính) | **RAN, đầy đủ** | build, test 485/485, `run_all` 553/553, UBSan 177/177, repro 126/126 (`BASELINE.md`) | ASan/LSan không có trên Windows nên lỗi R-01 không lộ |
| **Linux x86_64** (WSL2 Ubuntu 24.04, glibc; đầu ra mặc định là musl tĩnh) | **RAN, có lỗi** | build 0; `cargo test` **không biên dịch** (R-03); 423/425 test còn lại đạt; `run_all` 438/440; ASan 0/126 (R-01); stack overflow SIGSEGV (R-02); `net_tasks` (R-05) | WSL2 không phải Linux gốc: R-02 cần kiểm lại trên máy thật. Không có node nên 113 lane JS bị bỏ (110 chương trình + 3 `stdin`); lane Python chạy (3 đạt) |
| Linux ARM64 | **NOT_VERIFIED trong audit này** | CI `cross` (CODE_INSPECTED `ci.yml`) build `01_arithmetic` cho mọi target và chạy bản linux-arm64 trong QEMU, lần thành công gần nhất 2026-12-06 (`gh run view`). `qemu-aarch64` không có trong PATH của máy này nên không thể tái hiện | Chỉ 1 chương trình được chạy; không chạy bộ test |
| macOS ARM64 / x86_64 | **CROSS-BUILT (theo CI), chưa từng RAN** | target `macos-arm64`, `macos-x64` trong `TARGETS`; CI `cross` build một chương trình; `TIEN-DO.md`: raylib macOS chưa có bảng, script build không giới hạn bộ nhớ trên macOS | Không có máy macOS; nên coi là **chưa hỗ trợ chạy** cho tới khi có kiểm chứng. `std.process` POSIX mới kiểm biên dịch chéo |
| Linux riscv64 | CROSS-BUILT (CI) | `linux-riscv64` trong `TARGETS` | Không chạy |
| Windows ARM64 | SOURCE_ONLY | `windows-arm64` trong `TARGETS`; linker PE chỉ x86_64 | NO_ENV; linker PE "chưa ARM64" (`TIEN-DO.md`) |
| wasm32-wasi | CROSS-BUILT | build được; "chưa chạy chương trình stdin/args/fs trên runtime wasi thật" | NO_ENV |
| `js` (Node) | RAN trên Windows (110 ca) | `run_all` Windows; Linux/WSL: bị bỏ vì không có node | Chỉ Node; `listen` dùng `process.binding('tcp_wrap')` (API nội bộ) |

## 2. Tái lập giữa hai host (mốc giai đoạn 6)

`scripts/check_reproducible.sh` build `--release --target linux-x64` mỗi chương trình trong `tests/run` ba lần (hai thư mục, một lần đổi CWD) và so băm.

- Windows host: 126/126 giống nhau giữa các lần build (`12_check_reproducible.log`).
- Linux host: 126/126 (`linux_04_reproducible.log`).
- **So hai host với nhau: 126/126 băm SHA-256 giống hệt** (`repro-windows.txt` so với `repro-linux.txt`, `diff` rỗng) — VERIFIED.
- Phạm vi: chỉ target `linux-x64`, chỉ `--release`, chỉ 126 chương trình corpus, không có dependency gói ngoài. Build debug/clif và target khác chưa được so giữa hai host trong audit này. Workflow CI `repro-compare` đặt `continue-on-error: true` ("hạ tầng chưa hoàn chỉnh").

## 3. Mã đặc thù nền tảng (CODE_INSPECTED)

- Rust: `#[cfg(windows)]`/`cfg(unix)` trong `cdeps.rs`, `pkg.rs`, `release.rs`, `toolchain.rs` (Job Object chỉ Windows; POSIX dùng nhóm tiến trình), `dg-link`, test `installers.rs`, `std_process.rs`, `script.rs`.
- Runtime C `dg_rt.h`: nhánh `_WIN32` (IOCP + AFD poll, SChannel TLS, `SetThreadStackGuarantee`) và POSIX (`poll`, `sigaltstack`, `pthread_getattr_np`); không có `epoll`/`kqueue` (chỉ một bình luận nhắc epoll).
- Đường dẫn: `dg` chuẩn hóa tương đối so với gốc project để build tái lập; test `debug_clif_reproducible_across_project_dirs` đạt trên Windows.
- Sự khác biệt Windows/Linux đã gây lỗi thật: R-03 (giải `..` trong `#[path]`), R-02 (stack guard), R-05 (`poll` so với IOCP).

## 4. Khuyến nghị

1. Coi Linux x64 là nền thứ hai cần có CI/WSL gate trước khi merge (R-04).
2. Ghi rõ trong README: chỉ **Windows x64 và Linux x64** được kiểm chạy; macOS/arm64/riscv64/wasi mới ở mức build.
3. Mở rộng `cross` trong CI để chạy `tests/run` dưới QEMU cho linux-arm64 (hiện chỉ 1 chương trình).
