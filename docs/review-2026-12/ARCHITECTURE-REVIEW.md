# Kiến trúc: hiện trạng và đề xuất

Ba nhãn dùng trong tài liệu này: **đang có** (đọc từ mã nguồn hoặc chạy thử), **đã làm** (trong đợt này), **đề xuất** (chưa làm).

## A. Frontend

**Đang có.** Thứ tự trong `run_pipeline` (`crates/dg-front/src/lib.rs`): parse và nạp module → `resolve::collect` dựng `Globals` → kiểm từng hàm generic → danh sách việc đơn hình hóa → hạ xuống IR.

- `check.rs` dài 6983 dòng. `struct Cx` có 47 field; suy luận kiểu, trait, mượn và chuyển quyền sở hữu, `@no_panic`, `Send` và tạo bản generic đều chạy trong đó.
- `borrowck.rs` không phải một pha riêng: nó là các hàm phụ đọc field của `Cx`. `resolve.rs` và `lower.rs` gọi ngược vào `borrowck::children`.
- `Globals` có ba `RefCell` (`self_ty`, `alias`, `refs`), tức trạng thái ẩn dùng chung giữa các pha.
- LSP phân tích lại cả project ở mỗi yêu cầu; chỉ chỉ mục điều hướng có cache.

Đây là rủi ro bảo trì, không phải lỗi. Không đề xuất viết lại.

**Đề xuất**, mỗi bước một PR không đổi hành vi, bộ test hiện có là lưới an toàn:

1. Chuyển `children` và `expr_text` ra module `ast_walk`, để `resolve` và `lower` không phụ thuộc `borrowck`.
2. Gom khoảng 12 danh sách kiểm sau của `Cx` (`deferred`, `lits`, `matches`, `sends`, ...) vào `struct Pending` có một hàm `finish()`.
3. Thay ba `RefCell` bằng tham số truyền rõ ràng.

## B. Bất biến của IR

| Bất biến | Được kiểm ở đâu |
|---|---|
| Kiểu, vị trí, tham số builtin | `dg_ir::validate` |
| Không bỏ rơi giá trị có tài nguyên ở `Eval`, không `Drop` struct C | `dg_ir::validate` |
| `break` ngoài vòng lặp, hợp đồng đã được trải ra | `dg_ir::validate` |
| Chữ ký `c_abi`, con trỏ hàm C | `dg_ir::validate` (chỉ kiểu) |
| Tràn số, vượt biên | Từng backend; so chéo bằng test |
| IR sau tối ưu | **Đã làm:** `validate` chạy lại sau `dg_opt::optimize` ở mọi bản release |
| Mỗi giá trị được giải phóng đúng một lần, không dùng sau khi chuyển | **Không kiểm trong IR.** Frontend bảo đảm; ASan, LSan và `DG_ALLOC_CHECK` kiểm lúc chạy trên bộ test |
| Tham chiếu không sống lâu hơn chủ | **Không kiểm trong IR.** Frontend bảo đảm |
| Hủy `async`, panic lan truyền | **Không kiểm trong IR.** Có test chạy, nay chạy cả dưới ASan |

**Đề xuất:** một phép kiểm sở hữu một chiều trên IR: đọc hoặc `Drop` một biến đã chuyển đi mà chưa gán lại là lỗi. Chạy ở bản debug của compiler và trong bộ test, để không làm chậm người dùng.

## C. Các backend

**Đang có.** `tests/run_all.sh` so debug, release và JavaScript với kết quả mong đợi; `clif_diff.rs` và `llvm_diff.rs` so Cranelift và LLVM với C trên mọi `tests/run` và `tests/panic`, cả stderr và mã thoát.

Khoảng 45 chương trình nhỏ (tràn số mọi cỡ, `MIN / -1`, dịch bit, chia âm, số trên 2^53, `nan`, `-0.0`, thứ tự `dict`, sắp xếp, panic) cho kết quả giống nhau trên bốn cách chạy. Hai khác biệt:

1. Số thực trên JavaScript lệch chữ số cuối. **Đã làm:** sửa, và so 119 995 số ngẫu nhiên với cách in của C: 0 khác biệt (mã cũ lệch 898).
2. Đệ quy sâu: `f(20000)` chạy được trên bản native, còn trên JavaScript thì panic tràn ngăn xếp vì ngăn xếp mặc định của Node nhỏ hơn. Panic rõ ràng, không sai kết quả. Giữ nguyên, ghi vào tài liệu ngôn ngữ.

**Đề xuất:** fuzz so chéo sinh chương trình nhỏ hợp lệ rồi so bốn backend. **Đã làm (27/12/2026):** `scripts/fuzz_backends.py`, nay chạy trong CI (job `backends`).

## D. Gói thư viện

**Đang có.** Registry là một chỉ mục tĩnh trên GitHub, không có máy chủ. `dg.lock` ghi URL và sha256; hash được kiểm trước khi giải nén. `dg publish` chỉ kiểm và đóng gói, không tải lên. `dg audit` tra cảnh báo bảo mật.

**Giới hạn:** gói không có chữ ký; phụ thuộc git hoặc URL không ghi sha256 thì tin lần tải đầu (có cảnh báo). **Đã làm:** trần 1 GiB khi tải, 4 GiB khi giải nén.

**Đề xuất:** từ chối phụ thuộc thiếu sha256 khi có `--locked`; ký chỉ mục trước, ký từng gói sau.

## Giao diện cho AI

| Lệnh | Trạng thái |
|---|---|
| `dg verify --json` | Đang có; **đã làm** thêm `schema`, `not_checked`, `recursive`, `unsupported_code` |
| `dg check --json` | **Đã làm** (thay cho `dg diagnostics --json`: cùng một việc, không thêm lệnh mới) |
| `dg symbols <file> --json` | **Đã làm**, đúng dạng `DocumentSymbol` của LSP |
| `dg references`, `dg type` | Đề xuất: dùng lại `nav::references` và phần hover của LSP |
| `dg explain <mã>` | Đề xuất; cần mã cố định cho từng loại lỗi trước, `Diag` hiện chưa có |
| `dg ast --json`, `dg ir --json` | Chưa nên làm: sẽ đóng băng cấu trúc nội bộ còn thay đổi, và chưa có ai cần |

`schema` chỉ tăng khi một trường đổi nghĩa hoặc mất đi; thêm trường mới thì giữ nguyên.
