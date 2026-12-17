#!/usr/bin/env bash
set -euo pipefail

repo_root=$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")/.." && pwd)
tag=${1:-${GITHUB_REF_NAME:-}}
version=$(sed -n 's/\r$//;s/^version = "\(.*\)"$/\1/p' "$repo_root/Cargo.toml" | head -n 1)
lockfile_version=$(awk '
    { sub(/\r$/, "") }
    /^\[\[package\]\]$/ { in_package = 1; next }
    in_package && /^name = "wcenter"$/ { found_name = 1; next }
    found_name && /^version = "/ {
        gsub(/^version = "|"$/, "")
        print
        exit
    }
    /^\[\[package\]\]$/ { in_package = 0 }
' "$repo_root/Cargo.lock")

if [[ ! $tag =~ ^v[0-9]+\.[0-9]+\.[0-9]+$ ]]; then
    echo "release tag must be v<semver>, got: ${tag:-<missing>}" >&2
    exit 2
fi
if [[ $tag != "v$version" ]]; then
    echo "release tag $tag does not match Cargo.toml version $version" >&2
    exit 2
fi
if [[ $lockfile_version != "$version" ]]; then
    echo "Cargo.lock version ${lockfile_version:-<missing>} does not match Cargo.toml version $version" >&2
    exit 2
fi

for file in README.md README.zh-CN.md; do
    if ! grep -Fq "wcenter_${version}_amd64.deb" "$repo_root/$file"; then
        echo "$file contains a stale release version; expected $version" >&2
        exit 2
    fi
    for ext in exe msi; do
        grep -Fq "wcenter-${version}-windows-x64.$ext" "$repo_root/$file" || {
            echo "$file is missing the Windows $ext for $version" >&2
            exit 2
        }
    done
    while IFS= read -r filename; do
        [[ $filename == "wcenter_${version}_amd64.deb" ||
           $filename == "wcenter-${version}-windows-x64."* ]] || {
            echo "$file contains a stale release version: $filename" >&2
            exit 2
        }
    done < <(grep -Eo 'wcenter_[0-9]+\.[0-9]+\.[0-9]+_amd64\.deb|wcenter-[0-9]+\.[0-9]+\.[0-9]+-windows-x64\.(exe|msi|\*)' "$repo_root/$file" | sort -u)
done

mkdir -p "$repo_root/dist"
notes="$repo_root/dist/release-notes.md"
awk -v heading="## [$version]" '
    index($0, heading) == 1 { found = 1 }
    found && /^## \[/ && index($0, heading) != 1 { exit }
    found { print }
    END { if (!found) exit 1 }
' "$repo_root/CHANGELOG.md" >"$notes" 2>/dev/null || {
    echo "CHANGELOG.md has no release section for $version" >&2
    exit 2
}

if ! grep -iwq unsigned "$notes" || ! grep -iwq SmartScreen "$notes" ||
   ! grep -Fq windows-x64-SHA256SUMS "$notes"; then
    cat >>"$notes" <<'EOF'

The Windows EXE and MSI are unsigned and may trigger Microsoft Defender
SmartScreen. Verify the download against `windows-x64-SHA256SUMS` before opening it.
EOF
fi
