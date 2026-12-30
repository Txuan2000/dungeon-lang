#!/usr/bin/env python3
import json
import os
import re
import subprocess
import sys
import urllib.request
from pathlib import Path

LINUX = ["crates", "dg", "compilers"]
WINDOWS = ["crates", "dg", "compilers", "run-all"]
NATIVE = {
    "macos-arm64": "macos-latest",
    "macos-x64": "macos-15-intel",
    "linux-arm64": "ubuntu-24.04-arm",
    "windows-arm64": "windows-11-arm",
}
BROWSERS = {"Chrome, Firefox, TURN, IPv6": "ubuntu-latest", "Safari": "macos-latest"}
C_COMPILERS = {"Linux": "ubuntu-latest", "Windows": "windows-latest"}
SINGLE = ["docs", "lint", "audit", "run-all-linux", "python", "cross", "scratch", "repro-linux", "repro-windows",
          "backends", "fuzz", "proofs", "sanitize", "sanitize-tls"]
ALL = frozenset(
    SINGLE
    + [f"test-linux ({p})" for p in LINUX]
    + [f"test-windows ({p})" for p in WINDOWS]
    + [f"browsers ({b})" for b in BROWSERS]
    + [f"c-compilers ({c})" for c in C_COMPILERS]
    + [f"{n} ({p})" for n in NATIVE for p in WINDOWS])
FILLS_CACHE = frozenset(n for n in ALL if n.endswith("(crates)"))


def everywhere(part: str) -> set[str]:
    return {n for n in ALL if n.endswith(f"({part})") or n == f"{part}-linux"}


CHECKED = {"docs", "lint", "audit"}
DESKTOP = {"test-linux (crates)", "test-windows (crates)"}
WEB = {f"browsers ({b})" for b in BROWSERS}
TWO_COMPILERS = {f"c-compilers ({c})" for c in C_COMPILERS}
PROGRAMS = CHECKED | everywhere("run-all") | {
    "test-linux (crates)", "test-linux (dg)", "test-linux (compilers)", "sanitize"} | TWO_COMPILERS
COMMANDS = CHECKED | DESKTOP | everywhere("dg") | {"run-all-linux"}
STD = PROGRAMS | everywhere("dg") | {"python"}
BACKEND = (CHECKED | DESKTOP | everywhere("dg") | everywhere("compilers") | everywhere("run-all")
           | {"backends", "python", "cross", "scratch", "repro-linux", "repro-windows"})
OFFLINE_STD = "diff|editor|font|foreign|globs|grep|html|ignore|image|keys|qr|regex|term|toml|unicode|width|yaml"

