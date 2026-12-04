#!/usr/bin/env bash

repo_root="$(cd "$(dirname "$0")/.." && pwd)"
dng="${1:-$repo_root/target/debug/dng}"
filter="${2:-}"

if command -v "$dng" >/dev/null; then
    dng="$(command -v "$dng")"
elif [ -x "${dng}.exe" ]; then
    dng="${dng}.exe"
elif [ -x "$dng" ]; then
    :
elif [ -x "${dng%.exe}.exe" ]; then
    dng="${dng%.exe}.exe"
else
    echo "FAIL: binary not found: $dng"
    exit 1
fi

case "$dng" in
    /*) ;;
    *) dng="$PWD/$dng" ;;
esac

cd "$repo_root" || exit 1

run_dng() {
    if command -v timeout >/dev/null; then
        timeout 20 "$dng" "$@"
    else
        "$dng" "$@"
    fi
}

matches_filter() {
    [ -z "$filter" ] || [[ "$1" == *"$filter"* ]]
}

fail_count=0
warn_count=0
pass_count=0

for file in tests/run/*.dng; do
    [ -e "$file" ] || continue
    matches_filter "$file" || continue
    out="${file%.dng}.out"
    raw_stdout="$(mktemp)"
    raw_stderr="$(mktemp)"
    actual="$(mktemp)"
    actual_stderr="$(mktemp)"
    run_dng run "$file" >"$raw_stdout" 2>"$raw_stderr"
    status=$?
    tr -d '\r' <"$raw_stdout" >"$actual"
    tr -d '\r' <"$raw_stderr" >"$actual_stderr"
    expected="$(mktemp)"
    tr -d '\r' <"$out" >"$expected" # a CRLF checkout of the .out file must not fail the test
    if [ "$status" -eq 0 ] && cmp -s "$actual" "$expected"; then
        echo "PASS $file"
        pass_count=$((pass_count + 1))
    else
        echo "FAIL $file (exit $status)"
        diff -u "$expected" "$actual" | head -n 20
        sed -n '1,20p' "$actual_stderr"
        fail_count=$((fail_count + 1))
    fi
    rm -f "$raw_stdout" "$raw_stderr" "$actual" "$actual_stderr" "$expected"
done

for project in tests/ffi/*/; do
    [ -d "$project" ] || continue
    matches_filter "$project" || continue
    raw_stdout="$(mktemp)"
    raw_stderr="$(mktemp)"
    actual="$(mktemp)"
    actual_stderr="$(mktemp)"
    (cd "$project" && run_dng run) >"$raw_stdout" 2>"$raw_stderr"
    status=$?
    tr -d '\r' <"$raw_stdout" >"$actual"
    tr -d '\r' <"$raw_stderr" >"$actual_stderr"
    expected="$(mktemp)"
    tr -d '\r' <"$project/expected.out" >"$expected"
    if [ "$status" -eq 0 ] && cmp -s "$actual" "$expected"; then
        echo "PASS $project"
        pass_count=$((pass_count + 1))
    else
        echo "FAIL $project (exit $status)"
        diff -u "$expected" "$actual" | head -n 20
        sed -n '1,20p' "$actual_stderr"
        fail_count=$((fail_count + 1))
    fi
    rm -f "$raw_stdout" "$raw_stderr" "$actual" "$actual_stderr" "$expected"
done

