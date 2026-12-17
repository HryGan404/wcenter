# Use a shared core with native platform adapters

> The physical release requirement is superseded by [ADR-0010](0010-publish-both-platforms-together.md).

Wcenter will support Windows 11 as the same product as its existing Linux X11
implementation, while preserving the Current window, Centering, Work area, run
state, and control semantics in a shared core. Each Platform supplies native
adapters for window discovery, window movement, the Trigger, tray and
single-instance control; Windows will use Win32 `RegisterHotKey`, a named
mutex, and named pipes rather than attempting to carry X11, GTK, D-Bus, or XDG
assumptions onto Windows.

## Considered Options

- **Separate implementations or products:** isolates Platform details but
  duplicates user-visible policy and makes behavioral drift likely.
- **One cross-desktop toolkit for all Platforms:** could reduce adapter code,
  but does not remove the need for native window-system, Trigger, and
  single-instance implementations.
- **Emulate Linux service dependencies on Windows:** preserves implementation
  names but adds runtime dependencies without preserving the user contract.

## Consequences

Windows 11 x64 is a Supported platform only after its `.exe` and installer are
produced and physical Windows 11 acceptance is completed. A cross-built binary
or Linux-side tests provide build and policy evidence but not Platform support.
Windows does not promise to forward the Trigger to the Foreground window;
windows above wcenter's privilege integrity level are skipped without UAC
prompting. Windows uses `RegisterHotKey` with `MOD_NOREPEAT`; processes declare
Per-Monitor V2 DPI awareness, trust the Work area reported by
`GetMonitorInfoW`, and use `DwmGetWindowAttribute(DWMWA_EXTENDED_FRAME_BOUNDS)`
for outer geometry. Linux user-visible behavior remains a regression boundary
while Platform-specific vocabulary and adapters are allowed.

The shared centering formula remains authoritative: after a Windows placement,
the outer-frame center must land within the existing 2 px tolerance of the Work
area center. Any translation between DWM screen coordinates and the coordinate
space accepted by `SetWindowPos` belongs in the Windows adapter and must be
covered by regression tests rather than weakening the tolerance. Windows
excludes wcenter's own windows. It treats a genuinely unavailable DWM-cloaked
window as hidden without assuming that every temporary cloak transition means
the window is permanently ineligible.
