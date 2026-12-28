# Đóng góp

## Trước khi mở PR
1. `make verify` exit 0: fmt, clippy, `cargo audit`, `tests/run_all.sh` và vài kiểm tra nhanh khác. Nó in danh sách mọi thứ chưa kiểm.
2. Sửa file test Rust nào thì chạy riêng file đó (`cargo test -p <crate> --test <file>`); CI chạy các phần còn lại. Test tự
   bỏ qua in dòng `SKIPPED`: ghi lý do vào mô tả PR.
3. Windows: `bash scripts/check_sanitize.sh target/debug/dg` (UBSan). Đổi runtime POSIX (`dg_rt.h`): job `sanitize` và `sanitize-tls` của CI
   (ASan, UBSan, LSan, TSan trên Linux) phải xanh.
4. Lỗi sửa kèm test tái hiện được lỗi trước khi sửa; không nới lỏng test cũ hay đổi `.out` cho "qua".

## Quy ước
- Linux x64 là nền bắt buộc: không merge thay đổi runtime/IR khi chưa có bằng chứng Linux.
- CI GitHub chạy trên mỗi PR, nhưng chỉ những job mà file đã sửa ảnh hưởng tới (`scripts/ci_scope.py`); sau khi gộp, `main` chỉ chạy job mà PR
  chưa xanh. Mỗi tuần có một lượt đầy đủ; chạy tay: `gh workflow run ci.yml --ref <nhánh>` và `gh workflow run platforms.yml --ref <nhánh>`.
- Mã `unsafe` Rust chỉ ở `crates/dg/src/toolchain.rs`; các crate khác có `#![forbid(unsafe_code)]`.
- Thông báo lỗi bằng tiếng Việt, kèm vị trí. Thay đổi cú pháp/std phải cập nhật `docs/Dungeon-dac-ta-va-yeu-cau.md`.
- Phát hành: `npm/publish.sh` (xem `TIEN-DO.md` mục Phát hành npm); cập nhật `CHANGELOG.md` và gắn tag `vX.Y.Z`.
