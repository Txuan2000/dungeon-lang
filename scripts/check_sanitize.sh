#!/usr/bin/env bash
# UBSan (with diagnostics, no trap) over the generated C of tests/run, tests/panic, tests/stdin and tests/audit, built by the
# pinned zig (`zig cc`), like the CI `sanitize` job does with gcc on Linux. ASan is NOT available on
# x86_64-windows-gnu (zig ships no asan runtime, WinLibs gcc ships no libasan): leaks / double frees are covered by
# DG_ALLOC_CHECK, which every program is built with. usage: check_sanitize.sh <dg-binary> [name-filter]
# env: DG_ZIG = path of zig (default ~/.dg/toolchain/zig-0.17.1/zig[.exe]), DG_SAN_TARGET (default x86_64-windows-gnu
# on Windows, native otherwise).

set -u

if [ "$#" -lt 1 ]; then
    echo "usage: $0 <dg-binary> [name-filter]" >&2
    exit 2
fi
repo_root="$(cd "$(dirname "$0")/.." && pwd)"
dg="$1"
filter="${2:-}"
if [ -x "${dg}.exe" ]; then dg="${dg}.exe"; elif [ -x "$dg" ]; then :; else echo "binary not found: $dg" >&2; exit 2; fi
case "$dg" in /*) ;; *) dg="$PWD/$dg" ;; esac

case "$(uname -s)" in MINGW*|MSYS*|CYGWIN*) win=1; exe=.exe; target_default="x86_64-windows-gnu"; zig_default="$HOME/.dg/toolchain/zig-0.17.1/zig.exe" ;;
    *) win=0; exe=""; target_default=""; zig_default="$HOME/.dg/toolchain/zig-0.17.1/zig" ;; esac
zig="${DG_ZIG:-$zig_default}"
[ -x "$zig" ] || { echo "zig not found: $zig" >&2; exit 2; }
target="${DG_SAN_TARGET:-$target_default}"
libs=""
[ "$win" = 1 ] && libs="-lws2_32"

work="$(mktemp -d)"
# guard (2026-12-04 incident): only remove what mktemp created
case "$work" in /tmp/?*|"${TMPDIR:-/tmp}"/?*) ;; *) echo "refuse: temp dir $work" >&2; exit 1 ;; esac
trap 'rm -rf "$work"' EXIT

cd "$repo_root" || exit 1
failed=0
passed=0

# build <file> -> $work/prog ; prints the failure reason and returns 1 on error
build() {
    local file="$1" stem
    stem="$(basename "${file%.dg}")"
    if ! "$dg" emit-c "$file" > "$work/gen.c" 2> "$work/log"; then tail -n 5 "$work/log"; return 1; fi
    { printf '#define DG_ALLOC_CHECK 1\n'; cat "$work/gen.c"; } > "$work/main.c"
    rm -f "$work/prog"*
    # shellcheck disable=SC2086
    if ! "$zig" cc ${target:+-target "$target"} -std=c11 -fno-strict-aliasing -g -O0 \
        -fsanitize=undefined -fno-sanitize-trap=undefined "-I$(dirname "$file")" "$work/main.c" -o "$work/prog$exe" $libs > "$work/log" 2>&1; then
        tail -n 10 "$work/log"; return 1
    fi
    return 0
}
prog() { echo "$work/prog$exe"; }
# a UBSan report is the only way a program prints "runtime error"/"panic: ... cannot be represented" from zig's ubsan rt
ubsan_hit() { grep -Eq 'cannot be represented|runtime error|out of bounds|misaligned|null pointer|overflow in|shift exponent|invalid (bool|enum)' "$1"; }
run_limited() { if command -v timeout >/dev/null; then timeout 60 "$@"; else "$@"; fi; }

for file in tests/run/*.dg tests/panic/*.dg tests/stdin/*.dg tests/audit/*.dg; do
    [ -e "$file" ] || continue
    [ -z "$filter" ] || [[ "$file" == *"$filter"* ]] || continue
    kind="$(basename "$(dirname "$file")")"
    if ! build "$file"; then echo "FAIL build $file"; failed=$((failed + 1)); continue; fi
    input=/dev/null
    [ "$kind" = stdin ] && input="${file%.dg}.in"
    run_limited "$(prog)" < "$input" > "$work/out" 2> "$work/err"
    status=$?
    tr -d '\r' < "$work/out" > "$work/out.n"
    tr -d '\r' < "$work/err" > "$work/err.n"
    if ubsan_hit "$work/err.n" && [ "$kind" != panic ]; then
        echo "FAIL ubsan $file"; head -n 6 "$work/err.n"; failed=$((failed + 1)); continue
    fi
    case "$kind" in
    panic)
        expected="$(sed -n '1s/^# expect-panic: //p' "$file")"
        if [ "$status" -eq 101 ] && grep -Fq "$expected" "$work/err.n"; then ok=1; else ok=0; fi ;;
    *)
        tr -d '\r' < "${file%.dg}.out" > "$work/exp"
        if [ "$status" -eq 0 ] && cmp -s "$work/out.n" "$work/exp"; then ok=1; else ok=0; fi ;;
    esac
    if [ "$ok" = 0 ] && [ -n "${DG_SAN_DEBUG:-}" ]; then diff "$work/out.n" "$work/exp" | head -n 8; fi
    if [ "$ok" = 1 ]; then passed=$((passed + 1)); echo "PASS $file"; else
        failed=$((failed + 1)); echo "FAIL run $file (exit $status)"; head -n 6 "$work/err.n"
    fi
done
echo "sanitize: $passed passed, $failed failed"
[ "$failed" -eq 0 ]
