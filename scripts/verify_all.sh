#!/usr/bin/env bash
# Kiểm nhanh trên máy này (mặc định): fmt, clippy, build, run-all, audit chạy song song. Phần còn lại (cargo test, GUI, fuzz, Linux) do CI
# GitHub kiểm; `--full` chạy cả ở đây, `--linux` thêm Linux qua WSL. Gom MỌI thứ "bị bỏ qua / chưa kiểm" thành một danh sách;
# chỉ exit 0 khi danh sách đó rỗng.
# Cần bash >= 4 (mảng kết hợp); macOS cài `brew install bash`.
#
#   scripts/verify_all.sh [--all] [--full] [--no-gui] [--linux] [--only a,b] [--skip a,b] [--rounds N] [--list]
#
#   --full      thêm cargo-test, GUI, fuzz trên máy này (khoảng nửa giờ), chạy lần lượt
#   --no-gui    không chạy phần mở cửa sổ (game raylib); sẽ được báo là CHƯA KIỂM
#   --linux     trên máy không phải Linux: chạy thêm các stage Linux qua WSL (mặc định không đụng tới WSL)
#   --only/--skip  chọn/loại stage theo tên (xem --list)
#   --rounds N  sau mỗi vòng chỉ chạy lại stage FAIL (chập chờn/quá giờ), tối đa N vòng; UNCHECKED/NOTRUN không đổi khi chạy lại
#   --list      in danh sách stage rồi thoát
#
# Trạng thái mỗi stage: PASS | FAIL | UNCHECKED (chạy xong nhưng có phần bị bỏ qua: dòng SKIP/SKIPPED/bỏ qua trong log) |
#                       NOTRUN (không chạy được: thiếu công cụ/WSL/màn hình).
# Exit: 0 = mọi stage PASS, không UNCHECKED/NOTRUN; 1 = có FAIL; 2 = không FAIL nhưng còn UNCHECKED/NOTRUN.
# Luôn in thêm danh sách "giới hạn cố hữu" (macOS, arm64 thật, CI GitHub...): việc cần máy khác, không tự làm được ở đây.
# Log từng stage: $VERIFY_OUT (mặc định: thư mục tạm của mktemp). Không xóa gì ngoài thư mục đó.
[ "${BASH_VERSINFO[0]}" -ge 4 ] || { echo "verify_all.sh cần bash >= 4 (đang $BASH_VERSION)" >&2; exit 64; }
set -u

repo_root="$(cd "$(dirname "$0")/.." && pwd)"
cd "$repo_root" || exit 1
WSL_DISTRO="${WSL_DISTRO:-Ubuntu-24.04}"
case "$(uname -s)" in Linux) on_linux=1 ;; *) on_linux=0 ;; esac

target="${CARGO_TARGET_DIR:-target}"
if command -v cygpath >/dev/null 2>&1; then target="$(cygpath -u "$target")"; fi
export DG_BIN="$target/debug/dg"
out="${VERIFY_OUT:-$(mktemp -d)}"
mkdir -p "$out"

full=0; gui=1; rounds=1; linux=0; only=""; skip=""; list=0; every=0
while [ "$#" -gt 0 ]; do
    case "$1" in
        --all) every=1 ;;
        --full) full=1 ;;
        --no-gui) gui=0 ;;
        --linux) linux=1; full=1 ;;
        --only) only="$2"; shift ;;
        --skip) skip="$2"; shift ;;
        --rounds) rounds="$2"; shift ;;
        --list) list=1 ;;
        *) echo "tham số lạ: $1" >&2; exit 64 ;;
    esac
    shift
done

[ "$on_linux" = 0 ] || [ "$full" = 0 ] || linux=1
have_wsl=0
if [ "$linux" = 1 ] && [ "$on_linux" = 0 ] && [ "$list" = 0 ]; then
    export DG_TEST_WSL=1
    if command -v wsl.exe >/dev/null 2>&1 && wsl.exe -d "$WSL_DISTRO" -- true >/dev/null 2>&1; then have_wsl=1; fi
else
    unset DG_TEST_WSL
fi

# ---- stage table: name | where (host = máy này, linux = Linux: native hoặc WSL) | nhanh? | command
names=(); where=(); isfast=(); cmds=()
add() { names+=("$1"); where+=("$2"); isfast+=("$3"); cmds+=("$4"); }

