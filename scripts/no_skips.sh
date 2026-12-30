#!/usr/bin/env bash
set -uo pipefail
[ "$#" -ge 2 ] || { echo "usage: $0 <ci-name> <command> [args]" >&2; exit 2; }
. "$(dirname "$0")/skips.sh"
name="$1"
shift
log="$(mktemp)"
trap 'rm -f "$log"' EXIT
"$@" 2>&1 | tee "$log"
code=${PIPESTATUS[0]}
unexpected="$(skip_lines "$log" | open_skips "$name")"
if [ -n "$unexpected" ]; then
    echo "::error::$name skipped tests that must run here; run them, or allow the skip in scripts/skips.sh with its reason"
    printf '%s\n' "$unexpected"
    [ "$code" != 0 ] || code=1
fi
exit "$code"
