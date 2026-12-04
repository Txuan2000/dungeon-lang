#!/usr/bin/env python3
"""Chấm điểm khả năng viết Dungeon của một model.

Hai chế độ:

1. Gọi model qua API tương thích OpenAI (llama.cpp server, Ollama, vLLM, OpenRouter...):

    python3 eval/run_eval.py --endpoint http://localhost:8080/v1 --model local \
        --save eval/out.jsonl

2. Chấm lại các câu trả lời đã lưu (không gọi model):

    python3 eval/run_eval.py --responses eval/out.jsonl

Tùy chọn khác:
    --no-context     không nạp spec vào system prompt (đo mức nền của model)
    --only CATEGORY  chỉ chạy một nhóm (write, ownership, fix, translate, ...)
    --verbose        in chi tiết lý do trượt
    --dng PATH       kiểm tra thêm code bằng PATH check (timeout 30 giây)

Biến môi trường DNG_EVAL_API_KEY dùng làm Bearer token nếu endpoint cần.
"""
from __future__ import annotations

import argparse
import json
import os
import re
import subprocess
import sys
import tempfile
import urllib.request
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
sys.path.insert(0, str(ROOT / "tools"))
from dng_lint import lint_source  # noqa: E402

CONTEXT_FILES = ["AGENTS.md", "spec/language-reference.md", "spec/anti-patterns.md"]
CONTEXT_EXAMPLES = ["03_struct_enum_match.dng", "04_ownership.dng", "05_result_option.dng"]

_FENCE = re.compile(r"```([\w+-]*)[^\n]*\n(.*?)```", re.S)


def build_system_prompt(with_context: bool) -> str:
    base = ("Bạn là trợ lý lập trình cho ngôn ngữ Dungeon (dng). "
            "Trả lời bằng tiếng Việt; code đặt trong khối ```dng.")
    if not with_context:
        return base
    parts = [base]
    for rel in CONTEXT_FILES:
        parts.append(f"\n\n===== {rel} =====\n" + (ROOT / rel).read_text(encoding="utf-8"))
    for name in CONTEXT_EXAMPLES:
        src = (ROOT / "examples" / name).read_text(encoding="utf-8")
        parts.append(f"\n\n===== examples/{name} =====\n```dng\n{src}```")
    return "".join(parts)


def call_model(endpoint: str, model: str, system: str, prompt: str, timeout: int) -> str:
    body = json.dumps({
        "model": model,
        "temperature": 0.2,
        "messages": [{"role": "system", "content": system},
                     {"role": "user", "content": prompt}],
    }).encode()
    req = urllib.request.Request(endpoint.rstrip("/") + "/chat/completions", data=body,
                                 headers={"Content-Type": "application/json"})
    key = os.environ.get("DNG_EVAL_API_KEY")
    if key:
        req.add_header("Authorization", f"Bearer {key}")
    with urllib.request.urlopen(req, timeout=timeout) as r:
        data = json.load(r)
    return data["choices"][0]["message"]["content"]


def extract_code(text: str) -> str:
    blocks = _FENCE.findall(text)
    dng = [b for lang, b in blocks if lang.lower() in ("dng", "dungeon")]
    if dng:
        return "\n".join(dng)
    other = [b for lang, b in blocks if lang.lower() not in ("toml", "bash", "sh", "text")]
    return "\n".join(other)


def extract_code_blocks(text: str) -> list[str]:
    blocks = _FENCE.findall(text)
    dng = [body for lang, body in blocks if lang.lower() in ("dng", "dungeon")]
    if dng:
        return dng
    return [body for lang, body in blocks if lang.lower() not in ("toml", "bash", "sh", "text")]


def check_with_dng(blocks: list[str], executable: str) -> list[str]:
    reasons: list[str] = []
    with tempfile.TemporaryDirectory() as temp_dir:
        for i, block in enumerate(blocks):
            source = Path(temp_dir) / f"block-{i + 1}.dng"
            # câu trả lời thường chỉ là một hàm; dng check đòi có điểm vào `main`
            if not re.search(r"^\s*fn\s+main\s*\(", block, re.M):
                block = block.rstrip("\n") + "\n\nfn main():\n    panic(\"eval\")\n"
            source.write_text(block, encoding="utf-8")
            try:
                result = subprocess.run(
                    [executable, "check", str(source)],
                    capture_output=True,
                    text=True,
                    encoding="utf-8",
                    errors="replace",
                    timeout=30,
                    check=False,
                )
            except subprocess.TimeoutExpired:
                reasons.append("dng check: timeout sau 30 giây")
                continue
            except OSError as e:
                reasons.append(f"dng check: {e}")
                continue
            if result.returncode != 0:
                output = result.stderr + "\n" + result.stdout
                lines = [line.strip() for line in output.splitlines() if line.strip()]
                error = next((line for line in lines if line.startswith("lỗi:")), None)
                reasons.append(f"dng check: {error or (lines[0] if lines else 'lệnh thất bại')}")
    return reasons


