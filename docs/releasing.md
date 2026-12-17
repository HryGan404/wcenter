# Releasing wcenter

A single `v<major>.<minor>.<patch>` tag publishes both supported platforms.
[CI](../.github/workflows/ci.yml) and [Release](../.github/workflows/release.yml)
use the same [Ubuntu](../.github/actions/build-linux/action.yml) and
[Windows](../.github/actions/build-windows/action.yml) build steps.

| Platform | Files |
| --- | --- |
| Ubuntu | `wcenter_<version>_amd64.deb` |
| Windows | `wcenter-<version>-windows-x64.exe`, `wcenter-<version>-windows-x64.msi` |
| Both | `SHA256SUMS` lists all three packages |

## Compatibility

- **Supported:** Windows 11 x64. The portable executable and per-user MSI are
  unsigned. Disclose the possible Microsoft Defender SmartScreen warning in
  release notes. The CI-only Windows JSON manifest records version, WiX and file hashes.
- **Supported:** Ubuntu 22.04 x86_64. The release is built on the
  `ubuntu-22.04` runner, installed and tested there before publishing.
  Physical X11 acceptance has passed on an Ubuntu 22.04/Xorg target machine.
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
./scripts/checksums.sh  # deb only, as in the Ubuntu build job
```

The deb is written to `dist/`, which is ignored by Git. The checks validate its
control fields, declared dependencies, ELF package ownership, key runtime
libraries, installed paths, directory and file modes, Desktop Entry, and
[CLI behavior](../scripts/check-cli.py).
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

1. Update the package version in `Cargo.toml` and refresh `Cargo.lock`.
   Optionally add a matching `## [<version>]` section to `CHANGELOG.md` for
   curated release notes. The READMEs link to the latest release and use
   version-independent download commands.
2. Merge the change to `main` after CI passes.
3. Push the matching annotated tag `v<major>.<minor>.<patch>`.
4. Approve the `release` GitHub Environment deployment.

The release environment supplies the Debian maintainer email. Its approval
gates the combined release through the Ubuntu job. Both native jobs must
pass. No separate platform approval or desktop record is required.
[Version validation](../scripts/check-release-version.sh) checks the tag,
crate and lockfile. Without a matching changelog entry the script generates
notes with a link to changes since the previous version tag, or to the tag's
commit history for a first release. It adds the unsigned Windows warning
and checksum guidance if missing.

[Publishing](../scripts/publish-release.sh) verifies all six CI inputs,
including the Ubuntu checksum, `windows-x64-SHA256SUMS` and
`windows-x64-build.json`. It stages the three verified packages and
generates a shared `SHA256SUMS` in a separate directory. The original CI
artifacts remain unchanged. The job creates a draft, requires exactly four
assets and compares every downloaded file byte for byte before publishing.
The draft body must match the generated
notes, allowing differences in line endings and trailing newlines. Review
and resolve any discrepancy before retrying. Retry the publish job with the original
artifacts. WiX allocates a new ProductCode on rebuild. A different, extra or
missing file fails verification and requires investigation. The script never
overwrites a published file.

The hosted `ubuntu-22.04` runner is deprecated by GitHub. It is currently usable
but must be replaced before GitHub's 2027-04-17 retirement date.

## Windows packaging checks

Run [host verification](verification.md) before packaging. Native Windows CI
builds the candidate in `dist/` and runs the CLI checks on that executable.
WiX generates a new ProductCode for every build. The lifecycle test installs
a separate fixture from `target/windows-msi-integration/first/`, upgrades to the
candidate, and uninstalls it. It requires a clean, disposable Windows profile.
The fixture build must leave the candidate hash unchanged.

## AppImage

AppImage is intentionally not part of the first release. `appimagetool` requires
an icon in the AppDir, while the repository has no approved icon asset. The
icon candidates in `/tmp` are review previews, not release assets. AppImage
support will be added only after an icon is approved and committed.
