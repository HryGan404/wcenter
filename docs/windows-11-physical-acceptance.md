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
- `windows_11_acceptance_record=<path>`

The record input must identify concrete evidence available in the release
commit. The gate input is an explicit human assertion; it is not a certificate
created by CI. Do not set it merely because Windows CI passed.

The record is read from the exact release commit checked out by the workflow.
Its `release_sha` must equal `GITHUB_SHA`; an older equivalent blob is not
accepted. A dispatch from a branch ref is rejected even if a branch has the same
name as the release tag. For a tag dispatch, `refs/tags/<tag>^{commit}` must
resolve to `GITHUB_SHA`, covering annotated tags. A tag push has no gate inputs,
so a tag alone can never mark Windows as Supported.

## Record schema

The YAML block is the machine-readable acceptance record. Every check ID below
is required exactly once.

```yaml
status: not-performed
platform: Windows 11 x64
release_sha: null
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
  - id: application-classic-win32
    result: incomplete
    evidence: null
  - id: application-explorer
    result: incomplete
    evidence: null
  - id: application-modern-uwp-winui
    result: incomplete
    evidence: null
  - id: application-terminal
    result: incomplete
    evidence: null
  - id: application-browser
    result: incomplete
    evidence: null
  - id: application-electron
    result: incomplete
    evidence: null
  - id: eligibility-maximized
    result: incomplete
    evidence: null
  - id: eligibility-fullscreen
    result: incomplete
    evidence: null
  - id: eligibility-minimized-hidden
    result: incomplete
    evidence: null
  - id: eligibility-dwm-cloaked
    result: incomplete
    evidence: null
  - id: eligibility-dialog-shell
    result: incomplete
    evidence: null
  - id: eligibility-owned-tool-noactivate
    result: incomplete
    evidence: null
  - id: eligibility-elevated
    result: incomplete
    evidence: null
  - id: eligibility-wcenter-self
    result: incomplete
    evidence: null
  - id: eligibility-snap
    result: incomplete
    evidence: null
  - id: trigger-single-no-repeat
    result: incomplete
    evidence: null
  - id: trigger-caps-num
    result: incomplete
    evidence: null
  - id: trigger-conflict
    result: incomplete
    evidence: null
  - id: trigger-pause
    result: incomplete
    evidence: null
  - id: display-single
    result: incomplete
    evidence: null
  - id: display-multiple-negative
    result: incomplete
    evidence: null
  - id: display-mixed-dpi-taskbar
    result: incomplete
    evidence: null
  - id: display-oversized-spanning
    result: incomplete
    evidence: null
  - id: geometry-two-pixel-and-state
    result: incomplete
    evidence: null
  - id: responsive-window
    result: incomplete
    evidence: null
  - id: explorer-restart
    result: incomplete
    evidence: null
  - id: cli-single-instance
    result: incomplete
    evidence: null
  - id: autostart-portable-msi
    result: incomplete
    evidence: null
  - id: autostart-managed-refusal-repair
    result: incomplete
    evidence: null
  - id: agent-login-startup
    result: incomplete
    evidence: null
  - id: tray-fallback-degradation
    result: incomplete
    evidence: null
  - id: diagnostics-rotation-privacy
    result: incomplete
    evidence: null
  - id: installation-portable-msi-terminal-explorer
    result: incomplete
    evidence: null
  - id: installation-running-daemon
    result: incomplete
    evidence: null
  - id: unsigned-smartscreen
    result: incomplete
    evidence: null
linux_regression:
  - id: linux-x11-acceptance
    result: incomplete
    evidence: null
    sha256: null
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

When every item passes, change `status` to `passed`, set `result` to exactly
`"[passed]"`, and replace every evidence placeholder with a concrete observation
and evidence location. Keep `linux_regression` as a list with at least one
hashed passing entry. Set `release_sha` to the exact release commit and artifact
hashes to the computed exe/MSI values. The gate reads the record from
`GITHUB_SHA`; no separate commit parameter is accepted. Then commit the
completed record and pass its repository-relative path to the Release workflow.
Incomplete or failed acceptance leaves `status` at `not-performed` or `failed`
and keeps the release gate closed.
