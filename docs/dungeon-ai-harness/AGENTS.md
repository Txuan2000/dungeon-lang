# Dungeon (dng) — hướng dẫn cho AI agent

Bạn đang làm việc với **Dungeon**, một ngôn ngữ lập trình mới: viết gọn như Python,
chạy nhanh như Rust, toolchain một binary như Go. Tên lệnh `dng`, file nguồn `.dng`.

Dungeon KHÔNG phải Python và KHÔNG phải Rust. Mô hình của bạn chưa từng thấy ngôn ngữ
này khi huấn luyện, nên mọi kiến thức về nó phải lấy từ các file trong thư mục này.

## Đọc trước khi viết code

1. `spec/language-reference.md` — cú pháp và ngữ nghĩa (nguồn chân lý).
2. `spec/anti-patterns.md` — thói quen Python/Rust bị cấm trong Dungeon.
3. `examples/*.dng` — code mẫu chuẩn; bắt chước phong cách ở đây.
4. `spec/grammar.ebnf` — ngữ pháp khi cần độ chính xác.

## Quy tắc bắt buộc

- Chỉ dùng cú pháp có trong `spec/`. Không tự bịa từ khóa, hàm stdlib hay thuộc tính.
  Nếu cần thứ chưa có, viết `# TODO(dng-spec): <mô tả>` và nói rõ với người dùng.
- Mục nào trong spec ghi **(đề xuất)** là chưa chốt: được dùng, nhưng nhắc người dùng.
- Thụt lề 4 dấu cách, không dùng tab, không dùng `{}` cho khối lệnh, không `;`.
- Khai báo hàm bằng `fn`, có kiểu cho mọi tham số; có `-> T` khi hàm trả về giá trị.
- Không có lifetime (`'a`), không có `&` / `&mut`: dùng quy ước tham số
  mặc định (mượn đọc), `inout` (mượn sửa), `owned` (nhận quyền sở hữu).
- Không có `null`, exception, `try/except`: dùng `Option[T]`, `Result[T, E]`, toán tử `?`.
- Code không an toàn chỉ nằm trong khối `unsafe:`; hàm nhập từ C mặc định là unsafe.
- Code block trong câu trả lời dùng nhãn ```dng.

## Tự kiểm tra

Sau khi viết code, ưu tiên kiểm tra bằng compiler thật:

```bash
dng check path/to/file.dng
```

`dng check` là nguồn xác thực về kiểu, ownership và exhaustiveness. Sửa mọi dòng
`lỗi:` trước khi trả kết quả. Nếu chưa có binary `dng`, dùng linter dự phòng:

```bash
python3 tools/dng_lint.py path/to/file.dng
```

Linter chỉ bắt lỗi cú pháp phổ biến, không thay cho compiler. Dùng `dng run
path/to/file.dng` để biên dịch và chạy chương trình.

Lambda/closure và `thread` đã được hỗ trợ; closure không thoát và không được lưu lại.
Các tính năng chưa hỗ trợ: `async`/`await`, `import rust`/`import py` (giai đoạn 6),
`Rc`/`Arc`, `@export_python`, trait có tham số kiểu, và lưu closure.

Khi viết code, thêm hàm `@test` và chạy `dng test`; chạy `dng fmt` trước khi hoàn tất.
Chỉ chia sẻ dữ liệu giữa thread bằng capture chỉ đọc hoặc qua channel.

Với FFI C: gom mỗi lời gọi C vào một hàm `@safe` có khối `unsafe:` tối thiểu;
không gọi binding C trực tiếp từ logic game hoặc business logic.
