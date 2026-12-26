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

Windows x64 và Linux x64, bản `0.1.1` trên npm.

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

## Các lệnh CLI

| Lệnh / cờ | Mục đích | Trạng thái |
| --- | --- | --- |
| `dg run [file.dg] [-- tham số...]` | Biên dịch debug và chạy; không có file thì tìm `dg.toml` gần nhất đi lên | Có |
| `dg run --target js [file.dg]` | Sinh JavaScript rồi chạy bằng `node` | Có |
| `dg build [file.dg] [--release] [--target X] [-o out]` | Biên dịch executable (hoặc `--python` cho `.pyd`/`.so`); `--release` dùng `-O3` | Có |
| `dg check [file.dg] [--target X]` | Chỉ kiểm tra lỗi; không cần tải Zig | Có |
| `dg build -g [file.dg]` | Bản có thông tin gỡ lỗi: breakpoint theo dòng `.dg`, ngăn xếp, biến (gdb, lldb, Visual Studio) | Có |
| `dg emit-c [file.dg] [--release] [--target X]` | In mã C11 sinh ra | Có |
| `dg new <tên>` | Tạo project với `dg.toml` và `src/main.dg` | Có |
| `dg targets` | Liệt kê 11 target cross-compile | Có |
| `dg --version` / `dg version` | In phiên bản `dg` và Zig ghim | Có |
| `dg toolchain install` | Cài/chạy xác thực Zig ghim | Có, lệnh nội bộ |
| `dg toolchain cc <file.c> [--release] [--target X] [-o out]` | Biên dịch file C bằng Zig ghim | Có, lệnh nội bộ |
| `dg fmt [--check] [file\|thư mục...]` | Định dạng mã nguồn chuẩn | Có |
| `dg doc [--out thư mục]` | Sinh tài liệu Markdown của thư viện chuẩn từ comment `##` trong `std/*.dg` (mặc định vào `dg-doc/`) | Có |
| `dg test [file.dg] [lọc]` | Chạy các hàm `@test` | Có |
| `dg verify [file.dg] [--json]` | Chứng minh `requires`, `ensures`, `invariant`, `@no_panic` cho mọi đầu vào bằng bộ giải SMT; điều kiện sai thì in phản ví dụ và chạy thử | Có |
| `dg add <gói\|raylib\|sqlite>` | Thêm C dep có sẵn hoặc gói `@chủ/tên` từ registry | Có |
| `dg update [@chủ/tên]` | Giải lại phiên bản registry và cập nhật `dg.lock` | Có |
| `dg audit` | Kiểm tra lỗ hổng từ `dg.lock` | Có |
| `dg lsp` | Language server cho editor qua stdio | Có |
| `dg self-update [--check]` | Cập nhật `dg` kèm kiểm tra checksum + chữ ký Ed25519 | Có |

`dg run --target X` không được hỗ trợ; dùng `dg build --target X` rồi chạy binary cho target đó. Không có file `.dg` được truyền, CLI tìm `dg.toml` và `src/main.dg`.

## Trạng thái theo lộ trình

Chi tiết (đã làm, chưa làm, việc đang chờ): [TIEN-DO.md](TIEN-DO.md).

Đo ngày 16/12/2026 (Windows, số mới nhất luôn ở [TIEN-DO.md](TIEN-DO.md)): `cargo test --workspace` 485/485, `tests/run_all.sh` 558/558, clippy `-D warnings` sạch. `examples/raylib_game` build trên windows-x64 (chạy thật là test opt-in).

| Giai đoạn | Đã chạy được | Chưa làm |
| --- | --- | --- |
| 1 — Lõi ngôn ngữ | ✅ **Hoàn thành. Mốc: `dg run fizzbuzz.dg`.** Thụt lề, `fn`, `let`/`var`, `struct`, `enum` có dữ liệu, `match` đủ trường hợp, `if/elif/else`, biểu thức `a if cond else b`, `while`, `for`, `pass`, tuple (`t.0.1`), `list`, `dict` (giữ thứ tự chèn), f-string có định dạng lồng, chuỗi `"""` và chuỗi thô `r"..."`, panic khi tràn số / vượt biên / khóa vắng | Xuống dòng trong `{...}` của f-string |
| 2 — Hệ kiểu | ✅ **Hoàn thành. Mốc: báo lỗi dùng biến sau khi move.** Suy luận kiểu cục bộ, generic (đơn hình hóa) + tham số kiểu tường minh `f[int]()`, `trait`/`impl` + method mặc định + tham số kiểu, `impl Stack[T]:`, `Option`/`Result`/`?`, `inout`/`owned`, độc quyền & đóng băng, `ref struct`, `-> ref T`, `@unchecked`, `when`, closure thoát | `Rc[T]`/`Arc[T]` |
| 3 — FFI C | ✅ **Hoàn thành. Mốc: `examples/raylib_game` build được trên Windows.** `import c "x.h"` qua `zig translate-c`, `[c-deps]` với `url`/`git`/`path`, SHA-256 trong `dg.lock`, `ptr[T]` + `p.cast[U]()`, callback C, varargs, union, mảng cố định `array[T, N]`, `unsafe:`/`@safe`, `[permissions]` + `[build]`, `dg bindgen` | Bảng raylib cho macOS; test chạy GUI raylib là opt-in |
| 4 — Toolchain một binary | ✅ **Đạt mốc thu hẹp** (`dg` tĩnh trong `FROM scratch` cho linux-x64/arm64). Đủ CLI (`run`/`build`/`check`/`emit-c`/`new`/`targets`/`test`/`fmt`/`doc`/`self-update`), debug mặc định dùng Cranelift + linker ELF/PE tự viết cho `windows-x64`/`linux-x64`, `std.thread.scope` + `channel`, `--deny-unsafe`, hardening, cross-compile 11 target | N1 chưa trọn: vẫn cần Zig cho helper C, LLVM/CRT và các target ngoài x64 |
| 5 — Trải nghiệm lập trình | ✅ **MVP xong:** `@export_python`, `std.random`/`crypto`/`json`/`process`/`net`, `async`/`await` (`task.group`, `task.sleep_ms`), `dg lsp` + extension VS Code (gợi ý member, tham chiếu, đổi tên, format, code action), gói `[deps]` + `dg add`/`update`/`audit` | Đăng gói (`dg publish`), `epoll`/`kqueue`, TLS POSIX/server, inlay hint |
| 6 — Mở rộng | ✅ **MVP xong (windows-x64):** release mặc định qua LLVM IR (`dg-llvm`) + linker PE (`dg-link`) có section GC, `dg-opt` (gộp dict, bỏ kiểm biên trong `range(len)`), `--target js` chạy trên Node (`dg-jsgen`) | `import rust`/`import py`/C++ (F13, S9); backend tự viết cho macOS/ARM64; JS cho trình duyệt |
| 7 — Backend web | ✅ MVP xong (24/12/2026): `std.http` (định tuyến, JSON, middleware, file tĩnh, HTTPS), ứng dụng mẫu [`examples/web_todo`](examples/web_todo/README.md) có REST API và SQLite ([kế hoạch](docs/KE-HOACH-GIAI-DOAN-7.md)) | Pool cơ sở dữ liệu bất đồng bộ (executor một thread), HTTP/2, nén, `Range` |
| 8 — Server game | Đang làm đợt 1 (`std.bin` `put_*` đã merge); kế hoạch chi tiết tại [docs/KE-HOACH-GIAI-DOAN-8.md](docs/KE-HOACH-GIAI-DOAN-8.md) | `std.bin` phần đọc/float/str, `read_bytes`/`write_bytes`, UDP, HTTP/WebSocket, tắt êm, tải 1000 người chơi |

