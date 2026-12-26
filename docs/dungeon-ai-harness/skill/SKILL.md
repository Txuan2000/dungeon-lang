---
name: dungeon-lang
description: Viết, đọc, sửa hoặc giải thích code Dungeon (dg, file .dg) — ngôn ngữ cú pháp kiểu Python, ownership kiểu Rust, toolchain một binary. Dùng khi người dùng nhắc Dungeon, dg, .dg hoặc dg.toml.
---

# Dungeon (dg)

Dungeon là ngôn ngữ mới, chưa có trong dữ liệu huấn luyện. Không suy ra cú pháp từ Python hay Rust.

## Quy trình

1. Đọc `references/language-reference.md` (cú pháp, kiểu, ownership) và `references/anti-patterns.md`.
2. Bắt chước phong cách trong `references/examples/`.
3. Viết code trong khối ```dg. Chỉ dùng cú pháp có trong spec; thiếu thì ghi `# TODO(dg-spec): ...` và báo người dùng. Mục ghi "(đề xuất)" được dùng nhưng phải nhắc là chưa chốt.
4. Chạy `dg check <file.dg>` và sửa mọi dòng `lỗi:` trước khi trả kết quả. Đây là kiểm tra
   có thẩm quyền về kiểu, ownership và exhaustiveness. Nếu binary `dg` chưa có, dùng
   `python3 scripts/dg_lint.py <file.dg>` làm kiểm tra dự phòng.
5. Dùng `dg run <file.dg>` để biên dịch và chạy chương trình.

Đã hỗ trợ: lambda (cả lưu vào biến, field và trả về, khi bắt theo giá trị), `thread`, `async`/`await`, `import py`, `import rust`, `@export_python`,
trait có tham số kiểu, `@no_panic`, hợp đồng `requires`/`ensures`/`invariant` (kiểm lúc chạy, chứng minh bằng `dg verify --json`). Chưa hỗ trợ: `const` trong mã Dungeon (dùng hàm trả về giá trị).

Viết hàm `@test` cho code và chạy `dg test`; chạy `dg fmt` trước khi hoàn tất.
Chỉ chia sẻ dữ liệu giữa thread bằng capture chỉ đọc hoặc qua channel.

Với FFI C, gom mọi lời gọi C vào một hàm `@safe` có khối `unsafe:` tối thiểu;
không gọi binding C trực tiếp từ logic game hoặc business logic.

## Năm điều hay sai nhất

- Hàm là `fn`, mọi tham số có kiểu, khối bằng thụt lề 4 dấu cách + `:`.
- Không `&`, `&mut`, `'a`: dùng mặc định (mượn đọc), `inout` (mượn sửa), `owned` (move).
- `let` bất biến, `var` thay đổi được; không có `let mut`.
- Generic dùng `[]`: `list[int]`, `Option[T]`, `Result[T, E]`.
- Không exception, không null: `Result` + `?`, `Option` với `Some`/`None`.
