# Dungeon (dg)

Dungeon là ngôn ngữ lập trình biên dịch, viết gọn như Python, chạy nhanh như Rust, và toàn bộ bộ công cụ nằm trong một file thực thi như Go.

## Ví dụ đầu tiên

```dg
# Vòng lặp, if/elif/else, phép chia lấy dư
fn fizzbuzz(n: int) -> str:
    if n % 15 == 0:
        return "FizzBuzz"
    elif n % 3 == 0:
        return "Fizz"
    elif n % 5 == 0:
        return "Buzz"
    else:
        return f"{n}"

fn main():
    for i in range(1, 101):
        print(fizzbuzz(i))
# In ra 100 dòng kết quả.
```

Ví dụ này lấy từ `examples/02_fizzbuzz.dg`. Muốn học cả ngôn ngữ từ đầu (cài đặt, hello world, kiểu, `match`,
`Option`/`Result`, closure, ownership, module, file/JSON, thread, `@test`, FFI C, Python, cross-compile), đọc
[Học Dungeon trong 30 phút](docs/hoc-dungeon/README.md); mọi chương trình trong đó nằm ở `examples/hoc/` và được test.

## Cài bản dựng sẵn

Windows x64 và Linux x64, bản `0.1.7` trên npm.

```sh
npm install -g @dungeon2k/dng      # cần Node 14+
sh scripts/install.sh              # Linux, không cần Node: ~/.local/bin
powershell -File scripts\install.ps1   # Windows, không cần Node: %LOCALAPPDATA%\dg\bin
```

Bộ cài kiểm `dist.integrity` (sha512) và `SHA256SUMS` của gói, rồi chạy `dg toolchain verify` trên binary vừa cài
(sai thì xóa đúng file đó). Nó không tự sửa `PATH`, chỉ in dòng cần thêm. Bước verify này chỉ chống hỏng file;
`dg self-update` kiểm chữ ký Ed25519 đầy đủ.

## Build từ mã nguồn

Yêu cầu có Rust toolchain. Tại thư mục gốc repo:

```sh
cargo build --release -p dg
```

Binary nằm tại `target/release/dg` (hoặc `target/release/dg.exe` trên Windows).

Lần chạy đầu tiên, `dg` tải Zig `0.17.1` vào `~/.dg/toolchain/zig-0.17.1/` và kiểm tra SHA-256 trước khi giải nén. Bộ nhớ cache nằm dưới `~/.dg/cache/`: cache Zig tại `~/.dg/cache/zig/`, cache build tại `~/.dg/cache/build/`. File marker `.dg-sha256` đánh dấu một bản Zig đã được xác thực.

## Cái gì cần tải

`dg` là một file chạy độc lập. Các lệnh `dg check`, `dg fmt`, `dg doc`, `dg symbols`, `dg lsp` không tải gì và chạy được ngay sau khi cài `dg`. Thành phần lớn chỉ được tải khi lệnh cần tới (SHA-256 được kiểm trước khi dùng), vào `~/.dg/toolchain/`:

| Thành phần | Tải về / trên đĩa | Lệnh cần nó |
| --- | --- | --- |
| zig `0.17.1` | khoảng 55-100 MB / khoảng 380 MB | `dg build`, `dg run`, `dg test`, `import c`/`import cpp` |
| bitwuzla `0.11.1` | vài MB / khoảng 18 MB | `dg verify`, `dg build --verify` |

`dg doctor` cho biết thiếu gì, `dg toolchain list` cho biết đã cài gì, `dg install` tải trước mọi thứ project cần để build offline.

## Các lệnh CLI

