# Dungeon AI harness

Bộ file giúp AI hiểu, viết và tự kiểm tra code Dungeon (`.dng`) bằng compiler `dng`
hoặc linter dự phòng khi binary chưa có.

```
dungeon-ai-harness/
├── AGENTS.md                   # hướng dẫn ngắn cho agent (nạp đầu tiên)
├── spec/
│   ├── language-reference.md   # cú pháp + ngữ nghĩa — nguồn chân lý
│   ├── anti-patterns.md        # thói quen Python/Rust bị cấm
│   └── grammar.ebnf            # ngữ pháp bản nháp
├── examples/                   # 10 file .dng mẫu + dng.toml
├── tools/dng_lint.py           # linter bề mặt, không cần thư viện ngoài
├── eval/
│   ├── tasks.jsonl             # 17 bài đánh giá
│   └── run_eval.py             # chấm điểm model
└── skill/SKILL.md              # skill cho Claude
```

## Dùng với Claude Code

Chép `AGENTS.md`, `spec/`, `examples/`, `tools/` vào gốc repo Dungeon, rồi thêm vào `CLAUDE.md`:

```markdown
Đọc AGENTS.md trước khi đụng vào file .dng.
```

Hoặc cài làm skill: chép `skill/SKILL.md` thành `.claude/skills/dungeon-lang/SKILL.md`,
`spec/*` + `examples/` vào `references/`, `tools/dng_lint.py` vào `scripts/`.

## Dùng với agent local (llama.cpp)

- System prompt = nội dung `AGENTS.md` + `spec/language-reference.md` + `spec/anti-patterns.md`
  (khoảng 12 nghìn ký tự, cộng 3 ví dụ). Hàm `build_system_prompt()` trong `eval/run_eval.py` ghép sẵn.
- Cho agent một tool chạy `dng check file.dng` để xác thực kiểu, ownership và exhaustiveness;
  nếu chưa có binary `dng`, dùng `python3 tools/dng_lint.py --stdin` làm kiểm tra dự phòng.
- Dùng `dng run file.dng` để biên dịch và chạy chương trình.

Lambda/closure, `thread`, `dng test` và `dng fmt` đã được hỗ trợ. Closure chỉ được truyền
trực tiếp làm đối số cho tham số kiểu `fn`, không được lưu lại. Chưa hỗ trợ: `async`/`await`,
`import rust`/`import py` (giai đoạn 6), `Rc`/`Arc`, `@export_python`, trait có tham số kiểu,
và lưu closure.

AI nên viết hàm `@test` và chạy `dng test`, chạy `dng fmt` trước khi hoàn tất, đồng thời chỉ chia sẻ
dữ liệu giữa thread bằng capture chỉ đọc hoặc qua channel.

Với FFI C, wrap mọi lời gọi C trong một hàm `@safe` có khối `unsafe:` tối thiểu;
không gọi binding C trực tiếp từ logic game hoặc business logic.

## Đo chất lượng model

```bash
# server llama.cpp:  llama-server -m model.gguf --port 8080
python3 eval/run_eval.py --endpoint http://localhost:8080/v1 --save eval/out.jsonl --verbose

# mức nền khi không có spec, để thấy harness giúp được bao nhiêu
python3 eval/run_eval.py --endpoint http://localhost:8080/v1 --no-context

# chấm lại câu trả lời đã lưu
python3 eval/run_eval.py --responses eval/out.jsonl
```

Mỗi bài đạt khi: câu trả lời khớp mọi mẫu `must_match`, code không chứa mẫu `must_not_match`,
và (nếu `lint: true`) code qua `dng_lint` không có lỗi. Có thể thêm `--dng PATH` để
chạy `PATH check` trên từng khối code Dungeon.

## Giữ harness đồng bộ với đặc tả

Khi đặc tả Dungeon thay đổi: sửa `spec/language-reference.md` trước, rồi ví dụ, luật lint,
và bài eval. Chạy `dng check` trên mọi ví dụ; nếu binary chưa có, dùng
`python3 tools/dng_lint.py examples/*.dng` để kiểm tra dự phòng.
