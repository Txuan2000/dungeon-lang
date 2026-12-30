#!/usr/bin/env bash
set -euo pipefail
cd "$(dirname "$0")/.."

if ! grep -q 'dg toolchain install' .github/actions/setup/action.yml; then
    echo "FAIL .github/actions/setup must install zig when the cache is empty"
    exit 1
fi

missing=$(awk '
    function report() { if (runs && !ready) print file ": " job }
    FNR == 1 || /^  [a-z0-9-]+:$/ { report(); job = $1; runs = ready = 0; file = FILENAME }
    /target\/debug\/dg|scripts\/ci_test\.sh/ { runs = 1 }
    /actions\/setup$|dg toolchain install/ { ready = 1 }
    END { report() }
' .github/workflows/*.yml)

if [ -n "$missing" ]; then
    echo "FAIL these jobs run dg without the setup action or 'dg toolchain install':"
    echo "$missing"
    exit 1
fi
echo "every CI job that runs dg has zig installed"

if grep -q 'ai\.test\.js' .github/workflows/vscode.yml && ! grep -q 'npm install --global @dungeon2k/dng' .github/workflows/vscode.yml; then
    echo "FAIL the extension tests start dg: .github/workflows/vscode.yml must install it"
    exit 1
fi
for copy in README.md:npm/dg/README.md LICENSE:editors/vscode/LICENSE; do
    if ! cmp <(tr -d '\r' <"${copy%%:*}") <(tr -d '\r' <"${copy#*:}"); then
        echo "FAIL ${copy%%:*} and ${copy#*:} must stay the same: copy the first over the second"
        exit 1
    fi
done
echo "the published copies match and the extension tests have dg"

without_headers=$(grep -lE 'for (f|file) in .*tests/panic/\*\.dg; do' scripts/check_*.sh | xargs grep -LE '"-I\$\(dirname "\$(f|file)"\)"' || true)
if [ -n "$without_headers" ]; then
    echo "FAIL these compile tests/panic without the folder of its C headers (-I):"
    echo "$without_headers"
    exit 1
fi
echo "scripts that compile the panic tests find their C headers"

timed='a56_net_concurrent|a58_net_bytes|a58_net_full_duplex|a58_net_timeout|a60_http_server|a62_ws_server|b88_tasks_left_at_exit|c13_tasks_outlive_main'
guessing=$(grep -lE 'import std\.(net|http|ws|fetch)' tests/run/*.dg | grep -vE "/($timed)\.dg$" |
    xargs grep -nE 'sleep_ms\(([2-9]|[0-9]{2,})\)' || true)
if [ -n "$guessing" ]; then
    echo "FAIL these network tests guess how long the other side takes; wait for an event instead:"
    echo "$guessing"
    exit 1
fi
echo "network tests wait for events, not for time"

if grep -nE -- '- *[a-z0-9_]+ *<=? *[0-9]{1,4}\)' "${RUN_TESTS:-tests/run}"/*.dg | grep -E '_ms\(\)|[a-z]*[0-9] - [a-z]*[0-9] <'; then
    echo "FAIL a busy CI machine can stand still for seconds: wait for an event, or allow at least 10000 ms"
    exit 1
fi
echo "no test needs a fast machine"

if grep -rnF '"-ex"' crates/dg/tests; then
    echo "FAIL pass gdb its commands with -x FILE: the gdb wrapper on GitHub's Windows machines splits -ex at spaces"
    exit 1
fi
echo "gdb commands go through a file"

newer='os\.(ptsname|grantpt|unlockpt|posix_openpt|process_cpu_count|timerfd_create)|glob\.translate|copy\.replace|Path\.from_uri|PythonFinalizationError|warnings\.deprecated'
if grep -rnE --include='*.py' "$newer" scripts tests; then
    echo "FAIL Linux on GitHub runs Python 3.12, which does not have these"
    exit 1
fi
echo "scripts use only what Python 3.12 has"

if grep -nE 'cmp -s "\$work/o" <\(tr -d' scripts/*.sh | grep -v '^scripts/check_ci_setup.sh'; then
    echo "FAIL drop carriage returns on both sides: a program may print them itself"
    exit 1
fi
echo "expected output is compared the same way on both sides"

deep=$(awk '
    FNR == 1 { arms = 0 }
    /^ *"[^"]*" => / { if (++arms == 100) print FILENAME ":" FNR }
    !/^ *"[^"]*" => / { arms = 0 }
' "${STD_DIR:-crates/dg-front/std}"/*.dg)
if [ -n "$deep" ]; then
    echo "FAIL a match nests once per arm and overflows a 2 MB stack; look the text up in a list instead:"
    echo "$deep"
    exit 1
fi
echo "no std match is deep enough to overflow a small stack"

if grep -rnE '<std>/[a-z0-9_]+\.dg:[0-9]+' crates/*/tests tests --include=*.rs --include=*.out --include=*.dg; then
    echo "FAIL a line number inside std changes with every edit there; look it up in the std source instead"
    exit 1
fi
echo "no test pins a line number inside std"

if grep -nE '\(tại .*\.dg:[0-9]+' "${EXPECTED_DIR:-tests/run}"/*.out; then
    echo "FAIL the file name in a panic depends on how the program was built; print only the text before \" (tại \""
    exit 1
fi
echo "no expected output holds the path of a test"

if grep -nE 'cmp -s "\$CASE\.e" ' "${RUN_ALL:-tests/run_all.sh}"; then
    echo "FAIL debug and release print different backtraces: compare their stderr with same_messages"
    exit 1
fi
echo "messages of two builds are compared without their backtraces"

runtime="${RUNTIME_H:-crates/dg-cgen/runtime/dg_rt.h}"
if ! grep -A1 '^static void dg_task_cancel_on_panic(void) {' "$runtime" | tail -n 1 | grep -qE '^ *if \(!dg_x\.on\) return;'; then
    echo "FAIL a panic on a worker thread must leave before it reads the executor's variables: that read is a data race"
    exit 1
fi
echo "a worker thread's panic does not touch the executor"

if grep -n 'getContext("2d")' "${BROWSER_PAGE:-tests/browser/src/page.html}"; then
    echo "FAIL Safari on GitHub sends no frames from a canvas drawn by the GPU; ask for { willReadFrequently: true }"
    exit 1
fi
echo "the browser page draws where Safari can capture it"

if ! PYTHONIOENCODING=cp1252 python3 - <<'PY'
import sys

sys.path.insert(0, "scripts")
import fuzz_backends

fuzz_backends.one_program = lambda options, seed, work: ("rejected", ["lỗi: tên đã bị move 日本"], "x.dg")
sys.argv = ["fuzz_backends.py", "dg", "--count", "1"]
fuzz_backends.main()
PY
then
    echo "FAIL fuzz_backends.py must print any text on GitHub's Windows machines"
    exit 1
fi

unguarded=$(grep -nE 'cargo test|run_all\.sh|check_(asan|asan_tls|tsan|qemu|browsers)\.sh' "${CI_YML:-.github/workflows/ci.yml}" .github/workflows/platforms.yml | grep -v 'no_skips\.sh' || true)
if [ -n "$unguarded" ]; then
    echo "$unguarded"
    echo "FAIL run these through scripts/no_skips.sh: a test that skips itself must turn the job red"
    exit 1
fi
if grep -nE 'continue-on-error' .github/workflows/ci.yml | grep -vE '^[0-9]+: {8}continue-on-error: true$'; then
    echo "FAIL a job that may fail without turning CI red checks nothing"
    exit 1
fi
if grep -nE '^ +! ' .github/workflows/*.yml; then
    echo "FAIL a line that starts with ! never stops a workflow step"
    exit 1
fi
echo "CI cannot stay green when a test skips itself or a job fails"

unready=$(awk '
    FNR == 1 || /^  [a-z][a-z0-9_-]*:$/ { ready = 0 }
    /apt-get update/ { ready = 1 }
    /apt-get install/ && !/install -y "?\.\// && !ready { print FILENAME ":" FNR ": " $0 }
' .github/workflows/*.yml)
if [ -n "$unready" ]; then
    echo "$unready"
    echo "FAIL apt-get install without apt-get update in the same job: an old package list names files that are gone"
    exit 1
fi
echo "every job refreshes the package list before it installs"
