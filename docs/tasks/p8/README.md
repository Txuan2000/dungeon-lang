# Việc giai đoạn 8 cho Qwen (code mode)

Kế hoạch và danh sách việc: [docs/KE-HOACH-GIAI-DOAN-8.md](../../KE-HOACH-GIAI-DOAN-8.md), mục "MVP chi tiết".

Qwen không đọc repo và không gọi tool từng bước. Runner [p8.dng](p8.dng) (viết bằng Dungeon) ghép một prompt gồm quy
tắc ([common.md](common.md)), đặc tả việc (`tNN/task.md`), test cố định (`tNN/files/`) và các đoạn code hiện tại cắt
theo anchor. Qwen trả lời đúng một khối ```dng gọi module [edit.dng](edit.dng). Runner chạy khối đó, chỉ cho phép
`import edit`, kiểm mọi thao tác trong bộ nhớ (chỉ file được phép, anchor khớp đúng một lần), chỉ ghi khi tất cả hợp
lệ, cài test, build, chạy test, rồi in báo cáo ngắn. Lần sửa (`--retry`) chỉ gửi thêm câu trả lời và báo cáo trước.

## Bắt đầu

1. Bật model trong một terminal riêng (để chạy suốt): `agent serve`. Lệnh này khởi động llama-server với
   Qwen3.5-4B ở `127.0.0.1:8080` theo `%LOCALAPPDATA%\agent\config.toml`.
2. Build `dng` từ repo (cần bản có chuỗi thô `r"""`): `cargo build -p dng` → `target/debug/dng.exe`.
3. Tạo nhánh riêng cho việc: `git switch -c qwen/p8-t01 main`.
4. Hỏi model và áp kết quả, một lệnh:
   `target/debug/dng run docs/tasks/p8/p8.dng -- ask t01`
5. `KẾT QUẢ: CHƯA ĐẠT` → `... -- ask t01 --retry` (2–3 lần là đủ; quá thì báo Claude).
6. `KẾT QUẢ: ĐẠT` → commit trên nhánh (`git add -A && git commit -m "p8 t01: ..."`), báo Claude "review t01".
   Claude review; đạt thì merge vào `main`, chưa đạt thì ghi `review/t01.md` để đưa lại cho Qwen.

Làm tay (không gọi server): `... -- prompt t01 > prompt.txt`, dán vào giao diện chat của llama-server
(`http://127.0.0.1:8080`), lưu câu trả lời vào `reply.md`, rồi `... -- apply t01 reply.md`.
`... -- check t01` chạy lại lệnh kiểm. Prompt, câu trả lời, báo cáo của lần gần nhất nằm trong `target/qwen-p8/t01/`.

Biến môi trường: `P8_SERVER` (mặc định `127.0.0.1:8080`), `P8_DNG` (dng chạy câu trả lời; mặc định
`target/debug/dng`), `P8_GIT` (thư mục cài Git, mặc định `C:/Program Files/Git`; `run_all.sh` chỉ chạy bằng Git Bash).

## Đợt 1

| Việc | Nhánh tách từ | Ghi chú |
| --- | --- | --- |
| t01 | `main` | std.bin: ghi số nguyên |
| t02 | `main` (sau khi t01 merge) | std.bin: đọc số nguyên, `Reader` |
| t03 | `main` (sau khi t02 merge) | std.bin: f32/f64, `from_str`/`to_str` |
| t04 | `main` (sau khi t01 merge) | TCP `read_bytes`/`write_bytes` (C) |
| t05 | `qwen/p8-t04` | Phía JS của t04; merge cùng t04 |

Prompt các đợt sau được viết khi đợt trước đã merge, vì API thật có thể khác bản kế hoạch.
