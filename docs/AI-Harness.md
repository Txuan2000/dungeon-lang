# AI Harness cho Dungeon

Bộ harness giúp AI (Claude Code, agent chạy llama.cpp) hiểu, viết và tự kiểm tra code Dungeon
bằng compiler `dng`. Bản file đầy đủ nằm trong thư mục `dungeon-ai-harness/`; file này là
bản tóm tắt để tra cứu.

## 1. Cách dùng

Nạp `AGENTS.md` và `spec/` vào context của AI, rồi bắt AI chạy `dng check` trên mọi code nó viết ra.

```
dungeon-ai-harness/
├── AGENTS.md                   # hướng dẫn ngắn cho agent (nạp đầu tiên)
├── spec/
│   ├── language-reference.md   # cú pháp + ngữ nghĩa — nguồn chân lý
│   ├── anti-patterns.md        # thói quen Python/Rust bị cấm
│   └── grammar.ebnf            # ngữ pháp bản nháp
├── examples/                   # 10 file .dng mẫu + dng.toml
├── tools/dng_lint.py           # linter, không cần thư viện ngoài
├── eval/
│   ├── tasks.jsonl             # 17 bài đánh giá
│   └── run_eval.py             # chấm điểm model
└── skill/SKILL.md              # skill cho Claude
```

| Môi trường | Cách nạp |
| --- | --- |
| Claude Code | Chép `AGENTS.md`, `spec/`, `examples/`, `tools/` vào gốc repo; thêm vào `CLAUDE.md` dòng "Đọc AGENTS.md trước khi đụng vào file .dng" |
| Skill của Claude | `skill/SKILL.md` → `.claude/skills/dungeon-lang/SKILL.md`; `spec/` + `examples/` vào `references/`; `dng_lint.py` vào `scripts/` |
| Agent local (llama.cpp) | System prompt = `AGENTS.md` + `language-reference.md` + `anti-patterns.md` + 3 ví dụ (khoảng 12 nghìn ký tự); cho agent tool chạy `dng check file.dng`, hoặc `python3 tools/dng_lint.py --stdin` nếu binary chưa có |

Tự kiểm tra bằng `dng check file.dng`: đây là kiểm tra có thẩm quyền về kiểu, ownership
và exhaustiveness; sửa mọi dòng `lỗi:`. Dùng `dng run file.dng` để biên dịch và chạy.
`python3 tools/dng_lint.py file.dng` chỉ là phương án dự phòng khi binary chưa có.

Lambda/closure, `thread`, `dng test` và `dng fmt` đã được hỗ trợ. Closure chỉ được truyền
trực tiếp làm đối số cho tham số kiểu `fn`, không được lưu lại. Chưa hỗ trợ: `async`/`await`,
`import rust`/`import py` (giai đoạn 6), `Rc`/`Arc`, `@export_python`, trait có tham số kiểu,
và lưu closure.

Với FFI C, wrap mọi lời gọi C trong một hàm `@safe` có khối `unsafe:` tối thiểu;
không gọi binding C trực tiếp từ logic game hoặc business logic.

Khi đặc tả thay đổi, sửa theo thứ tự: `language-reference.md` → ví dụ → luật lint → bài eval.

## 2. Quy tắc cho AI (AGENTS.md)

AI phải coi Dungeon là ngôn ngữ chưa từng thấy, và chỉ dùng cú pháp có trong `spec/`.

