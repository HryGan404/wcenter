# Windows 11 x64 desktop regression checks

The maintainer confirmed that Windows 11 x64 physical acceptance passed for
the v0.2.0 release. See [issue #20](https://github.com/HryGan404/wcenter/issues/20).
This is a summary of that confirmation. The checklist below is for future
regression testing. [ADR-0010](adr/0010-publish-both-platforms-together.md)
makes these checks independent of publication.

## Desktop checklist

Record application, observed result, and evidence for every item.

- Classic Win32, Explorer file, modern UWP/WinUI, terminal, browser, and
  Electron/Chromium application windows center without changing size, Z order,
  or activation.
- Maximized, full-screen, minimized, hidden, DWM-cloaked, dialog, shell, owned,
  tool/no-activate, elevated, wcenter's own, and Snap-participating windows follow
  the declared eligibility behavior.
- One Trigger performs one Center; holding it does not auto-repeat; Caps Lock and
  Num Lock variants work; a shortcut conflict fails startup; Pause neither
  centers nor forwards the Trigger.
- One and multiple Displays work with negative coordinates, mixed scale factors,
  taskbar on different Displays, taskbar auto-hide, oversized windows, and windows
  spanning Displays. Work areas exclude reported taskbar regions and the outer
  frame is within 2 px of center.
- An unresponsive target does not block the tray, Trigger, CLI, or later requests.
- Explorer restart recreates the tray while Trigger, status, and instance
  ownership remain available.
- Duplicate startup, CLI with and without a daemon, status output, Pause/Resume,
  Quit/resource release, and per-user isolation pass.
- Portable and MSI Autostart, unmanaged-value refusal, stale-path status/repair,
  login startup, and MSI uninstall cleanup pass.
- Check the monochrome Aperture icon in Explorer and Start. Switch Windows
  system mode while wcenter is running and confirm the tray changes from
  graphite on a light taskbar to white on a dark one and back.
- The tray menu, missing-shell/tray degradation, log
  path/rotation/privacy, portable/MSI launch from Explorer and terminal, installer
  handling of a running daemon, and the SmartScreen warning are observed.
- The existing Linux X11 acceptance still passes.
