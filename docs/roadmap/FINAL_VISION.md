# Tầm nhìn cuối cùng của Dungeon

Nền đánh giá: commit `a48fb8d`, 30/12/2026. Hiện trạng và bằng chứng nằm ở `TECHNICAL_GAPS.md`; file này chỉ nói đích đến.

Ba nhãn dùng trong cả bộ tài liệu:

| Nhãn | Nghĩa |
|---|---|
| **[F]** fact | Đọc được từ mã, test hoặc tài liệu trong repo |
| **[H]** hypothesis | Suy luận hợp lý nhưng chưa được đo hay chứng minh |
| **[R]** recommendation | Đề xuất |

## 1. Định vị

**Practical Verified Systems Programming Language**: viết gần như Python, chạy như mã native, và mọi mức bảo đảm đều nói rõ dựa vào cái gì.

Chữ "verified" chỉ được dùng công khai khi cổng G4 trong `ACCEPTANCE_CRITERIA.md` đạt. **[F]** Hiện nay câu đúng là: "an toàn bộ nhớ bằng luật ngôn ngữ và kiểm tra lúc chạy, có công cụ chứng minh hợp đồng cho một tập con". Quảng bá sớm hơn là tuyên bố không có bằng chứng.

## 2. Bản sắc riêng

| Trụ cột | Dungeon chọn | Không chọn |
|---|---|---|
| Dữ liệu | Giá trị (mutable value semantics): gán là bản sao độc lập về ngữ nghĩa | Tham chiếu lưu được như `&'a T` của Rust |
| Sở hữu | Mượn chỉ sống ở biên hàm: mặc định đọc, `inout` sửa, `owned` nhận | Cú pháp lifetime |
| Sai sót lúc chạy | Tràn số, vượt biên luôn panic ở cả debug và release | Hành vi không xác định, hoặc tràn âm thầm ở release |
| Chứng minh | Dần dần: chưa chứng minh được thì vẫn chạy, phép kiểm vẫn còn | Chỉ có bảo đảm khi đã có chứng minh, như Rattle |
| Đồng thời | Có phạm vi (`thread.scope`, `task.group`), chia sẻ tường minh qua `Arc` và kênh | Thread tách rời, con trỏ chia sẻ ngầm |
| Ngoài lề | `unsafe:` chỉ ở ranh giới C, và hàm chứa nó phải gắn `@safe` có chủ đích | `unsafe` rải trong thư viện |

Cái giá đã biết của lựa chọn này **[F]** (`docs/AN-TOAN-BO-NHO.md` mục 6): sao chép nhiều hơn, không có view sống lâu, một số chương trình đúng bị từ chối. Đây là đánh đổi có chủ đích, không phải thiếu sót cần "sửa cho giống Rust".

## 3. Bốn tầng bảo đảm

Bốn tầng này hay bị gộp làm một. Mọi tài liệu và thông báo của `dg` phải nói rõ đang ở tầng nào.

| Tầng | Trả lời câu hỏi | Công cụ | Phải tin |
|---|---|---|---|
| T1. Kiểm lúc chạy | "Sai thì có dừng lại không?" | Kiểm tràn, biên, hợp đồng lúc chạy | Trình biên dịch, runtime |
| T2. Phân tích tĩnh | "Có dùng sau khi chuyển, đua dữ liệu không?" | Bộ kiểm sở hữu, `Send`, `@no_panic` | Luật và cài đặt của bộ kiểm |
| T3. Chứng minh bằng SMT | "Hàm này có làm đúng hợp đồng không?" | `dg verify` | Bộ mã hoá, bộ giải, và cả T4 |
| T4. Đúng đắn của trình biên dịch | "Mã máy có nghĩa như mã nguồn không?" | Bộ kiểm IR, trình thông dịch tham chiếu, đối chiếu backend, kiểm từng lần dịch | Đặc tả IR, LLVM hoặc Cranelift, linker, CPU |

Chứng minh ở T3 không nói gì về T4. Một hàm "proven" vẫn chạy sai nếu bộ dịch sai.

## 4. Các thuộc tính phải đạt

| # | Thuộc tính | Phát biểu đo được | Cổng |
|---|---|---|---|
| V1 | An toàn bộ nhớ | Chương trình được chấp nhận và không có `unsafe:` thì không có hành vi không xác định, với các giả định liệt kê trong `ARCHITECTURE_TARGET.md` mục 5 | G1 |
| V2 | An toàn tài nguyên | Socket, file, tiến trình con, kết nối được đóng đúng một lần kể cả khi `?`, panic bị bắt, hay task bị huỷ | G1 |
| V3 | Bảo toàn ngữ nghĩa | Mọi backend cho cùng stdout, mã thoát, thông báo và vị trí panic; mọi phép kiểm bị bỏ đều có lý do kiểm lại được | G2 |
| V4 | Hiệu năng native | Trong ngưỡng N5 trên mọi bài đo, có canh hồi quy tự động | G3 |
| V5 | Kiểm chứng thực chất | Có chứng minh về cấu trúc dữ liệu và kết thúc; bằng chứng tái lập được; bộ mã hoá được đối chiếu với ngữ nghĩa IR | G4 |
| V6 | Vận hành được | Tắt êm, giới hạn mặc định, log, chẩn đoán ở bản release | G5 |
| V7 | Ổn định | Chính sách phiên bản, edition, tài liệu tham chiếu đầy đủ | G6 |

## 5. Phạm vi sử dụng

**Trong phạm vi:** công cụ dòng lệnh, tiện ích hệ thống, máy chủ HTTP và WebSocket, máy chủ game, công cụ lập trình, module native cho Python, ứng dụng native dùng thư viện C hoặc C++.

**Ngoài phạm vi, cho tới khi có người cần thật:**
- Nhân hệ điều hành, driver, vi điều khiển: runtime hiện cần libc.
- Hệ thống cần chứng nhận an toàn (ô tô, y tế).
- Tính toán GPU.
- Bộ công cụ giao diện trong thư viện chuẩn: nên là gói riêng.

## 6. Trạng thái cuối cùng

Khi mọi cổng tới G6 đạt, Dungeon là:

1. Một ngôn ngữ nhỏ, có tài liệu tham chiếu, mỗi luật sở hữu có số hiệu và có test đi kèm.
2. Một trình biên dịch mà lỗi ở frontend bị một bộ kiểm IR độc lập bắt lại, và lỗi ở bộ tối ưu bị phép kiểm từng lần dịch bắt lại.
3. Một runtime nhỏ dần: phần C chỉ còn lõi bộ nhớ, thread, vòng lặp sự kiện và lớp gọi hệ điều hành.
4. `dg verify` chứng minh được cấu trúc dữ liệu và giao thức nhỏ, xuất bằng chứng chạy lại được, và nói rõ phần phải tin.
5. Một bộ công cụ đủ dùng hằng ngày: gói có chữ ký, debugger, profiler, độ phủ test.
6. Self-hosting là **hệ quả** của độ chín, không phải điều kiện để dùng thật (lý do ở `ARCHITECTURE_TARGET.md` mục 7).

## 7. Điều Dungeon sẽ không làm

- Không bỏ phép kiểm lúc chạy chỉ vì bộ giải SMT nói "đúng". **[F]** Quyết định này đã có trong `DESIGN.md`, mục hợp đồng.
- Không thêm cú pháp lifetime để nhận thêm chương trình.
- Không sao chép dependent type của Rattle. Chỉ xem lại nếu T3 bằng SMT không đủ cho một ứng dụng cụ thể.
- Không thêm tính năng khi còn mục P0 hoặc P1 chặn cổng đang mở.
