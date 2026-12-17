# Ship native Windows artifacts with user-scoped state

> The physical release requirement is superseded by [ADR-0010](0010-publish-both-platforms-together.md).

Windows 11 x64 support will ship as an unsigned portable
`wcenter-<version>-windows-x64.exe` and an unsigned per-user
`wcenter-<version>-windows-x64.msi`. The MSI is built with a pinned WiX 3.x
toolchain. The installer uses the current user's LocalAppData and Start menu,
requires no elevation, and removes the wcenter-managed Autostart value on
uninstall. Both forms may enable Autostart; the setting stores the current
absolute executable path in
`HKCU\Software\Microsoft\Windows\CurrentVersion\Run` under the unique value name
`wcenter`, with a stable ownership marker, and refuses to modify an unmanaged
value with that name.

The tray contains only `Pause`/`Resume`, `Autostart`, and `Quit`. Windows
diagnostics use `%LOCALAPPDATA%\wcenter\logs\wcenter.log` with the existing
1 MiB rotation and one retained prior log. The public CLI output and exit codes
remain shared across Platforms; the named-pipe control protocol remains
internal. Windows requires Rust 1.85 compatibility, uses native Win32/WinRT
APIs for window behavior with no GTK or web runtime, and is built and exercised
on GitHub's native Windows CI before human Windows 11 acceptance.

The first Windows release uses the system `IDI_APPLICATION` icon as its
**Fallback icon** rather than introducing an unreviewed product icon. Windows
requires a valid icon handle for a notification-area item, so the app loads the
shared system icon explicitly; it must not recreate the Ubuntu tray's
terminal-derived visual. A reviewed product icon may replace the Fallback icon
in a later release.

## Considered Options

- **MSIX and StartupTask:** provides package identity and a managed startup
  extension, but adds signing, package identity, and distribution constraints
  that are not required by the first Windows release.
- **Machine-wide MSI or elevated daemon:** can support all users at once, but
  unnecessarily expands privilege and conflicts with the window-permission
  boundary.
- **Portable executable only:** is easy to verify, but does not provide the
  user-level installation and uninstall lifecycle expected by ordinary users.

## Consequences

An unsigned executable may trigger Microsoft Defender SmartScreen; downloads
must publish hashes and make this limitation explicit until Authenticode
signing is available. Only a single Windows instance runs per user session, and
different signed-in users do not contend for one another's Trigger or control
channel. A portable executable remains tied to its current path while
Autostart is enabled, matching the documented repair rule on Linux. A future
signed, Store, or MSIX distribution requires a new decision. A future WiX major
version change also requires a new decision or an explicit update to this one
and its pinned build checks.