RULES = [(re.compile(pattern), jobs) for pattern, jobs in [
    (r"^crates/dg-front/std/(prelude|task|thread)\.dg$", ALL),
    (rf"^crates/dg-front/std/({OFFLINE_STD})\.dg$", STD),
    (r"^crates/dg-front/std/", STD | WEB | {"sanitize-tls"}),
    (r"^docs/spec/|^scripts/(test_)?check_ownership_rules\.py$", CHECKED | {"docs", "run-all-linux"}),
    (r"^(docs|other-request|editors)/|^[^/]+\.md$|^(npm|examples|fuzz)/(.*/)?[^/]*\.md$", {"docs"}),
    (r"^crates/dg/src/(lsp/.*|lsp|inspect|doc|add|publish|registry|release)\.rs$|^crates/dg-fmt/|^tests/(fmt|doc)/",
     COMMANDS),
    (r"^crates/dg/tests/(c_deps_cases|clif_\w+|llvm_diff)\.rs$", CHECKED | everywhere("compilers")),
    (r"^crates/dg/tests/((python_call|rust_deps|rust_direct)\.rs$|fixtures/rust)", CHECKED | everywhere("dg") | {"python"}),
    (r"^crates/dg/tests/\w+\.rs$|^npm/", CHECKED | everywhere("dg")),
    (r"^crates/dg-(llvm|clif|link)/", BACKEND),
    (r"^crates/dg-cbind/", BACKEND | {"sanitize"}),
    (r"^crates/dg-jsgen/", CHECKED | DESKTOP | everywhere("run-all") | {"backends", "test-linux (dg)", "test-windows (dg)"}),
    (r"^crates/dg-verify/|^crates/dg/src/verify\.rs$|^tests/verify/",
     CHECKED | everywhere("crates") | {"run-all-linux", "test-windows (run-all)", "proofs"}),
    (r"^tests/(run|panic|stdin)/", PROGRAMS),
    (r"^tests/fail/", CHECKED | {"test-linux (crates)", "run-all-linux", "test-windows (run-all)"}),
    (r"^tests/(term|test_cmd)/|^scripts/(check|test)_terminal\.", CHECKED | everywhere("run-all")),
    (r"^tests/proofs/|^scripts/(check_proofs\.sh|fuzz_verify\.py)$", CHECKED | {"proofs"}),
    (r"^scripts/fuzz_backends\.py$", CHECKED | {"backends"}),
    (r"^tests/browser/|^scripts/check_browsers\.sh$", CHECKED | WEB),
    (r"^tests/fuzz/|^scripts/(check_asan|check_tsan|fuzz_local)\.sh$", CHECKED | {"sanitize"}),
    (r"^tests/gui/|^scripts/check_window\.sh$", CHECKED | {"run-all-linux", "test-windows (dg)"}),
    (r"^scripts/fuzz_ownership\.py$", CHECKED | {"backends", "test-windows (dg)"}),
    (r"^scripts/check_asan_tls\.sh$", CHECKED | {"sanitize-tls"}),
    (r"^bench/http/|^scripts/check_npm_install\.sh$|^\.github/workflows/(http-bench|npm-install|vscode|fuzz-long|release-build)\.yml$", CHECKED),
    (r"^scripts/check_two_compilers\.py$", CHECKED | TWO_COMPILERS),
    (r"^bench/", CHECKED | {"test-windows (dg)"}),
    (r"^Makefile$|^scripts/(verify_all|check_ci_setup|check_drivers|check_c_warnings|check_cross_build|check_extension)\.sh$|^scripts/check_runtime_globals\.py$|^scripts/test_(skips\.sh|check_two_compilers\.py)$", CHECKED),
]]
STAGES = {
    "fmt": "lint", "clippy": "lint", "host-access": "lint", "runtime-vars": "lint", "audit": "audit", "ai-harness": "docs",
    "extension": "docs",
    "run-all": "run-all-linux", "terminal": "test-windows (run-all)", "drivers": "sanitize", "c-warnings": "sanitize", "c-code": "sanitize",
    "parser": "test-windows (crates)", "std-docs": "test-linux (crates)", "samples": "test-windows (dg)", "toolchain": "test-windows (dg)",
    "ownership": "run-all-linux", "cross-build": "cross", "mac-link": "cross", "backtrace": "test-windows (dg)", "ownership-fuzz": "backends", "rust-import": "python", "linker": "scratch",
}
CACHE_KEY = re.compile(r"(^|/)Cargo\.(lock|toml)$|^crates/dg/src/toolchain\.rs$|^\.github/actions/setup/")


def git(*args: str) -> str:
    return subprocess.run(["git", *args], check=True, capture_output=True, text=True, encoding="utf-8").stdout.strip()


def succeeds(*args: str) -> bool:
    return subprocess.run(["git", *args], capture_output=True).returncode == 0


def changed(before: str, after: str) -> list[str]:
    return git("-c", "core.quotepath=off", "diff", "--no-renames", "--name-only", before, after).splitlines()


def tested_head(before: str) -> str | None:
    parents = git("rev-list", "--parents", "-n", "1", "HEAD").split()[1:]
    if len(parents) != 2 or parents[0] != before:
        return None
    head = parents[1]
    same = git("rev-parse", "HEAD^{tree}") == git("rev-parse", f"{head}^{{tree}}")
    return head if same and succeeds("merge-base", "--is-ancestor", before, head) else None


