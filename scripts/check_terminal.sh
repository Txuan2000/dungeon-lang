#!/usr/bin/env bash
set -u
cd "$(dirname "$0")/.." || exit 1
dg="$1"
[ -x "$dg.exe" ] && dg="$dg.exe"
case "$dg" in /*) ;; *) dg="$PWD/$dg" ;; esac
python=python3
python3 -c '' 2>/dev/null || python=python
"$python" scripts/test_terminal.py "$dg" || exit 1
if command -v node >/dev/null; then "$python" scripts/test_terminal.py "$dg" js; else echo "SKIP js (needs node)"; fi
