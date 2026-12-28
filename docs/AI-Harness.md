# AI Harness cho Dungeon

Bộ harness giúp AI (Claude Code, agent chạy llama.cpp) hiểu, viết và tự kiểm tra code Dungeon
bằng compiler `dg`. Bản file đầy đủ nằm trong thư mục `dungeon-ai-harness/`; file này là
bản tóm tắt để tra cứu.

## 1. Cách dùng

Nạp `AGENTS.md` và `spec/` vào context của AI, rồi bắt AI chạy `dg check` trên mọi code nó viết ra.

```
dungeon-ai-harness/
├── AGENTS.md                   # hướng dẫn ngắn cho agent (nạp đầu tiên)
├── spec/
│   ├── language-reference.md   # cú pháp + ngữ nghĩa — nguồn chân lý
│   ├── anti-patterns.md        # thói quen Python/Rust bị cấm
│   └── grammar.ebnf            # ngữ pháp, theo parser của compiler
├── examples/                   # 11 file .dg mẫu + dg.toml
├── tools/dg_lint.py           # linter, không cần thư viện ngoài
├── eval/
│   ├── tasks.jsonl             # 22 bài đánh giá, chia bốn tầng
│   ├── tests/, refs/, wrong/  # test ẩn, lời giải mẫu, lời giải sai
│   └── run_eval.py             # chấm điểm model
└── skill/SKILL.md              # skill cho Claude
```

| Môi trường | Cách nạp |
| --- | --- |
| Claude Code | Chép `AGENTS.md`, `spec/`, `examples/`, `tools/` vào gốc repo; thêm vào `CLAUDE.md` dòng "Đọc AGENTS.md trước khi đụng vào file .dg" |
| Skill của Claude | `skill/SKILL.md` → `.claude/skills/dungeon-lang/SKILL.md`; `spec/` + `examples/` vào `references/`; `dg_lint.py` vào `scripts/` |
| Agent local (llama.cpp) | System prompt = `AGENTS.md` + `language-reference.md` + `anti-patterns.md` + 3 ví dụ (tổng khoảng 30 nghìn ký tự); cho agent tool chạy `dg check file.dg`, hoặc `python3 tools/dg_lint.py --stdin` nếu binary chưa có |

Tự kiểm tra bằng `dg check file.dg`: đây là kiểm tra có thẩm quyền về kiểu, ownership
và exhaustiveness; sửa mọi dòng `lỗi:`. Dùng `dg run file.dg` để biên dịch và chạy.
`python3 tools/dg_lint.py file.dg` chỉ là phương án dự phòng khi binary chưa có.

Đã hỗ trợ: lambda (cả lưu vào biến, field và trả về, khi bắt theo giá trị), `thread`, `async`/`await`,
`import rust`, `import py`, `@export_python`, trait có tham số kiểu, `Rc`/`Arc`/`Weak`, `@no_panic`, hợp đồng
với `dg verify`, `dg test`, `dg fmt`. Chưa hỗ trợ: `const` trong mã Dungeon.

Với FFI C, wrap mọi lời gọi C trong một hàm `@safe` có khối `unsafe:` tối thiểu;
không gọi binding C trực tiếp từ logic game hoặc business logic.

Khi đặc tả thay đổi, sửa theo thứ tự: `language-reference.md` → ví dụ → luật lint → bài eval.

## 2. Quy tắc cho AI (AGENTS.md)

AI phải coi Dungeon là ngôn ngữ chưa từng thấy, và chỉ dùng cú pháp có trong `spec/`.

