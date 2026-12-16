# CI_RELEASE_AUDIT

Truy cập GitHub qua `gh` (chỉ đọc): `gh run list`, `gh run view`, `npm view`, `git ls-remote --tags`. Log: `logs/13_ci_release_status.log`.

## 1. GitHub Actions

| Mục | Kết quả | Nhãn |
|---|---|---|
| Workflow | Duy nhất `.github/workflows/ci.yml` | VERIFIED (`ls .github/workflows`) |
| Trigger | `workflow_dispatch` **duy nhất**; chú thích: "Manual only for now (Actions minutes used up, 2026-12-07)" | CODE_INSPECTED |
| `concurrency` | Hủy run cũ cùng ref | CODE_INSPECTED |
| Ma trận | Linux (ubuntu-latest) test + `cross` + `scratch` + `repro-linux` + `fuzz` + `sanitize`; Windows (windows-latest) chia 4 phần (`dng-unit`, `dng-integration`, `other-crates`, `run_all`) + `repro-windows`; `repro-compare` (`continue-on-error: true`); `lint` (`fmt`, `clippy -D warnings`, `check_host_access.sh`) | CODE_INSPECTED |
| Không có | macOS; job release; job `cargo audit`; job Linux arm64 chạy bộ test (chỉ `cross` build + QEMU 1 chương trình) | CODE_INSPECTED |
| `permissions` | Không đặt (R-15) | CODE_INSPECTED |
| Ghim action | Theo tag/nhánh, không SHA | CODE_INSPECTED |

### Lịch sử chạy gần nhất

Tất cả lần chạy hiển thị đều ngày **2026-12-06**, không có lần nào sau đó (VERIFIED, `gh run list -L 8`).

| Run | Nhánh | Kết quả |
|---|---|---|
| 47713581422 | `wip/pkg` | failure |
| **47713137118** | **`main`** | **failure** — job hỏng: `test-windows (run_all)`; `repro-windows`, `repro-compare` bị bỏ qua; các job còn lại (lint, test-linux, test-windows ×3, repro-linux, scratch, fuzz, cross, sanitize) success |
| 47711825545 | `main` | cancelled |
| 47711380448 | `wip/async` | failure |
| 47705988776 | `main` | failure |
| 47705969333 | `wip/pyleak` | success (lần xanh gần nhất; đủ job kể cả `repro-compare`) |

Hệ quả:
- Không có CI nào phủ các commit từ 07/12 trở đi (kể cả `3ceb932`, `cecc363`, `5e8fa06` gây R-01..R-05, và PR #2 vừa merge).
- `TIEN-DO.md` viết "CI … đã xanh toàn bộ (06/12/2026)": **không đúng** với run mới nhất trên `main`. Chưa rõ vì sao `run_all` trên Windows CI hỏng (không đọc log job). Tôi không chạy lại CI (cần phút Actions và ghi vào repo).
- Trong CI, job `test-linux` đã **đạt** ngày 06/12 — tức hồi quy R-03 xuất hiện sau đó (07/12) — INFERRED từ ngày commit.

## 2. Phiên bản và đóng gói npm

| Mục | Kết quả | Nhãn |
|---|---|---|
| Phiên bản workspace | `0.1.0-alpha.2` (`Cargo.toml`) | VERIFIED |
| `npm/dng`, `npm/dng-win32-x64`, `npm/dng-linux-x64` | cùng `0.1.0-alpha.2`; `optionalDependencies` trùng | VERIFIED (`grep`) |
| `pack.sh` kiểm: version ba gói khớp `Cargo.toml`; từ chối ký nếu `release.rs` vẫn nhúng khóa TEST; ký rồi tự `verify` bằng khóa nhúng; sinh `SHA256SUMS` | Có | CODE_INSPECTED (`npm/pack.sh:5-44`) |
| npm registry | `@dungeon2k/dng` `latest = 0.1.0-alpha.2` | VERIFIED (`npm view`) |
| Git tag | **Không có** tag nào trên remote | VERIFIED (`git ls-remote --tags origin` rỗng) |
| Tiện ích VS Code | `editors/vscode/package.json` = `0.2.0`; README hướng dẫn cài `dungeon-lang-0.1.0.vsix` | VERIFIED (lệch) |
| CHANGELOG | Không có | VERIFIED |

## 3. Phát hành và phân phối

- Quy trình: `npm/publish.sh` (cục bộ, đọc `NPM_TOKEN` từ `npm/.env` không được theo dõi bởi git, hỗ trợ OTP 2FA) → `pack.sh` → `npm publish --tag latest` theo thứ tự gói nền tảng rồi gói chính. Không có workflow tự động; không có tag; không ghi nhận build provenance (CODE_INSPECTED).
- Cài một lệnh: `scripts/install.sh`, `scripts/install.ps1` — kiểm `dist.integrity` (sha512) + `SHA256SUMS`, chạy `dng toolchain verify` (chỉ chống hỏng file, **không** xác thực chữ ký đầy đủ, theo README). Test `installers.rs` 8 đạt (Windows).
- Tự cập nhật: `dng self-update` kiểm sha512 và chữ ký Ed25519 bằng khóa công khai nhúng trong binary (`release.rs:20`); logic thuần có unit test; **đường mạng và thay binary chưa được kiểm tự động** (CODE_INSPECTED, không chạy).
- Khóa ký: một bản duy nhất ở `%USERPROFILE%\.dng-release-key\`; người dùng báo đã sao lưu ngoại tuyến (không kiểm được). Mất khóa = không thể phát hành bản cập nhật cho người đã cài.
- Binary đóng gói: cả hai gói nền tảng chỉ gồm Windows x64 và Linux x64 (musl tĩnh, build trong WSL).

## 4. Tái lập phát hành

- Cùng commit, cùng target: tái lập bit-by-bit được chứng minh cho 126 chương trình, hai host (xem `CROSS_PLATFORM_AUDIT.md`). **Chưa kiểm** tính tái lập của chính binary `dng` (Rust) và của gói npm.
- `repro-compare` trong CI không chặn merge (`continue-on-error`).

## 5. Khuyến nghị (đưa vào `PHASE_1_PLAN.md`)

1. Chạy lại toàn bộ CI một lần (hoặc tương đương trên máy có Windows + WSL) sau khi sửa R-01..R-03 và ghi lại kết quả.
2. Gắn tag đúng commit đã phát hành `0.1.0-alpha.2` (không đoán được commit; cần người phát hành xác nhận) và thêm `CHANGELOG`.
3. Thêm `permissions: contents: read`, ghim action theo SHA, thêm job `cargo audit`.
4. Sửa README: tên tệp vsix khớp phiên bản tiện ích, ghi số đo hiện tại.
5. Cân nhắc workflow release tự động có ký bằng khóa trong secret hoặc ký ngoại tuyến; ghi quy trình khôi phục khóa.
