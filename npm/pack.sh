#!/bin/sh
# Build the release binaries (Windows host: Windows here + the Linux musl one GitHub built from this commit; Linux host: Linux musl natively), put them in the platform packages, check
# versions, dry-run every pack. Publish with publish.sh.
set -e
cd "$(dirname "$0")"
[ -n "${DG_SIGNING_KEY:-}" ] || { echo "DG_SIGNING_KEY (đường dẫn dng-release.key) chưa đặt; xem crates/dg/src/release.rs"; exit 1; }
# The TEST key's secret is in the repo: a release signed with it could be forged by anyone.
grep -q '^/// TEST public key' ../crates/dg/src/release.rs && {
  echo "release.rs vẫn nhúng khóa TEST: tạo khóa thật trước (xem đầu crates/dg/src/release.rs)"; exit 1; }
v=$(sed -n '/^\[workspace.package\]/,/^\[/s/^version = "\(.*\)"/\1/p' ../Cargo.toml | head -1)
[ -n "$v" ] || { echo "no [workspace.package] version in ../Cargo.toml"; exit 1; }
for f in dg/package.json dg-win32-x64/package.json dg-linux-x64/package.json; do
  grep -q "\"version\": \"$v\"" "$f" || { echo "$f: version is not $v (Cargo.toml [workspace.package])"; exit 1; }
done
for p in win32-x64 linux-x64; do
  grep -q "\"@dungeon2k/dng-$p\": \"$v\"" dg/package.json || { echo "dg/package.json: optionalDependencies dng-$p not $v"; exit 1; }
done
# Which of our two binaries runs on THIS host signs and verifies both (any host build works).
case "$(uname -s)" in
  MINGW*|MSYS*|CYGWIN*) win_host=1; signer=dg-win32-x64/dg.exe ;;
  *) win_host=0; signer=dg-linux-x64/dg ;;
esac
if [ $win_host = 1 ]; then
  home=$(cygpath -w "$HOME")
  root=$(cygpath -w "$(cd .. && pwd)")
  (cd .. && cargo build --release -p dg --config "build.rustflags=['--remap-path-prefix=$home=~','--remap-path-prefix=$root=dg']")
  ! grep -aqiF "$home" ../target/release/dg.exe || { echo "dg.exe còn chứa đường dẫn thư mục người dùng"; exit 1; }
  cp ../target/release/dg.exe dg-win32-x64/
else
  [ -f dg-win32-x64/dg.exe ] || { echo "dg-win32-x64/dg.exe missing: build it on Windows first (a Linux host only builds the Linux binary)"; exit 1; }
fi
dg-win32-x64/dg.exe --version 2>/dev/null | grep -q "^dg $v " || [ $win_host = 0 ] || { echo "dg.exe version is not $v"; exit 1; }
python3 third_party.py dg-win32-x64/THIRD-PARTY-LICENSES.txt 2>/dev/null || python third_party.py dg-win32-x64/THIRD-PARTY-LICENSES.txt
if [ $win_host = 1 ]; then
  [ -z "$(git status --porcelain)" ] || { echo "cây làm việc có thay đổi chưa commit: hai binary sẽ không cùng mã nguồn"; exit 1; }
  sha=$(git rev-parse HEAD)
  run=$(gh run list --workflow release-build.yml --commit "$sha" --status success --limit 1 --json databaseId --jq '.[0].databaseId')
  [ -n "$run" ] || { echo "chưa có lượt release-build.yml đạt cho commit $sha: push nhánh release/<version> rồi chờ GitHub build xong"; exit 1; }
  rm -f dg-linux-x64/dg dg-linux-x64/dg.sha256
  gh run download "$run" --name "dg-linux-x64-$sha" --dir dg-linux-x64
  (cd dg-linux-x64 && sha256sum -c dg.sha256)
else
  bash build-linux.sh
fi
"$signer" --version | grep -q "^dg $v "
python3 third_party.py dg-linux-x64/THIRD-PARTY-LICENSES.txt x86_64-unknown-linux-musl 2>/dev/null || python third_party.py dg-linux-x64/THIRD-PARTY-LICENSES.txt x86_64-unknown-linux-musl
# S14: sign every binary, verify with the embedded public key (so a key/constant mismatch fails here),
# then write SHA256SUMS.
for b in dg-win32-x64/dg.exe dg-linux-x64/dg; do
  grep -aqF "dg-release=$v;" "$b" || { echo "$b: không mang phiên bản $v, dg self-update sẽ từ chối nó"; exit 1; }
  "$signer" toolchain sign "$b" --key "$DG_SIGNING_KEY"
  "$signer" toolchain verify "$b"
  (cd "$(dirname "$b")" && sha256sum "$(basename "$b")" "$(basename "$b").sig" > SHA256SUMS)
done
cp ../README.md dg/README.md 2>/dev/null || true
for d in dg-win32-x64 dg-linux-x64 dg; do (cd $d && npm pack --dry-run); done
