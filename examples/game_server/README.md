# Server game mẫu: Săn ngọc

Nhiều người chơi trong một phòng, server tính 20 lần mỗi giây. Trình duyệt vào qua WebSocket, client riêng vào qua UDP.

```bash
cd examples/game_server
dng run --release
```

Mở <http://127.0.0.1:8080>. Mỗi phòng 50 người, phòng đầy thì mở phòng mới, tối đa 2000 người. Ctrl+C tắt êm.

Cấu hình bằng biến môi trường: `GAME_ADDR` (mặc định `127.0.0.1:8080`), `GAME_UDP` (`127.0.0.1:8081`), `GAME_WEB` (`web`).

## Giao thức (số nguyên big-endian)

| Hướng | Gói | Nội dung |
| --- | --- | --- |
| WebSocket → server | điều khiển | `dx: i8`, `dy: i8` (độ dài tối đa 100) |
| UDP → server | xin vào | `1`, 8 byte 0 |
| server → UDP | cookie | `1`, 8 byte ngẫu nhiên |
| UDP → server | điều khiển | `2`, cookie, `dx: i8`, `dy: i8` |
| server → UDP | đầy | `3` |
| server → WebSocket | chào | `1`, mã người chơi `u32`, cạnh bản đồ `u16` |
| server → tất cả | trạng thái | `2`, nhịp `u32`, số ngọc `u8`, mỗi ngọc `x, y: u16`, số người `u8`, mỗi người `mã: u32`, `x, y, điểm: u16` |

Server chỉ gửi trạng thái tới địa chỉ UDP đã gửi lại đúng cookie, nên không ai mượn được server để dội dữ liệu vào máy khác. Client UDP im lặng
5 giây thì rời phòng.

## Đo tải

```bash
dng run --release bots.dng -- 1000 60
```

Một nửa bot dùng WebSocket, một nửa dùng UDP. `GET /stats` trả số người, độ trễ nhịp và thời gian tính mỗi nhịp trong 60 giây gần nhất.

## Test

```bash
dng test
```