| Lệnh / cờ | Mục đích | Trạng thái |
| --- | --- | --- |
| `dg run [file.dg] [-- tham số...]` | Biên dịch debug và chạy; không có file thì tìm `dg.toml` gần nhất đi lên | Có |
| `dg run --target js [file.dg]` | Sinh JavaScript rồi chạy bằng `node` | Có |
| `dg build [file.dg] [--release] [--target X] [-o out]` | Biên dịch executable (hoặc `--python` cho `.pyd`/`.so`); `--release` dùng `-O3` | Có |
| `dg build --release --incremental [file.dg]` | Chương trình lớn: sửa xong chỉ dịch lại phần đã đổi; đổi lại, có đoạn chạy chậm hơn 0–30% | Có |
| `dg check [file.dg] [--target X] [--json]` | Chỉ kiểm tra lỗi; không cần tải Zig. `--json` in lỗi cho công cụ khác đọc | Có |
| `dg symbols <file.dg> --json` | In các hàm, kiểu và field của một file | Có |
| `dg build -g [file.dg]` | Bản có thông tin gỡ lỗi: breakpoint theo dòng `.dg`, ngăn xếp, biến (gdb, lldb, Visual Studio) | Có |
| `dg emit-c [file.dg] [--release] [--target X]` | In mã C11 sinh ra | Có |
| `dg new <tên>` | Tạo project với `dg.toml` và `src/main.dg` | Có |
| `dg targets` | Liệt kê 11 target cross-compile | Có |
| `dg --version` / `dg version` | In phiên bản `dg` và Zig ghim | Có |
| `dg install` | Tải sẵn mọi thứ project cần (zig, gói, C dep; bitwuzla nếu `[build] verify = true`) để các lần build sau chạy offline | Có |
| `dg doctor` | Kiểm tra môi trường, báo thiếu thành phần nào và cách lấy; không tải gì | Có |
| `dg toolchain list` | Liệt kê zig, bitwuzla: phiên bản, trạng thái, dung lượng, bản cũ và file tạm | Có |
| `dg toolchain install [zig\|bitwuzla\|all]` | Tải trước từng thành phần (mặc định zig, in đường dẫn) | Có |
| `dg toolchain verify [zig\|bitwuzla]` | Kiểm tra toàn vẹn (zig: file chạy và cả thư mục; exit 1 nếu hỏng). `dg toolchain verify <file>` vẫn kiểm chữ ký phát hành | Có |
| `dg toolchain remove <zig\|bitwuzla> \| --unused` | Gỡ một thành phần, hoặc dọn bản cũ và file tạm; không bao giờ xóa thư mục dg không tạo | Có |
| `dg toolchain cc <file.c> [--release] [--target X] [-o out]` | Biên dịch file C bằng Zig ghim | Có, lệnh nội bộ |
| `dg fmt [--check] [file\|thư mục...]` | Định dạng mã nguồn chuẩn | Có |
| `dg doc [--out thư mục]` | Sinh tài liệu Markdown của thư viện chuẩn từ comment `##` trong `std/*.dg` (mặc định vào `dg-doc/`) | Có |
| `dg test [file.dg] [lọc]` | Chạy các hàm `@test` của file và các module của project mà nó import | Có |
| `dg build --verify` | Chứng minh hợp đồng rồi mới build: có phản ví dụ làm panic thật thì không build, điều chưa kết luận được thì cảnh báo. Bật cho cả project: `[build] verify = true` trong `dg.toml` | Có |
| `dg verify [file.dg] [--json] [--timeout ms]` | Chứng minh `requires`, `ensures`, `invariant`, `@no_panic` cho mọi đầu vào bằng bộ giải SMT; điều kiện sai thì in phản ví dụ và chạy thử. Exit 0 chỉ khi mọi hàm được chứng minh mà không cần giả định. `--timeout` là thời gian tối đa cho mỗi câu hỏi tới bộ giải (mặc định 10000 ms); hết giờ thì điều kiện đó là "chưa kết luận được", hãy tăng lên, ví dụ `dg verify --timeout 60000` | Có |
| `dg add <gói\|raylib\|sqlite>` | Thêm C dep có sẵn, gói `@chủ/tên` từ registry, hoặc gói từ `--path DIR` / `--git URL --tag TAG` | Có |
| `dg update [@chủ/tên]` | Giải lại phiên bản registry và cập nhật `dg.lock` | Có |
| `dg audit` | Kiểm tra lỗ hổng từ `dg.lock` | Có |
| `dg publish @chủ/tên --url URL [--submit]` | Kiểm và đóng gói; `--submit` tải lên GitHub release và mở pull request vào registry (cần `gh`) | Có |
| `dg bindgen <header.h> [--target X]` | In binding Dungeon sinh từ header C | Có |
| `dg lsp` | Language server cho editor qua stdio | Có |
| `dg self-update [--check]` | Cập nhật `dg` kèm kiểm tra checksum + chữ ký Ed25519 | Có |

`dg run --target X` chỉ nhận `js` và máy hiện tại; với target khác, dùng `dg build --target X` rồi chạy binary cho target đó. Không có file `.dg` được truyền, CLI tìm `dg.toml` và `src/main.dg`.

## Trạng thái theo lộ trình

Chi tiết (đã làm, chưa làm, việc đang chờ): [TIEN-DO.md](TIEN-DO.md).

