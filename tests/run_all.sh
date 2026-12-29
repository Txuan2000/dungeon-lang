#!/usr/bin/env bash
# Runs every test program; cases run in parallel (DG_TEST_JOBS, default: CPU count; 1 = sequential).
# Each case writes its own log; logs are printed in the original order, so the output is deterministic.

repo_root="$(cd "$(dirname "$0")/.." && pwd)"
dg="${1:-$repo_root/target/debug/dg}"
filter="${2:-}"

if command -v "$dg" >/dev/null; then
    dg="$(command -v "$dg")"
elif [ -x "${dg}.exe" ]; then
    dg="${dg}.exe"
elif [ -x "$dg" ]; then
    :
elif [ -x "${dg%.exe}.exe" ]; then
    dg="${dg%.exe}.exe"
else
    echo "FAIL: binary not found: $dg"
    exit 1
fi

case "$dg" in
    /*) ;;
    *) dg="$PWD/$dg" ;;
esac

cd "$repo_root" || exit 1

jobs_max="${DG_TEST_JOBS:-$(nproc 2>/dev/null || echo 4)}"
# hang guard per dg invocation (not a correctness check); parallel runs share the CPU, so it is roomier
time_limit="${DG_TEST_TIMEOUT:-180}"

run_dg() {
    if command -v timeout >/dev/null; then
        timeout "$time_limit" "$dg" "$@"
    else
        perl -e 'my $s = shift; my $p = fork; if (!$p) { setpgrp; exec @ARGV; exit 127 }
            $SIG{ALRM} = sub { kill -9, $p; exit 124 }; alarm $s; waitpid $p, 0; exit($? & 127 ? 128 + ($? & 127) : $? >> 8)' "$time_limit" "$dg" "$@"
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
running=0

# Warm-up, serial and without the per-case time limit: on a fresh machine the first build downloads zig and
# builds its libc/compiler_rt caches; inside the parallel 60-second cases that timed out (Windows CI).
"$dg" build tests/run/01_arithmetic.dg -o "$work/warm-dbg$exe" >/dev/null 2>&1
"$dg" build --release tests/run/01_arithmetic.dg -o "$work/warm-rel$exe" >/dev/null 2>&1
# first `import c` prepares translate-c (~1 min); first c-dep project builds its objects
"$dg" build tests/run/43_c_stdlib.dg -o "$work/warm-c$exe" >/dev/null 2>&1
(cd tests/ffi/01_counter && "$dg" build >/dev/null 2>&1)
(cd tests/ffi/05_cpp && "$dg" build >/dev/null 2>&1 && "$dg" build --release >/dev/null 2>&1)

# pass/fail/warn print the case's verdict line and record it in the case's status file ($ST)
pass() { echo "PASS $*"; echo P >>"$ST"; }
fail() { echo "FAIL $*"; echo F >>"$ST"; }
warn() { echo "WARN $*"; echo W >>"$ST"; }

# spawn <function> <args...>: run one case in the background, at most $jobs_max at a time
spawn() {
    seq_no=$((seq_no + 1))
    local f
    printf -v f '%s/%06d' "$work" "$seq_no"
    if [ "$running" -ge "$jobs_max" ]; then
        if [ "${BASH_VERSINFO[0]}" -ge 5 ]; then
            wait -n
            running=$((running - 1))
        else
            wait
            running=0
        fi
    fi
    (ST="$f.st" CASE="$f" "$@") >"$f.log" 2>&1 &
    running=$((running + 1))
}

without_backtrace() { grep -avE '^  (trong|gọi từ|đợi bởi|tạo từ|… )' "$1"; }
same_messages() { cmp -s <(without_backtrace "$1") <(without_backtrace "$2"); }

fell_back() { grep -Fq 'ghi chú: backend clif chưa hỗ trợ' "$1"; }

t_run() {
    local file="$1" with_release="$2" status
    tr -d '\r' <"${file%.dg}.out" >"$CASE.expected" # a CRLF checkout of the .out file must not fail the test
    run_dg build "$file" -o "$CASE-dbg$exe" >"$CASE.be" 2>&1 && "$CASE-dbg$exe" >"$CASE.o" 2>"$CASE.e"
    status=$?
    if fell_back "$CASE.be"; then
        fail "$file (bản debug lùi về backend C)"
        return
    fi
    tr -d '\r' <"$CASE.o" >"$CASE.actual"
    if [ "$status" -eq 0 ] && cmp -s "$CASE.actual" "$CASE.expected"; then
        pass "$file"
    else
        fail "$file (exit $status)"
        diff -u "$CASE.expected" "$CASE.actual" | head -n 20
        cat "$CASE.be" "$CASE.e" 2>/dev/null | tr -d '\r' | sed -n '1,20p'
    fi
    [ "$with_release" = 1 ] || return
    run_dg build "$file" --release -o "$CASE-rel$exe" >"$CASE.re" 2>&1 && "$CASE-rel$exe" >"$CASE.ro" 2>"$CASE.re"
    status=$?
    if [ "$status" -eq 0 ] && cmp -s "$CASE.o" "$CASE.ro" && same_messages "$CASE.e" "$CASE.re"; then
        pass "release==debug $file"
    else
        fail "release!=debug $file (exit $status)"
        diff -u "$CASE.o" "$CASE.ro" | head -n 20
        diff -u "$CASE.e" "$CASE.re" | head -n 20
    fi
    [ "${DG_TEST_SPLIT:-${CI:+1}}" = 1 ] || return
    run_dg build "$file" --release --incremental=300 -o "$CASE-inc$exe" >"$CASE.ie" 2>&1
    if ! grep -q 'ghi chú' "$CASE.ie" && "$CASE-inc$exe" >"$CASE.io" 2>"$CASE.ie" \
        && cmp -s "$CASE.o" "$CASE.io" && same_messages "$CASE.e" "$CASE.ie"; then
        pass "incremental==debug $file"
    else
        fail "incremental!=debug $file"
        diff -u "$CASE.o" "$CASE.io" | head -n 20
        head -n 20 "$CASE.ie"
    fi
}

t_ffi() {
    local project="$1" mode="${2:-}"
    (cd "$project" && run_dg run $mode) >"$CASE.o" 2>"$CASE.e"
    local status=$?
    tr -d '\r' <"$CASE.o" >"$CASE.actual"
    tr -d '\r' <"$project/expected.out" >"$CASE.expected"
    if [ "$status" -eq 0 ] && cmp -s "$CASE.actual" "$CASE.expected"; then
        pass "$project" $mode
    else
        fail "$project $mode (exit $status)"
        diff -u "$CASE.expected" "$CASE.actual" | head -n 20
        tr -d '\r' <"$CASE.e" | sed -n '1,20p'
    fi
}

t_ffi_modes() {
    t_ffi "$1"
    t_ffi "$1" --release
    t_ffi "$1" "--release --incremental=300"
}

t_panic() {
    local file="$1" expected
    expected="$(sed -n '1s/^# expect-panic: //p' "$file")"
    run_dg run "$file" >"$CASE.o" 2>"$CASE.e"
    local status=$?
    tr -d '\r' <"$CASE.e" >"$CASE.err"
    if fell_back "$CASE.err"; then
        fail "$file (bản debug lùi về backend C)"
    elif [ "$status" -ne 101 ] || ! grep -Fq "$expected" "$CASE.err"; then
        fail "$file (exit $status)"
        cat "$CASE.err"
    elif grep -E '^  (trong|gọi từ|tạo từ|đợi bởi) ' "$CASE.err" | grep -qvE '\([^()]+:[0-9]+\)$'; then
        fail "$file (backtrace thiếu số dòng)"
        cat "$CASE.err"
    elif ! grep -Eq '^  tại .+:[0-9]+:[0-9]+$' "$CASE.err"; then
        fail "$file (panic thiếu vị trí)"
        cat "$CASE.err"
    else
        pass "$file"
    fi
}

t_fail() {
    local file="$1" first second expected_line="" hint="" output
    { IFS= read -r first; IFS= read -r second; } <"$file"
    [[ "$first" == "# expect-error-line: "* ]] && expected_line="${first#\# expect-error-line: }"
    [[ "$second" == "# hint: "* ]] && hint="${second#\# hint: }"
    expected_line="${expected_line%$'\r'}" hint="${hint%$'\r'}"
    output="$(run_dg check "$file" 2>&1)"
    local status=$?
    local location="--> $file:$expected_line:"
    if [ "$status" -eq 0 ] || [ -z "$expected_line" ] || [[ "$output" != *"$location"* ]]; then
        fail "$file (exit $status)"
        head -n 20 <<<"$output"
    elif [ -n "$hint" ] && [[ "$output" != *"$hint"* ]]; then
        warn "$file (exit $status; location matched, hint absent)"
    else
        pass "$file"
    fi
}

t_verify() {
    local file="$1" wanted_status=1 args=()
    [[ "$file" == *.json.dg ]] && args=(--json)
    [[ "$file" == *proven* ]] && wanted_status=0
    run_dg verify "$file" --timeout 60000 "${args[@]}" >"$CASE.o" 2>"$CASE.e"
    local status=$?
    if grep -q "chưa có bộ giải cho máy" "$CASE.e"; then
        echo "SKIP $file (no solver for this machine)"
        return
    fi
    tr -d '\r' <"$CASE.o" | sed -E '/phản ví dụ:/d; s/(LỖI THẬT).*/\1/; /^ {12}"[a-z]+": "/d; /"panic": /d' >"$CASE.actual"
    tr -d '\r' <"${file%.dg}.out" >"$CASE.expected"
    if [ "$status" -eq "$wanted_status" ] && cmp -s "$CASE.actual" "$CASE.expected"; then
        pass "$file"
    else
        fail "$file (exit $status)"
        diff -u "$CASE.expected" "$CASE.actual" | head -n 20
        head -n 20 "$CASE.e"
    fi
}