## Cấu trúc repository

- `crates/dg-ast/`: Span, SourceMap, diagnostics và AST.
- `crates/dg-ir/`: IR đơn hình hóa dạng ANF và ownership tường minh.
- `crates/dg-parse/`: lexer thụt lề INDENT/DEDENT và parser.
- `crates/dg-front/`: resolve tên, kiểu, ownership, hạ xuống IR và thư viện std nhúng.
- `crates/dg-cgen/`: sinh C11 và runtime C nhúng.
- `crates/dg-clif/`: backend debug Cranelift (mặc định cho `windows-x64`, `linux-x64`, `linux-arm64`, `macos-x64`, `macos-arm64`).
- `crates/dg-llvm/`: backend LLVM IR cho `--release` (`windows-x64`).
- `crates/dg-link/`: linker ELF (`linux-x64`) và PE/COFF (`windows-x64`) tự viết.
- `crates/dg-opt/`: pass tối ưu IR (`--release`).
- `crates/dg-verify/`: sinh câu hỏi SMT cho `dg verify`.
- `crates/dg-jsgen/`: backend JavaScript (`--target js`).
- `crates/dg-cbind/` & `crates/dg-fmt/`: sinh binding C (`import c`) và `dg fmt`.
- `crates/dg/`: CLI, LSP, package manager, công cụ tải và chạy Zig.
- `docs/`: đặc tả và tài liệu hỗ trợ, gồm `docs/dungeon-ai-harness/`.
- `examples/`: các chương trình `.dg` mẫu.
- `tests/`: fixture `.dg`, file `.out`, test panic/lỗi và `run_all.sh`.
- `fuzz/`: standalone project `cargo-fuzz`.
- `editors/vscode/`: extension VS Code tối thiểu không dùng TypeScript/runtime.
- `scripts/`: script kiểm tra truy cập host và tính reproducible.

## Chạy test

```sh
cargo test --workspace
bash tests/run_all.sh <dg>
```

Trong CI, path thường dùng là `target/debug/dg`, ví dụ `bash tests/run_all.sh target/debug/dg`. Script kiểm tra test thường, panic và lỗi có span/hint.

Đối với parser fuzzing:

```sh
cd fuzz
cargo +nightly fuzz run parse -- -max_total_time=60
cargo +nightly fuzz run parse_indent -- -max_total_time=60
```

## Cài extension VS Code

Có thể symlink/copy thư mục `editors/vscode/` vào thư mục extension của VS Code:

- Windows: `%USERPROFILE%\.vscode\extensions\dungeon-lang`
- macOS/Linux: `~/.vscode/extensions/dungeon-lang`

Hoặc đóng gói cục bộ:

```sh
npm install --global @vscode/vsce
cd editors/vscode
vsce package
code --install-extension dungeon-lang-0.2.0.vsix
```

Sau đó reload VS Code.

## Tài liệu

- Hướng dẫn: [Học Dungeon trong 30 phút](docs/hoc-dungeon/README.md) (ví dụ chạy được: `examples/hoc/`)
- Tham chiếu thư viện chuẩn: `dg doc` (sinh `dg-doc/index.md`)
- Đặc tả đầy đủ: `docs/Dungeon-dac-ta-va-yeu-cau.md`
- Quyết định triển khai và phạm vi: `DESIGN.md`
- AI harness, spec ngôn ngữ, ví dụ và công cụ: `docs/dungeon-ai-harness/`

**Tóm tắt:** các giai đoạn 1–5 và MVP giai đoạn 6 (`--release` LLVM, linker PE/ELF, `--target js`, `dg-opt`) đã chạy được; còn lại `import rust`/`import py`/C++ (F13) và Giai đoạn 8 (Server game, đang ở đợt 1).
