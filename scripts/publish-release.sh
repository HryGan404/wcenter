#!/usr/bin/env bash
set -euo pipefail

tag=${1:?expected release tag}
[[ $tag =~ ^v[0-9]+\.[0-9]+\.[0-9]+$ ]] || exit 2
version=${tag#v}
deb="wcenter_${version}_amd64.deb"
files=("$deb" SHA256SUMS "wcenter-$version-windows-x64.exe"
       "wcenter-$version-windows-x64.msi" windows-x64-SHA256SUMS windows-x64-build.json)
tmp=$(mktemp -d)
trap 'rm -rf -- "$tmp"' EXIT
printf '%s\n' "${files[@]}" | sort > "$tmp/expected"
find packages -mindepth 1 -maxdepth 1 -printf '%f\n' | sort > "$tmp/local"
diff -u "$tmp/expected" "$tmp/local"
(cd packages && sha256sum "./$deb" | diff -u SHA256SUMS -)
python3 scripts/check-windows-artifacts.py --dist packages --version "$version"
notes=dist/release-notes.md
test -s "$notes"

if ! gh release view "$tag" >/dev/null; then
    gh release create "$tag" --verify-tag --draft --title "wcenter $version" \
        --notes-file "$notes" "${files[@]/#/packages/}"
fi
gh release view "$tag" --json assets --jq '.assets[].name' | sort > "$tmp/actual"
diff -u "$tmp/expected" "$tmp/actual"
gh release download "$tag" --dir "$tmp/download"
for file in "${files[@]}"; do
    cmp "packages/$file" "$tmp/download/$file"
done
draft=$(gh release view "$tag" --json isDraft --jq .isDraft)
if [[ $draft == true ]]; then
    # GitHub and gh may normalize line endings and trailing newlines.
    expected=$(sed 's/\r$//' "$notes")
    actual=$(gh release view "$tag" --json body --jq .body | sed 's/\r$//')
    if [[ -z $actual || $actual != "$expected" ]]; then
        echo "Draft notes for $tag differ from $notes. Review the draft before publishing." >&2
        exit 1
    fi
    gh release edit "$tag" --draft=false
fi