1. Đọc theo thứ tự: `language-reference.md` → `anti-patterns.md` → `examples/` → `grammar.ebnf`.
2. Không tự bịa từ khóa, hàm stdlib hay thuộc tính. Thiếu thì ghi `# TODO(dng-spec): ...` và báo người dùng.
3. Mục ghi **(đề xuất)** trong spec được dùng, nhưng phải nhắc là chưa chốt.
4. Thụt lề 4 dấu cách, không tab, không `{}`, không `;`.
5. `fn` có kiểu cho mọi tham số, có `-> T` khi trả về giá trị.
6. Không `&`, `&mut`, `'a`: dùng mặc định / `inout` / `owned`.
7. Không `null`, không exception: dùng `Option`, `Result`, `?`.
8. Code không an toàn chỉ nằm trong `unsafe:`; hàm FFI mặc định là unsafe.
9. Code block trong câu trả lời gắn nhãn ```` ```dng ````.
10. Chạy `dng check` và sửa mọi dòng `lỗi:` trước khi trả kết quả; nếu binary chưa có,
    dùng `dng_lint.py` làm kiểm tra dự phòng.
11. Viết hàm `@test` và chạy `dng test`; chạy `dng fmt` trước khi hoàn tất.
12. Closure không thoát: chỉ truyền trực tiếp cho tham số kiểu `fn`, không lưu lại.
13. Chỉ chia sẻ dữ liệu giữa thread bằng capture chỉ đọc hoặc qua channel.

Các mục ghi **(đề xuất)** trong spec của harness, chưa có trong tài liệu chính: `if/elif/else`, `for`, `while`, `and/or/not`, `trait`, `impl Type:` / `impl Trait for Type:`, phương thức với `self` / `inout self` / `owned self`.

## 3. Thói quen sai

Model đã thấy rất nhiều Python và Rust nên hay viết trượt sang hai ngôn ngữ đó. Cột Lint là mã lỗi `dng_lint` bắt được; ô trống nghĩa là linter chưa bắt được, nên cần chạy `dng check`.

| Sai (thói quen) | Đúng trong Dungeon | Lint |
| --- | --- | --- |
| `def f(x):` | `fn f(x: int):` | E101 |
| `fn f(x):` (hàm có tên, thiếu kiểu) | `fn f(x: int):` | E201 |
| `fn f() {` … `}` | thụt lề + `:` | E114 |
| `x = 1;` | `let x = 1` | W001 |
| `let mut x = 0` | `var x = 0` | E103 |
| `&x`, `&mut x`, `&str` | mặc định / `inout` / `owned` | E104, E105 |
| `'a`, `<'a>` | không có lifetime; dùng `ref struct` | E106 |
| `Vec<T>`, `Option<T>` | `list[T]`, `Option[T]` | E107 |
| `null`, `nil` | `None` của `Option` | E108 |
| `try` / `except` / `raise` | `Result` + `?` | E109 |
| `println!`, `vec![]` | `print(...)`, `[...]` | E110 |
| `unsafe { ... }` | `unsafe:` + khối thụt lề | E111 |
| `async def` | `async fn` | E112 |
| `go f()` | `thread.scope` / `async` | E113 |
| `else if` | `elif` | E115 |
| `pass` | thân thật, hoặc `panic("TODO")` | E116 |
| `class Foo:` | `struct Foo:` + `impl Foo:` | E102 |
| tab để thụt lề | 4 dấu cách | E001 |
| sửa `self.x` trong `fn f(self)` | phải là `inout self` | |
| truyền `let` vào tham số `inout` | khai báo bằng `var` | |
| dùng biến sau khi truyền vào `owned` | clone trước, hoặc không move | |
| lưu reference vào struct thường | `ref struct`, index/handle, hoặc `Rc[T]` | |
| tự bịa hàm stdlib | `# TODO(dng-spec): ...` và hỏi người dùng | |

## 4. Ví dụ chuẩn

Mười file mẫu trong `examples/` đều qua linter. AI dùng chúng để bắt chước phong cách viết.

