#!/bin/bash
# Runs on Linux x64 with rustup target x86_64-unknown-linux-musl, musl-tools and rsync (GitHub: release-build.yml): builds the static
# Linux x64 binary from a copy of the workspace on the Linux filesystem (building on /mnt/d is slow) and
# puts it in dng-linux-x64/dng. Called by pack.sh on a Linux host.
set -e
[ -f ~/.cargo/env ] && . ~/.cargo/env # wsl.exe starts a non-login shell, so rustup's PATH is not set
npm_dir="$(cd "$(dirname "$0")" && pwd)"
work=~/dng-work/dungeon-lang
# guard (2026-12-04 incident: an rsync --delete with an empty destination wiped a disk): only ever
# sync/delete inside this exact dir, with a sane HOME and a real source tree.
case "$HOME" in ""|/|/mnt|/mnt/*) echo "refuse: HOME=$HOME" >&2; exit 1 ;; esac
[ "$work" = "$HOME/dng-work/dungeon-lang" ] || { echo "refuse: work dir $work" >&2; exit 1; }
[ -f "$npm_dir/../Cargo.toml" ] || { echo "refuse: no Cargo.toml in source $npm_dir/.." >&2; exit 1; }
mkdir -p "$work"
rsync -a --delete --exclude target --exclude build --exclude node_modules --exclude .env --exclude .npmrc   --exclude '*.exe' --exclude npm/dng-linux-x64/dng --exclude fuzz/target "$npm_dir/../" "$work/"
(cd "$work" && cargo build --release -p dng --target x86_64-unknown-linux-musl)
cp "$work/target/x86_64-unknown-linux-musl/release/dng" "$npm_dir/dng-linux-x64/dng"
"$npm_dir/dng-linux-x64/dng" --version | grep -q "^dng "