add fmt          host  1 'cargo fmt --all --check'
add clippy       host  1 'cargo clippy --workspace --all-targets -- -D warnings'
add host-access  host  1 'bash scripts/check_host_access.sh'
add runtime-vars host  1 'python3 scripts/check_runtime_globals.py'
add ci-setup     host  1 'bash scripts/check_ci_setup.sh && python3 scripts/test_ci_scope.py && python3 scripts/test_check_ownership_rules.py'
add build        host  1 'cargo build -p dg'
add extension    host  1 'bash scripts/check_extension.sh "$DG_BIN"'
add cargo-test   host  0 'cargo test --workspace --no-fail-fast -- --nocapture'
add run-all      host  1 'bash tests/run_all.sh "$DG_BIN"'
add gui          host  0 'DG_TEST_GUI=1 cargo test -p dg --test milestones -- --nocapture && bash scripts/check_window.sh "$DG_BIN"'
add terminal     host  1 'bash scripts/check_terminal.sh "$DG_BIN"'
add drivers      host  1 'bash scripts/check_drivers.sh "$DG_BIN"'
add cross-build  host  1 'bash scripts/check_cross_build.sh "$DG_BIN"'
add c-warnings   host  1 'bash scripts/check_c_warnings.sh "$DG_BIN"'
add parser       host  1 'cargo test -q -p dg-parse'
add linker       host  1 'cargo test -q -p dg-link --lib --test harden'
add c-code       host  1 'cargo test -q -p dg-cgen --test lines && cargo test -q -p dg-cbind'
add std-docs     host  1 'cargo test -q -p dg --bin dg -- doc:: rust_dep:: builders_that_finish a_folder_waits a_download_survives a_large_file two_versions a_server_without'
add toolchain    host  1 'cargo test -q -p dg --bin dg -- setup:: && cargo test -q -p dg --test toolchain_cmds'
add ownership    host  1 'python3 scripts/check_ownership_rules.py "$DG_BIN"'
add ownership-fuzz host 1 'python3 scripts/fuzz_ownership.py "$DG_BIN" --seconds 20'
add rust-import  host  1 'cargo test -q -p dg --test rust_direct -- --nocapture'
add samples      host  1 'cargo test -q -p dg --test milestones -- passes_its_own_tests'
add ai-harness   host  1 'python3 docs/dungeon-ai-harness/eval/run_eval.py --self-test --dg "$DG_BIN"'
add mac-link     host  1 'cargo test -q -p dg-opt --test corpus for_macos'
add backtrace    host  1 'cargo test -q -p dg --test backtrace && cargo test -q -p dg --test clif_diff a_thread_that_ends'
add audit        host  1 'cargo audit'
add fuzz         host  0 'DG_FUZZ_ITERS=200000 cargo test --release -p dg-fmt --test fuzz && FUZZ_BATCHES=5 FUZZ_ITERS=200 bash scripts/fuzz_local.sh "$DG_BIN"'
add l-build      linux 0 'cargo build -p dg'
add l-cargo-test linux 0 'cargo test --workspace --no-fail-fast -- --nocapture'
add l-run-all    linux 0 'bash tests/run_all.sh "$DG"'
add l-gui        linux 0 'DG_TEST_GUI=1 cargo test -p dg --test milestones -- --nocapture'
add qemu-arm64   linux 0 'bash scripts/check_qemu.sh linux-arm64 "$DG"'
add qemu-riscv64 linux 0 'bash scripts/check_qemu.sh linux-riscv64 "$DG"'
add tsan         linux 0 'bash scripts/check_tsan.sh "$DG"'
add asan         linux 0 'bash scripts/check_asan.sh "$DG"'

# giới hạn cố hữu: không thể kiểm trên máy này; luôn được in ra, không bị che
inherent=(
    "macOS arm64 và x64, Linux arm64, Windows arm64: CI GitHub kiểm trên máy thật (workflow Platforms)"
    "WebAssembly: CI GitHub kiểm (\`DG_TEST_WASM=1 bash tests/run_all.sh\` để chạy tại máy)"
    "linux-riscv64 chạy dưới QEMU; cửa sổ raylib trên macOS: máy Mac của GitHub không có GPU, CI chỉ kiểm build và vẽ vào ảnh"
    "Linux (test, QEMU, ASan, TSan): CI GitHub kiểm; chạy tại máy bằng \`--linux\`"
    "CI trên GitHub: chạy riêng trên runner, xem kết quả bằng \`gh run list\`"
    "chứng minh runtime C bằng CBMC: job CI \`proofs\`; chạy tại máy bằng \`bash scripts/check_proofs.sh target/debug/dg\`"
    "tải qua mạng thật (GitHub, sqlite.org) và TLS của lần tải: chỉ kiểm bằng tay"
)

