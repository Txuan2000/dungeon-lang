# Xác minh các finding

Đọc mã nguồn và chạy thật trên nhánh `docs/release-0.1.2` (`4bb4eda`, nằm trên `main` `d607a90`), Windows x64, ngày 26/12/2026. Tài liệu và comment
không được dùng làm bằng chứng. `feat/contracts` là nhánh cũ, không dùng tới.

| Mã | Khẳng định ban đầu | Kết luận | Mức |
|---|---|---|---|
| F-01 | TCP làm hỏng UTF-8 bị cắt giữa hai lần đọc | **Báo nhầm** với `max >= 4`; còn một góc hẹp là **bug đã xác nhận** | P3 |
| F-02 | `dg verify` bị giới hạn phạm vi | Bốn trạng thái **đã có**; có hai chỗ kết quả **gây hiểu nhầm, đã xác nhận** | P2 |
| F-03 | Thiếu escaping HTML theo ngữ cảnh | **Giới hạn thiết kế**; không có XSS trong std | P2 |
| F-04 | Thiếu bảo vệ hồi quy cho an toàn bộ nhớ | **Khoảng trống kiểm thử đã xác nhận**, hẹp hơn mô tả | P2 |
| F-05 | AI Harness còn hẹp | **Khoảng trống đã xác nhận** | P2 |
| F-06 | Mới: task đọc dữ liệu luôn có sẵn làm các task khác đứng yên | **Bug đã xác nhận** | P2 |
| F-07 | Mới: JavaScript in vài số thực khác các backend khác | **Bug đã xác nhận** | P3 |
| F-08 | Mới: IR không được kiểm lại sau bộ tối ưu | **Khoảng trống đã xác nhận** | P2 |
| F-09 | Mới: tải và giải nén gói không có trần dung lượng | **Giới hạn thiết kế** | P3 |

Không có finding nào ở mức P0 hoặc P1.

## F-01: UTF-8 qua TCP

- `dg_net_read` (`crates/dg-cgen/runtime/dg_rt.h`) giữ các byte dở dang theo từng socket (`dg_part_take`, `dg_part_put`, `dg_utf8_cut`) và ghép vào lần đọc sau. Đường TLS làm tương tự.
- Chạy thật: server gửi `Đ`, `😀` từng byte, cách nhau 30 ms. `read` trả về nguyên chữ. Byte dở dang ở cuối luồng thành một `U+FFFD`.
- HTTP, `fetch`, WebSocket và `process.read` đọc `list[u8]`, không qua đường này.
- **Còn lại:** điều kiện `max >= 4` bỏ qua phần ghép. Gửi `aĐ😀b`: `read(1)` và `read(2)` trả `a������b`, `read(3)` trả `aĐ��b`, `read(4)` đúng. Tài liệu của `std.net` có ghi hành vi này, nhưng dữ liệu mất âm thầm.

## F-02: phạm vi của `dg verify`

- `Status` (`crates/dg-verify/src/lib.rs`) đã có Proven, Conditional, Unproven, Unsupported; chữ và JSON đều in ra. Mã thoát là 0 chỉ khi mọi hàm đã được chứng minh.
- Gọi hàm chưa chứng minh thì ra Conditional; hàm extern, con trỏ C, `async` ra Unsupported; hết giờ ra `unknown`. Không cái nào bị báo nhầm là Proven.
- **Gây hiểu nhầm 1:** file không có hợp đồng nào in `{"functions": [], "verified": true}` và thoát với mã 0.
- **Gây hiểu nhầm 2:** hàm `f(x)` gọi lại `f(x)` mãi được ghi "ĐÃ CHỨNG MINH"; chạy thật thì panic tràn ngăn xếp. `DESIGN.md` nói tính kết thúc không được kiểm, kết quả in ra thì không nói.
- JSON chưa có số phiên bản schema; lý do Unsupported chỉ là câu chữ, chưa có mã.

