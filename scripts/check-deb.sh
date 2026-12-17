#!/usr/bin/env bash
set -euo pipefail

repo_root=$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")/.." && pwd)
version=${1:-$(sed -n 's/\r$//;s/^version = "\(.*\)"$/\1/p' "$repo_root/Cargo.toml" | head -n 1)}
deb=$repo_root/dist/wcenter_${version}_amd64.deb

test -f "$deb"
dpkg-deb --info "$deb" >/dev/null

contents=$(dpkg-deb --contents "$deb")
for directory in \
    ./ \
    ./usr/ \
    ./usr/bin/ \
    ./usr/share/ \
    ./usr/share/applications/ \
    ./usr/share/doc/ \
    ./usr/share/doc/wcenter/; do
    grep -Eq "^drwxr-xr-x .* $directory$" <<<"$contents" || {
        echo "unexpected directory mode for $directory" >&2
        exit 1
    }
done

grep -Eq '^-rwxr-xr-x .* ./usr/bin/wcenter$' <<<"$contents"
grep -Eq '^-rw-r--r-- .* ./usr/share/applications/wcenter.desktop$' <<<"$contents"
grep -Eq '^-rw-r--r-- .* ./usr/share/doc/wcenter/README\.md$' <<<"$contents"
grep -Eq '^-rw-r--r-- .* ./usr/share/doc/wcenter/README\.zh-CN\.md$' <<<"$contents"
grep -Eq '^-rw-r--r-- .* ./usr/share/doc/wcenter/LICENSE$' <<<"$contents"
grep -Eq '^-rw-r--r-- .* ./usr/share/doc/wcenter/copyright$' <<<"$contents"

package=$(dpkg-deb --field "$deb" Package)
architecture=$(dpkg-deb --field "$deb" Architecture)
package_version=$(dpkg-deb --field "$deb" Version)
maintainer=$(dpkg-deb --field "$deb" Maintainer)
dependencies=$(dpkg-deb --field "$deb" Depends)
homepage=$(dpkg-deb --field "$deb" Homepage)
description=$(dpkg-deb --field "$deb" Description)
installed_size=$(dpkg-deb --field "$deb" Installed-Size)

test "$package" = wcenter
test "$architecture" = amd64
test "$package_version" = "$version"
[[ $maintainer =~ ^[^:]+:[^[:space:]@]+@[^[:space:]@]+$ ]]
[[ $installed_size =~ ^[1-9][0-9]*$ ]]
test "$homepage" = https://github.com/HryGan404/wcenter
grep -Fq 'fixed shortcut' <<<"$description"

for dependency in \
    libgtk-3-0 \
    libayatana-appindicator3-1 \
    libayatana-indicator3-7 \
    libdbusmenu-gtk3-4 \
    libdbusmenu-glib4 \
    libglib2.0-0 \
    libdbus-1-3 \
    libx11-6 \
    'libc6 (>= 2.35)' \
    libgcc-s1 \
    libstdc++6; do
    grep -Fq "$dependency" <<<"$dependencies" || {
        echo "missing dependency: $dependency" >&2
        exit 1
    }
done

desktop=$(mktemp --suffix=.desktop)
trap 'rm -f -- "$desktop"' EXIT
dpkg-deb --fsys-tarfile "$deb" | tar -xOf - ./usr/share/applications/wcenter.desktop >"$desktop"
desktop-file-validate "$desktop"
grep -Fxq 'Name=Wcenter' "$desktop"
grep -Fxq 'Icon=wcenter-symbolic' "$desktop"

extract=$(mktemp -d)
trap 'rm -rf -- "$extract" "$desktop"' EXIT
dpkg-deb --extract "$deb" "$extract"

for icon in wcenter-symbolic wcenter-graphite-symbolic wcenter-white-symbolic; do
    cmp "$repo_root/packaging/icons/$icon.svg" "$extract/usr/share/icons/hicolor/scalable/apps/$icon.svg"
done

binary=$extract/usr/bin/wcenter
python3 "$repo_root/scripts/check-cli.py" "$binary" "$version"

while read -r library; do
    case $library in
        linux-vdso.so.1|ld-linux-x86-64.so.2)
            continue
            ;;
    esac
    dpkg -S "$library" >/dev/null 2>&1 || {
        echo "ELF dependency $library is not owned by an installed package" >&2
        exit 1
    }
done < <(ldd "$binary" | awk '/=> \// {print $1}')

required_libraries=(
    libayatana-appindicator3.so.1
    libgtk-3.so.0
    libgobject-2.0.so.0
    libglib-2.0.so.0
    libdbus-1.so.3
    libgcc_s.so.1
    libc.so.6
)
ldd_output=$(ldd "$binary")
for library in "${required_libraries[@]}"; do
    grep -Fq "$library =>" <<<"$ldd_output" || {
        echo "packaged binary does not resolve $library" >&2
        exit 1
    }
done
