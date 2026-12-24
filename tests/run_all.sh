#!/usr/bin/env bash
# Runs every test program; cases run in parallel (DNG_TEST_JOBS, default: CPU count; 1 = sequential).
# Each case writes its own log; logs are printed in the original order, so the output is deterministic.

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

jobs_max="${DNG_TEST_JOBS:-$(nproc 2>/dev/null || echo 4)}"
# hang guard per dng invocation (not a correctness check); parallel runs share the CPU, so it is roomier
time_limit="${DNG_TEST_TIMEOUT:-60}"

run_dng() {
    if command -v timeout >/dev/null; then
        timeout "$time_limit" "$dng" "$@"
    else
        "$dng" "$@"
    fi
}

matches_filter() {
    [ -z "$filter" ] || [[ "$1" == *"$filter"* ]]
}

case "$(uname -s)" in MINGW*|MSYS*|CYGWIN*) exe=.exe ;; *) exe= ;; esac
work="$(mktemp -d)" # per-case logs, status files and build outputs
# only ever remove what mktemp made (see the 2026-12-04 deletion incident)
tmp_root="${TMPDIR:-/tmp}"
case "$work" in /tmp/?*|"${tmp_root%/}"/?*) ;; *) echo "refuse: temp dir $work" >&2; exit 1 ;; esac
seq_no=0

# Warm-up, serial and without the per-case time limit: on a fresh machine the first build downloads zig and
# builds its libc/compiler_rt caches; inside the parallel 60-second cases that timed out (Windows CI).
"$dng" build tests/run/01_arithmetic.dng -o "$work/warm-dbg$exe" >/dev/null 2>&1
"$dng" build --release tests/run/01_arithmetic.dng -o "$work/warm-rel$exe" >/dev/null 2>&1
# first `import c` prepares translate-c (~1 min); first c-dep project builds its objects
"$dng" build tests/run/43_c_stdlib.dng -o "$work/warm-c$exe" >/dev/null 2>&1
(cd tests/ffi/01_counter && "$dng" build >/dev/null 2>&1)

# pass/fail/warn print the case's verdict line and record it in the case's status file ($ST)
pass() { echo "PASS $*"; echo P >>"$ST"; }
fail() { echo "FAIL $*"; echo F >>"$ST"; }
warn() { echo "WARN $*"; echo W >>"$ST"; }

# spawn <function> <args...>: run one case in the background, at most $jobs_max at a time
spawn() {
    seq_no=$((seq_no + 1))
    local f
    f="$(printf '%s/%06d' "$work" "$seq_no")"
    while [ "$(jobs -rp | wc -l)" -ge "$jobs_max" ]; do
        wait -n 2>/dev/null || sleep 0.05
    done
    (ST="$f.st" CASE="$f" "$@") >"$f.log" 2>&1 &
}

t_run() {
    local file="$1" out="${1%.dng}.out"
    run_dng run "$file" >"$CASE.o" 2>"$CASE.e"
    local status=$?
    tr -d '\r' <"$CASE.o" >"$CASE.actual"
    tr -d '\r' <"$out" >"$CASE.expected" # a CRLF checkout of the .out file must not fail the test
    if [ "$status" -eq 0 ] && cmp -s "$CASE.actual" "$CASE.expected"; then
        pass "$file"
    else
        fail "$file (exit $status)"
        diff -u "$CASE.expected" "$CASE.actual" | head -n 20
        tr -d '\r' <"$CASE.e" | sed -n '1,20p'
    fi
}

t_ffi() {
    local project="$1"
    (cd "$project" && run_dng run) >"$CASE.o" 2>"$CASE.e"
    local status=$?
    tr -d '\r' <"$CASE.o" >"$CASE.actual"
    tr -d '\r' <"$project/expected.out" >"$CASE.expected"
    if [ "$status" -eq 0 ] && cmp -s "$CASE.actual" "$CASE.expected"; then
        pass "$project"
    else
        fail "$project (exit $status)"
        diff -u "$CASE.expected" "$CASE.actual" | head -n 20
        tr -d '\r' <"$CASE.e" | sed -n '1,20p'
    fi
}

t_panic() {
    local file="$1" expected
    expected="$(sed -n '1s/^# expect-panic: //p' "$file")"
    run_dng run "$file" >"$CASE.o" 2>"$CASE.e"
    local status=$?
    tr -d '\r' <"$CASE.e" >"$CASE.err"
    if [ "$status" -eq 101 ] && grep -Fq "$expected" "$CASE.err"; then
        pass "$file"
    else
        fail "$file (exit $status)"
        cat "$CASE.err"
    fi
}