| Cấu trúc | `dg verify` |
|---|---|
| Số nguyên mọi cỡ, `float`, `bool`, `struct`, `enum`/`match`, `list`, `Option`/`Result`, vòng lặp, generic đã dùng | Có |
| `str` | Chỉ độ dài |
| `dict`, closure gọi qua biến, hàm std khác | Kết quả bất kỳ; nêu trong giả định nếu có thể panic |
| Hàm có hợp đồng, hàm lớn hoặc có vòng lặp | Thay bằng `ensures` của nó, nêu trong giả định |
| `async`, hàm extern, lambda có bắt biến, con trỏ C, con trỏ hàm C | Không hỗ trợ, báo rõ |
| Tính kết thúc, hết ngăn xếp, hết bộ nhớ | Không kiểm |

`set`, trait, biến toàn cục và `ref struct` chưa được khảo sát riêng.

## F-03: HTML

- `http.escape_html` thay `& < > " '`: đúng cho nội dung và thuộc tính **có** nháy. Thuộc tính không nháy bị chèn được (`x onmouseover=...`), `javascript:` trong `href` đi qua nguyên vẹn.
- Std không tự in dữ liệu người dùng ra HTML: trang lỗi là `text/plain` cố định, không có liệt kê thư mục. Chèn CR/LF vào header bị chặn và có test (`a60_http_server`).
- Không có test nào cho `escape_html`.

## F-04: sanitizer

- CI đã chạy ASan, UBSan, LSan trên mọi `tests/run` và TSan trên các chương trình có `thread`, `task`, `net`; DTLS, WebRTC, SQLite cũng qua ASan. Có CBMC cho bảng tham chiếu, fuzz cho parser và std.
- **Khoảng trống:** chỉ 5 trong 83 chương trình `tests/panic` chạy dưới ASan, nên việc dọn dẹp khi panic, khi hủy `async` và khi thread panic không được kiểm. `tests/ffi/01` tới `05` (C và C++) không chạy dưới sanitizer nào.

## F-05: AI Harness

- 17 bài, chấm bằng regex trên câu trả lời; không chạy code sinh ra, không có test ẩn, không có lời giải mẫu, không nằm trong CI. Chỉ in đạt/trượt.
- Chia theo bốn tầng: tầng 1 có 15 bài, tầng 2 không có, tầng 3 có 2 bài nhưng không chạy, tầng 4 không có.

## F-06: task đọc liên tục làm các task khác đứng yên

- Khi `await` luôn có dữ liệu sẵn, task không quay về vòng lặp sự kiện. Một bên gửi TCP liên tục, một task `sleep_ms(10)` đếm nhịp: khoảng trễ dài nhất **455 ms**. Với terminal trên máy quá tải: 4 giây không có nhịp nào.
- Tác động: một client gửi nhanh làm chậm mọi client khác của cùng server. Không ảnh hưởng an toàn bộ nhớ.

## F-07: số thực trên JavaScript

`print(1e15 + 0.3)` in `1000000000000000.2` trên debug, release và C, nhưng `1000000000000000.3` trên JavaScript. `fmt_float` trong `crates/dg-jsgen/runtime/rt.js` dùng
`toExponential`, làm tròn lên khi hòa; C làm tròn về số chẵn. Khoảng 45 chương trình khác (tràn số, dịch bit, chia, số trên 2^53, thứ tự `dict`, sắp xếp, panic) cho kết quả giống nhau trên bốn cách chạy.

## F-08: IR sau tối ưu

`dg_ir::validate` chạy ở mọi lần build nhưng **trước** `dg_opt::optimize` (`crates/dg/src/main.rs`). Chỉ test của `dg-opt` kiểm IR sau tối ưu, nên lỗi của bộ tối ưu chỉ lộ ra với chương trình có trong bộ test.

## F-09: tải gói

`download` và phần giải nén trong `crates/dg/src/toolchain.rs` không giới hạn dung lượng, khác với `http_get_text` (16 MiB). Hash được kiểm trước khi giải nén, và đường dẫn thoát ra ngoài, symlink đều bị từ chối.
