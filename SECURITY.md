# Chính sách bảo mật

## Phiên bản được hỗ trợ

Chỉ phát hành `0.1.x` hiện tại được hỗ trợ với bản vá bảo mật.

## Báo cáo lỗ hổng

Hãy báo cáo riêng tư đến `dungliemtuc@gmail.com`. Không mở issue công khai nếu chưa được phối hợp công bố.

Trong báo cáo, vui lòng cung cấp:

- Phiên bản `dng`, hệ điều hành và target liên quan.
- Bước tái hiện tối thiểu.
- Ảnh hưởng dự kiến và bằng chứng crash, memory corruption hoặc vi phạm an toàn.
- Nếu có, đề xuất khắc phục hoặc test giảm thiểu.

## Phạm vi

Nằm trong phạm vi:

- Compiler và frontend Dungeon.
- Runtime C sinh ra và runtime nhúng.
- Tải và xác thực toolchain Zig.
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
- **S10, S11, S14, S15, S16, S17 (chuỗi cung ứng & output):** tải HTTPS + SHA-256 trong `dng.lock`, sandbox build script với `[permissions]`, ký Ed25519 + `dng self-update`, `dng lsp` chạy offline không thực thi code, hardening PIE/NX/RELRO/stack protector, `std.random`/`std.crypto` từ OS & hằng thời gian đã có; S12 (registry phía server/`dng publish`) và S9 (`import py`) còn nợ.
- **S18, S19 (web & quy trình):** `--target js` không dùng `eval`, nhưng chưa có tầng template web tự escape HTML; có fuzz lexer/parser và script `check_sanitize.sh` (UBSan trên Windows), nhưng chưa fuzz stdlib/runtime và chưa chạy ASan/TSan trên Linux.
- **S20 (kênh báo cáo riêng tư):** quy trình đã có trong file này, email liên hệ riêng tư đã điền (`dungliemtuc@gmail.com`).

**Tóm tắt:** Phiên bản được hỗ trợ là `0.1.x`; báo cáo qua email riêng tư `dungliemtuc@gmail.com`, xác nhận trong 7 ngày và hướng tới bản vá trong 90 ngày.
