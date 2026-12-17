# Changelog

See [GitHub Releases](https://github.com/HryGan404/wcenter/releases) for all versions.
This file contains curated release notes.

## [Unreleased]

## [0.2.0] - 2026-12-17

### Added

- Use Wcenter on Windows 11 x64 to center the active window
  with `Ctrl+Alt+C`, pause or resume from the tray, and enable launch at sign-in.
  Choose the portable EXE or the per-user MSI. Both are unsigned and may
  trigger Microsoft Defender SmartScreen. Verify the download against
  `SHA256SUMS` before opening it.

### Changed

- Use a monochrome application icon and adapt the tray icon to the desktop theme.
- Display the product name as Wcenter. The `wcenter` command, package name,
  and installation paths stay the same.

## [0.1.1] - 2026-12-15

### Fixed

- Restore the tray icon automatically when the StatusNotifier watcher restarts,
  for example after unlocking the screen.

## [0.1.0] - 2026-12-11

Initial release.

- Center the Current window in its Work area with the fixed `Ctrl+Alt+C` Trigger.
- Provide Pause/Resume, status, quit, and managed desktop-session Autostart.
- Provide a StatusNotifier tray when a host is available.
- Prepare an Ubuntu 22.04 x86_64 deb with SHA256 checksums for release.
