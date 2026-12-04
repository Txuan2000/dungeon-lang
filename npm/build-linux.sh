#!/bin/bash
# Runs inside WSL (Ubuntu with rustup target x86_64-unknown-linux-musl and musl-tools): builds the static
# Linux x64 binary from a copy of the workspace on the Linux filesystem (building on /mnt/d is slow) and
# puts it in dng-linux-x64/dng. Called by pack.sh.
set -e
[ -f ~/.cargo/env ] && . ~/.cargo/env # wsl.exe starts a non-login shell, so rustup's PATH is not set
npm_dir="$(cd "$(dirname "$0")" && pwd)"
work=~/dng-work/dungeon-lang
mkdir -p "$work"
rsync -a --delete --exclude target --exclude build --exclude node_modules --exclude .env --exclude .npmrc   --exclude '*.exe' --exclude npm/dng-linux-x64/dng --exclude fuzz/target "$npm_dir/../" "$work/"
(cd "$work" && cargo build --release -p dng --target x86_64-unknown-linux-musl)
cp "$work/target/x86_64-unknown-linux-musl/release/dng" "$npm_dir/dng-linux-x64/dng"
"$npm_dir/dng-linux-x64/dng" --version | grep -q "^dng "
