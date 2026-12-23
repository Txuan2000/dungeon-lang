# Đóng góp

## Trước khi mở PR
1. `cargo fmt --all --check` và `cargo clippy --workspace --all-targets -- -D warnings` sạch.
2. `cargo test --workspace` và `bash tests/run_all.sh target/debug/dng` xanh. Test tự bỏ qua in dòng `SKIPPED:`
   (`cargo test -- --nocapture 2>&1 | grep -c SKIPPED`): ghi số bị bỏ qua và lý do vào mô tả PR.
3. Windows: `bash scripts/check_sanitize.sh target/debug/dng` (UBSan). Đổi runtime POSIX (`dng_rt.h`): chạy thêm trên
   Linux (WSL hoặc CI), kèm vòng ASan.
4. Lỗi sửa kèm test tái hiện được lỗi trước khi sửa; không nới lỏng test cũ hay đổi `.out` cho "qua".

## Quy ước
- Linux x64 là nền bắt buộc: không merge thay đổi runtime/IR khi chưa có bằng chứng Linux.
- CI GitHub chạy trên mỗi PR và mỗi lần push vào `main`; chạy tay cho nhánh khác: `gh workflow run ci.yml --ref <nhánh>`.
- Mã `unsafe` Rust chỉ ở `crates/dng/src/toolchain.rs`; các crate khác có `#![forbid(unsafe_code)]`.
- Thông báo lỗi bằng tiếng Việt, kèm vị trí. Thay đổi cú pháp/std phải cập nhật `docs/Dungeon-dac-ta-va-yeu-cau.md`.
- Phát hành: `npm/publish.sh` (xem `TIEN-DO.md` mục Phát hành npm); cập nhật `CHANGELOG.md` và gắn tag `vX.Y.Z`.
