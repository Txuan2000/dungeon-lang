# Dungeon (dng)

Dungeon là ngôn ngữ lập trình biên dịch, viết gọn như Python, chạy nhanh như Rust, và toàn bộ bộ công cụ nằm trong một file thực thi như Go.

## Ví dụ đầu tiên

```dng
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

Ví dụ này lấy từ `examples/02_fizzbuzz.dng`. Muốn học cả ngôn ngữ từ đầu (cài đặt, hello world, kiểu, `match`,
`Option`/`Result`, closure, ownership, module, file/JSON, thread, `@test`, FFI C, Python, cross-compile), đọc
[Học Dungeon trong 30 phút](docs/hoc-dungeon/README.md); mọi chương trình trong đó nằm ở `examples/hoc/` và được test.

## Cài bản dựng sẵn

Windows x64 và Linux x64, bản thử nghiệm `0.1.0-alpha.2` trên npm.

```sh
npm install -g @dungeon2k/dng      # cần Node 14+
sh scripts/install.sh              # Linux, không cần Node: ~/.local/bin
powershell -File scripts\install.ps1   # Windows, không cần Node: %LOCALAPPDATA%\dng\bin
```

Bộ cài kiểm `dist.integrity` (sha512) và `SHA256SUMS` của gói, rồi chạy `dng toolchain verify` trên binary vừa cài
(sai thì xóa đúng file đó). Nó không tự sửa `PATH`, chỉ in dòng cần thêm. Bước verify này chỉ chống hỏng file;
`dng self-update` kiểm chữ ký Ed25519 đầy đủ.

## Build từ mã nguồn

Yêu cầu có Rust toolchain. Tại thư mục gốc repo:

```sh
cargo build --release -p dng
```

Binary nằm tại `target/release/dng` (hoặc `target/release/dng.exe` trên Windows).

Lần chạy đầu tiên, `dng` tải Zig `0.17.1` vào `~/.dng/toolchain/zig-0.17.1/` và kiểm tra SHA-256 trước khi giải nén. Bộ nhớ cache nằm dưới `~/.dng/cache/`: cache Zig tại `~/.dng/cache/zig/`, cache build tại `~/.dng/cache/build/`. File marker `.dng-sha256` đánh dấu một bản Zig đã được xác thực.

## Các lệnh CLI

| Lệnh / cờ | Mục đích | Trạng thái |
| --- | --- | --- |
| `dng run [file.dng] [-- tham số...]` | Biên dịch debug và chạy; không có file thì đọc `dng.toml` ở thư mục hiện tại | Có |
| `dng build [file.dng] [--release] [--target X] [-o out]` | Biên dịch executable; `--release` dùng `-O3`, mặc định dùng `-O0` | Có |
| `dng check [file.dng] [--target X]` | Chỉ kiểm tra lỗi; không cần tải Zig | Có |
| `dng emit-c [file.dng] [--release] [--target X]` | In mã C11 sinh ra | Có |
| `dng new <tên>` | Tạo project với `dng.toml` và `src/main.dng` | Có |
| `dng targets` | Liệt kê các target cross-compile | Có |
| `dng --version` / `dng version` | In phiên bản `dng` và Zig ghim | Có |
| `dng toolchain install` | Cài/chạy xác thực Zig ghim | Có, lệnh nội bộ |
| `dng toolchain cc <file.c> [--release] [--target X] [-o out]` | Biên dịch file C bằng Zig ghim | Có, lệnh nội bộ |
| `dng fmt [file.dng]` | Định dạng mã nguồn | Chưa hỗ trợ — giai đoạn 4 |
| `dng doc [--out thư mục]` | Sinh tài liệu Markdown của thư viện chuẩn từ comment `##` trong `std/*.dng` (mặc định vào `dng-doc/`) | Có |
| `dng test [file.dng]` | Chạy test Dungeon | Chưa hỗ trợ — giai đoạn 4 |
| `dng add <gói>` | Thêm package | Chưa hỗ trợ — giai đoạn 5 |
| `dng lsp` | Ngôn ngữ server cho editor | Chưa hỗ trợ — giai đoạn 5 |
| `dng audit` | Kiểm tra lỗ hổng từ `dng.lock` | Chưa hỗ trợ — giai đoạn 5 |

`dng run --target X` không được hỗ trợ; dùng `dng build --target X` rồi chạy binary cho target đó. Không có file `.dng` được truyền, CLI tìm `dng.toml` và `src/main.dng`.

## Trạng thái theo lộ trình

Chi tiết (đã làm, chưa làm, việc đang chờ): [TIEN-DO.md](TIEN-DO.md).

Đo ngày 04/12/2026: `cargo test --workspace` 356/356, `tests/run_all.sh` 317/317, clippy `-D warnings` sạch. `examples/raylib_game` build và chạy trên windows-x64.

