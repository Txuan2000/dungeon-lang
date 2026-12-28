# Kế hoạch khắc phục

**Trạng thái (28/12/2026):** đợt 1, đợt 2 và PERF-01 đã gộp vào `main` và phát hành trong bản 0.1.4.

Mỗi nhóm lỗi một commit. Không đổi API công khai, không thêm `unsafe`, không chạm runtime C.

## Đợt 1 — Đã sửa, đã gộp

Mỗi dòng hoàn tác được độc lập.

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

**Cần để ý khi nâng cấp**
- `dg.lock` bị sửa tay với `sha256` sai dạng sẽ báo lỗi.
- Trên WASM và JS, `remove_all` cũng từ chối tên chỉ gồm dấu chấm và dấu cách, kể cả khi chạy trên Linux.
- Kiểu dùng làm tham số generic có hơn 100 thành phần bị từ chối.

## Đợt 2 — Quyết định

| Mã | Câu hỏi | Quyết định |
|---|---|---|
| COR-03 | Khi `main` xong, task đang sẵn sàng có được chạy nốt không? | Có, chạy tới điểm treo kế tiếp; task đợi kênh đã đóng thì bị huỷ thay vì panic |
| SEC-03 | Hạ giới hạn JSON trên JS xuống 256 tầng? | Có; native giữ 512 |
| SEC-03 | Hạ cả `wasm32` xuống 256 tầng? | Có |

## Đợt 3 — Cải thiện

1. PERF-01: chuyển thay vì sao chép ở lần dùng cuối. **Đã làm.**
2. Đưa `fuzz_backends.py` vào CI. **Đã làm:** job `backends`, ba phút mỗi lần với mầm ngẫu nhiên, thêm một giờ mỗi tuần. `webrtc_fuzz.dg` thì `fuzz_local.sh` tự nhận.
3. Mở rộng bộ sinh sang closure cất lại, `Rc`, `async`, thread.
4. Dựng thử hai giả thuyết còn lại: `./.dg-cache` trong repo lạ, và bản cập nhật cũ có chữ ký thật. **Đã làm:** đều là lỗi thật, đã sửa (SEC-04, SEC-05).
5. Đọc phần chưa ai đọc: huỷ khung `async` trong `dg-cgen`, phần ghép Python.
