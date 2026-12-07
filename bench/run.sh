#!/usr/bin/env bash
# N5: each bench/<name>.dng and its plain-C twin <name>.c, both --release (C via the pinned `zig cc -O3`
# through `dng toolchain cc`), best of $RUNS wall times, Dungeon/C ratio. Outputs must match.
# usage: [BACKEND=c|llvm] bench/run.sh [path/to/dng]   (BACKEND picks `--backend` of the Dungeon build)
cd "$(dirname "$0")/.." || exit 1
dng="${1:-target/debug/dng}"
[ -x "$dng" ] || dng="$dng.exe"
RUNS="${RUNS:-3}"
bk=; [ -n "$BACKEND" ] && bk="--backend $BACKEND"
case "$(uname -s)" in MINGW*|MSYS*|CYGWIN*) ext=.exe ;; *) ext= ;; esac
mkdir -p build/bench

best_ms() { # best_ms <exe> -> prints min wall ms over $RUNS runs, output of the last run in build/bench/last.out
    local best="" t0 t1 ms
    for _ in $(seq "$RUNS"); do
        t0=$(date +%s%N)
        "$1" >build/bench/last.out
        t1=$(date +%s%N)
        ms=$(((t1 - t0) / 1000000))
        if [ -z "$best" ] || [ "$ms" -lt "$best" ]; then best=$ms; fi
    done
    echo "$best"
}

printf '%-10s %10s %10s %8s  %s\n' bench dungeon_ms c_ms ratio output
for src in bench/*.dng; do
    name=$(basename "$src" .dng)
    "$dng" build "$src" --release $bk -o "build/bench/${name}_dng$ext" >/dev/null 2>&1 || { echo "$name: dungeon build failed"; continue; }
    "$dng" toolchain cc "bench/$name.c" --release -o "build/bench/${name}_c$ext" >/dev/null 2>&1 || { echo "$name: C build failed"; continue; }
    d=$(best_ms "build/bench/${name}_dng$ext"); tr -d '\r' <build/bench/last.out >build/bench/d.out
    c=$(best_ms "build/bench/${name}_c$ext");   tr -d '\r' <build/bench/last.out >build/bench/c.out
    same=same; cmp -s build/bench/d.out build/bench/c.out || same=DIFFERENT
    ratio=$(awk -v d="$d" -v c="$c" 'BEGIN { if (c < 1) c = 1; printf "%.2f", d / c }')
    printf '%-10s %10s %10s %8s  %s\n' "$name" "$d" "$c" "$ratio" "$same"
done
