# Đề xuất: `async` trên nhiều nhân (F26)

Trạng thái: **cả bốn bước đã duyệt và làm xong** (29/12/2026): `task.on_threads` chạy song song, mỗi thread có socket riêng và chuyển được kết nối cho nhau; `http.serve_threads` phục vụ HTTP trên nhiều nhân.

## Vì sao cần

Kế hoạch giai đoạn 8 hoãn F26 tới khi "có số đo cho thấy một server thật đầy một nhân vì mạng". Nay đã có số đo đó.

Máy đo: Windows x64, 12 nhân; `std.http`, bản release, 64 kết nối giữ mở; bộ tạo tải chạy cùng máy.

| Số vòng lặp độc lập | `/plain` (trả "hello") | `/items` (dựng JSON 50 mục) |
| --- | --- | --- |
| 1 | 19.500 req/s | 5.400 req/s |
| 2 | 40.600 req/s | 10.500 req/s |
| 4 | 76.500 req/s (3,9 lần) | 19.300 req/s (3,5 lần) |

- Một tiến trình dùng 0,98–1,00 nhân rồi dừng ở đó, 11 nhân còn lại không giúp được gì.
- Các dòng 2 và 4 là nhiều tiến trình ở nhiều cổng khác nhau, tức là mức trần của cách "mỗi thread một vòng lặp, không chia sẻ gì". Số là trung bình hai lượt.
- Lời khuyên cũ "cần nhiều nhân thì chạy nhiều tiến trình" chỉ dùng được khi có proxy đứng trước: hai tiến trình `dg` không mở chung một cổng được.

## Đề xuất

**Mỗi thread một executor riêng, task không bao giờ đổi thread.** Mặc định vẫn là một thread; chương trình cũ không đổi hành vi.

```text
fn task.on_threads(n: int, body: fn(int) -> task.Task[T] + Send) -> task.Task[list[T]]
async fn http.serve_threads(n: int, addr: str, make: fn() -> App + Send) -> net.Error
```

- `task.on_threads` mở `n` thread, mỗi thread chạy `body(i)` trên executor của nó. Phải `await` ngay như `task.group`, nên thread không sống lâu hơn nơi gọi.
- `http.serve_threads` nhận kết nối ở một thread rồi chia lần lượt cho các thread. Mỗi thread gọi `make()` để dựng `App` của riêng nó, vì `App` chứa
  closure không `Send`.
- Dữ liệu chung đi qua `thread.channel`. Trạng thái trong bộ nhớ (phòng chơi, phiên) thuộc về một thread.
- Trên JS và wasm: `on_threads` chạy các `body(i)` xen kẽ trên một thread. Kết quả như nhau, không nhanh hơn.

### Vì sao chọn cách này

| Cách | Được | Mất |
| --- | --- | --- |
| **Mỗi thread một executor (đề xuất)** | Không khóa trên đường nóng; task không phải `Send`; code cũ giữ nguyên | Tải lệch thì thread bận không nhờ được thread rảnh |
| Task đổi thread (như Tokio) | Tự cân tải | Mọi task phải `Send`, nên nhiều chương trình đang chạy sẽ không biên dịch được; thêm khóa; mất thứ tự xác định |
| Nhiều tiến trình chung cổng (`SO_REUSEPORT`) | Sửa rất ít | Chỉ Linux chia tải đúng; không chia sẻ được gì |

## Ngoài `unsafe:` có thể gây UB không?

**Không, với điều kiện giữ đủ năm điểm sau.** Mỗi điểm là một việc phải làm và phải có test. Cả năm điểm đã xong ở bước 1, 2 và 3.

1. Trạng thái executor (hàng đợi, timer, task đang treo, bảng socket, epoll/kqueue/IOCP) chuyển thành của riêng từng thread. Hiện chúng là biến toàn cục
   không khóa, an toàn nhờ `dg_exec_only` cho panic khi gọi từ thread khác.
