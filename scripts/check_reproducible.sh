#!/usr/bin/env bash

set -u

if [ "$#" -lt 1 ]; then
    echo "usage: $0 <dg-binary>" >&2
    exit 2
fi

repo_root="$(cd "$(dirname "$0")/.." && pwd)"
dg="$1"

if [ -x "${dg}.exe" ]; then
    dg="${dg}.exe"
elif [ -x "$dg" ]; then
    :
elif [ -x "${dg%.exe}.exe" ]; then
    dg="${dg%.exe}.exe"
else
    echo "binary not found: $dg" >&2
    exit 2
fi

case "$dg" in
    /*) ;;
    *) dg="$PWD/$dg" ;;
esac

dir1="$(mktemp -d)"
dir2="$(mktemp -d)"
dir3="$(mktemp -d)"
# guard (2026-12-04 incident): only remove what mktemp created
case "$dir1" in /tmp/?*|"${TMPDIR:-/tmp}"/?*) ;; *) echo "refuse: temp dir $dir1" >&2; exit 1 ;; esac
case "$dir2" in /tmp/?*|"${TMPDIR:-/tmp}"/?*) ;; *) echo "refuse: temp dir $dir2" >&2; exit 1 ;; esac
case "$dir3" in /tmp/?*|"${TMPDIR:-/tmp}"/?*) ;; *) echo "refuse: temp dir $dir3" >&2; exit 1 ;; esac
trap 'rm -rf "$dir1" "$dir2" "$dir3"' EXIT

sha256_file() {
    if command -v sha256sum >/dev/null 2>&1; then
        sha256sum "$1" | awk '{print $1}'
    elif command -v shasum >/dev/null 2>&1; then
        shasum -a 256 "$1" | awk '{print $1}'
    else
        echo "sha256 tool not found" >&2
        return 1
    fi
}

if [ -n "${DG_REPRO_OUT:-}" ]; then
    : > "$DG_REPRO_OUT"
fi

failed=0
cd "$repo_root" || exit 1

for file in tests/run/*.dg; do
    [ -e "$file" ] || continue
    base="$(basename "$file")"
    name="${base%.dg}"
    out1="$dir1/$name"
    out2="$dir2/$name"
    out3="$dir3/$name"

    if ! "$dg" build --release --target linux-x64 -o "$out1" "$file" >"$dir1/log" 2>&1; then tail -n 20 "$dir1/log";
        echo "DIFF $base (first build failed)"
        failed=1
        continue
    fi
    if ! "$dg" build --release --target linux-x64 -o "$out2" "$file" >"$dir1/log" 2>&1; then tail -n 20 "$dir1/log";
        echo "DIFF $base (second build failed)"
        failed=1
        continue
    fi

    cd "$repo_root/tests" || exit 1
    if ! "$dg" build --release --target linux-x64 -o "$out3" "run/$base" >"$dir1/log" 2>&1; then tail -n 20 "$dir1/log";
        cd "$repo_root" || exit 1
        echo "DIFF $base (different-CWD build failed)"
        failed=1
        continue
    fi
    cd "$repo_root" || exit 1

    hash1="$(sha256_file "$out1")" || exit 1
    hash2="$(sha256_file "$out2")" || exit 1
    hash3="$(sha256_file "$out3")" || exit 1

    if [ "$hash1" = "$hash2" ] && [ "$hash1" = "$hash3" ]; then
        echo "OK $base"
        if [ -n "${DG_REPRO_OUT:-}" ]; then
            printf '%s %s\n' "$name" "$hash1" >> "$DG_REPRO_OUT"
        fi
    else
        echo "DIFF $base"
        failed=1
    fi
done

exit "$failed"
