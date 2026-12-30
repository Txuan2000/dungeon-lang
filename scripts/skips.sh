skip_lines() {
    grep -iE '(^|[^a-z])(skip|skipped|skipping)([^a-z]|$)|bỏ qua' "$1" 2>/dev/null |
        tr -d '\r' | sed -E 's/^[[:space:]]*//' |
        grep -vE 'test result:|^test .* \.\.\. ok|[^0-9]0 skipped|^(---- )?[A-Za-z0-9_:]+( stdout ----)?$' | sort -u
}

allowed_skips=(
    '^((l-)?cargo-test$|ci-)~^skipped .*(không có trên js|JS chạy .* không có thread|trên JS các thân chạy trên cùng một thread)~đích JS không có thread (theo thiết kế)~'
    '^((l-)?cargo-test$|ci-)~^skipped .*header C .* không dùng được trên target js~đích JS không hỗ trợ FFI C (theo thiết kế)~'
    '^((l-)?cargo-test$|ci-)~^skipped .*(\(con trỏ C \(FFI\)|`Weak`) không chạy được trên đích JavaScript~đích JS không có con trỏ C và không có Weak (theo thiết kế)~'
    '^((l-)?cargo-test$|ci-)~^[a-z/]+: [0-9]+ passed, [0-9]+ skipped~dòng tổng hợp của các dòng skipped riêng lẻ ở trên~'
    '^((l-)?cargo-test$|ci-)~DG_TEST_REAL_TARBALLS not set~cài gói ký thật qua mạng: nằm trong giới hạn cố hữu~'
    '^(run-all$|ci-)~SKIP js .*\(FFI\)~đích JS không hỗ trợ FFI C (theo thiết kế)~'
    '^run-all$~SKIP --target wasm32 .*DG_TEST_WASM~chạy trên WebAssembly: CI GitHub kiểm~'
    '^cargo-test$~WSL~chạy binary Linux: CI GitHub kiểm~linux_on_ci'
    '^cargo-test$~no readelf~đọc ELF bằng readelf của Linux: CI GitHub kiểm~linux_on_ci'
    '^cargo-test$~DG_TEST_GUI=1~test mở cửa sổ: stage gui đã chạy nó~gui_ran_host'
    '^l-cargo-test$~DG_TEST_GUI=1~test mở cửa sổ: stage l-gui đã chạy nó~gui_ran_linux'
    '^l-~node~nhánh JS cần node: stage host đã chạy nó~host_has_node'
    '^(l-|ci-(Linux|macOS)-)~needs? a? ?[Ww]indows|windows-x64 \+ zig~test chỉ dành cho Windows: stage host hoặc job Windows chạy~'
    '^ci-Windows-ARM64-~windows-x64 \+ zig~test chỉ dành cho Windows x64: job test-windows chạy~'
    '^ci-(Windows|macOS|Linux-ARM64)-~WSL~chạy chương trình Linux x64: job Linux x64 chạy trực tiếp~'
    '^ci-(Windows|macOS|Linux-ARM64)-~no readelf~đọc ELF x64 bằng readelf: job Linux x64 chạy~'
    '^ci-macOS-.*-dg$~SKIPPED: gdb is not installed~macOS dùng lldb, có test riêng trong debugger.rs~'
    '^ci-.*-dg$~^SKIPPED rust_deps: ~cần cbindgen: job python chạy với DG_TEST_RUST=1~'
    '^ci-Linux-X64-dg$~^SKIPPED rust_direct: ~cần đích musl của Rust: job python chạy với DG_TEST_RUST=1~'
    '^ci-Linux-X64-dg$~^SKIP raylib_~cần header X11: bước màn hình ảo của job run-all-linux chạy~'
    '^ci-Linux-ARM64-dg$~^SKIP raylib_~raylib trên Linux chỉ hỗ trợ x64~'
    '^ci-(Windows|macOS|Linux-ARM64|python)~SKIP --target wasm32 \(set DG_TEST_WASM=1\)~job run-all-linux chạy trên WebAssembly~'
    '^ci-(Windows-ARM64|macOS-X64)-run-all$~no solver for this machine~không có bản Bitwuzla cho máy này; các máy khác chạy~'
    '^ci-.*-dg$~DG_TEST_GUI=1~mở cửa sổ: bước màn hình ảo của job run-all-linux chạy~'
    '^ci-browsers$~SKIP media-h264: trình duyệt này không có H\.264~trình duyệt đó không có bộ giải mã H.264~'
)

open_skips() {
    local name="$1" line rule sre lre cond ok
    while IFS= read -r line; do
        [ -n "$line" ] || continue
        ok=0
        for rule in "${allowed_skips[@]}"; do
            IFS='~' read -r sre lre _ cond <<<"$rule"
            [[ "$name" =~ $sre ]] || continue
            [[ "$line" =~ $lre ]] || continue
            if [ -z "$cond" ] || "$cond"; then ok=1; break; fi
        done
        [ "$ok" = 1 ] || printf '%s\n' "$line"
    done
}
