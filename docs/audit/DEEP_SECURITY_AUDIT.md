# Kiểm toán bảo mật và trình biên dịch — Dungeon

Ngày 2026-12-27. Nguồn: `main` tại `e2f19e2`, cây sạch. Máy: Windows 11 x64, rustc 1.100.1, zig 0.17.1, Node 24.19.
Số dòng dưới đây tính theo `e2f19e2`. Mọi phát hiện có chữ "đã dựng lại" đều chạy được trên bản đó và chạy lại sau khi sửa.

## Kết luận

Không tìm thấy lỗi bộ nhớ (use-after-free, double free, đọc ghi ngoài biên) nào chạm tới được khi không dùng `unsafe:`. Chương trình sinh ngẫu nhiên cho cùng kết quả trên mọi backend.
Có 13 mục, đã sửa cả 13 trong bản 0.1.4; hai mục SEC-04, SEC-05 tìm thêm sau đó sẽ có bản sửa trong bản kế tiếp. Nặng nhất là BLD-01: build dùng lại mã cũ mà không báo gì.

## Bảng phát hiện

| Mã | Mức | Nội dung | Trạng thái |
|---|---|---|---|
| BLD-01 | High | Sửa header C lồng trong header khác, `dg build` vẫn cho chương trình cũ | Đã sửa, có test |
| COR-01 | Medium | Rò bộ nhớ khi `?` hoặc huỷ task thoát giữa một biểu thức | Đã sửa, có test |
| SEC-01 | Medium | Windows: `app.files` trả file ẩn qua tên ngắn 8.3 | Đã sửa, có test |
| SEC-02 | Medium | Windows: `fs.remove_all("x/. ")` xoá chính `x` | Đã sửa, có test |
| COR-02 | Low | Compiler chạy mãi với generic có tham số lớn dần | Đã sửa, có test |
| BLD-02 | Low | `sha256` trong `dg.lock` không được kiểm, dùng làm đường dẫn | Đã sửa, có test |
| BLD-03 | Low | Object rỗng trong cache làm hỏng mọi lần build sau | Đã sửa, có test |
| BLD-04 | Low | Tên gói lạ trong index của registry làm `dg` panic | Đã sửa, có test |
| BLD-05 | Info | Khoá cache không có phiên bản `dg` | Đã sửa |
| COR-03 | Low | Task đang đợi kênh có thể panic đúng lúc `main` kết thúc | Đã sửa |
| COR-04 | Low | JS: task ngủ thức sai thứ tự khi máy chậm, khác bản native | Đã sửa |
| SEC-03 | Low | JS, WASM: JSON lồng gần 512 tầng có thể tràn ngăn xếp | Đã sửa |
| SEC-04 | Medium | Thư mục người dùng không ghi được thì `dg` tin `./.dg-cache`; repo lạ kèm sẵn "zig" giả ở đó là được chạy | Đã sửa, có test |
| SEC-05 | Low | `dg self-update` nhận bản cũ có chữ ký thật nếu registry bị chiếm báo đó là bản mới | Đã sửa, có test |
| PERF-01 | Low | Giá trị `owned` dùng lần cuối vẫn bị sao chép sâu khi đưa vào list hoặc dict | Đã sửa |

COR: xem `COMPILER_CORRECTNESS.md`, `MEMORY_SAFETY.md`. BLD, PERF: `BUILD_PERFORMANCE.md`. Thứ tự xử lý: `REMEDIATION_PLAN.md`.

## Ranh giới tin cậy

| Dữ liệu từ ngoài | Nơi nhận |
|---|---|
| Mã nguồn `.dg`, `dg.toml`, `dg.lock`, index registry, gói nén | `dg-front`, `cdeps.rs`, `registry.rs`, `toolchain.rs` |
| Mã build của gói (S11) | chương trình riêng, giới hạn bộ nhớ, thời gian, môi trường |
| Header và mã C, Rust, Python ghép vào | ngoài bảo đảm của ngôn ngữ; chỉ dùng trong `unsafe:` |
| Mạng: HTTP/1, HTTP/2, WebSocket, TLS, DTLS, STUN, SCTP | `std` viết bằng Dungeon, cộng Schannel, OpenSSL, mbedTLS |
| File, tiến trình, biến môi trường | `std.fs`, `std.process`, `std.os` |
| Cache `~/.dg` | tin tưởng: ai ghi được vào đó thì đã có quyền của người dùng (DESIGN.md) |

## SEC-01 — File ẩn lộ qua tên ngắn 8.3

- **Nơi**: `crates/dg-front/std/http.dg:800` `is_safe_name`, `:812` `send_file`.
- **Nguyên nhân**: bộ lọc chặn tên bắt đầu bằng dấu chấm, nhưng Windows đặt thêm cho `.git` tên `GIT~1`. Tên này không có dấu chấm nên lọt.
- **Kích hoạt**: `GET /GIT~1/config` hoặc `/ENV~1.LOC` trên ổ còn bật tên 8.3 (thường là ổ C).
- **Ảnh hưởng**: người lạ đọc được `.git`, `.env.*` nằm trong thư mục được phục vụ.
- **Bằng chứng**: bản cũ trả 200 cùng nội dung; bản sửa trả 404. File thật tên `bản~1.txt` vẫn đọc được.
- **Sửa**: trên Windows, tên có `~` phải có mặt nguyên văn (không kể hoa thường) trong danh sách thư mục.
- **Bản JavaScript**: bản sửa đầu chỉ bật khi biên dịch cho Windows, nên chương trình JS chạy trên Windows vẫn trả 200. Nay kiểm tra chạy trên mọi đích trừ Linux và macOS.
- **Test**: `tests/run/a60_http_files`, chạy trong thư mục tạm của hệ điều hành. Test chỉ bắt được lỗi cũ khi ổ đó có tên 8.3 (thường là ổ C).

