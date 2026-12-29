#!/usr/bin/env bash
set -eu
cd "$(dirname "$0")/.."
dg="$1"
out="$(mktemp -d)"
trap 'rm -rf "$out"' EXIT
zig="$("$dg" toolchain install)"
export ZIG_GLOBAL_CACHE_DIR="$out/zig" ZIG_LOCAL_CACHE_DIR="$out/zig"
flags=$(sed -n '/^fn build(/,/^}/p' crates/dg-cgen/tests/run.rs | grep -oE '"-(std=|W|f(no-strict|wrapv))[^"]*"' | tr -d '"')
case "$flags" in *-Wextra*-Werror*) ;; *) echo "FAIL cannot read the warning flags from crates/dg-cgen/tests/run.rs"; exit 1 ;; esac
for target in windows-x64:x86_64-windows-gnu linux-x64:x86_64-linux-musl linux-x64-gnu:x86_64-linux-gnu macos-arm64:aarch64-macos; do
    for source in tests/run/std_process_timeout.dg tests/run/a61_http_drain.dg; do
        "$dg" emit-c --target "${target%%:*}" "$source" >"$out/program.c"
        "$zig" cc -target "${target#*:}" $flags -O0 -Wno-unused-command-line-argument -fno-sanitize=all -emit-llvm -c "$out/program.c" -o "$out/program.bc"
        echo "ok ${target%%:*} $source"
    done
done