for file in tests/panic/*.dng; do
    [ -e "$file" ] || continue
    matches_filter "$file" || continue
    expected="$(sed -n '1s/^# expect-panic: //p' "$file")"
    raw_stdout="$(mktemp)"
    raw_stderr="$(mktemp)"
    actual_stderr="$(mktemp)"
    run_dng run "$file" >"$raw_stdout" 2>"$raw_stderr"
    status=$?
    tr -d '\r' <"$raw_stderr" >"$actual_stderr"
    if [ "$status" -eq 101 ] && grep -Fq "$expected" "$actual_stderr"; then
        echo "PASS $file"
        pass_count=$((pass_count + 1))
    else
        echo "FAIL $file (exit $status)"
        cat "$actual_stderr"
        fail_count=$((fail_count + 1))
    fi
    rm -f "$raw_stdout" "$raw_stderr" "$actual_stderr"
done

for file in tests/fail/*.dng; do
    [ -e "$file" ] || continue
    matches_filter "$file" || continue
    expected_line="$(sed -n '1s/^# expect-error-line: //p' "$file")"
    hint="$(sed -n '2s/^# hint: //p' "$file")"
    raw_output="$(mktemp)"
    output="$(mktemp)"
    run_dng check "$file" >"$raw_output" 2>&1
    status=$?
    tr -d '\r' <"$raw_output" >"$output"
    location="--> $file:$expected_line:"
    if [ "$status" -eq 0 ] || [ -z "$expected_line" ] || ! grep -Fq -- "$location" "$output"; then
        echo "FAIL $file (exit $status)"
        sed -n '1,20p' "$output"
        fail_count=$((fail_count + 1))
    elif [ -n "$hint" ] && ! grep -Fq -- "$hint" "$output"; then
        echo "WARN $file (exit $status; location matched, hint absent)"
        warn_count=$((warn_count + 1))
    else
        echo "PASS $file"
        pass_count=$((pass_count + 1))
    fi
    rm -f "$raw_output" "$output"
done

for file in tests/test_cmd/*.dng; do
    [ -e "$file" ] || continue
    matches_filter "$file" || continue
    raw_output="$(mktemp)"
    output="$(mktemp)"
    expected="$(mktemp)"
    run_dng test "$file" >"$raw_output" 2>&1
    status=$?
    tr -d '\r' <"$raw_output" >"$output"
    tr -d '\r' <"${file%.dng}.expected" >"$expected"
    if [[ "$file" == */pass.dng ]]; then
        wanted_status=0
    else
        wanted_status=1
    fi
    if [ "$status" -eq "$wanted_status" ] && cmp -s "$output" "$expected"; then
        echo "PASS $file"
        pass_count=$((pass_count + 1))
    else
        echo "FAIL $file (exit $status)"
        diff -u "$expected" "$output" | head -n 20
        fail_count=$((fail_count + 1))
    fi
    rm -f "$raw_output" "$output" "$expected"
done

