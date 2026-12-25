#!/usr/bin/env bash
set -eu
dg="$1"
out="$(mktemp -d)"
trap 'rm -rf "$out"' EXIT
for source in tests/run/01_arithmetic.dg tests/run/std_process_timeout.dg tests/run/a61_http_drain.dg; do
    for target in linux-x64 linux-arm64-gnu macos-arm64; do
        "$dg" build --backend c --target "$target" "$source" -o "$out/program" >/dev/null
        echo "ok $target $source"
    done
    for target in linux-x64 linux-arm64 macos-x64 macos-arm64; do
        notes="$("$dg" build --target "$target" "$source" -o "$out/program" 2>&1 >/dev/null)"
        case "$notes" in *"ghi chú"*) echo "FAIL $target $source: $notes"; exit 1 ;; esac
        echo "ok default debug $target $source"
    done
done