## SEC-02 — `remove_all` xoá nhầm thư mục

- **Nơi**: `crates/dg-front/std/fs.dg:206` `can_remove_all`.
- **Nguyên nhân**: hàm từ chối `.` và `..`, nhưng Windows bỏ dấu cách và dấu chấm ở cuối tên, nên `". "` cũng là `.`.
- **Kích hoạt**: `fs.remove_all("hộp/bên_trong/. ")`.
- **Ảnh hưởng**: mất dữ liệu khi phần cuối đường dẫn đến từ bên ngoài. Các tên `".. "`, `"..."`, `".. ."` cũng vậy: đều xoá chính thư mục đứng trước, không xoá thư mục cha.
- **Bằng chứng**: bản cũ trả `Ok(0)` và thư mục biến mất; bản sửa trả lỗi, file còn nguyên. Chỉ thử trong thư mục tạm.
- **Sửa**: từ chối mọi tên chỉ gồm dấu chấm và dấu cách. Linux và macOS giữ nguyên, vì ở đó `...` là tên hợp lệ.
- **Test**: `tests/run/c08_fs_entries`.

## SEC-03 — JSON sâu trên JavaScript (đã sửa)

- **Nơi**: `crates/dg-front/std/json.dg:202`, giới hạn 512 tầng.
- **Hiện tượng**: với ngăn xếp mặc định của Node, 512 tầng chạy được khi gọi từ mức nông. Khi chỗ gọi đã sâu, hoặc với `--stack-size=700`, chương trình panic "tràn ngăn xếp" từ khoảng 300 tầng, thay vì trả `Err`.
- **Ảnh hưởng**: chương trình JS đọc JSON lạ có thể bị dừng. Không ảnh hưởng bản native.
- **Cách sửa**: giới hạn 256 tầng riêng cho JS, sâu hơn thì trả `Err`; native giữ 512. Dữ liệu lồng 257 đến 512 tầng nay bị từ chối trên JS. Chỗ gọi đã rất sâu vẫn có thể tràn ngăn xếp.
- **WASM**: bản debug chạy trong Node cũng tràn ngăn xếp từ khoảng 300 tầng (256 tầng chạy được), nên dùng cùng giới hạn 256. Bản release trước đây đọc được 512 tầng.
- **Test**: `tests/run/c28_json_depth`.

## Đã kiểm, không thấy lỗi

Hai cột dưới tách phần tôi tự chạy và phần do agent phụ chạy hoặc đọc mà tôi không lặp lại.

**Tự chạy**
- Gói độc cho ICE, STUN, TURN, SCTP, SDP: `tests/fuzz/webrtc_fuzz.dg` (mới), 20.000 mầm. Có đi qua trạng thái đã kết nối của ICE, SCTP và trạng thái sẵn sàng của TURN. Không panic, không treo.
- Tràn ngăn xếp khi sao chép và huỷ cấu trúc sâu 150.000 tầng trong thread: panic rõ ràng, mã 101.

**Do agent phụ kiểm**
- HTTP/1: nhập nhằng độ dài và `chunked`, header xuống dòng, chuyển hướng, bom gzip. HTTP/2: ngập khung. WebSocket: khung sai.
- Đường dẫn: `..`, mã hoá phần trăm, `::$DATA`, tên thiết bị, junction khi xoá.
- `std.process`: từ chối `.bat` và `.cmd`, trích dẫn tham số. TLS: Schannel với đối phương gửi rác, kiểm chứng chỉ với `ca_pem`.
- Giải nén tar và zip: `..`, đường dẫn tuyệt đối, liên kết. Hộp cát của mã build (S11).

## Chưa kiểm

- ASan, LSan, TSan, QEMU, và mọi nhánh mã Linux, macOS: chỉ có trên CI. CI xanh cả 38 job cho đúng commit của bản 0.1.4 (`7548817`).
- `cargo-fuzz`, Valgrind: máy không có. Miri: không chạy, vì mọi crate trừ `dg` đều cấm `unsafe`, còn `unsafe` trong `dg` là gọi Win32 và POSIX mà Miri không mô phỏng.
- Hàm host của WASM, TLS hai chiều ở phía server, phần ghép Python: chỉ có test sẵn, không kiểm sâu thêm.
- Hai giả thuyết ban đầu nêu ở mục này đã được dựng lại, đều là lỗi thật và đã sửa sau bản 0.1.4: SEC-04 và SEC-05.

## Năm câu hỏi

1. **Đủ an toàn cho production chưa?** Từ bản 0.1.4, trong phạm vi đã kiểm: có. Bản 0.1.3 trở về trước còn SEC-01 và SEC-02; chương trình build bằng bản đó phải được build lại, vì lỗi nằm trong thư viện chuẩn được dịch vào chương trình.
2. **Ngữ nghĩa giữa các backend có nhất quán không?** Có, trong phạm vi đã thử: không lượt nào khác nhau (chi tiết ở `COMPILER_CORRECTNESS.md`).
3. **Build tăng dần có đáng tin không?** Phần chia khối: có. Phần cache của header C: trước đây không, nay có.
4. **Phải sửa gì trước bản kế tiếp?** Không còn phát hiện nào chưa sửa. Bản 0.1.4 còn SEC-04 và SEC-05; bản kế tiếp có bản sửa.
5. **Còn rủi ro gì?** Các nhánh chỉ kiểm được trên CI, và phần nằm ngoài bảo đảm: mã C, Rust, Python ghép vào.
