#!/bin/sh
# One-command installer of the `dng` Dungeon toolchain for Linux x64 (static musl build).
#   curl -fsSL https://raw.githubusercontent.com/<owner>/dungeon-lang/main/scripts/install.sh | sh
# Downloads @dungeon2k/dng-linux-x64 from the npm registry, checks the registry's dist.integrity (sha512) and the
# package's SHA256SUMS, installs `dng` + `dng.sig` into ~/.local/bin and tells you how to add it to PATH (it never
# edits PATH or shell profiles, and never deletes directories).
# Afterwards it runs `dng toolchain verify` on the installed binary and deletes that one binary (+ .sig) on failure.
# That self-check only guards against corruption: it uses the binary's own embedded public key, so a forged binary
# would pass it. The download is protected by TLS + the integrity check; `dng self-update` verifies Ed25519
# signatures properly (against the key embedded in the binary you already trust).
# Environment (all optional): DNG_VERSION (default: latest), DNG_INSTALL_DIR (default: ~/.local/bin).
# Test hooks: DNG_REGISTRY (default https://registry.npmjs.org; any other value allows plain http), DNG_PLATFORM.
set -eu

registry="${DNG_REGISTRY:-https://registry.npmjs.org}"
version="${DNG_VERSION:-latest}"
dir="${DNG_INSTALL_DIR:-$HOME/.local/bin}"
die() { echo "install.sh: $*" >&2; exit 1; }

plat="${DNG_PLATFORM:-}"
if [ -z "$plat" ]; then
  [ "$(uname -s)" = Linux ] && [ "$(uname -m)" = x86_64 ] || die "no prebuilt dng for $(uname -s) $(uname -m) (supported: linux-x64; Windows: scripts/install.ps1)"
  plat=linux-x64
fi
[ "$plat" = linux-x64 ] || [ "$plat" = win32-x64 ] || die "unsupported platform $plat"
exe=dng; [ "$plat" = win32-x64 ] && exe=dng.exe

command -v openssl >/dev/null 2>&1 || die "openssl is needed to check the sha512 integrity"
command -v sha256sum >/dev/null 2>&1 || die "sha256sum is needed"
if command -v curl >/dev/null 2>&1; then fetch() { curl -fsSL -o "$2" "$1"; }
elif command -v wget >/dev/null 2>&1; then fetch() { wget -q -O "$2" "$1"; }
else die "curl or wget is needed"; fi

mkdir -p "$dir"
meta=$(mktemp); tgz=$(mktemp); sums=$(mktemp)
trap 'rm -f "$meta" "$tgz" "$sums"' EXIT

fetch "$registry/@dungeon2k/dng-$plat/$version" "$meta" || die "registry lookup failed: $registry/@dungeon2k/dng-$plat/$version"
# the per-version document has exactly one dist.tarball and one dist.integrity
tarball=$(sed -n 's/.*"tarball" *: *"\([^"]*\)".*/\1/p' "$meta" | head -1)
integrity=$(sed -n 's/.*"integrity" *: *"\([^"]*\)".*/\1/p' "$meta" | head -1)
[ -n "$tarball" ] && [ -n "$integrity" ] || die "registry answer has no dist.tarball / dist.integrity"
case "$integrity" in sha512-*) ;; *) die "unsupported integrity format: $integrity" ;; esac
if [ -z "${DNG_REGISTRY:-}" ]; then case "$tarball" in https://*) ;; *) die "refusing non-https tarball URL: $tarball" ;; esac; fi

echo "downloading $tarball"
fetch "$tarball" "$tgz" || die "download failed"
actual="sha512-$(openssl dgst -sha512 -binary "$tgz" | openssl base64 -A)"
[ "$actual" = "$integrity" ] || die "integrity mismatch (registry says $integrity, got $actual); nothing installed"

# Members go to files via stdout (no temp directory); tar reads the archive from a /tmp file, never from a C: path.
tar -xzOf "$tgz" package/SHA256SUMS > "$sums" 2>/dev/null || die "package has no SHA256SUMS"
new="$dir/dng-new-$$"
trap 'rm -f "$meta" "$tgz" "$sums" "$new" "$new.sig"' EXIT
tar -xzOf "$tgz" "package/$exe" > "$new" 2>/dev/null || die "package has no $exe"
tar -xzOf "$tgz" "package/$exe.sig" > "$new.sig" 2>/dev/null || die "package has no $exe.sig"
for pair in "$exe:$new" "$exe.sig:$new.sig"; do
  name=${pair%%:*}; file=${pair#*:}
  want=$(awk -v n="$name" '{f=$2; sub(/^\*/,"",f); if (f==n) print $1}' "$sums")
  got=$(sha256sum "$file" | awk '{print $1}')
  [ -n "$want" ] && [ "$want" = "$got" ] || die "SHA256SUMS mismatch for $name; nothing installed"
done

chmod +x "$new"
# verify under a temporary name first, so a failed check never touches an existing good install
if ! "$new" toolchain verify "$new" >/dev/null; then
  rm -f "$new" "$new.sig"
  die "the downloaded binary failed 'dng toolchain verify'; it was deleted, nothing installed"
fi
mv -f "$new.sig" "$dir/$exe.sig"
mv -f "$new" "$dir/$exe"
echo "installed $dir/$exe ($("$dir/$exe" --version))"
case ":$PATH:" in
  *":$dir:"*) ;;
  *) echo "add it to your PATH, e.g. put this in ~/.profile (this script does not edit it):"
     echo "  export PATH=\"$dir:\$PATH\"" ;;
esac
