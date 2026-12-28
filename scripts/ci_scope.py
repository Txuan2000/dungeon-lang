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
SINGLE = ["lint", "audit", "run-all-linux", "python", "cross", "scratch", "repro-linux", "repro-windows",
          "fuzz", "proofs", "sanitize"]
ALL = frozenset(
    SINGLE
    + [f"test-linux ({p})" for p in LINUX]
    + [f"test-windows ({p})" for p in WINDOWS]
    + [f"browsers ({b})" for b in BROWSERS]
    + [f"{n} ({p})" for n in NATIVE for p in WINDOWS])
FILLS_CACHE = frozenset(n for n in ALL if n.endswith("(crates)"))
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


def left_on_main(files: list[str], already: set[str]) -> set[str]:
    keep = set(ALL - already)
    if any(CACHE_KEY.search(f) for f in files):
        keep |= FILLS_CACHE
    return keep


def decide(event: str, before: str) -> set[str]:
    if event != "push":
        return set(ALL)
    try:
        head = tested_head(before)
        return left_on_main(changed(before, "HEAD"), passed(head)) if head else set(ALL)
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
        "native": [{"name": n, "runner": r, "part": p}
                   for n, r in NATIVE.items() for p in WINDOWS if f"{n} ({p})" in jobs],
    }


def main() -> int:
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
