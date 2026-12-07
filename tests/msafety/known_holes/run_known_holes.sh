#!/usr/bin/env bash
# Not part of run_all.sh. Runs every known-hole program and prints what it does today, to read by eye:
# a hole is FIXED when `check` rejects it (or the output matches the "Expected" comment in the file).
dng="${1:-target/debug/dng}"
for f in "$(dirname "$0")"/*.dng; do
    echo "=== $f"
    "$dng" run "$f" 2>&1 | head -n 8
    echo "exit=${PIPESTATUS[0]}"
done
