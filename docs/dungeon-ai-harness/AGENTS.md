# Dungeon (dg) — hướng dẫn cho AI agent

Bạn đang làm việc với **Dungeon**, một ngôn ngữ lập trình mới: viết gọn như Python,
chạy nhanh như Rust, toolchain một binary như Go. Tên lệnh `dg`, file nguồn `.dg`.

Dungeon KHÔNG phải Python và KHÔNG phải Rust. Mô hình của bạn chưa từng thấy ngôn ngữ
này khi huấn luyện, nên mọi kiến thức về nó phải lấy từ các file trong thư mục này.

## Đọc trước khi viết code

1. `spec/language-reference.md` — cú pháp và ngữ nghĩa (nguồn chân lý).
2. `spec/anti-patterns.md` — thói quen Python/Rust bị cấm trong Dungeon.
3. `examples/*.dg` — code mẫu chuẩn; bắt chước phong cách ở đây.
4. `spec/grammar.ebnf` — ngữ pháp khi cần độ chính xác.

## Quy tắc bắt buộc

- Chỉ dùng cú pháp có trong `spec/`. Không tự bịa từ khóa, hàm stdlib hay thuộc tính.
  Nếu cần thứ chưa có, viết `# TODO(dg-spec): <mô tả>` và nói rõ với người dùng.
- Mục nào trong spec ghi **(đề xuất)** là chưa chốt: được dùng, nhưng nhắc người dùng.
- Thụt lề 4 dấu cách, không dùng tab, không dùng `{}` cho khối lệnh, không `;`.
- Khai báo hàm bằng `fn`, có kiểu cho mọi tham số; có `-> T` khi hàm trả về giá trị.
- Không có lifetime (`'a`), không có `&` / `&mut`: dùng quy ước tham số
  mặc định (mượn đọc), `inout` (mượn sửa), `owned` (nhận quyền sở hữu).
- Không có `null`, exception, `try/except`: dùng `Option[T]`, `Result[T, E]`, toán tử `?`.
- Code không an toàn chỉ nằm trong khối `unsafe:`; hàm nhập từ C mặc định là unsafe.
- Code block trong câu trả lời dùng nhãn ```dg.

## Tự kiểm tra

Sau khi viết code, ưu tiên kiểm tra bằng compiler thật:

```bash
dg check path/to/file.dg
dg check path/to/file.dg --json     # lỗi, vị trí và cách sửa dạng JSON
dg symbols path/to/file.dg --json   # các hàm, kiểu, field
```

`dg check` là nguồn xác thực về kiểu, ownership và exhaustiveness. Sửa mọi dòng
`lỗi:` trước khi trả kết quả. Nếu chưa có binary `dg`, dùng linter dự phòng:

```bash
python3 tools/dg_lint.py path/to/file.dg
```

Linter chỉ bắt lỗi cú pháp phổ biến, không thay cho compiler. Dùng `dg run
path/to/file.dg` để biên dịch và chạy chương trình.

Đã hỗ trợ: lambda (cả lưu vào biến, field và trả về, khi bắt theo giá trị), `thread`, `async`/`await`, `import py`, `import rust`, `@export_python`,
trait có tham số kiểu, `@no_panic`, hợp đồng `requires`/`ensures`/`invariant` (kiểm lúc chạy, chứng minh bằng `dg verify --json`). Chưa hỗ trợ: `const` trong mã Dungeon (dùng hàm trả về giá trị).

Thư viện chuẩn: bảng "Thư viện chuẩn" trong `spec/language-reference.md` cho biết module nào làm việc gì; `dg doc` sinh chữ ký đầy đủ.

Khi viết code, thêm hàm `@test` và chạy `dg test`; chạy `dg fmt` trước khi hoàn tất.
Chỉ chia sẻ dữ liệu giữa thread bằng capture chỉ đọc hoặc qua channel.

Với FFI C: gom mỗi lời gọi C vào một hàm `@safe` có khối `unsafe:` tối thiểu;
không gọi binding C trực tiếp từ logic game hoặc business logic.