| Giai đoạn | Đã chạy được | Chưa làm |
| --- | --- | --- |
| 1 — Lõi ngôn ngữ | ✅ **Hoàn thành. Mốc: `dng run fizzbuzz.dng`.** Thụt lề, `fn`, `let`/`var`, `struct`, `enum` có dữ liệu, `match` đủ trường hợp, `if/elif/else`, `while`, `for`, tuple (`t.0.1`), `list`, `dict` (giữ thứ tự chèn), f-string có định dạng `{x:>5}` `{x:.2}` `{x:x}`, chuỗi nhiều dòng `"""`, backend sinh C, panic khi tràn số / vượt biên / khóa vắng | Định dạng lồng `{x:{w}}`, xuống dòng trong `{...}` của f-string |
| 2 — Hệ kiểu | ✅ **Hoàn thành. Mốc: báo lỗi dùng biến sau khi move.** Suy luận kiểu cục bộ, generic (đơn hình hóa) + tham số kiểu tường minh `f[int]()`, `trait`/`impl` + method mặc định, `impl Stack[T]:`, bound kiểm tra trong thân generic, `Option`/`Result`/`?`, `inout`/`owned`, độc quyền khi gọi, đóng băng khi duyệt, `ref struct`, cấm kiểu đệ quy theo giá trị, `when` | Lambda/closure (giai đoạn 4 cùng `thread.scope`), trait có tham số kiểu |
| 3 — FFI C | ✅ **Hoàn thành. Mốc: game raylib `examples/raylib_game`.** `import c "x.h"` tự sinh binding qua `zig translate-c` (cả macro hằng như `RAYWHITE`, chỉ lấy tên của header project), `[c-deps]` với `url`/`git`+`tag` (github)/`path`, SHA-256 trong `dng.lock`, build bằng `zig cc` có cache, `ptr[T]` + `p.cast[U]()`, callback C, hàm varargs, union, mảng cố định `array[T, N]`, hàm C chỉ gọi trong `unsafe:`, `@safe`, `dng bindgen` | Bảng raylib cho linux/macos (cần header hệ thống ngoài zig) |
| 4 — Toolchain một binary | ✅ **Xong. Mốc đạt** (kiểm tại máy): `dng` tĩnh trong image `FROM scratch` build cho linux-x64/arm64. `run`/`build`/`check`/`emit-c`/`new`/`targets`/`test`/`fmt`/`add`/`self-update` (ký Ed25519 + checksum), lambda/closure, `std.thread.scope` + `channel` + `Send`/`Sync`, `--deny-unsafe`, hardening, Zig ghim hash, cross-compile 8 target, build tái lập | N1 chưa trọn: zig vẫn cần cho helper C, release và Windows; backend debug Cranelift + linker ELF tự viết (`--backend clif`, linux-x64) chưa là mặc định |
| 5 — Trải nghiệm lập trình | `@export_python` (`dng build --python` → module Python, mốc của giai đoạn), `std.random` + `std.crypto`, `dng lsp` + extension VS Code: lỗi khi gõ, hover kiểu, outline, nhảy định nghĩa, gợi ý; thông báo lỗi có dòng/cột và cách sửa | async/await, registry, `audit` |
| 6 — Mở rộng | Crate backend JS (`dng-jsgen`) và tối ưu IR (`dng-opt`) — chưa nối vào CLI | `--target js`, tối ưu ở `--release`, Rust/C++/Python |
| 7 — Backend web | Chưa bắt đầu; mục tiêu là ứng dụng web mẫu có REST API, lưu dữ liệu và phục vụ trang tĩnh ([kế hoạch](docs/KE-HOACH-GIAI-DOAN-7.md)) | HTTP server cấp ứng dụng, định tuyến, middleware, JSON và pool cơ sở dữ liệu |
| 8 — Server game | Chưa bắt đầu; kế hoạch chi tiết tại [docs/KE-HOACH-GIAI-DOAN-8.md](docs/KE-HOACH-GIAI-DOAN-8.md) | `bytes`, UDP, WebSocket, executor đa luồng và tải thử 1000 người chơi |

## Cấu trúc repository

- `crates/dng-ast/`: Span, SourceMap, diagnostics và AST.
- `crates/dng-ir/`: IR đơn hình hóa dạng ANF và ownership tường minh.
- `crates/dng-parse/`: lexer thụt lề INDENT/DEDENT và parser.
- `crates/dng-front/`: resolve tên, kiểu, ownership, hạ xuống IR và thư viện std nhúng.
- `crates/dng-cgen/`: sinh C11 và runtime C nhúng.
- `crates/dng/`: CLI, công cụ tải và chạy Zig.
- `docs/`: đặc tả và tài liệu hỗ trợ, gồm `docs/dungeon-ai-harness/`.
- `examples/`: các chương trình `.dng` mẫu.
- `tests/`: fixture `.dng`, file `.out`, test panic/lỗi và `run_all.sh`.
- `fuzz/`: standalone project `cargo-fuzz`.
- `editors/vscode/`: extension VS Code tối thiểu không dùng TypeScript/runtime.
- `scripts/`: script kiểm tra truy cập host và tính reproducible.

## Chạy test

```sh
cargo test --workspace
bash tests/run_all.sh <dng>
```

Trong CI, path thường dùng là `target/debug/dng`, ví dụ `bash tests/run_all.sh target/debug/dng`. Script kiểm tra test thường, panic và lỗi có span/hint.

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
code --install-extension dungeon-lang-0.1.0.vsix
```

Sau đó reload VS Code.

## Tài liệu

- Hướng dẫn: [Học Dungeon trong 30 phút](docs/hoc-dungeon/README.md) (ví dụ chạy được: `examples/hoc/`)
- Tham chiếu thư viện chuẩn: `dng doc` (sinh `dng-doc/index.md`)
- Đặc tả đầy đủ: `docs/Dungeon-dac-ta-va-yeu-cau.md`
- Quyết định triển khai và phạm vi: `DESIGN.md`
- AI harness, spec ngôn ngữ, ví dụ và công cụ: `docs/dungeon-ai-harness/`

**Tóm tắt:** giai đoạn 1–2 đạt mốc và có test; toolchain một binary (giai đoạn 4) đã có phần build/cross-compile qua Zig ghim; FFI, thread, LSP, package và các backend khác là việc tiếp theo.
