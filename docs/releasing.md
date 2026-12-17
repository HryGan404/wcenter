# Releasing wcenter

A `v<semver>` tag whose version exactly matches `Cargo.toml` publishes the
Supported Linux release, `wcenter_<version>_amd64.deb`, accompanied by
`SHA256SUMS`. Windows builds use a separate promotion workflow after physical
acceptance. The tag-triggered Linux Release does not wait for that build.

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
creates the GitHub Release. If the Release already exists, the workflow verifies
that its asset set is exactly the version-matched Linux deb and `SHA256SUMS`
(optionally `release-notes.md`), and that downloaded files and checksums match
the local build. Extra assets, including another version's deb, fail the
workflow. It never replaces Linux assets. If the tag, crate version, README
download example, or changelog section disagree, the workflow fails before
publishing.

Users install the deb with:

```bash
sudo apt install ./wcenter_0.1.1_amd64.deb
wcenter --version
```

The hosted `ubuntu-22.04` runner is deprecated by GitHub. It is currently usable
but must be replaced before GitHub's 2027-04-17 retirement date.

## Windows packaging checks

Run [host verification](verification.md) before packaging. Native Windows CI
builds the candidate in `dist/` and runs the CLI checks on that executable.
WiX generates a new ProductCode for every build. The lifecycle test installs
a separate fixture from `target/windows-msi-integration/first/`, upgrades to the
candidate, and uninstalls it. It requires a clean, disposable Windows profile.
The fixture build must leave the candidate hash unchanged.

## Windows promotion

The same tag workflow also creates an internal Windows build from
`windows-build-internal`, but never attaches that build to the tag Release. The
Linux Release job and publisher do not depend on the Windows job succeeding.

After a human completes
[the physical acceptance matrix](windows-11-physical-acceptance.md), commit the
completed record to a later `main` commit and dispatch the `Windows promotion`
workflow with the release tag and repository-relative record path. Update both
README support sections as part of that promotion change; the workflow refuses
to publish Windows artifacts unless both READMEs explicitly claim Windows 11
x64 support. Before acceptance, tag and Windows build workflows refuse public
support wording and require both READMEs to retain the unverified Windows
status. The workflow
selects the latest successful tag-triggered Release run for the dereferenced tag
commit, downloads its internal Windows artifact, checks the completed record,
the checksum manifest, and internal build manifest, and only then uploads the
exe, MSI, checksum manifest, and build manifest to the existing GitHub Release.

The Ubuntu promotion job validates PE and MSI structure and artifact hashes
offline. Only the native Windows build job executes the candidate.

This second phase is authorized through the protected `release` environment.
The workflow verifies the tag run's Windows job conclusion and unexpired
artifact, then uploads Windows assets only when none exist. Re-running it
verifies the same Windows assets byte-for-byte instead of replacing them, and
rewrites the Windows section of the release notes idempotently. It never touches
Linux assets. The internal artifact uses one flat `dist` root for the exe, MSI,
checksum manifest, and build manifest; promotion downloads it to `dist` so those
exact names remain stable. Do not run it merely because hosted Windows CI passed.

## AppImage

AppImage is intentionally not part of the first release. `appimagetool` requires
an icon in the AppDir, while the repository has no approved icon asset. The
icon candidates in `/tmp` are review previews, not release assets. AppImage
support will be added only after an icon is approved and committed.
