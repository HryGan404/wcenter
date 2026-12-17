# Verify Windows before a supported release

> Superseded by [ADR-0010](0010-publish-both-platforms-together.md).

Windows 11 x64 becomes a Supported platform only after native Windows CI and a
human acceptance run on a physical Windows 11 x64 desktop. Until both pass,
Windows may produce internal CI artifacts but not a public Supported **Release
artifact** or a README support claim. This preserves the definition of Supported
platform when the current development environment can build but cannot exercise
hardware, keyboard, shell, DPI, permissions, or display topology.

Human acceptance must cover classic Win32 and modern/UWP applications; Windows
Explorer windows; maximized, full-screen, minimized, dialogs, shell surfaces,
snap layouts, elevated windows, and an unresponsive target; the fixed Trigger
including Caps Lock and Num Lock variants, conflict failure, Pause retention,
and no input replay; one and multiple displays with different scale factors and
taskbar configurations; Work-area exclusion of the taskbar; outer-frame
centering within two pixels; preserving size, Z order, and activation; Explorer
restart tray recovery; duplicate start, CLI control, single instance isolation,
Autostart repair and uninstall cleanup; log rotation and privacy; the portable
executable and per-user MSI from both terminal and Explorer; and the expected
unsigned SmartScreen warning. Coordinate coverage must also confirm that the
Windows adapter's translation from DWM outer-frame screen coordinates to
`SetWindowPos` coordinates preserves the 2 px contract, including negative
coordinates and displays with different scale factors.

## Considered Options

- **Publish an unverified Windows preview in the GitHub Release:** provides a
  download sooner, but makes the existing Supported/Best-effort language
  ambiguous and encourages users to treat a build as validated.
- **Declare support after CI only:** checks source and packaging, but cannot
  verify interactive desktop behavior.
- **Require physical Windows acceptance:** delays release, but provides the
  evidence required by the product's definition of support.

## Consequences

Development can proceed on Ubuntu through shared tests, Windows-aware
compilation, and hosted Windows CI. A human tester still needs a Windows 11 x64
machine for the final compatibility gate. Failed or incomplete acceptance keeps
Windows labeled as a **Windows build**, and the public documentation must state
which checks remain unverified.
