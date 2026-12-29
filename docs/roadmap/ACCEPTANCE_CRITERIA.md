# Tiêu chí nghiệm thu

Mỗi cổng (gate) là một danh sách kiểm được bằng lệnh hoặc bằng file. Chưa đủ thì cổng chưa mở. Không có hạn ngày. Các con số ngưỡng là đề xuất **[R]**; muốn đổi thì sửa file này trong một PR riêng, không đổi trong PR làm tính năng.

## 1. Định nghĩa "xong" cho mọi PR

1. Một PR làm một việc, gỡ lại được mà không kéo theo việc khác.
2. Có test hỏng trước khi sửa và đạt sau khi sửa. Sửa lỗi an toàn bộ nhớ thì phải có chương trình trong `tests/fail` hoặc `tests/run`.
3. Đụng tới con trỏ, FFI, thread hay bộ nhớ: `DESIGN.md` trả lời câu "ngoài `unsafe:` có thể gây UB không?".
4. Đụng tới runtime C: ASan, UBSan, LSan, TSan đều đạt.
5. `make verify` trả 0 tại máy và mọi job CI được chọn xanh trên đúng commit.
6. Tài liệu người dùng và `CHANGELOG.md` khớp hành vi mới.
7. Phần chưa kiểm được ghi trong mô tả PR.

## 2. Các cổng

### G0. Nền tin được (mở Phase 1 và 2)

| Tiêu chí | Cách kiểm |
|---|---|
| Test tự bỏ qua ngoài danh sách cho phép làm CI đỏ | Xoá `node` khỏi một job thử: job phải đỏ |
| Build tái lập giữa Linux và Windows là job bắt buộc | `repro-compare` không còn `continue-on-error` |
| Mã `emit-c` cho cùng kết quả với gcc và clang trên cả kho `tests/run` | Job CI chạy cả hai |
| Có số đo độ phủ nền, công bố theo crate | File kết quả của job hằng tuần |

### G1. An toàn bộ nhớ và tài nguyên (cho phép dùng chữ "memory-safe" trong quảng bá)

| Tiêu chí | Cách kiểm |
|---|---|
| Mọi luật sở hữu có số hiệu; mỗi luật có ít nhất một chương trình được nhận và một bị từ chối | Script đối chiếu `docs/spec/OWNERSHIP.md` với test |
| `owncheck` chạy trên IR của mọi chương trình test, không báo sai | Job CI |
| `owncheck` bắt được bảy lỗ cũ lọt qua bộ kiểm khi gỡ từng bản sửa ở frontend, hoặc ghi rõ lỗ nào nằm ngoài khả năng của nó | Test đột biến |
| Fuzz sở hữu: 100 giờ CPU liên tiếp với ASan không có lỗi mới | Nhật ký job hằng tuần |
| Runtime Windows và macOS chạy qua ASan | Job CI trên máy tương ứng |
| Mỗi thao tác chỉ dùng trong `unsafe:` có đúng một dòng trong bảng và một test từ chối | Script đối chiếu |
| Socket, file, tiến trình con được đóng khi `?` và khi panic bị bắt | Chương trình mở 10.000 lần rồi thoát sớm: số handle không tăng |
| Không còn mục P0 mở | `TECHNICAL_GAPS.md` |

### G2. Trình biên dịch đúng

| Tiêu chí | Cách kiểm |
|---|---|
| Đặc tả IR phủ mọi `Rvalue`, `Stmt`, `Builtin`, kể cả thứ tự tính và điểm panic | Script so danh sách enum với tài liệu |
| Trình thông dịch tham chiếu chạy đúng mọi chương trình `tests/run` không cần hệ điều hành | Job CI |
| 1.000.000 chương trình ngẫu nhiên không lệch giữa thông dịch, Cranelift, LLVM, C | Tích luỹ qua các lượt chạy tuần, seed được lưu |
| Bộ sinh có `async`, kênh, `Rc`, closure cất lại, view | Thống kê số lần xuất hiện mỗi loại |
| Mọi phép kiểm biên hay tràn bị bỏ được kiểm lại; không phép nào không giải thích được | Chế độ kiểm chạy trên cả kho |
| 100% bản hỏng cố ý của bộ tối ưu bị phát hiện (ít nhất 30 bản) | Test đột biến |

### G3. Hiệu năng native

| Tiêu chí | Cách kiểm |
|---|---|
| Mọi bài trong `bench/` ≤ 1,2 lần Rust có kiểm tràn và ≤ 1,5 lần C (định nghĩa N5 đang có) | `bench/run.sh` trên Windows và Linux |
| Tụt quá 5% số lệnh máy trên bất kỳ bài nào thì PR đỏ | Đo số lệnh, không đo thời gian, để tránh nhiễu máy chung |
| Có ít nhất 6 bài kiểu ứng dụng (JSON, HTTP, kênh, async, xử lý chữ, cấu trúc nhiều liên kết) | `bench/` |
| Mỗi phép tối ưu mới có test ngữ nghĩa và số đo trước, sau | Mô tả PR |
| Build debug sau khi sửa một dòng ≤ 1 giây với project 10.000 dòng | Bài đo mới. Hiện UNKNOWN |

