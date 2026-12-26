# Dungeon AI harness

Bộ file giúp AI hiểu, viết và tự kiểm tra code Dungeon (`.dg`) bằng compiler `dg`
hoặc linter dự phòng khi binary chưa có.

```
dungeon-ai-harness/
├── AGENTS.md                   # hướng dẫn ngắn cho agent (nạp đầu tiên)
├── spec/
│   ├── language-reference.md   # cú pháp + ngữ nghĩa — nguồn chân lý
│   ├── anti-patterns.md        # thói quen Python/Rust bị cấm
│   └── grammar.ebnf            # ngữ pháp bản nháp
├── examples/                   # 10 file .dg mẫu + dg.toml
├── tools/dg_lint.py           # linter bề mặt, không cần thư viện ngoài
├── eval/
│   ├── tasks.jsonl             # 17 bài đánh giá
│   └── run_eval.py             # chấm điểm model
└── skill/SKILL.md              # skill cho Claude
```

## Dùng với Claude Code

Chép `AGENTS.md`, `spec/`, `examples/`, `tools/` vào gốc repo Dungeon, rồi thêm vào `CLAUDE.md`:

```markdown
Đọc AGENTS.md trước khi đụng vào file .dg.
```

Hoặc cài làm skill: chép `skill/SKILL.md` thành `.claude/skills/dungeon-lang/SKILL.md`,
`spec/*` + `examples/` vào `references/`, `tools/dg_lint.py` vào `scripts/`.

## Dùng với agent local (llama.cpp)

- System prompt = nội dung `AGENTS.md` + `spec/language-reference.md` + `spec/anti-patterns.md`
  (khoảng 12 nghìn ký tự, cộng 3 ví dụ). Hàm `build_system_prompt()` trong `eval/run_eval.py` ghép sẵn.
- Cho agent một tool chạy `dg check file.dg` để xác thực kiểu, ownership và exhaustiveness;
  nếu chưa có binary `dg`, dùng `python3 tools/dg_lint.py --stdin` làm kiểm tra dự phòng.
- Dùng `dg run file.dg` để biên dịch và chạy chương trình.

Đã hỗ trợ: lambda (cả lưu lại, khi bắt theo giá trị), `thread`, `async`/`await`, `import py`, `import rust`, `@export_python`, trait có tham số kiểu,
`@no_panic`, hợp đồng `requires`/`ensures`/`invariant` với `dg verify`, `dg test`, `dg fmt`.

AI nên viết hàm `@test` và chạy `dg test`, chạy `dg fmt` trước khi hoàn tất, đồng thời chỉ chia sẻ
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
và (nếu `lint: true`) code qua `dg_lint` không có lỗi. Có thể thêm `--dg PATH` để
chạy `PATH check` trên từng khối code Dungeon.

## Giữ harness đồng bộ với đặc tả

Khi đặc tả Dungeon thay đổi: sửa `spec/language-reference.md` trước, rồi ví dụ, luật lint,
và bài eval. Chạy `dg check` trên mọi ví dụ; nếu binary chưa có, dùng
`python3 tools/dg_lint.py examples/*.dg` để kiểm tra dự phòng.
