#!/usr/bin/env bash
set -uo pipefail
[ "$#" -ge 1 ] || { echo "usage: $0 <dg-binary> [proof-name-filter]" >&2; exit 2; }
root="$(cd "$(dirname "$0")/.." && pwd)"
dg="$1"; filter="${2:-}"
case "$dg" in /*) ;; *) dg="$PWD/$dg" ;; esac
kept="$HOME/.dg/toolchain/cbmc/bin/cbmc"
[ -x "$kept" ] || [ -x "$kept.exe" ] || kept=cbmc
cbmc="${DG_CBMC:-$kept}"
[ "${2:-}" != --available ] || { command -v "$cbmc" >/dev/null; exit; }
command -v "$cbmc" >/dev/null || { echo "cbmc not found (set DG_CBMC, or put it in ~/.dg/toolchain/cbmc/bin)" >&2; exit 2; }
zig="$(ls "$HOME"/.dg/toolchain/zig-*/zig "$HOME"/.dg/toolchain/zig-*/zig.exe 2>/dev/null | head -1)"
[ -n "$zig" ] || { echo "zig not found: run dg toolchain install" >&2; exit 2; }

work="$(mktemp -d)"
trap 'rm -rf "$work"' EXIT
for program in containers shared tasks; do
    "$dg" emit-c "$root/tests/proofs/$program.dg" > "$work/program-$program.c" || exit 1
done
program_of() { case "$1" in shared) echo program-shared ;; tasks | net) echo program-tasks ;; *) echo program-containers ;; esac }

flags=(--arch x86_64 --os linux --drop-unused-functions --sat-solver cadical --slice-formula
    --bounds-check --pointer-check --pointer-overflow-check --pointer-primitive-check
    --signed-overflow-check --undefined-shift-check --div-by-zero-check
    --memory-leak-check --unwinding-assertions)

native() { if command -v cygpath >/dev/null; then cygpath -m "$1"; else echo "$1"; fi; }

prove() {
    local file=$1 name=$2 start=$SECONDS log="$work/$1-$2.log" unwind=12
    [[ "$name" =~ _u([0-9]+)$ ]] && unwind="${BASH_REMATCH[1]}"
    local memory=()
    case "$file" in *-shared | *-tasks | *-net) memory=(--no-malloc-may-fail) ;; esac
    local fixed_messages=()
    case "$name" in proof_net_address_* | proof_net_send_range_*) fixed_messages=(--unwindset dg_utf8_valid.1:64) ;; esac
    timeout "${PROOF_TIMEOUT:-600}" "$cbmc" "$(native "$work/$file.i")" --function "$name" --unwind "$unwind" "${flags[@]}" "${memory[@]}" "${fixed_messages[@]}" > "$log" 2>&1
    local code=$?
    if [ "$code" = 0 ]; then
        echo "PROVED $name ($((SECONDS - start))s)"
    else
        echo "FAIL   $name ($((SECONDS - start))s, exit $code)"
        grep -iE ': FAILURE|error' "$log" | head -6 | sed 's/^/         /'
        return 1
    fi
}

compile() {
    local program=$1 file=$2
    "$zig" cc -E -P -target x86_64-linux-musl -std=c11 -DPROGRAM="\"$program.c\"" -I "$(native "$work")" \
        "$(native "$root/tests/proofs/$file.c")" -o "$(native "$work/$program-$file.i")" || exit 1
    sed -i -E 's/^(static _Noreturn [^{]*)\bdg_panic_(at|cstr_at|cstr|index|boundary)\(([^)]*\) \{)/\1printing_panic_\2(\3/
        0,/^static inline uint64_t dg_hash_int\(uint64_t x\) \{$/s//static inline uint64_t real_hash_int(uint64_t x) {/' "$work/$program-$file.i"
}

must_fail() {
    local name=$1 edit=$2 number=$3 file program
    file="$(basename "$(grep -lE "\b$name\(void\)" "$root"/tests/proofs/*.c)" .c)"
    program="$(program_of "$file")"
    sed -E "$edit" "$work/$program.c" > "$work/broken$number.c"
    compile "broken$number" "$file"
    if cmp -s "$work/$program-$file.i" "$work/broken$number-$file.i"; then
        echo "FAIL   $name: the edit in broken.txt no longer changes the runtime"
        return 1
    fi
    if [[ "$(prove "broken$number-$file" "$name")" == *"exit 10)"* ]]; then
        echo "CAUGHT $name"
    else
        echo "FAIL   $name still holds on a broken runtime"
        return 1
    fi
}

throttle() {
    while [ "$(jobs -rp | wc -l)" -ge "$1" ]; do wait -n; done
}
jobs_max="${PROOF_JOBS:-$(getconf _NPROCESSORS_ONLN 2>/dev/null || echo 4)}"
for source in "$root"/tests/proofs/*.c; do
    file="$(basename "$source" .c)"
    program="$(program_of "$file")"
    compile "$program" "$file"
    for name in $(grep -oE '\bproof_[a-z0-9_]+\(void\) *\{' "$work/$program-$file.i" | sed 's/(.*//' | sort -u); do
        [[ "$name" == *"$filter"* ]] || continue
        { prove "$program-$file" "$name" || touch "$work/failed-$name"; } &
        throttle "$jobs_max"
    done
done
number=0
while IFS=$'\t' read -r name edit; do
    number=$((number + 1))
    [[ "$name" == *"$filter"* ]] || continue
    { must_fail "$name" "$edit" "$number" || touch "$work/failed-broken-$name"; } &
    throttle "$jobs_max"
done < "$root/tests/proofs/broken.txt"
wait
failed="$(find "$work" -name 'failed-*' | wc -l)"
if [ "$failed" != 0 ]; then
    echo "$failed checks failed"
    exit 1
fi
echo "all proofs hold, and every broken runtime was caught"