t_fail() {
    local file="$1" expected_line hint
    expected_line="$(sed -n '1s/^# expect-error-line: //p' "$file")"
    hint="$(sed -n '2s/^# hint: //p' "$file")"
    run_dng check "$file" >"$CASE.o" 2>&1
    local status=$?
    tr -d '\r' <"$CASE.o" >"$CASE.out"
    local location="--> $file:$expected_line:"
    if [ "$status" -eq 0 ] || [ -z "$expected_line" ] || ! grep -Fq -- "$location" "$CASE.out"; then
        fail "$file (exit $status)"
        sed -n '1,20p' "$CASE.out"
    elif [ -n "$hint" ] && ! grep -Fq -- "$hint" "$CASE.out"; then
        warn "$file (exit $status; location matched, hint absent)"
    else
        pass "$file"
    fi
}

t_test_cmd() {
    local file="$1" wanted_status=1
    run_dng test "$file" >"$CASE.o" 2>&1
    local status=$?
    tr -d '\r' <"$CASE.o" >"$CASE.out"
    tr -d '\r' <"${file%.dng}.expected" >"$CASE.expected"
    [[ "$file" == */pass.dng ]] && wanted_status=0
    if [ "$status" -eq "$wanted_status" ] && cmp -s "$CASE.out" "$CASE.expected"; then
        pass "$file"
    else
        fail "$file (exit $status)"
        diff -u "$CASE.expected" "$CASE.out" | head -n 20
    fi
}

t_fmt() {
    local file="$1" tmp="$CASE.dng" expected="${1%.in.dng}.out.dng" check_status=1
    cp "$file" "$tmp"
    run_dng fmt "$tmp" >"$CASE.o" 2>&1
    local status=$?
    tr -d '\r' <"$tmp" >"$CASE.actual"
    if [ "$status" -eq 0 ] && cmp -s "$CASE.actual" "$expected"; then
        run_dng fmt --check "$expected" >"$CASE.o" 2>&1
        check_status=$?
    fi
    if [ "$status" -eq 0 ] && [ "$check_status" -eq 0 ] && cmp -s "$CASE.actual" "$expected"; then
        pass "$file"
    else
        fail "$file (exit $status)"
        diff -u "$expected" "$CASE.actual" | head -n 20
    fi
}

t_python() {
    local pybin="$1" pyext
    pyext="$("$pybin" -c "import sys; print('pyd' if sys.platform=='win32' else 'so')")"
    mkdir -p "$CASE.py"
    tr -d '\r' <tests/python/expected.out >"$CASE.expected"
    if run_dng build --python tests/python/fast_sum.dng -o "$CASE.py/fast_sum.$pyext" >"$CASE.o" 2>&1 \
        && "$pybin" tests/python/check.py "$CASE.py" >"$CASE.o" 2>&1 \
        && tr -d '\r' <"$CASE.o" | cmp -s - "$CASE.expected"; then
        pass "tests/python"
    else
        fail "tests/python"
        tr -d '\r' <"$CASE.o" | diff -u "$CASE.expected" - | head -n 20
    fi
}

# A panicking export called 100k times must not grow the Dungeon heap (debug and release builds).
t_python_leak() {
    local pybin="$1" pyext mode
    pyext="$("$pybin" -c "import sys; print('pyd' if sys.platform=='win32' else 'so')")"
    for mode in debug release; do
        mkdir -p "$CASE.$mode"
        local flag=""
        [ "$mode" = release ] && flag="--release"
        if run_dng build --python --alloc-check $flag tests/python/leak.dng -o "$CASE.$mode/leak.$pyext" >"$CASE.o" 2>&1 \
            && "$pybin" tests/python/leak_check.py "$CASE.$mode" >"$CASE.o" 2>&1 \
            && tr -d '\r' <"$CASE.o" | cmp -s - tests/python/leak_expected.out; then
            pass "tests/python/leak ($mode)"
        else
            fail "tests/python/leak ($mode)"
            tr -d '\r' <"$CASE.o" | diff -u tests/python/leak_expected.out - | head -n 20
        fi
    done
}

# --target js: every tests/run program that needs neither C nor threads must match its .out under node.
t_js() {
    local file="$1"
    run_dng run --target js "$file" 2>"$CASE.e" | tr -d '\r' >"$CASE.actual"
    if grep -q "không chạy được trên đích JavaScript" "$CASE.e"; then
        echo "SKIP js $file (FFI)"
        return
    fi
    tr -d '\r' <"${file%.dng}.out" >"$CASE.expected"
    if cmp -s "$CASE.actual" "$CASE.expected"; then
        pass "js $file"
    else
        fail "js $file"
        diff -u "$CASE.expected" "$CASE.actual" | head -n 20
    fi
}

