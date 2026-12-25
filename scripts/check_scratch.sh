#!/bin/bash
# Spec §13 phase 4: the static musl `dg`, alone in an empty FROM scratch image, builds Dungeon programs for
# linux-x64 and linux-arm64. Run inside WSL/Linux with docker. Mirrors the `scratch` job of .github/workflows/ci.yml.
# Needs: rustup + target x86_64-unknown-linux-musl, musl-tools, rsync, docker, network (the container downloads zig).
set -e
[ -f ~/.cargo/env ] && . ~/.cargo/env
repo="$(cd "$(dirname "$0")/.." && pwd)"
work=~/dg-work/dungeon-lang
# guard (2026-12-04 incident: an rsync --delete with an empty destination wiped a disk): only ever
# sync/delete inside this exact dir, with a sane HOME and a real source tree.
case "$HOME" in ""|/|/mnt|/mnt/*) echo "refuse: HOME=$HOME" >&2; exit 1 ;; esac
[ "$work" = "$HOME/dg-work/dungeon-lang" ] || { echo "refuse: work dir $work" >&2; exit 1; }
[ -f "$repo/Cargo.toml" ] || { echo "refuse: no Cargo.toml in source $repo" >&2; exit 1; }
img=dg-scratch
progs="01_arithmetic 51_thread_scope 43_c_stdlib"
mkdir -p "$work"
rsync -a --delete --exclude target --exclude build --exclude node_modules --exclude .env --exclude .npmrc \
  --exclude '*.exe' --exclude npm/dg-linux-x64/dg --exclude fuzz/target "$repo/" "$work/"
(cd "$work" && cargo build --release -p dg --target x86_64-unknown-linux-musl)
ctx=$(mktemp -d)
case "$ctx" in /tmp/?*|"${TMPDIR:-/tmp}"/?*) ;; *) echo "refuse: temp dir $ctx" >&2; exit 1 ;; esac
trap 'rm -rf "$ctx"' EXIT
cp "$work/target/x86_64-unknown-linux-musl/release/dg" "$ctx/dg"
printf 'FROM scratch\nCOPY dg /dg\nENTRYPOINT ["/dg"]\n' > "$ctx/Dockerfile"
docker build -q -t "$img" "$ctx"
echo "image size: $(docker image inspect "$img" --format '{{.Size}}') bytes"
out=$(mktemp -d)
case "$out" in /tmp/?*|"${TMPDIR:-/tmp}"/?*) ;; *) echo "refuse: temp dir $out" >&2; exit 1 ;; esac
trap 'rm -rf "$ctx" "$out"' EXIT
home=$work/.scratch-home # the image has no /tmp or /etc: HOME is a mounted dir (dg caches the downloaded zig there)
mkdir -p "$home"
for t in x64 arm64; do
  for p in $progs; do
    docker run --rm --user "$(id -u):$(id -g)" -e HOME=/home/dg -v "$home:/home/dg" -v "$repo:/work:ro" -v "$out:/out" \
      -w /work "$img" build --release --target linux-$t -o /out/$p-$t tests/run/$p.dg
  done
done
fail=0
for p in $progs; do
  "$out/$p-x64" > "$out/$p.stdout" && cmp "$out/$p.stdout" "$repo/tests/run/$p.out" && echo "ok x64 $p" || { echo "FAIL x64 $p"; fail=1; }
  file "$out/$p-arm64" | grep -q "ARM aarch64" || { echo "FAIL arm64 ELF $p"; fail=1; }
  qemu=$(command -v qemu-aarch64-static || command -v qemu-aarch64 || true) # newer Ubuntu only ships qemu-user
  if [ -n "$qemu" ]; then
    "$qemu" "$out/$p-arm64" > "$out/$p.arm.stdout" && cmp "$out/$p.arm.stdout" "$repo/tests/run/$p.out" && echo "ok arm64 (qemu) $p" || { echo "FAIL arm64 $p"; fail=1; }
  else echo "ok arm64 (ELF header only) $p"; fi
done
# Empty container: no HOME mount, no HOME env, only the repo copy mounted read-write at /work. dg must fall back to
# /work/.dg-cache (it downloads zig there) and still build.
rm -rf "$work/.dg-cache" "$work/.nohome-out"
mkdir -p "$work/.nohome-out"
docker run --rm --user "$(id -u):$(id -g)" -v "$work:/work" -w /work "$img" \
  build --release --target linux-x64 -o /work/.nohome-out/01 tests/run/01_arithmetic.dg
"$work/.nohome-out/01" | cmp - "$repo/tests/run/01_arithmetic.out" && echo "ok no-HOME fallback (.dg-cache)" || { echo "FAIL no-HOME"; fail=1; }
[ -d "$work/.dg-cache" ] || { echo "FAIL no .dg-cache created"; fail=1; }
rm -rf "$work/.dg-cache" "$work/.nohome-out"
exit $fail
