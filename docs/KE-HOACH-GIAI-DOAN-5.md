# Kế hoạch: hoàn thiện giai đoạn 4 thành bản dùng được, rồi giai đoạn 5

Lập 04/12/2026, sửa cùng ngày theo quyết định của người dùng: "xong giai đoạn 4" theo đặc tả là đạt tiêu chí
toolchain, **chưa** phải bản người khác dùng được. Hai việc còn thiếu để dùng được — thư viện chuẩn cốt lõi
(5.1 + 5.2 dưới đây) và phát hành (5.3) — được làm ngay như **bước 4.H (hoàn thiện giai đoạn 4)**, phát hành
`0.1.0-alpha` khi xong, không chờ giai đoạn 5. Giai đoạn 5 thực sự còn: 5.4 gói Dungeon + audit, 5.5 async/await,
5.6 LSP nâng cao.

Mốc chính thức của giai đoạn 5 trong đặc tả ("gọi một hàm Dungeon từ Python; có gợi ý code trong VS Code")
**đã đạt** (`@export_python`, `dng lsp`). Các yêu cầu còn lại của giai đoạn: package manager (S12), `dng audit`
(S13), `async`/`await` (F16). Kế hoạch dưới đây chèn thêm phần còn thiếu để vận hành được, chủ yếu là thư viện
chuẩn, và xếp theo thứ tự: cái gì giúp viết được chương trình thật thì làm trước.

Mỗi bước có mốc nghiệm thu chạy được. Ước lượng theo nhịp đã đo: 1 đợt (3–4 agent song song + review)
≈ 1–1,5 giờ, ≈ 0,8–1,2 triệu token.

## Bước 5.1 — Thư viện chuẩn cốt lõi (ưu tiên 1, 2 đợt)

Hiện std chỉ có `fs.read_text`, `thread`, `random`, `crypto` và method cơ bản của str/list/dict.

