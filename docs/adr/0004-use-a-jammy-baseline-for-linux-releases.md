# Use an Ubuntu 22.04 baseline for Linux releases

We will build Linux release artifacts only on Ubuntu 22.04 x86_64 with Rust
1.85.0 and the committed `Cargo.lock`, and publish one deb rather than separate
packages for each Ubuntu release. Ubuntu 22.04 is the supported target and
package baseline; Ubuntu 24.04 and 26.04 are best-effort because a binary built
against an older glibc can usually run on newer releases, while the GTK t64
package rename is resolved by its versioned `Provides: libgtk-3-0`.

The deb declares its GTK, Ayatana, D-Bus Menu, GLib, D-Bus, X11, glibc, libgcc,
and C++ runtime packages and lets their package metadata cover the remaining
transitive libraries. It installs the executable, Desktop Entry, README,
license, and Debian copyright file but does not run post-install scripts,
create a service, or change the user's Autostart. Uninstalling the deb does not
remove the user's managed Autostart entry.

## Considered Options

- **Separate deb files for 22.04, 24.04, and 26.04:** this is the packaging
  practice used by larger projects, but requires a larger release matrix and
  contradicts the current lightweight validation scope.
- **Packaging GTK into an AppImage:** this reduces host-library assumptions but
  substantially increases size and runtime resource complexity.

## Consequences

The same deb may work on newer Ubuntu releases, but that is not a compatibility
promise. Release verification is deliberately limited to package structure,
ELF dependency mapping, desktop-entry validation, version execution, and the
existing Rust tests on the 22.04 baseline. Physical X11 behavior and tray
interaction have been verified manually on the target machine. The hosted
`ubuntu-22.04` runner is
deprecated by GitHub and must be replaced before its 2027-04-17 retirement.
AppImage delivery waits for a reviewed icon asset because the current AppImage
tool requires one.
