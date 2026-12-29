# Kế hoạch giai đoạn 8 — Server game

Chốt 07/12/2026 (người dùng: "đưa server game vào lộ trình giai đoạn 8"). Yêu cầu trong đặc tả: F25–F28, N9, S21
(`docs/Dungeon-dac-ta-va-yeu-cau.md` §13, §14). Phần bị dời ghi thành nợ trong `TIEN-DO.md`.

## Đã có sẵn (không làm lại)

TCP không chặn (một thread giữ 1000 kết nối), `async`/`await` + `task.group` + `task.sleep_ms`, `await` kết quả từ
`std.thread`, TLS client trên Windows, `std.json`, `std.time`, `std.random.secure`, SQLite qua `dg add sqlite`.

## Cần trước: nợ mạng của giai đoạn 5–6 (đợt 0)

Không thuộc giai đoạn 8 nhưng server game không chạy thật được nếu thiếu, nên làm trước hoặc song song đợt 1:

| Nợ | Ghi chú |
| --- | --- |
| UDP | `net.bind_udp`, `send_to`/`recv_from`, không chặn như TCP |
| Linux/macOS | epoll (Linux), kqueue (macOS) thay `poll`; chạy bộ test mạng trên Linux thật (WSL) |
| TLS | TLS trên Linux/macOS (cần thư viện: nhúng hoặc nạp `libssl`/Security.framework); TLS phía server |
| Timeout + DNS | Timeout cho từng thao tác; phân giải tên không chặn |

## Hạng mục giai đoạn 8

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

## MVP chi tiết — Windows trước, chia việc cho Qwen (07/12/2026)

Người dùng: "lập kế hoạch MVP giai đoạn 8 chi tiết để qwen3 gen và bạn review toàn giai đoạn"; "việc qwen làm trên
1 nhánh riêng, chỉ được merge khi bạn review đạt".

**Người làm.** Qwen3.5-4B chạy cục bộ (ngữ cảnh 16K): làm tốt khi được chỉ rõ *ở đâu* (file, hàm, mẫu để chép), yếu
khi phải tự nghĩ *làm thế nào*. Vì vậy mỗi việc: 1–3 file, chữ ký hàm cho sẵn, chỉ ra một hàm mẫu để chép, test và
output mong đợi viết sẵn trong prompt (test là đặc tả, Qwen không tự tính output). Việc quá sức 4B (sửa executor, đồng
bộ đa luồng, ráp nhiều tầng) ghi "Sonnet" — người dùng quyết người làm khi tới đợt đó.

**Quy trình mỗi việc.**

1. Người dùng tạo nhánh `qwen/p8-tNN` từ `main`, chạy Qwen với `docs/tasks/p8/common.txt` + `tNN_*.txt`.
2. Qwen commit trên nhánh đó (không đụng `main`).
3. Claude review: đọc diff, chạy lệnh kiểm của việc, kiểm phạm vi (chỉ sửa file được giao), kiểm test không bị nới.
   Đạt → merge `--no-ff` vào `main`. Chưa đạt → ghi `docs/tasks/p8/review/tNN.md` (lỗi + chỗ sửa cụ thể) để người
   dùng đưa lại cho Qwen; lặp tới khi đạt.
4. Hết mỗi đợt: Claude chạy toàn bộ suite (cargo, `run_all`, sanitize) trên `main`, rồi push.

**Quyết định đổi so với đề xuất ở trên (để 4B làm được, chờ người dùng chốt):**

- **Dữ liệu nhị phân = `list[u8]`** (đã có, truyền được sang C) + module mới `std.bin`, thay vì kiểu `bytes` mới
  trong ngôn ngữ. Kiểu mới phải sửa parser, check, IR và 4 backend — quá sức 4B. Kiểu `bytes` riêng ghi thành nợ.
- **F26 vẫn chưa cần (chốt lại 25/12/2026).** `examples/game_server` với 1000 bot trong 60 giây trên windows-x64 dùng khoảng nửa nhân, nhịp
  trễ p99 5 ms, nên một nhân còn dư cho quy mô mục tiêu. Executor đa luồng bắt mọi task phải thỏa `Send` và thêm khóa vào đường nóng của mạng,
  tức là chậm và khó dùng hơn cho mọi chương trình. Việc nặng dùng `task.blocking` hoặc `std.thread`; cần nhiều nhân thì chạy nhiều tiến trình.
  Làm F26 khi có số đo cho thấy một server thật đầy một nhân vì mạng.
- **28/12/2026: đã có số đo đó** (`std.http` dừng ở đúng một nhân; bốn vòng lặp độc lập cho 3,5–3,9 lần). Đã làm xong ngày 29/12/2026, không bắt task phải `Send`:
  `docs/THIET-KE-ASYNC-NHIEU-NHAN.md`.
- **F26 (executor đa luồng) dời khỏi MVP.** Mẫu thay thế cho MVP: mô phỏng nặng chạy ở `std.thread`, mạng chạy trên
  executor một thread, nối bằng `await rx.recv()` (đã có).
- **Mốc nghiệm thu MVP trên Windows** (như giai đoạn 6); Linux (epoll, TLS POSIX) vẫn là nợ đợt 0.

**Mốc nghiệm thu MVP:** trên Windows x64, `examples/game_server` chạy: phòng nhiều người chơi, tick 20 Hz; client
trình duyệt nối WebSocket (trang tĩnh do chính server phục vụ qua `std.http`), bot native nối UDP; 1000 bot giả lập
60 giây, tick lệch không quá 10 ms (p99), bộ đếm cấp phát không tăng sau khi bot rời; Ctrl+C → exit 0; mọi giới hạn
S21 có test; toàn bộ suite xanh.

### Danh sách việc

