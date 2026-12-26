# Kế hoạch sửa

| Thứ tự | Việc | Finding | Mức | Phụ thuộc | Test chứng minh | Trạng thái |
|---|---|---|---|---|---|---|
| 1 | ASan và TSan cho mọi `tests/panic`, ASan cho `tests/ffi/01` tới `05` | F-04 | P2 | Không | Job `sanitize` | Đã làm |
| 2 | Vòng lặp sự kiện luôn được quay lại sau 5 ms | F-06 | P2 | 1 (đổi runtime C) | `tests/run/c18_busy_reader` | Đã làm |
| 3 | `dg verify` không báo đã chứng minh khi không kiểm gì; nêu điều không kiểm; schema, mã lý do; module không có `main` | F-02 | P2 | Không | `tests/verify/nothing_to_check`, `recursion_proven`, `unsupported`, `module_proven` | Đã làm |
| 4 | Kiểm IR sau tối ưu ở mọi bản release | F-08 | P2 | Không | Mọi ca release của `tests/run_all.sh` | Đã làm |
| 5 | `std.html`: dựng HTML theo ngữ cảnh | F-03 | P2 | Không | `tests/run/c21_html`, `tests/panic/html_*` | Đã làm |
| 6 | `dg check --json`, `dg symbols --json` | Giao diện cho AI | P2 | Không | `crates/dg/tests/cli.rs` | Đã làm |
| 7 | AI Harness chạy code với test ẩn, tự kiểm bộ chấm trong CI | F-05 | P2 | Không | `run_eval.py --self-test` | Đã làm; chưa đo model nào |
| 8 | Số thực trên JavaScript | F-07 | P3 | Không | `tests/run/c19_float_ties` | Đã làm |
| 9 | `read` với `max` dưới 4 | F-01 | P3 | Không | `tests/run/c20_short_reads`, `net_tls` | Đã làm |
| 10 | Trần dung lượng khi tải và giải nén | F-09 | P3 | Không | `extract_refuses_escapes` (phần giải nén) | Đã làm |

Mỗi việc là một commit riêng, lùi lại được độc lập bằng `git revert`.

Hai thay đổi người dùng nhìn thấy: `dg verify` nay exit 1 khi file không có gì để chứng minh, và `read(1)` có thể trả một ký tự dài tới 4 byte thay vì cắt đôi nó. Không đổi cú pháp hay ngữ nghĩa của ngôn ngữ.

Không làm trong đợt này: viết lại frontend, đổi IR, ký từng gói, chạy registry server. Xem `ARCHITECTURE-REVIEW.md`.

## Lộ trình bản kế tiếp

### 1. Độ tin cậy trước
- **Mục tiêu:** mọi khác biệt giữa bốn backend bị phát hiện tự động.
- **File:** `fuzz/`, `scripts/fuzz_local.sh`, `crates/dg/tests/common/backends.rs`.
- **Phụ thuộc:** không.
- **Hoàn thành khi:** bộ sinh chương trình chạy mỗi PR và 1 giờ mỗi đêm.
- **Test chứng minh:** cài lại lỗi F-07 thì bộ fuzz tìm ra.

### 2. An toàn bộ nhớ và runtime
- **Mục tiêu:** có lớp kiểm thứ hai, độc lập với frontend, cho quyền sở hữu.
- **File:** `crates/dg-ir/src/validate.rs`, `crates/dg-ir/src/asynclower.rs`.
- **Phụ thuộc:** không.
- **Hoàn thành khi:** đọc hoặc giải phóng một biến đã chuyển đi làm `validate` báo lỗi, và mọi chương trình trong `tests/` vẫn qua.
- **Test chứng minh:** IR viết tay có giải phóng hai lần bị từ chối.

### 3. Kiến trúc compiler
- **Mục tiêu:** `check.rs` tách được từng phần mà không đổi hành vi.
- **File:** `crates/dg-front/src/check.rs`, `borrowck.rs`, `resolve.rs`.
- **Phụ thuộc:** mục 1 làm lưới an toàn.
- **Hoàn thành khi:** `resolve` và `lower` không còn gọi `borrowck`; `Cx` còn dưới 35 field.
- **Test chứng minh:** IR sinh ra cho toàn bộ `tests/` giống từng byte trước và sau.

### 4. Kiểm chứng hình thức
- **Mục tiêu:** chứng minh được cả tính kết thúc của đệ quy và vòng lặp.
- **File:** `crates/dg-verify`, `crates/dg-parse` (cú pháp `decreases`).
- **Phụ thuộc:** thêm cú pháp, nên cần chủ dự án duyệt thiết kế trước.
- **Hoàn thành khi:** hàm có `decreases` đúng thì mất ghi chú "không kiểm được là nó dừng".
- **Test chứng minh:** hàm `endless` trong `tests/verify/recursion_proven.dg` bị bác bỏ.

### 5. Tương thích giữa backend
- **Mục tiêu:** một bảng trong đặc tả nói rõ điều gì giống nhau và điều gì được phép khác (độ sâu đệ quy, vết gọi hàm).
- **File:** `docs/Dungeon-dac-ta-va-yeu-cau.md`, `tests/run_all.sh`.
- **Phụ thuộc:** mục 1.
- **Hoàn thành khi:** mỗi dòng của bảng có một test.
- **Test chứng minh:** stderr của mọi `tests/panic` được so giữa bốn backend, trừ các khác biệt đã ghi.

### 6. Giao diện cho AI
- **Mục tiêu:** agent sửa lỗi mà không phải đọc chữ tự do.
- **File:** `crates/dg-ast/src/lib.rs` (`Diag`), `crates/dg/src/inspect.rs`, `crates/dg/src/lsp/nav.rs`.
- **Phụ thuộc:** mỗi loại lỗi cần một mã cố định.
- **Hoàn thành khi:** có `code` trong `dg check --json`, có `dg explain <mã>` và `dg references`.
- **Test chứng minh:** test liệt kê mọi mã và đòi mỗi mã có phần giải thích cùng một ca trong `tests/fail`.