| Nhóm | Nội dung |
| --- | --- |
| `std.io` | `read_line() -> Option[str]`, `read_all() -> str` (stdin), `write(s)` (không xuống dòng), `eprint(...)` |
| `std.os` | `args() -> list[str]`, `env(name) -> Option[str]`, `exit(code)`, `os.name`/`os.arch` lúc chạy |
| `std.fs` | `write_text`, `append_text`, `exists`, `is_dir`, `list_dir`, `create_dir_all`, `remove`, `rename`; mọi lỗi → `Result[_, fs.Error]` |
| `std.path` | `join`, `parent`, `file_name`, `extension`, `with_extension` (thuần chuỗi, `/` và `\`) |
| `std.time` | `now_ms()` (đơn điệu), `unix_ms()`, `sleep_ms(n)`, `Duration` đơn giản |
| `std.math` | `sin cos tan atan2 exp ln log10 pow floor ceil round min max clamp`, `PI`, `E`, `gcd` |
| str | `join`, `replace`, `to_upper`, `to_lower`, `find -> Option[int]`, `repeat`, `split_whitespace`, `parse_float`, `pad_left/right` |
| list | `sort()` (kiểu Ord), `sort_by(fn(a, b) -> int)`, `reverse`, `contains`, `index_of`, `extend`, `map`/`filter`/`reduce`/`any`/`all` (dùng closure đã có) |
| `std.json` | `json.parse(s) -> Result[json.Value, json.Error]`, `json.to_str(v)`, `json.Value` là enum |

Mốc 5.1: viết được bằng Dungeon và chạy đúng trên 3 nền tảng các chương trình mẫu: đếm từ trong file, tổng hợp
CSV, CLI quản lý todo lưu JSON, chương trình đọc stdin theo dòng. Các chương trình này nằm trong `examples/`
và `tests/run`. Chạy được qua backend C, Cranelift và JS (trừ phần OS không có trên JS).

## Bước 5.2 — Lỗi lúc chạy dễ hiểu (1 đợt nhỏ, làm cùng 5.1)

- Panic in **vị trí nguồn** (`file.dng:12:5`) và chuỗi hàm Dungeon đang gọi (backtrace ngắn), cho cả C,
  Cranelift (có symbol và `.eh_frame` từ L1) và JS.
- Thông báo lỗi std bằng tiếng Việt có gợi ý; mã thoát chuẩn hóa (`0` ok, `1` lỗi người dùng, `101` panic).
- Mốc: mọi ca trong `tests/panic` in thêm vị trí đúng dòng.

## Bước 5.3 — Phát hành và tài liệu (1 đợt, phần lớn chờ quyết định của người dùng)

- Phát hành npm `@dungeon2k/dng` đầu tiên (cần người dùng duyệt + giữ khóa ký); kiểm `dng self-update` với registry thật.
- Bộ cài một file theo đặc tả ("tải một file về và đặt vào PATH"): script `install.ps1`/`install.sh` tải binary
  đã ký từ npm và kiểm chữ ký (không cần Node).
- `dng doc`: sinh trang tham chiếu std từ comment `##` trong `std/*.dng`.
- Hướng dẫn "Học Dungeon trong 30 phút" + 10 ví dụ có test.
- Mốc: máy sạch cài được `dng` bằng một lệnh, chạy được ví dụ trong hướng dẫn.

## Bước 5.4 — Gói Dungeon (S12, S13; 3 đợt)

Theo thứ tự, mỗi phần dùng được ngay:

1. **Gói cục bộ:** `[deps] util = { path = "../util" }`. Gói là một thư mục có `dng.toml` + `src/`; dùng module
   system đã có (`import util`, `import util.parse`).
2. **Gói từ git/url:** như `[c-deps]`: https + SHA-256 trong `dng.lock`, phiên bản theo tag.
3. **Registry (đã chốt 04/12/2026):** chỉ mục tĩnh là **một repo GitHub** (file JSON phục vụ qua HTTPS, không
   server động). **Namespace = tên tài khoản/tổ chức GitHub**: `@ten-github/goi`; ai có tài khoản GitHub đều đăng
   được, chỉ dưới namespace của mình (hoặc tổ chức mình là thành viên). Đăng = PR vào repo chỉ mục do
   `dng publish` tạo; lần đầu kèm `namespaces/<ten>.json` chứa khóa công khai Ed25519. GitHub Actions của repo
   chỉ mục kiểm (tác giả PR sở hữu namespace qua API GitHub, chữ ký đúng khóa đã đăng ký, SHA-256 khớp, không
   sửa/xóa phiên bản đã có — chỉ yank) rồi tự merge. Đổi khóa: PR từ chính tài khoản, ký bằng khóa cũ. Tên dành
   riêng `@std`, `@dng`, `@dungeon`. Người quản trị repo chỉ duyệt tay khi mất khóa, tranh chấp tên, hoặc yank
   khẩn cấp gói độc hại (kèm cảnh báo `dng audit`). Giải phiên bản: semver, chọn bản tối thiểu thỏa mãn (MVS);
   xung đột phiên bản → lỗi rõ. Cache `~/.dng/cache/pkg/<sha256>/`, không có thư mục gói trong project.
   **Người dùng cần:** tạo repo chỉ mục (vd. `<tài-khoản>/dungeon-registry`) và chọn người quản trị.
4. **`dng audit`:** đối chiếu `dng.lock` với danh sách cảnh báo trong chỉ mục (định dạng OSV).
5. **S6 hoàn chỉnh:** `dng build` in số khối `unsafe:` cho project và cho từng gói phụ thuộc; `--deny-unsafe` áp dụng cho cả gói.
- Mốc 5.4: project dùng 2 gói (một cục bộ, một qua registry thử nghiệm), `dng audit` báo đúng một cảnh báo giả lập.

## Bước 5.5 — `async`/`await` (F16; 3–4 đợt)

Làm sau cùng vì lớn nhất và chỉ cần cho I/O nhiều kết nối/web.

1. **Ngữ nghĩa:** `async fn`, `await`, structured concurrency: `task.group(fn(g): g.spawn(...))`; task con không
   sống lâu hơn group; hủy (cancel) lan truyền; `Send` như thread. Biến đổi IR thành máy trạng thái (stackless).
2. **Runtime:** vòng lặp sự kiện một thread trên C (epoll/kqueue/IOCP hoặc poll đơn giản trước), timer.
3. **`std.net`:** TCP client/server async, DNS; ví dụ echo server, HTTP GET tối thiểu.
4. **wasm/JS:** `await` dịch sang Promise ở backend JS (đặc tả F16).
- Mốc 5.5: echo server phục vụ 1000 kết nối đồng thời trên một thread; cùng chương trình async chạy qua `--target js`.

## Bước 5.6 — LSP nâng cao (1 đợt, làm xen kẽ)

Gợi ý member sau dấu `.`, rename, tìm tham chiếu, nhảy định nghĩa xuyên module/std, định dạng khi lưu (`dng fmt`),
code action cho lỗi hay gặp (thêm `@safe`, thêm `.to_i32()`), hiển thị kiểu suy luận (inlay hint).

## Thứ tự và ước lượng

| Thứ tự | Bước | Số đợt | Thời gian |
| --- | --- | --- | --- |
| 1 | **4.H:** 5.1 std cốt lõi + 5.2 lỗi lúc chạy | 2–3 | 2–4 giờ |
| 2 | **4.H:** 5.3 phát hành `0.1.0-alpha` + tài liệu | 1 | 1–1,5 giờ (+ chờ duyệt) |
| 3 | 5.6 LSP nâng cao | 1 | 1–1,5 giờ |
| 4 | 5.4 gói Dungeon + audit | 3 | 3–5 giờ |
| 5 | 5.5 async/await | 3–4 | 4–6 giờ |
| | **Tổng** | **10–12** | **11–18 giờ** |

Sau bước 1 (≈ 2–4 giờ), Dungeon đã viết được công cụ dòng lệnh, xử lý file/CSV/JSON, game nhỏ (raylib). Sau
bước 2, người khác cài và dùng được.

## Cập nhật 05/12/2026 — 4.H xong, quyết định cho giai đoạn 5

4.H (5.1–5.3) đã làm xong, chỉ còn publish `0.1.0-alpha.1` (đã duyệt, chạy khi CI xanh). Thứ tự giai đoạn 5
đã chốt:

| # | Bước | Nội dung chính | Ước lượng |
| --- | --- | --- | --- |
| 1 | 5.0 Trả nợ | backtrace tên hàm khi panic; trait có tham số kiểu (method mặc định, bound, `impl W[int]`); tham chiếu trong `ref struct` (trả về, `inout`); rò khi panic trong module Python + thử CPython 3.8–3.13; `fs.rename` nguyên tử trên Windows; lỗi `sort` không lộ `__list_sort`; **đưa cú pháp tự thêm vào đặc tả**; **`std.process`** | 2 đợt |
| 2 | 5.6 LSP nâng cao | như trên | 1 đợt |
| 3 | 5.4 Gói Dungeon + `dng audit` | như trên | 3 đợt |
| 4 | 5.5 `async`/`await` | như trên | 3–4 đợt |

Quyết định của người dùng (05/12/2026):

1. Registry: theo đề xuất — repo chỉ mục `Txuan2000/dungeon-registry` (công khai, vì ai cũng phải đọc được),
   người quản trị là chủ tài khoản `Txuan2000`. Tạo repo khi tới bước 5.4(c), hỏi lại trước khi tạo.
2. `std.process` (chạy chương trình con): **có làm**. Đặt sau quyền: chương trình chỉ chạy được lệnh khi được
   cho phép (`[permissions]`, giống script build S11); không qua shell, đối số là list, có timeout.
3. Thứ tự: 5.0 → 5.6 → 5.4 → 5.5 (đồng ý).
4. Cú pháp tự thêm ngoài đặc tả (`const`, `array[T, N]`, `@c_type/@c_partial/@c_union/@c_varargs`, `@test`,
   `assert`, `p.cast[U]()`, `null_ptr()`): **giữ**, ghi vào đặc tả.

## Bổ sung 06/12/2026 (người dùng quyết)

- **Đánh giá an toàn bộ nhớ so với Rust:** làm **sau giai đoạn 5** (1–2 đợt). Gồm:
  - bộ test đối chiếu với các lớp lỗi mà borrow checker của Rust chặn;
  - ASan/UBSan cho panic, thread, FFI, closure và module Python; TSan cho thread;
  - fuzz phần sinh mã, so kết quả giữa các backend;
  - audit `dng_rt.h`;
  - báo cáo "An toàn bộ nhớ: Dungeon so với Rust".
- **Biên dịch ra mã máy như Rust (N1 trọn):** giữ ở **giai đoạn 6**, theo lộ trình 1a + 2 + 3:
  - bản release sinh LLVM IR rồi đưa cho LLVM của zig;
  - runtime biên dịch sẵn cho từng target;
  - linker tự viết cho PE/COFF và Mach-O;
  - khoảng 8–11 đợt.

## Tăng tốc giai đoạn 5 (06/12/2026, người dùng chốt)

Phạm vi rút về bản tối thiểu dùng được (MVP). Phần bị cắt ghi thành nợ trong `TIEN-DO.md`, có giai đoạn xử lý. Mỗi đợt chạy 3 agent, mỗi agent trong một git worktree riêng. Mỗi việc là một nhánh `wip/*`, được push để CI kiểm chứng. Merge vào `main` vẫn cần người dùng duyệt.

| Bước | MVP làm ngay | Dời (nợ) |
| --- | --- | --- |
| 5.0 | đợt hiện tại (backtrace, đặc tả, lỗi `sort`, `fs.rename`, tìm gốc project) + trait có tham số kiểu (method mặc định, bound, `impl W[int]`) + rò bộ nhớ khi panic trong module Python | mở rộng `ref struct`; thử CPython 3.8–3.13 → 5 muộn / sau GĐ5 |
| 5.6 LSP | gợi ý member sau `.`, đổi tên, tìm tham chiếu, nhảy định nghĩa xuyên module/std | định dạng khi lưu, code action, inlay hint → GĐ6 |
| 5.4 Gói | `[deps]` path + git (SHA-256 trong `dng.lock`), registry tối thiểu (chỉ mục tĩnh trên GitHub, tải + kiểm SHA-256, MVS), `dng audit` đối chiếu cảnh báo OSV | ký Ed25519 + Actions tự kiểm/tự merge PR, đếm `unsafe:` theo từng gói → GĐ6 |
| 5.5 Async | `async`/`await` máy trạng thái, `task.group`, vòng lặp sự kiện dùng `poll`, timer, `std.net` TCP, `--target js` dịch sang Promise | epoll/kqueue/IOCP, DNS bất đồng bộ, hủy lan truyền đầy đủ → GĐ6 |

Ước tính: khoảng 4–5 giờ.
