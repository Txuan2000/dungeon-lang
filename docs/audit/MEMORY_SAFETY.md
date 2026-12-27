# An toàn bộ nhớ

Nguồn `e2f19e2`. Kết quả: **không có phát hiện nào**. Phạm vi và phần còn trống ghi rõ bên dưới.

## Rust

Mọi crate thư viện khai báo `#![forbid(unsafe_code)]`. `unsafe` chỉ nằm ở `crates/dg/src/toolchain.rs`, đã đọc hết:

| Dòng | Việc | Nhận xét |
|---|---|---|
| 192 | `GlobalMemoryStatusEx` | bố cục struct và trường độ dài đúng |
| 2436–2490 | tín hiệu và `kill` cho nhóm tiến trình build | hàm xử lý chỉ gọi hàm an toàn trong tín hiệu |
| 2513, 2530 | đo bộ nhớ trên macOS | kích thước bộ đệm truyền đúng, số đọc được bị chặn trên |
| 2576–2592 | Job Object | bố cục khớp tài liệu Win32; tay cầm được đóng khi huỷ |
| 2615 | `setrlimit` trước khi chạy chương trình con | an toàn giữa `fork` và `exec` |
| 2788, 2797 | bỏ qua Ctrl-C | hàm rỗng |

Hai khối ở 2576 và 2580 thiếu dòng `SAFETY:` mà các khối khác có. Các sửa đổi lần này không thêm `unsafe` nào.

## Runtime C

Agent phụ đọc và chạy thử; không thấy lỗi ở:
- cấp phát và nở bộ đệm, nối chuỗi tại chỗ, cắt chuỗi, kiểm UTF-8, đọc và in số;
- `Rc`, `Arc`, `Weak`, chuỗi huỷ dài, bảng tay cầm có số thế hệ;
- trích dẫn dòng lệnh và khối môi trường trên Windows, đường dẫn dài;
- TLS với Schannel và OpenSSL, toàn bộ `dg_mbedtls.c` và `dg_mbedtls_dtls.c`, timer, bảng task đang đợi, phím và màn hình;
- mã huỷ và sao chép do `dg-cgen` sinh ra; `thread.scope` khi một thread panic.

Chưa đọc: mã huỷ khung `async` và `RcBegin`/`RcEnd` trong `dg-cgen`, phần ghép Python, `dg-llvm/src/lib.rs`.

## Công cụ đã chạy

| Công cụ | Phạm vi | Kết quả |
|---|---|---|
| UBSan và đếm vùng nhớ (`check_sanitize.sh`) | `tests/run`, `panic`, `stdin` và phần liên quan, bản sửa | 317 đạt, 0 hỏng |
| Fuzz so sánh, chế độ `san` | 2240 ca trên bản gốc, 264 ca trên bản sửa | sạch sau khi sửa COR-01 |
| Fuzz gói WebRTC | 20.000 mầm | không panic |
| Chứng minh runtime bằng CBMC | `scripts/check_proofs.sh`, bản sửa | đạt |
| Tràn ngăn xếp | đệ quy thường, sao chép và huỷ sâu trong thread | panic mã 101, không sập |
| ASan, LSan, TSan | chỉ trên CI Linux | **chưa chạy cho các sửa đổi này** |

## Câu hỏi S1 cho từng sửa đổi

Ngoài `unsafe:`, các sửa đổi có thể gây hành vi không xác định không?
- COR-01 đổi việc giải phóng, nên là sửa đổi duy nhất đáng lo: giải phóng hai lần nếu một giá trị nằm trong danh sách hai lượt. Giá trị giữ lại luôn là bản riêng do `consume` hoặc `move_var` tạo ra, và được gỡ khỏi danh sách trước khi nơi nhận lấy nó. Bộ đếm vùng nhớ sẽ báo cả rò lẫn giải phóng thừa; mọi lượt chạy đều về đúng 0. ASan trên CI là bước xác nhận cuối.
- Các sửa đổi khác nằm trong compiler, trong std viết bằng Dungeon, hoặc trong công cụ build; không chạm runtime C.
