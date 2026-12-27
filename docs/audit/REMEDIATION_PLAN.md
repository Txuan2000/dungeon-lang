# Kế hoạch khắc phục

Mọi sửa đổi nằm trên nhánh `audit/deep-security`, mỗi nhóm lỗi một commit. Không đổi API công khai, không thêm `unsafe`, không chạm runtime C.

## Đợt 1 — Đã sửa, đề nghị gộp

Mỗi dòng có thể tách thành một commit riêng và hoàn tác độc lập.

| Mã | File | Test |
|---|---|---|
| BLD-01 | `toolchain.rs`, `cdeps.rs` | `c_deps_cases.rs` |
| COR-01 | `lower.rs` | `tests/run/c26_early_return_drops`, `async_cancel.rs` |
| COR-02 | `lib.rs`, `resolve.rs`, `types.rs` | `tests/fail/36_generic_*` |
| SEC-01 | `std/http.dg` | `tests/run/a60_http_files` |
| SEC-02 | `std/fs.dg` | `tests/run/c08_fs_entries` |
| BLD-02, BLD-04 | `cdeps.rs`, `registry.rs`, dữ liệu giả trong `pkg.rs` | test đơn vị |
| BLD-03, BLD-05 | `toolchain.rs` | test đơn vị |
| Bộ kiểm mới | `scripts/fuzz_backends.py`, `tests/fuzz/webrtc_fuzz.dg` | chính nó |

Điều kiện gộp: `make verify` thoát 0 tại máy, rồi CI xanh, nhất là `sanitize` (ASan, LSan, TSan) cho COR-01.

**Cần để ý khi nâng cấp**
- `dg.lock` bị sửa tay với `sha256` sai dạng sẽ báo lỗi.
- Trên WASM và JS, `remove_all` cũng từ chối tên chỉ gồm dấu chấm và dấu cách, kể cả khi chạy trên Linux.
- Kiểu dùng làm tham số generic có hơn 100 thành phần bị từ chối.

## Đợt 2 — Quyết định

| Mã | Câu hỏi | Quyết định |
|---|---|---|
| COR-03 | Khi `main` xong, task đang sẵn sàng có được chạy nốt không? | Có, chạy tới điểm treo kế tiếp; task đợi kênh đã đóng thì bị huỷ thay vì panic |
| SEC-03 | Hạ giới hạn JSON trên JS xuống 256 tầng? | Có; native giữ 512 |
| SEC-03 | Hạ cả `wasm32` xuống 256 tầng? | Chưa quyết định |

## Đợt 3 — Cải thiện

1. PERF-01: chuyển thay vì sao chép ở lần dùng cuối. Đo bằng `bench/run.sh`.
2. Đưa `fuzz_backends.py` vào CI, khoảng 60 giây mỗi lần với mầm ngẫu nhiên. `webrtc_fuzz.dg` thì `fuzz_local.sh` tự nhận.
3. Mở rộng bộ sinh sang closure cất lại, `Rc`, `async`, thread.
4. Dựng thử hai giả thuyết còn lại: `./.dg-cache` trong repo lạ, và bản cập nhật cũ có chữ ký thật.
5. Đọc phần chưa ai đọc: huỷ khung `async` trong `dg-cgen`, phần ghép Python.