2. Handle của socket, TLS, DTLS, tiến trình con mang số của executor sở hữu. Dùng ở executor khác thì panic. Thiếu điểm này thì cùng một số handle có thể trỏ
   nhầm sang kết nối của người dùng khác.
3. Đánh thức task từ thread khác phải đi vào hàng đợi có khóa của **executor sở hữu task đó** (hiện chỉ có một hàng đợi như vậy).
4. `body` và `T` kiểm `Send` như `thread.scope`; thêm vào đó không cho bắt `task.Task` và `task.Group`, để việc hủy task không chạm vào khung của thread khác.
5. Panic ở một thread kết thúc cả tiến trình với mã 101 như hiện nay. Nó chỉ dọn task của chính thread đó, không chạm vào task đang chạy ở thread khác.

Không thêm `unsafe:` nào cho người dùng, và không thêm `unsafe` Rust.

## Cách nghiệm thu

- `tests/fail/`: bắt `ptr`, `Rc`, `task.Task`, `task.Group` vào `body`; `T` không `Send`; không `await` kết quả.
- `tests/panic/`: dùng socket của executor khác; panic trong một thread.
- `tests/run/`: kết quả giống nhau trên C, Cranelift, LLVM, JS. ASan, UBSan, LSan và TSan xanh trong CI, gồm một server nhiều thread chịu tải.
- Hiệu năng: 4 thread đạt ít nhất 3 lần một thread ở `/plain`; chương trình một thread không chậm hơn quá 2%.

## Chia việc

1. Gom trạng thái executor thành của riêng thread, chưa có API mới. Đo lại một thread; chậm hơn 2% thì dừng và báo lại.
2. `task.on_threads` và các kiểm tra `Send`.
3. Socket có chủ, chuyển kết nối vừa nhận sang thread khác.
4. `http.serve_threads`, ví dụ, tài liệu, số đo.

## Kết quả bước 1

So với `main`, Windows x64, đếm chu kỳ CPU của tiến trình ghim một nhân, 90 lượt xen kẽ, phân vị 10%. Hai bản giống hệt nhau lệch tới ±1%.

| Bài | Chênh lệch |
| --- | --- |
| `std.http`, `/plain` và `/items` | không đo được chênh lệch (dưới 1%) |
| `await` một task trả ngay | 0% |
| Gửi rồi `await rx.recv()` | +1,8% |
| Chỉ gọi `task.sleep_ms(0)` liên tục | +2 đến +3% (khoảng 23 chu kỳ mỗi lần), vượt mức 2% ở riêng bài này |

Bước này tìm ra một lỗi S1 có sẵn: callback C chạy trên thread của thư viện C lọt qua chốt. Đã sửa, xem `DESIGN.md`.

## Kết quả bước 2

- `task.on_threads` đúng như đề xuất. Bắt thẳng `task.Task` là lỗi biên dịch; lọt qua closure giữ trong biến thì `await` nó là panic.
- 4 thread, mỗi thread 300 triệu vòng nhân-cộng: 929 ms, một thread làm một phần tư việc đó mất 850 ms (Windows x64, một lượt đo).
- Chương trình một thread so với bước 1 (Windows x64, chu kỳ CPU, 45 lượt xen kẽ, phân vị 10%): `await` -0,8%, gửi rồi nhận qua kênh +0,4%, `task.sleep_ms(0)` +1,1%, `task.group` hai task +1,6%,
  `task.blocking` -1,8%. Hai bản giống hệt nhau lệch tới 0,8%, nên không bài nào vượt mức 2%.
- Tìm ra một lỗi S1 có sẵn: `task.Task[Rc[..]]` và `array[ptr[..], N]` lọt qua kiểm tra `Send`. Đã sửa trong 0.1.5.

## Kết quả bước 3

