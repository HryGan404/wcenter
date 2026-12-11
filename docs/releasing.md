# Releasing wcenter

No GitHub Release has been published yet. Once the release prerequisites below
are configured, a `v<semver>` tag whose version exactly matches `Cargo.toml`
publishes `wcenter_<version>_amd64.deb`, accompanied by `SHA256SUMS`.

## Compatibility

- **Supported:** Ubuntu 22.04 x86_64. The release is built on the
  `ubuntu-22.04` runner and checked there. The generated 0.1.0 deb has passed
  local package checks. The release workflow is configured to install and
  execute the package before publishing. Physical X11 acceptance has also
  passed on an Ubuntu 22.04/Xorg target machine.
- **Best-effort:** Ubuntu 24.04 and 26.04 x86_64. Newer releases normally
  satisfy the older glibc baseline, and `libgtk-3-0t64` provides
  `libgtk-3-0`, but these systems have not been verified.
- **Not supported:** non-Ubuntu distributions, non-x86_64 architectures,
  Wayland behavior, and packages requiring package signing.

The deb declares runtime dependencies on GTK 3, Ayatana AppIndicator, GLib,
D-Bus, X11, glibc, libgcc, and the C++ runtime. Package checks map the packaged
binary's ELF libraries to installed packages, verify the key runtime libraries,
and confirm that the known direct package dependencies are declared by the deb.
The deb does not automatically enable Autostart, launch wcenter, or create a
service.

## Build and check locally

On Ubuntu 22.04 x86_64 with Rust 1.85.0 and the native GTK/X11 development
packages:

```bash
cargo build --release --locked
./scripts/package-deb.sh
./scripts/check-deb.sh
./scripts/checksums.sh
```

The deb is written to `dist/`, which is ignored by Git. The checks validate its
control fields, declared dependencies, ELF package ownership, key runtime
libraries, installed paths, directory and file modes, Desktop Entry, and
`wcenter --version`.
Existing Rust tests cover the application behavior; real X11 and tray behavior
remain manual checks.

## Publish

Before the first release:

1. Create a protected GitHub Environment named `release` and configure its
   required reviewers, plus the environment secret
   `WCENTER_MAINTAINER_EMAIL`. The deb needs a Debian-style Maintainer address,
   while GitHub-hosted runners do not have a repository-local Git identity.
   The maintainer name defaults to `HryGan404` and can be overridden with
   repository variable `WCENTER_MAINTAINER_NAME`. CI uses repository variable
   `WCENTER_MAINTAINER_EMAIL` when configured and otherwise builds with the
   non-routable placeholder `release-engineering@wcenter.invalid`.
2. Ensure Actions may use the `ubuntu-22.04` runner and the release runner has
   network access to install the declared test and packaging dependencies.

For each release:

1. Update `Cargo.toml`, `Cargo.lock`, the matching section in `CHANGELOG.md`,
   and the version-qualified install examples in both READMEs.
2. Merge the change to `main` after CI passes.
3. Push the matching annotated tag, for example `v0.1.0`.
4. Approve the `release` GitHub Environment deployment.

The release workflow rebuilds from the locked inputs on Ubuntu 22.04, runs the
same checks, installs and executes the deb, creates `SHA256SUMS`, and only then
creates the GitHub Release. It never overwrites an existing Release. If the tag,
crate version, README download example, or changelog section disagree, the
workflow fails before publishing.

Users install the deb with:

```bash
sudo apt install ./wcenter_0.1.0_amd64.deb
wcenter --version
```

The hosted `ubuntu-22.04` runner is deprecated by GitHub. It is currently usable
but must be replaced before GitHub's 2027-04-17 retirement date.

## AppImage

AppImage is intentionally not part of the first release. `appimagetool` requires
an icon in the AppDir, while the repository has no approved icon asset. The
icon candidates in `/tmp` are review previews, not release assets. AppImage
support will be added only after an icon is approved and committed.
