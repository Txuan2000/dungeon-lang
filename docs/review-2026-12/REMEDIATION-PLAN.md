# Kế hoạch sửa

Mỗi dòng là một commit hoặc PR riêng, có test hồi quy, lùi lại được độc lập. Trạng thái cập nhật ở cuối đợt.

| Thứ tự | Việc | Finding | Mức | Tác động / khả năng xảy ra | Phụ thuộc | Tiêu chí hoàn thành |
|---|---|---|---|---|---|---|
| 1 | ASan cho mọi `tests/panic` và `tests/ffi` | F-04 | P2 | Lỗi bộ nhớ khi panic lọt qua / thấp | Không | CI chạy đủ, không còn danh sách bỏ qua |
| 2 | Vòng lặp sự kiện luôn quay lại sau một số lần đọc | F-06 | P2 | Một client làm chậm server / cao | 1 (đổi runtime C) | Test đo độ trễ của `sleep_ms` khi socket luôn có dữ liệu |
| 3 | `dg verify` không báo đã chứng minh khi không kiểm gì; nêu điều không kiểm; schema và mã lý do | F-02 | P2 | Tin nhầm kết quả / cao với công cụ và AI | Không | `tests/verify` có ca file rỗng, đệ quy, JSON có `schema` |
| 4 | Kiểm IR sau tối ưu trong build debug của compiler và trong bộ test | F-08 | P2 | Biên dịch sai ở release / thấp | Không | `run_all.sh` bản release đi qua `validate` |
| 5 | `std.html`: dựng HTML theo ngữ cảnh | F-03 | P2 | XSS trong ứng dụng / trung bình | Không | Test với các mẫu tấn công |
| 6 | `dg check --json`, `dg symbols --json` | Giao diện cho AI | P2 | Agent phải đọc chữ / cao | Không | Test cố định schema |
| 7 | AI Harness chạy được code, có lời giải mẫu, chạy trong CI | F-05 | P2 | Không đo được năng lực / cao | Không | Mọi lời giải mẫu đạt trong CI |
| 8 | Số thực trên JavaScript | F-07 | P3 | Lệch chữ số cuối / rất thấp | Không | Ca trong `tests/run` |
| 9 | `read` với `max` dưới 4 | F-01 | P3 | Hỏng chữ / rất thấp | Không | Ca trong `tests/run` |
| 10 | Trần dung lượng khi tải và giải nén | F-09 | P3 | Đầy ổ đĩa / thấp | Không | Test với server giả |

Không làm trong đợt này: viết lại frontend, đổi IR, ký từng gói, chạy registry server. Xem `ARCHITECTURE-REVIEW.md`.