t_test_cmd() {
    local file="$1" wanted_status=1
    run_dg test "$file" >"$CASE.o" 2>&1
    local status=$?
    tr -d '\r' <"$CASE.o" >"$CASE.out"
    tr -d '\r' <"${file%.dg}.expected" >"$CASE.expected"
    [[ "$file" == */pass.dg ]] && wanted_status=0
    if [ "$status" -eq "$wanted_status" ] && cmp -s "$CASE.out" "$CASE.expected"; then
        pass "$file"
    else
        fail "$file (exit $status)"
        diff -u "$CASE.expected" "$CASE.out" | head -n 20
    fi
}

t_fmt() {
    local file="$1" tmp="$CASE.dg" expected="${1%.in.dg}.out.dg" check_status=1
    cp "$file" "$tmp"
    run_dg fmt "$tmp" >"$CASE.o" 2>&1
    local status=$?
    tr -d '\r' <"$tmp" >"$CASE.actual"
    if [ "$status" -eq 0 ] && cmp -s "$CASE.actual" "$expected"; then
        run_dg fmt --check "$expected" >"$CASE.o" 2>&1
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
    if run_dg build --python tests/python/fast_sum.dg -o "$CASE.py/fast_sum.$pyext" >"$CASE.o" 2>&1 \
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
        if run_dg build --python --alloc-check $flag tests/python/leak.dg -o "$CASE.$mode/leak.$pyext" >"$CASE.o" 2>&1 \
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
    run_dg run --target js "$file" >"$CASE.o" 2>"$CASE.e"
    local status=$?
    tr -d '\r' <"$CASE.o" >"$CASE.actual"
    if grep -q "không chạy được trên đích JavaScript" "$CASE.e"; then
        echo "SKIP js $file (FFI)"
        return
    fi
    tr -d '\r' <"${file%.dg}.out" >"$CASE.expected"
    if [ "$status" -eq 0 ] && cmp -s "$CASE.actual" "$CASE.expected"; then
        pass "js $file"
    else
        fail "js $file (exit $status)"
        diff -u "$CASE.expected" "$CASE.actual" | head -n 20
    fi
}

