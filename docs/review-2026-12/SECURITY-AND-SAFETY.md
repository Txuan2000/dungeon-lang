# Bảo mật và an toàn bộ nhớ

## Mô hình rủi ro

| Mã | Tác động | Khả năng xảy ra | Khai thác được? | Mức | Sau đợt này |
|---|---|---|---|---|---|
| F-06 | Một client gửi nhanh làm chậm mọi client khác | Cao với server | Có, từ xa, chỉ gây chậm | P2 | Đã sửa |
| F-03 | XSS trong ứng dụng ghép HTML bằng tay | Trung bình | Tùy ứng dụng | P2 | Có `std.html` |
| F-02 | Tin rằng đã chứng minh khi chưa kiểm gì | Cao với công cụ đọc JSON | Không trực tiếp | P2 | Đã sửa |
| F-04 | Lỗi bộ nhớ khi panic hoặc khi gọi C lọt qua CI | Thấp | Chưa thấy lỗi nào | P2 | CI phủ thêm, cả TSan |
| F-08 | Bộ tối ưu tạo IR sai mà không ai biết | Thấp | Chưa thấy lỗi nào | P2 | Đã sửa |
| F-09 | Gói độc hại làm đầy ổ đĩa | Thấp: hash phải khớp trước | Chỉ khi chưa ghi sha256 | P3 | Đã sửa |
| F-01 | Hỏng chữ khi `read` dưới 4 byte | Rất thấp | Không | P3 | Đã sửa |

Không finding nào cho phép đọc hay ghi sai bộ nhớ từ code ngoài `unsafe:`.

## Lớp bảo vệ bộ nhớ

| Lớp | Phủ | Chưa phủ |
|---|---|---|
| Frontend (sở hữu, mượn, `Send`) | Mọi chương trình | Không có phép kiểm độc lập thứ hai trên IR |
| ASan, UBSan, LSan (Linux, CI) | `tests/run`, `tests/ffi`, DTLS, WebRTC, SQLite, TLS; nay thêm mọi `tests/panic` và `tests/ffi/01` tới `05` | Rò rỉ sau panic không tính, vì chương trình dừng ngay |
| TSan (Linux, CI) | Chương trình dùng `thread`, `task`, `net`, nay cả trong `tests/panic` | WebRTC và SQLite |
| UBSan (Windows) | `scripts/check_sanitize.sh`, chạy tay | Không chạy trong CI |
| CBMC | Bảng tham chiếu, một phần runtime C | Phần còn lại của runtime |
| Fuzz | Parser, định dạng, một phần std | So chéo giữa các backend |

## HTML

- Dùng `std.html` khi ghép dữ liệu lạ: `text` cho nội dung, `attr` cho thuộc tính, `json_data` để đưa dữ liệu cho JavaScript.
- `raw` là lối duy nhất không thoát, tìm được bằng một lệnh tìm chữ.
- Thuộc tính `on...`, `style`, `srcdoc` và thẻ `script`, `style` bị từ chối bằng panic, vì nội dung của chúng là mã.
- `safe_url` cho qua `http`, `https`, `mailto`, `tel` và đường dẫn tương đối. Nó **không** chặn chuyển sang trang khác (`https://...`, `//...`).
- `http.escape_html` chỉ đủ cho nội dung và thuộc tính có dấu nháy.
- Chưa có: lọc CSS, và Content-Security-Policy mặc định.

## `unsafe`

Đợt này không thêm khối `unsafe` nào, cả trong Rust lẫn trong std. Runtime C có thêm một hàm mới cho std (`dg_loop_due`, chỉ đọc đồng hồ), và nhánh đọc chữ của TCP, TLS được sửa.