| ID | Việc | File chính | Cần trước | Người làm | Kiểm |
| --- | --- | --- | --- | --- | --- |
| t01 | `std.bin`: ghi số nguyên `put_*` (u8…u64, i8…i64, LE/BE), panic khi vượt phạm vi | `std/bin.dg` (mới), đăng ký module | — | Qwen | `tests/run/b70_bin_put`, `tests/panic/b70_bin_range` |
| t02 | `std.bin`: đọc `get_*` trả `Result`, `Reader` đọc tuần tự | `std/bin.dg` | t01 | Qwen | `tests/run/b71_bin_get` |
| t03 | `std.bin`: `f32`/`f64` (bit qua C), `from_str`/`to_str` (UTF-8 chặt) | `bin.dg`, `dg_rt.h`, `rt.js` | t02 | Qwen | `tests/run/b72_bin_float_str` |
| t04 | `std.net` TCP: `read_bytes`/`write_bytes` (C) | `net.dg`, `dg_rt.h` | t01 | Qwen | `tests/run/a57_net_bytes` (native) |
| t05 | t04 phía JS | `rt.js`, `jsgen/src/lib.rs` | t04 | Qwen | `a57_net_bytes` (cả JS) |
| t06 | TLS: `read_bytes`/`write_bytes` cho `TlsStream` (C + JS) + 1 ca trong `net_tls.rs` | `net.dg`, `dg_rt.h`, `rt.js`, `net_tls.rs` | t05 | Qwen (khó) | `cargo test -p dg --test net_tls` |
| t07 | UDP runtime C: bind, `send_to`, `recv_from` không chặn (Windows + POSIX `poll`) | `dg_rt.h` | t04 | Qwen (khó) | biên dịch + t08 |
| t08 | UDP API Dungeon: `net.bind_udp`, `Udp.send_to/recv_from/local_addr/close`, `Datagram` | `net.dg` | t07 | Qwen | `tests/run/a58_udp` (native) |
| t09 | UDP phía JS (`dgram`) | `rt.js`, `jsgen/src/lib.rs` | t08 | Qwen | `a58_udp` (cả JS) |
| t10 | `task.timeout(ms, t)`: hủy task khi quá giờ (sửa executor) | `task.dg`, `dg_rt.h`, `asynclower`, `rt.js` | — | Sonnet | test mới trong `tests/run` + `async_tasks` |
| t11 | `os.stop_signal()`: Ctrl+C/SIGTERM thành task (Windows `SetConsoleCtrlHandler`, POSIX self-pipe, JS `process.once`) | `os.dg`, `dg_rt.h`, `rt.js` | — | Sonnet | Rust e2e (gửi Ctrl+C) |
| t12 | `std.base64` encode/decode (thuần Dungeon) | `std/base64.dg` (mới) | — | Qwen | vector RFC 4648 |
| t13 | `crypto.sha1(list[u8]) -> list[u8]` qua OS (Windows BCrypt nạp như TLS, JS `crypto`; POSIX `Err` = nợ) — S17: không tự viết thuật toán | `crypto.dg`, `dg_rt.h`, `rt.js` | t03 | Qwen (khó) | vector FIPS 180 |
| t14 | `std.http`: phân tích đầu request (thuần, có giới hạn S21) | `std/http.dg` (mới) | t02 | Qwen | test chuỗi đầu vào, mỗi trần một ca |
| t15 | `std.http`: dựng response (`list[u8]`) | `http.dg` | t14 | Qwen | test so byte |
| t16 | `std.ws`: `accept_key` (RFC 6455 §1.3) | `std/ws.dg` (mới) | t12, t13 | Qwen | vector RFC |
| t17 | `std.ws`: mã hóa/giải mã frame (thuần; mask, độ dài 7/16/64 bit, fragment, trần S21) | `ws.dg` | t02 | Qwen | vector RFC 6455 §5.7 + ca lỗi |
| t18 | `http.serve` + nâng cấp WebSocket + `ws.Conn` (async, giới hạn kết nối, timeout nhàn rỗi) | `http.dg`, `ws.dg` | t05, t10, t15–t17 | Sonnet | Rust e2e (client `tungstenite` dev-dep) |
| t19 | `examples/game_server`: phòng, tick 20 Hz, giao thức `std.bin`, UDP + WebSocket, trang HTML tĩnh | `examples/game_server/` | t09, t11, t18 | Sonnet | chạy tay + t20 |
| t20 | Bot tải 1000 + đo tick p99, bộ đếm cấp phát, Ctrl+C | `crates/dg/tests/game_server_load.rs` | t19 | Sonnet | test (chạy tay, không vào suite mặc định) |
| t21 | Tài liệu: DESIGN, đặc tả §14 (F25 ghi `list[u8]` + `std.bin`), `TIEN-DO.md` | tài liệu | mỗi đợt | Haiku | review diff |

**Đợt:** 1) t01–t05 (nhị phân + TCP bytes); 2) t06–t09 (TLS bytes, UDP) ‖ t12, t13; 3) t10, t11 (Sonnet) ‖ t14–t17;
4) t18; 5) t19, t20; t21 sau mỗi đợt. Prompt viết sẵn cho đợt 1 trong `docs/tasks/p8/`; prompt các đợt sau viết khi đợt
trước đã merge (API thật có thể khác bản kế hoạch).

**Câu hỏi để chốt khi bắt đầu:** `bytes` là kiểu mới trong ngôn ngữ hay kiểu trong std bọc `list[u8]` (đề xuất: kiểu
mới, ngữ nghĩa giá trị như `str`, để chép rẻ và dùng được làm khóa `dict`); executor đa luồng là mặc định hay tùy
chọn (đề xuất: tùy chọn, vì chương trình một thread hiện có không cần `Send`).
