# Kế hoạch giai đoạn 7 — Backend web

Mục tiêu: dùng Dungeon để xây dựng và triển khai ứng dụng web phía server. Giai đoạn này tạo trải nghiệm web tổng quát; server game nhiều người chơi thuộc giai đoạn 8.

**Trạng thái (24/12/2026): MVP xong; pool bất đồng bộ (`std.pool`) thêm ngày 25/12/2026.** `std.http` và `examples/web_todo`; thiết kế ở `DESIGN.md`, mục `std.http`.
Pool chưa làm vì executor chạy trên một thread và thread nền chỉ sống trong `thread.scope`, nên nhiều kết nối SQLite không cho
thêm song song. Mỗi câu lệnh chạy đồng bộ trên một kết nối (WAL).

## Phạm vi MVP

| Hạng mục | Kết quả cần có |
| --- | --- |
| HTTP server | API bất đồng bộ để lắng nghe HTTP, đọc request và gửi response; giới hạn kích thước và thời gian mặc định an toàn |
| Định tuyến | Khai báo route theo method và path, tham số đường dẫn, query và xử lý 404/405 |
| JSON | Đọc body JSON thành kiểu Dungeon và trả JSON với mã trạng thái, header phù hợp |
| Middleware | Chuỗi middleware cho logging, xử lỗi và xác thực; thứ tự chạy được định nghĩa rõ |
| File tĩnh | Phục vụ thư mục tĩnh với kiểm tra đường dẫn, MIME cơ bản và cache headers |
| Cơ sở dữ liệu | Pool kết nối bất đồng bộ và tích hợp với driver SQLite hiện có; lỗi được chuyển thành `Result` |
| Ứng dụng mẫu | REST API CRUD nhỏ có lưu trữ SQLite, trang tĩnh và hướng dẫn chạy/đóng gói |

## Mốc nghiệm thu

Ứng dụng mẫu chạy trên ít nhất một target desktop được hỗ trợ, xử lý đồng thời nhiều request, có test cho route,
JSON, middleware, lỗi cơ sở dữ liệu và traversal đường dẫn; người dùng có thể làm theo hướng dẫn để chạy ứng dụng
từ checkout sạch.

## Nền tảng sẵn có

`std.async`, `std.net` TCP, `std.json`, `dg add sqlite`, backend JavaScript và `wasm32`. Trước khi chốt chia việc,
cần rà API hiện có để tái sử dụng HTTP/TLS, đóng gói ứng dụng và pool SQLite nếu đã có.

## Ngoài MVP

WebSocket, UDP, executor đa luồng và server game mẫu thuộc [giai đoạn 8](KE-HOACH-GIAI-DOAN-8.md). SSR/framework UI,
OAuth, migration tổng quát, nhiều loại database, HTTP/2 và triển khai cloud tự động để sau khi MVP được kiểm chứng.

## Yêu cầu đặc tả

F29 trong `docs/Dungeon-dac-ta-va-yeu-cau.md` §14 ghi phạm vi backend web. Khi chốt API, cập nhật đặc tả, `DESIGN.md`
và `TIEN-DO.md` cùng với kế hoạch test.