for file in tests/fmt/*.in.dng; do
    [ -e "$file" ] || continue
    matches_filter "$file" || continue
    tmp="$(mktemp).dng"
    cp "$file" "$tmp"
    raw_output="$(mktemp)"
    actual="$(mktemp)"
    expected="${file%.in.dng}.out.dng"
    run_dng fmt "$tmp" >"$raw_output" 2>&1
    status=$?
    tr -d '\r' <"$tmp" >"$actual"
    if [ "$status" -eq 0 ] && cmp -s "$actual" "$expected"; then
        run_dng fmt --check "$expected" >"$raw_output" 2>&1
        check_status=$?
    else
        check_status=1
    fi
    if [ "$status" -eq 0 ] && [ "$check_status" -eq 0 ] && cmp -s "$actual" "$expected"; then
        echo "PASS $file"
        pass_count=$((pass_count + 1))
    else
        echo "FAIL $file (exit $status)"
        diff -u "$expected" "$actual" | head -n 20
        fail_count=$((fail_count + 1))
    fi
    rm -f "$tmp" "$raw_output" "$actual"
done

pybin="$(command -v python || command -v python3)"
if [ -n "$pybin" ] && matches_filter "tests/python"; then
    pyext="$("$pybin" -c "import sys; print('pyd' if sys.platform=='win32' else 'so')")"
    pydir="$(mktemp -d)"
    pyout="$(mktemp)"
    pyexp="$(mktemp)"
    tr -d '\r' <tests/python/expected.out >"$pyexp"
    if run_dng build --python tests/python/fast_sum.dng -o "$pydir/fast_sum.$pyext" >"$pyout" 2>&1 \
        && "$pybin" tests/python/check.py "$pydir" >"$pyout" 2>&1 \
        && tr -d '\r' <"$pyout" | cmp -s - "$pyexp"; then
        echo "PASS tests/python"
        pass_count=$((pass_count + 1))
    else
        echo "FAIL tests/python"
        tr -d '\r' <"$pyout" | diff -u "$pyexp" - | head -n 20
        fail_count=$((fail_count + 1))
    fi
    rm -f "$pyexp"
    rm -rf "$pydir" "$pyout"
elif [ -z "$pybin" ]; then
    echo "SKIP tests/python (python not found)"
fi

# --target js: every tests/run program that needs neither C nor threads must match its .out under node.
if command -v node >/dev/null; then
    for file in tests/run/*.dng; do
        matches_filter "$file" || continue
        grep -Eq '^import (c |std\.thread)' "$file" && continue
        out="${file%.dng}.out"
        actual="$(mktemp)"
        expected="$(mktemp)"
        jserr="$(mktemp)"
        run_dng run --target js "$file" 2>"$jserr" | tr -d '\r' >"$actual"
        if grep -q "không chạy được trên đích JavaScript" "$jserr"; then
            echo "SKIP js $file (FFI)"
            rm -f "$actual" "$expected" "$jserr"
            continue
        fi
        tr -d '\r' <"$out" >"$expected"
        if cmp -s "$actual" "$expected"; then
            echo "PASS js $file"
            pass_count=$((pass_count + 1))
        else
            echo "FAIL js $file"
            diff -u "$expected" "$actual" | head -n 20
            fail_count=$((fail_count + 1))
        fi
        rm -f "$actual" "$expected" "$jserr"
    done
else
    echo "SKIP --target js (node not found)"
fi

# --release (dng-opt) must print exactly what the debug build prints, on every tests/run program.
if true; then
    reldir="$(mktemp -d)"
    case "$(uname -s)" in MINGW*|MSYS*|CYGWIN*) relext=.exe ;; *) relext= ;; esac
    for file in tests/run/*.dng; do
        matches_filter "$file" || continue
        grep -q '^import c ' "$file" && continue
        dbg="$(mktemp)"
        rel="$(mktemp)"
        # both sides run the built program (not `dng run`, whose own stderr notes are not program output)
        rm -f "$reldir/dbg$relext"
        if run_dng build "$file" -o "$reldir/dbg$relext" >/dev/null 2>&1; then
            "$reldir/dbg$relext" 2>&1 | tr -d '\r' >"$dbg"
        fi
        rm -f "$reldir/rel$relext"
        if run_dng build "$file" --release -o "$reldir/rel$relext" >/dev/null 2>&1; then
            "$reldir/rel$relext" 2>&1 | tr -d '\r' >"$rel"
        fi
        if cmp -s "$dbg" "$rel"; then
            echo "PASS release==debug $file"
            pass_count=$((pass_count + 1))
        else
            echo "FAIL release!=debug $file"
            diff -u "$dbg" "$rel" | head -n 20
            fail_count=$((fail_count + 1))
        fi
        rm -f "$dbg" "$rel"
    done
    rm -rf "$reldir"
fi

# tests/stdin: programs that read stdin; `X.in` is piped in (never the terminal), stdout must equal `X.out`
# on the C backend, on --target js and for a --release build.
stdin_dir="$(mktemp -d)"
case "$(uname -s)" in MINGW*|MSYS*|CYGWIN*) stdin_ext=.exe ;; *) stdin_ext= ;; esac
for file in tests/stdin/*.dng; do
    [ -e "$file" ] || continue
    matches_filter "$file" || continue
    input="${file%.dng}.in"
    expected="$(mktemp)"
    tr -d '\r' <"${file%.dng}.out" >"$expected"
    for mode in c js release; do
        actual="$(mktemp)"
        case "$mode" in
            c) run_dng run "$file" <"$input" 2>/dev/null | tr -d '\r' >"$actual" ;;
            js) command -v node >/dev/null || { rm -f "$actual"; continue; }
                run_dng run --target js "$file" <"$input" 2>/dev/null | tr -d '\r' >"$actual" ;;
            release) rm -f "$stdin_dir/p$stdin_ext"
                run_dng build "$file" --release -o "$stdin_dir/p$stdin_ext" >/dev/null 2>&1 \
                    && "$stdin_dir/p$stdin_ext" <"$input" 2>/dev/null | tr -d '\r' >"$actual" ;;
        esac
        if cmp -s "$actual" "$expected"; then
            echo "PASS stdin $mode $file"
            pass_count=$((pass_count + 1))
        else
            echo "FAIL stdin $mode $file"
            diff -u "$expected" "$actual" | head -n 20
            fail_count=$((fail_count + 1))
        fi
        rm -f "$actual"
    done
    rm -f "$expected"
done
rm -rf "$stdin_dir"

echo "SUMMARY pass=$pass_count warn=$warn_count fail=$fail_count"
if [ "$fail_count" -ne 0 ]; then
    exit 1
fi
exit 0
