#!/bin/sh
# Build the release binaries (Windows host: Windows here + the Linux musl one GitHub built from this commit; Linux host: Linux musl natively), put them in the platform packages, check
# versions, dry-run every pack. Publish with publish.sh.
set -e
cd "$(dirname "$0")"
[ -n "${DNG_SIGNING_KEY:-}" ] || { echo "DNG_SIGNING_KEY (đường dẫn dng-release.key) chưa đặt; xem crates/dng/src/release.rs"; exit 1; }
# The TEST key's secret is in the repo: a release signed with it could be forged by anyone.
grep -q '^/// TEST public key' ../crates/dng/src/release.rs && {
  echo "release.rs vẫn nhúng khóa TEST: tạo khóa thật trước (xem đầu crates/dng/src/release.rs)"; exit 1; }
v=$(sed -n '/^\[workspace.package\]/,/^\[/s/^version = "\(.*\)"/\1/p' ../Cargo.toml | head -1)
[ -n "$v" ] || { echo "no [workspace.package] version in ../Cargo.toml"; exit 1; }
for f in dng/package.json dng-win32-x64/package.json dng-linux-x64/package.json; do
  grep -q "\"version\": \"$v\"" "$f" || { echo "$f: version is not $v (Cargo.toml [workspace.package])"; exit 1; }
done
for p in win32-x64 linux-x64; do
  grep -q "\"@dungeon2k/dng-$p\": \"$v\"" dng/package.json || { echo "dng/package.json: optionalDependencies dng-$p not $v"; exit 1; }
done
# Which of our two binaries runs on THIS host signs and verifies both (any host build works).
case "$(uname -s)" in
  MINGW*|MSYS*|CYGWIN*) win_host=1; signer=dng-win32-x64/dng.exe ;;
  *) win_host=0; signer=dng-linux-x64/dng ;;
esac
if [ $win_host = 1 ]; then
  home=$(cygpath -w "$HOME")
  root=$(cygpath -w "$(cd .. && pwd)")
  (cd .. && cargo build --release -p dng --config "build.rustflags=['--remap-path-prefix=$home=~','--remap-path-prefix=$root=dng']")
  ! grep -aqiF "$home" ../target/release/dng.exe || { echo "dng.exe còn chứa đường dẫn thư mục người dùng"; exit 1; }
  cp ../target/release/dng.exe dng-win32-x64/
else
  [ -f dng-win32-x64/dng.exe ] || { echo "dng-win32-x64/dng.exe missing: build it on Windows first (a Linux host only builds the Linux binary)"; exit 1; }
fi
dng-win32-x64/dng.exe --version 2>/dev/null | grep -q "^dng $v " || [ $win_host = 0 ] || { echo "dng.exe version is not $v"; exit 1; }
python3 third_party.py dng-win32-x64/THIRD-PARTY-LICENSES.txt 2>/dev/null || python third_party.py dng-win32-x64/THIRD-PARTY-LICENSES.txt
if [ $win_host = 1 ]; then
  [ -z "$(git status --porcelain)" ] || { echo "cây làm việc có thay đổi chưa commit: hai binary sẽ không cùng mã nguồn"; exit 1; }
  sha=$(git rev-parse HEAD)
  run=$(gh run list --workflow release-build.yml --commit "$sha" --status success --limit 1 --json databaseId --jq '.[0].databaseId')
  [ -n "$run" ] || { echo "chưa có lượt release-build.yml đạt cho commit $sha: push nhánh release/<version> rồi chờ GitHub build xong"; exit 1; }
  rm -f dng-linux-x64/dng dng-linux-x64/dng.sha256
  gh run download "$run" --name "dng-linux-x64-$sha" --dir dng-linux-x64
  (cd dng-linux-x64 && sha256sum -c dng.sha256)
else
  bash build-linux.sh
fi
"$signer" --version | grep -q "^dng $v "
python3 third_party.py dng-linux-x64/THIRD-PARTY-LICENSES.txt x86_64-unknown-linux-musl 2>/dev/null || python third_party.py dng-linux-x64/THIRD-PARTY-LICENSES.txt x86_64-unknown-linux-musl
# S14: sign every binary, verify with the embedded public key (so a key/constant mismatch fails here),
# then write SHA256SUMS.
for b in dng-win32-x64/dng.exe dng-linux-x64/dng; do
  "$signer" toolchain sign "$b" --key "$DNG_SIGNING_KEY"
  "$signer" toolchain verify "$b"
  (cd "$(dirname "$b")" && sha256sum "$(basename "$b")" "$(basename "$b").sig" > SHA256SUMS)
done
cp ../README.md dng/README.md 2>/dev/null || true
for d in dng-win32-x64 dng-linux-x64 dng; do (cd $d && npm pack --dry-run); done
