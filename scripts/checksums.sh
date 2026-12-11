#!/usr/bin/env bash
set -euo pipefail

repo_root=$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")/.." && pwd)

if [[ ! -d $repo_root/dist ]]; then
    echo "dist directory does not exist; build the deb first" >&2
    exit 2
fi

cd "$repo_root/dist"
shopt -s nullglob
debs=(./*.deb)
if ((${#debs[@]} == 0)); then
    echo "no deb files found in $repo_root/dist" >&2
    exit 2
fi
sha256sum "${debs[@]}" >SHA256SUMS
sha256sum -c SHA256SUMS
