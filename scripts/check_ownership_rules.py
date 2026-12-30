import re
import subprocess
import sys
from concurrent.futures import ThreadPoolExecutor
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
OWNED = re.compile(r"^(ms|rc|arc|weak|on_threads|std_extern)_")
OTHER = {"arc_get_in_update", "rc_eq", "weak_eq", "weak_needs_rc", "weak_no_direct_access", "std_extern_process_run_raw"}


def quoted(text: str) -> list[str]:
    return [a.strip() or b for a, b in re.findall(r"``(.+?)``|`([^`]+)`", text)]


def rules(text: str) -> dict[str, dict[str, list[str]]]:
    found: dict[str, dict[str, list[str]]] = {}
    for part in re.split(r"^### ", text, flags=re.M)[1:]:
        name = part.split(".", 1)[0]
        if name in found:
            raise SystemExit(f"{name}: hai luật cùng số hiệu")
        found[name] = {key: quoted(line) for key, line in re.findall(r"^- \*\*(.+?):\*\* (.+)$", part, flags=re.M)}
    return found


def problems(found: dict[str, dict[str, list[str]]], functions: set[str], run: set[str], fail: set[str], says) -> list[str]:
    out = []
    for name, rule in found.items():
        for key in ("Lỗi", "Mã", "Từ chối", "Nhận"):
            if not rule.get(key):
                out.append(f"{name}: thiếu dòng `{key}`")
        out += [f"{name}: không có hàm `{f}` trong dg-front hay dg-parse" for f in rule.get("Mã", []) if f not in functions]
        out += [f"{name}: không có tests/run/{t}.dg" for t in rule.get("Nhận", []) if t not in run]
        silent = set(rule.get("Lỗi", []))
        for test in rule.get("Từ chối", []):
            if test not in fail:
                out.append(f"{name}: không có tests/fail/{test}.dg")
                continue
            heard = {m for m in rule.get("Lỗi", []) if m in says(test)}
            silent -= heard
            if not heard:
                out.append(f"{name}: {test} không báo lỗi nào của luật này")
        out += [f"{name}: không chương trình nào báo `{m}`" for m in sorted(silent)]
    cited = {t for rule in found.values() for t in rule.get("Từ chối", [])}
    out += [f"tests/fail/{t}.dg chưa thuộc luật nào" for t in sorted(fail) if OWNED.match(t) and t not in cited | OTHER]
    return out


def main() -> int:
    dg = str(Path(sys.argv[1]).resolve())
    found = rules((ROOT / "docs/spec/OWNERSHIP.md").read_text(encoding="utf-8"))
    sources = "".join(p.read_text(encoding="utf-8") for c in ("dg-front", "dg-parse") for p in (ROOT / "crates" / c / "src").glob("*.rs"))
    functions = set(re.findall(r"\bfn (\w+)", sources))
    stems = {d: {p.stem for p in (ROOT / "tests" / d).glob("*.dg")} for d in ("run", "fail")}
    cited = sorted({t for r in found.values() for t in r.get("Từ chối", []) if t in stems["fail"]})

    def check(test: str) -> str:
        done = subprocess.run([dg, "check", f"tests/fail/{test}.dg"], cwd=ROOT, capture_output=True, text=True, encoding="utf-8")
        return done.stderr + done.stdout if done.returncode else ""

    with ThreadPoolExecutor(4) as pool:
        output = dict(zip(cited, pool.map(check, cited)))
    wrong = problems(found, functions, stems["run"], stems["fail"], output.__getitem__)
    print("\n".join(wrong) if wrong else f"ok: {len(found)} luật, {len(cited)} chương trình bị từ chối đúng lý do")
    return bool(wrong)


if __name__ == "__main__":
    sys.exit(main())
