#!/usr/bin/env bash
# ASan + UBSan + LSan (gcc) over tests/run, tests/panic and tests/ffi, like the CI `sanitize` job, with DG_ALLOC_CHECK on.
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
    gcc -std=c11 -fsanitize=address,undefined -fno-sanitize-recover=all -g "-I$(dirname "$f")" "$work/m.c" -o "$work/p" -lm -pthread 2>"$work/cl" \
        || { echo "FAIL compile $f"; head -3 "$work/cl"; fail=$((fail + 1)); continue; }
    ASAN_OPTIONS=detect_leaks=1 timeout 120 "$work/p" >"$work/o" 2>"$work/e" <"$inp"
    rc=$?
    if [ "$rc" != 0 ]; then
        echo "FAIL exit $rc $f"; head -3 "$work/e"; fail=$((fail + 1))
    elif grep -qE 'Sanitizer|runtime error' "$work/e"; then
        echo "FAIL sanitizer $f"; grep -E -m3 'Sanitizer|runtime error' "$work/e"; fail=$((fail + 1))
    elif ! cmp -s <(tr -d '\r' <"$work/o") <(tr -d '\r' <"${f%.dg}.out"); then
        echo "FAIL output $f"; diff <(tr -d '\r' <"$work/o") <(tr -d '\r' <"${f%.dg}.out") | head -10; head -5 "$work/e"; fail=$((fail + 1))
    fi
    n=$((n + 1))
done
for f in tests/panic/*.dg; do
    [ -z "$filter" ] || [[ "$f" == *"$filter"* ]] || continue
    "$dg" emit-c "$f" >"$work/m.c" 2>/dev/null || { echo "FAIL emit $f"; fail=$((fail + 1)); continue; }
    gcc -std=c11 -fsanitize=address,undefined -fno-sanitize-recover=all -g "-I$(dirname "$f")" "$work/m.c" -o "$work/p" -lm -pthread 2>"$work/cl" \
        || { echo "FAIL compile $f"; head -3 "$work/cl"; fail=$((fail + 1)); continue; }
    ASAN_OPTIONS=detect_leaks=0:allocator_may_return_null=1 timeout 120 "$work/p" >"$work/o" 2>"$work/e" </dev/null
    rc=$?
    if [ "$rc" != 101 ] || grep -qE 'Sanitizer|runtime error' "$work/e"; then
        echo "FAIL exit $rc $f"; head -30 "$work/e"; fail=$((fail + 1))
    fi
    n=$((n + 1))
done
for d in tests/ffi/0[1-5]_* tests/ffi/09_* tests/ffi/1[0-2]_*; do
    [ -z "$filter" ] || [[ "$d" == *"$filter"* ]] || continue
    (cd "$d" && "$dg" emit-c) >"$work/g.c" 2>"$work/e" || { echo "FAIL emit $d"; tail -3 "$work/e"; fail=$((fail + 1)); continue; }
    { printf '#define DG_ALLOC_CHECK 1\n'; cat "$work/g.c"; } >"$work/m.c"
    flags=(-fsanitize=address,undefined -fno-sanitize-recover=all -g "-I$d/csrc")
    for define in $(sed -n 's/^defines = \[\(.*\)\]/\1/p' "$d/dg.toml" | tr -d '",'); do flags+=("-D$define"); done
    rm -f "$work"/*.o
    for source in "$work/m.c" "$d"/csrc/*.c "$d"/csrc/*.cpp; do
        [ -f "$source" ] || continue
        cc=gcc; [[ "$source" == *.cpp ]] && cc=g++
        "$cc" "${flags[@]}" -c "$source" -o "$work/$(basename "$source").o" 2>"$work/cl" || { echo "FAIL compile $source"; head -3 "$work/cl"; }
    done
    g++ "${flags[@]}" "$work"/*.o -o "$work/p" -lm -pthread 2>"$work/cl" || { echo "FAIL link $d"; head -3 "$work/cl"; fail=$((fail + 1)); continue; }
    ASAN_OPTIONS=detect_leaks=1 timeout 120 "$work/p" >"$work/o" 2>"$work/e" </dev/null
    rc=$?
    if [ "$rc" != 0 ] || ! cmp -s <(tr -d '\r' <"$work/o") <(tr -d '\r' <"$d/expected.out"); then
        echo "FAIL exit $rc $d"; head -30 "$work/e"; fail=$((fail + 1))
    fi
    n=$((n + 1))
done
for d in tests/ffi/13_import_cpp tests/ffi/14_import_cpp_edges; do
    if [ -n "$filter" ] && [[ "$d" != *"$filter"* ]]; then continue; fi
    n=$((n + 1))
    (cd "$d" && "$dg" emit-c) >"$work/m.c" 2>"$work/e" || tail -3 "$work/e"
    flags=(-fsanitize=address,undefined -fno-sanitize-recover=all -g "-I$d/cpp")
    sources=()
    for source in "$d"/cpp/*.cpp; do [ -f "$source" ] && sources+=("$source"); done
    while read -r header; do
        wrapper="$(grep -lxF "#include \"$header\"" "$HOME"/.dg/cache/cpp/*/wrapper.cpp | xargs -r ls -t | head -1)"
        sources+=("$wrapper"); flags+=("-I$(dirname "$wrapper")")
    done < <(sed -n 's/^import cpp "\([^"]*\)".*/\1/p' "$d/src/main.dg")
    rm -f "$work/p"
    if gcc -std=c11 "${flags[@]}" -DDG_ALLOC_CHECK=1 -c "$work/m.c" -o "$work/m.o" 2>"$work/cl" \
        && mapfile -t used < <(nm -u "$work/m.o" | grep -oE 'dgcpp_[A-Za-z0-9_]+' | sort -u | sed 's/^/-D/; s/$/_used/') \
        && [ "${#used[@]}" -gt 0 ] \
        && g++ -std=c++17 "${flags[@]}" "${used[@]}" "$work/m.o" "${sources[@]}" -o "$work/p" -lm -pthread 2>>"$work/cl" \
        && ASAN_OPTIONS=detect_leaks=1 timeout 120 "$work/p" >"$work/o" 2>"$work/e" </dev/null \
        && diff "$work/o" "$d/expected.out"; then :; else
        echo "FAIL $d"; head -5 "$work/cl"; head -30 "$work/e"; fail=$((fail + 1))
    fi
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
