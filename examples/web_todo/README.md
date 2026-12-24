# Web mẫu: danh sách việc cần làm

REST API có lưu trữ SQLite, kèm một trang web tĩnh, viết bằng `std.http`.

```bash
cd examples/web_todo
dng run
```

Mở <http://127.0.0.1:8080>. Lần build đầu tiên `dng` tải SQLite 3.54.1 (có kiểm SHA-256) và biên dịch nó; các lần sau dùng cache.

| Method | Đường dẫn | Body | Kết quả |
| --- | --- | --- | --- |
| GET | `/api/todos` | | 200, danh sách |
| POST | `/api/todos` | `{"title": "…"}` | 201, việc vừa tạo |
| PUT | `/api/todos/:id` | `{"title": "…", "done": true}`, field nào cũng bỏ được | 200, việc đã sửa |
| DELETE | `/api/todos/:id` | | 204 |

Lỗi trả JSON `{"loi": "…"}`: 400 (JSON hỏng), 404, 405, 415 (thiếu `Content-Type: application/json`), 422 (giá trị sai), 500 (lỗi SQLite,
chi tiết chỉ ghi ra stderr).

Cấu hình bằng biến môi trường: `TODO_ADDR` (mặc định `127.0.0.1:8080`), `TODO_DB` (`todo.db`), `TODO_WEB` (`web`).

## Test

```bash
dng test
```

Test chạy thẳng qua `App.handle` với database trong bộ nhớ, không mở cổng: CRUD, dữ liệu sai, lỗi database, thoát thư mục, trang tĩnh.

## Đóng gói

```bash
dng build --release                        # build/<target>/web_todo
dng build --release --target linux-x64     # từ máy nào cũng được
```

Chép file chạy cùng thư mục `web/` lên máy chủ rồi chạy trong thư mục đó. SQLite đã nằm trong file chạy.
App không có đăng nhập: muốn mở ra mạng thì đặt sau một reverse proxy có xác thực và HTTPS, hoặc thêm middleware
`before` và `Options.tls`.

## Cấu trúc

- `src/db.dng`: bọc SQLite, mọi `unsafe:` nằm ở đây; `Db.query` trả `Result`, tham số luôn đi qua `?`.
- `src/api.dng`: route, middleware, kiểm dữ liệu vào.
- `src/main.dng`: cấu hình, chạy server, test.

Chỉ có một kết nối SQLite và mỗi câu lệnh chạy ngay trên thread của server: executor của Dungeon một thread, nên pool nhiều kết nối
không cho thêm song song. Câu lệnh chậm giữ mọi request khác lại; giữ câu lệnh ngắn và có index.
