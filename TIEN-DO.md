# Tiến độ Dungeon

Cập nhật 28/12/2026. Đối chiếu theo bảng yêu cầu F/N/S trong `docs/Dungeon-dac-ta-va-yeu-cau.md` §14.
Hợp đồng triển khai chi tiết nằm trong `DESIGN.md`.

Kiểm nhanh gần nhất (28/12/2026, nhánh `docs/release-0.1.4`, Windows, `make verify` 17/17 stage PASS): `tests/run_all.sh` 1081/1081. Linux, macOS và `cargo test` do CI kiểm ở mỗi PR.

Lần đo đầy đủ tại máy gần nhất (23/12/2026, nhánh `feat/cfn-function-pointers`, `make verify` 15/15 stage PASS): Windows `cargo test --workspace --no-fail-fast` 503/503, `tests/run_all.sh` 571/571, clippy `-D warnings` và `fmt --check` sạch, `cargo audit` sạch (một ngoại lệ có lý do trong `.cargo/audit.toml`). Linux (WSL2 Ubuntu 24.04, không có `node`): `cargo test --workspace` 497/497, `run_all.sh` 457/457; ASan+UBSan+LSan 129/129, TSan 22/22 sạch; QEMU linux-arm64 và linux-riscv64 129/129 mỗi đích. `scripts/check_sanitize.sh` (UBSan trên Windows) không nằm trong `make verify`, lần chạy gần nhất 14/12: 177/177.
`examples/raylib_game`: build và chạy thật trên windows-x64 và linux-x64-gnu, kiểm bằng test tự động (`crates/dg/tests/milestones.rs`, bỏ qua khi thiếu zig, cache raylib hoặc header X11). Việc chạy (120 khung hình thoát mã 0 và kịch bản phím `DG_DEMO_KEYS`) chỉ kiểm khi bật `DG_TEST_GUI=1` (mở cửa sổ; đạt 16/12/2026 trên Windows và WSL2); CI chạy nó trên Linux ở mỗi PR (màn hình ảo). Người chơi vẫn nên thử bằng tay cảm giác chơi.

Kế hoạch giai đoạn 5 (chia bước, ưu tiên vận hành được): [docs/KE-HOACH-GIAI-DOAN-5.md](docs/KE-HOACH-GIAI-DOAN-5.md).

## Theo giai đoạn

| Giai đoạn | Trạng thái | Còn thiếu |
| --- | --- | --- |
| 1 — Lõi ngôn ngữ | ✅ Xong (F1, F2, N2, N4, N8, S2–S4, S10); N5 đã đo (`bench/`) | N5: đạt mục tiêu ngang Rust+kiểm-tràn (xem dòng N5 bên dưới) |
| 2 — Hệ kiểu | ✅ Xong (F3, F4, F5, F14 `-> ref T`, S1), S19 (fuzz lexer/parser, ASan/UBSan, TSan và test đột biến `std.json`/giải nén, chạy tại máy trên Windows và Linux) | — (CI GitHub chạy tự động lại từ 23/12/2026) |
| 3 — FFI C | ✅ Xong (F6 `import c`, F7 `[c-deps]` + `dg.lock`, S7, S8; `import cpp` đọc thẳng header C++, mới chạy thử trên windows-x64 và linux-x64). **Mốc "game nhỏ dùng raylib"**: `examples/raylib_game` build và chạy thật trên windows-x64 và linux-x64-gnu (X11; WSL2/WSLg), kịch bản phím `DG_DEMO_KEYS` kiểm 15 trường hợp (tường, xu, quái, thua, chơi lại, thắng; opt-in `DG_TEST_GUI=1`). Ma trận kiểm thử đầy đủ F6/F7/S7/S8: [docs/KIEM-THU-MOC-3.md](docs/KIEM-THU-MOC-3.md). `dg add raylib` sinh cả bảng Linux. Ví dụ `02_fizzbuzz` (mốc giai đoạn 1) so đầu ra trong `run_all.sh` | Chưa chạy game raylib trên máy Mac thật (CI chỉ build) |
| 4 — Toolchain | ✅ Đạt tiêu chí đặc tả (bản thu hẹp đã chọn): bản `0.1.7` trên npm (windows-x64, linux-x64). Đã có: F8, F9, F15, S5, S6, S14, S16, S20, N3; N6 cho debug Linux qua `--backend clif` + linker ELF tự viết (~75 ms so với ~285 ms). **Mốc đạt** (kiểm tại máy): `dg` tĩnh trong image `FROM scratch` build cho linux-x64/arm64 | — (dùng zig để biên dịch C, làm bản release và link macOS/riscv64 là lựa chọn, quyết định 26/12/2026) |
| 5 — Trải nghiệm | ✅ **MVP xong (07/12/2026)**: F10 (`@export_python`), F11 (`dg lsp`: gợi ý member, tham chiếu, đổi tên, định nghĩa xuyên module/std), F16 (`async`/`await`, `std.task`, `std.net` TCP), S12 (gói `path`/`git`/registry, MVS, `dg update`), S13 (`dg audit`), N7, S15, S17 | Nợ đã cắt khỏi MVP: xem bảng "Giai đoạn 5 — nợ từ MVP" |
| 6 — Mở rộng | ✅ **MVP xong (07/12/2026, windows-x64)**: release mặc định qua LLVM IR (không qua C), debug link bằng linker PE/COFF tự viết (không zig), gộp tra dict + bỏ kiểm biên trong vòng `range`, LSP format/code action, `dg add` gói Dungeon; F12 (Windows/macOS/wasm32 nhờ zig), `--target js` (F17, S18), `dg-opt` (F18) | Nợ: xem bảng "Giai đoạn 6 — nợ từ MVP" |
| 7 — Backend web | ✅ **MVP xong (24/12/2026)**: F29: `std.http`, `std.pool`, `examples/web_todo` (REST CRUD + SQLite + trang tĩnh, có test và hướng dẫn đóng gói); HTTP/2 phía máy chủ và `fetch.client()` (25/12/2026) | — |
| 8 — Server game | ✅ Xong: F26 (`task.on_threads`, `http.serve_threads`, xem `docs/THIET-KE-ASYNC-NHIEU-NHAN.md`), F27 (`std.http`, `std.ws`), F28 (`os.stop_signal`, `Server.drain`) và `task.blocking`; mẫu `examples/game_server` (1000 bot, 60 giây; windows-x64: nhịp trễ p99 5 ms, 4 MB bộ nhớ riêng; Linux x64/arm64 trên CI: p99 1 ms, 25–29 MB, không rớt kết nối); kế hoạch `docs/KE-HOACH-GIAI-DOAN-8.md` (F25–F28, N9, S21). Đã có sẵn: TCP không chặn (1000 kết nối/thread), TLS client Windows, `std.json`, `task.sleep_ms` | Nợ mạng giai đoạn 5–6 (UDP, epoll, TLS POSIX/server, timeout, DNS) đã trả 24/12/2026. **Ưu tiên cuối cùng:** mạng (TCP, TLS) trên `wasm32`; WASI preview 1 không mở được kết nối nên cần đích build WASI preview 2 (chuyển từ giai đoạn 5, 30/12/2026) |