def api(path: str) -> dict:
    request = urllib.request.Request(
        f"{os.environ['GITHUB_API_URL']}/repos/{os.environ['GITHUB_REPOSITORY']}/{path}",
        headers={"Authorization": f"Bearer {os.environ['GH_TOKEN']}", "Accept": "application/vnd.github+json"})
    with urllib.request.urlopen(request, timeout=30) as reply:
        return json.load(reply)


def passed(head: str, fetch=api) -> set[str]:
    names: set[str] = set()
    runs = fetch(f"actions/runs?head_sha={head}&event=pull_request&per_page=100")["workflow_runs"]
    for workflow in (".github/workflows/ci.yml", ".github/workflows/platforms.yml"):
        same = [r for r in runs if r["path"].split("@")[0] == workflow]
        if same:
            latest = max(same, key=lambda r: r["run_number"])
            jobs = fetch(f"actions/runs/{latest['id']}/jobs?per_page=100")["jobs"]
            names |= {j["name"] for j in jobs if j["conclusion"] == "success"}
    return names


def jobs_for(files: list[str]) -> set[str]:
    jobs: set[str] = set()
    for f in files:
        jobs |= next((some for pattern, some in RULES if pattern.search(f)), ALL)
    return jobs


def left_on_main(files: list[str], already: set[str]) -> set[str]:
    keep = jobs_for(files) - already
    if any(CACHE_KEY.search(f) for f in files):
        keep |= FILLS_CACHE
    return keep


def decide(event: str, before: str) -> set[str]:
    if event not in ("push", "pull_request"):
        return set(ALL)
    try:
        if event == "pull_request":
            return jobs_for(changed("HEAD^1", "HEAD"))
        head = tested_head(before)
        return left_on_main(changed(before, "HEAD"), passed(head) if head else set())
    except Exception as e:
        print(f"::warning::running every job, because the tested ones could not be found: {e}")
        return set(ALL)


def outputs(jobs: set[str]) -> dict[str, list]:
    if jobs & {"repro-linux", "repro-windows"}:
        jobs = jobs | {"repro-linux", "repro-windows"}
    return {
        "jobs": sorted(jobs),
        "linux": [p for p in LINUX if f"test-linux ({p})" in jobs],
        "windows": [p for p in WINDOWS if f"test-windows ({p})" in jobs],
        "browsers": [{"name": n, "runner": r} for n, r in BROWSERS.items() if f"browsers ({n})" in jobs],
        "c-compilers": [{"name": n, "runner": r} for n, r in C_COMPILERS.items() if f"c-compilers ({n})" in jobs],
        "native": [{"name": n, "runner": r, "part": p}
                   for n, r in NATIVE.items() for p in WINDOWS if f"{n} ({p})" in jobs],
    }


def local() -> int:
    base = git("merge-base", "origin/main", "HEAD")
    new = git("-c", "core.quotepath=off", "ls-files", "--others", "--exclude-standard").splitlines()
    files = git("-c", "core.quotepath=off", "diff", "--no-renames", "--name-only", base).splitlines() + new
    jobs = jobs_for(files) if files else set(ALL)
    print(" ".join(stage for stage, job in STAGES.items() if job not in jobs))
    return 0


def main() -> int:
    if sys.argv[1:] == ["--skipped-stages"]:
        return local()
    jobs = decide(os.environ["GITHUB_EVENT_NAME"], os.environ.get("BEFORE", ""))
    print(f"{len(jobs)} of {len(ALL)} jobs run")
    for name in sorted(ALL):
        print("  run " if name in jobs else "  skip", name)
    with Path(os.environ["GITHUB_OUTPUT"]).open("a", encoding="utf-8") as out:
        for key, value in outputs(jobs).items():
            print(f"{key}={json.dumps(value)}", file=out)
    return 0


if __name__ == "__main__":
    sys.exit(main())
