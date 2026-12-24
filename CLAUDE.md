# Dungeon (`dng`): quy tắc cho Claude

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
- Mỗi thay đổi runtime C (`crates/dng-cgen/runtime/dng_rt.h`) phải qua ASan+UBSan+LSan (`scripts/check_asan.sh`) và TSan
  (`scripts/check_tsan.sh`) trong job `sanitize` của CI trước khi gộp; tại máy chạy `scripts/check_sanitize.sh` (UBSan).
- Crate Rust: `#![forbid(unsafe_code)]` trừ `crates/dng/src/toolchain.rs` (cần `unsafe` cho Win32). Không thêm `unsafe` Rust ở nơi khác.
- Quyết định đã có theo tinh thần này: con trỏ C `ptr[T]` chỉ dereference trong `unsafe:`; `cfn(..)` (con trỏ hàm C) chỉ **gọi** trong
  `unsafe:`; đọc field union trong `unsafe:`; closure thoát ra ngoài chỉ bắt theo giá trị.
- Nếu một yêu cầu của người dùng mâu thuẫn với điều này, nói rõ mâu thuẫn và đề xuất cách khác thay vì làm theo âm thầm.

## Làm việc trong repo

- Ngôn ngữ trả lời và tài liệu: tiếng Việt. Thông báo lỗi của compiler cũng bằng tiếng Việt.
- **Công cụ kiểm chứng đầy đủ: `make verify` (`scripts/verify_all.sh`)**: chạy fmt, clippy, test trên máy này,
  game raylib, `cargo audit`, rồi in danh sách mọi thứ **chưa kiểm** (stage bị bỏ qua hoặc không chạy được)
  và các giới hạn cố hữu (macOS, phần cứng thật, CI GitHub). Chỉ nói "xong, đã kiểm hết" khi nó exit 0; nếu còn UNCHECKED/NOTRUN thì
  báo đúng danh sách đó cho người dùng, không tóm gọn thành "đã kiểm". `--quick` cho vòng lặp nhanh, `--rounds N` chạy lại stage chưa PASS.
- Kiểm tra trước khi nói "xong": `cargo fmt --all --check`, `cargo clippy --workspace --all-targets -- -D warnings`,
  `cargo test --workspace`, `bash tests/run_all.sh target/debug/dng`.
- **Tại máy chỉ kiểm Windows; Linux chỉ kiểm trên CI GitHub** (test, QEMU, ASan/UBSan/LSan, TSan, fuzz). Không bật WSL khi người dùng
  chưa yêu cầu (`verify_all.sh --linux`, `DNG_TEST_WSL=1`). Chưa có CI xanh cho đúng commit đó thì nói rõ "Linux chưa kiểm".
- Sau khi sửa `dng_rt.h` hoặc `crates/dng-front/std/*.dng` phải `cargo build -p dng` trước khi chạy `dng emit-c` (chúng được nhúng).
- Dọn build: `make clean` (giữ dependency để build lũy tiến, cả Windows lẫn WSL), `make distclean` (xóa hết).
- Không push, gắn tag hay phát hành khi người dùng chưa yêu cầu. Tài liệu trạng thái: `TIEN-DO.md`, audit: `docs/audit/`,
  thiết kế: `DESIGN.md`, đặc tả: `docs/Dungeon-dac-ta-va-yeu-cau.md`.
