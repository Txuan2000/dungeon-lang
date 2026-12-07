#!/usr/bin/env bash
# S19: fuzz the stdlib + C runtime. Builds every tests/fuzz/*.dng driver with UBSan (no trap) + DNG_ALLOC_CHECK, exactly
# like check_sanitize.sh, then runs each driver in batches with fresh random seeds. A failing batch prints the seed range
# and the driver's own "FAIL <seed>: ..." line; replay one case with: dng run tests/fuzz/<driver>.dng -- <seed> 1
# usage: fuzz_local.sh <dng-binary> [driver-filter]
# env: FUZZ_BATCHES (default 5) batches per driver, FUZZ_ITERS (default 100) seeds per batch, FUZZ_SEED (first seed of
# the first batch, default random), FUZZ_SECONDS (stop starting new batches after this many seconds, default unlimited);
# DNG_ZIG, DNG_SAN_TARGET as in check_sanitize.sh.

set -u

[ "$#" -ge 1 ] || { echo "usage: $0 <dng-binary> [driver-filter]" >&2; exit 2; }
repo_root="$(cd "$(dirname "$0")/.." && pwd)"
dng="$1"
filter="${2:-}"
if [ -x "${dng}.exe" ]; then dng="${dng}.exe"; elif [ -x "$dng" ]; then :; else echo "binary not found: $dng" >&2; exit 2; fi
case "$dng" in /*) ;; *) dng="$PWD/$dng" ;; esac

case "$(uname -s)" in MINGW*|MSYS*|CYGWIN*) win=1; exe=.exe; target_default="x86_64-windows-gnu"; zig_default="$HOME/.dng/toolchain/zig-0.17.1/zig.exe" ;;
    *) win=0; exe=""; target_default=""; zig_default="$HOME/.dng/toolchain/zig-0.17.1/zig" ;; esac
zig="${DNG_ZIG:-$zig_default}"
target="${DNG_SAN_TARGET:-$target_default}"
libs=""; [ "$win" = 1 ] && libs="-lws2_32"
# CI (Linux) has gcc and no pinned zig: use gcc with the same flags when zig is absent
use_gcc=0; [ -x "$zig" ] || { command -v gcc >/dev/null || { echo "neither zig ($zig) nor gcc found" >&2; exit 2; }; use_gcc=1; libs="-lm -pthread"; }

work="$(mktemp -d)"
case "$work" in /tmp/?*|"${TMPDIR:-/tmp}"/?*) ;; *) echo "refuse: temp dir $work" >&2; exit 1 ;; esac
trap 'rm -rf "$work"' EXIT
cd "$repo_root" || exit 1

batches="${FUZZ_BATCHES:-5}"; iters="${FUZZ_ITERS:-100}"
seed="${FUZZ_SEED:-$(( (RANDOM << 15 | RANDOM) + 1 ))}"
start=$SECONDS
echo "fuzz_local: first seed $seed, $batches batches x $iters seeds per driver"
failed=0

for file in tests/fuzz/*.dng; do
    [ -z "$filter" ] || [[ "$file" == *"$filter"* ]] || continue
    stem="$(basename "${file%.dng}")"
    if ! "$dng" emit-c "$file" > "$work/gen.c" 2> "$work/log"; then tail -n 5 "$work/log"; echo "FAIL emit-c $file"; failed=1; continue; fi
    { printf '#define DNG_ALLOC_CHECK 1\n'; cat "$work/gen.c"; } > "$work/main.c"
    if [ "$use_gcc" = 1 ]; then
        gcc -std=c11 -fno-strict-aliasing -g -O1 -fsanitize=undefined -fno-sanitize-recover=undefined "$work/main.c" -o "$work/$stem$exe" $libs > "$work/log" 2>&1
    else
        # shellcheck disable=SC2086
        "$zig" cc ${target:+-target "$target"} -std=c11 -fno-strict-aliasing -g -O1 -fsanitize=undefined -fno-sanitize-trap=undefined \
            "$work/main.c" -o "$work/$stem$exe" $libs > "$work/log" 2>&1
    fi || { tail -n 10 "$work/log"; echo "FAIL build $file"; failed=1; continue; }
    for ((b = 0; b < batches; b++)); do
        if [ -n "${FUZZ_SECONDS:-}" ] && [ $((SECONDS - start)) -ge "$FUZZ_SECONDS" ]; then echo "time budget reached"; break; fi
        first=$((seed + b * iters))
        if command -v timeout >/dev/null; then timeout 300 "$work/$stem$exe" "$first" "$iters" > "$work/out" 2> "$work/err"
        else "$work/$stem$exe" "$first" "$iters" > "$work/out" 2> "$work/err"; fi
        status=$?
        if [ "$status" -ne 0 ] || grep -Eq 'runtime error|cannot be represented|out of bounds|misaligned|null pointer' "$work/err"; then
            echo "FAIL $stem seeds $first..$((first + iters - 1)) (exit $status)"
            head -n 5 "$work/out"; head -n 8 "$work/err"
            failed=1
        fi
    done
    echo "done $stem"
done
[ "$failed" -eq 0 ] && echo "fuzz_local: no failures" || echo "fuzz_local: FAILURES"
exit "$failed"
