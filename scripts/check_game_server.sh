#!/usr/bin/env bash
set -u
dg="$(cd "$(dirname "$1")" && pwd)/$(basename "$1")"
bots="${2:-1000}"; seconds="${3:-60}"; late_limit="${4:-10}"
cd "$(dirname "$0")/../examples/game_server" || exit 1
work="$(mktemp -d)"
server=""
trap '[ -z "$server" ] || kill -9 "$server" 2>/dev/null; rm -rf "$work"' EXIT
ulimit -n 8192 2>/dev/null || true
failed=0
check() { if [ "$1" = 1 ]; then echo "PASS $2"; else echo "FAIL $2"; failed=1; fi; }
number() { sed -nE "s/.*\"$2\": ?([0-9]+).*/\1/p" <<<"$1"; }

"$dg" build --release -o "$work/server" || exit 1
"$dg" build --release bots.dg -o "$work/bots" || exit 1
"$work/server" > "$work/server.log" 2>&1 &
server=$!
for _ in $(seq 50); do grep -q 'http://' "$work/server.log" && break; sleep 0.1; done
grep -q 'http://' "$work/server.log" || { cat "$work/server.log"; exit 1; }

"$work/bots" "$bots" "$seconds" | tee "$work/bots.log"
busy="$(grep 'lúc đông nhất' "$work/bots.log")"
quiet="$(grep 'sau khi bot rời' "$work/bots.log")"
late="$(number "$busy" late_ms_p99)"
check "$([ "$(number "$busy" players)" = "$bots" ] && echo 1)" "đủ $bots người chơi lúc đông nhất"
check "$([ -n "$late" ] && [ "$late" -le "$late_limit" ] && echo 1)" "nhịp trễ p99 ${late:-?} ms (giới hạn $late_limit ms)"
check "$(grep -q 'rớt 0,' "$work/bots.log" && echo 1)" "không bot nào bị rớt"
check "$([ "$(number "$quiet" players)" = 0 ] && echo 1)" "phòng trống sau khi bot rời"
[ ! -r "/proc/$server/status" ] || grep -E 'VmHWM|VmRSS' "/proc/$server/status"

case "$(uname -s)" in
MINGW*|MSYS*) echo "SKIP tắt êm (Git Bash không gửi được Ctrl+C)" ;;
*)
    kill -TERM "$server"
    wait "$server"
    status=$?
    server=""
    check "$([ "$status" = 0 ] && grep -q 'dừng:' "$work/server.log" && echo 1)" "tắt êm khi nhận SIGTERM (mã thoát $status)"
    ;;
esac
exit "$failed"
