---
name: dungeon-lang
description: Viết, đọc, sửa hoặc giải thích code Dungeon (dng, file .dng) — ngôn ngữ cú pháp kiểu Python, ownership kiểu Rust, toolchain một binary. Dùng khi người dùng nhắc Dungeon, dng, .dng hoặc dng.toml.
---

# Dungeon (dng)

Dungeon là ngôn ngữ mới, chưa có trong dữ liệu huấn luyện. Không suy ra cú pháp từ Python hay Rust.

## Quy trình

1. Đọc `references/language-reference.md` (cú pháp, kiểu, ownership) và `references/anti-patterns.md`.
2. Bắt chước phong cách trong `references/examples/`.
3. Viết code trong khối ```dng. Chỉ dùng cú pháp có trong spec; thiếu thì ghi `# TODO(dng-spec): ...` và báo người dùng. Mục ghi "(đề xuất)" được dùng nhưng phải nhắc là chưa chốt.
4. Chạy `dng check <file.dng>` và sửa mọi dòng `lỗi:` trước khi trả kết quả. Đây là kiểm tra
   có thẩm quyền về kiểu, ownership và exhaustiveness. Nếu binary `dng` chưa có, dùng
   `python3 scripts/dng_lint.py <file.dng>` làm kiểm tra dự phòng.
5. Dùng `dng run <file.dng>` để biên dịch và chạy chương trình.

Lambda/closure và `thread` đã được hỗ trợ. Closure chỉ được truyền trực tiếp vào tham số kiểu
`fn`, không được lưu lại. Chưa hỗ trợ: `async`/`await`, `import rust`/`import py` (giai đoạn 6),
`Rc`/`Arc`, `@export_python`, trait có tham số kiểu, và lưu closure.

Viết hàm `@test` cho code và chạy `dng test`; chạy `dng fmt` trước khi hoàn tất.
Chỉ chia sẻ dữ liệu giữa thread bằng capture chỉ đọc hoặc qua channel.

Với FFI C, gom mọi lời gọi C vào một hàm `@safe` có khối `unsafe:` tối thiểu;
không gọi binding C trực tiếp từ logic game hoặc business logic.

## Năm điều hay sai nhất

- Hàm là `fn`, mọi tham số có kiểu, khối bằng thụt lề 4 dấu cách + `:`.
- Không `&`, `&mut`, `'a`: dùng mặc định (mượn đọc), `inout` (mượn sửa), `owned` (move).
- `let` bất biến, `var` thay đổi được; không có `let mut`.
- Generic dùng `[]`: `list[int]`, `Option[T]`, `Result[T, E]`.
- Không exception, không null: `Result` + `?`, `Option` với `Some`/`None`.