def score(task: dict, response: str, dng: str | None = None) -> tuple[bool, list[str]]:
    reasons: list[str] = []
    code = extract_code(response)
    for rx in task.get("must_match", []):
        if not re.search(rx, response, re.M):
            reasons.append(f"thiếu mẫu: {rx}")
    scope = code if task.get("lint") else response
    for rx in task.get("must_not_match", []):
        if re.search(rx, scope, re.M):
            reasons.append(f"có mẫu cấm: {rx}")
    if task.get("lint"):
        if not code.strip():
            reasons.append("không có khối code")
        else:
            for d in lint_source(code):
                if d.level == "error":
                    reasons.append(f"lint dòng {d.line} {d.code}: {d.msg}")
            if dng is not None:
                reasons.extend(check_with_dng(extract_code_blocks(response), dng))
    return not reasons, reasons


def main() -> int:
    ap = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    ap.add_argument("--tasks", default=str(ROOT / "eval" / "tasks.jsonl"))
    ap.add_argument("--endpoint")
    ap.add_argument("--model", default="local")
    ap.add_argument("--responses", help="file jsonl {id, response} để chấm lại")
    ap.add_argument("--dng", metavar="PATH", help="compiler dng để kiểm tra thêm bằng `dng check`")
    ap.add_argument("--save", help="lưu câu trả lời ra file jsonl")
    ap.add_argument("--no-context", action="store_true")
    ap.add_argument("--only")
    ap.add_argument("--timeout", type=int, default=300)
    ap.add_argument("--verbose", action="store_true")
    args = ap.parse_args()

    tasks = [json.loads(l) for l in open(args.tasks, encoding="utf-8") if l.strip()]
    if args.only:
        tasks = [t for t in tasks if t["category"] == args.only]

    if args.responses:
        saved = {}
        for line in open(args.responses, encoding="utf-8"):
            if line.strip():
                rec = json.loads(line)
                saved[rec["id"]] = rec["response"]
    elif not args.endpoint:
        ap.error("cần --endpoint hoặc --responses")

    system = build_system_prompt(not args.no_context)
    save_f = open(args.save, "w", encoding="utf-8") if args.save else None
    results: list[tuple[dict, bool, list[str]]] = []

    for t in tasks:
        if args.responses:
            if t["id"] not in saved:
                results.append((t, False, ["không có câu trả lời"]))
                continue
            resp = saved[t["id"]]
        else:
            try:
                resp = call_model(args.endpoint, args.model, system, t["prompt"], args.timeout)
            except Exception as e:  # mạng, timeout, định dạng trả về
                results.append((t, False, [f"lỗi gọi model: {e}"]))
                continue
            if save_f:
                save_f.write(json.dumps({"id": t["id"], "response": resp}, ensure_ascii=False) + "\n")
                save_f.flush()
        ok, reasons = score(t, resp, args.dng)
        results.append((t, ok, reasons))
        mark = "PASS" if ok else "FAIL"
        print(f"{mark}  {t['id']:<22} {t['category']}")
        if not ok and args.verbose:
            for r in reasons:
                print(f"        - {r}")

    if save_f:
        save_f.close()

    by_cat: dict[str, list[bool]] = {}
    for t, ok, _ in results:
        by_cat.setdefault(t["category"], []).append(ok)
    print("\nTheo nhóm:")
    for cat, oks in sorted(by_cat.items()):
        print(f"  {cat:<12} {sum(oks)}/{len(oks)}")
    passed = sum(ok for _, ok, _ in results)
    print(f"\nTổng: {passed}/{len(results)} ({100 * passed / max(1, len(results)):.0f}%)")
    return 0 if passed == len(results) else 1


if __name__ == "__main__":
    sys.exit(main())
