#!/usr/bin/env bash
set -euo pipefail
dg="$(cd "$(dirname "$1")" && pwd)"
cd "$(dirname "$0")/../editors/vscode"
PATH="$dg:$PATH" node --test --test-timeout=30000 --test-reporter=dot server.test.js ai.test.js
