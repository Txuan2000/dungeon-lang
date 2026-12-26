#!/usr/bin/env bash
# ASan + UBSan + LSan (gcc) over every tests/run program, like the CI `sanitize` job, with DG_ALLOC_CHECK on.
# Linux only (gcc with libasan). usage: check_asan.sh <dg-binary> [name-filter]
set -u
[ "$#" -ge 1 ] || { echo "usage: $0 <dg-binary> [name-filter]" >&2; exit 2; }
[ "$(uname -s)" = Linux ] || { echo "SKIPPED: ASan needs Linux"; exit 0; }
command -v gcc >/dev/null || { echo "SKIPPED: gcc not found"; exit 0; }
repo_root="$(cd "$(dirname "$0")/.." && pwd)"
dg="$1"; filter="${2:-}"
case "$dg" in /*) ;; *) dg="$PWD/$dg" ;; esac
work="$(mktemp -d)"
case "$work" in /tmp/?*|"${TMPDIR:-/tmp}"/?*) ;; *) echo "refuse: temp dir $work" >&2; exit 1 ;; esac
trap 'rm -rf "$work"' EXIT
cd "$repo_root" || exit 1
n=0; fail=0
for f in tests/run/*.dg; do
    [ -z "$filter" ] || [[ "$f" == *"$filter"* ]] || continue
    inp=/dev/null; [ -f "${f%.dg}.in" ] && inp="${f%.dg}.in"
    "$dg" emit-c "$f" >"$work/g.c" 2>/dev/null || { echo "FAIL emit $f"; fail=$((fail + 1)); continue; }
    { printf '#define DG_ALLOC_CHECK 1\n'; cat "$work/g.c"; } >"$work/m.c"
    gcc -std=c11 -fsanitize=address,undefined -fno-sanitize-recover=all -g "$work/m.c" -o "$work/p" -lm -pthread 2>"$work/cl" \
        || { echo "FAIL compile $f"; head -3 "$work/cl"; fail=$((fail + 1)); continue; }
    ASAN_OPTIONS=detect_leaks=1 timeout 120 "$work/p" >"$work/o" 2>"$work/e" <"$inp"
    rc=$?
    if [ "$rc" != 0 ]; then
        echo "FAIL exit $rc $f"; head -3 "$work/e"; fail=$((fail + 1))
    elif grep -qE 'Sanitizer|runtime error' "$work/e"; then
        echo "FAIL sanitizer $f"; grep -E -m3 'Sanitizer|runtime error' "$work/e"; fail=$((fail + 1))
    elif ! cmp -s <(tr -d '\r' <"$work/o") <(tr -d '\r' <"${f%.dg}.out"); then
        echo "FAIL output $f"; head -5 "$work/e"; fail=$((fail + 1))
    fi
    n=$((n + 1))
done
for f in tests/panic/*callback*.dg; do
    [ -z "$filter" ] || [[ "$f" == *"$filter"* ]] || continue
    "$dg" emit-c "$f" >"$work/m.c" 2>/dev/null || { echo "FAIL emit $f"; fail=$((fail + 1)); continue; }
    gcc -std=c11 -fsanitize=address,undefined -fno-sanitize-recover=all -g "$work/m.c" -o "$work/p" -lm -pthread 2>"$work/cl" \
        || { echo "FAIL compile $f"; head -3 "$work/cl"; fail=$((fail + 1)); continue; }
    ASAN_OPTIONS=detect_leaks=0 timeout 120 "$work/p" >"$work/o" 2>"$work/e" </dev/null
    rc=$?
    if [ "$rc" != 101 ] || grep -qE 'Sanitizer|runtime error' "$work/e"; then
        echo "FAIL exit $rc $f"; head -30 "$work/e"; fail=$((fail + 1))
    fi
    n=$((n + 1))
done
py=crates/dg/tests/fixtures/python
if ! (cd "$py" && "$dg" emit-c) >"$work/g.c" 2>"$work/e"; then
    echo "FAIL emit $py"; tail -3 "$work/e"; fail=$((fail + 1))
else
    { printf '#define DG_ALLOC_CHECK 1\n'; cat "$work/g.c"; } >"$work/m.c"
    echo 'leak:libpython' >"$work/lsan.supp"
    gcc -std=c11 -fsanitize=address,undefined -fno-sanitize-recover=all -g "$work/m.c" -o "$work/p" -lm -pthread -ldl 2>"$work/cl" || head -3 "$work/cl"
    LSAN_OPTIONS="suppressions=$work/lsan.supp:print_suppressions=0" timeout 120 "$work/p" >"$work/o" 2>"$work/e" </dev/null
    rc=$?
    if [ "$rc" != 0 ] || ! cmp -s "$work/o" "$py/expected.out"; then
        echo "FAIL exit $rc $py"; head -30 "$work/e"; fail=$((fail + 1))
    fi
    n=$((n + 1))
fi
echo "asan/ubsan/lsan: $n run, $fail failed"
[ "$fail" = 0 ]
