# Việc giai đoạn 7 cho Qwen

Kế hoạch và danh sách việc đầy đủ: [docs/KE-HOACH-GIAI-DOAN-7.md](../../KE-HOACH-GIAI-DOAN-7.md), mục "MVP chi tiết".

## Chạy một việc

1. Tạo nhánh riêng cho việc từ `main` (trừ khi ghi khác ở bảng dưới):
   `git switch -c qwen/p7-t01 main`
2. Đưa cho Qwen nội dung `common.txt` rồi nội dung file việc (`t01_bin_put.txt`…), nối liền nhau.
3. Qwen sửa file và commit trên nhánh đó. Không merge, không push.
4. Báo Claude "review t01". Claude đọc diff, chạy lệnh kiểm, kiểm phạm vi file và test.
   - Đạt: Claude merge `--no-ff` vào `main`.
   - Chưa đạt: Claude ghi `review/t01.md`. Đưa file đó cho Qwen ("sửa theo review"), Qwen commit tiếp trên cùng
     nhánh, rồi báo review lại.

## Đợt 1 (prompt đã viết sẵn)

| Việc | File prompt | Nhánh tách từ | Ghi chú |
| --- | --- | --- | --- |
| t01 | `t01_bin_put.txt` | `main` | |
| t02 | `t02_bin_get.txt` | `main` (sau khi t01 merge) | |
| t03 | `t03_bin_float_str.txt` | `main` (sau khi t02 merge) | |
| t04 | `t04_net_bytes_c.txt` | `main` (sau khi t01 merge) | Độc lập với t02, t03 |
| t05 | `t05_net_bytes_js.txt` | `qwen/p7-t04` | Merge cùng t04: test `a57` chỉ đạt ở JS khi có t05 |

Prompt các đợt sau được viết khi đợt trước đã merge, vì API thật có thể khác bản kế hoạch.
