#!/usr/bin/env bash
set -euo pipefail
cd "$(dirname "$0")/.."

if ! grep -q 'dg toolchain install' .github/actions/setup/action.yml; then
    echo "FAIL .github/actions/setup must install zig when the cache is empty"
    exit 1
fi

missing=$(awk '
    function report() { if (runs && !ready) print file ": " job }
    FNR == 1 || /^  [a-z0-9-]+:$/ { report(); job = $1; runs = ready = 0; file = FILENAME }
    /target\/debug\/dg|scripts\/ci_test\.sh/ { runs = 1 }
    /actions\/setup$|dg toolchain install/ { ready = 1 }
    END { report() }
' .github/workflows/*.yml)

if [ -n "$missing" ]; then
    echo "FAIL these jobs run dg without the setup action or 'dg toolchain install':"
    echo "$missing"
    exit 1
fi
echo "every CI job that runs dg has zig installed"