1. Đọc theo thứ tự: `language-reference.md` → `anti-patterns.md` → `examples/` → `grammar.ebnf`.
2. Không tự bịa từ khóa, hàm stdlib hay thuộc tính. Thiếu thì ghi `# TODO(dg-spec): ...` và báo người dùng.
3. Mục ghi **(đề xuất)** trong spec được dùng, nhưng phải nhắc là chưa chốt.
4. Thụt lề 4 dấu cách, không tab, không `{}`, không `;`.
5. `fn` có kiểu cho mọi tham số, có `-> T` khi trả về giá trị.
6. Không `&`, `&mut`, `'a`: dùng mặc định / `inout` / `owned`.
7. Không `null`, không exception: dùng `Option`, `Result`, `?`.
8. Code không an toàn chỉ nằm trong `unsafe:`; hàm FFI mặc định là unsafe.
9. Code block trong câu trả lời gắn nhãn ```` ```dg ````.
10. Chạy `dg check` và sửa mọi dòng `lỗi:` trước khi trả kết quả; nếu binary chưa có,
    dùng `dg_lint.py` làm kiểm tra dự phòng.
11. Viết hàm `@test` và chạy `dg test`; chạy `dg fmt` trước khi hoàn tất.
12. Lambda truyền cho tham số `fn` thì mượn chỉ đọc; lambda được lưu, trả về hoặc truyền cho `owned fn` thì bắt theo giá trị.
13. Chỉ chia sẻ dữ liệu giữa thread bằng capture chỉ đọc hoặc qua channel.

## 3. Thói quen sai

Model đã thấy rất nhiều Python và Rust nên hay viết trượt sang hai ngôn ngữ đó. Cột Lint là mã lỗi `dg_lint` bắt được; ô trống nghĩa là linter chưa bắt được, nên cần chạy `dg check`.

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
| `class Foo:` | `struct Foo:` + `impl Foo:` | E102 |
| tab để thụt lề | 4 dấu cách | E001 |
| sửa `self.x` trong `fn f(self)` | phải là `inout self` | |
| truyền `let` vào tham số `inout` | khai báo bằng `var` | |
| dùng biến sau khi truyền vào `owned` | clone trước, hoặc không move | |
| lưu reference vào struct thường | `ref struct`, index/handle, hoặc `Rc[T]` | |
| tự bịa hàm stdlib | `# TODO(dg-spec): ...` và hỏi người dùng | |

## 4. Ví dụ chuẩn

Mười một file mẫu trong `examples/` đều qua linter. AI dùng chúng để bắt chước phong cách viết.

| File | Nội dung |
| --- | --- |
| `01_hello.dg` | Chương trình nhỏ nhất, f-string |
| `02_fizzbuzz.dg` | `for`, `if/elif/else` |
| `03_struct_enum_match.dg` | `struct`, `enum` có dữ liệu, `match`, `inout` |
| `04_ownership.dg` | Mặc định / `inout` / `owned`, lỗi dùng sau khi move |
| `05_result_option.dg` | `Result`, `?`, `Option`, `match` lồng nhau |
| `06_generics_traits.dg` | Generic `[T: Area]`, `trait`, `impl ... for` |
| `07_ref_struct.dg` | `ref struct` làm view không copy |
| `08_concurrency.dg` | `thread.scope`, `channel` |
| `09_ffi_c.dg` | `import c`, `@safe`, `unsafe:` |
| `10_when_target.dg` | `when os == ...`, `@export_python`, `wrapping_mul` |
| `11_contracts.dg` | Hợp đồng `requires`, `ensures`, `invariant` |

## 5. Linter `dg_lint`

`tools/dg_lint.py` kiểm tra cú pháp ở mức bề mặt, chỉ dùng thư viện chuẩn của Python, thoát với mã 1 nếu có `error`. Nó bỏ qua nội dung chuỗi và chú thích, và không kiểm tra thụt lề của các dòng nằm trong ngoặc (lambda nhiều dòng, đối số xuống dòng, dict nhiều dòng).

```bash
python3 tools/dg_lint.py file.dg other.dg
python3 tools/dg_lint.py --stdin < file.dg
```

| Mã | Kiểm tra |
| --- | --- |
| E001 | Thụt lề bằng tab |
| E002 | Thụt lề không phải bội số của 4 |
| E003 | Dòng mở khối (`:` hoặc `=>`) nhưng dòng sau không thụt vào |
| E004 | Thụt lề tăng mà dòng trước không mở khối |
| E101–E115 | Các thói quen Python/Rust trong bảng mục 3 |
| E201 | Tham số của hàm có tên thiếu kiểu (trừ `self`) |
| E202 | `return` có giá trị trong hàm không khai báo `-> Kiểu` |
| E301 | Nhánh `match` không có `=>` |
| W001 | Có `;` cuối dòng (cảnh báo) |

