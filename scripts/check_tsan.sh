#!/usr/bin/env bash
# ThreadSanitizer over every tests/run and tests/panic program that uses threads (std.thread / std.task / std.net), built by the
# pinned zig (`zig cc -fsanitize=thread`), Linux only (R-11: there was no TSan at all). A data race makes TSan print
# "WARNING: ThreadSanitizer" and the program fails. usage: check_tsan.sh <dg-binary> [name-filter]
set -u
[ "$#" -ge 1 ] || { echo "usage: $0 <dg-binary> [name-filter]" >&2; exit 2; }
[ "$(uname -s)" = Linux ] || { echo "SKIPPED: TSan needs Linux"; exit 0; }
repo_root="$(cd "$(dirname "$0")/.." && pwd)"
dg="$1"; filter="${2:-}"
case "$dg" in /*) ;; *) dg="$PWD/$dg" ;; esac
zig="${DG_ZIG:-$HOME/.dg/toolchain/zig-0.17.1/zig}"
[ -x "$zig" ] || { echo "zig not found: $zig" >&2; exit 2; }
work="$(mktemp -d)"
case "$work" in /tmp/?*|"${TMPDIR:-/tmp}"/?*) ;; *) echo "refuse: temp dir $work" >&2; exit 1 ;; esac
trap 'rm -rf "$work"' EXIT
cd "$repo_root" || exit 1
pass=0; fail=0
for f in $(grep -lE '^import std\.(thread|task|net)' tests/run/*.dg tests/panic/*.dg); do
    [ -z "$filter" ] || [[ "$f" == *"$filter"* ]] || continue
    [ -f "${f%.dg}.in" ] && continue
    "$dg" emit-c "$f" > "$work/main.c" 2> "$work/log" || { echo "FAIL emit $f"; fail=$((fail + 1)); continue; }
    if ! "$zig" cc -std=c11 -fno-strict-aliasing -g -O1 -fsanitize=thread "$work/main.c" -o "$work/prog" -lm -lpthread -ldl > "$work/log" 2>&1; then
        echo "FAIL build $f"; tail -n 5 "$work/log"; fail=$((fail + 1)); continue
    fi
    timeout 120 "$work/prog" </dev/null > "$work/out" 2> "$work/err"
    if grep -q 'ThreadSanitizer' "$work/err"; then
        echo "FAIL tsan $f"; head -n 30 "$work/err"; fail=$((fail + 1))
    else pass=$((pass + 1)); fi
done
if [[ tests/ffi/07_sqlite == *"$filter"* ]]; then
    test=tests/ffi/07_sqlite
    if "$dg" build "$test/src/main.dg" -o "$work/fetch" > "$work/log" 2>&1 \
        && sqlite="$(dirname "$(find "$HOME/.dg/cache/src" -name sqlite3.c | head -1)")" \
        && "$dg" emit-c "$test/src/main.dg" > "$work/main.c" 2> "$work/log" \
        && "$zig" cc -std=c11 -fno-strict-aliasing -g -O1 -fsanitize=thread -DSQLITE_OMIT_LOAD_EXTENSION -DSQLITE_ENABLE_FTS5 -DSQLITE_DQS=0 \
            "-I$sqlite" -w "$work/main.c" crates/dg-cgen/runtime/dg_sqlite.c "$sqlite/sqlite3.c" -o "$work/prog" -lm -lpthread -ldl > "$work/log" 2>&1; then
        if timeout 300 "$work/prog" </dev/null > "$work/out" 2> "$work/err" && diff "$test/expected.out" "$work/out"; then pass=$((pass + 1))
        else echo "FAIL tsan $test"; head -n 40 "$work/err"; fail=$((fail + 1)); fi
    else echo "FAIL build $test"; tail -n 5 "$work/log"; fail=$((fail + 1)); fi
fi
echo "tsan: $pass clean, $fail failed"
[ "$fail" = 0 ]