t_js_panic() {
    local file="$1" want
    want="$(sed -n 's/^# expect-panic: *//p' "$file" | head -n 1 | tr -d '\r')"
    run_dg run --target js "$file" >"$CASE.o" 2>"$CASE.e"
    local status=$?
    if grep -q "không chạy được trên đích JavaScript" "$CASE.e"; then
        echo "SKIP js $file (FFI)"
    elif [ "$status" -eq 101 ] && grep -qF -- "$want" "$CASE.e"; then
        pass "js $file"
    else
        fail "js $file (exit $status, cần panic: $want)"
        head -n 20 "$CASE.e"
    fi
}

t_wasm() {
    local file="$1"
    tr -d '\r' <"${file%.dg}.out" >"$CASE.expected"
    run_dg build --target wasm32 "$file" -o "$CASE.wasm" >"$CASE.e" 2>&1 \
        && node --no-warnings tests/wasi.js "$CASE.wasm" >"$CASE.o" 2>"$CASE.e"
    local status=$?
    tr -d '\r' <"$CASE.o" >"$CASE.actual"
    if [ "$status" -eq 0 ] && cmp -s "$CASE.actual" "$CASE.expected"; then
        pass "wasm $file"
    else
        fail "wasm $file (exit $status)"
        diff -u "$CASE.expected" "$CASE.actual" | head -n 20
        head -n 20 "$CASE.e"
    fi
}

