#!/usr/bin/env bash
# N5: each bench/<name>.dng with its plain-C twin <name>.c (pinned `zig cc -O3` via `dng toolchain cc`) and its
# idiomatic safe-Rust twin <name>.rs (`rustc -C opt-level=3`, plus a variant with -C overflow-checks=on, the fair
# comparison since Dungeon release always checks overflow, spec S3). All --release. Runs are interleaved
# (dng, c, rust, rust+ov, dng, ...) and the min wall time of $RUNS is kept. Outputs must match.
# usage: [BACKEND=c|llvm] [RUNS=n] bench/run.sh [path/to/dng]   (BACKEND picks `--backend` of the Dungeon build)
# columns: bench dungeon_ms c_ms ratio output | rust_ms rust_ratio rustov_ms rustov_ratio   (ratios = dungeon / other)
cd "$(dirname "$0")/.." || exit 1
dng="${1:-target/debug/dng}"
[ -x "$dng" ] || dng="$dng.exe"
RUNS="${RUNS:-3}"
bk=; [ -n "$BACKEND" ] && bk="--backend $BACKEND"
case "$(uname -s)" in MINGW*|MSYS*|CYGWIN*) ext=.exe ;; *) ext= ;; esac
mkdir -p build/bench

# run_ms <exe> <outfile> -> wall ms of one run
run_ms() {
    local t0 t1
    t0=$(date +%s%N); "$1" >"$2"; t1=$(date +%s%N)
    echo $(((t1 - t0) / 1000000))
}
ratio() { awk -v d="$1" -v c="$2" 'BEGIN { if (c < 1) c = 1; printf "%.2f", d / c }'; }

printf '%-10s %10s %10s %8s  %-9s %8s %8s %8s %8s\n' bench dungeon_ms c_ms ratio output rust_ms rust_x rustov_ms rustov_x
for src in bench/*.dng; do
    name=$(basename "$src" .dng)
    b=build/bench/$name
    "$dng" build "$src" --release $bk -o "${b}_dng$ext" >/dev/null 2>&1 || { echo "$name: dungeon build failed"; continue; }
    "$dng" toolchain cc "bench/$name.c" --release -o "${b}_c$ext" >/dev/null 2>&1 || { echo "$name: C build failed"; continue; }
    rs=1
    [ -f "bench/$name.rs" ] || rs=0
    if [ $rs = 1 ]; then
        rustc -C opt-level=3 "bench/$name.rs" -o "${b}_rs$ext" >/dev/null 2>&1 || { echo "$name: rust build failed"; rs=0; }
        rustc -C opt-level=3 -C overflow-checks=on "bench/$name.rs" -o "${b}_rsov$ext" >/dev/null 2>&1 || rs=0
    fi
    names="dng c"; [ $rs = 1 ] && names="dng c rs rsov"
    for n in $names; do eval "min_$n="; done
    for _ in $(seq "$RUNS"); do
        for n in $names; do
            t=$(run_ms "${b}_$n$ext" "$b.$n.out")
            eval "cur=\$min_$n"
            if [ -z "$cur" ] || [ "$t" -lt "$cur" ]; then eval "min_$n=$t"; fi
        done
    done
    same=same
    for n in $names; do
        tr -d '\r' <"$b.$n.out" >"$b.$n.cmp"
        cmp -s "$b.dng.cmp" "$b.$n.cmp" || same=DIFFERENT
    done
    if [ $rs = 1 ]; then
        printf '%-10s %10s %10s %8s  %-9s %8s %8s %8s %8s\n' "$name" "$min_dng" "$min_c" "$(ratio "$min_dng" "$min_c")" "$same" \
            "$min_rs" "$(ratio "$min_dng" "$min_rs")" "$min_rsov" "$(ratio "$min_dng" "$min_rsov")"
    else
        printf '%-10s %10s %10s %8s  %-9s\n' "$name" "$min_dng" "$min_c" "$(ratio "$min_dng" "$min_c")" "$same"
    fi
done
