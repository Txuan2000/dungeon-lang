#!/usr/bin/env bash
set -eu
dg="$1"
out="$(mktemp -d)"
trap 'rm -rf "$out"' EXIT
for source in tests/run/01_arithmetic.dg tests/run/std_process_timeout.dg tests/run/a61_http_drain.dg tests/run/c12_busy_loop_timers.dg; do
    for target in linux-x64 linux-x64-gnu linux-arm64 macos-x64 macos-arm64; do
        notes="$("$dg" build --target "$target" "$source" -o "$out/program" 2>&1 >/dev/null)"
        case "$notes" in *"ghi chú"*) echo "FAIL $target $source: $notes"; exit 1 ;; esac
        echo "ok default debug $target $source"
    done
done
for target in linux-x64 linux-arm64-gnu macos-arm64; do
    "$dg" build --backend c --target "$target" tests/run/c12_busy_loop_timers.dg -o "$out/program" >/dev/null
    echo "ok C backend $target"
done
for project in 13_import_cpp 14_import_cpp_edges; do
    "$dg" build --target linux-arm64 "tests/ffi/$project/src/main.dg" -o "$out/program" >/dev/null
    echo "ok C++ headers linux-arm64 $project"
done
"$dg" build --target linux-arm64-gnu examples/16_graphics.dg -o "$out/program" >/dev/null
echo "ok window linux-arm64-gnu"
"$dg" build --release --python --target windows-arm64 tests/python/leak.dg -o "$out/module" >/dev/null
if grep -qa 'longjmp' "$out/module"; then
    echo "FAIL windows-arm64: a panic would unwind through LLVM frames, which have no unwind tables"
    exit 1
fi
echo "ok windows-arm64 panics without unwinding"
