#!/bin/sh
set -eu

repo_root=$(CDPATH= cd -- "$(dirname -- "$0")/.." && pwd)
target=${WCENTER_WINDOWS_TARGET:-x86_64-pc-windows-gnu}
wix_version=$(tr -d '[:space:]' <"$repo_root/packaging/windows/WIX_VERSION")
version=$(sed -n 's/^version = "\(.*\)"$/\1/p' "$repo_root/Cargo.toml" | head -n 1)
dist="$repo_root/dist"
build_dir="$repo_root/target/windows-packaging"
exe_name="wcenter-${version}-windows-x64.exe"
msi_name="wcenter-${version}-windows-x64.msi"

command -v candle.exe >/dev/null
command -v light.exe >/dev/null
test "$wix_version" = "3.14.1"
"$repo_root/scripts/check-windows-msi.sh"

mkdir -p "$dist" "$build_dir"
cargo build \
    --manifest-path "$repo_root/Cargo.toml" \
    --target "$target" \
    --release \
    --locked

install -m 0755 "$repo_root/target/$target/release/wcenter.exe" "$dist/$exe_name"
helper_base64=$(iconv -f UTF-8 -t UTF-16LE "$repo_root/packaging/windows/Invoke-WcenterInstaller.ps1" | base64 -w 0)
sed \
    -e "s|@WCENTER_VERSION@|$version|g" \
    -e "s|@WCENTER_EXE@|$dist/$exe_name|g" \
    -e "s|@WCENTER_INSTALLER_HELPER_BASE64@|$helper_base64|g" \
    "$repo_root/packaging/windows/wcenter.wxs.in" >"$build_dir/wcenter.wxs"

candle.exe -nologo -arch x64 -out "$build_dir/wcenter.wixobj" "$build_dir/wcenter.wxs"
light.exe \
    -nologo \
    -ext WixUIExtension \
    -ext WixUtilExtension \
    -out "$dist/$msi_name" \
    "$build_dir/wcenter.wixobj"

sha256sum "$dist/$exe_name" "$dist/$msi_name" >"$dist/SHA256SUMS"