# --release (dng-opt) must print exactly what the debug build prints.
t_release() {
    local file="$1"
    : >"$CASE.dbg"
    : >"$CASE.rel"
    # both sides run the built program (not `dng run`, whose own stderr notes are not program output)
    if run_dng build "$file" -o "$CASE-dbg$exe" >/dev/null 2>&1; then
        "$CASE-dbg$exe" 2>&1 | tr -d '\r' >"$CASE.dbg"
    fi
    if run_dng build "$file" --release -o "$CASE-rel$exe" >/dev/null 2>&1; then
        "$CASE-rel$exe" 2>&1 | tr -d '\r' >"$CASE.rel"
    fi
    if cmp -s "$CASE.dbg" "$CASE.rel"; then
        echo "PASS release==debug $file"
        echo P >>"$ST"
    else
        echo "FAIL release!=debug $file"
        echo F >>"$ST"
        diff -u "$CASE.dbg" "$CASE.rel" | head -n 20
    fi
}

# tests/stdin: `X.in` is piped in (never the terminal); stdout must equal `X.out` on C, js and --release.
t_stdin() {
    local file="$1" mode="$2" input="${1%.dng}.in"
    tr -d '\r' <"${file%.dng}.out" >"$CASE.expected"
    : >"$CASE.actual"
    case "$mode" in
        c) run_dng run "$file" <"$input" 2>/dev/null | tr -d '\r' >"$CASE.actual" ;;
        js) run_dng run --target js "$file" <"$input" 2>/dev/null | tr -d '\r' >"$CASE.actual" ;;
        release) run_dng build "$file" --release -o "$CASE-p$exe" >/dev/null 2>&1 \
            && "$CASE-p$exe" <"$input" 2>/dev/null | tr -d '\r' >"$CASE.actual" ;;
    esac
    if cmp -s "$CASE.actual" "$CASE.expected"; then
        pass "stdin $mode $file"
    else
        fail "stdin $mode $file"
        diff -u "$CASE.expected" "$CASE.actual" | head -n 20
    fi
}

for file in examples/02_fizzbuzz.dng tests/run/*.dng; do
    [ -e "$file" ] && matches_filter "$file" && spawn t_run "$file"
done
for project in tests/ffi/*/; do
    [ -d "$project" ] && matches_filter "$project" && spawn t_ffi "$project"
done
for file in tests/panic/*.dng; do
    [ -e "$file" ] && matches_filter "$file" && spawn t_panic "$file"
done
for file in tests/fail/*.dng; do
    [ -e "$file" ] && matches_filter "$file" && spawn t_fail "$file"
done
for file in tests/test_cmd/*.dng; do
    [ -e "$file" ] && matches_filter "$file" && spawn t_test_cmd "$file"
done
for file in tests/fmt/*.in.dng; do
    [ -e "$file" ] && matches_filter "$file" && spawn t_fmt "$file"
done

pybin="$(command -v python || command -v python3)"
if [ -n "$pybin" ] && matches_filter "tests/python"; then
    spawn t_python "$pybin"
    spawn t_python_leak "$pybin"
elif [ -z "$pybin" ]; then
    spawn echo "SKIP tests/python (python not found)"
fi

if command -v node >/dev/null; then
    for file in examples/02_fizzbuzz.dng tests/run/*.dng; do
        matches_filter "$file" || continue
        grep -Eq '^import (c |std\.thread)' "$file" && continue
        spawn t_js "$file"
    done
else
    spawn echo "SKIP --target js (node not found)"
fi

for file in examples/02_fizzbuzz.dng tests/run/*.dng; do
    matches_filter "$file" || continue
    grep -q '^import c ' "$file" && continue
    spawn t_release "$file"
done

for file in tests/stdin/*.dng; do
    [ -e "$file" ] && matches_filter "$file" || continue
    for mode in c js release; do
        [ "$mode" = js ] && ! command -v node >/dev/null && continue
        spawn t_stdin "$file" "$mode"
    done
done

wait

pass_count=0
warn_count=0
fail_count=0
for log in "$work"/*.log; do
    [ -e "$log" ] || continue
    cat "$log"
    st="${log%.log}.st"
    [ -f "$st" ] || continue
    pass_count=$((pass_count + $(grep -c P "$st")))
    warn_count=$((warn_count + $(grep -c W "$st")))
    fail_count=$((fail_count + $(grep -c F "$st")))
done
rm -rf "$work"

echo "SUMMARY pass=$pass_count warn=$warn_count fail=$fail_count"
if [ "$fail_count" -ne 0 ]; then
    exit 1
fi
exit 0
