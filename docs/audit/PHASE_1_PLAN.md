# PHASE_1_PLAN — sửa lỗi và hoàn thiện nền

Dựa trên [`RISK_REGISTER.md`](RISK_REGISTER.md). Nguyên tắc: mỗi PR nhỏ, một mối quan tâm, có test mới tái hiện được lỗi trước khi sửa; không nới lỏng test hiện có; không đổi kết quả mong đợi để "cho qua". Thứ tự theo phụ thuộc và rủi ro: mở khóa kiểm tra trên Linux trước, rồi sửa runtime, rồi cổng CI, rồi tài liệu.

**Điều kiện chung cho mọi PR:** `cargo test --workspace --locked` xanh trên Windows **và** Linux (WSL), `tests/run_all.sh` 100% trên cả hai (Linux cần `node`), clippy `-D warnings` sạch, `scripts/check_sanitize.sh` (Windows) và vòng ASan (Linux) sạch, `check_reproducible.sh` giữ nguyên băm.

## Bước 0 — chuẩn bị (không phải PR)

- Cài `node` trong WSL để `run_all` Linux đủ 553 lane; cài `cargo-audit` ở môi trường cô lập và chạy một lần để lấy baseline dependency (R-09).
- Quyết định chính sách: Linux x64 là nền bắt buộc từ Giai đoạn 1.

## Thứ tự PR

| # | PR | Xử lý | Phạm vi file | Test cần thêm | Acceptance criteria |
|---|---|---|---|---|---|
| 1 | `fix(test): common mod path` | R-03 | `crates/dng/src/pkg.rs` (khai báo `#[path]` ở cấp file hoặc chuyển helper vào `src/`) | Không cần test mới; chính suite hiện có là test | `cargo test --workspace` biên dịch và chạy trên Linux; 54 unit test của `dng` đạt trên cả hai OS |
| 2 | `fix(runtime): free sigaltstack` | R-01 | `crates/dng-cgen/runtime/dng_rt.h` (`dng_stack_guard_thread`, `dng_thread_main`); kiểm `rt.js` không bị ảnh hưởng | Test chương trình tạo 1000 thread tuần tự; script `scripts/check_asan_linux.sh` đưa vòng ASan của CI vào repo | ASan+UBSan+LSan 126/126 đạt trên Linux; test 1000 thread: RSS/`DNG_ALLOC_CHECK` không tăng; Windows không đổi |
| 3 | `fix(runtime): main-thread stack overflow on Linux` | R-02 | `dng_rt.h:249-326` | Dùng `tests/panic/ms_stack_overflow{,_async}.dng` có sẵn; thêm bản `release` và `--backend c|clif` vào lane | Cả hai test đạt trên Linux: stderr có "tràn ngăn xếp", exit 101, mọi backend; kiểm thêm trên Linux gốc (ngoài WSL2) |
| 4 | `ci: restore verification gate` | R-04, R-15 | `.github/workflows/ci.yml`, `scripts/` | — | `permissions: contents: read`; action ghim SHA; job `sanitize` (ASan) và `test-linux` chạy xanh một lần trên `main`; quy ước ghi trong CONTRIBUTING: không merge khi chưa có bằng chứng Linux (CI hoặc WSL) |
| 5 | `test: skip-aware helpers` | R-06 | `crates/dng/tests/common/mod.rs`, `project_root.rs`, 42 chỗ `skip:` | Helper `skip!(reason)` in ra và đếm | Thiếu `node` không làm `project_root` hỏng; báo cáo test liệt kê số bị bỏ qua; test GUI có `#[ignore = "needs DNG_TEST_GUI"]` |
| 6 | `fix(cli): broken pipe` | R-13 | `crates/dng/src/main.rs` (`emit-c`, mọi `print!` đầu ra lớn) | Test `emit_c_closed_pipe_exits_cleanly` (đóng stdout sớm, mong exit không phải 101, không có chữ `panicked`) | `dng emit-c \| head -1` không panic |
| 7 | `fix(pkg): verify git cache offline` | R-12 | `crates/dng/src/pkg.rs:214-224` | Test: sửa một file trong cây cache rồi gọi `offline_packages` → lỗi "bị sửa hoặc hỏng" | LSP offline từ chối cache git bị sửa |
| 8 | `docs: truth pass` | R-14, R-08 | `README.md` (số đo, tên vsix), `USAGE` trong `main.rs`, `TIEN-DO.md` (CI), thêm `CHANGELOG.md`, `CONTRIBUTING.md`; tag phát hành | — | README khớp số đo hiện tại; `dng help` liệt kê `toolchain` và `bindgen` (hoặc ghi rõ là nội bộ); `dng add` đủ dạng; tag `v0.1.0-alpha.2` do người phát hành xác nhận commit |
| 9 | `feat(net): epoll backend (Linux)` | R-05 | `dng_rt.h` (phần `std.net` POSIX) | Giữ nguyên `per_turn_cost_does_not_grow_with_idle_sockets`, thêm so sánh 10/2000 socket với ngưỡng đã có | Test đạt trên Linux, lặp 5 lần; Windows không đổi; kqueue ghi nợ |
| 10 | `ci: arm64 under QEMU` | R-07 | `ci.yml` (`cross`) | Chạy `tests/run` (không chỉ `01_arithmetic`) cho linux-arm64 | Bộ chạy được dưới QEMU pass; README ghi đúng mức hỗ trợ từng nền tảng |
| 11 | `hardening` | R-16, S-08 | tất cả `crates/*/src/lib.rs`/`main.rs`, `crates/dng/tests/fixtures/dng-release.key` | — | `#![forbid(unsafe_code)]` cho crate không dùng `unsafe` (`toolchain.rs` dùng `#![deny]` cục bộ); fixture đổi tên `test-seed.key`, `release.rs:215` cập nhật |
| 12 | `security: dependency scan` | R-09, R-11 | `ci.yml`, thêm `deny.toml` | Mở rộng fuzz sang `std.json` và `extract` (tar/zip) nếu còn thời gian | CI có `cargo audit`; kết quả ghi vào BASELINE |

PR 1–4 là điều kiện tiên quyết cho mọi việc khác: chúng khôi phục tín hiệu kiểm tra trên Linux. PR 5–7 độc lập, có thể song song. PR 9 chỉ bắt đầu sau PR 2–3 để tránh trộn lỗi runtime.

## Việc nên làm trước Giai đoạn 7/8

Các mục này không thuộc Giai đoạn 1 nhưng bị chặn bởi R-05 và R-10: epoll/kqueue, TLS trên POSIX, UDP, executor đa luồng. Chỉ nên khởi động chúng khi PR 1–4 xanh trên Linux.

## Cách đo kết quả Giai đoạn 1

Chạy lại đúng các lệnh trong `BASELINE.md` §2–§4 trên Windows và Linux và dán số mới vào bảng; mục tiêu: không còn dòng FAILED trong các cột Linux; ASan 126/126; `run_all` Linux đủ lane.
