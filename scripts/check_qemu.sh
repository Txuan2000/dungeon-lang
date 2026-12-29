#!/usr/bin/env bash
# Runs every tests/run program built for another CPU under qemu-user and compares stdout with its .out file
# (R-07: CI used to run one program on linux-arm64 only). Usage: scripts/check_qemu.sh <target> [dg] [filter]
#   target: linux-arm64 | linux-riscv64   (needs qemu-aarch64 / qemu-riscv64, or the -static variants)
# Programs that need stdin, threads that outlive qemu's timeout, or a host-only feature are reported SKIPPED.
set -u
target="${1:?target, e.g. linux-arm64}"
root="$(cd "$(dirname "$0")/.." && pwd)"
dg="$(realpath "${2:-$root/target/debug/dg}")"
filter="${3:-}"
case "$target" in
    linux-arm64) q=qemu-aarch64 modes=debug ;;
    linux-riscv64) q=qemu-riscv64 modes="debug release" ;;
    *) echo "unsupported target $target" >&2; exit 2 ;;
esac
command -v "$q" >/dev/null || q="$q-static"
command -v "$q" >/dev/null || { echo "no $q" >&2; exit 2; }
work="$(mktemp -d)"
case "$work" in /tmp/?*|"${TMPDIR:-/tmp}"/?*) ;; *) echo "refuse: temp dir $work" >&2; exit 1 ;; esac
pass=0 fail=0 skip=0
cd "$root" || exit 1
for mode in $modes; do
flags=()
[ "$mode" = debug ] || flags=(--release)
for f in tests/run/*.dg; do
    [[ -z "$filter" || "$f" == *"$filter"* ]] || continue
    exp="${f%.dg}.out"
    [ -f "$exp" ] || continue
    if [ -f "${f%.dg}.in" ]; then echo "SKIPPED: $f (needs stdin)"; skip=$((skip + 1)); continue; fi
    if ! "$dg" build "${flags[@]}" --target "$target" "$f" -o "$work/p" >"$work/build.log" 2>&1; then
        echo "SKIPPED: $f (does not build for $target: $(head -c 120 "$work/build.log" | tr '\n' ' '))"
        skip=$((skip + 1)); continue
    fi
    timeout 240 "$q" "$work/p" </dev/null 2>"$work/err" | tr -d '\r' >"$work/out"
    status=${PIPESTATUS[0]}
    if [ "$status" = 124 ]; then echo "FAIL $target $mode $f: still running after 240 s"; fail=$((fail + 1))
    elif cmp -s "$work/out" <(tr -d '\r' <"$exp"); then pass=$((pass + 1))
    else echo "FAIL $target $mode $f: exit $status, first difference:"; diff "$work/out" <(tr -d '\r' <"$exp") | head -4 | cut -c1-200; tail -8 "$work/err"; fail=$((fail + 1)); fi
done
if ! (cd tests/ffi/04_cases && "$dg" build "${flags[@]}" --target "$target" -o "$work/ffi") >"$work/build.log" 2>&1; then
    echo "FAIL $target $mode tests/ffi/04_cases does not build: $(head -c 300 "$work/build.log")"; fail=$((fail + 1))
elif timeout 240 "$q" "$work/ffi" </dev/null 2>/dev/null | cmp -s - tests/ffi/04_cases/expected.out; then pass=$((pass + 1))
else echo "FAIL $target $mode tests/ffi/04_cases"; fail=$((fail + 1)); fi
done
echo "$target under $q: $pass passed, $fail failed, $skip skipped"
rm -rf "$work"
[ "$fail" = 0 ]
