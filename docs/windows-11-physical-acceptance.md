# Windows 11 x64 physical acceptance record

Status: **not performed**.

This document is the schema and checklist for the human acceptance required by
ADR-0008. It is not evidence that acceptance has occurred. Keep the status as
not performed until a tester records the observed results on physical Windows 11
x64 hardware.

## Release gate

The tag-triggered Release workflow only publishes Linux artifacts. Windows
artifacts remain in the `windows-build-internal` CI artifact, and Windows
remains a **Windows build**, not a **Supported platform**.

Windows promotion is a second, manual phase after the tag Release exists.
Select the post-tag documentation commit that contains the completed record;
that commit must also be on `main`. Dispatch `Windows promotion` with:

- `tag_name=<vX.Y.Z>`
- `acceptance_record=<path>`

The promotion reads a record committed in a later `main` commit, downloads the
internal Windows artifact from the release tag's successful `Release` workflow
run, and verifies the exe/MSI hashes against both the record and internal build
manifest. The record may be committed after the release tag.

For this Markdown template, `acceptance_record` must point to this file in the
selected promotion commit. The validator reads exactly one fenced `yaml` block;
the surrounding Markdown and its unattended checklist are not parsed as part of
the machine-readable record.

`release_tag` must match the input tag, and `release_commit` must equal the
dereferenced `refs/tags/<tag>^{commit}`. The record commit is not required to
equal the release commit. The record must be committed in the manually selected
promotion commit. A mismatched tag target is rejected.

## Record schema

The YAML block is the machine-readable acceptance record. Every check ID below
is required exactly once.

```yaml
status: not-performed
release_tag: v1.2.3
release_commit: null
platform: Windows 11 x64
tested_at: null
tester: null
windows:
  edition: null
  build: null
  architecture: x64
  physical_hardware: null
artifact:
  version: null
  manifest: windows-x64-SHA256SUMS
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
    command: null
    output_summary: null
  - id: application-explorer
    result: incomplete
    evidence: null
    command: null
    output_summary: null
  - id: application-modern-uwp-winui
    result: incomplete
    evidence: null
    command: null
    output_summary: null
  - id: application-terminal
    result: incomplete
    evidence: null
    command: null
    output_summary: null
  - id: application-browser
    result: incomplete
    evidence: null
    command: null
    output_summary: null
  - id: application-electron
    result: incomplete
    evidence: null
    command: null
    output_summary: null
  - id: eligibility-maximized
    result: incomplete
    evidence: null
    command: null
    output_summary: null
  - id: eligibility-fullscreen
    result: incomplete
    evidence: null
    command: null
    output_summary: null
  - id: eligibility-minimized-hidden
    result: incomplete
    evidence: null
    command: null
    output_summary: null
  - id: eligibility-dwm-cloaked
    result: incomplete
    evidence: null
    command: null
    output_summary: null
  - id: eligibility-dialog-shell
    result: incomplete
    evidence: null
    command: null
    output_summary: null
  - id: eligibility-owned-tool-noactivate
    result: incomplete
    evidence: null
    command: null
    output_summary: null
  - id: eligibility-elevated
    result: incomplete
    evidence: null
    command: null
    output_summary: null
  - id: eligibility-wcenter-self
    result: incomplete
    evidence: null
    command: null
    output_summary: null
  - id: eligibility-snap
    result: incomplete
    evidence: null
    command: null
    output_summary: null
  - id: trigger-single-no-repeat
    result: incomplete
    evidence: null
    command: null
    output_summary: null
  - id: trigger-caps-num
    result: incomplete
    evidence: null
    command: null
    output_summary: null
  - id: trigger-conflict
    result: incomplete
    evidence: null
    command: null
    output_summary: null
  - id: trigger-pause
    result: incomplete
    evidence: null
    command: null
    output_summary: null
  - id: display-single
    result: incomplete
    evidence: null
    command: null
    output_summary: null
  - id: display-multiple-negative
    result: incomplete
    evidence: null
    command: null
    output_summary: null
  - id: display-mixed-dpi-taskbar
    result: incomplete
    evidence: null
    command: null
    output_summary: null
  - id: display-oversized-spanning
    result: incomplete
    evidence: null
    command: null
    output_summary: null
  - id: geometry-two-pixel-and-state
    result: incomplete
    evidence: null
    command: null
    output_summary: null
    geometry:
      original: {x: null, y: null, width: null, height: null}
      target: {x: null, y: null, width: null, height: null}
      display: null
      work_area: {x: null, y: null, width: null, height: null}
      scale_percent: null
  - id: responsive-window
    result: incomplete
    evidence: null
    command: null
    output_summary: null
  - id: explorer-restart
    result: incomplete
    evidence: null
    command: null
    output_summary: null
  - id: cli-single-instance
    result: incomplete
    evidence: null
    command: null
    output_summary: null
  - id: autostart-portable-msi
    result: incomplete
    evidence: null
    command: null
    output_summary: null
  - id: autostart-managed-refusal-repair
    result: incomplete
    evidence: null
    command: null
    output_summary: null
  - id: agent-login-startup
    result: incomplete
    evidence: null
    command: null
    output_summary: null
  - id: tray-fallback-degradation
    result: incomplete
    evidence: null
    command: null
    output_summary: null
  - id: diagnostics-rotation-privacy
    result: incomplete
    evidence: null
    command: null
    output_summary: null
  - id: installation-portable-msi-terminal-explorer
    result: incomplete
    evidence: null
    command: null
    output_summary: null
  - id: installation-running-daemon
    result: incomplete
    evidence: null
    command: null
    output_summary: null
  - id: unsigned-smartscreen
    result: incomplete
    evidence: null
    command: null
    output_summary: null
linux_regression:
  - id: linux-x11-acceptance
    result: incomplete
    evidence: null
    command: null
    output_summary: null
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
- Check the monochrome Aperture icon in Explorer and Start. Switch Windows
  system mode while wcenter is running and confirm the tray changes from
  graphite on a light taskbar to white on a dark one and back.
- The tray menu, missing-shell/tray degradation, log
  path/rotation/privacy, portable/MSI launch from Explorer and terminal, installer
  handling of a running daemon, and the SmartScreen warning are observed.
- The existing Linux X11 acceptance still passes.

## Completion

When every item passes, set `status: passed` and `result: "[passed]"`. Each
check needs a `command`, an `output_summary`, and an `evidence` reference that is
an HTTP(S) URI or a path that exists in the evidence root. Application checks,
the geometry check, and the SmartScreen check must use an HTTP(S) artifact URI.
The geometry check must include original and target rectangles, Display/work-area
rectangles, and scale; widths and heights must match and the target center must
be within 2 px of the Work-area center. Keep `linux_regression` as a non-empty
list with a command, summary, evidence, and hash. Commit the record in any later
documentation commit and pass this Markdown file's repository-relative path to
the promotion workflow; do not paste the YAML block directly into the workflow
input. Incomplete or failed acceptance keeps the gate closed.
