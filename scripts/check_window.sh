#!/usr/bin/env bash
set -euo pipefail
[ "$#" = 1 ] || { echo "usage: $0 <dg-binary>; opens two small windows, Linux: run under xvfb-run" >&2; exit 2; }
cd "$(dirname "$0")/.."
dg="$(realpath "$1")"
work="$(mktemp -d)"
trap 'rm -rf "$work"' EXIT
same() {
    local name="$1"
    shift
    "$@" >"$work/out" 2>"$work/err" || { echo "FAIL $name: exit $?"; tail -40 "$work/err"; exit 1; }
    tr -d '\r' <"$work/out" | diff tests/gui/window.out - || { echo "FAIL $name"; tail -40 "$work/err"; exit 1; }
    echo "ok $name"
}
for mode in "" --release; do
    same "window ${mode:-debug}" "$dg" run $mode tests/gui/window.dg
done
[ "$(uname -s)" = Linux ] || exit 0
runtime="$PWD/crates/dg-cgen/runtime"
glfw="$(dirname "$(dirname "$(find "$HOME/.dg/cache/src" -path '*/src/x11_init.c' | head -1)")")"
x11="$(dirname "$(dirname "$(find "$HOME/.dg/cache/src" -path '*/X11/Xlib.h' | head -1)")")"
{ echo '#define DG_ALLOC_CHECK 1'; "$dg" emit-c tests/gui/window.dg; } >"$work/window.c"
sources=()
for name in context egl_context init input monitor null_init null_joystick null_monitor null_window osmesa_context platform vulkan window \
    glx_context linux_joystick posix_module posix_poll posix_thread posix_time x11_init x11_monitor x11_window xkb_unicode; do
    sources+=("$glfw/src/$name.c")
done
gcc -g -O1 -w -fsanitize=address,undefined -fno-sanitize-recover=all -D_GLFW_X11 -D_GNU_SOURCE "-I$glfw/include" "-I$glfw/deps" "-I$x11" \
    "$work/window.c" "$runtime/dg_graphics.c" "${sources[@]}" -o "$work/window" -lm -pthread -ldl
same "window under ASan and UBSan" env ASAN_OPTIONS=detect_leaks=0 "$work/window"
