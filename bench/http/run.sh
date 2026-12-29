#!/usr/bin/env bash
set -euo pipefail
cd "$(dirname "$0")/../.."
dg="${1:-target/debug/dg}"
[ -x "$dg" ] || dg="$dg.exe"
ms="${MS:-3000}"
rounds="${ROUNDS:-3}"
cores=$(getconf _NPROCESSORS_ONLN)
out=build/bench-http
mkdir -p "$out"
for name in server load; do
    "$dg" build --release "bench/http/$name.dg" -o "$out/$name.exe" >/dev/null
done

server=
trap '[ -z "$server" ] || kill "$server" 2>/dev/null || true' EXIT

best() {
    local top=0 got
    for _ in $(seq "$rounds"); do
        got=$("$out/load.exe" "$@" | tr -d '\r')
        [ "$got" -gt "$top" ] && top=$got
    done
    echo "$top"
}

echo "$(uname -s) $(uname -m), $cores cores shared by server and client, best of $rounds, requests/s"
echo
echo "| server threads | 72 kept connections | a new connection per request |"
echo "|---:|---:|---:|"
port=18200
for threads in ${THREADS:-1 2 4}; do
    port=$((port + 1))
    "$out/server.exe" "$threads" "127.0.0.1:$port" &
    server=$!
    until (exec 3<>"/dev/tcp/127.0.0.1/$port") 2>/dev/null; do kill -0 "$server"; sleep 0.1; done
    kept=$(best "127.0.0.1:$port" keep 6 12 "$ms")
    fresh=$("$out/load.exe" "127.0.0.1:$port" fresh 2 8 1000 | tr -d '\r')
    [ "$kept" -gt 0 ] && [ "$fresh" -gt 0 ]
    echo "| $threads | $kept | $fresh |"
    kill "$server"
    wait "$server" 2>/dev/null || true
    server=
done