## Đã làm được

- **Ngôn ngữ:** thụt lề, `struct`/`enum`/`match` đủ trường hợp, tuple, `list`, `dict` giữ thứ tự chèn,
  f-string có định dạng, chuỗi `"""`, generic, `trait` + method mặc định, `Option`/`Result`/`?`,
  ownership `inout`/`owned` không có lifetime, `Rc`/`Arc`/`Weak`, `ref struct`, `when os/arch`, lambda (mượn
  chỉ đọc, hoặc bắt theo giá trị khi được lưu hay trả về), `@no_panic`, `requires`/`ensures`/`invariant`, `std.thread.scope` + `channel` + kiểm `Send`/`Sync`. Tràn số, vượt biên, ép kiểu
  sai đều panic ở cả debug lẫn release. Ép kiểu số là method (`x.to_i32()`), không có `x as T`.
- **FFI C:** `import c "x.h"` qua `zig translate-c` (cả macro hằng), callback (`fn(...)` → tên hàm
  top-level), hàm varargs (`@c_varargs`), union (`@c_union`, đọc field trong `unsafe:`), mảng cố định
  `array[T, N]`, `p.cast[U]()`, `[c-deps]` (`url` / `git`+`tag`
  trên GitHub, GitLab, Codeberg, sourcehut / `path`) có SHA-256 trong `dg.lock`, `ptr[T]`, `unsafe:` + `@safe`.
- **4.H (04/12/2026):** vị trí panic không còn tốn chi phí khi không panic (vị trí là hằng số truyền vào
  nhánh lỗi; fib 2,1× → 1,46× C); hướng dẫn "Học Dungeon trong 30 phút" (`docs/hoc-dungeon/`, 16 ví dụ
  trong `examples/hoc/` đều nằm trong bộ test); `dg doc` sinh tài liệu Markdown cho std từ chú thích `##`.
- **05/12/2026:** build tái lập không phụ thuộc cách gõ đường dẫn (vị trí panic dùng đường dẫn tương đối so với
  gốc project hoặc thư mục file chính); `std.process` (`run`, `run_timeout`, không qua shell, từ chối `.bat`/`.cmd`
  trên Windows), `os.exe_path()`; script build có `build.run` khi được cấp `[permissions.x] run = [...]`.
- **06–07/12/2026 (MVP giai đoạn 5):** backtrace hàm khi panic (debug); trait có tham số kiểu đủ (method mặc định,
  bound trên tham số trait, `impl Trait for W[int]`); panic trong module Python không rò (đã chứng minh 100 000 lần);
  `fs.rename` nguyên tử trên Windows; tìm `dg.toml` ở thư mục cha; thông báo lỗi `sort`/`contains` rõ; cú pháp tự
  thêm đã ghi vào đặc tả; LSP giai đoạn 5; gói Dungeon (`[deps]` path/git/registry, `dg.lock`, cache niêm phong,
  `dg update`, `dg audit`, repo chỉ mục `Txuan2000/dungeon-registry`); `async`/`await` (máy trạng thái, executor một
  thread, `task.group`, `task.sleep_ms`, Promise ở JS) và `std.net` (TCP, 1000 kết nối trên một thread);
  `run_all.sh` chạy song song.
- **07/12/2026 (trả nợ async):** closure mượn qua `await` không còn treo (env dựng lại mỗi vòng poll); `task.group` hủy
  các task anh em khi một task con panic (frame được giải phóng, đã kiểm bằng bộ đếm cấp phát + UBSan); `std.net` trên
  Windows chờ bằng IOCP thay `WSAPoll` (chi phí mỗi vòng không tăng theo số socket rảnh; connect thất bại báo đúng).
- **07/12/2026 (đánh giá an toàn bộ nhớ, phần Windows):** `docs/AN-TOAN-BO-NHO.md` so với Rust: 28 ca bị từ chối lúc
  biên dịch, 3 nhóm an toàn nhờ ngữ nghĩa giá trị, 7 ca panic lúc chạy; **6 lỗ hổng tìm được đã sửa hết** (`-> ref` cạnh
  `inout` cùng gốc, `task.Group` thoát phạm vi → lỗi biên dịch; biến bắt truyền vào chỗ sở hữu → clone; tràn ngăn xếp →
  `panic` + exit 101, `dg run` không còn báo 0). `docs/AUDIT-RUNTIME.md`: audit `dg_rt.h`, đã sửa đọc tràn heap khi
  chuỗi C có UTF-8 cụt và tràn int64 của deadline; `scripts/check_sanitize.sh` chạy UBSan trên Windows.
- **07/12/2026 (thread + async):** `await rx.recv()` chờ kết quả do `std.thread` gửi; thread không bao giờ chạm trạng
  thái executor (hàng đợi đánh thức có khóa); gọi `async fn`/`task.sleep_ms` trong lambda thường bị chặn lúc biên dịch.
- **07/12/2026 (MVP giai đoạn 6, windows-x64, kế hoạch `docs/KE-HOACH-GIAI-DOAN-6.md`):** crate `dg-llvm` sinh LLVM IR
  từ IR Dungeon; `--release` mặc định đi LLVM (`zig cc -O3 -flto`), ngoài tập con thì lùi về C kèm ghi chú;
  `--backend c|clif|llvm`. Linker PE/COFF tự viết (`dg_link::link_pe_x86_64`): build debug (Cranelift) link không cần
  zig, 0 lần lùi trên mọi chương trình test không `import c`. `dg-opt`: gộp `contains` + truy cập cùng khóa dict, bỏ
  kiểm biên/tràn khi chứng minh được trong vòng `range(len(xs))`. LSP format khi lưu + code action (`.to_T()`,
  `unsafe:`/`@safe`, `import std.x`); `dg add @chủ/tên`. Bench (min-of-15, ms, LLVM / đường C): fib 434/437,
  dictcount 101/99, sieve 86/86, nbody 113/114, strbuild 54/55.
