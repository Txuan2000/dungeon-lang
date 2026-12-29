#!/usr/bin/env bash
set -euo pipefail
cd "$(dirname "$0")/.."
version="${1:-$(npm view @dungeon2k/dng version)}"
work=$(mktemp -d)
trap 'rm -rf "${work:?}"' EXIT

for package in dng dng-linux-x64 dng-win32-x64; do
    url="https://registry.npmjs.org/@dungeon2k/$package/-/$package-$version.tgz"
    for attempt in $(seq 60); do
        curl -fsSIo /dev/null "$url" && break
        [ "$attempt" -lt 60 ] || { echo "FAIL npm does not serve $url"; exit 1; }
        sleep 20
    done
done

runs() {
    local dg=$1 mode name
    [[ "$("$dg" --version)" == "dg $version "* ]] || { echo "FAIL $dg is not $version"; exit 1; }
    for name in a60_http_server b94_contracts; do
        for mode in "" --release; do
            "$dg" run $mode "tests/run/$name.dg" | tr -d '\r' | diff - "tests/run/$name.out"
        done
    done
    echo "PASS $2"
}

npm install --prefer-online --prefix "$work/npm" "@dungeon2k/dng@$version"
runs "$work/npm/node_modules/.bin/dg" "npm install"

if [ "$(uname -s)" = Linux ]; then
    DG_VERSION=$version DG_INSTALL_DIR=$work/script sh scripts/install.sh
    runs "$work/script/dg" "install.sh"
    DG_VERSION=0.1.4 DG_INSTALL_DIR=$work/old sh scripts/install.sh
    "$work/old/dg" self-update
    runs "$work/old/dg" "self-update from 0.1.4"
fi
