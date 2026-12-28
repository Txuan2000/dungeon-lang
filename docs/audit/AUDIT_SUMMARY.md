# AUDIT_SUMMARY — dành cho quản lý dự án

> Báo cáo ngày 15/12/2026, giữ nguyên làm hồ sơ. Các phát hiện R-xx và S-xx đã sửa tới đâu: xem "Cập nhật trạng thái" trong `RISK_REGISTER.md`.

Ngày: 2026-12-15 · Commit: `c8826f7` (`main` sau PR #2) · Phạm vi: toàn bộ repo, trên Windows x64 và Linux x64 (WSL2). Không sửa mã nguồn.

## Kết luận một đoạn

Dungeon Lang chạy tốt và được kiểm chứng đầy đủ **trên Windows x64**: build, 485 test Rust, 553 chương trình kiểm tra, UBSan 177/177, clippy/fmt sạch, build tái lập. **Trên Linux x64 có ba lỗi runtime/test thật** (rò rỉ bộ nhớ theo thread, tràn ngăn xếp gây SIGSEGV, test Rust không biên dịch) và một lỗi hiệu năng mạng. Cả bốn đều phát sinh sau lần CI cuối (2026-12-06), vì CI chỉ chạy tay nên không bị phát hiện. Không có phát hiện P0 (không thấy lỗ hổng bộ nhớ khai thác được, không mất dữ liệu).

## Những gì đã hoạt động (đã chạy, có log)

- Windows: `cargo check/build/build --release` exit 0; `cargo test` 485/485, 0 ignored; `run_all` 553/553; UBSan 177/177; clippy 0 warning; fmt sạch.
- Biên dịch/chạy/kiểm tra/định dạng/test/doc/bindgen/new/targets: các lệnh CLI chính chạy đúng, mã thoát nhất quán (0/1/2/101), thông báo lỗi tiếng Việt kèm vị trí.
- Tái lập: `--release --target linux-x64` của 126 chương trình cho băm **giống hệt giữa host Windows và host Linux** (và giữa các lần build, các thư mục).
- Linux: build thành công; 423/425 test tích hợp đạt; `run_all` 438/440.
- An toàn: giải nén tar/zip chặn `..`/symlink; tải zig kiểm SHA-256; `self-update` kiểm sha512 và Ed25519; cache gói niêm phong và kiểm băm; không phát hiện bí mật trong repo; khóa trong `fixtures/` là khóa thử.

## Những gì chưa hoạt động hoặc chưa hoàn thiện

| Vấn đề | Mức | Nơi |
|---|---|---|
| Rò rỉ 64 KiB mỗi thread; ASan Linux hỏng 126/126 | P1 | `dg_rt.h:297-304` (R-01) |
| Tràn ngăn xếp thread chính trên Linux: SIGSEGV 139 thay vì panic + 101 | P1 | `dg_rt.h:249-326` (R-02) |
| `cargo test --workspace` không biên dịch trên Linux | P1 | `pkg.rs:415` (R-03) |
| CI chỉ chạy tay; lần cuối trên `main` có job hỏng | P1 | `ci.yml` (R-04) |
| `std.net` Linux: chi phí tăng theo socket rảnh (172 ms → 1093 ms) | P2 | R-05 |
| macOS, arm64, riscv64, wasi: chỉ build, chưa chạy thật | P2 | R-07 |
| Phát hành thủ công, không tag/CHANGELOG | P2 | R-08 |
| Chưa có quét lỗ hổng dependency, fuzz hẹp, không TSan | P2 | R-09, R-11 |
| TLS client chỉ Windows/JS; chưa HTTP/WebSocket/UDP (giai đoạn 7–8) | P2 | R-10 |
| Lỗi nhỏ, tài liệu lệch, cấu hình CI | P3 | R-12..R-16 |

## Rủi ro lớn nhất

1. **Chất lượng Linux không được giám sát**: mọi mốc hướng tới server (giai đoạn 7–8) nhắm Linux x64, nhưng Linux hiện có 3 lỗi chặn và không có CI tự động.
2. **Rò rỉ theo thread** sẽ thành vấn đề thật với server tạo thread liên tục (INFERRED, chưa đo tốc độ rò).
3. **Hợp đồng "panic có kiểm soát khi tràn ngăn xếp"** không giữ trên Linux.
4. **Phụ thuộc một khóa ký và quy trình phát hành thủ công**; chưa có tag, CHANGELOG.
5. Tuyên bố hỗ trợ đa nền tảng rộng hơn những gì đã chạy thật.

## Khuyến nghị

1. Làm PR 1–4 của `PHASE_1_PLAN.md` trước mọi tính năng mới (khôi phục tín hiệu Linux và cổng kiểm tra).
2. Giữ Linux x64 như nền bắt buộc: không merge khi chưa có bằng chứng Linux (CI hoặc WSL).
3. Đưa vòng ASan Linux vào repo như một script và vào CI.
4. Sửa tài liệu cho khớp thực tế (số đo, lệnh ẩn, "CI xanh").
5. Chỉ bắt đầu giai đoạn 7/8 sau khi `std.net` Linux có epoll và TLS POSIX có kế hoạch.

## Giới hạn của đợt audit này

NOT_VERIFIED: macOS, Linux arm64 chạy thật, Windows arm64, wasi runtime thật, CPython 3.8–3.13, GUI raylib; `dg add/update/self-update` trên mạng thật; dependency vulnerability (không có `cargo-audit`); fuzz, TSan, Miri; hành vi trên Linux gốc ngoài WSL2 (đặc biệt R-02). Lần chạy CI thật trên GitHub chưa thực hiện. Hai lỗi Linux (`R-02` nguyên nhân, `R-01` mức độ rò thực tế) mới ở mức giả thuyết/suy luận về nguyên nhân gốc.

## Đủ điều kiện bắt đầu sửa chưa?

**Có.** Baseline đã tái lập được (lệnh, log gốc, số liệu trong `BASELINE.md` và `logs/`), các lỗi P1 có cách tái hiện cụ thể và tiêu chí xác nhận, và có kế hoạch PR theo thứ tự trong `PHASE_1_PLAN.md`.
