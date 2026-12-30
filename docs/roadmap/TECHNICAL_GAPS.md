# Hiện trạng và khoảng cách kỹ thuật

- **Nền:** commit `a48fb8d` (nhánh của PR #72), 30/12/2026. Bản đã phát hành mới nhất là 0.1.6.
- **Cách làm:** đọc mã, test, workflow, tài liệu và sổ rủi ro. **Không chạy lại** bộ test trong đợt này. "Có test" nghĩa là file test tồn tại và được một script hay job CI gọi tới, không có nghĩa là tôi vừa thấy nó đạt.
- **CI lúc viết:** PR #72 còn đang chạy, nên không có kết luận CI cho đúng commit này. Theo `TIEN-DO.md`, bản 0.1.6 có 42/42 job xanh.
- Nhãn [F], [H], [R] giải thích ở `FINAL_VISION.md`.

## 1. Quy mô [F]

| Phần | Số dòng hoặc số lượng |
|---|---|
| Mã Rust của trình biên dịch (`crates/*/src`) | khoảng 62.000 dòng; lớn nhất `dg-front` 15.100, `dg` 15.100, `dg-cgen` 4.500 |
| Thư viện chuẩn viết bằng Dungeon | 46 module, 24.300 dòng, **không có khối `unsafe:` nào** |
| Hàm runtime C mà thư viện chuẩn gọi (`@extern`) | 139 |
| Runtime C | 9.300 dòng, trong đó `dg_rt.h` 8.341 |
| Thao tác dựng sẵn trong IR (`Builtin`) | khoảng 80 |
| Chương trình test: chạy / bị từ chối / panic | 246 / 330 / 101 |
| Hàm test Rust | 685 |
| Chứng minh CBMC / bản hỏng cố ý phải bị bắt | 91 / 37 |

## 2. Phân loại năng lực

Viết tắt: **IV** = IMPLEMENTED_AND_VERIFIED, **II** = IMPLEMENTED_BUT_INSUFFICIENTLY_VERIFIED, **PI** = PARTIALLY_IMPLEMENTED, **DO** = DESIGN_ONLY, **NI** = NOT_IMPLEMENTED, **KL** = KNOWN_LIMITATION.

### Ngôn ngữ và an toàn bộ nhớ

| Năng lực | Mức | Bằng chứng |
|---|---|---|
| Value semantics, `inout`/`owned`, move theo luồng, độc quyền | II | `crates/dg-front/src/check.rs`, `borrowck.rs`; `tests/fail/ms_*`. Luật chỉ có bằng văn xuôi và trong mã |
| View (`ref struct`, `-> ref`) | II | `docs/AN-TOAN-BO-NHO.md` mục 4: 11 lỗ đã tìm ra và sửa; 7 lỗ cho mã đọc bộ nhớ đã giải phóng hoặc sống quá phạm vi lọt qua bộ kiểm, phần lớn qua đường này |
| Closure, `Send`, phạm vi thread và task | IV cho các ca đã liệt kê | `check.rs` hàm `not_send`; `fail/ms_closure_*`, `fail/l2b_send_*`, `fail/ms_group_escapes_scope` |
| `Rc`/`Arc`/`Weak` | IV trong giới hạn | `tests/run/98_*`, chứng minh `shared.c`; vòng tham chiếu mạnh vẫn rò (**KL**) |
| Dọn tài nguyên tự động | **NI** | Từ khoá (`dg-parse/src/lexer.rs:47`) không có `defer`, `with`; không có `Drop` do người dùng định nghĩa. `struct Stream: fd: int` (`std/net.dg:39`) chép được và không tự đóng |
| Bắt panic theo phần việc | IV | `tests/run/c49`–`c52`; socket của phần việc bị dừng không tự đóng (**KL**, `std/task.dg:48`) |
| Trait object / dispatch động | **NI** | Không thấy trong đặc tả và tài liệu ngôn ngữ; hiện dùng `enum` hoặc `fn` |
| Bộ kiểm sở hữu được fuzz trực tiếp | **NI** | `fuzz/fuzz_targets` chỉ có `parse`, `parse_indent`; `fuzz_backends.py` sinh chương trình đúng, không cố ý sinh chương trình phải bị từ chối |

### Trình biên dịch

| Năng lực | Mức | Bằng chứng |
|---|---|---|
| Một IR duy nhất, có kiểu, sở hữu tường minh | IV về cấu trúc và kiểu | `dg-ir/src/lib.rs:1-16`, `validate.rs`; chạy cả ở bản `dg` phát hành (`main.rs:530, 546, 940, 1047`) |
| Bất biến sở hữu trên IR (không đọc sau khi chuyển, giải phóng đúng một lần) | **NI** | `docs/review-2026-12/ARCHITECTURE-REVIEW.md` mục B: "Không kiểm trong IR"; đề xuất chưa làm |
| Đặc tả ngữ nghĩa IR | **DO** | Chỉ có chú thích đầu `lib.rs` và văn xuôi trong `DESIGN.md` |
| Backend C, Cranelift, LLVM | II | `clif_diff.rs`, `llvm_diff.rs`, `run_all.sh`. Cả ba dùng chung hàm phụ và runtime C, nên lỗi ở phần chung không lộ ra khi so chéo |
| Backend JS | KL | Không có thread, kênh, `Weak`, SQLite, DTLS |
| Bộ tối ưu bỏ phép kiểm biên và tràn | II | `dg-opt/src/facts.rs`; có test, so trước/sau trên cả kho chương trình. Không có phép kiểm từng lần dịch |
| Đối chiếu bằng chương trình ngẫu nhiên | IV cho phần tính toán | `scripts/fuzz_backends.py`, 3 phút mỗi PR, 1 giờ mỗi tuần. Bộ sinh **không** có thread, `async`, `Rc`, closure cất lại |
| Linker riêng (ELF, PE) | II | So hành vi với bản lld trên máy chủ. Mach-O **NI** (dùng zig, theo quyết định) |
| Build tái lập cùng máy | IV | `check_reproducible.sh`, hai job CI |
| Build tái lập giữa Linux và Windows | PI | Job `repro-compare` có `continue-on-error: true` |
| Self-hosting | **NI** | Không có phần nào của trình biên dịch viết bằng Dungeon |

### Kiểm chứng

| Năng lực | Mức | Bằng chứng |
|---|---|---|
| `requires`, `ensures`, `invariant`, `old`, `result` | IV | `tests/verify`, luôn được kiểm lúc chạy |
| `@no_panic` | IV | 76.500 hàm sinh ngẫu nhiên theo `DESIGN.md`; `crates/dg-front/tests/no_panic.rs` |
| `dg verify` qua Bitwuzla | II | Số chính xác từng bit, list là độ dài cộng mảng, phản ví dụ được chạy thật. `scripts/fuzz_verify.py` đối chiếu với Python |
| Chứng minh có kết thúc, biến ma, bất biến của kiểu dữ liệu | **NI** | `DESIGN.md` nêu rõ không bảo đảm kết thúc; không có cú pháp cho hai phần sau |
| Nội dung `str`, `dict`, list lồng nhau, `async`, đồng thời | **NI** | Mã `unsupported_code` của `dg-verify` |
| Chứng minh runtime C | IV trong giới hạn nhỏ | `tests/proofs`, danh sách 3–5 phần tử, một thread. Xen kẽ thread chỉ do TSan kiểm |

### Runtime và thư viện

| Năng lực | Mức | Bằng chứng |
|---|---|---|
| Bộ cấp phát | KL | Dùng `malloc` của hệ thống; chưa có số đo so với bộ cấp phát khác |
| `async`: một executor mỗi thread, `task.on_threads` | IV | `docs/THIET-KE-ASYNC-NHIEU-NHAN.md`; epoll, kqueue, IOCP. Task không chuyển thread (chủ đích) |
| Huỷ một task theo yêu cầu | **NI** | Chỉ huỷ khi panic trong nhóm hoặc khi `main` xong; hạn giờ chỉ có ở từng thao tác mạng |
| HTTP/1.1, HTTP/2, WebSocket, WebRTC, TLS | IV | Có giới hạn mặc định (`std/http.dg:180-232`), job `browsers`, `sanitize-tls` |
| Unix socket | **NI** | Không có `AF_UNIX` trong runtime |
| Thu hồi chứng chỉ | PI | CRL, tự tải khi bật `check_revoked`; mặc định tắt; không có OCSP |
| File: đọc, ghi cả file | IV | `std/fs.dg` |
| File: ghi giữ handle, quyền, `fsync`, theo dõi thay đổi | **NI** | Đã có `fs.read_part` và `fs.lines`; danh sách hàm `std/fs.dg`; lời gọi file là đồng bộ nên chặn vòng lặp `async` |
| Dừng êm | IV | `os.stop_signal`, `Server.drain`; `crates/dg/tests/stop_signal.rs` |
| Log, số đo vận hành, trace | **NI** | Không có module trong `std` |
| Backtrace ở bản release | **NI** | `DG_BT` chỉ bật ở bản debug |
| Atomic, `RwLock` cho người dùng | **NI** | Có `Arc.update`, kênh |

### Công cụ và phát hành

| Năng lực | Mức | Bằng chứng |
|---|---|---|
| Gói: semver, khoá, nguồn path/git/registry | IV | `registry.rs`, `pkg.rs`; `crates/dg/tests/registry.rs` |
| Project nhiều gói (workspace) | **NI** | Không có xử lý trong `cdeps.rs`, `main.rs` |
| Chữ ký gói, lệnh yank | **NI** | sha256 nằm trong chỉ mục không ký; cờ `yanked` được đọc nhưng không có lệnh đặt |
| LSP | IV cho bộ hiện có | Chưa có signature help, semantic tokens, tìm symbol toàn project |
| Debugger | PI | Có DWARF/PDB với `-g`; chưa có cấu hình debug trong extension |
| Profiler, độ phủ test, REPL | **NI** | Không có lệnh |
| `dg test` | PI | Chạy tuần tự, lọc theo chuỗi con |
| Bản cài sẵn | PI | Chỉ windows-x64 và linux-x64; CI vẫn chạy test trên macOS và ARM64 |
| Tài liệu tham chiếu ngôn ngữ | PI | Đầy đủ nhất là `docs/dungeon-ai-harness/spec/language-reference.md` (654 dòng) |
| Chính sách ổn định, edition | **NI** | Không có văn bản |

## 3. Sổ khoảng cách

Mức ưu tiên theo hậu quả: P0 = hỏng bộ nhớ, bảo mật; P1 = sai kết quả hoặc chặn dùng thật; P2 = hiệu năng, hệ sinh thái; P3 = tiện nghi.

**[F] Không có lỗi P0 nào đang mở mà dự án biết.** Các mục P0 dưới đây là **thiếu bằng chứng ở nơi mà hậu quả là P0**.

| Mã | P | Khoảng cách | Vì sao đáng lo | Phase |
|---|---|---|---|---|
| G-01 | P0 | Luật sở hữu không có đặc tả đánh số, và không có phép kiểm thứ hai độc lập | [F] Bảy lần một chương trình sống quá phạm vi đã lọt qua bộ kiểm duy nhất (lỗ 1, 2, 6, 7, 8, 9, 11 ở `AN-TOAN-BO-NHO.md`). [H] Còn lỗ chưa biết | 1 |
| G-02 | P0 | Không fuzz bộ kiểm sở hữu với ASan | [F] Bộ sinh hiện tại chạy UBSan và bộ đếm cấp phát, không ASan; đọc bộ nhớ đã giải phóng có thể không lộ | 1 |
| G-03 | P0 | Runtime C là một file 8.341 dòng, xen kẽ thread chỉ do TSan kiểm | [F] TSan chỉ thấy cách xen kẽ đã xảy ra | 1 |
| G-04 | P0 | Mã runtime riêng của Windows và macOS không qua ASan/TSan | [F] Job `sanitize` chỉ chạy Linux x64; IOCP, Schannel, kqueue nằm ngoài | 1 |
| G-05 | P1 | Tài nguyên hệ điều hành không tự đóng | [F] Quên `close()` hoặc `?` thoát sớm là rò handle. Không phải lỗi bộ nhớ vì số hiệu có thế hệ, nhưng làm máy chủ cạn kết nối | 1 |
| G-06 | P1 | IR không có ngữ nghĩa chuẩn | So chéo chỉ cho biết các backend giống nhau, không cho biết bên nào đúng | 2 |
| G-07 | P1 | Phép bỏ kiểm biên và kiểm tràn không được kiểm lại | Suy luận sai ở `facts.rs` biến panic thành lỗi bộ nhớ (hậu quả P0) | 2 |
| G-08 | P1 | Đường dịch `async` và thread không có trong bộ sinh ngẫu nhiên | `asynclower.rs` (851 dòng) chỉ do test viết tay kiểm | 2 |
| G-09 | P1 | Không chẩn đoán được bản release | Không log, không backtrace, không profiler | 5 |
| G-10 | P1 | Không huỷ được task theo yêu cầu, file chặn vòng lặp sự kiện | Không đặt được hạn cho cả một yêu cầu | 5 |
| G-11 | P1 | Chỉ mục và gói không có chữ ký | [F] Tin cậy dựa vào việc duyệt PR trên GitHub | 6 |
| G-12 | P1 | Không có cam kết ổn định | Người dùng thật không nâng cấp yên tâm được | 6 |
| G-13 | P2 | Không canh hồi quy hiệu năng | [F] `bench/run.sh` không nằm trong CI; bảng N5 đo trên một máy Windows, nhiễu ±10%. `http-bench.yml` đo HTTP trên bốn hệ máy nhưng không có ngưỡng | 3 |
| G-14 | P2 | `dg verify` thiếu bất biến kiểu, kết thúc, `dict`, `str` | Chưa chứng minh được cấu trúc dữ liệu thật | 4 |
| G-15 | P2 | Bản release phải tin máy của người bảo trì | [F] Bản Windows build và ký tại máy; không có provenance, SBOM | 7 |
| G-16 | P2 | Chưa có ứng dụng lớn viết bằng Dungeon trong repo | [F] Mẫu lớn nhất, `game_server`, khoảng 600 dòng | 9 |
| G-17 | P2 | Dịch bản release của chương trình lớn chậm | [F] 730 nghìn dòng LLVM IR: 57–80 giây, sửa một chỗ với `--incremental` 2,9–5,8 giây | 3 |
| G-18 | P3 | Self-hosting | Không chặn ai dùng ngôn ngữ | 8 |

## 4. Điều chưa biết (UNKNOWN)

- Tỉ lệ dòng mã được test phủ: chưa từng đo.
- Bộ nhớ và thời gian của `dg` trên project trên 10.000 dòng nguồn: không có số đo theo dòng nguồn.
- Hiệu năng `bench/run.sh` trên Linux và macOS: không có bảng.
- Chi phí biến riêng theo thread trên macOS và Linux: `docs/THIET-KE-ASYNC-NHIEU-NHAN.md` ghi là chưa đo.
- CI của repo registry có chặn đúng `@chủ` không: repo khác, chưa kiểm trong đợt này.
- Số bản cài và số gói bên ngoài: không có dữ liệu.

## 5. Sổ rủi ro cũ đối chiếu lại

`docs/audit/RISK_REGISTER.md` ghi R-01 tới R-16 đã sửa, riêng R-06, R-10, R-11 còn một phần. Ba phần còn lại đi vào roadmap này: R-06 → việc T0.3, R-10 (TLS trên wasm) → việc T7.6, R-11 (phạm vi fuzz) → việc T1.4 và T2.4.