Cột "Đã có" chỉ ghi phần có mã nguồn và có test chạy trong CI (`tests/`, `crates/*/tests/`). "Một phần" là có mã nhưng còn giới hạn hoặc chưa thử trên máy thật.
Số đo và kết quả kiểm gần nhất nằm ở [TIEN-DO.md](TIEN-DO.md).

| Giai đoạn | Đã có, có test | Một phần | Chưa hỗ trợ |
| --- | --- | --- | --- |
| 1 — Lõi ngôn ngữ | Thụt lề, `fn`, `let`/`var`, `struct`, `enum` có dữ liệu, `match` đủ trường hợp, `if/elif/else`, biểu thức `a if cond else b`, `while`, `for`, `pass`, tuple (`t.0.1`), `list`, `dict` (giữ thứ tự chèn), f-string có định dạng lồng, chuỗi `"""` và chuỗi thô `r"..."`, panic khi tràn số / vượt biên / khóa vắng | — | Xuống dòng trong `{...}` của f-string; `const` trong mã Dungeon |
| 2 — Hệ kiểu | Suy luận kiểu cục bộ, generic (đơn hình hóa) + tham số kiểu tường minh `f[int]()`, `trait`/`impl` + method mặc định + tham số kiểu, `Option`/`Result`/`?`, `inout`/`owned`, `Rc[T]`/`Arc[T]`/`Weak[..]` (`tests/run/98_*`), `ref struct`, `-> ref T`, `@unchecked`, `when`, closure thoát, `@no_panic`, hợp đồng `requires`/`ensures`/`invariant` | `dg verify`: không mô tả `async fn`, con trỏ C, nội dung `dict` và `str`; chưa chạy trên macOS x64 và Windows ARM64 | Lifetime tường minh (cố ý không có) |
| 3 — FFI C | `import c "x.h"`, `[c-deps]` với `url`/`git`/`path`, SHA-256 trong `dg.lock`, nguồn C++ qua lớp bọc `extern "C"`, `import cpp "x.hpp" as x` (đọc thẳng header C++, ngoại lệ thành `Err`; chạy thử trên windows-x64 và linux-x64), `ptr[T]` + `p.cast[U]()`, `cfn(..)`, callback C, varargs, union, `array[T, N]`, `unsafe:`/`@safe`, `[permissions]` + `[build]`, `dg bindgen` | `examples/raylib_game`: CI chạy thật trên Linux (màn hình ảo); chưa chạy trên máy Mac thật | `import cpp`: template, toán tử, `std::map`/`std::function`, biến C++, `--target js` (viết hàm bọc `extern "C"` tay) |
| 4 — Toolchain một binary | Đủ CLI, debug dùng Cranelift + linker ELF/PE tự viết, `std.thread.scope` + `channel`, `--deny-unsafe`, hardening, cross-compile, `dg` tĩnh chạy trong `FROM scratch` (linux-x64/arm64) | — | Gói npm cho macOS và ARM64 |
| 5 — Trải nghiệm lập trình | `@export_python`, `std.random`/`crypto`/`json`/`process`/`net` (TCP, UDP, TLS hai phía; IOCP, epoll, kqueue), `std.regex`, `std.sqlite`, `std.graphics` (cửa sổ, hình, chữ, ảnh), `async`/`await`, `task.catch_panic`, `dg lsp` (gợi ý, tham chiếu, đổi tên, format, code action, inlay hint) + extension VS Code, gói `[deps]` + `dg add`/`update`/`audit`/`publish` | Registry duyệt gói bằng tay | — |
| 6 — Mở rộng | Release qua LLVM IR cho Windows, Linux, macOS; linker tự viết cho Windows và Linux x64/ARM64; `dg-opt`; `--target js` trên Node; `import rust` đọc thẳng crate (`tests/rust_direct.rs`) hoặc qua header C (`tests/rust_deps.rs`) và `import py` (`tests/python_call.rs`) | `import py` chỉ trao đổi dữ liệu và cần Python trên máy; `wasm32` release đi qua C | JavaScript chạy trong trình duyệt; linker riêng cho macOS (quyết định không làm) |
| 7 — Backend web | `std.http` (định tuyến, JSON, middleware, file tĩnh, `Range`, gzip, HTTPS, HTTP/2), `std.html`, `std.fetch`, `std.pool`, `std.webrtc` (kênh dữ liệu, âm thanh, hình ảnh, TURN), ứng dụng mẫu [`examples/web_todo`](examples/web_todo/README.md) có REST API và SQLite; `app.catch_panics()` để handler panic chỉ hỏng request của nó | `std.pool` mở mỗi kết nối trên một thread; `std.webrtc` không nén hay giải nén âm thanh, hình ảnh | — |
| 8 — Server game | `std.bin`, UDP, `read_bytes`/`write_bytes`, `std.ws`, tắt êm (`os.stop_signal`, `Server.drain`), `async` và máy chủ HTTP trên nhiều nhân (`task.on_threads`, `http.serve_threads`), mẫu `examples/game_server` với 1000 bot | — | Ưu tiên cuối cùng: mạng (TCP, TLS) trên `wasm32`, cần đích build WASI preview 2 vì preview 1 không mở được kết nối |

