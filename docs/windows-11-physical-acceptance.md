# Windows 11 x64 physical acceptance record

Status: **not performed**.

This document is the schema and checklist for the human acceptance required by
ADR-0008. It is not evidence that acceptance has occurred. Keep the status as
not performed until a tester records the observed results on physical Windows 11
x64 hardware.

## Release gate

The default Release workflow behavior is blocked: Windows artifacts are not
attached to a GitHub Release and Windows remains a **Windows build**, not a
**Supported platform**. A repository operator may explicitly pass the gate only
after every required check below has a recorded result.

For an accepted release, dispatch the Release workflow from the release tag with:

- `windows_11_physical_acceptance_passed=true`
- `windows_11_acceptance_record=<path>@<full commit SHA>`

The record input must identify concrete evidence available in the release
commit. The gate input is an explicit human assertion; it is not a certificate
created by CI. Do not set it merely because Windows CI passed.

For a commit-pinned record path, use `<path>@<full commit SHA>`. The release
workflow requires the path to exist and the record to contain the literal line
`status: passed`. It does not fetch remote records. A tag push has no gate
inputs, so a tag alone can never mark Windows as Supported.

## Record schema

```yaml
status: not-performed
tested_at: null
tester: null
windows:
  edition: null
  build: null
  architecture: x64
  physical_hardware: null
artifact:
  version: null
  exe_sha256: null
  msi_sha256: null
displays:
  count: null
  arrangement: null
  scale_factors: null
  taskbar_configuration: null
results:
  applications: []
  eligibility: []
  trigger: []
  geometry: []
  responsiveness: []
  explorer_restart: []
  cli_and_single_instance: []
  autostart: []
  installation: []
  diagnostics: []
  unsigned_smartscreen: []
linux_regression: []
notes: []
```

## Required checklist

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
- The tray menu and Fallback icon, missing-shell/tray degradation, log
  path/rotation/privacy, portable/MSI launch from Explorer and terminal, installer
  handling of a running daemon, and the SmartScreen warning are observed.
- The existing Linux X11 acceptance still passes.

## Completion

When every item passes, change `status` to `passed`, fill every field, and replace
the empty result arrays with concrete observations and evidence locations. Then
commit the completed record and pass its immutable commit-pinned path to the
Release workflow. Incomplete or failed acceptance leaves `status` at
`not-performed` or `failed` and keeps the release gate closed.