- **07/12/2026 (trả nợ giai đoạn 6):** release windows-x64 link bằng linker PE riêng (helper gộp vào module LLVM của chương trình bằng `-mlink-builtin-bitcode`, một object native; zig chỉ còn biên dịch LLVM); linker PE có section GC (exe hello release ~13 KB, trước ~74 KB); dict lấy chỉ số từ bit cao của hash (dictcount 1,6× → 1,18× C viết tay). Bench release (`bench/run.sh`, best-of-15, Dungeon/C viết tay): dictcount 1,18×, fib 1,45×, nbody 1,00×, sieve 1,16×, strbuild 1,06×.
- **14/12/2026:** email báo lỗi bảo mật đã điền vào `SECURITY.md` (S20); khóa ký phát hành đã được sao lưu ngoại tuyến.
- **07–12/12/2026 (sau MVP giai đoạn 6):** `std.bin` ghi số nguyên `put_*` (u8…u64, i8…i64, LE/BE; việc p7 t01 do Qwen viết, đã review); biểu thức `if` (`let x = a if c else b`, kiểm kiểu và move giữa các nhánh; test `b73_pass_if_expr`, `fail/if_expr_*`); `std.json` thêm `get`/`at`/`as_str`/`as_num`/`as_bool`/`obj` (test 96); `io.flush()`; khóa cache helper C không còn chứa đường dẫn tuyệt đối của project (N3); thêm giai đoạn 7 Backend web vào lộ trình (F29), dời Server game sang giai đoạn 8; `other-request/` ghi góp ý từ dg-code.
- **16/12/2026 (xử lý góp ý audit, `docs/audit/RISK_REGISTER.md`):** R-02 tràn ngăn xếp thread chính dưới musl lại là panic + exit 101; R-05 `std.net` Linux dùng epoll (2000 socket rảnh: 172 ms so với 1093 ms); R-12/R-13/R-15/R-16, R-09 (`cargo audit` trong CI, `serde_json` 1.0.157), tài liệu và CHANGELOG/CONTRIBUTING. R-07: cả `tests/run` (128 chương trình) đạt dưới QEMU linux-arm64 và linux-riscv64; R-10: TLS client POSIX glibc/macOS qua `dlopen` OpenSSL (test Linux x64 glibc đạt; musl tĩnh/wasm vẫn `Err`; macOS chưa thử); R-11: test đột biến `std.json` + giải nén, TSan 22 chương trình sạch, ASan+UBSan 128/128. Các mục còn mở lúc đó (CI tự động, macOS và Windows arm64 chạy thật, TLS server, TLS trên musl và macOS, fuzz chạy dài, tag phát hành) đều đã xong từ 23/12/2026; TLS trên wasm vẫn `Err`. Method `str` mới `strip_prefix`, `strip_suffix`, `count` (test `std_str_strip_count`); kế hoạch liên thông Rust/C++/Python: [docs/KE-HOACH-LIEN-THONG-RUST-CPP.md](docs/KE-HOACH-LIEN-THONG-RUST-CPP.md) (F13, S9; làm xong 25/12/2026).
- **23/12/2026 (PR #4, hoàn thiện mốc 3):** kiểu `cfn(A, B) -> R` (con trỏ hàm C làm giá trị, chỉ gọi trong `unsafe:`, không `Send`; panic trong callback được ném lại); `import c` nhập field/kết quả con trỏ hàm, hàm `static inline` và macro là biểu thức số nguyên (trộn nhiều kiểu số nguyên hoặc ép kiểu làm đổi giá trị thì bỏ qua, không gán giá trị sai); `make verify` (`scripts/verify_all.sh`) gom mọi kiểm tra và liệt kê phần chưa kiểm; `scripts/check_asan.sh`; sửa test linker bị bỏ qua âm thầm trên Linux.
- **23/12/2026 (`Rc`/`Arc`):** ô chia sẻ tường minh trên cả C, Cranelift, LLVM và JS (xem `DESIGN.md`); khi thử phá đã tìm ra và chặn lỗ hổng có sẵn: closure mang `JoinHandle` ra khỏi `thread.scope`.
- **24/12/2026 (`Weak`, hoàn thiện `Rc`/`Arc`):** thêm `Weak`; hủy chuỗi `Rc`/`Arc` dài không còn tràn ngăn xếp; `Arc` chờ nhau theo vòng thì panic thay vì treo; CI chạy fuzz stdlib (`tests/fuzz`).
- **24/12/2026 (dict):** khóa băm ngẫu nhiên theo tiến trình (chống HashDoS) và `remove` trung bình O(1), giữ thứ tự chèn; chuẩn bị cho giai đoạn 7.
- **24/12/2026 (nợ mạng):** `std.net` có thời hạn cho từng thao tác, phân giải tên ở nền và thử mọi địa chỉ, `read_bytes`/`write_bytes`, UDP, TLS phía máy chủ (Schannel, OpenSSL, Node); ký tự UTF-8 đến lẻ từng byte không còn thành U+FFFD.
- **24/12/2026 (giai đoạn 7):** `std.http` và `examples/web_todo`. Đo tại máy (Windows, 64 kết nối giữ, client Node một thread): khoảng 38 nghìn request/s, so với khoảng 20 nghìn của server `http` của Node cùng client; RAM 5,7 MB. Test: `a60_http_server` (44 request, gồm request sai cú pháp và request smuggling), `a60_http_files` (thoát thư mục), HTTPS trong `net_tls.rs`, `web_todo` trong `milestones.rs`.
- **23/12/2026 (S19, fuzz tại máy):** fuzz đột biến lexer/parser/`dg fmt` và ba driver stdlib (`std.bin`/list/dict, `std.json`, `str`) trong `make verify`; tìm ra và sửa 4 lỗi `dg fmt`, trong đó có lỗi kéo dòng thụt lề sai (file vốn không hợp lệ) vào thân lambda.
- **25/12/2026 (F13, S9):** `import py` (thư viện Python qua `[host-deps] python`, chỉ dữ liệu qua lại) và `import rust` (crate Rust qua `cargo = true`); C++ đã có qua `[c-deps]`.
- **30/12/2026 (N4, cài đặt):** `dg install`, `dg doctor`, `dg toolchain list|install|verify|remove`. `dg check` chạy với thư mục home trống mà không tải gì (`crates/dg/tests/toolchain_cmds.rs`); `dg run` lần đầu vẫn tải Zig.
- **30/12/2026 (F13, `import cpp`):** `import cpp "x.hpp" as x` đọc thẳng header C++ bằng `zig c++ -Xclang -ast-dump=json`, sinh header C, `wrapper.cpp` và hàm Dungeon; ngoại lệ thành `Err`, mọi hàm chỉ gọi được trong `unsafe:`, chỉ hàm được dùng mới biên dịch, cache ở `~/.dg/cache/cpp`. Test: `tests/ffi/13_import_cpp`, chạy thật trên windows-x64 và linux-x64; các đích khác mới được build, chưa chạy.
- **25/12/2026 (chứng minh phần đồng thời):** CBMC chứng minh thêm `Rc`/`Arc`/`Weak`, channel, heap hẹn giờ, bảng đợi, nhóm task và huỷ khi panic, handle và danh sách đợi của mạng, trong giới hạn ghi ở `DESIGN.md`; không tìm thấy lỗi mới. Xen kẽ thread tổng quát vẫn chỉ do TSan kiểm.
- **25/12/2026 (chứng minh runtime C, CI, parser):** CBMC chứng minh số nguyên, chuỗi, list, dict, `Rc` trong giới hạn ghi ở `DESIGN.md` (job CI `proofs`), tìm ra và sửa hai phép kiểm tràn đặt sau khi đã tràn; code lồng quá 500 tầng báo lỗi thay vì tràn ngăn xếp trình biên dịch (fuzz dài tìm ra); `import rust` chạy trên windows-arm64 và wasm32; CI chia nhỏ job và dùng chung cache (workflow `CI`: khoảng 47 → 23 phút).
- **25/12/2026 (`fetch.client()`):** client giữ kết nối và dùng HTTP/2 (chung lõi `std.h2` với máy chủ), đối chiếu với server HTTP/2 của Node; 500 request HTTPS nối tiếp 4801 → 101 ms. Kết nối tới tên có nhiều địa chỉ không còn đợi địa chỉ hỏng.
- **25/12/2026 (thu hồi chứng chỉ):** `TlsConfig.revoke(crl_pem)` chặn máy khách có chứng chỉ bị thu hồi, thay được danh sách khi máy chủ đang chạy; thiếu, hết hạn hay sai chữ ký đều từ chối, giống nhau trên Schannel, OpenSSL, mbedTLS và Node.
- **25/12/2026 (HTTP/2):** `std.http` phục vụ HTTP/2 qua TLS (ALPN) hoặc trực tiếp, handler không phải sửa; giới hạn chống rapid reset, bom HPACK và ngập CONTINUATION; đối chiếu với client của Node và rustls. Đo trên Windows, một kết nối 64 request song song: khoảng 30 nghìn request/s, cùng client đó với HTTP/1.1 khoảng 12 nghìn (client Node là nút thắt).
- **Công cụ:** `run`, `build`, `check`, `test` (`@test`, `assert`, `assert_eq`), `fmt` (một kiểu, có
  `--check`), `add` (`raylib`, `sqlite`), `new`, `targets`, `bindgen`, `emit-c`, `verify`, `publish`; 11 target (gồm `wasm32` và `js`); build tái lập;
  Zig ghim hash; hardening PIE/RELRO/NX/stack protector; `--deny-unsafe`; LSP: lỗi khi gõ, hover,
  outline, nhảy định nghĩa, gợi ý, tham chiếu, đổi tên, inlay hint.
- **26/12/2026 (thư viện cho agent):** tiến trình con chạy song song (`process.start`), `fetch.stream` (SSE), terminal tương tác (`std.term`, `keys`,
  `editor`, `width`), AES-GCM, `std.base64`, SQLite có FTS5, YAML, QR, diff, DTLS 1.2 và kênh dữ liệu WebRTC (`std.webrtc`, đã nói chuyện với Chrome và
  aiortc), duyệt và tìm trong mã nguồn (`std.ignore`, `globs`, `grep`).
- **27/12/2026 (bản 0.1.3):** WebRTC qua TURN (UDP, TCP, TLS), regex có lớp Unicode và cờ giữa mẫu, đường dẫn dài trên Windows. CI có job `browsers`
  nói chuyện với Chrome, Firefox, Safari, coturn và qua UDP IPv6 giữa hai mạng ảo (`scripts/check_browsers.sh`).
- **27/12/2026 (bản 0.1.4):** WebRTC có âm thanh và hình ảnh (Opus, VP8, H.264, khung đã nén; `std.srtp`, `std.rtp`), `dg build --release --incremental`,
  `std.sqlite` nhường lượt ghi giữa các chương trình, chương trình con chạy trong thư mục dài trên Windows.
- **27/12/2026 (rà soát theo review, PR #39 và #41, bản 0.1.3):** vòng lặp I/O async tự nhường lượt, `read` không cắt đôi ký tự UTF-8, `std.html`,
  `dg check --json`, `dg symbols --json`, `dg verify` thoát 1 khi không có gì để chứng minh và kiểm được module không có `main`, giới hạn dung lượng
  tải và giải nén gói. ASan và TSan nay chạy cả `tests/panic`. Báo cáo và lộ trình: `docs/review-2026-12/`. Bộ đo AI Harness khi đó chưa đo mô hình nào.
- **28/12/2026 (kiểm toán bảo mật và trình biên dịch, PR #46–#51, bản 0.1.4):** sửa cả 13 phát hiện: hai lỗi bảo mật trên Windows (tên ngắn 8.3 trong
  `app.files`, `fs.remove_all("x/. ")`), build dùng lại mã cũ khi sửa header C lồng, rò bộ nhớ khi `?` hoặc huỷ task thoát giữa biểu thức, generic có
  tham số lớn dần, JSON lồng sâu trên JS và WASM; lần dùng cuối của một giá trị là chuyển thay vì sao chép (`dg_opt::move_last_uses`). WebRTC phục hồi
  nhanh sau khi mất gói. `scripts/fuzz_backends.py` sinh chương trình rồi so mọi backend (từ 28/12/2026 chạy trong CI: ba phút khi sửa trình biên dịch, một giờ mỗi tuần). Báo cáo: `docs/audit/DEEP_SECURITY_AUDIT.md`.
- **28/12/2026 (đo AI Harness lần đầu):** Sonnet 5.5 đạt 4,5% khi không có tài liệu, 89% với harness cũ, 100% sau khi bổ sung `std.json`, async và `ref struct` (cùng 22 bài nên lạc quan). Bộ chấm được sửa để không đánh trượt câu trả lời đúng nằm ở nhiều khối. Số liệu: `docs/AI-Harness.md`.
- **28/12/2026 (đối chiếu tài liệu với mã, PR #53):** mọi tài liệu được so với mã của bản 0.1.4. Nặng nhất là bộ AI Harness: `dg.toml` mẫu bị compiler từ chối,
  `grammar.ebnf` thiếu phép bit, `%=`, `pass`, biểu thức `if`, hợp đồng, và `dg_lint.py` báo lỗi trên dict nhiều dòng, chuỗi ba nháy, kiểu trả về là tuple.
  `run_eval.py --self-test` nay đòi linter không báo lỗi nào trên thư viện chuẩn và `tests/run`.
- **29/12/2026 (bản 0.1.5):** bốn lỗi bảo mật: `task.Task[Rc[..]]` và `array[ptr[..], N]` lọt qua kiểm tra `Send`, callback trên thread của thư viện C chạm vòng lặp `async`,
  `./.dg-cache` của repo lạ, `dg self-update` nhận nhầm phiên bản.
- **29/12/2026 (`async` trên nhiều nhân, bước 4):** `http.serve_threads` và `Server.run_threads`: máy chủ `std.http` trên nhiều nhân, mỗi thread một `App`. `/plain`, 72 kết nối giữ mở, Windows x64: 1 thread 22.000, 4 thread 83.000, 8 thread 120.000 req/s. Máy GitHub 4 nhân, Linux x64: 1 thread 84.000–103.000, 2 thread 174.000–203.000 req/s.
- **29/12/2026 (`async` trên nhiều nhân, bước 3):** mỗi thread của `task.on_threads` có socket, TLS và phân giải tên riêng; `net.Stream.detach`/`attach` chuyển kết nối giữa các thread.
- **29/12/2026 (`async` trên nhiều nhân, bước 1 và 2):** mỗi thread một executor (PR #63), rồi `task.on_threads(n, body)`. Lúc đó socket và `std.http` còn ở thread của `main`:
  `docs/THIET-KE-ASYNC-NHIEU-NHAN.md`.

## Giới hạn đã biết — xử lý ở giai đoạn sau

Gom từ báo cáo của các đợt và review. Cột "Xử lý" là giai đoạn nên giải quyết; khi làm xong một mục thì
xóa dòng đó và ghi vào phần "Đã làm được".

**Ngôn ngữ**

| Giới hạn | Hiện trạng / cách né | Xử lý |
| --- | --- | --- |
| View (`ref struct` có field `ref`): field chỉ đọc, không `inout`, không ở giữa biểu thức (`f(view(xs))`), lambda và `async fn` không trả được | Đặt vào `let` trước; sửa bằng `c = skip(c, 1)` | — |
| `@no_panic`: không theo dõi giá trị trong field và phần tử, độ dài `str`, quan hệ giữa đối số và kết quả của hàm được gọi; từ chối hàm truyền qua tham số, `async`, luồng, `Rc`/`Arc`; không bao gồm hết bộ nhớ và hết ngăn xếp | Chép giá trị ra biến cục bộ rồi `if`; viết vòng lặp thay cho `map` | — |
| `dg verify`: không chứng minh hàm có kết thúc; `async fn`, con trỏ C, nội dung `dict` và `str`, list lồng list không được mô tả; hàm gọi hàm chưa được chứng minh thì chỉ là "còn giả định" (exit 1); chưa có bộ giải cho macOS x86_64 và Windows ARM64 | Báo cáo nêu từng hàm chưa kiểm và từng hàm được giả định; thêm hợp đồng hoặc `@no_panic` cho hàm được gọi | — |

**Thread / runtime**

| Giới hạn | Hiện trạng / cách né | Xử lý |
| --- | --- | --- |
| `ir::Builtin::SetLoc` còn trong IR chỉ làm dấu vị trí lúc biên dịch (không sinh mã); vài panic sâu (extern C random/stdin, `recv`, `spawn`) vẫn đặt vị trí qua biến thread-local trước lời gọi; panic hết bộ nhớ in dòng đã cấp phát, kể cả lần tạo khung của một `async fn` (dòng gọi nó) | Gắn vị trí vào từng `Rvalue`/`Place` cần tái cấu trúc IR | 5 |
| Backtrace: chỉ bản debug (module Python đưa cả backtrace vào thông điệp của exception) | Vòng 64 khung mỗi thread | 6 |

**Giai đoạn 5 — nợ từ MVP (cắt theo quyết định 06/12/2026)**

| Hạng mục | Nợ | Xử lý |
| --- | --- | --- |
| Async | Task tách rời bị hủy khi `main` xong (bộ nhớ được dọn, `Pool` còn mở được đóng); panic ngoài `task.catch_panic` hủy các task anh em rồi kết thúc chương trình (không "ném lại" cho bên chờ group); `catch_panic` không bắt được tràn ngăn xếp, panic trên thread của `thread.scope`, `Pool`, `task.on_threads`, và mọi panic trên `wasm32`; không tự đóng socket của phần việc bị dừng; mọi task đang treo được dọn khi panic, chỉ khung của task đang chạy dở trên stack là để hệ điều hành thu lại | 6 |
| `std.net` | Windows dùng IOCP + AFD poll (giao diện kernel không có tài liệu chính thức, như libuv/mio); thứ tự đánh thức trên Windows theo thứ tự hoàn tất; Linux dùng epoll, macOS dùng kqueue; TLS (khách và máy chủ) có trên Windows (Schannel), JS (Node `tls`) và Linux glibc qua OpenSSL nạp bằng `dlopen` lúc chạy (không cần header lúc build), Linux musl tĩnh và macOS qua mbedTLS link sẵn; wasm trả `Err` (chuyển sang giai đoạn 8), máy khách trình được chứng chỉ (`tls_connect_as`); máy chủ đòi được chứng chỉ máy khách (`tls_config_mutual`) và đọc được tên trong đó, chặn được chứng chỉ máy khách đã thu hồi (`TlsConfig.revoke`); máy khách chặn được máy chủ có chứng chỉ bị thu hồi (`tls_connect_crl`, `fetch.Request.crl_pem`, hoặc tự tải với `check_revoked`); JS `listen` dùng `net._createServerHandle` (hàm nội bộ mà mô-đun `cluster` của Node cũng dùng; Node chưa có API công khai mở cổng đồng bộ theo địa chỉ) | 6 |
| Gói | Registry tự kiểm mỗi PR (sha256, `@chủ` ↔ tài khoản GitHub, phiên bản đã đăng không đổi). PR sửa được chính workflow của nó, nên người gộp vẫn phải xem PR chỉ đụng `index/` | 6 |
| An toàn bộ nhớ | Chứng minh bằng CBMC chỉ trong giới hạn kích thước (bảng ở `DESIGN.md`); xen kẽ thread tổng quát chỉ do TSan kiểm; ASan/UBSan (gcc) và TSan (`scripts/check_tsan.sh`) chạy trên Linux trong CI, không có trên Windows (zig không link ASan, gcc WinLibs không có libasan); fuzz dài 3 giờ mỗi mục tiêu chạy hằng tuần (`fuzz-long.yml`) | 6 |
| Linux | Đã kiểm lại 23/12 trên WSL2 (`make verify`): toàn bộ test đạt (kể cả test tái lập có gói phụ thuộc). CI kiểm Linux trên mỗi PR | — |
| CI | Chạy tự động trên GitHub cho mỗi PR và mỗi lần push vào `main` (Linux x64/arm64, Windows x64/arm64, macOS Intel/arm64, wasm32 qua node, CPython 3.8–3.14, QEMU, sanitizer, fuzz); `make verify` là bản kiểm nhanh tại máy | Job macOS hay phải chờ máy của GitHub |

**Giai đoạn 6 — nợ từ MVP (07/12/2026)**

| Hạng mục | Nợ | Xử lý |
| --- | --- | --- |
| Runtime dựng sẵn | Debug windows-x64 (Cranelift): runtime biên dịch một lần thành object riêng trong `~/.dg/cache/clif`; chỉ giảm ~5% thời gian build khi thêm kiểu mới (~440 → ~420 ms), vì riêng khởi động `zig cc` đã ~130 ms. Release vẫn gộp runtime vào LLVM: tách ra làm fib chậm ~10% | Chỉ lợi nhiều khi không còn cần zig cho helper |
| Release không zig | Release windows-x64 không còn link bằng zig, nhưng vẫn cần zig để biên dịch LLVM (không nhúng LLVM vào `dg`, quyết định 26/12/2026); `-g --release` có debug info qua LLVM (PDB do zig link), `-g` không kèm `--release` vẫn qua C `-O0`; `-g --release` trên Linux và macOS cũng qua LLVM (DWARF), Windows arm64 có PDB như x64; release linux-x64, linux-arm64 và windows-arm64 cũng link không cần zig, macOS qua LLVM nhưng link bằng zig; `linux-riscv64` qua LLVM nhưng link bằng zig, `wasm32` vẫn release qua C; `libs` lùi về zig link | Sau giai đoạn 6 |
| Hiệu năng (N5, số hiện tại ở dòng N5 bên dưới) | fib ~1,4× C không kiểm tràn (nhưng 0,9× Rust có kiểm tràn); dictcount còn chuỗi load phụ thuộc `idx` → `keys` (1,2× C viết tay, 0,68× Rust; lợi tối đa ~15–20% trên một bài vi mô, nên **hoãn**: đo trên workload server thật trước; đổi layout đụng front/ir/cgen/jsgen/dg-opt và thứ tự chèn); `align 64` cho hàm người dùng là tinh chỉnh bố cục đo được, không phải bảo đảm | 7 |
| Linker PE | Chưa PDB (`dg build -g` lấy PDB qua zig, cả backend C lẫn LLVM), Mach-O; DLL mới dùng cho module Python `--release` trên Windows; import lib dạng dài (`[c-deps]`) và thư viện hệ thống `libs` lùi về zig; CRT mingw học từ `zig cc -v` rồi cache; section GC theo từng section (object không tách section theo hàm được giữ nguyên) | 7 |

**FFI C**

| Giới hạn | Hiện trạng / cách né | Xử lý |
| --- | --- | --- |
| Khai báo C không có cách biểu diễn an toàn (`long double`, `va_list`, `_Atomic`, macro hàm, con trỏ `volatile` do C trả về...) | Báo nguyên nhân và mẫu hàm bọc C tại chỗ dùng; danh sách ở `docs/KIEM-THU-MOC-3.md` | Không làm: dùng hàm bọc C |
| `import c` một header C++ | Lỗi chỉ sang `import cpp`; phần của C++ mà `import cpp` chưa hỗ trợ (template, toán tử, `std::map`, `std::function`, biến C++, `--target js`) báo nguyên nhân và mẫu hàm bọc `extern "C"` tại chỗ dùng; `import cpp` mới chạy thử trên windows-x64 và linux-x64, các đích khác mới được build | Chưa làm các kiểu đó: dùng hàm bọc `extern "C"` |
| Game raylib trên máy Mac thật | CI chỉ build và vẽ ra ảnh, vì máy macOS của GitHub không có GPU | Cần người chạy thử |
| Tải thật từ GitHub/sqlite.org và kiểm chứng chỉ TLS của máy chủ ngoài | Chỉ thử tay; CI dùng cây đã niêm phong trong cache | Không đưa mạng ngoài vào CI |
| Callback C truyền dưới dạng `void*` | Hợp lệ với zig cc mặc định, cảnh báo nếu bật `-pedantic` | 6 (khi có backend tự viết) |

**Backend JS / tối ưu IR**

| Giới hạn | Hiện trạng / cách né | Xử lý |
| --- | --- | --- |
| Tối ưu IR: gập `Switch` và bỏ kiểm biên thận trọng | `self.items[i]` và `g[i][j]` đã bỏ được kiểm tra khi chứng minh được; `xs[i + j]`, `match` sau tham chiếu, và list trong field sau một lời gọi hàm vẫn giữ kiểm tra; xem mục `facts.rs` trong DESIGN.md | 6 |

**Chưa làm / lệch so với đặc tả (rà soát 04/12/2026)**

| Hạng mục | Hiện trạng | Xử lý |
| --- | --- | --- |
| N5 (bảng duy nhất hiện hành; `RUNS=15 bash bench/run.sh`, windows-x64, LLVM release, min-of-15 xen kẽ, ms, nền main `abb01e0`, 27/12/2026; máy nhiễu ±10%): Dungeon / C / Rust / Rust+kiểm-tràn — fib 442 / 309 / 294 / 488 (1,43× C; 0,91× Rust+ov); dictcount 84 / 68 / 111 / 110 (1,24× C; 0,76×); sieve 86 / 75 / 94 / 93 (1,15× C; 0,92×); nbody 119 / 118 / 121 / 119 (1,01× C; 1,00×); strbuild 58 / 57 / 57 / 57 (1,02× C; 1,02×). Giá trị ngắn hạn (chuỗi, struct, enum, danh sách; thêm 27/12/2026): shortlist 74 / 72 / 89 / 88 (1,03× C; 0,84×); records 208 / 336 / 460 / 465 (0,62× C; 0,45×); shapes 122 / 152 / 156 / 143 (0,80× C; 0,85×); words 293 / 1049–1702 / 1050 / 1054 (nhanh hơn C ít nhất 3,5 lần; 0,28×; bản C dùng `malloc` của Windows nên dao động mạnh). Bốn bài này canh việc LLVM chèn hàm dọn dẹp: tắt chèn thì shortlist chậm 25 lần mà năm bài cũ không đổi. Các số N5 cũ ở trên là lịch sử | Chi phí còn lại so với C là kiểm tràn/biên bắt buộc theo S2/S3 (fib: C có kiểm tràn cộng cũng 535 ms); định nghĩa "ngang" ở DESIGN.md mục N5 | — |


**Công cụ**

| Giới hạn | Hiện trạng / cách né | Xử lý |
| --- | --- | --- |
| Backend clif: bản debug của windows-arm64 và linux-riscv64 còn qua C; callback C sở hữu giá trị heap chạy trên cả Cranelift và LLVM (khung dọn chung với backend C); c-dep có `libs` dùng zig link | Mọi chương trình trong `tests/run` và `tests/panic` đi clif trên windows-x64, linux và macOS (`clif_diff.rs`) | 5 |
| Linker tự viết (static-PIE, linux-x64 và linux-arm64): chưa có IFUNC, link động, TLS descriptor trên x64, bảng nhảy cho lời gọi xa hơn 128 MB trên arm64; không gộp CIE, không tail-merge chuỗi; `.symtab` thiếu symbol do linker tạo; bỏ section debug nén; PIE báo lỗi với `R_X86_64_32` tới symbol cần dời hoặc `R_X86_64_64` trong section chỉ đọc | Gặp trường hợp chưa hỗ trợ → lùi về zig | 6 |

## Đợt 1 (04/12/2026) — đã xong

Làm bằng subagent Sonnet (Copilot và Antigravity hết quota), prompt gốc trong `docs/tasks/`:

- `@export_python`: `dg build --python file.dg` → `.pyd`/`.so` theo stable ABI của CPython (abi3, không
  cần `Python.h`); `tests/python/` chạy trong `run_all.sh` khi có `python`.
- `std.random` (`secure_int`, `secure_bytes`, `rng`) và `std.crypto.constant_time_eq`; test 53, 54.
- `crates/dg-jsgen`: IR → JavaScript, 44/55 chương trình `tests/run` khớp backend C từng byte trên node.
- `crates/dg-opt`: gập hằng, gập nhánh, bỏ code chết, bỏ biến tạm thừa, lan truyền hằng; 62 chương trình
  khớp trước/sau tối ưu.
- Review tìm ra lỗi runtime C: NaN/vô cực in khác nhau theo libc (`-nan(ind)` trên Windows) → đã chuẩn hóa
  `nan`/`inf`/`-inf` ở mọi đường in; test 56.

## Đợt sửa các mục chưa làm/chưa đạt (04/12/2026)

24 giới hạn đã xử lý (4 subagent Sonnet + reviewer; không test cũ nào bị nới lỏng — đã so với bản chụp):
F14 `-> ref T`, `@unchecked`, suy kiểu lambda sau các đối số khác, hover tham số lambda, `ptr == ptr`, chỉ số
kiểu nguyên bất kỳ, ghi phần tử mảng trong union; `recv()` panic khi kênh đóng, thread Windows dùng
`<windows.h>`, `secure_bytes` một lời gọi, panic trong module Python → `RuntimeError`, `.so` Python cho
Linux dùng glibc, kiểm độ dài mảng struct C với header; `--target js`, std `fs`/`random`/`crypto` trên JS,
`--release` chạy `dg-opt`, cache `path` dep băm mọi file, `pack.sh` chạy trên host bất kỳ; cbind trùng tên,
bug `dg fmt` (comment sau `@attr`), đường dẫn `dg fmt` thống nhất `/`, định dạng `examples/`, test LSP với
`import c`; N5 đo bằng `bench/run.sh`.

## Đợt L1 + L2a (04/12/2026)

L1 (17 mục): module người dùng, tham chiếu trong `ref struct`, `split_half`, nối chuỗi tại chỗ (29× → ~1,7× C),
dict nhanh hơn, bỏ `NOMINMAX`, panic trong callback C được ném lại, Python ≥ 3.8, `-pthread` cho glibc, chạy không
cần `HOME`, `git =` thêm gitlab/codeberg/sr.ht, sửa JS (thông báo lỗi `fs`, làm tròn `i64→f32`, đệ quy sâu),
tối ưu IR thêm, linker tự viết sinh static-PIE + RELRO + symbol/`.eh_frame`.
L2a: closure thoát (lưu/trả về được, bắt theo giá trị), format lồng `{x:>{w}}`, Cranelift đầy đủ hơn và là
backend mặc định cho debug (Linux ~85 ms so với ~267 ms backend C), S11 `[permissions]` + script build trong
sandbox, `[host-deps]`. 4 test cũ kiểm chính các giới hạn vừa gỡ đã được đổi theo đồng ý của người dùng.

## Phát hành npm

Cấu hình trong `npm/` (theo mẫu của ngd): gói `@dungeon2k/dng` (lệnh `dg`, chọn binary qua
`optionalDependencies`, `install.js` tự cài bù khi npm bỏ qua gói nền tảng) + `@dungeon2k/dng-win32-x64` +
`@dungeon2k/dng-linux-x64` (musl tĩnh, build bằng `.github/workflows/release-build.yml`). Version lấy từ `[workspace.package]` của
`Cargo.toml`; ba `package.json` phải trùng. Phát hành: tạo `npm/.env` từ `npm/.env.example` (NPM_TOKEN),
push nhánh `release/<version>` để GitHub build và chạy thử bản Linux, rồi `npm/publish.sh` (chạy `pack.sh`: build Windows tại máy, tải bản Linux
của đúng commit đó bằng `gh`, ký, sinh THIRD-PARTY-LICENSES.txt, `npm pack --dry-run`).
`0.1.0-alpha.1`: `pack.sh` đã chạy trọn (04/12/2026, khóa thật), cài thử gói Windows bằng npm và gói Linux trong WSL
đều chạy. **Đã publish `0.1.0-alpha.1` lên npm (05/12/2026)**, cài thử từ npm trên Windows chạy đúng. Cài một lệnh không cần node: `scripts/install.ps1` / `scripts/install.sh` (tải tarball
từ registry npm, kiểm `dist.integrity` + `SHA256SUMS`, cài vào `%LOCALAPPDATA%\dg\bin` / `~/.local/bin`).
**Đã publish `0.1.7` lên npm (30/12/2026)**, commit `410a393`, tag `v0.1.7`: CI xanh 42/42 job trên Windows, Linux và macOS cho đúng commit đó (một test socket trên Windows hỏng lần đầu vì mã lỗi 10055, chạy lại thì đạt). `import rust` và `import cpp` đọc thẳng thư viện, đồ hoạ trong `std`, `task.catch_panic`. Hai bản tải từ npm trùng từng byte với bản đã ký, `dg self-update` từ 0.1.6 chạy đúng, cài từ npm đạt trên Windows và Linux. GitHub Release kèm file zip, tar.gz và `SHA256SUMS`.

**Đã publish `0.1.6` lên npm (29/12/2026)**, commit `5c9283b`, tag `v0.1.6`: CI xanh 42/42 job trên Windows, Linux và macOS cho đúng commit đó. `async` và máy chủ HTTP trên nhiều nhân. Hai bản tải từ npm trùng từng byte với bản đã ký, chữ ký hợp lệ theo khóa trong bản 0.1.4, `dg self-update` từ 0.1.4 và cài từ npm chạy đúng trên Windows và Linux (debug + release); từ nay workflow `npm install` kiểm việc này sau mỗi bản phát hành.

**Đã publish `0.1.5` lên npm (29/12/2026)**, commit `0f7b37b`, tag `v0.1.5`: CI xanh 43/43 job trên Windows, Linux và macOS cho đúng commit đó. Bản vá bốn lỗi bảo mật. Hai bản tải từ npm trùng từng byte với bản đã ký, chữ ký hợp lệ theo khóa trong bản 0.1.4, cài từ npm trên Windows chạy đúng (debug + release); gói npm Linux chưa cài thử.

**Đã publish `0.1.4` lên npm (28/12/2026)**, commit `7548817`, tag `v0.1.4`: CI xanh 38/38 job trên Windows, Linux và macOS cho đúng commit đó. Bản vá hai lỗi bảo mật SEC-01, SEC-02 của đợt audit. Hai bản tải từ npm trùng từng byte với bản đã ký, chữ ký hợp lệ theo khóa trong bản 0.1.3, cài từ npm trên Windows chạy đúng (debug + release); gói npm Linux chưa cài thử.

**Đã publish `0.1.3` lên npm (27/12/2026)**, commit `c97ff9b`, tag `v0.1.3`: CI 35 job đạt, 0 lỗi; `macos-arm64 (dg)` và `macos-arm64 (run-all)` chưa chạy với commit này vì GitHub thiếu máy. Hai bản tải từ npm trùng từng byte với bản đã ký, chữ ký hợp lệ theo khóa trong bản 0.1.2, cài từ npm trên Windows chạy đúng. npm mất khoảng 10 phút sau khi đăng mới cho tải hai gói nền tảng.

**Đã publish `0.1.2` lên npm (26/12/2026)**, commit `057bae1`, tag `v0.1.2`: CI xanh 35/35 job trên Windows, Linux và macOS (x64, arm64); bản Linux được GitHub build và chạy thử; bản Windows đã ký, chạy thử debug và release tại máy.
**Đã publish `0.1.1` lên npm (26/12/2026)**, commit `6052c48`: trên Windows, cài từ npm, `install.ps1`, `install.sh` và `dg self-update` (từ một bản `dg` build từ mã nguồn trước đó) đều chạy đúng; bản Linux được GitHub chạy thử trước khi đóng gói, gói npm Linux chưa cài thử.
**Đã publish `0.1.0-alpha.3` lên npm (24/12/2026)**, commit `8599f46`: cài thử từ npm trên Windows chạy đúng (debug + release); gói Linux chưa cài thử.
**Đã publish `0.1.0-alpha.2` lên npm (07/12/2026)** (giai đoạn 5 + MVP giai đoạn 6, commit `c899f2c`): cài thử từ npm trên Windows chạy đúng (debug + release LLVM, chữ ký hợp lệ); gói Linux chỉ thử `--version` + hello trong WSL. Gói nền tảng (~6 MB) mất ~5 phút mới hiện trên registry sau gói chính.

Chữ ký số + `dg self-update` (S14): mỗi gói nền tảng chứa thêm `dg(.exe).sig` (Ed25519 thô 64 byte trên
đúng bytes của binary) và `SHA256SUMS`; `pack.sh` ký + verify, bắt buộc env `DG_SIGNING_KEY`. `dg self-update
[--check]` đọc `https://registry.npmjs.org/@dungeon2k/dng-<plat>/latest`, so version (semver), tải tarball (chỉ
https), kiểm `dist.integrity` (sha512), kiểm chữ ký bằng khóa công khai biên dịch sẵn rồi mới thay binary.
`PUBLIC_KEY_HEX` trong `crates/dg/src/release.rs` là khóa thật; khóa bí mật ở `%USERPROFILE%\.dng-release-key\`
(ngoài repo, cần sao lưu ngoại tuyến). Phát hành: `export DG_SIGNING_KEY=<thư mục>/dng-release.key`, chạy
`npm/publish.sh`.