# tests/stdin: `X.in` is piped in (never the terminal); stdout must equal `X.out` on C, js and --release.
t_stdin() {
    local file="$1" mode="$2" input="${1%.dg}.in"
    tr -d '\r' <"${file%.dg}.out" >"$CASE.expected"
    : >"$CASE.o"
    case "$mode" in
        c) run_dg run "$file" <"$input" >"$CASE.o" 2>/dev/null ;;
        js) run_dg run --target js "$file" <"$input" >"$CASE.o" 2>/dev/null ;;
        release) run_dg build "$file" --release -o "$CASE-p$exe" >/dev/null 2>&1 \
            && "$CASE-p$exe" <"$input" >"$CASE.o" 2>/dev/null ;;
    esac
    local status=$?
    tr -d '\r' <"$CASE.o" >"$CASE.actual"
    if [ "$status" -eq 0 ] && cmp -s "$CASE.actual" "$CASE.expected"; then
        pass "stdin $mode $file"
    else
        fail "stdin $mode $file (exit $status)"
        diff -u "$CASE.expected" "$CASE.actual" | head -n 20
    fi
}

# --release (dg-opt) must print exactly what the debug build prints
while IFS= read -r file; do
    matches_filter "$file" && spawn t_run "$file" 1
done < <(grep -L '^import c ' examples/02_fizzbuzz.dg tests/run/*.dg)
while IFS= read -r file; do
    matches_filter "$file" && spawn t_run "$file" 0
done < <(grep -l '^import c ' tests/run/*.dg)
for project in tests/ffi/*/; do
    [ -d "$project" ] && matches_filter "$project" && spawn t_ffi_modes "$project"
done
t_build_verify() {
    local file="$1" wanted_status="$2" wanted="$3" mode="$4" dir="$CASE-bv" args=(--verify)
    mkdir -p "$dir/src"
    cp "$file" "$dir/src/main.dg"
    grep -q '^fn main' "$file" || printf '\nfn main():\n    print(1)\n' >>"$dir/src/main.dg"
    printf '[package]\nname = "bv"\n' >"$dir/dg.toml"
    [ "$mode" = manifest ] && { args=(); printf '\n[build]\nverify = true\n' >>"$dir/dg.toml"; }
    [ "$mode" = cross ] && args+=(--target js)
    (cd "$dir" && run_dg build "${args[@]}") >"$CASE.o" 2>"$CASE.e"
    local status=$? built=0
    if grep -q "chưa có bộ giải cho máy" "$CASE.e"; then
        echo "SKIP build --verify $file (no solver for this machine)"
        return
    fi
    grep -q "đã build:" "$CASE.e" && built=1
    if [ "$status" -eq "$wanted_status" ] && [ "$built" -ne "$status" ] && grep -qF -- "$wanted" "$CASE.e"; then
        pass "build --verify ($mode) $file"
    else
        fail "build --verify ($mode) $file (exit $status, cần $wanted_status và: $wanted)"
        head -n 30 "$CASE.e"
    fi
}
while IFS='|' read -r file status wanted mode; do
    matches_filter "$file" && spawn t_build_verify "$file" "$status" "$wanted" "$mode"
done <<'CASES'
tests/verify/module_proven.dg|0|hàm được chứng minh|flag
tests/verify/module_proven.dg|0|hàm được chứng minh|cross
tests/verify/conditional.dg|0|không có phản ví dụ nào được xác nhận nên vẫn build|flag
tests/verify/contracts_refuted.dg|1|không build:|flag
tests/verify/contracts_refuted.dg|1|không build:|manifest
tests/verify/contracts_refuted.dg|1|không build:|cross
examples/01_hello.dg|0|nên chưa có gì được chứng minh|manifest
CASES
for file in tests/panic/*.dg; do
    [ -e "$file" ] && matches_filter "$file" && spawn t_panic "$file"
done
for file in tests/fail/*.dg; do
    [ -e "$file" ] && matches_filter "$file" && spawn t_fail "$file"
done
for file in tests/test_cmd/*.dg; do
    [ -e "$file" ] && matches_filter "$file" && spawn t_test_cmd "$file"
done
for file in tests/verify/*.dg; do
    [ -e "$file" ] && matches_filter "$file" && spawn t_verify "$file"
done
for file in tests/fmt/*.in.dg; do
    [ -e "$file" ] && matches_filter "$file" && spawn t_fmt "$file"
done

pybin="${DG_PYTHON:-$(command -v python || command -v python3)}"
if [ -n "$pybin" ] && matches_filter "tests/python"; then
    spawn t_python "$pybin"
    spawn t_python_leak "$pybin"
elif [ -z "$pybin" ]; then
    spawn echo "SKIP tests/python (python not found)"
fi

if command -v node >/dev/null; then
    while IFS= read -r file; do
        matches_filter "$file" && spawn t_js "$file"
    done < <(grep -LE '^import (c |std\.thread)' examples/02_fizzbuzz.dg tests/run/*.dg)
    while IFS= read -r file; do
        matches_filter "$file" && spawn t_js_panic "$file"
    done < <(grep -LE '^import (c |std\.thread)|^# native-only: ' tests/panic/*.dg)
else
    spawn echo "SKIP --target js (node not found)"
fi

if [ "${DG_TEST_WASM:-0}" != 1 ]; then
    spawn echo "SKIP --target wasm32 (set DG_TEST_WASM=1)"
elif ! command -v node >/dev/null; then
    spawn echo "SKIP --target wasm32 (node not found)"
else
    while IFS= read -r file; do
        matches_filter "$file" || continue
        spawn t_wasm "$file"
    done < <(grep -LE '^import (c |std\.(thread|net|http|ws|process))|task\.catch_panic\(' examples/02_fizzbuzz.dg tests/run/*.dg)
fi

for file in tests/stdin/*.dg; do
    [ -e "$file" ] && matches_filter "$file" || continue
    for mode in c js release; do
        [ "$mode" = js ] && ! command -v node >/dev/null && continue
        spawn t_stdin "$file" "$mode"
    done
done

wait

cat "$work"/*.log
read -r pass_count warn_count fail_count < <(cat /dev/null "$work"/*.st | awk '{n[$1]++} END {print n["P"]+0, n["W"]+0, n["F"]+0}')
rm -rf "$work"

echo "SUMMARY pass=$pass_count warn=$warn_count fail=$fail_count"
if [ "$fail_count" -ne 0 ]; then
    exit 1
fi
exit 0
