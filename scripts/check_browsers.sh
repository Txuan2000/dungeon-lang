#!/usr/bin/env bash
set -euo pipefail

dg="$(cd "$(dirname "$1")" && pwd)/$(basename "$1")"
cd "$(dirname "$0")/../tests/browser"
work="$(mktemp -d)"
turn=""
host=""
cleanup() {
    [ -z "$turn" ] || kill "$turn" 2>/dev/null || true
    [ -z "$host" ] || sudo kill "$host" 2>/dev/null || true
    rm -rf "${work:?}"
}
trap cleanup EXIT

"$dg" build
program="$(find "$PWD/build" -type f -name browser | head -1)"

if [ "$(uname -s)" = Darwin ]; then
    "$program" host 127.0.0.1:8471 open -a Safari
    exit 0
fi

ip="$(hostname -I | awk '{print $1}')"
echo "$ip turn.test" | sudo tee -a /etc/hosts >/dev/null
openssl req -x509 -newkey ec -pkeyopt ec_paramgen_curve:prime256v1 -nodes -days 2 -subj /CN=turn.test \
    -addext subjectAltName=DNS:turn.test -keyout "$work/key.pem" -out "$work/cert.pem" 2>/dev/null
turnserver -n --verbose --no-cli --lt-cred-mech --realm=dungeon --user=ann:open-sesame --listening-ip="$ip" --relay-ip="$ip" \
    --cert="$work/cert.pem" --pkey="$work/key.pem" --log-file=stdout --pidfile="$work/pid" >"$work/turn.log" 2>&1 &
turn=$!
for _ in $(seq 50); do
    if (exec 3<>"/dev/tcp/$ip/5349") 2>/dev/null; then break; fi
    sleep 0.2
done

export TURN_HOST=turn.test TURN_CA="$work/cert.pem"
failed=0
"$program" host 127.0.0.1:8471 google-chrome --headless=new --no-sandbox --no-first-run --autoplay-policy=no-user-gesture-required "--user-data-dir=$work/chrome" || failed=1
mkdir "$work/firefox"
printf 'user_pref("media.autoplay.default", 0);\nuser_pref("media.autoplay.blocking_policy", 0);\n' >"$work/firefox/user.js"
"$program" host 127.0.0.1:8472 firefox --headless --no-remote --profile "$work/firefox" || failed=1
if [ "$failed" = 1 ]; then
    tail -150 "$work/turn.log"
    exit 1
fi

sudo ip netns add dg-a
sudo ip netns add dg-b
sudo ip link add dg-va netns dg-a type veth peer name dg-vb netns dg-b
for side in a:1 b:2; do
    ns="dg-${side%%:*}"
    sudo ip -n "$ns" addr add "fd00:d6::${side##*:}/64" dev "dg-v${side%%:*}" nodad
    sudo ip -n "$ns" link set lo up
    sudo ip -n "$ns" link set "dg-v${side%%:*}" up
done
unset TURN_HOST TURN_CA
sudo ip netns exec dg-a "$program" host '[fd00:d6::1]:8473' &
host=$!
sleep 2
sudo ip netns exec dg-b "$program" dial 'http://[fd00:d6::1]:8473/answer/direct' ipv6