## Cấu trúc repository

- `crates/dg-ast/`: Span, SourceMap, diagnostics và AST.
- `crates/dg-ir/`: IR đơn hình hóa dạng ANF và ownership tường minh.
- `crates/dg-parse/`: lexer thụt lề INDENT/DEDENT và parser.
- `crates/dg-front/`: resolve tên, kiểu, ownership, hạ xuống IR và thư viện std nhúng.
- `crates/dg-cgen/`: sinh C11 và runtime C nhúng.
- `crates/dg-clif/`: backend debug Cranelift (mặc định cho `windows-x64`, `linux-x64`, `linux-arm64`, `macos-x64`, `macos-arm64`).
- `crates/dg-llvm/`: backend LLVM IR cho `--release` (Windows, Linux, macOS; `wasm32` đi qua C).
- `crates/dg-link/`: linker ELF (`linux-x64`, `linux-arm64`) và PE/COFF (`windows-x64`, `windows-arm64`) tự viết.
- `crates/dg-opt/`: pass tối ưu IR (`--release`).
- `crates/dg-verify/`: sinh câu hỏi SMT cho `dg verify`.
- `crates/dg-jsgen/`: backend JavaScript (`--target js`).
- `crates/dg-cbind/` & `crates/dg-fmt/`: sinh binding C (`import c`) và `dg fmt`.
- `crates/dg/`: CLI, LSP, package manager, công cụ tải và chạy Zig.
- `docs/`: đặc tả và tài liệu hỗ trợ, gồm `docs/dungeon-ai-harness/`.
- `examples/`: các chương trình `.dg` mẫu.
- `tests/`: fixture `.dg`, file `.out`, test panic/lỗi và `run_all.sh`.
- `bench/`: các bài đo tốc độ viết bằng Dungeon, Rust và C.
- `fuzz/`: standalone project `cargo-fuzz`.
- `editors/vscode/`: extension VS Code (JavaScript thuần, dùng `dg lsp`).
- `scripts/`: các bước kiểm của `make verify` và CI (sanitizer, QEMU, fuzz, trình duyệt, tính tái lập) và bộ cài `install.sh`/`install.ps1`.

## Chạy test

```sh
make verify                          # kiểm nhanh tại máy
bash tests/run_all.sh target/debug/dg # chỉ các chương trình .dg
cargo test --workspace               # đầy đủ, CI chạy ở mỗi PR
```

`run_all.sh` kiểm chương trình thường, panic, lỗi biên dịch có vị trí và gợi ý, `dg verify`, JS và FFI.

Đối với parser fuzzing:

```sh
cd fuzz
cargo +nightly fuzz run parse -- -max_total_time=60
cargo +nightly fuzz run parse_indent -- -max_total_time=60
```

## Cài extension VS Code

Tìm **Dungeon Language** trong mục Extensions, hoặc chạy:

```sh
code --install-extension dungeon2k.dungeon-language
```

Extension chạy lệnh `dg` trên PATH. Tự đóng gói từ mã nguồn: xem `editors/vscode/README.md`.

## Tài liệu

- Hướng dẫn: [Học Dungeon trong 30 phút](docs/hoc-dungeon/README.md) (ví dụ chạy được: `examples/hoc/`)
- Tham chiếu thư viện chuẩn: `dg doc` (sinh `dg-doc/index.md`)
- Đặc tả đầy đủ: `docs/Dungeon-dac-ta-va-yeu-cau.md`
- Quyết định triển khai và phạm vi: `DESIGN.md`
- AI harness, spec ngôn ngữ, ví dụ và công cụ: `docs/dungeon-ai-harness/`

**Tóm tắt:** cả 8 giai đoạn đã có bản chạy được. Giới hạn còn lại của từng phần nằm ở cột "Một phần" và "Chưa hỗ trợ" phía trên, chi tiết ở [TIEN-DO.md](TIEN-DO.md).
