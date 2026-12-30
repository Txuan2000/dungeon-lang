#!/usr/bin/env bash
set -uo pipefail
cd "$(dirname "$0")/.."

compilers=" c_deps_cases clif_checks clif_diff clif_features clif_ops llvm_diff "

dg_tests() {
    local want=$1 found=() f name
    for f in crates/dg/tests/*.rs; do
        name=$(basename "$f" .rs)
        case "$compilers" in
        *" $name "*) [ "$want" = compilers ] && found+=(--test "$name") ;;
        *) [ "$want" = dg ] && found+=(--test "$name") ;;
        esac
    done
    echo "${found[@]}"
}

checked() { bash scripts/no_skips.sh "ci-${RUNNER_OS:-$(uname -s)}-${RUNNER_ARCH:-$(uname -m)}-$part" "$@"; }

code=0
part="${1:-}"
case "$part" in
crates)
    checked cargo test --workspace --exclude dg --no-fail-fast -- --show-output || code=1
    checked cargo test -p dg --bins --no-fail-fast -- --show-output || code=1
    ;;
dg | compilers)
    read -ra tests <<<"$(dg_tests "$1")"
    checked cargo test -p dg --no-fail-fast "${tests[@]}" -- --show-output || code=1
    ;;
run-all)
    export DG_TEST_TIMEOUT=300
    cargo build -p dg && checked bash tests/run_all.sh target/debug/dg || code=1
    checked bash scripts/check_terminal.sh target/debug/dg || code=1
    ;;
list) echo "dg: $(dg_tests dg)"$'\n'"compilers: $(dg_tests compilers)" ;;
*)
    echo "usage: $0 crates|dg|compilers|run-all|list" >&2
    exit 2
    ;;
esac
exit "$code"
