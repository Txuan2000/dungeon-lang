#!/usr/bin/env bash

set -u

repo_root="$(cd "$(dirname "$0")/.." && pwd)"
cd "$repo_root" || exit 1

pattern='Command::new|std::process::Command|env::var|env::var_os|std::env::vars|home_dir|ureq|reqwest|TcpStream'
found=0

while IFS= read -r -d '' file; do
    case "$file" in
        */tests/*|*/dng/src/toolchain.rs) continue ;;
    esac

    while IFS=: read -r line text; do
        [ -n "$line" ] || continue
        printf '%s:%s:%s\n' "$file" "$line" "$text"
        found=1
    done < <(grep -nE -- "$pattern" "$file" 2>/dev/null)
done < <(find crates -type f -name '*.rs' -print0)

exit "$found"
