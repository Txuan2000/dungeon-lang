# Học Dungeon trong 30 phút

Hướng dẫn này đi qua toàn bộ ngôn ngữ bằng các chương trình nhỏ. Mọi khối mã `dng` trong tài liệu là
nguyên văn một đoạn của một chương trình trong [`examples/hoc/`](../../examples/hoc/); các chương trình
đầy đủ đều có file kết quả mong đợi (`.out`) và được chạy trong bộ test của repo (`tests/run/hoc_*.dng`).

| Chương | Nội dung | Thời gian |
| --- | --- | --- |
| 0 (trang này) | Cài đặt, hello world | 3 phút |
| [1. Cơ bản](01-co-ban.md) | Biến, kiểu, hàm, điều khiển luồng, định dạng chuỗi | 5 phút |
| [2. Kiểu dữ liệu](02-kieu-du-lieu.md) | `struct`, `enum`, `match`, `trait`, `Option`, `Result`, `?` | 7 phút |
| [3. Tập hợp và closure](03-tap-hop.md) | `list`, `dict`, `str`, closure | 5 phút |
| [4. Sở hữu và module](04-so-huu-module.md) | `inout`, `owned`, giá trị, `import` | 4 phút |
| [5. Làm việc với hệ thống](05-he-thong.md) | File, stdin, tham số, JSON, thread | 4 phút |
| [6. Chất lượng và triển khai](06-trien-khai.md) | `@test`, `dng fmt`, FFI C, Python, cross-compile | 4 phút |

Tham chiếu thư viện chuẩn: chạy `dng doc` rồi mở `dng-doc/index.md`.

## Cài đặt

Hiện tại cách chắc chắn là build từ mã nguồn (cần Rust toolchain):

```sh
cargo build --release -p dng
```

Binary nằm ở `target/release/dng` (Windows: `dng.exe`). Lần chạy đầu `dng` tự tải Zig ghim phiên bản và
kiểm SHA-256 (Zig là trình biên dịch C mà `dng` dùng ở phía sau).

Hoặc cài bản dựng sẵn (Windows x64, Linux x64). **Các gói npm chưa được phát hành**: hai cách dưới đây chỉ chạy
được sau khi người bảo trì chạy `npm/publish.sh` lần đầu.

- npm: `npm install -g @dungeon2k/dng` (gói `@dungeon2k/dng` kéo theo gói binary đúng nền tảng).
- Bộ cài một lệnh, không cần Node: `sh scripts/install.sh` (Linux) hoặc `powershell -File scripts\install.ps1`
  (Windows). Bộ cài tải gói nền tảng từ npm registry, kiểm `dist.integrity` (sha512) và `SHA256SUMS`, chép `dng`
  cùng file `.sig` vào `~/.local/bin` (Windows: `%LOCALAPPDATA%\dngbin`), rồi chạy `dng toolchain verify` trên
  binary vừa cài (sai thì xóa đúng file đó và dừng). Bộ cài không tự sửa `PATH`; nó in dòng cần thêm. Bước verify
  này chỉ chống hỏng file: khóa công khai nằm ngay trong binary, còn TLS + `dist.integrity` mới bảo vệ lúc tải.
  `dng self-update` mới kiểm chữ ký Ed25519 đầy đủ.

Kiểm tra:

```sh
dng --version
```

## Hello world

```dng
fn main():
    print("Xin chào, Dungeon!")
    let name = "thế giới"
    print(f"Xin chào, {name}!")
```

Lưu thành `hello.dng` rồi chạy:

```sh
dng run hello.dng
```

```text
Xin chào, Dungeon!
Xin chào, thế giới!
```

Điểm cần nhớ: thân khối thụt vào 4 dấu cách và mở bằng `:`; không có `;` hay `{ }`; chú thích bắt đầu bằng
`#`; `main` là điểm vào. `dng run` biên dịch bản debug rồi chạy; `dng build --release` cho bản tối ưu;
`dng check` chỉ kiểm tra lỗi và không cần Zig. Thử nhanh một dự án đầy đủ bằng `dng new tên_dự_án`.

Tiếp theo: [Chương 1. Cơ bản](01-co-ban.md).
