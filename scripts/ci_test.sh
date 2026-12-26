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

code=0
case "${1:-}" in
crates)
    cargo test --workspace --exclude dg --no-fail-fast || code=1
    cargo test -p dg --bins --no-fail-fast || code=1
    ;;
dg | compilers)
    read -ra tests <<<"$(dg_tests "$1")"
    cargo test -p dg --no-fail-fast "${tests[@]}" || code=1
    ;;
run-all)
    export DG_TEST_TIMEOUT=300
    cargo build -p dg && bash tests/run_all.sh target/debug/dg || code=1
    bash scripts/check_terminal.sh target/debug/dg || code=1
    ;;
list) echo "dg: $(dg_tests dg)"$'\n'"compilers: $(dg_tests compilers)" ;;
*)
    echo "usage: $0 crates|dg|compilers|run-all|list" >&2
    exit 2
    ;;
esac
exit "$code"