### G4. Kiểm chứng thực chất (cho phép dùng chữ "verified" trong quảng bá, kèm phạm vi)

| Tiêu chí | Cách kiểm |
|---|---|
| Ít nhất 8 module thật được chứng minh trọn: sắp xếp, tìm nhị phân, heap, hàng đợi vòng, bộ phân tích số, bộ mã hoá base64, bộ đệm LRU, máy trạng thái giao thức | Chạy trong CI, không có hàm `conditional` |
| Chứng minh được có kết thúc với `decreases` | Các module trên đều có |
| Bộ mã hoá SMT đối chiếu với trình thông dịch tham chiếu: 1.000.000 mẫu không lệch | Job tuần |
| Câu hỏi SMT xuất ra được và một bộ giải thứ hai trả lời giống | Job tuần |
| Báo cáo in rõ phần phải tin và phần ngoài phạm vi | Test so nội dung |

### G5. Vận hành được

| Tiêu chí | Cách kiểm |
|---|---|
| Huỷ được một task và đặt hạn cho cả cây task | Test: hết hạn thì mọi socket con đóng |
| Bản release in backtrace có tên hàm khi panic | Test trên Windows và Linux |
| Có log theo mức và số đo của runtime (task, socket, bộ nhớ) | Module `std` và test |
| Đọc file 4 GB với bộ nhớ dưới 64 MB | Test |
| Máy chủ trong `tests/` chạy 1 giờ dưới tải: bộ nhớ và số handle không tăng (72 giờ là việc của T9.3, thuộc G6) | Nhật ký chạy |
| Tiêm lỗi: cấp phát hỏng, mạng đứt, đĩa đầy đều thành `Err` hoặc panic rõ ràng | Test tiêm lỗi |

### G6. Dùng thật (bản 1.0)

| Tiêu chí | Cách kiểm |
|---|---|
| G0 tới G3 và G5 đạt; G4 đạt hoặc tài liệu không dùng chữ "verified" | Liên kết tới bằng chứng từng cổng |
| Chỉ mục gói có chữ ký, `dg` từ chối chỉ mục sai chữ ký | Test |
| Bản phát hành build trên CI, có provenance và SBOM; build lại cho đúng mã băm | Script kiểm |
| Chính sách ổn định, edition, thời hạn vá bảo mật được công bố | Tài liệu |
| Tài liệu tham chiếu phủ toàn bộ ngữ pháp; mọi ví dụ được biên dịch trong CI | Script so với `docs/dungeon-ai-harness/spec/grammar.ebnf` |
| Tám sản phẩm tham chiếu đạt mục 3 | Từng repo hoặc thư mục |
| Một đợt rà soát bảo mật do người ngoài dự án làm, không còn lỗi nghiêm trọng mở | Báo cáo |

## 3. Tám sản phẩm tham chiếu

Mỗi sản phẩm phải có test, bài đo, tài liệu build và tiêu chí vận hành. Không sản phẩm nào được chứa `unsafe:` ngoài lớp bọc thư viện C hoặc C++.

| Sản phẩm | Nền đang có [F] | Tiêu chí vận hành |
|---|---|---|
| Công cụ dòng lệnh (tìm kiếm trong mã) | `std.grep`, `std.ignore` | Quét 1 triệu dòng; kết quả giống ripgrep trên bộ mẫu; khởi động dưới 20 ms |
| Tiện ích hệ thống (sao lưu có kiểm mã băm) | `std.fs`, `std.process` | Ngắt điện giả lập giữa lúc ghi không làm hỏng dữ liệu cũ |
| REST API có cơ sở dữ liệu | `examples/web_todo` (280 dòng) | 72 giờ dưới tải, dừng êm, đổi cấu hình không mất yêu cầu |
| Máy chủ nhiều kết nối (chat WebSocket) | `std.ws`, `task.on_threads` | 10.000 kết nối đồng thời, số đo bộ nhớ mỗi kết nối được công bố |
| Máy chủ game | `examples/game_server`, 1.000 bot | Trễ p99 mỗi nhịp dưới 1/2 khoảng nhịp trong 1 giờ |
| Công cụ lập trình (`dg fmt` viết bằng Dungeon) | `dg-fmt` bản Rust | Trùng từng byte với bản Rust trên mọi file `.dg` trong repo |
| Ứng dụng native có cửa sổ | `examples/raylib_game` (272 dòng) | Chạy 1 giờ không tăng bộ nhớ, đóng mở cửa sổ 100 lần |
| Ứng dụng WASM trong trình duyệt | Backend `wasm32` và JS; chưa có ứng dụng | Chạy trên Chrome, Firefox, Safari; kích thước file được công bố |

## 4. Bằng chứng nào được chấp nhận

| Được | Không được |
|---|---|
| Lượt CI có liên kết và mã commit | "Đã chạy trên máy tôi" không kèm lệnh và kết quả |
| Test nằm trong repo | Mô tả trong tài liệu thiết kế |
| Số đo ghi máy, ngày, độ nhiễu, lệnh | Số đo một lần, không có mức nhiễu |
| Chứng minh ghi rõ giới hạn và giả định | "Đã được chứng minh" không nói phạm vi |