[ "$full" = 1 ] || inherent+=("cargo test, cửa sổ raylib, fuzz: CI GitHub kiểm; chạy tại máy bằng \`--full\`")

if [ "$list" = 1 ]; then
    for i in "${!names[@]}"; do printf '%-14s %-6s %s\n' "${names[$i]}" "${where[$i]}" "${cmds[$i]}"; done
    exit 0
fi

unaffected=""
if [ "$every" = 0 ] && [ "$full" = 0 ] && [ -z "$only" ]; then
    unaffected="$(python3 scripts/ci_scope.py --skipped-stages | tr -d '\r')"
fi

declare -A status note
in_list() { case ",$2," in *",$1,"*) return 0 ;; *) return 1 ;; esac; }
wanted() { # name fast where
    [ "$linux" = 1 ] || [ "$3" = host ] || return 1
    [ -z "$only" ] || in_list "$1" "$only" || return 1
    [ -z "$skip" ] || ! in_list "$1" "$skip" || return 1
    ! in_list "$1" "${unaffected// /,}" || return 1
    [ "$full" = 1 ] || [ -n "$only" ] || [ "$2" = 1 ] || return 1
    return 0
}

# chạy một lệnh Linux: native nếu máy là Linux, qua WSL nếu có
run_linux() {
    if [ "$on_linux" = 1 ]; then
        DG="$repo_root/target/debug/dg" bash -c "$1"
    else
        # a script file avoids quoting/path-conversion surprises between Git Bash and wsl.exe
        local sh="$out/linux_cmd.sh" wsh
        printf '%s\n' '. "$HOME/.cargo/env" 2>/dev/null' 'export CARGO_TARGET_DIR="$HOME/dgt"' 'export DG="$HOME/dgt/debug/dg"' "$1" >"$sh"
        wsh="$(wsl.exe -d "$WSL_DISTRO" wslpath -a "$(cygpath -m "$sh")" | tr -d '\r')"
        MSYS_NO_PATHCONV=1 wsl.exe -d "$WSL_DISTRO" --cd "$(pwd -W)" -- bash "$wsh"
    fi
}

skip_lines() { grep -iE '(^|[^a-z])(skip|skipped|skipping)([^a-z]|$)|bỏ qua' "$1" 2>/dev/null | grep -vE 'test result:|^test .* \.\.\. ok|[^0-9]0 skipped' | sed 's/^[[:space:]]*//' | sort -u; }

run_stage() {
    local i="$1" name="${names[$1]}" log="$out/${names[$1]}.log"
    # điều kiện chạy
    if [ "${where[$i]}" = linux ] && [ "$on_linux" = 0 ] && [ "$have_wsl" = 0 ]; then
        status[$name]=NOTRUN; note[$name]="cần Linux: không có WSL ($WSL_DISTRO)"; return
    fi
    if [ "$name" = audit ] && ! cargo audit --version >/dev/null 2>&1; then
        status[$name]=NOTRUN; note[$name]="chưa cài cargo-audit (cargo install cargo-audit --locked)"; return
    fi
    if [[ "$name" == *gui ]]; then
        if [ "$gui" = 0 ]; then status[$name]=NOTRUN; note[$name]="tắt bằng --no-gui (mở cửa sổ)"; return; fi
        if [ "$name" = l-gui ] && [ "$on_linux" = 1 ] && [ -z "${DISPLAY:-}" ]; then status[$name]=NOTRUN; note[$name]="không có DISPLAY"; return; fi
    fi
    echo ">> $name ..."
    local t0=$SECONDS rc
    if [ "${where[$i]}" = linux ]; then run_linux "${cmds[$i]}" >"$log" 2>&1; rc=$?; else bash -c "${cmds[$i]}" >"$log" 2>&1; rc=$?; fi
    local el=$((SECONDS - t0))
    skip_lines "$log" >"$out/$name.skips"
    if [ "$rc" != 0 ]; then
        status[$name]=FAIL; note[$name]="exit $rc (${el}s), xem $log"
    else
        status[$name]=PASS; note[$name]="${el}s"
    fi
}

