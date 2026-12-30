# Changelog

Định dạng theo [Keep a Changelog](https://keepachangelog.com/). Phiên bản theo `[workspace.package]` trong `Cargo.toml`.

## [Chưa phát hành]

### Thêm
- `dg` tải zig, bitwuzla, `[c-deps]` và gói theo từng phần 2 MB qua tối đa 8 kết nối. Bị ngắt giữa chừng thì lần chạy sau tải tiếp phần còn thiếu; mã SHA-256 của cả file vẫn được kiểm trước khi giải nén. Máy chủ không hỗ trợ thì tải một kết nối như cũ.

### Sửa
- Trên Windows, cài zig (và tải `[c-deps]`, gói) không còn hỏng với "không đổi tên được thư mục" khi phần mềm diệt virus còn mở file vừa giải nén: `dg` đợi tối đa 2 phút thay vì thử một lần rồi xoá hết.

## [0.1.7] — 2026-12-30

Dùng thẳng thư viện C++ và crate Rust, vẽ đồ hoạ ngay trong thư viện chuẩn, và bộ kiểm sở hữu có thêm một lớp kiểm thứ hai trong lúc phát triển `dg`.

**Cần để ý khi nâng cấp:** struct C cần căn lề trên 16 byte nay chỉ dùng qua `ptr[...]`; trước đây giữ nó theo giá trị trong `list` có thể gây lỗi bộ nhớ.
`==` trên struct C có field không nhập được nay là lỗi biên dịch; trước đây nó bỏ qua các field đó và có thể trả `true` sai.
`array[T, N]` với chỉ số hằng ngoài phạm vi nay không biên dịch được, kể cả ở nhánh không bao giờ chạy tới.
`str` có byte 0 truyền cho `const char*` của C nay panic; trước đây C âm thầm chỉ nhận phần trước byte 0. Có tham số `size_t` theo sau (`strncmp(a, b, n)`) thì vẫn truyền được; độ dài kiểu `int` thì truyền `ptr[u8]`.

### Thêm
- `import rust "semver"` dùng thẳng crate Rust: khai báo trong `[rust-deps]`, không cần viết `extern "C"`, header hay `unsafe:`. Hàm, method, struct, enum, `String`, `Vec`, `Option`, `Result` và iterator đều qua được;
  panic của Rust thành panic Dungeon. Phiên bản khóa trong `rust.lock`; `dg bindgen <crate>` liệt kê chữ ký và phần bị bỏ qua. Chưa hỗ trợ: `async`, closure, trait, hằng, macro, `u128`. Cách cũ qua `[c-deps] cargo = true` vẫn chạy.
- `std.graphics`: cửa sổ, hình vẽ có khử răng cưa, chữ, ảnh, bàn phím và chuột, không cần khai báo thư viện hay viết `unsafe:`. Ví dụ `examples/16_graphics.dg`. Chạy trên Windows và Linux (X11); macOS mới kiểm phần build. Chưa có âm thanh.
- `fs.read_part(path, start, max)` đọc một đoạn của file và `fs.lines(path)` đọc từng dòng, cho file lớn hơn bộ nhớ: đọc 4,3 GB tốn 6 MB bộ nhớ.
- `std.image` đọc và ghi PNG; `std.font` đọc font TrueType (chưa có font CFF, kerning). Cả hai viết bằng Dungeon, chạy được cả khi không có cửa sổ.
- `dg doctor` kiểm tra môi trường không cần mạng (phiên bản, thư mục `~/.dg`, dung lượng trống, zig, bitwuzla, git/gh/node/python/gdb/lldb, `dg.toml`, `dg.lock`); chỉ exit 1 khi có vấn đề thật. `dg toolchain list|install|verify|remove` liệt kê, tải, kiểm toàn vẹn (zig: cả thư mục theo `tree_sha256` ghim sẵn) và gỡ từng thành phần, `remove --unused` dọn bản cũ và file tạm. `dg install` tải trước zig, gói và C dep của project để build offline. `dg update` không có `dg.toml` nhắc `dg self-update`.
- `import cpp "x.hpp" as x` đọc thẳng header C++ (qua `zig c++`), không cần viết hàm bọc tay: hàm, lớp (`ptr[Lop]`, `Lop_new`, `Lop_delete`, `Con_as_Cha`), struct thuần, `enum`, `std::string`, `std::vector` của số và `std::unique_ptr`.
  Mọi hàm sinh ra chỉ gọi được trong `unsafe:`; ngoại lệ C++ được bắt trong lớp bọc và thành `Err`. Chỉ hàm chương trình dùng mới được biên dịch; kết quả cache ở `~/.dg/cache/cpp`, lần đầu đọc một header chậm hơn.
  Chưa hỗ trợ: template, toán tử, `std::map`, `std::function`, biến C++, `--target js`; tham số mặc định phải truyền đủ. `dg bindgen x.hpp` liệt kê phần bị bỏ qua. Mới chạy thử trên windows-x64 và linux-x64 (`tests/ffi/13_import_cpp`).
- `import c` nhập biến toàn cục (`extern int counter;`) thành hàm trả con trỏ: `unsafe:` rồi `lib.counter().read()`, `.write(v)`; mảng dùng `.offset(i)`.
- `import c` nhập tham số mảng nhiều chiều (`int m[3][4]` → `ptr[i32]`), tham số `volatile T*`, struct packed và struct có bitfield (giữ, truyền, trả cả struct), hàm trùng từ khóa (`match` → `match_`), và
  macro mà chỉ C tính được (`sizeof`, tràn số không dấu, dịch phải số âm).
- `import c` sinh hàm đọc ghi cho bitfield, field packed, thành viên của struct ẩn danh và biến `volatile`: `lib.Bits_get_a(b)`, `lib.Bits_set_a(b, 3)`, `lib.interrupts_get()`. Giá trị không vừa bitfield
  và chỉ số ngoài mảng thì panic. `lib.Bits_zero()` tạo struct toàn số 0.
- `import c` đặt tên cho struct/union không tên: field `data` của `Event` có kiểu `Event_data`, nên viết được `e.data.key`.
- Tham số `T*` của hàm C nhận cả `ptr[T]`, nên con trỏ C trả về truyền lại được cho C. `const char*` nhận cả `ptr[u8]`, để đưa dữ liệu nhị phân cho C.
- Dùng một khai báo C không nhập được thì lỗi nói nguyên nhân và mẫu hàm bọc C. `dg build`, `check` và `verify` ghi chú khi header của project có khai báo như vậy; `dg bindgen x.h` liệt kê tất cả.
- `import c` một header C++ hướng dẫn cách bọc bằng `extern "C"`. Thiếu mã của hàm C lúc link thì nói tên hàm và chỗ cần thêm, thay vì báo lỗi nội bộ.
- `dg test` chạy cả `@test` trong các module của project mà file được import; tên in ra và bộ lọc có kèm đường dẫn module. Test trong gói `[deps]` không chạy.
- `dg run|build|check|test|verify file.dg` với file nằm trong `src/` của một project dùng `dg.toml` của project đó (`[c-deps]`, `[deps]`, `[host-deps]`).
- Đọc hoặc ghi `array[T, N]` bằng chỉ số hằng ngoài phạm vi (`a[10]` khi `N` là 5, `a[-1]`, hằng của header C) là lỗi biên dịch; trước đây chương trình build được rồi panic khi chạy.
- `dg lsp` gợi ý theo ngữ cảnh, kể cả khi dòng đang gõ hoặc file chưa đúng cú pháp: biến và tham số trong phạm vi (kèm kiểu), module đã import, thuộc tính sau `@`, module sau `import` và `import std.`,
  `requires`/`ensures`/`invariant`, `pass`, `dict`, `array`, `ptr`... Sau dấu chấm chỉ hiện thành viên đúng của giá trị, không còn danh sách chung.
- Extension VS Code có mẫu cú pháp: gõ `fn`, `struct`, `match`, `for`, `test`... rồi Tab.
- Extension VS Code 0.3.0: công cụ AI (Claude Code, Copilot, Cursor, máy khách MCP bất kỳ) điều khiển được trình soạn thảo qua hai công cụ `dungeon_api` và `dungeon_run`: tìm kiếm bằng LSP, sửa mã, chạy `dg`, cấu hình, debug.
  Mặc định tắt; bật bằng lệnh **Dungeon: Enable AI Tools**.
- `net.tls_connect_crl(addr, server_name, ca_pem, crl_pem)` và `fetch.Request.crl_pem`: từ chối máy chủ có chứng chỉ bị thu hồi, theo danh sách (CRL) do chương trình đưa vào. Thiếu danh sách, hết hạn hay sai chữ ký cũng từ chối.
- `fetch.Request.check_revoked`: tự tải danh sách thu hồi từ địa chỉ ghi trong chứng chỉ, kể cả danh sách chia nhỏ như của Let's Encrypt. Mặc định tắt. Kèm `TlsStream.sent_certificates()` và
  `crypto.certificate_revocation_urls(der)`.
- `task.catch_panic(fn(): work())` trả `Result[T, str]`: panic bên trong chỉ dừng phần việc đó cùng các task nó gọi, giải phóng mọi giá trị của chúng, và chương trình chạy tiếp. Gồm cả panic trong
  `task.blocking`. Trên bản release, phần tính toán trong các bài đo không chậm đi; mỗi lần bọc tốn khoảng 0,7 µs, lời gọi `async` có nhường chậm hơn khoảng 4%. Không dùng thì như cũ.
- `http.App.catch_panics()`: handler, middleware, hàm stream hay hàm WebSocket bị panic thì chỉ request đó hỏng (500), server chạy tiếp.
- `dg publish --submit`: tải gói lên bản phát hành GitHub trong `--url` rồi mở pull request vào registry, qua `gh` của người dùng. Không có cờ này thì vẫn không gửi gì đi.
- Hết bộ nhớ lúc gọi một `async fn` nay báo đúng dòng gọi; trước đây bản release in dòng của lần cấp phát trước đó.
- `dg build --verify`, hoặc `[build] verify = true` trong `dg.toml`: chứng minh hợp đồng và `@no_panic` trước khi build. Phản ví dụ làm chương trình panic thật thì không build; điều chưa
  kết luận được thì cảnh báo và vẫn build.

### Sửa
- Mã C của `dg emit-c` kiểm chỉ số từ trái sang phải với mọi trình dịch C. Trước đây, khi hai chỉ số trong cùng một lệnh đều sai, gcc báo chỉ số bên phải còn clang báo bên trái.
- Nhiều tiến trình `dg` cùng đọc một header C lần đầu không còn ghi đè file của nhau. Trước đây binding có thể thiếu khai báo mà không báo gì, và bản thiếu được lưu vào cache. Zig lỗi vì công cụ thì `dg` thử lại rồi báo lỗi.
- Hàm C nhận `va_list` báo đúng nguyên nhân trên Linux x64.
- Macro chuỗi ghép (`"a" "b"`) làm hỏng cả binding của header.
- `dg build -g`: breakpoint ở câu lệnh đầu của hàm dừng trước khi tham số có giá trị, nên Visual Studio và VS Code báo "optimized away". Nay thấy đúng giá trị tham số.
- Extension VS Code trên Windows khởi động được `dg` cài bằng npm (`dg.cmd`); trước đây chỉ tìm thấy `dg.exe`. Extension có icon riêng cho Marketplace và cho file `.dg`.

## [0.1.6] — 2026-12-29

`async` và máy chủ HTTP chạy được trên nhiều nhân. Chương trình cũ không đổi hành vi: mặc định vẫn là một thread.

**Cần để ý khi nâng cấp:** `http.App` có thêm một field nội bộ; mã tự dựng `App(..)` thay vì gọi `http.app()` phải đổi sang `http.app()`.

### Thêm
- `task.on_threads(n, body)`: chạy `body(0)` tới `body(n - 1)` song song trên `n` thread, mỗi thread có vòng lặp `async` riêng, rồi trả các kết quả theo thứ tự: `let sums = await task.on_threads(4, async fn(i): await work(i))`.
  `body` và kết quả phải là `Send`, các thread trao đổi qua `thread.channel`. Tiến trình con, DTLS (`std.webrtc`), tín hiệu dừng và bàn phím chỉ dùng được trên thread của `main`. Trên JS và wasm các `body(i)` chạy xen kẽ trên một thread, kết quả như nhau.
- Socket trong `task.on_threads`: TCP, UDP, TLS, phân giải tên, `std.http` (`Server.run`) và `std.fetch` chạy được trên mỗi thread. Socket và `TlsConfig` thuộc thread tạo ra chúng; dùng ở
  thread khác là panic. Thân của một thread kết thúc thì socket nó chưa đóng bị đóng, trước khi `on_threads` trả kết quả.
- `net.Stream.detach()` và `net.Detached.attach()`: chuyển một kết nối sang thread khác, ví dụ một thread `accept` rồi chia kết nối cho các thread còn lại qua `thread.channel`.
- `http.serve_threads(n, addr, make)` và `Server.run_threads(n, make)`: máy chủ HTTP/1.1, HTTP/2 và WebSocket trên `n` thread. Mỗi thread gọi `make()` để dựng `App` riêng; dữ liệu chung đặt trong `Arc[T]`. Kết nối mới tới thread
  đang giữ ít kết nối nhất; `max_connections` tính cho cả server; `close()` và `drain(ms)` dừng mọi thread. Trên JS một `App` phục vụ tất cả.
- `App.tls(config)`: phục vụ HTTPS bằng cấu hình đặt trong `App`, thay cho `Options.tls`; cần cho `run_threads`, nơi mỗi thread phải có `TlsConfig` riêng.

### Sửa
- Chuỗi gọi khi panic có số dòng cả ở khung của lambda `async fn` và của hàm dùng như giá trị (`xs.map(pick)`).

## [0.1.5] — 2026-12-29

Bản vá bảo mật: bốn lỗi dưới đây có trong bản 0.1.4 và các bản trước đó. Nên nâng cấp; chương trình có callback chạy trên thread của thư viện C phải được build lại.

### Bảo mật
- `task.Task[Rc[..]]` và `array[ptr[..], N]` không còn chuyển được sang thread khác; trước đây trình biên dịch bỏ sót hai kiểu này, nên hai thread có thể cùng sửa một bộ đếm tham chiếu không khóa (có thể hỏng bộ nhớ).
- Callback mà thư viện C gọi trên thread của nó không còn chạm được vào vòng lặp `async`: `net.listen`, `net.udp_bind`, `net.tls_config` ở đó nay panic; trước đây chúng ghi vào bảng nội bộ không khóa (có thể hỏng bộ nhớ).
- `dg` không còn dùng `./.dg-cache` khi thư mục người dùng không ghi được: một repo lạ có thể kèm sẵn thư mục đó và khiến `dg` chạy chương trình bên trong. Cache khi ấy nằm trong thư mục tạm, chỉ người dùng hiện tại vào được. Container không có cả hai phải đặt `HOME`.
- `dg self-update` từ chối file có chữ ký thật nhưng không đúng phiên bản mà registry báo, nên registry bị chiếm không thể đưa người dùng về một bản cũ còn lỗi.

### Sửa
- `dg <lệnh> --help` in cách dùng của riêng lệnh đó; trước đây `dg new --help` tạo một project tên `--help`. Tên project không còn được bắt đầu bằng `-`.
- `dg --help` liệt kê cách thêm gói Dungeon: `dg add @chủ/tên`, `--path` và `--git`.
- Dùng `std.thread` với `--target js` nay báo lỗi nêu đúng `js` thay vì `wasm32`.
- Vượt biên trong `v[i] = giá_trị` (kiểu như `str`, `list`) và `match v[i]:` nay báo đúng dòng; trước đây thông báo thiếu vị trí hoặc chỉ sang dòng khác.

## [0.1.4] — 2026-12-28

Bản vá các lỗi tìm được khi rà soát bảo mật và tính đúng của trình biên dịch, trong đó có hai lỗi bảo mật trên Windows (`app.files` trả file ẩn, `fs.remove_all` xoá nhầm thư mục). WebRTC có âm thanh và hình ảnh. Nên nâng cấp từ `0.1.3`.

**Cần để ý khi nâng cấp:** `webrtc.Options` có thêm field `tracks`; mã tự dựng `Options(..)` thay vì gọi `webrtc.options()` phải thêm `tracks=[]`.

### Thêm
- `std.webrtc` gửi và nhận âm thanh, hình ảnh với trình duyệt: khai `Options.tracks` bằng `audio()` (Opus), `video()` (VP8), `video_h264()`, rồi dùng `send_frame` và `next_frame` với khung đã nén. Gói mất được xin lại, có `ask_keyframe`, `keyframe_wanted` và `quality` (tỉ lệ mất, độ trễ).
  Module không nén hay giải nén, một khung dài tối đa 1 MiB; chưa có simulcast, ước lượng băng thông và đổi track giữa cuộc gọi.
- `dg build --release --incremental`: dịch bản release theo từng khối và nhớ lại khối không đổi. Với chương trình 730 nghìn dòng LLVM IR, mỗi lần sửa còn 3–6 giây thay vì khoảng 60 giây, lần đầu 24 giây.
  Đổi lại, phần tính toán dùng nhiều hàm của thư viện runtime có thể chạy chậm hơn tới khoảng 30% (đa số bài đo không đổi), nên bản phát hành vẫn nên dùng `--release` thường. Chương trình nhỏ được dịch như cũ.

### Đổi
- `dg build --release` nhanh hơn khoảng 8% với chương trình lớn, vì không còn mang thông tin gỡ lỗi không dùng tới qua LLVM.
- Biến cục bộ và tham số `owned` được chuyển thay vì sao chép sâu ở lần dùng cuối (`xs.push(row)`, `[node]`, `d[k] = row`). Dựng cấu trúc lồng nhau dần không còn tốn chi phí bậc hai: 2000 tầng từ 105 ms còn dưới 1 ms.

### Sửa
- `dg` thử tải lại tối đa hai lần khi mạng lỗi tạm thời (mất phân giải tên, đứt kết nối, máy chủ trả 5xx) thay vì hỏng ngay cả lần build. Lỗi 4xx, sai mã băm và hết giờ chờ vẫn dừng ngay.
- `std.sqlite`: việc nhường lượt ghi nay có tác dụng cả giữa hai chương trình khác nhau cùng ghi một file (cùng người dùng, cùng máy); trước đây một bên có thể đợi hết 5 giây rồi nhận lỗi 5.
- Trên Windows, chương trình con chạy được trong thư mục dài hơn 258 ký tự khi ổ đĩa có tên ngắn 8.3 (thường là ổ C). Ổ không có thì vẫn báo lỗi, vì Windows không có cách nào khác.
- `dg build` và `dg run` dùng lại mã cũ khi chỉ sửa một header C nằm trong header được `import c` (ví dụ `lib.h` gọi `a.h`, sửa `a.h`). Cả bản debug lẫn release đều bị.
- Rò bộ nhớ khi `?` thoát sớm, hoặc task bị huỷ ở `await`, giữa một danh sách, struct, dict hay lời gọi có phần tử trước đó đã tính xong: `[a(), b(), c()?]`.
- Trình biên dịch chạy mãi với hàm hoặc kiểu generic tự gọi lại với tham số lớn dần (`f[list[T]]` trong `f[T]`); nay báo lỗi.
- Trên Windows, `app.files` của `std.http` trả cả file ẩn khi hỏi bằng tên ngắn 8.3 (`GIT~1/config`), cả bản native lẫn JavaScript; nay trả 404.
- Trên Windows, `fs.remove_all("thư_mục/. ")` (có dấu cách hoặc thêm dấu chấm sau `.`, `..`) xoá chính thư mục đó; nay bị từ chối như `.` và `..`.
- Object hỏng trong cache (rỗng hoặc toàn số 0, thường do mất điện) được dịch lại thay vì làm mọi lần build sau đó hỏng. Bản `dg` mới không dùng lại object của bản cũ.
- `dg.lock` có `sha256` không phải 64 ký tự hex bị từ chối, và tên gói phụ thuộc trong index của registry được kiểm như trong `dg.toml`.
- Task còn đợi một kênh mà `main` giữ `Sender` không còn làm chương trình thoát mã 101 với "kênh đã đóng" khi `main` xong; nó bị huỷ như mọi task còn treo.
- `std.webrtc`: sau khi mất gói, kênh dữ liệu nhận từ Chrome có thể tụt xuống khoảng 6 gói mỗi giây và trông như treo, vì gói lấp chỗ trống bị xác nhận chậm 200 ms. Nay được xác nhận ngay như RFC 9260 quy định.
- `std.webrtc` qua TURN: khi máy chủ còn giữ chỗ cũ của cùng địa chỉ (mã 437), `offer`/`answer` trả chỗ đó rồi xin lại thay vì báo lỗi ngay.
- Đích JavaScript: các task ngủ bằng `task.sleep_ms` thức đúng thứ tự như bản native kể cả khi máy bận. `task.sleep_ms(0)` không còn mất khoảng 15 ms mỗi lần trên Windows.
- Đích JavaScript và WASM: `json.parse` nhận tối đa 256 tầng lồng nhau (trước là 512, có thể tràn ngăn xếp); sâu hơn thì trả `Err`. Bản native vẫn 512.

## [0.1.3] — 2026-12-27

WebRTC đi được qua TURN, regex có lớp Unicode, `std.html`, và các lỗi tìm được khi rà soát mã nguồn. Nên nâng cấp từ `0.1.2` nếu dùng `async`, `std.sqlite` nhiều kết nối, hay `dg verify`.

**Cần để ý khi nâng cấp:** `dg verify` nay exit 1 khi file không có gì để chứng minh; script CI dựa vào exit 0 ở trường hợp đó phải sửa lại.

### Thêm
- `std.webrtc` đi qua máy chủ TURN khi hai bên không nối thẳng được: `Options.turn` nhận `turn:` (UDP), `turn:...?transport=tcp` và `turns:` (TLS); `Options.relay_only` chỉ đi qua TURN và không để lộ địa chỉ của mình.
  Phần giao thức nằm ở `std.turn`, không đụng tới socket.
- `std.regex`: `\p{..}` và `\P{..}` với mọi loại và hệ chữ của Unicode 17 (`\p{L}`, `\p{Lu}`, `\p{Han}`), `\A`, `\z`, và cờ ở giữa mẫu (`(?i)`, `(?i:..)`, `(?-i)`). `std.grep` nhận cùng cú pháp; `\A` và `\z` ở đó là đầu và cuối dòng.
- `std.unicode`: các khoảng mã của một loại hoặc hệ chữ Unicode.
- `std.html`: dựng HTML từ dữ liệu lạ mà không bị chèn mã. `text`, `attr`, `tag` và `json_data` thoát đúng cho từng chỗ, thuộc tính URL chỉ nhận `http`, `https`, `mailto`, `tel` và đường dẫn tương đối; `raw` là lối duy nhất không thoát.
- `dg check --json`: lỗi, cảnh báo, vị trí và cách sửa dạng JSON. `dg symbols <file> --json`: các hàm, kiểu và field theo dạng `DocumentSymbol` của LSP.
- `dg verify --json` có `schema`, `not_checked`, `recursive` và mã lý do `unsupported_code`.
- Trên Windows, `std.fs`, `std.sqlite` và chương trình của `std.process` dùng được đường dẫn dài hơn 260 ký tự mà không cần chỉnh Windows. Riêng thư mục làm việc của chương trình con vẫn không quá 258 ký tự: Windows không cho, nay báo lỗi rõ.

### Sửa
- `std.webrtc`: kết nối do Dungeon gọi (`offer`) hỏng khi trình duyệt bắt tay trước lúc `accept` nhận được answer. Bản 0.1.2 có lỗi này.
- Một task đọc dữ liệu luôn có sẵn (socket nhanh, tiến trình con, bàn phím) không còn làm các task khác và `sleep_ms` đứng yên. Đo được trước đây: trễ tới 455 ms, nay khoảng 10 ms.
- `dg verify` không còn báo `"verified": true` và exit 0 cho file không có gì để chứng minh (nay exit 1), và chạy được với module không có `main`.
- `read(max)` với `max` nhỏ hơn 4 không còn làm hỏng ký tự nhiều byte.
- JavaScript in vài số thực (như `1e15 + 0.3`) lệch chữ số cuối so với bản native.
- `std.sqlite`: khi hai kết nối trong cùng chương trình ghi liên tục vào một file, một bên có thể bị bỏ đói tới hết 5 giây rồi nhận lỗi 5 (`database is locked`). Nay bên đợi quá nửa giây được nhường lượt. Bản 0.1.2 có lỗi này.
- Panic trong thread nền (`task.blocking`, `std.pool`) đọc một biến của executor mà không đồng bộ: tranh chấp dữ liệu, dù giá trị đọc được bị bỏ đi. Bản 0.1.2 có lỗi này.
- Hai lần build đầu tiên chạy song song không còn làm một bên bỏ bộ link riêng và in ghi chú "linker riêng không link được".
- Tải gói dừng ở 1 GiB và giải nén dừng ở 4 GiB, thay vì ghi tới khi đầy ổ đĩa.

## [0.1.2] — 2026-12-26

Thư viện đủ để viết một công cụ dòng lệnh dài hơi, và `dg verify` để chứng minh hợp đồng của hàm. Nên nâng cấp từ `0.1.1`: bản đó có hai lỗi đọc sai bộ nhớ từ code an toàn, và mỗi lệnh `dg` trên Windows chậm khoảng 6 giây (xem mục Sửa).

### Thêm
- `fetch.stream(r)`: nhận response dần khi server còn đang gửi, đọc theo khối, theo dòng hoặc theo sự kiện SSE; `close()` ở task khác hủy giữa chừng.
- `process.start(..)`: chương trình con chạy song song, ghi stdin và đọc stdout/stderr dần, đợi có hạn, giết cả cây tiến trình.
- `os.interrupt()` đợi từng lần bấm Ctrl+C, `os.pid()`, `os.temp_dir()`, `fs.real_path(path)`.
- Terminal: `std.term` (đọc từng phím cùng lúc với việc `async` khác, kích thước cửa sổ, trả terminal về như cũ kể cả khi panic hay tràn ngăn xếp), `std.keys` (giải mã phím),
  `std.editor` (soạn dòng có lịch sử, gợi ý, hoàn tác), `std.width` (độ rộng ký tự).
- `crypto.aes_gcm_seal`, `crypto.aes_gcm_open` (AES-128/256-GCM, thời gian không phụ thuộc dữ liệu) và `std.base64`.
- `std.sqlite`: SQLite 3.54.1 có FTS5, không cần `unsafe` hay `[c-deps]`. `dg add sqlite` cũng bật FTS5.
- `std.dtls`: DTLS 1.2 (mbedTLS) cho WebRTC, thuần gói tin, chứng chỉ tự ký, kiểm fingerprint.
- `std.webrtc`: kênh dữ liệu WebRTC nói chuyện thẳng với trình duyệt hay điện thoại (`answer`, `offer`), kèm `std.ice`, `std.sctp`, `std.sdp`. Không có âm thanh, hình ảnh và TURN.
- `std.ignore` (duyệt cây thư mục theo `.gitignore`), `std.globs` (khớp glob, nhiều mẫu một lượt), `std.grep` (tìm nội dung file song song).
- `fs.entries(path)`: các mục trong thư mục kèm loại, kích thước, giờ sửa trong một lần hỏi hệ điều hành.
- `net.local_ips()` và `net.resolve("tên:cổng", ms)`.
- `std.regex` hiểu lớp POSIX trong ngoặc vuông: `[[:alpha:]]`, `[^[:space:]]`.
- `std.yaml` (YAML 1.2), `std.qr` (mã QR ra SVG hoặc terminal), `std.diff` (diff theo dòng, `unified`, tỉ lệ giống nhau).
- Hàm trả về được `ref struct` có field `ref` (`fn view(xs: list[str]) -> View`), kể cả trong tuple, qua method và trait. View mượn từ tham số mượn duy nhất của hàm; nguồn bị đóng băng tới khi view không còn dùng.
- Biến `var` giữ view gán lại được bằng view cùng nguồn (`c = skip(c, 1)`), và field `ref` tạo được từ field `ref` của view khác (`Cursor(text=c.text, ..)`).
- Trang npm của ba gói `@dungeon2k/dng*` có liên kết tới kho mã nguồn và nơi báo lỗi.
- `@no_panic` trước một hàm: compiler báo lỗi cho mọi thao tác nó không chứng minh được là không panic, kể cả trong hàm được gọi, kèm cách sửa. Không bao gồm hết bộ nhớ và hết ngăn xếp.
- Hợp đồng: `requires`, `ensures` (với `result`, `old(x)`) ở đầu hàm và `invariant` ở đầu vòng lặp. Luôn được kiểm lúc chạy, ở debug lẫn release và mọi backend; `@no_panic` dùng chúng để suy luận.
- `dg verify [--json]`: chứng minh hợp đồng, chỉ số trong biên, không tràn số, không chia cho 0 cho mọi đầu vào bằng bộ giải Bitwuzla (tự tải lần đầu, khoảng 6 MB). Điều kiện sai thì in phản ví dụ và chạy thử nó để xác nhận là lỗi thật. Hàm còn dựa vào hàm được gọi chưa chứng minh được báo riêng là "còn giả định" (`conditional`) và lệnh exit 1.

### Sửa
- Trên Linux, `dg run` và `dg build` khi chương trình cũ còn đang chạy không còn báo "Text file busy" rồi phải link lại bằng zig: file mới thay chỗ file cũ, chương trình đang chạy không bị ảnh hưởng.
- **An toàn bộ nhớ (Linux, macOS):** tên file, tham số dòng lệnh, biến môi trường không phải UTF-8 từng vào thẳng `str`, nên duyệt ký tự của chuỗi kết thúc bằng một ký tự dở có thể đọc quá biên một byte. Nay byte hỏng thành `\u{FFFD}`, như dữ liệu đọc từ tiến trình con và socket. Bản 0.1.1 có lỗi này.
- Trên macOS, đóng cửa sổ terminal (`SIGHUP`) hay Ctrl+C có thể làm chương trình có tiến trình con hoặc dùng `std.term` chết vì gọi địa chỉ 0 thay vì dọn dẹp rồi thoát.
- Trên Linux và macOS, `SIGTERM` gửi tới chương trình đang nghe Ctrl+C (`os.interrupt()`, hoặc lần hai sau `os.stop_signal()`) kết thúc luôn các tiến trình con đang chạy; ống nối với tiến trình con trên Linux không còn lọt sang tiến trình con khác tạo cùng lúc.
- **`async` không còn bị bỏ đói:** khi thread nền hay chương trình con báo về liên tục, hoặc một task lặp `task.sleep_ms(0)`, các `sleep_ms`, thời hạn và socket khác từng đứng yên cho tới khi hết dồn dập. Bản 0.1.1 có lỗi này.
- **Mỗi lệnh `dg` trên Windows chậm khoảng 6 giây** từ ngày thứ hai sau khi cài: việc dọn cache mỗi ngày một lần lại chạy ở mọi lệnh. Bản 0.1.1 có lỗi này.
- `std.regex`: `[[:alpha:]]` và `[a&&b]` trước đây bị hiểu sai mà không báo; nay cái đầu được hỗ trợ, cái sau là lỗi biên dịch mẫu.
- Chạy bằng JavaScript, chương trình `async` thoát ngay khi `main` xong, như bản native; trước đây một task nền lặp mãi hay đang `sleep_ms` lâu giữ nó chạy tiếp. `os.exit(0)` gọi từ task nền không còn thoát với mã 101.
- Chạy bằng JavaScript, `io.read_line()` không còn đợi hết stdin mới trả dòng đầu tiên.
- `scripts/install.ps1` không còn lỗi khi Windows chưa kịp nhả file chương trình vừa chạy xong.
- `dg verify` chọn số bộ giải chạy cùng lúc theo RAM còn trống và để hệ điều hành ép trần 2 GB mỗi bộ giải; trước đây máy nhiều CPU có thể hết RAM. Bộ giải hết bộ nhớ được báo riêng, không lẫn với hết giờ.
- **An toàn bộ nhớ:** code an toàn có thể đọc bộ nhớ đã giải phóng qua `ref struct` có field `ref`: gán view cho biến sống lâu hơn nguồn, trả view nằm trong `ref struct` khác, trả view từ lambda hay `async fn`, sửa view lồng qua `inout`, hoặc sửa nguồn trong chính lời tạo view. Nay là lỗi biên dịch. Bản 0.1.1 có lỗi này.

## [0.1.1] — 2026-12-26

Bản đầu tiên không còn nhãn alpha. Nên nâng cấp từ `0.1.0-alpha.3`: bản đó có hai lỗi đọc bộ nhớ đã giải phóng (xem mục Sửa).

### Thêm
- `dg build -g --release` trên Windows, Linux và macOS dùng backend LLVM: debugger thấy đúng tên hàm, biến, field như trong file `.dg`.
- `fetch.client()`: giữ kết nối giữa các request, dùng HTTP/2 khi server hỗ trợ; `max_connections` giới hạn số kết nối HTTP/1.1 tới một server (mặc định 64).
- `null_cfn()` và `==`, `!=` cho con trỏ hàm C `cfn(..)`.
- `import c` nhập macro là biểu thức số thực, so sánh, `&&`, `||`, `!` và `?:`.
- Panic "hết bộ nhớ" in dòng đã cấp phát.
- `net.TlsConfig.revoke(crl_pem)`: máy chủ từ chối máy khách có chứng chỉ đã bị thu hồi, đổi được danh sách khi đang chạy.
- `std.http` phục vụ HTTP/2 (ALPN khi có TLS, hoặc khách gửi thẳng khi không có TLS); handler không phải sửa.
- `[c-deps]` nhận nguồn C++ (`.cpp`, `.cc`, `.cxx`) qua lớp bọc `extern "C"`; libc++ được link sẵn.
- `std.ws`: WebSocket phía máy chủ (RFC 6455) qua `app.ws(..)`, trên TCP và TLS, có kiểm tra `Origin` và giới hạn mặc định.
- Mẫu `examples/game_server`: nhiều phòng, 20 nhịp mỗi giây, trình duyệt qua WebSocket và client qua UDP; `bots.dg` để đo tải.
- `Rc.replace(v)`/`Arc.replace(v)`: đặt giá trị mới và lấy giá trị cũ ra mà không copy.
- `task.blocking(fn(): ...)`: chạy việc nặng trên thread nền, các task khác vẫn chạy (tối đa 64 việc cùng lúc).
- `os.stop_signal()`: đợi Ctrl+C/SIGTERM để tắt êm; tín hiệu thứ hai giết chương trình. `dg run` không còn thoát trước chương trình con khi nhận Ctrl+C.
- `process.run_with(cmd, args, options())`: thư mục làm việc, biến môi trường, dữ liệu cho stdin và thời hạn.
- `std.fetch`: HTTP client `http`/`https` có chuyển hướng, thời hạn và giới hạn kích thước.
- `std.toml` (TOML 1.0) và `std.regex` (thời gian tuyến tính, không bị ReDoS).
- `crypto.sha256`, `crypto.hmac_sha256`, `crypto.hex`.
- `fs.write_bytes`, `fs.append_bytes`, `fs.remove_all`, `fs.walk`, `fs.glob`, `fs.is_link`; `path.match_name`.
- Mẫu nhiều vế `A(x) | B(x) => ...`; variant của enum ở module khác viết trần được trong `match`.
- Tên hàm và tên variant dùng được như giá trị: `xs.map(double)`, `r.map_err(Bad)`.
- `==`, `!=` cho `list`, `dict`, tuple, `array`, struct, enum; `<`, `>` và `sort` cho `list`, tuple, `array`.
- `Option`: `is_some`, `is_none`, `unwrap_or`, `expect`, `map`, `and_then`, `ok_or`. `Result`: `is_ok`, `is_err`, `unwrap_or`, `ok`, `map`, `map_err`.
- `Server.drain(ms)`; `http.serve` tự tắt êm khi nhận tín hiệu dừng.
- Trait và kiểu của module khác dùng được trong bound và `impl`: `fn f[T: shape.Shape]`, `impl shape.Shape for shapes.Square`.
- Editor: hiện kiểu suy ra (inlay hint); đổi tên method của trait cùng mọi `impl`, alias của `import`, và module cùng file của nó; gợi ý method theo bound trong hàm generic; phân tích được giữ lại giữa các lần hỏi.
- Script build: khi script xong, quá giờ hoặc `dg` bị Ctrl+C, mọi tiến trình nó tạo ra đều bị dừng; giới hạn bộ nhớ có cả trên macOS.
- `process.run_timeout` trên Linux/macOS: Ctrl+C ở terminal tới được tiến trình con.
- File tĩnh của `std.http` trả lời `Range` (một đoạn) và `If-Range`; `If-None-Match` nhận danh sách và thẻ yếu.
- Lambda bất đồng bộ: `async fn(x): ...`, dùng `await` và `?` trong thân. Kiểu trả về ghi trên lambda (`fn(x) -> str: ..`) nay được kiểm, trước đây bị bỏ qua.
- Mọi kiểu viết được làm đối số kiểu trong lời gọi, kể cả kiểu hàm: `thread.channel[fn(int) -> int + Send]()`.
- `dg build -g`: bản có thông tin gỡ lỗi. Đặt breakpoint theo dòng `.dg`, xem ngăn xếp và biến bằng gdb, lldb hay Visual Studio (Windows kèm file `.pdb`).
- `dg` báo lỗi khi máy chủ tải về im lặng quá một phút, trước đây chờ mãi.
- Khi `main` xong, task còn đang đợi được hủy và dọn bộ nhớ, và `Pool` còn mở được đóng (`shut` chạy) trước khi chương trình thoát.
- Sửa lỗi ghi vào bộ nhớ đã giải phóng có thể xảy ra trong runtime khi một task của `task.group` panic làm hủy các task anh em.
- Module Python: exception của một panic có thêm vị trí trong file `.dg`, và ngăn xếp gọi ở bản debug. Script build cũng in ngăn xếp gọi.
- raylib trên macOS: `dg add raylib` có bảng Cocoa; khóa mới `frameworks` trong `[host-deps.macos]`, `dg` tự tìm SDK của macOS.
- `net.tls_connect_as`: trình chứng chỉ máy khách cho máy chủ đòi xác thực hai chiều (mTLS); `net.tls_config_mutual`: máy chủ chỉ nhận máy khách có chứng chỉ do CA của mình cấp, và đọc được tên họ qua `http.Request.client` hoặc `crypto.certificate_names`; `fetch.Request.identity`.
- Mã sinh ra không còn chứa hàm thư viện mà chương trình không dùng (file C của một chương trình TCP nhỏ giảm từ 15.800 xuống 9.200 dòng).
- TLS (`https://`, `wss://`, phía khách và máy chủ) chạy được trong bản Linux tĩnh (đích Linux mặc định; trước đây trả `Err`) và trên macOS không cần cài OpenSSL. Chứng chỉ ghi địa chỉ IP được kiểm đúng.
- `std.pool`: nhóm kết nối dùng lại được (SQLite, thư viện C chặn), chạy trên thread nền mà không giữ các task khác; `examples/web_todo` dùng nó.
- `rx.next()`: như `recv` nhưng trả `None` khi không còn ai gửi. `print` từ nhiều thread không còn trộn dòng.
- `http.stream(..)`: response gửi dần (dữ liệu lớn, sự kiện từ máy chủ).
- Nén thông điệp WebSocket (`ws.Options.compress`, tắt sẵn).
- `fetch.websocket(..)`: WebSocket phía khách (`ws://`, `wss://`); subprotocol cho cả hai phía (`Options.protocols`, `Socket.protocol`).
- `std.gzip`: `pack`, `unpack` (có trần kích thước), `crc32`. Server nén response chữ bằng `app.after(http.gzip)`; `std.fetch` tự nhận và giải nén gzip.
- Backtrace theo được qua `await` (`đợi bởi ...`), thread và `task.blocking` (`tạo từ ...`).
- `async fn` trong `trait`, có hoặc không có thân mặc định; gọi được qua bound generic.
- `let r = f(x)` chỉ khóa `x` tới lần dùng `r` cuối cùng, không còn tới hết khối.
- Gọi crate Rust: `import rust "tên"` với `cargo = true` trong `[c-deps.tên]`; header do crate kèm sẵn hoặc `cbindgen` sinh.
- Gọi thư viện Python: `import py "numpy" as np` rồi `np.call("tên", [...])`, khi dg.toml có `[host-deps] python = "python3"`. Chỉ dữ liệu qua lại, lỗi Python thành `Err`.
- `dg publish @chủ/tên --url URL`: kiểm và đóng gói một gói cho registry (không tải gì lên mạng). `[deps]` nhận `url = "https://....tar.gz"` cho mọi nơi lưu mã. Gói tự import module của mình bằng tên gói nên build, test riêng được.
- Gói Dungeon có thể kèm mã nguồn C (`[c-deps]`) và script build, kể cả gói từ git/registry và gói gián tiếp; script vẫn cần `[permissions.<gói>]` ở project gốc.

### Thay đổi
- Bỏ thêm kiểm biên thừa: `xs[i - 1]`, `xs[i + 1]`, `xs[xs.len() - 1]` khi phép so sánh trước đó đã chứng minh chỉ số hợp lệ.
- `--release` trên Linux, macOS và Windows arm64 dùng backend LLVM như Windows x64; `--backend c` giữ đường cũ.
- Module Python `--release` trên Windows nhỏ đi khoảng một nửa và không còn cần zig khi link.
- Bản debug trên Linux arm64, macOS, các đích glibc và module Python debug dùng backend Cranelift như Windows x64 và Linux x64: sửa thân hàm không phải biên dịch lại phần runtime.
- Bỏ kiểm biên thừa cả với list nằm trong field (`self.items[i]`), list lồng (`g[i][j]`), `array`, và vòng lặp đếm lùi.
- Cache của `dg` tự dọn: bỏ bản build quá 14 ngày hoặc phần vượt giới hạn, tối đa mỗi ngày một lần; thư viện và gói đã tải được giữ.
- `fs.write_text`, `append_text`, `create_dir_all`, `remove`, `rename` trả `Result[(), fs.Error]` thay cho `Result[bool, ..]`.
- Bỏ qua một `Result` giờ có cảnh báo; viết `let _ = ...` khi cố ý.
- macOS: vòng lặp mạng dùng kqueue (trước đây `poll`), chi phí không còn tăng theo số kết nối đang rỗi.
- Tra cứu tên máy: tối đa 64 thread, phần còn lại xếp hàng.
- **Đổi tên toàn bộ `dng` thành `dg`**: lệnh `dg`, `dg.toml`, `dg.lock`, thư mục `~/.dg` (có thể xóa `~/.dng` cũ), biến môi trường `DG_*`. Gói npm giữ
  tên `@dungeon2k/dng`. Project cũ cần đổi tên `dng.toml` và `dng.lock`; `dg` báo rõ khi gặp tên cũ. `dng self-update` của bản cũ không lên được bản này:
  cài lại bằng `npm install -g @dungeon2k/dng` hoặc bộ cài.
- Đuôi file nguồn mặc định là `.dg` (`dg new`, `src/main.dg`, `import a` tìm `a.dg`). File `.dng` cũ vẫn chạy khi không có file `.dg` cùng tên.
- Windows: `task.sleep_ms` và thời hạn ngắn hơn 100 ms chính xác tới khoảng 1 ms (trước đây 15 ms).
- `list.extend` chép cả khối: nhanh hơn khoảng 50 lần với `list[u8]` lớn.

### Sửa
- **An toàn bộ nhớ:** code an toàn có thể đọc bộ nhớ đã giải phóng khi sửa hoặc move biến gốc trong lúc còn giữ tham chiếu vào nó: `for`/`match` trên kết quả `-> ref`, `first(xs) + wipe(xs)`, `first(rows)[shrink(rows)]`, `f(xs[0], eat(xs))`. Nay là lỗi biên dịch. Bản 0.1.0-alpha.3 có lỗi này.
- **An toàn bộ nhớ:** panic trong thân `thread.scope`, khi hàm được gọi từ Python hoặc từ callback C, giải phóng biến mà thread con còn đang đọc. Nay thread con chạy xong trước. `Arc.update` bị panic bỏ dở nhả khóa; dùng lại `Arc` đó thì panic. Bản 0.1.0-alpha.3 có lỗi này.
- Module Python: panic vì chỉ số ngoài phạm vi, thiếu khóa dict hoặc `panic(..)` có chuỗi tự ghép không còn rò bộ nhớ của thông điệp sau mỗi lần Python bắt `RuntimeError`; `set`/`replace` trên `Rc`/`Arc` đang `update` không còn rò giá trị truyền vào.
- `std.http`: gửi body từng phần qua HTTP/2 không còn chờ tối thiểu 1 ms mỗi lần ghi (2000 mẩu: 2000 ms → 45 ms).
- `net.connect` và `std.fetch`: tên có nhiều địa chỉ mà địa chỉ đầu không trả lời thì không còn đợi hết giờ (`localhost` trên Windows trước đây mất 2 giây mỗi kết nối).
- `std.fetch`: máy chủ trả dòng trạng thái có ký tự ngoài ASCII không còn làm chương trình panic; `Location: /login?next=https://…` được hiểu là đường dẫn, không phải URL; cổng trên 65535 bị từ chối.
- `std.ws`: sau khi gửi lệnh đóng, phía bên kia im lặng hoặc gửi dữ liệu liên tục không giữ được kết nối quá 5 giây (trước đây là vô hạn). `std.http`: `body_ms` là giới hạn cứng.
- `std.toml`: thời gian đọc file nhiều bảng tăng tuyến tính (20.000 bảng `[[a]]`: 2,4 giây còn 0,05 giây).
- `match`: gõ sai tên variant (`Bussy` thay cho `Busy`) hoặc quên ngoặc (`Some =>`) là lỗi biên dịch; trước đây nó thành một biến khớp với mọi giá trị.
- Đích JS: `net.listen` và UDP không còn dùng `process.binding` (API Node đã ngừng khuyến khích).
- `await` trên kênh đã đóng và bế tắc của executor in vị trí của `await` (cả bản release); mọi khung backtrace, kể cả `thread.scope`, có số dòng. `tests/run_all.sh` kiểm luật này.
- Tràn ngăn xếp ở bản debug in vị trí và chuỗi hàm đang gọi, nên thấy ngay hàm nào đệ quy.
- Fuzz thêm bộ `parsers`: HTTP, URL, WebSocket, TOML, JSON, regex, gzip, chứng chỉ, đường dẫn.
- TLS trên Windows: máy chủ (và máy khách trình chứng chỉ) gửi đủ chứng chỉ trung gian trong `cert_pem`, trước đây chỉ gửi khi máy đã cài sẵn.
- `std.net` (Windows, Linux, macOS): dùng hoặc đóng lại một socket đã `close` trả `Err(Closed)`; trước đây có thể ghi vào, hoặc ngắt, kết nối của người khác khi hệ điều hành cấp lại cùng số hiệu.
- Macro C là struct lồng hoặc có field mảng, ví dụ `#define IDENT ((Mat){ {{1,0},{0,1}} })`, nay dùng được như hằng qua `import c`.
- Backtrace: đích JS in chuỗi `đợi bởi` của hàm async như bản native; callback do C gọi in dòng của lời gọi C; hàm async lỗi trước lần `await` đầu không còn bị in hai lần.
- **An toàn bộ nhớ**: `for Some(x) in xs` (mẫu có thể không khớp) đọc dữ liệu của variant không tồn tại; giờ là lỗi biên dịch, dùng `match`.
- Windows: ghi nhiều dữ liệu qua một socket trong lúc task khác đang đợi đọc chính socket đó có thể treo mãi (TCP, TLS, WebSocket).
- Hai task cùng `accept` hoặc cùng đợi một chiều của một socket: Linux chạy vòng vô hạn, Windows có thể bỏ sót kết nối.
- An toàn bộ nhớ: mở/đóng socket từ thread của `std.thread` tranh chấp dữ liệu nội bộ; giờ là panic.
- `wasm32`: chương trình dùng `async`/`await`, `std.task`, `std.os` không biên dịch được. Giờ chạy đúng trên một thread; `task.blocking` chạy ngay tại chỗ.
- An toàn: luồng TLS bị cắt trước khi bên kia báo hết dữ liệu giờ là lỗi, không còn đọc như kết thúc bình thường.
- An toàn: tiến trình con trên Windows chỉ nhận ba handle vào/ra của nó, không thừa kế socket và file khác.
- `process.run_timeout` hết hạn thì giết cả các tiến trình cháu.
- `to_upper`, `to_lower`, `is_alpha` đúng cho mọi hệ chữ của Unicode; trước đây sai với `ư`, `ơ`, `ẵ`, `ộ` và phần lớn chữ có dấu tiếng Việt.
- `()` trong `list`, `dict`, kênh, `Rc`, struct hay tuple không còn làm trình biên dịch báo lỗi nội bộ.
- Gợi ý sửa lỗi cho closure sở hữu ghi đúng cú pháp `f: owned fn(..)`.

## [0.1.0-alpha.3] — 2026-12-24
Backend web (giai đoạn 7), nợ mạng, `Rc`/`Arc`/`Weak`, con trỏ hàm C.

### Thêm
- `Rc[T]`/`Arc[T]`: `rc(v)`, `arc(v)`, `get`, `set`, `update(fn(v: inout T): ...)`, `ptr_eq`; các `Arc` chờ nhau theo vòng thì panic thay vì treo.
- `Weak[Rc[T]]`/`Weak[Arc[T]]`: `r.downgrade()`, `w.upgrade() -> Option[..]`, cho liên kết ngược không rò bộ nhớ (không có trên JS).
- Kiểu `cfn(A, B) -> R`: con trỏ hàm C làm giá trị (field struct C, kết quả hàm C, đối số callback); tạo từ tên hàm, gọi trong `unsafe:`; `import c` nhập field/kết quả con trỏ hàm.
- `make verify` (`scripts/verify_all.sh`): chạy mọi kiểm tra trên Windows và Linux (WSL), liệt kê phần chưa kiểm; `scripts/check_asan.sh` (ASan+UBSan+LSan).
- Fuzz tại máy cho lexer/parser/`dng fmt` (`crates/dng-fmt/tests/fuzz.rs`) và stdlib (`tests/fuzz`, `scripts/fuzz_local.sh`, UBSan + bộ đếm cấp phát); là stage `fuzz` của `make verify`.
- `std.net`: thời hạn cho từng thao tác (`read_timeout`, `write_timeout`, `accept_timeout`, `connect_timeout`, ...), UDP (`net.udp_bind`), byte thô (`read_bytes`, `write_bytes`), TLS phía máy chủ (`net.tls_config`, `s.tls_accept`).
- `std.http`: server HTTP/1.1 (định tuyến, JSON, middleware, file tĩnh, HTTPS, giới hạn kích thước và thời gian mặc định); ứng dụng mẫu `examples/web_todo` (REST + SQLite).
- `@test async fn`; lambda có kiểu `fn(..) -> task.Task[T]` được trả lời gọi `async fn`; callback C được khai báo ở mọi module của người dùng, không chỉ file chính.
- `bin.to_text`/`bin.from_text`, `fs.read_bytes`, `fs.stat`, `Stream.finish`.
- `str`: `strip_prefix`, `strip_suffix`, `count`.
- `docs/KE-HOACH-LIEN-THONG-RUST-CPP.md` (kế hoạch F13/S9, chưa có code).

### Sửa
- An toàn bộ nhớ: closure được lưu lại bắt `thread.JoinHandle` rồi ra khỏi `thread.scope` đọc bộ nhớ đã giải phóng; giờ là lỗi biên dịch.
- `std.net`: phân giải tên máy không còn chặn các task khác; `connect` thử mọi địa chỉ của tên đó; ký tự UTF-8 đến lẻ từng byte không còn thành U+FFFD.
- `import c`: nhập hàm `static inline` trong header và macro là biểu thức số nguyên (`|`, `<<`, `~`, ngoặc, macro khác); hằng ngoài phạm vi kiểu, hoặc biểu thức trộn nhiều kiểu số nguyên, bị bỏ qua thay vì làm hỏng build hay nhận giá trị sai.
- `dng fmt`: `5. 6` không còn bị dán thành `5.6`; dòng nối sau thân lambda trong ngoặc giữ đúng mức thụt lề; không còn kéo dòng thụt lề sai vào thân lambda; ký tự CR lẻ giữa phần thụt lề không còn làm nó từ chối file.
- `examples/raylib_game` chạy thật trên Linux (X11); `DNG_DEMO_KEYS` cho kiểm thử phím; `dng add raylib` có bảng Linux.
- `std.net` TLS client trên Linux glibc và macOS: nạp OpenSSL 1.1+/3 bằng `dlopen` (R-10). Linux musl tĩnh và wasm vẫn trả `Err`; dùng `--target linux-x64-gnu`.
- `scripts/check_qemu.sh` (cả bộ `tests/run` dưới QEMU arm64/riscv64) và `scripts/check_tsan.sh` (R-07, R-11); test đột biến cho `std.json` và giải nén tar/zip.
- `std.net` Linux dùng epoll: chi phí mỗi vòng không còn tăng theo số socket rảnh (R-05).
- Tràn ngăn xếp thread chính dưới musl trả panic + exit 101 thay vì SIGSEGV (R-02).
- Runtime POSIX: altstack của guard tràn ngăn xếp không còn rò 64 KiB mỗi thread (R-01), được trả lại cả khi thread thoát bằng `pthread_exit`/hủy.
- `cargo test` biên dịch lại được trên Linux (R-03).
- `dng emit-c | head` không còn panic, exit 101 (R-13).
- LSP offline kiểm băm cache gói git trước khi tin (R-12).

### Bảo mật / độ cứng
- `dict`: hàm băm có khóa ngẫu nhiên theo tiến trình (chống HashDoS; `str` dùng SipHash-1-3); `remove` trung bình O(1) thay vì O(n). Thứ tự chèn không đổi.
- `#![forbid(unsafe_code)]` cho mọi crate trừ `dng`; trong `dng` chỉ `toolchain.rs` được dùng `unsafe` (R-16).
- CI: `permissions: contents: read`, action ghim theo SHA (R-15).
- `dng.exe` phát hành không còn chứa đường dẫn thư mục người dùng của máy build (có trong `0.1.0-alpha.2` trở về trước).
- Khóa thử trong fixture đổi tên `test-only-release.key`.

## [0.1.0-alpha.2] — 2026-12-07
Giai đoạn 5 + MVP giai đoạn 6 (xem `TIEN-DO.md`).

## [0.1.0-alpha.1] — 2026-12-05
Bản phát hành npm đầu tiên.
