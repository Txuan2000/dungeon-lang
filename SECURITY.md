# Chính sách bảo mật

## Phiên bản được hỗ trợ

Chỉ phát hành `0.1.x` hiện tại được hỗ trợ với bản vá bảo mật.

## Báo cáo lỗ hổng

Hãy báo cáo riêng tư đến `dungliemtuc@gmail.com`. Không mở issue công khai nếu chưa được phối hợp công bố.

Trong báo cáo, vui lòng cung cấp:

- Phiên bản `dg`, hệ điều hành và target liên quan.
- Bước tái hiện tối thiểu.
- Ảnh hưởng dự kiến và bằng chứng crash, memory corruption hoặc vi phạm an toàn.
- Nếu có, đề xuất khắc phục hoặc test giảm thiểu.

## Phạm vi

Nằm trong phạm vi:

- Compiler và frontend Dungeon.
- Runtime C sinh ra và runtime nhúng.
- Tải và xác thực toolchain Zig và bộ giải Bitwuzla (`dg verify`).
- Cơ chế cache/build, sinh và chạy executable cross-target.
- Binary sinh ra cũng như hành vi trên target được hỗ trợ.

Không tự động xem như lỗ hổng những báo cáo chỉ mô tả lỗi cú pháp, panic đúng ngữ cảnh hoặc tính năng chưa triển khai.

## Quy trình công bố

- Xác nhận tiếp nhận trong vòng **7 ngày**.
- Đặt mục tiêu bản vá trong vòng **90 ngày**, tùy mức độ phức tạp và khả năng tái hiện.
- Trao đổi với người báo cáo để thống kê phiên bản bị ảnh hưởng và thời điểm công bố.
- Công bố phối hợp sau khi có bản vá hoặc biện pháp giảm thiểu; không công bố chi tiết khai thác trước thời điểm đó.

## Tính chất bảo mật hiện tại

Danh mục đầy đủ nằm trong [đặc tả §14.1, S1–S21](docs/Dungeon-dac-ta-va-yeu-cau.md), gồm an toàn ngôn ngữ, FFI, chuỗi cung ứng và output.

- **S1–S8 (ngôn ngữ & FFI C):** ownership `inout`/`owned`, `ref struct`, cấm biến chưa khởi tạo, kiểm biên và tràn số (debug + release), `Send`, đếm `unsafe:`/`--deny-unsafe`, `@safe`/`ptr[T]`/`unsafe:` cho FFI C đều đã triển khai (các lỗ đã phát hiện ở `docs/AN-TOAN-BO-NHO.md` và `AUDIT-RUNTIME` A4/A9 đã vá).
- **S9 (Python):** `import py` chỉ dùng được khi khai `[host-deps] python`, và `dg` in cảnh báo rằng mã Python nằm ngoài bảo đảm an toàn bộ nhớ; `--deny-unsafe` từ chối nó.
- **S10–S12, S14–S17 (chuỗi cung ứng & output):** tải HTTPS + SHA-256 trong `dg.lock`, sandbox build script với `[permissions]`, ký Ed25519 + `dg self-update`, `dg lsp` chạy offline không thực thi code, hardening PIE/NX/RELRO/stack protector, `std.random`/`std.crypto` từ OS & hằng thời gian đã có. Registry đặt tên gói theo chủ (`@chủ/tên`) và chỉ yank được phiên bản đã đăng; `dg publish` từ chối đăng lại một phiên bản và không tự tải gì lên, gói được duyệt bằng tay.
- **S18 (web):** `--target js` không dùng `eval`; `std.html` tự escape dữ liệu khi dựng HTML.
- **S19 (quy trình):** CI fuzz lexer, parser và thư viện chuẩn, chạy ASan, UBSan, LSan và TSan trên Linux, và chứng minh một phần runtime C trong giới hạn bằng CBMC; tại máy Windows có `check_sanitize.sh` (UBSan).
- **S21 (mạng):** server HTTP mặc định giới hạn kích thước header, body, số kết nối và thời gian nhàn rỗi (`http.options()`).
- **Giới hạn đã biết:** kết nối TLS ra ngoài chỉ kiểm tra chứng chỉ bị thu hồi khi chương trình đưa danh sách vào (`net.tls_connect_crl`, `fetch.Request.crl_pem`); `dg` không tự tải danh sách.
- **S20 (kênh báo cáo riêng tư):** quy trình đã có trong file này, email liên hệ riêng tư đã điền (`dungliemtuc@gmail.com`).

**Tóm tắt:** Phiên bản được hỗ trợ là `0.1.x`; báo cáo qua email riêng tư `dungliemtuc@gmail.com`, xác nhận trong 7 ngày và hướng tới bản vá trong 90 ngày.