# Dòng bỏ qua CÓ CHỦ ĐÍCH: không tính là chưa kiểm, vì theo thiết kế không áp dụng hoặc đã được stage khác phủ.
# Mỗi luật: "stage-regex|line-regex|lý do|điều kiện"; điều kiện (tùy chọn) là một hàm, rỗng = luôn đúng.
# điều kiện đọc raw[] (kết quả chạy), không đọc status[]: phân loại bên dưới có thể đã đổi status sang UNCHECKED
declare -A raw
host_has_node() { ! grep -qE 'node not found|node không có|node not installed' "$out/run-all.log" "$out/cargo-test.log" 2>/dev/null && [ "${raw[run-all]:-}" = PASS ] && [ "${raw[cargo-test]:-}" = PASS ]; }
linux_on_ci() { [ "$linux" = 0 ]; }
gui_ran_host() { [ "${raw[gui]:-}" = PASS ]; }
gui_ran_linux() { [ "${raw[l-gui]:-}" = PASS ]; }
allow=(
    '^(l-)?cargo-test$|^skipped .*wasm32|đích wasm không có std.thread (theo thiết kế)|'
    '^(l-)?cargo-test$|^skipped .*JavaScript|đích JS không hỗ trợ FFI C (theo thiết kế)|'
    '^(l-)?cargo-test$|^skipped .*không nạp được header C|đích wasm/JS không đọc header C (theo thiết kế)|'
    '^(l-)?cargo-test$|^[a-z/]+: [0-9]+ passed, [0-9]+ skipped|dòng tổng hợp của các dòng skipped riêng lẻ ở trên|'
    '^(l-)?cargo-test$|DG_TEST_REAL_TARBALLS not set|cài gói ký thật qua mạng: nằm trong giới hạn cố hữu|'
    '^cargo-test$|WSL|chạy binary Linux: CI GitHub kiểm|linux_on_ci'
    '^cargo-test$|no readelf|đọc ELF bằng readelf của Linux: CI GitHub kiểm|linux_on_ci'
    '^l-|PE tests need a Windows host|test PE chỉ dành cho Windows; đã chạy ở stage host|'
    '^run-all$|SKIP --target wasm32 .*DG_TEST_WASM|chạy trên WebAssembly: CI GitHub kiểm|'
    '^run-all$|SKIP js .*\(FFI\)|đích JS không hỗ trợ FFI C (theo thiết kế)|'
    '^l-|needs [Ww]indows host|test chỉ dành cho Windows; đã chạy ở stage host|'
    '^l-|needs windows-x64 host|test chỉ dành cho Windows; đã chạy ở stage host|'
    '^l-|windows(-x64)? \+ zig toolchain needed|test chỉ dành cho Windows; đã chạy ở stage host|'
    '^l-|node|nhánh JS cần node: stage host đã chạy nó|host_has_node'
    '^cargo-test$|DG_TEST_GUI=1|test mở cửa sổ: stage gui đã chạy nó|gui_ran_host'
    '^l-cargo-test$|DG_TEST_GUI=1|test mở cửa sổ: stage l-gui đã chạy nó|gui_ran_linux'
)
# in ra các dòng bỏ qua KHÔNG được phép của stage $1
open_skips() {
    local name="$1" line rule sre lre cond ok
    while IFS= read -r line; do
        [ -n "$line" ] || continue
        ok=0
        for rule in "${allow[@]}"; do
            IFS='|' read -r sre lre _ cond <<<"$rule"
            [[ "$name" =~ $sre ]] || continue
            [[ "$line" =~ $lre ]] || continue
            if [ -z "$cond" ] || "$cond"; then ok=1; break; fi
        done
        [ "$ok" = 1 ] || printf '%s\n' "$line"
    done <"$out/$name.skips"
}

pending=()
for i in "${!names[@]}"; do wanted "${names[$i]}" "${isfast[$i]}" "${where[$i]}" && pending+=("$i"); done
[ "${#pending[@]}" -gt 0 ] || { echo "không có stage nào được chọn" >&2; exit 64; }

