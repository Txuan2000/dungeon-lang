#!/usr/bin/env bash
set -uo pipefail
cd "$(dirname "$0")/.."
failed=0
expect() {
    local wanted="$1" name="$2" text="$3" code
    bash scripts/no_skips.sh "$name" printf '%s\n' "$text" >/dev/null 2>&1
    code=$?
    [ "$code" = "$wanted" ] || { echo "FAIL $name: exit $code, not $wanted, for: $text"; failed=1; }
}
expect 1 ci-Linux-X64-run-all 'SKIP --target js (node not found)'
expect 1 ci-Linux-X64-run-all 'SKIP js (needs node)'
expect 1 ci-Linux-X64-run-all 'SKIP --target wasm32 (set DG_TEST_WASM=1)'
expect 0 ci-Windows-X64-run-all 'SKIP --target wasm32 (set DG_TEST_WASM=1)'
expect 0 ci-Linux-X64-run-all 'SKIP js tests/run/98_weak.dg (FFI)'
expect 1 ci-Linux-X64-dg 'SKIPPED: zig is not installed'
expect 1 ci-Windows-X64-dg 'SKIPPED: windows-x64 + zig toolchain needed'
expect 0 ci-Linux-X64-dg 'SKIPPED: windows-x64 + zig toolchain needed'
expect 1 ci-Linux-X64-run-all 'SKIP tests/verify/proven.dg (no solver for this machine)'
expect 0 ci-macOS-X64-run-all 'SKIP tests/verify/proven.dg (no solver for this machine)'
expect 1 ci-Linux-X64-crates 'SKIPPED: running the Linux program needs WSL'
expect 0 ci-Windows-X64-crates 'SKIPPED: running the Linux program needs WSL'
expect 1 ci-Linux-X64-dg 'SKIPPED: gdb is not installed'
expect 1 ci-Windows-X64-dg 'SKIPPED rust_direct: '
expect 0 ci-Linux-X64-crates 'skipped 51_thread_scope.dg (`std.thread` không có trên js)'
expect 0 ci-Linux-X64-crates 'skipped 58_ptr_eq.dg (con trỏ C (FFI) không chạy được trên đích JavaScript)'
expect 0 ci-Linux-X64-crates 'skipped 98_weak.dg (`Weak` không chạy được trên đích JavaScript: GC không cho biết lúc nào giá trị bị hủy)'
expect 1 ci-Linux-X64-crates 'skipped 01_arithmetic.dg (kiểu không thể hiển thị trên đích JavaScript)'
expect 1 ci-Linux-X64-crates 'skipped 01_arithmetic.dg (một lý do mới)'
expect 1 ci-sanitize 'SKIPPED: gcc not found'
expect 0 ci-Linux-X64-crates '---- skipped_declarations_are_not_bound_in_wrapper stdout ----'
expect 0 ci-Linux-X64-crates 'test result: ok. 12 passed; 0 failed'
bash scripts/no_skips.sh ci-x false >/dev/null 2>&1 && { echo "FAIL a failing command must stay failed"; failed=1; }
[ "$failed" = 0 ] && echo "a test that skips itself on CI turns the job red"
exit "$failed"
