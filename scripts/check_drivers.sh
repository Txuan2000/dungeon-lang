#!/usr/bin/env bash
set -u
dg="${1:?usage: check_drivers.sh <dg>}"
cd "$(dirname "$0")/.." || exit 2
failed=0
total=0
for f in tests/fuzz/*.dg tests/proofs/*.dg bench/*.dg; do
    [ -e "$f" ] || continue
    total=$((total + 1))
    "$dg" check "$f" || failed=$((failed + 1))
done
echo "drivers: $total checked, $failed failed"
[ "$total" -gt 0 ] && [ "$failed" = 0 ]