round=1
prev=""
while :; do
    echo "== vòng $round/$rounds: ${#pending[@]} stage =="
    if [ "$full" = 0 ] && [ "$round" = 1 ]; then
        rest=()
        for i in "${pending[@]}"; do if [ "${names[$i]}" = build ]; then run_stage "$i"; else rest+=("$i"); fi; done
        for i in "${rest[@]}"; do
            n="${names[$i]}"
            if [ "${status[build]:-PASS}" = FAIL ] && [ "$n" != fmt ]; then status[$n]=NOTRUN; note[$n]="build hỏng"; continue; fi
            (run_stage "$i"; printf '%s\n%s\n' "${status[$n]}" "${note[$n]}" >"$out/$n.result") &
        done
        wait
        for i in "${rest[@]}"; do
            n="${names[$i]}"
            [ -z "${status[$n]:-}" ] && { IFS= read -r "status[$n]"; IFS= read -r "note[$n]"; } <"$out/$n.result"
        done
    else
    for i in "${pending[@]}"; do
        # build phải xong trước các stage dùng target/debug/dg (đã đứng trước trong bảng); nếu build hỏng thì bỏ phần phụ thuộc
        if [ "${names[$i]}" != build ] && [ "${status[build]:-PASS}" = FAIL ] && [ "${where[$i]}" = host ] && [[ "${names[$i]}" =~ ^(run-all|gui)$ ]]; then
            status[${names[$i]}]=NOTRUN; note[${names[$i]}]="build hỏng"; continue
        fi
        run_stage "$i"
    done
    fi
    next=()
    # chạy lại chỉ có ích với FAIL (chập chờn/quá giờ); UNCHECKED/NOTRUN không đổi khi chạy lại
    for i in "${pending[@]}"; do [ "${status[${names[$i]}]}" = FAIL ] && next+=("$i"); done
    key="${next[*]}"
    [ "${#next[@]}" -gt 0 ] || break
    [ "$round" -lt "$rounds" ] || break
    [ "$key" != "$prev" ] || { echo "(không tiến triển: dừng vòng lặp)"; break; }
    prev="$key"; pending=("${next[@]}"); round=$((round + 1))
done

# ---- phân loại dòng bỏ qua: PASS + còn dòng không được phép => UNCHECKED
for k in "${!status[@]}"; do raw[$k]="${status[$k]}"; done
for i in "${!names[@]}"; do
    n="${names[$i]}"
    [ "${status[$n]:-}" = PASS ] || continue
    [ -s "$out/$n.skips" ] || continue
    total=$(wc -l <"$out/$n.skips" | tr -d ' ')
    rest="$(open_skips "$n")"
    if [ -n "$rest" ]; then
        status[$n]=UNCHECKED
        note[$n]="$(printf '%s\n' "$rest" | head -n 4 | cut -c1-150 | paste -sd'|' -) ($(printf '%s\n' "$rest" | wc -l | tr -d ' ')/$total dòng bỏ qua không có chủ đích)"
    else
        note[$n]="${note[$n]}; $total dòng bỏ qua có chủ đích"
    fi
done

# ---- báo cáo
echo
echo "================ KẾT QUẢ ================"
nfail=0; nopen=0
for i in "${!names[@]}"; do
    n="${names[$i]}"; s="${status[$n]:-}"
    [ -n "$s" ] || continue
    printf '%-10s %-14s %s\n' "$s" "$n" "${note[$n]}"
    [ "$s" = FAIL ] && nfail=$((nfail + 1))
    { [ "$s" = UNCHECKED ] || [ "$s" = NOTRUN ]; } && nopen=$((nopen + 1))
done
echo
[ -z "$unaffected" ] || { echo "---- KHÔNG CHẠY vì thay đổi không ảnh hưởng tới (\`--all\` để chạy hết) ----"; echo "  $unaffected"; echo; }
echo "---- CHƯA KIỂM trên máy này (làm được, nhưng chưa xong): $nopen ----"
for i in "${!names[@]}"; do
    n="${names[$i]}"; s="${status[$n]:-}"
    case "$s" in UNCHECKED | NOTRUN) echo "  - $n [$s]: ${note[$n]}" ;; esac
done
[ "$nopen" -gt 0 ] || echo "  (không có)"
echo
echo "---- GIỚI HẠN CỐ HỮU (cần máy/dịch vụ khác, không tự làm được ở đây) ----"
for l in "${inherent[@]}"; do echo "  - $l"; done
echo
echo "log từng stage: $out"
if [ "$nfail" -gt 0 ]; then echo "KẾT LUẬN: $nfail stage FAIL"; exit 1; fi
if [ "$nopen" -gt 0 ]; then echo "KẾT LUẬN: không FAIL nhưng còn $nopen stage chưa kiểm xong"; exit 2; fi
echo "KẾT LUẬN: mọi stage ${unaffected:+cần cho thay đổi này }chạy được đều PASS và không có phần nào bị bỏ qua"
exit 0
