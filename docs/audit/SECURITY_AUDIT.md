# SECURITY_AUDIT

> Báo cáo ngày 15/12/2026, giữ nguyên làm hồ sơ. Các phát hiện R-xx và S-xx đã sửa tới đâu: xem "Cập nhật trạng thái" trong `RISK_REGISTER.md`.

Phạm vi: toolchain `dg`, runtime C/JS, chuỗi cung ứng, phát hành. Mức: Critical / High / Medium / Low / Informational. **Không có phát hiện Critical hoặc High.** Không có công cụ quét lỗ hổng dependency (`cargo-audit`, `cargo-deny`) nên phần đó là NOT_VERIFIED. Không có lệnh nào tải hoặc thực thi mã ngoài đã được chạy.

## 1. Phát hiện

| ID | Mức | Tiêu đề | Nhãn | Chi tiết |
|---|---|---|---|---|
| S-01 | **Medium** | Rò rỉ bộ nhớ 64 KiB mỗi thread trên POSIX (runtime) | VERIFIED + CODE_INSPECTED | = R-01. Khả năng thành DoS (cạn bộ nhớ) với server tạo/hủy thread liên tục; chưa đo tốc độ rò thực tế trên chương trình dài hạn → mức Medium, không High |
| S-02 | **Medium** | Tràn ngăn xếp thread chính trên Linux chết bằng SIGSEGV thay vì panic có kiểm soát | VERIFIED (FAILED) | = R-02. Không thấy ghi/đọc ngoài biên; hợp đồng "panic + exit 101" không giữ |
| S-03 | **Low** | LSP offline không kiểm băm cây gói `git` đã cache | CODE_INSPECTED | = R-12 (`pkg.rs:214-224` so với `:309`) |
| S-04 | **Low** | CI không đặt `permissions`; action ghim theo tag | CODE_INSPECTED | = R-15; khối `permissions:` vắng trong `ci.yml`; `actions/checkout@v5`, `dtolnay/rust-toolchain@stable`, `Swatinem/rust-cache@v2`, `actions/cache@v5`, `actions/upload-artifact@v6` |
| S-05 | **Low** | Panic nội bộ (Rust) khi pipe đóng | VERIFIED | = R-13; chỉ DoS cục bộ lên chính tiến trình `dg` |
| S-06 | **Low** | Khóa ký phát hành chỉ có một bản, phát hành thủ công | CODE_INSPECTED + lời người dùng | Người dùng báo đã sao lưu ngoại tuyến (không kiểm được). Public key nhúng ở `release.rs:20` |
| S-07 | **Low** | Không quét lỗ hổng dependency | NOT_VERIFIED | = R-09 |
| S-08 | **Informational** | `crates/dg/tests/fixtures/dng-release.key` được git theo dõi | VERIFIED | Là `TEST_SEED` (`release.rs:215`, 32 byte), băm khác khóa thật ở `%USERPROFILE%\.dng-release-key\`; không phải khóa phát hành. Nên đổi tên (`test-seed.key`) để không gây báo động giả cho công cụ quét bí mật |
| S-09 | **Informational** | `unsafe` Rust chỉ ở `toolchain.rs` (Windows Job Object) | CODE_INSPECTED | = R-16 |
| S-10 | **Informational** | Chuỗi cung ứng lõi gọn: crate lõi không có dependency ngoài | CODE_INSPECTED | Cranelift/object ghim phiên bản chính xác (`=`) |

## 2. Các kiểm soát đã xem xét và đạt (CODE_INSPECTED, có test tự động liên quan)

| Kiểm soát | Bằng chứng |
|---|---|
| Tải toolchain (zig) qua HTTPS, kiểm SHA-256 ghim sẵn trước khi giải nén; sai hash dừng | `toolchain.rs:35-70` (bảng url+shasum), `download(..., https_only)` `:230`; `README.md` |
| Giải nén `.tar.gz`/`.zip`: từ chối `..`, đường dẫn tuyệt đối, symlink/hardlink/thiết bị | `toolchain.rs:398-445` (`extract`, `safe_rel`, `is_symlink`); test `packages.rs`, `registry.rs` (đã đạt) |
| Gói niêm phong: cây gói băm khi niêm phong, kiểm lại mỗi build, đặt chỉ đọc | `pkg.rs:99-130` (`seal`, `verify`, `MARKER`); test `git_archive_is_verified_sealed_and_cached` |
| `self-update`: `dist.integrity` sha512 → chữ ký Ed25519 thô 64 byte với khóa công khai biên dịch sẵn, rồi mới thay binary; chỉ tải qua https | `release.rs:88-150` (`check_integrity`, `verify_with`, `open_package`); unit test (đạt); README mô tả |
| Registry / advisory fetch chỉ https (ngoại lệ loopback) | `toolchain.rs:298-309` |
| Chống thực thi không kiểm soát trong LSP: `dg lsp` không tải, không chạy script (S15) | `lsp.rs:324-331` (`offline_packages`) |
| Script build chạy trong sandbox quyền (`[permissions]`, giới hạn thời gian/bộ nhớ, Job Object Windows) | `script.rs`; test `script.rs`, `s11_limits.rs` (đạt) |
| Tiến trình con không qua shell, từ chối `.bat`/`.cmd` trên Windows | `std.process`; `std_process.rs` (đạt) |
| Hardening đầu ra: PIE/RELRO/NX/stack protector, HIGH_ENTROPY_VA/NX_COMPAT cho PE | `dg-link` `harden.rs` (8 test), `pe_link_diff` |
| `scripts/check_host_access.sh` (quét mẫu `Command::new`, `env::var`, `ureq`, `TcpStream` trong mã) | exit 0 (`11_check_host_access.log`) |
| Quét bí mật cứng trong `crates`, `scripts`, `npm` (`api_key|secret|token|password = "…"`) | 0 kết quả (ngoài test) |
| Tệp nhạy cảm ngoài git: `.gitignore` có `npm/.env`, `npm/.npmrc`, `*.vsix`, `target/` | `.gitignore`; chỉ `npm/.env.example` được theo dõi |
| Kiểm tràn số, kiểm biên, ép kiểu có kiểm tra ở cả debug lẫn release | `tests/panic/` 45 ca; `docs/AN-TOAN-BO-NHO.md` (28 ca bị từ chối lúc biên dịch, 6 lỗ hổng đã sửa) |
| Lỗ hổng bộ nhớ đã biết (`tests/msafety/known_holes`) | thư mục chỉ có script chạy, **không còn chương trình lỗ hổng nào** (không có `*.dg`); `14_known_holes.log` |

## 3. Không kiểm được trong audit này

- Lỗ hổng trong dependency (không có `cargo-audit`; không tự cài).
- Xác thực chữ ký đầu cuối trên artifact đã phát hành trên npm (không tải về).
- Tính an toàn của `dg add`, `dg update`, `dg self-update` trên mạng thật (không chạy).
- Command injection qua `[build] script` hoặc `[c-deps]` với dữ liệu thù địch: chỉ đọc mã, không dựng đầu vào độc.
- Fuzz, TSan, Miri (R-11).
- HashDoS: seed hash cố định đã được ghi nhận là nợ trong `TIEN-DO.md`; không kiểm lại.
- Tương tác của sandbox script với macOS (`TIEN-DO.md`: không giới hạn bộ nhớ trên macOS).

## 4. Hướng xử lý (theo thứ tự)

1. S-01, S-02 (R-01, R-02): sửa trong runtime, thêm test ASan và test panic trên Linux vào cổng CI.
2. S-04: `permissions: contents: read`; ghim action theo SHA.
3. S-07: chạy `cargo audit` (cài ở môi trường cô lập) và ghi kết quả vào BASELINE.
4. S-03: gọi `verify` ở nhánh offline cho dependency git.
5. S-08: đổi tên fixture khóa thử.
6. S-06: ghi quy trình khôi phục khóa; cân nhắc khóa phụ có thể thu hồi.
