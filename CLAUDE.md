# Dungeon (`dg`): quy tắc cho Claude

## Yêu cầu tối thượng

**Nhanh và an toàn như Rust.** Đây là triết lý cao nhất của dự án; mọi quyết định thiết kế và mọi thay đổi code phải theo nó.

- **Không chấp nhận bất cứ thứ gì làm phần mềm dễ mắc lỗi bộ nhớ**: use-after-free, double free, con trỏ treo, đọc/ghi ngoài biên,
  dùng bộ nhớ chưa khởi tạo, data race, tràn số âm thầm, con trỏ null bị dereference.
- Code ngoài `unsafe:` **không được có hành vi không xác định** (đặc tả S1). Mọi thứ có thể vi phạm điều đó (con trỏ từ C, con trỏ hàm
  từ C, union, varargs, hàm C) chỉ được dùng trong `unsafe:`, và hàm chứa `unsafe:` phải được đánh dấu `@safe` có chủ đích (S7, S8).
- Khi phải chọn giữa tiện lợi và an toàn bộ nhớ: **chọn an toàn**. Khi một thiết kế "dễ dùng" mở ra đường tới lỗi bộ nhớ ngoài
  `unsafe:` thì **không làm**, kể cả khi người dùng ngôn ngữ phải viết dài hơn. Nếu không chắc một thay đổi có giữ được S1 không, coi như
  không, và hỏi người dùng trước khi làm.
- **Nhanh cũng là yêu cầu tối thượng**: không đánh đổi hiệu năng một cách không cần thiết. An toàn phải đạt bằng kiểm tra lúc biên dịch
  hoặc kiểm tra rẻ (kiểm tràn, kiểm biên) như Rust. Số đo hiện hành ở `bench/` và `TIEN-DO.md` (dòng N5).
- Quy ước kèm theo: không cú pháp lifetime (F5), `inout`/`owned` thay cho tham chiếu, tràn số và vượt biên **panic** ở cả debug lẫn
  release, không `null`/exception trong code an toàn (`Option`/`Result`).

### Áp dụng

- Tính năng mới đụng tới con trỏ, FFI, thread, bộ nhớ: viết trong đầu bài toán "ngoài `unsafe:` có thể gây UB không?" trước khi code, và
  ghi câu trả lời vào `DESIGN.md`. Phải có test `tests/fail/` chứng minh thao tác nguy hiểm bị chặn ngoài `unsafe:`.
- Mỗi thay đổi runtime C (`crates/dg-cgen/runtime/dg_rt.h`) phải qua ASan+UBSan+LSan (`scripts/check_asan.sh`) và TSan
  (`scripts/check_tsan.sh`) trong job `sanitize` và `sanitize-tls` của CI trước khi gộp; tại máy chạy `scripts/check_sanitize.sh` (UBSan).
- Crate Rust: `#![forbid(unsafe_code)]` trừ `crates/dg/src/toolchain.rs` (cần `unsafe` cho Win32). Không thêm `unsafe` Rust ở nơi khác.
- Quyết định đã có theo tinh thần này: con trỏ C `ptr[T]` chỉ dereference trong `unsafe:`; `cfn(..)` (con trỏ hàm C) chỉ **gọi** trong
  `unsafe:`; đọc field union trong `unsafe:`; closure thoát ra ngoài chỉ bắt theo giá trị.
- Nếu một yêu cầu của người dùng mâu thuẫn với điều này, nói rõ mâu thuẫn và đề xuất cách khác thay vì làm theo âm thầm.

## Làm việc trong repo

- Ngôn ngữ trả lời và tài liệu: tiếng Việt. Thông báo lỗi của compiler cũng bằng tiếng Việt.
- **Tại máy: kiểm nhanh bằng `make verify` (`scripts/verify_all.sh`)**, khoảng một phút: fmt, clippy, `cargo audit` và `tests/run_all.sh` (mọi chương trình
  test trên debug, release, JS, FFI, panic, lỗi biên dịch), rồi in danh sách mọi thứ **chưa kiểm**. Nó phải exit 0 trước khi push.
  Nó bỏ stage mà các file đã sửa so với `origin/main` không ảnh hưởng tới; `bash scripts/verify_all.sh --all` chạy mọi stage.
- **Kiểm đầy đủ là việc của CI GitHub**: `cargo test`, Linux, sanitizer, QEMU, fuzz, tái lập. Không chạy cả `cargo test --workspace` tại máy; sửa file test Rust
  nào hoặc phần nó kiểm thì chạy riêng file đó (`cargo test -p <crate> --test <file>`). `make verify-full` chạy hết tại máy khi người dùng yêu cầu.
- **CI chỉ chạy job mà file đã sửa ảnh hưởng tới**; quy tắc ở `scripts/ci_scope.py`. File không khớp quy tắc nào thì chạy tất cả. Thêm test hay script đọc
  một file ngoài nhóm của nó thì sửa quy tắc trong cùng PR. Trên `main` chỉ chạy job mà PR chưa xanh trên đúng mã đó.
- Chỉ nói "xong, đã kiểm hết" khi `make verify` exit 0 **và** mọi job CI được chọn cho đúng commit đó đều xanh; nếu không thì báo đúng phần chưa kiểm.
- **Trước khi phát hành phải có một lượt CI đầy đủ xanh cho đúng commit phát hành.** PR đổi số phiên bản chạy tất cả vì có sửa `Cargo.toml`; ngoài ra CI chạy
  đầy đủ mỗi tuần, và chạy tay bằng `gh workflow run ci.yml` và `gh workflow run platforms.yml`.
- **Test không được tự bỏ qua trong im lặng**: thiếu công cụ thì in `SKIPPED: ...` (dùng `crates/dg/tests/common/tools.rs`). CI chạy test qua `scripts/no_skips.sh`; dòng bỏ qua
  không có trong `scripts/skips.sh` làm job đỏ. Chỉ thêm luật vào đó khi có job khác chạy đúng phần đó hoặc nó không áp dụng, và ghi lý do.
- Lỗi mà chỉ test Rust bắt được thì thêm một ca trong `tests/run` (nếu biểu diễn được bằng chương trình Dungeon) để kiểm nhanh cũng bắt được.
- **Tại máy chỉ kiểm Windows; Linux chỉ kiểm trên CI GitHub** (test, QEMU, ASan/UBSan/LSan, TSan, fuzz). Không bật WSL khi người dùng
  chưa yêu cầu (`verify_all.sh --linux`, `DG_TEST_WSL=1`). Chưa có CI xanh cho đúng commit đó thì nói rõ "Linux chưa kiểm".
- Sau khi sửa `dg_rt.h` hoặc `crates/dg-front/std/*.dg` phải `cargo build -p dg` trước khi chạy `dg emit-c` (chúng được nhúng).
- Dọn build: `make clean` (giữ dependency để build lũy tiến, cả Windows lẫn WSL), `make distclean` (xóa hết).
- Không push, gắn tag hay phát hành khi người dùng chưa yêu cầu. Tài liệu trạng thái: `TIEN-DO.md`, audit: `docs/audit/`,
  thiết kế: `DESIGN.md`, đặc tả: `docs/Dungeon-dac-ta-va-yeu-cau.md`.
