#!/usr/bin/env python3
import argparse
import os
import shutil
import subprocess
import sys
import tempfile
from concurrent.futures import ThreadPoolExecutor
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
FLAGS = ["-std=c11", "-O1", "-fno-strict-aliasing", "-fwrapv", "-w"]
LIBS = ["-lws2_32", "-Wl,--stack,16777216"] if os.name == "nt" else ["-lm", "-ldl", "-pthread"]
EXE = ".exe" if os.name == "nt" else ""


def behaviour(program, limit):
    done = subprocess.run([program], stdin=subprocess.DEVNULL, capture_output=True, timeout=limit, cwd=ROOT)
    return done.returncode, *(s.replace(b"\r", b"").decode("utf-8", "replace") for s in (done.stdout, done.stderr))


def difference(gcc, clang):
    if all("tràn ngăn xếp" in stderr for _, _, stderr in (gcc, clang)):
        shorter, longer = sorted((gcc[1], clang[1]), key=len)
        if longer.startswith(shorter):
            gcc, clang = (gcc[0], "", gcc[2]), (clang[0], "", clang[2])
    for what, a, b in zip(("exit code", "stdout", "stderr"), gcc, clang):
        if a != b:
            return f"{what}\n  gcc:   {str(a)[-600:]!r}\n  clang: {str(b)[-600:]!r}"
    return None


def compare(dg, compilers, source, work, limit):
    name = source.relative_to(ROOT).as_posix()
    base = work / name.replace("/", "_")
    code = base.with_suffix(".c")
    emitted = subprocess.run([dg, "emit-c", name], capture_output=True, cwd=ROOT)
    if emitted.returncode:
        return name, "emit-c\n" + emitted.stderr.decode("utf-8", "replace")[-600:]
    code.write_bytes(emitted.stdout)
    seen = []
    for label, compiler in compilers:
        program = f"{base}-{label}{EXE}"
        built = subprocess.run([*compiler, *FLAGS, f"-I{source.parent}", str(code), "-o", program, *LIBS],
                               capture_output=True)
        if built.returncode:
            return name, f"{label} cannot compile it\n" + built.stderr.decode("utf-8", "replace")[-600:]
        try:
            seen.append(behaviour(program, limit))
        except subprocess.TimeoutExpired:
            return name, f"{label}: no end after {limit} s"
        os.remove(program)
    wrong = difference(*seen)
    if not wrong and source.parent.name == "run":
        want = source.with_suffix(".out").read_bytes().replace(b"\r", b"").decode("utf-8")
        if seen[0][0] or seen[0][1] != want:
            wrong = f"both differ from {source.stem}.out, exit {seen[0][0]}"
    return name, wrong


def main():
    sys.stdout.reconfigure(encoding="utf-8")
    options = argparse.ArgumentParser()
    options.add_argument("dg")
    options.add_argument("filter", nargs="?", default="")
    options.add_argument("--jobs", type=int, default=int(os.environ.get("DG_TEST_JOBS", os.cpu_count() or 2)))
    options.add_argument("--timeout", type=int, default=300)
    given = options.parse_args()
    dg = shutil.which(str(Path(given.dg).resolve()))
    gcc = shutil.which("gcc")
    if not dg or not gcc:
        sys.exit(f"FAIL {'gcc' if dg else given.dg} not found")
    if "clang" in subprocess.run([gcc, "--version"], capture_output=True, text=True).stdout:
        sys.exit("FAIL `gcc` is clang on this machine")
    zig = subprocess.run([dg, "toolchain", "install"], capture_output=True, text=True, check=True).stdout.strip()
    compilers = [("gcc", [gcc]), ("clang", [zig, "cc", "-fno-sanitize=all"])]
    sources = [f for d in ("run", "panic") for f in sorted((ROOT / "tests" / d).glob("*.dg")) if given.filter in f.as_posix()]
    if not sources:
        sys.exit("FAIL no program matches")
    failed = 0
    with tempfile.TemporaryDirectory(ignore_cleanup_errors=True) as work, ThreadPoolExecutor(given.jobs) as pool:
        for name, wrong in pool.map(lambda s: compare(dg, compilers, s, Path(work), given.timeout), sources):
            if wrong:
                failed += 1
                print(f"FAIL {name}: {wrong}", flush=True)
    print(f"gcc and clang: {len(sources) - failed} of {len(sources)} programs behave the same")
    return 1 if failed else 0


if __name__ == "__main__":
    sys.exit(main())