| File | Nội dung |
| --- | --- |
| `01_hello.dng` | Chương trình nhỏ nhất, f-string |
| `02_fizzbuzz.dng` | `for`, `if/elif/else` |
| `03_struct_enum_match.dng` | `struct`, `enum` có dữ liệu, `match`, `inout` |
| `04_ownership.dng` | Mặc định / `inout` / `owned`, lỗi dùng sau khi move |
| `05_result_option.dng` | `Result`, `?`, `Option`, `match` lồng nhau |
| `06_generics_traits.dng` | Generic `[T: Area]`, `trait`, `impl ... for` |
| `07_ref_struct.dng` | `ref struct` làm view không copy |
| `08_concurrency.dng` | `thread.scope`, `channel` |
| `09_ffi_c.dng` | `import c`, `@safe`, `unsafe:` |
| `10_when_target.dng` | `when os == ...`, `@export_python`, `wrapping_mul` |

## 5. Linter `dng_lint`

`tools/dng_lint.py` kiểm tra cú pháp ở mức bề mặt, chỉ dùng thư viện chuẩn của Python, thoát với mã 1 nếu có `error`. Nó bỏ qua nội dung chuỗi và chú thích, và không kiểm tra thụt lề của các dòng nằm trong ngoặc (lambda nhiều dòng, đối số xuống dòng).

```bash
python3 tools/dng_lint.py file.dng other.dng
python3 tools/dng_lint.py --stdin < file.dng
```

| Mã | Kiểm tra |
| --- | --- |
| E001 | Thụt lề bằng tab |
| E002 | Thụt lề không phải bội số của 4 |
| E003 | Dòng mở khối (`:` hoặc `=>`) nhưng dòng sau không thụt vào |
| E004 | Thụt lề tăng mà dòng trước không mở khối |
| E101–E116 | Các thói quen Python/Rust trong bảng mục 3 |
| E201 | Tham số của hàm có tên thiếu kiểu (trừ `self`) |
| E202 | `return` có giá trị trong hàm không khai báo `-> Kiểu` |
| E301 | Nhánh `match` không có `=>` |
| W001 | Có `;` cuối dòng (cảnh báo) |

Giới hạn: linter không kiểm tra kiểu, ownership hay tên hàm có tồn tại không; dùng `dng check` để compiler xác thực các lỗi này.

## 6. Bộ eval

17 bài trong `eval/tasks.jsonl` đo xem model có viết Dungeon đúng không. Một bài đạt khi câu trả lời khớp mọi mẫu `must_match`, code không chứa mẫu `must_not_match`, và (nếu `lint: true`) code qua `dng_lint` không có lỗi. Thêm `--dng PATH` để chạy `PATH check` trên từng khối code Dungeon.

| Nhóm | Số bài | Kiểm tra |
| --- | --- | --- |
| write | 5 | Viết hàm, enum + match, `Result`, `Option` |
| ownership | 3 | `inout`, `owned`, `ref struct` thay cho `&` và lifetime |
| concurrency | 1 | `thread.scope` thay cho goroutine |
| ffi | 1 | `import c`, `@safe`, `unsafe:` |
| translate | 2 | Dịch từ Python; dịch hàm Rust có lifetime (phải nói rõ phương án thay thế) |
| fix | 2 | Sửa code bị viết kiểu Rust và kiểu Python |
| explain | 2 | Giải thích ownership; không bịa ra cú pháp macro |
| project | 1 | Viết `dng.toml` có `[c-deps]`, không dùng `build.rs` |

```bash
# gọi model qua API tương thích OpenAI (llama-server, Ollama, vLLM...)
python3 eval/run_eval.py --endpoint http://localhost:8080/v1 --save eval/out.jsonl --verbose

# mức nền khi không nạp spec, để thấy harness giúp được bao nhiêu
python3 eval/run_eval.py --endpoint http://localhost:8080/v1 --no-context

# chấm lại câu trả lời đã lưu, không gọi model
python3 eval/run_eval.py --responses eval/out.jsonl

# kiểm tra thêm bằng compiler thật
python3 eval/run_eval.py --responses eval/out.jsonl --dng /path/to/dng
```

Kết quả in theo từng bài (PASS/FAIL kèm lý do), theo nhóm, và tổng phần trăm. Nếu endpoint cần xác thực, đặt token vào biến môi trường `DNG_EVAL_API_KEY`.