- `s.detach()` trả `net.Detached` (`Send`), thread nhận gọi `d.attach()`. TCP, UDP, TLS, phân giải tên, `std.http` và `std.fetch` chạy trong mọi thread của `task.on_threads`.
- Khác đề xuất: DTLS (nên cả `std.webrtc`) và tiến trình con không mở được ở thread phụ, chỉ ở `main`. `TlsConfig` không dùng chung giữa các thread: mỗi thread gọi `net.tls_config`.
- Hỏi đáp HTTP ngắn qua socket thô, 16 kết nối mỗi thread, máy khách chạy cùng tiến trình trên số thread bằng máy chủ (Windows x64, 12 nhân, một lượt đo): 1 thread 33.000–36.000, 2 thread 62.000,
  4 thread 115.000 req/s (3,2–3,5 lần).
- Chương trình một thread so với bước 2 (24.000 lượt hỏi đáp, 25 lượt xen kẽ): phân vị 10% +0,2%, trung vị +0,6%, trong mức nhiễu.
- 400 vòng, mỗi vòng 4 thread bỏ lại socket mở và lần đợi đang treo: số handle và bộ nhớ của tiến trình không tăng (Windows).

## Kết quả bước 4

- `http.serve_threads(n, addr, make)` đúng như đề xuất, thêm `Server.run_threads(n, make)` cho máy chủ có `Options` riêng hoặc tự gọi `close()`/`drain()`, và `App.tls` để mỗi thread có `TlsConfig` của nó.
- Khác đề xuất: không chia lần lượt mà giao kết nối mới cho thread đang giữ ít kết nối nhất. Kết nối giữ mở và WebSocket sống lâu, chia lần lượt sẽ lệch dần khi có kết nối đóng.
- `/plain`, 72 kết nối giữ mở từ 6 thread của máy khách, chạy cùng máy (Windows x64, 12 nhân, hai lượt đo):

| Cách chạy | req/s | So với `run` |
| --- | --- | --- |
| `run` | 21.800–22.400 | 1 |
| `run_threads(1)` | 21.800–22.100 | 1,0 |
| `run_threads(2)` | 42.200–42.400 | 1,9 |
| `run_threads(4)` | 83.200–83.600 | 3,8 |
| `run_threads(8)` | 119.700 | 5,4 (máy khách chiếm các nhân còn lại) |

- Cùng phép đo trên máy của GitHub (`bench/http/run.sh`, workflow `HTTP bench`), nghìn req/s, máy khách chung nhân với máy chủ. Khoảng là hai lượt chạy; máy của GitHub nhiễu, nên chỉ so các dòng trong cùng một cột:

| Thread | Linux x64 (4 nhân) | Linux arm64 (4 nhân) | macOS arm64 (3 nhân, một lượt) | Windows x64 (4 nhân) |
| --- | --- | --- | --- | --- |
| 1 | 84–103 | 67–68 | 56 | 27–42 |
| 2 | 174–203 | 150–158 | 75 | 39–61 |
| 4 | 179–219 | 159–164 | 79 | 49–76 |

  Mức 4 thread hết nhân cho máy khách nên không nói lên giới hạn của máy chủ. Mỗi request một kết nối mới: Linux x64 31–49, Linux arm64 27–36, macOS 12–19, Windows 4–7 nghìn mỗi giây, cũng không tăng theo số thread.
- Mỗi request một kết nối mới: khoảng 8.000 kết nối/giây (`run`: 6.400), không tăng theo số thread; máy khách mạnh hơn đạt 10.000. Lúc đó thread `accept` mới dùng khoảng nửa nhân, nên giới hạn nằm ở
  việc mở và đóng kết nối của Windows và máy khách, chưa phải ở thread `accept`.
- 1.200 vòng mở, chia, bỏ dở bốn request đang treo rồi `drain`: số handle và bộ nhớ của tiến trình không tăng (Windows).
- `main` kết thúc mà chưa gọi `close()` hay `drain()` thì chương trình đợi các thread mãi. `http.serve_threads` tự gọi `drain`.

## Chưa biết

- Giá của việc đọc biến riêng theo thread trên macOS và Linux: chưa đo.
- Trần của thread `accept` khi mỗi request mở một kết nối mới: chưa chạm tới (xem kết quả bước 4).
- Chưa đo trên máy Linux và macOS nhiều hơn 4 nhân.
