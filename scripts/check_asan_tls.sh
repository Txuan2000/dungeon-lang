#!/usr/bin/env bash
set -euo pipefail
[ "$#" = 1 ] || { echo "usage: $0 <dg-binary>" >&2; exit 2; }
[ "$(uname -s)" = Linux ] || { echo "SKIPPED: ASan needs Linux"; exit 0; }
repo_root="$(cd "$(dirname "$0")/.." && pwd)"
dg="$(realpath "$1")"
built="${CARGO_TARGET_DIR:-$repo_root/target}/tmp"
"$dg" build "$repo_root/tests/ffi/07_sqlite/src/main.dg" -o "${TMPDIR:-/tmp}/dg-sqlite-fetch" >/dev/null
rm -f "${TMPDIR:-/tmp}/dg-sqlite-fetch"
[ -f "$built/net_tls_server/cert.pem" ] && [ -f "$built/net_tls_mutual/ca.pem" ] || { echo "run first: cargo test -p dg --test net_tls -- server_side a_server_can" >&2; exit 1; }
header="$(find "$HOME/.dg/cache/src" -path '*/include/mbedtls/ssl.h' | head -1)"
library="${header%/include/mbedtls/ssl.h}"
runtime="$repo_root/crates/dg-cgen/runtime"
work="$(mktemp -d)"
trap 'rm -rf "$work"' EXIT
flags=(-g -O1 -fsanitize=address,undefined -fno-sanitize-recover=all)
config=("-I$library/include" "-I$library/library" "-I$runtime" '-DMBEDTLS_USER_CONFIG_FILE="dg_mbedtls_config.h"' -DDGM_DTLS=1)
sources=("$library"/library/*.c "$runtime/dg_mbedtls.c" "$runtime/dg_mbedtls_dtls.c" "$runtime/dg_mbedtls_ready.c")
compile_library() {
    local into="$1" source
    shift
    mkdir "$into"
    for source in "${sources[@]}"; do
        while [ "$(jobs -rp | wc -l)" -ge "$(nproc)" ]; do wait -n; done
        "$@" "${config[@]}" -c "$source" -o "$into/$(basename "$source").o" &
    done
    wait
}
compile_library "$work/asan" gcc "${flags[@]}"
objects=("$work"/asan/*.o)
"$dg" emit-c "$repo_root/tests/ffi/06_dtls/src/main.dg" >"$work/dtls.c"
gcc -std=c11 "${flags[@]}" "$work/dtls.c" "${objects[@]}" -o "$work/dtls" -lm -pthread -ldl
ASAN_OPTIONS=detect_leaks=1 timeout 200 "$work/dtls" >"$work/out" 2>&1 && diff "$repo_root/tests/ffi/06_dtls/expected.out" "$work/out" \
    || { echo "FAIL dtls"; tail -60 "$work/out"; exit 1; }
echo "ok dtls mbedtls"
"$dg" emit-c "$repo_root/tests/ffi/08_webrtc/src/main.dg" >"$work/webrtc.c"
gcc -std=c11 "${flags[@]}" "$work/webrtc.c" "${objects[@]}" -o "$work/webrtc" -lm -pthread -ldl
ASAN_OPTIONS=detect_leaks=1 timeout 200 "$work/webrtc" >"$work/out" 2>&1 && diff "$repo_root/tests/ffi/08_webrtc/expected.out" "$work/out" \
    || { echo "FAIL webrtc"; tail -60 "$work/out"; exit 1; }
echo "ok webrtc"
sqlite="$(dirname "$(find "$HOME/.dg/cache/src" -name sqlite3.c | head -1)")"
"$dg" emit-c "$repo_root/tests/ffi/07_sqlite/src/main.dg" >"$work/sqlite_test.c"
gcc "${flags[@]}" -DSQLITE_OMIT_LOAD_EXTENSION -DSQLITE_ENABLE_FTS5 -DSQLITE_DQS=0 "-I$sqlite" -w "$work/sqlite_test.c" "$runtime/dg_sqlite.c" "$sqlite/sqlite3.c" -o "$work/sqlite_test" -lm -pthread -ldl
ASAN_OPTIONS=detect_leaks=1 timeout 200 "$work/sqlite_test" >"$work/out" 2>&1 && diff "$repo_root/tests/ffi/07_sqlite/expected.out" "$work/out" \
    || { echo "FAIL sqlite"; tail -60 "$work/out"; exit 1; }
echo "ok sqlite"
for path in server/srv server/web server/wss server/threads server/spread mutual/mutual; do
    programs="$built/net_tls_$(dirname "$path")"
    program="$(basename "$path")"
    "$dg" emit-c "$programs/$program.dg" >"$work/$program.c"
    for library_name in mbedtls openssl; do
        exe="$work/$program-$library_name"
        if [ "$library_name" = mbedtls ]; then
            gcc -std=c11 "${flags[@]}" -DDG_TLS_BUNDLED "$work/$program.c" "${objects[@]}" -o "$exe" -lm -pthread -ldl
        else
            gcc -std=c11 "${flags[@]}" "$work/$program.c" -o "$exe" -lm -pthread -ldl
        fi
        (cd "$programs" && ASAN_OPTIONS=detect_leaks=1 timeout 200 "$exe") >"$work/out" 2>&1 \
            || { echo "FAIL $program $library_name"; tail -60 "$work/out"; exit 1; }
        echo "ok $program $library_name"
    done
done
zig="$(ls "$HOME"/.dg/toolchain/zig-*/zig | head -1)"
racy=("$zig" cc -g -O1 -fsanitize=thread)
compile_library "$work/tsan" "${racy[@]}"
for program in threads spread; do
    "${racy[@]}" -std=c11 -fno-strict-aliasing -DDG_TLS_BUNDLED "$work/$program.c" "$work"/tsan/*.o -o "$work/$program-tsan" -lm -lpthread -ldl
    (cd "$built/net_tls_server" && timeout 300 "$work/$program-tsan") >"$work/out" 2>&1 && ! grep -q ThreadSanitizer "$work/out" \
        || { echo "FAIL $program tsan"; head -80 "$work/out"; exit 1; }
    echo "ok $program mbedtls tsan"
done
