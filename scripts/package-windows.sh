#!/bin/sh
set -eu

repo_root=$(CDPATH= cd -- "$(dirname -- "$0")/.." && pwd)
host_target=$(rustc -vV | sed -n 's/^host: //p')
default_target=x86_64-pc-windows-gnu
case $host_target in
    x86_64-pc-windows-*) default_target=$host_target ;;
esac
target=${WCENTER_WINDOWS_TARGET:-$default_target}
wix_version=$(tr -d '[:space:]' <"$repo_root/packaging/windows/WIX_VERSION")
version=$(sed -n 's/^version = "\(.*\)"$/\1/p' "$repo_root/Cargo.toml" | head -n 1)
product_code=${WCENTER_PRODUCT_CODE:-}
case $product_code in
    "") product_code="*" ;;
    "*") ;;
    \{*\}) ;;
    *) echo "WCENTER_PRODUCT_CODE must be * or a brace-delimited GUID" >&2; exit 2 ;;
esac
dist="$repo_root/dist"
build_dir="$repo_root/target/windows-packaging"
exe_name="wcenter-${version}-windows-x64.exe"
msi_name="wcenter-${version}-windows-x64.msi"
helper_name="wcenter-installer.exe"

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
install -m 0755 "$repo_root/target/$target/release/wcenter-installer.exe" "$build_dir/$helper_name"
# WiX reads paths inside the XML without Git Bash argument conversion.
source_dist=$(cygpath -m "$dist")
source_build=$(cygpath -m "$build_dir")
sed \
    -e "s|@WCENTER_VERSION@|$version|g" \
    -e "s|@WCENTER_PRODUCT_CODE@|$product_code|g" \
    -e "s|@WCENTER_EXE@|$source_dist/$exe_name|g" \
    -e "s|@WCENTER_INSTALLER_HELPER@|$source_build/$helper_name|g" \
    "$repo_root/packaging/windows/wcenter.wxs.in" >"$build_dir/wcenter.wxs"

candle.exe -nologo -arch x64 -out "$build_dir/wcenter.wixobj" "$build_dir/wcenter.wxs"
light.exe \
    -nologo \
    -ext WixUIExtension \
    -ext WixUtilExtension \
    -out "$dist/$msi_name" \
    "$build_dir/wcenter.wixobj"

(
    cd "$dist"
    # Git Bash marks binary inputs with '*'; the release manifest uses two spaces.
    sums=$(sha256sum "$exe_name" "$msi_name")
    printf '%s\n' "$sums" | sed 's/ \*/  /' >windows-x64-SHA256SUMS
)
python3 "$repo_root/scripts/check-windows-artifacts.py" \
    --dist "$dist" \
    --version "$version" \
    --check-cli \
    --write-manifest
if test "$product_code" != "*" && test -n "${GITHUB_ENV:-}"; then
    printf 'WCENTER_PRODUCT_CODE=%s\n' "$product_code" >>"$GITHUB_ENV"
fi