Giới hạn: linter không kiểm tra kiểu, ownership hay tên hàm có tồn tại không; dùng `dg check` để compiler xác thực các lỗi này.

## 6. Bộ eval

22 bài trong `eval/tasks.jsonl` đo xem model có viết Dungeon đúng không. Một bài đạt khi câu trả lời khớp mọi mẫu `must_match`, code không chứa mẫu `must_not_match`, và (nếu `lint: true`) code qua `dg_lint` không có lỗi. Thêm `--dg PATH` để chạy `PATH check` trên từng khối code Dungeon; 11 bài có test ẩn thì câu trả lời còn được biên dịch rồi chạy cùng test đó, nên hãy chạy trong container hoặc máy ảo.

| Nhóm | Số bài | Kiểm tra |
| --- | --- | --- |
| write | 7 | Viết hàm, enum + match, `Result`, `Option` |
| ownership | 3 | `inout`, `owned`, `ref struct` thay cho `&` và lifetime |
| concurrency | 2 | `thread.scope` thay cho goroutine |
| ffi | 1 | `import c`, `@safe`, `unsafe:` |
| translate | 2 | Dịch từ Python; dịch hàm Rust có lifetime (phải nói rõ phương án thay thế) |
| fix | 2 | Sửa code bị viết kiểu Rust và kiểu Python |
| explain | 2 | Giải thích ownership; không bịa ra cú pháp macro |
| project | 1 | Viết `dg.toml` có `[c-deps]`, không dùng `build.rs` |
| std | 1 | Dùng đúng thư viện chuẩn |
| verify | 1 | Viết hợp đồng để `dg verify` chứng minh được |

**Kết quả đo ngày 28/12/2026** (`claude-sonnet-5-5`, mỗi bài hỏi 3 lần, chấm bằng `dg check` và test ẩn, model không có công cụ nào):

| Ngữ cảnh đưa cho model | Đạt | Biên dịch được | Qua test ẩn |
| --- | --- | --- | --- |
| Không có tài liệu | 4,5% | 0% | 0% |
| Harness trước đợt đo | 89% | 91% | 82% |
| Harness sau khi bổ sung | 100% | 100% | 100% |

- Lần đo đầu cho thấy tài liệu thiếu cách dùng `std.json` và cách chạy nhiều task cùng lúc: cả 6 câu trả lời của hai bài này đều trượt. Mục
  "async/await" và "Chữ ký hay dùng" trong `spec/language-reference.md` được thêm vì vậy; `--self-test` so chữ ký ở đó với mã của `std`.
- Con số 100% là lạc quan: tài liệu được bổ sung dựa trên chính 22 bài này, và các bài đều ngắn. Chưa đo model khác, và chưa đo việc viết cả một ứng dụng.

```bash
# gọi model qua API tương thích OpenAI (llama-server, Ollama, vLLM...)
python3 eval/run_eval.py --endpoint http://localhost:8080/v1 --save eval/out.jsonl --verbose

# mức nền khi không nạp spec, để thấy harness giúp được bao nhiêu
python3 eval/run_eval.py --endpoint http://localhost:8080/v1 --no-context

# chấm lại câu trả lời đã lưu, không gọi model
python3 eval/run_eval.py --responses eval/out.jsonl

# kiểm tra thêm bằng compiler thật
python3 eval/run_eval.py --responses eval/out.jsonl --dg /path/to/dg

# hỏi mỗi bài 5 lần, ghi số liệu ra file
python3 eval/run_eval.py --endpoint http://localhost:8080/v1 --samples 5 --json eval/out.json

# kiểm chính bộ chấm (CI chạy lệnh này)
python3 eval/run_eval.py --self-test --dg dg
```

Kết quả in theo từng bài (PASS/FAIL kèm lý do), theo nhóm, và tổng phần trăm. Nếu endpoint cần xác thực, đặt token vào biến môi trường `DG_EVAL_API_KEY`.
