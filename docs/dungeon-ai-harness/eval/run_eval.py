#!/usr/bin/env python3
"""Chấm điểm khả năng viết Dungeon của một model.

Hai chế độ:

1. Gọi model qua API tương thích OpenAI (llama.cpp server, Ollama, vLLM, OpenRouter...):

    python3 eval/run_eval.py --endpoint http://localhost:8080/v1 --model local \
        --save eval/out.jsonl

2. Chấm lại các câu trả lời đã lưu (không gọi model):

    python3 eval/run_eval.py --responses eval/out.jsonl

3. Kiểm chính bộ chấm: lời giải mẫu (`refs/`) phải đạt, lời giải sai (`wrong/`) phải biên dịch được nhưng trượt:

    python3 eval/run_eval.py --self-test --dg dg

`--dg` biên dịch câu trả lời. Bài có `eval/tests/<id>.dg` còn được **chạy** với test ẩn đó, nên chỉ dùng `--dg`
ở nơi chấp nhận chạy mã do model viết (container, máy ảo).

Bốn tầng: 1 một hàm, 2 nhiều hàm và kiểu, 3 thư viện chuẩn và project, 4 đồng thời và chứng minh.

Tùy chọn khác:
    --samples K      hỏi mỗi bài K lần: in pass@1 và pass@K
    --json FILE      ghi số đo ra file JSON
    --no-context     không nạp spec vào system prompt (đo mức nền của model)
    --only CATEGORY  chỉ chạy một nhóm (write, ownership, fix, translate, ...)
    --verbose        in chi tiết lý do trượt

Biến môi trường DG_EVAL_API_KEY dùng làm Bearer token nếu endpoint cần.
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

EVAL = Path(__file__).resolve().parent
ROOT = EVAL.parent
sys.path.insert(0, str(ROOT / "tools"))
from dg_lint import lint_source  # noqa: E402

CONTEXT_FILES = ["AGENTS.md", "spec/language-reference.md", "spec/anti-patterns.md"]
CONTEXT_EXAMPLES = ["03_struct_enum_match.dg", "04_ownership.dg", "05_result_option.dg"]

_FENCE = re.compile(r"```([\w+-]*)[^\n]*\n(.*?)```", re.S)


def build_system_prompt(with_context: bool) -> str:
    base = ("Bạn là trợ lý lập trình cho ngôn ngữ Dungeon (dg). "
            "Trả lời bằng tiếng Việt; code đặt trong khối ```dg.")
    if not with_context:
        return base
    parts = [base]
    for rel in CONTEXT_FILES:
        parts.append(f"\n\n===== {rel} =====\n" + (ROOT / rel).read_text(encoding="utf-8"))
    for name in CONTEXT_EXAMPLES:
        src = (ROOT / "examples" / name).read_text(encoding="utf-8")
        parts.append(f"\n\n===== examples/{name} =====\n```dg\n{src}```")
    return "".join(parts)


def call_model(endpoint: str, model: str, system: str, prompt: str, timeout: int) -> tuple[str, int]:
    body = json.dumps({
        "model": model,
        "temperature": 0.2,
        "messages": [{"role": "system", "content": system},
                     {"role": "user", "content": prompt}],
    }).encode()
    req = urllib.request.Request(endpoint.rstrip("/") + "/chat/completions", data=body,
                                 headers={"Content-Type": "application/json"})
    key = os.environ.get("DG_EVAL_API_KEY")
    if key:
        req.add_header("Authorization", f"Bearer {key}")
    with urllib.request.urlopen(req, timeout=timeout) as r:
        data = json.load(r)
    tokens = (data.get("usage") or {}).get("total_tokens", 0)
    return data["choices"][0]["message"]["content"], tokens


def extract_code(text: str) -> str:
    blocks = _FENCE.findall(text)
    dg = [b for lang, b in blocks if lang.lower() in ("dg", "dungeon")]
    if dg:
        return "\n".join(dg)
    other = [b for lang, b in blocks if lang.lower() not in ("toml", "bash", "sh", "text")]
    return "\n".join(other)


def extract_code_blocks(text: str) -> list[str]:
    blocks = _FENCE.findall(text)
    dg = [body for lang, body in blocks if lang.lower() in ("dg", "dungeon")]
    if dg:
        return dg
    return [body for lang, body in blocks if lang.lower() not in ("toml", "bash", "sh", "text")]


def check_with_dg(blocks: list[str], executable: str) -> list[str]:
    reasons: list[str] = []
    with tempfile.TemporaryDirectory() as temp_dir:
        for i, block in enumerate(blocks):
            source = Path(temp_dir) / f"block-{i + 1}.dg"
            # câu trả lời thường chỉ là một hàm; dg check đòi có điểm vào `main`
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
                reasons.append("dg check: timeout sau 30 giây")
                continue
            except OSError as e:
                reasons.append(f"dg check: {e}")
                continue
            if result.returncode != 0:
                output = result.stderr + "\n" + result.stdout
                lines = [line.strip() for line in output.splitlines() if line.strip()]
                error = next((line for line in lines if line.startswith("lỗi:")), None)
                reasons.append(f"dg check: {error or (lines[0] if lines else 'lệnh thất bại')}")
    return reasons


def run_dg(executable: str, args: list[str], cwd: str) -> str | None:
    try:
        done = subprocess.run([executable, *args], capture_output=True, text=True, encoding="utf-8",
                              errors="replace", timeout=120, check=False, cwd=cwd)
    except subprocess.TimeoutExpired:
        return f"dg {args[0]}: quá 120 giây"
    if done.returncode == 0:
        return None
    lines = [l.strip() for l in (done.stderr + "\n" + done.stdout).splitlines() if l.strip()]
    told = next((l for l in lines if l.startswith(("lỗi:", "panic:", "CHƯA"))), lines[0] if lines else "thất bại")
    return f"dg {args[0]}: {told}"


def run_hidden_tests(task: dict, code: str, executable: str) -> list[str]:
    hidden = EVAL / "tests" / f"{task['id']}.dg"
    if not hidden.is_file():
        return []
    lines = (code + "\n\n" + hidden.read_text(encoding="utf-8")).splitlines()
    imports = list(dict.fromkeys(l for l in lines if l.startswith("import ")))
    rest = [l for l in lines if not l.startswith("import ")]
    with tempfile.TemporaryDirectory() as temp_dir:
        (Path(temp_dir) / "answer.dg").write_text("\n".join([*imports, "", *rest]) + "\n", encoding="utf-8")
        steps = [["test", "answer.dg"]] + ([["verify", "answer.dg"]] if task.get("verify") else [])
        return [why for step in steps if (why := run_dg(executable, step, temp_dir))]


def score(task: dict, response: str, dg: str | None = None) -> dict:
    reasons: list[str] = []
    compiled: bool | None = None
    tested: bool | None = None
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
            if dg is not None:
                errors = check_with_dg(extract_code_blocks(response), dg)
                compiled = not errors
                failures = run_hidden_tests(task, code, dg) if compiled else []
                if (EVAL / "tests" / f"{task['id']}.dg").is_file():
                    tested = compiled and not failures
                reasons.extend(errors + failures)
    return {"ok": not reasons, "compiled": compiled, "tested": tested, "reasons": reasons}


def self_test(tasks: list[dict], dg: str) -> int:
    bad = 0
    for t in tasks:
        if not (EVAL / "tests" / f"{t['id']}.dg").is_file():
            continue
        for kind in ("refs", "wrong"):
            code = (EVAL / kind / f"{t['id']}.dg").read_text(encoding="utf-8")
            got = score(t, f"```dg\n{code}```", dg)
            fine = got["ok"] if kind == "refs" else got["compiled"] and not got["tested"]
            bad += not fine
            print(f"{'ok  ' if fine else 'FAIL'} {kind:<5} {t['id']}" + ("" if fine else f": {got['reasons']}"))
    repo = ROOT.parent.parent
    for path in [*repo.glob("crates/dg-front/std/*.dg"), *repo.glob("tests/run/*.dg")]:
        for d in lint_source(path.read_text(encoding="utf-8")):
            if d.level == "error":
                bad += 1
                print("FAIL lint", d.format(str(path)))
    return 1 if bad else 0


def rate(values: list) -> float | None:
    known = [v for v in values if v is not None]
    return round(sum(known) / len(known), 4) if known else None


def measure(results: list[tuple[dict, list[dict]]]) -> dict:
    runs = [s for _, scores in results for s in scores]
    tiers = sorted({t["tier"] for t, _ in results})
    return {
        "tasks": len(results),
        "samples": max((len(s) for _, s in results), default=0),
        "pass_at_1": rate([s[0]["ok"] for _, s in results]),
        "pass_at_k": rate([any(x["ok"] for x in s) for _, s in results]),
        "compile_rate": rate([s["compiled"] for s in runs]),
        "test_pass_rate": rate([s["tested"] for s in runs]),
        "tokens": sum(s.get("tokens", 0) for s in runs),
        "pass_at_1_by_tier": {str(k): rate([s[0]["ok"] for t, s in results if t["tier"] == k]) for k in tiers},
    }


def main() -> int:
    ap = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    ap.add_argument("--tasks", default=str(ROOT / "eval" / "tasks.jsonl"))
    ap.add_argument("--endpoint")
    ap.add_argument("--model", default="local")
    ap.add_argument("--responses", help="file jsonl {id, response} để chấm lại")
    ap.add_argument("--dg", metavar="PATH", help="compiler dg để kiểm tra thêm bằng `dg check`")
    ap.add_argument("--save", help="lưu câu trả lời ra file jsonl")
    ap.add_argument("--samples", type=int, default=1)
    ap.add_argument("--json", metavar="FILE")
    ap.add_argument("--self-test", action="store_true")
    ap.add_argument("--no-context", action="store_true")
    ap.add_argument("--only")
    ap.add_argument("--timeout", type=int, default=300)
    ap.add_argument("--verbose", action="store_true")
    args = ap.parse_args()

    tasks = [json.loads(l) for l in open(args.tasks, encoding="utf-8") if l.strip()]
    if args.only:
        tasks = [t for t in tasks if t["category"] == args.only]

    if args.dg and (Path(args.dg).is_file() or Path(args.dg + ".exe").is_file()):
        args.dg = str(Path(args.dg).resolve())
    if args.self_test:
        return self_test(tasks, args.dg) if args.dg else ap.error("--self-test cần --dg")

    saved: dict[str, list[dict]] = {}
    if args.responses:
        for line in open(args.responses, encoding="utf-8"):
            if line.strip():
                rec = json.loads(line)
                saved.setdefault(rec["id"], []).append(rec)
    elif not args.endpoint:
        ap.error("cần --endpoint, --responses hoặc --self-test")

    system = build_system_prompt(not args.no_context)
    save_f = open(args.save, "w", encoding="utf-8") if args.save else None
    failed = {"ok": False, "compiled": None, "tested": None}
    results: list[tuple[dict, list[dict]]] = []

    for t in tasks:
        scores: list[dict] = []
        answers = saved.get(t["id"], []) if args.responses else [None] * args.samples
        for rec in answers:
            if rec is None:
                try:
                    text, tokens = call_model(args.endpoint, args.model, system, t["prompt"], args.timeout)
                except Exception as e:  # noqa: BLE001
                    scores.append({**failed, "reasons": [f"lỗi gọi model: {e}"]})
                    continue
                rec = {"id": t["id"], "response": text, "tokens": tokens}
                if save_f:
                    save_f.write(json.dumps(rec, ensure_ascii=False) + "\n")
                    save_f.flush()
            scores.append({**score(t, rec["response"], args.dg), "tokens": rec.get("tokens", 0)})
        scores = scores or [{**failed, "reasons": ["không có câu trả lời"]}]
        results.append((t, scores))
        passed = sum(s["ok"] for s in scores)
        print(f"{'PASS' if scores[0]['ok'] else 'FAIL'}  {t['id']:<22} tầng {t['tier']}  {passed}/{len(scores)}")
        if args.verbose:
            for reason in (r for s in scores for r in s["reasons"]):
                print(f"        - {reason}")

    if save_f:
        save_f.close()
    numbers = measure(results)
    print("\n" + json.dumps(numbers, ensure_ascii=False, indent=2))
    if args.json:
        Path(args.json).write_text(json.dumps(numbers, ensure_ascii=False, indent=2) + "\n", encoding="utf-8")
    return 0 if numbers["pass_at_1"] == 1 else 1


if __name__ == "__main__":
    sys.exit(main())
