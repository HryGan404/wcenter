#!/bin/sh
set -eu

repo_root=$(CDPATH= cd -- "$(dirname -- "$0")/.." && pwd)

if rustup target list --installed | rg --quiet '^x86_64-pc-windows-gnu$'; then
    cargo check \
        --manifest-path "$repo_root/Cargo.toml" \
        --target x86_64-pc-windows-gnu \
        --all-targets \
        --locked
fi

probe_dir=$(mktemp -d "${TMPDIR:-/tmp}/wcenter-windows-shared.XXXXXX")
trap 'rm -rf "$probe_dir"' EXIT HUP INT TERM

mkdir -p "$probe_dir/src"
cat >"$probe_dir/Cargo.toml" <<EOF
[package]
name = "wcenter-windows-shared-probe"
version = "0.0.0"
edition = "2024"
rust-version = "1.85"
publish = false

[lib]
path = "src/lib.rs"

[dependencies]
thiserror = "2"
EOF

cat >"$probe_dir/src/lib.rs" <<'EOF'
#![allow(dead_code)]

#[path = "application.rs"]
pub mod application;
#[path = "cli.rs"]
pub mod cli;
pub mod effects {
    #[path = "autostart.rs"]
    pub mod autostart;
    #[path = "diagnostics.rs"]
    pub mod diagnostics;
}
#[path = "platform.rs"]
pub mod platform;
#[path = "system.rs"]
pub mod system;
EOF

ln -s "$repo_root/src/application.rs" "$probe_dir/src/application.rs"
ln -s "$repo_root/src/cli.rs" "$probe_dir/src/cli.rs"
ln -s "$repo_root/src/effects" "$probe_dir/src/effects"
ln -s "$repo_root/src/effects.rs" "$probe_dir/src/effects.rs"
ln -s "$repo_root/src/platform.rs" "$probe_dir/src/platform.rs"
ln -s "$repo_root/src/system.rs" "$probe_dir/src/system.rs"

cargo check \
    --manifest-path "$probe_dir/Cargo.toml" \
    --target-dir "$repo_root/target/windows-shared-probe" \
    --offline \
    --lib

for shared_source in \
    application.rs \
    cli.rs \
    effects.rs \
    effects/autostart.rs \
    effects/diagnostics.rs \
    platform.rs \
    system.rs
do
    if rg --quiet 'std::os::unix|std::os::fd|libc::|\bdbus\b|\bgtk\b|appindicator|x11rb' \
        "$repo_root/src/$shared_source"
    then
        echo "Unix-only reference found in shared module: src/$shared_source" >&2
        exit 1
    fi
done

echo "Windows shared-core probe passed"
