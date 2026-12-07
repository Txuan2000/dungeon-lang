# Kế hoạch giai đoạn 7 — Server game

Chốt 07/12/2026 (người dùng: "đưa server game vào lộ trình giai đoạn 7"). Yêu cầu trong đặc tả: F25–F28, N9, S21
(`docs/Dungeon-dac-ta-va-yeu-cau.md` §13, §14). Phần bị dời ghi thành nợ trong `TIEN-DO.md`.

## Đã có sẵn (không làm lại)

TCP không chặn (một thread giữ 1000 kết nối), `async`/`await` + `task.group` + `task.sleep_ms`, `await` kết quả từ
`std.thread`, TLS client trên Windows, `std.json`, `std.time`, `std.random.secure`, SQLite qua `dng add sqlite`.

## Cần trước: nợ mạng của giai đoạn 5–6 (đợt 0)

Không thuộc giai đoạn 7 nhưng server game không chạy thật được nếu thiếu, nên làm trước hoặc song song đợt 1:

| Nợ | Ghi chú |
| --- | --- |
| UDP | `net.bind_udp`, `send_to`/`recv_from`, không chặn như TCP |
| Linux/macOS | epoll (Linux), kqueue (macOS) thay `poll`; chạy bộ test mạng trên Linux thật (WSL) |
| TLS | TLS trên Linux/macOS (cần thư viện: nhúng hoặc nạp `libssl`/Security.framework); TLS phía server |
| Timeout + DNS | Timeout cho từng thao tác; phân giải tên không chặn |

## Hạng mục giai đoạn 7

| # | Hạng mục | MVP | Dời (nợ) |
| --- | --- | --- | --- |
| 1 | `bytes` (F25) | Kiểu giá trị `bytes` (như `str` nhưng không ràng buộc UTF-8): độ dài, chỉ số, cắt, nối, so sánh, chuyển qua lại với `str`/`list[u8]`; `std.net` có `read_bytes`/`write_bytes` cho TCP, UDP, TLS; đọc/ghi `u8…u64`, `i8…i64`, `f32`, `f64` theo little/big-endian (đọc báo `Err` khi thiếu byte, không panic) | Varint, kiểu đóng gói tự sinh từ `struct` |
| 2 | Executor đa luồng (F26) | `task.run_parallel(n)` (hoặc tùy chọn của `main` async): n thread worker, hàng đợi chia việc; task chỉ được chuyển thread khi thỏa `Send`; I/O mạng dùng chung vòng sự kiện (IOCP/epoll/kqueue); kiểm bằng TSan khi có Linux | Work-stealing tinh chỉnh, ghim task vào nhân |
| 3 | HTTP + WebSocket (F27) | `std.http`: HTTP/1.1 server tối thiểu (request line, header, body theo `Content-Length`, keep-alive) đủ để bắt tay WebSocket và phục vụ file tĩnh; `std.ws`: WebSocket server RFC 6455 (frame text/binary, ping/pong, close, mask từ client, ghép fragment), chạy trên TCP và TLS | HTTP/2, nén `permessage-deflate`, WebSocket client, chunked upload lớn |
| 4 | Tắt êm (F28) | `os.signal_stop()` trả `task.Task` hoàn tất khi nhận Ctrl+C/SIGTERM (Windows: `SetConsoleCtrlHandler`); server mẫu đóng listener, báo client, đợi task xong rồi thoát 0 | SIGHUP reload, tín hiệu khác |
| 5 | Giới hạn mặc định (S21) | Mặc định có trần: header HTTP (vd. 16 KB), frame/message WebSocket (vd. 1 MB), gói UDP, số kết nối, timeout nhàn rỗi; vượt → đóng kết nối + `Err` rõ ràng; nới bằng cấu hình tường minh | Giới hạn tốc độ (rate limit) theo IP |
| 6 | Server game mẫu + đo (N9) | `examples/game_server/`: phòng nhiều người chơi, tick cố định, trạng thái gửi bằng `bytes` qua UDP và WebSocket; client trình duyệt (`--target js` hoặc HTML tĩnh) và bot giả lập; đo 1000 bot trên Linux x64: tick ổn định, không rò bộ nhớ (bộ đếm cấp phát) | Bảng đo trên Windows/macOS |

**Mốc nghiệm thu:** server game mẫu chạy trên Linux x64, 1000 người chơi giả lập trên một máy với tick 20–60 Hz ổn định;
client trình duyệt nối qua WebSocket, client native qua UDP; Ctrl+C tắt êm (exit 0, không mất dữ liệu đã ghi); mọi test
đạt, sanitizer sạch; giới hạn S21 có test cho từng trần.

**Đợt (gợi ý):** 0) nợ mạng giai đoạn 5–6 ‖ 1) `bytes` (độc lập, nhỏ, gỡ chặn lớn nhất); 2) HTTP + WebSocket ‖ tắt êm +
giới hạn; 3) executor đa luồng; 4) server game mẫu + đo trên Linux.

**Câu hỏi để chốt khi bắt đầu:** `bytes` là kiểu mới trong ngôn ngữ hay kiểu trong std bọc `list[u8]` (đề xuất: kiểu
mới, ngữ nghĩa giá trị như `str`, để chép rẻ và dùng được làm khóa `dict`); executor đa luồng là mặc định hay tùy
chọn (đề xuất: tùy chọn, vì chương trình một thread hiện có không cần `Send`).
