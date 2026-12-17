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

mkdir -p "$repo_root/dist"
notes="$repo_root/dist/release-notes.md"
: >"$notes"
if [[ -f "$repo_root/CHANGELOG.md" ]]; then
    awk -v heading="## [$version]" '
        index($0, heading) == 1 { found = 1 }
        found && /^## \[/ && index($0, heading) != 1 { exit }
        found { sub(/\r$/, ""); print }
    ' "$repo_root/CHANGELOG.md" >"$notes"
fi

if ! tail -n +2 "$notes" | grep '[^[:space:]]' >/dev/null; then
    repo_url="${GITHUB_SERVER_URL:-https://github.com}/${GITHUB_REPOSITORY:-HryGan404/wcenter}"
    previous=$(git -C "$repo_root" describe --tags --abbrev=0 --exclude "$tag" \
        --match 'v[0-9]*.[0-9]*.[0-9]*' HEAD 2>/dev/null || true)
    if [[ $previous =~ ^v[0-9]+\.[0-9]+\.[0-9]+$ ]]; then
        changes="[Changes since $previous]($repo_url/compare/$previous...$tag)"
    else
        changes="[Commit history]($repo_url/commits/$tag/)"
    fi
    printf '## Wcenter %s\n\n%s\n' "$version" "$changes" >"$notes"
fi

if ! grep -iwq unsigned "$notes" || ! grep -iwq SmartScreen "$notes" ||
   ! grep -Fwq SHA256SUMS "$notes"; then
    cat >>"$notes" <<'EOF'

The Windows EXE and MSI are unsigned and may trigger Microsoft Defender
SmartScreen. Verify the download against `SHA256SUMS` before opening it.
EOF
fi
