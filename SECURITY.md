# Chính sách bảo mật

## Phiên bản được hỗ trợ

Chỉ phát hành `0.1.x` hiện tại được hỗ trợ với bản vá bảo mật.

## Báo cáo lỗ hổng

Hãy báo cáo riêng tư đến `<email bảo mật — điền sau>`. Không mở issue công khai nếu chưa được phối hợp công bố.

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

## Tính chất bảo mật dự kiến

Danh mục đầy đủ nằm trong [đặc tả §14.1, S1–S20](docs/Dungeon-dac-ta-va-yeu-cau.md), gồm an toàn ngôn ngữ, FFI, chuỗi cung ứng và output.

- **S2 — kiểm tra biên:** đã triển khai cho truy cập `list`, chuỗi và slice trong runtime/compiler hiện tại.
- **S3 — tràn số nguyên:** đã triển khai cơ chế tràn panic ở debug và release; phép quay vòng yêu cầu hàm wrapping.
- **S4 — không biến chưa khởi tạo:** đã triển khai cho binding: `let` bắt buộc có giá trị và không được dùng trước khi gán.
- **S10 — xác thực toolchain:** Zig `0.17.1` được tải qua HTTPS và kiểm tra SHA-256 ghim trước khi giải nén; sai hash dừng cài đặt.
- **S19 — fuzz và sanitizer:** triển khai một phần. CI fuzz lexer/parser bằng hai target; CI C chưa chạy sanitizer/runtime như yêu cầu đầy đủ.
- **S1 và các S khác:** ownership và khả năng an toàn bộ nhớ là mục tiêu giai đoạn 2, không đồng nghĩa mọi yêu cầu S1–S18 đã được hoàn thành. FFI, package, output hardening, secrets và web security vẫn còn kế hoạch.

**Tóm tắt:** Phiên bản được hỗ trợ là `0.1.x`; báo cáo qua email riêng tư `<email bảo mật — điền sau>`, xác nhận trong 7 ngày và hướng tới bản vá trong 90 ngày.
