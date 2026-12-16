#!/usr/bin/env bash
set -euo pipefail

repo_root=$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")/.." && pwd)
version=${1:-}
output_dir=${2:-"$repo_root/dist"}
maintainer_name=${WCENTER_MAINTAINER_NAME:-HryGan404}

if [[ -z $version ]]; then
    version=$(sed -n 's/^version = "\(.*\)"$/\1/p' "$repo_root/Cargo.toml" | head -n 1)
fi

if [[ ! $version =~ ^[0-9]+\.[0-9]+\.[0-9]+$ ]]; then
    echo "invalid package version: $version" >&2
    exit 2
fi

if [[ $(rustc -vV | sed -n 's/^host: //p') != x86_64-unknown-linux-gnu ]]; then
    echo "deb packaging requires an x86_64 Linux host" >&2
    exit 2
fi

if [[ -n ${WCENTER_MAINTAINER_EMAIL:-} ]]; then
    maintainer="$maintainer_name:$WCENTER_MAINTAINER_EMAIL"
else
    maintainer=$(git config user.name):$(git config user.email)
fi
if [[ ! $maintainer =~ ^[^:]+:[^[:space:]@]+@[^[:space:]@]+$ ]]; then
    echo "WCENTER_MAINTAINER_EMAIL or a valid git user.name/user.email is required for deb Maintainer" >&2
    exit 2
fi

staging=$(mktemp -d)
trap 'rm -rf -- "$staging"' EXIT

mkdir -p \
    "$staging/DEBIAN" \
    "$staging/usr/bin" \
    "$staging/usr/share/applications" \
    "$staging/usr/share/doc/wcenter"
find "$staging" -type d -exec chmod 0755 {} +

install -Dm755 "$repo_root/target/release/wcenter" "$staging/usr/bin/wcenter"
install -Dm644 "$repo_root/packaging/wcenter.desktop" "$staging/usr/share/applications/wcenter.desktop"
install -Dm644 -t "$staging/usr/share/icons/hicolor/scalable/apps" "$repo_root"/packaging/icons/wcenter*-symbolic.svg
install -Dm644 "$repo_root/README.md" "$staging/usr/share/doc/wcenter/README.md"
install -Dm644 "$repo_root/README.zh-CN.md" "$staging/usr/share/doc/wcenter/README.zh-CN.md"
install -Dm644 "$repo_root/LICENSE" "$staging/usr/share/doc/wcenter/LICENSE"
install -Dm644 "$repo_root/packaging/copyright" "$staging/usr/share/doc/wcenter/copyright"

installed_size=$(du -sk "$staging" | cut -f1)
cat >"$staging/DEBIAN/control" <<EOF
Package: wcenter
Version: $version
Architecture: amd64
Maintainer: $maintainer
Installed-Size: $installed_size
Depends: libgtk-3-0, libayatana-appindicator3-1, libayatana-indicator3-7, libdbusmenu-gtk3-4, libdbusmenu-glib4, libglib2.0-0, libdbus-1-3, libx11-6, libc6 (>= 2.35), libgcc-s1, libstdc++6
Section: utils
Priority: optional
Homepage: https://github.com/HryGan404/wcenter
Description: Center the current X11 window with a fixed shortcut
 wcenter centers the current X11 window in its usable Work area without
 resizing it. It provides a fixed Ctrl+Alt+C Trigger, Pause/Resume,
 desktop-session Autostart, and a StatusNotifier tray when available.
EOF

mkdir -p "$output_dir"
output="$output_dir/wcenter_${version}_amd64.deb"
dpkg-deb --root-owner-group --build "$staging" "$output"

