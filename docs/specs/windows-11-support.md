# Windows 11 x64 support

Status: Design agreed. Implementation and physical Windows 11 acceptance are
not complete, so Windows is a **Windows build**, not yet a **Supported
platform**.

Domain terms: [GLOSSARY.md](../../GLOSSARY.md).

Decisions:

- [ADR-0005](../adr/0005-use-shared-core-with-native-platform-adapters.md)
- [ADR-0006](../adr/0006-ship-native-windows-artifacts-with-user-scoped-state.md)
- [ADR-0007](../adr/0007-use-one-console-aware-windows-executable.md)
- [ADR-0008](../adr/0008-verify-windows-before-supported-release.md)

## Problem Statement

Users of Windows 11 x64 cannot run wcenter. A keyboard-focused Windows user
must manually drag an application's Current window toward the center of a
Display's Work area, often across different scale factors and taskbar
configurations. The Linux X11 implementation depends on X11/EWMH, GTK,
session D-Bus, and XDG Autostart, so a Windows build cannot reuse those runtime
assumptions directly.

The product must preserve its core promise on Windows: one fixed Trigger moves
the visible, movable Current window without resizing it. It must move only an
Application window, choose the correct Display in multi-display layouts, keep
the taskbar's reserved region out of the target area, remain resident without a
console window, expose familiar tray and CLI controls, and support managed
Autostart. Users also need a trustworthy release boundary: a Windows build that
has only compiled or passed CI must not be presented as a Supported platform.

## Solution

Add product-level Windows 11 x64 support to the existing wcenter product. Keep
Centering, Current window, Eligible window, Work area, Pause, Autostart, and
control semantics in the shared application service. Add native Windows
adapters for window discovery, Work area discovery, window movement, the
Trigger, single-instance ownership, CLI IPC, tray integration, diagnostics, and
Autostart.

The Windows product is one console-aware GUI `wcenter.exe`. It registers the
fixed `Ctrl+Alt+C` Trigger with `RegisterHotKey` and `MOD_NOREPEAT`; a conflict
is a startup failure, Pause keeps the registration, and the focused application
is not promised to receive the Trigger. Window placement uses the shared
centering calculation and Windows' current Display/Work area facts. It preserves
size, Z order, and activation, uses Per-Monitor V2 DPI awareness, and targets
the existing 2 px outer-frame accuracy requirement.

After native Windows CI and a human acceptance run on a physical Windows 11 x64
desktop pass, publish an unsigned portable
`wcenter-<version>-windows-x64.exe` and an unsigned per-user
`wcenter-<version>-windows-x64.msi`. Until then, CI artifacts may exist only as
Windows builds and the public documentation must not claim Windows support.

## User Stories

1. As a Windows 11 user, I want to press the fixed `Ctrl+Alt+C` Trigger to center my Current window without dragging it, so that I can arrange my workspace quickly.
2. As a Windows 11 user, I want Centering to preserve the window size, so that the shortcut never unexpectedly resizes or maximizes my application.
3. As a user with a taskbar or other reserved desktop region, I want the target to be the center of the Display's Work area, so that the window is visibly centered in usable space.
4. As a user with more than one Display, I want wcenter to choose the Work area with the largest intersection with the Current window, so that the window is centered on the appropriate Display.
5. As a user with Displays at different scale factors, I want physical coordinates to remain consistent, so that Centering stays accurate across Per-Monitor V2 DPI boundaries.
6. As a user with negative screen coordinates, I want Centering to follow the same integer-floor geometry rule as Linux, so that a Display positioned left of or above the primary one behaves predictably.
7. As a user whose window is larger than the selected Work area, I want wcenter to keep the original size and center with equal overflow, so that the action does not clamp or resize the window.
8. As a user working with a window that spans Displays, I want a deterministic target Work area, so that pressing the Trigger has a predictable result.
9. As a user with a normal Win32 application, I want its Current window to move to the Work area center, so that classic desktop applications are supported.
10. As a user with a modern UWP or WinUI application, I want its Application window to move to the Work area center, so that Windows 11 apps are not excluded merely because they use newer window shells.
11. As a user with an Explorer file window, I want it to be treated as an Application window, so that everyday desktop work is supported.
12. As a user with a frameless application, I want an otherwise visible and movable window to remain Eligible, so that custom-chrome applications are not rejected only for lacking a classic title bar.
13. As a user with a maximized window, I want wcenter to skip it without restoring it, so that the Trigger does not unexpectedly alter its state.
14. As a user with a full-screen window, I want wcenter to skip it without leaving full-screen mode, so that presentations, games, and media remain undisturbed.
15. As a user with a minimized or genuinely hidden window, I want wcenter to skip it, so that the action never restores or moves a window that is not currently visible.
16. As a user with a DWM-cloaked window that is genuinely unavailable, I want wcenter to skip it as hidden, so that a non-visible window is not treated as the Current window.
17. As a user with a dialog, tooltip, menu, notification, Start menu, search result, taskbar, desktop, or other shell surface, I want wcenter to skip it, so that the Trigger affects only Application windows.
18. As a user with a window owned by another application, I want wcenter to skip it when ownership makes it ineligible, so that it does not displace a dialog or helper window unintentionally.
19. As a user who activates wcenter itself, I want wcenter to skip its own windows, so that the Trigger never moves the utility or creates a self-induced action.
20. As a user with a window that already participates in Snap layouts, I want the Trigger to perform an explicit Center operation and leave the existing Snap layout, so that the user's later window arrangement request is clear.
21. As a user with an elevated application while wcenter is not elevated, I want wcenter to skip the window and log the permission reason, so that the resident utility never triggers an unexpected UAC prompt or requests broad privilege.
22. As a user pressing the Trigger in a normal session, I want a Caps Lock or Num Lock variation to invoke the same fixed Trigger, so that ordinary modifier state does not make Centering disappear.
23. As a user holding down the Trigger, I want one accepted press to produce at most one Centering action, so that keyboard auto-repeat cannot create repeated moves.
24. As a user whose `Ctrl+Alt+C` is already registered, I want startup to fail with a shortcut-specific possible-conflict message, so that wcenter is not reported as running while it cannot process the Trigger.
25. As a user who pauses wcenter, I want the Trigger registration to remain held while Centering is ignored, so that Resume cannot fail because another process took the shortcut in the meantime.
26. As a user resuming from the tray or CLI, I want the same resident process to become active again immediately, so that I can control wcenter without restarting it.
27. As a user switching virtual desktops, I want the Trigger to apply only to the current Foreground window on the active desktop, so that wcenter does not attempt to manipulate an unavailable desktop window.
28. As a user with multiple signed-in Windows accounts, I want each user session to have an independent instance and Trigger scope, so that another user's wcenter cannot control my windows.
29. As a user starting wcenter twice, including once through Autostart and once manually, I want only one daemon per user session, so that processes never compete for the same Trigger.
30. As a user launching a duplicate instance, I want a short “wcenter is already running” result with exit code `0`, so that duplicate startup is an understandable idempotent outcome.
31. As a user launching wcenter normally from Explorer, I want no persistent or flashing console window, so that the resident utility behaves like a desktop application.
32. As a user invoking wcenter from a terminal, I want the same executable to attach to the parent console and expose CLI output and exit codes, so that controls do not require a second executable.
33. As a user who runs `wcenter status`, I want the same three-line trigger/run/autostart contract as on Linux, so that scripts and the documented output remain predictable across Platforms.
34. As a user who runs pause, resume, or quit control commands, I want an existing daemon to handle the request through local IPC, so that the CLI never starts a second core instance.
35. As a user who runs a control command without a running daemon, I want a failure with exit code `1`, so that the absence of an instance is distinguishable from a successful operation.
36. As a user who quits wcenter, I want the daemon to stop its Trigger and release its local instance resources, so that a new instance can start cleanly afterward.
37. As a user without a tray, I want core Trigger and CLI features to continue working, so that shell integration failure does not disable Centering.
38. As a tray user, I want the menu to contain only Pause/Resume, Autostart, and Quit, so that Centering has exactly one public entry point.
39. As a tray user, I want the Pause label and Autostart check state to reflect the actual service and managed configuration state, so that stale UI does not misrepresent what wcenter will do.
40. As a tray user, I want an unresponsive application window not to freeze the tray, Trigger, or CLI, so that one hung application cannot disable wcenter's resident control surface.
41. As a user who restarts Windows Explorer, I want only the tray icon to recover after the shell sends `TaskbarCreated`, so that the Trigger and daemon continue working without an unnecessary restart.
42. As a user without an approved product icon, I want Windows to display the generic system application icon in the notification area, so that the tray entry remains visible and understandable while no brand asset has been approved.
43. As a user enabling Autostart, I want wcenter to add one current-user Run value pointing to the current absolute executable path, so that the resident utility can start after login.
44. As a user with an existing unmanaged Run value named `wcenter`, I want wcenter to refuse to overwrite it, so that unrelated startup configuration is preserved.
45. As a user with a managed but stale Autostart path, I want `autostart status` to report `off` and `autostart on` to repair it, so that status means the next login will actually start the current executable.
46. As a portable-executable user, I want to enable Autostart from the executable's current path, so that moving the executable only requires the documented re-enable flow rather than a separate product mode.
47. As a user uninstalling the MSI, I want only the wcenter-managed Autostart value removed, so that another user's startup configuration is never affected.
48. As a user diagnosing why a window was skipped, I want a bounded log with local timestamps, window handles, coordinates, Work areas, and skip reasons, so that I can report a reproducible issue without receiving intrusive notifications.
49. As a privacy-conscious user, I want logs to omit window titles, process names, application names, and unrelated keystrokes, so that diagnostics do not record the identity or content of my work.
50. As a user whose log directory is unavailable, I want the Trigger, tray, and CLI to continue operating with stderr fallback, so that a logging failure does not disable the product.
51. As a user installing wcenter, I want an unsigned portable `.exe` and a per-user MSI that do not require administrator elevation, so that I can choose the distribution form that fits my workflow.
52. As an MSI user, I want an installer to request a running daemon to quit before replacing its program file, so that installation does not force-kill the process or silently corrupt files.
53. As an informed user of an unsigned build, I want the release notes and hashes to disclose the expected SmartScreen warning, so that the limitation is clear before installation.
54. As a user reading support documentation, I want Windows labeled as a Windows build until physical acceptance passes, so that I do not mistake a CI build for a Supported platform.
55. As a user reading support documentation, I want Windows 11 x64 labeled Supported only after CI and a human Windows 11 acceptance run pass, so that the compatibility claim has evidence.
56. As an existing Linux user, I want X11 behavior to remain compatible while the shared core gains Windows adapters, so that adding a Platform does not regress my Trigger, geometry, tray, CLI, Autostart, or logs.
57. As a maintainer, I want Windows compilation and noninteractive tests to run on native Windows CI, so that conditional compilation, linking, and installer regressions are detected before a human releases the build.
58. As a maintainer, I want Windows Platform-specific window facts to stay behind the same application-service and platform-port boundaries, so that shared Centering policy does not fork into two implementations.
59. As a maintainer, I want real hotkey, tray, DPI, multi-display, permission, Explorer restart, and install behavior represented as explicit human acceptance checks, so that automated green status is not overstated.
60. As a maintainer, I want the work split into independently verifiable stages, so that each layer exposes a concrete failure before the final physical acceptance gate.

## Implementation Decisions

### Shared core and admissibility

- Keep `ApplicationService` as the highest shared behavior seam for Trigger, Pause, Resume, Status, Quit, Autostart requests, Centering eligibility, Work-area selection, and geometry.
- Continue to inject window-system, Autostart, and diagnostics effects through ports so shared tests use deterministic fakes and do not depend on X11, GTK, Win32, the shell, or a live desktop.
- Keep the existing observable contract: one Trigger press reads the Current window and Work area anew, preserves size, and uses integer-floor Centering with equal overflow for an oversized window.
- The shared outer-frame/Work-area arithmetic remains authoritative, including the two-pixel acceptance tolerance. Any coordinate translation needed by a Platform belongs in that Platform adapter and must not weaken the shared calculation.
- Platform composition may differ for event loops and runtime adapters, but adapters translate to the same service requests and render the same external response semantics. No adapter owns a second Active/Paused state or a second Centering path.
- Existing Linux X11 behavior remains a compatibility boundary. Platform vocabulary may become cross-platform, but Linux user-visible behavior must continue to pass its existing unit, isolated integration, D-Bus, tray, and X11 checks.

### Windows window system

- Use native Win32/WinRT APIs for Windows window behavior, with no GTK, D-Bus, XDG, or web-runtime dependency on Windows. A third-party tray library may implement only the tray adapter if it remains compatible with Rust 1.85.
- The process declares Per-Monitor V2 DPI awareness and treats Win32 coordinates as physical pixels across Displays.
- The Foreground window is the visible top-level Application window when the Trigger occurs. Do not use historical focus, a previous process's main window, or a default-Display guess.
- An Application window is visible, nonchild, has nonzero size, is not DWM-cloaked as unavailable, is not a tool or no-activate window, and is not owned. Exclude Windows Shell surfaces, wcenter itself, and dialogs. Do not classify windows solely by title-bar presence or by a blanket process-name exclusion.
- Allow frameless windows, Explorer file windows, classic Win32 applications, and modern UWP/WinUI application-frame windows. A window participating in Snap is not equivalent to being maximized; an accepted Trigger may move it out of its Snap layout.
- Skip maximized, full-screen, minimized, hidden, shell, dialog, ineligible-owned, and permission-restricted windows. Never unmaximize, restore, resize, switch virtual desktops, or search for another window.
- Obtain Display and Work-area facts from the current Windows API, using `GetMonitorInfoW` work rectangles. Trust the Platform's taskbar and reserved-region reporting instead of independently probing taskbars or auto-hide state.
- Select a Work area with the largest intersection against the window outer frame using the shared selection policy. When the rule requires a primary candidate, use a stable Windows Display identity; fall back deterministically when it cannot be identified.
- Use `DwmGetWindowAttribute(DWMWA_EXTENDED_FRAME_BOUNDS)` for outer geometry. Compositor shadows are not part of the target rectangle.
- After calculating an outer-frame target from a DWM screen-space rectangle, translate it into the coordinate space accepted by `SetWindowPos` inside the Windows adapter. Top-level windows normally share screen coordinates with this API, but the adapter must encode and test the conversion if the live platform requires one.
- Place the window asynchronously with `SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE`. Do not wait for an unresponsive target thread; a submitted placement request is a successful Trigger, subject to the product's ordinary diagnostics and eventual acceptance.
- Skip a window above wcenter's privilege integrity level and log the permission reason. Never request UAC on Trigger or require wcenter to run elevated.

### Trigger and lifecycle

- Register the fixed `Ctrl+Alt+C` with `RegisterHotKey` and `MOD_NOREPEAT`. Keep the registration held while paused and ignore the corresponding action while paused.
- Treat registration failure as a startup failure with a shortcut-specific possible-conflict message. Do not identify the owning process, retry automatically, or choose a fallback shortcut.
- Do not promise that the focused application receives the Trigger or synthesize input to forward it. Use no low-level keyboard hook for the first Windows implementation.
- Every accepted hotkey event creates one service Trigger request. A fresh process starts Active; Pause does not persist across restarts; Quit releases the Trigger and local instance resources.
- Windows virtual desktops do not create a new daemon or expose a special non-current-window API. Only the currently foreground Application window is eligible.

### Windows control and process model

- Ship one GUI-subsystem `wcenter.exe`. Attach to a parent terminal for command invocation so CLI output and exit codes remain available; a normal Explorer or Autostart launch has no console window.
- Use a named mutex for one daemon per current user session and named pipes for Pause, Resume, Status, Quit, and Autostart controls. Include the current user's SID in local names; do not publish a machine-wide singleton or expose the named-pipe format as a public API.
- Keep the existing public CLI forms and exit codes: start, version, pause, resume, status, quit, and Autostart on/off/status. `status` retains `running (active|paused)`, `trigger: Ctrl+Alt+C`, and `autostart: on|off`.
- A control command never starts a second daemon. Quit returns after the request is accepted; the daemon then releases its Trigger and IPC resources and exits. Best-effort cleanup failures are logged and do not keep a quit-requested process resident.
- Startup failure uses stderr plus exit code `1`; ordinary runtime failures are logged without success, failure, or skip notifications. Tray initialization failure does not disable the Trigger or CLI.
- Provide exactly Pause/Resume, Autostart, and Quit in the Windows tray. Left- or right-click opens the same menu; no menu item directly centers a window.
- Render the tray with an explicit valid icon handle. When no approved product icon exists, use the Windows shared system `IDI_APPLICATION` as the Fallback icon. Do not recreate the Ubuntu terminal-derived visual and do not require a new branded icon for this feature.
- Recreate only the notification-area icon after `TaskbarCreated`; an Explorer restart does not restart the daemon or release its hotkey.

### Autostart, diagnostics, and permissions

- Autostart remains default off. Manage only the current user's
  `HKCU\Software\Microsoft\Windows\CurrentVersion\Run` value named `wcenter`.
- Store the current absolute executable path with a stable ownership marker. Modify or delete only a value recognized as managed; refuse to overwrite an unmanaged same-name value.
- Report `autostart: off` when a managed value's executable path no longer exists. `autostart on` repairs the value with the current path. Do not automatically delete stale configuration on status.
- Both the portable executable and MSI installation can enable Autostart. Moving a portable executable leaves its configured path stale until the documented disable/enable repair.
- Write Windows logs to `%LOCALAPPDATA%\wcenter\logs\wcenter.log`, using local timestamps, a 1 MiB limit, and one retained previous log. Keep the same log fallback behavior as Linux.
- Record lifecycle state, Trigger registration, numeric window handles, original and target coordinates, Display/Work-area facts, skip reasons, and platform/control/tray/Autostart/logging errors. Do not record window titles, process names, application names, or unrelated keys.
- Use a dedicated Windows diagnostics adapter; Unix file-locking and path code must not be compiled into the Windows binary.

### Windows release and installation

- Keep the MSI build on a pinned WiX 3.x toolchain and CI-visible version. A WiX major-version change requires a new decision or an explicit update to the recorded release decision and its checks.
- The MSI installs per current user into LocalAppData, creates a current-user Start menu entry, needs no elevation, and removes a managed Autostart value on uninstall.
- The installer may ask a running daemon to Quit through the internal control channel, allowing a bounded exit wait. If the daemon cannot be stopped, abort the install with a clear message; never force-kill and overwrite its loaded executable.
- Publish the portable executable as `wcenter-<version>-windows-x64.exe` and the installer as `wcenter-<version>-windows-x64.msi`, with hashes in the release verification manifest.
- Do not code-sign in this feature. Release notes must state that an unsigned build may trigger Microsoft Defender SmartScreen. Authenticode signing is a later decision.
- Add native Windows CI for build, shared tests, noninteractive adapter tests, console/help behavior, and MSI structural checks. Do not treat a Windows runner as physical acceptance of GUI behavior.
- A Windows build is not a public **Release artifact** and READMEs must not say Windows is supported until a human tester completes the acceptance matrix in ADR-0008 on physical Windows 11 x64 hardware. CI artifacts before that gate are internal Windows builds.

### Delivery stages

Implement and verify the feature in five dependency-ordered stages:

1. **Shared core and Windows compilation boundary.** Make Platform composition explicit, isolate nonportable diagnostics and Autostart code, preserve Linux tests, and establish Windows-aware compilation checks.
2. **Native window-system and Trigger adapter.** Implement window discovery/eligibility, Work-area discovery, outer geometry, placement, hotkey registration, and message-loop ownership behind the shared service. Add unit and noninteractive adapter tests.
3. **Windows process, control, lifecycle, and state adapters.** Add the console-aware GUI executable, per-user mutex and named pipes, tray with Fallback icon and Explorer restart recovery, managed Autostart, and Windows diagnostics.
4. **Native Windows CI and packaging.** Add Windows build/test jobs, portable artifact construction, pinned WiX MSI, release naming/checksums, uninstall cleanup, and updater/installer interaction checks that can be automated.
5. **Human physical acceptance.** Execute the Windows 11 x64 matrix in ADR-0008. Only successful completion unlocks public artifact publication and README support claims.

Stages may be represented as child implementation issues, but this document remains the feature contract. A later stage must not silently broaden earlier public behavior.

## Testing Decisions

### Test philosophy and seams

Tests should describe observable product behavior through the highest existing
seams. They should not lock private function names, event ordering, direct
Win32 call order, tray-library internals, or named-pipe wire details.

The primary behavior seam is `ApplicationService`. It already owns Active/Paused
state, Trigger eligibility policy, Work-area selection, outer-frame Centering,
Autostart requests, Status, and Quit. Continue to supply fake `WindowSystem`,
`Autostart`, and `Diagnostics` effects in service tests. Windows adapters
translate into this seam and must not introduce a parallel policy path.

The secondary seam is Platform composition: startup chooses exactly one
window-system runtime and one process/control runtime. Tests at this boundary
can prove that Windows starts native components, Linux continues to start X11
and D-Bus components, and initialization failure releases already-acquired
resources. There should be no additional domain-level seam.

When a Windows interaction cannot be faithfully simulated, test the decision
input and external result, not private implementation structure, and put the
real desktop behavior in human acceptance.

### Shared and deterministic tests

- Reuse the existing application-service tests for Work-area intersection, tie and zero-intersection fallback, integer-floor geometry, negative coordinates, oversized windows, frame extent semantics, eligibility reasons, Pause/Resume idempotence, one current-window snapshot per Trigger, Autostart error propagation, and Quit.
- Add cross-platform policy tests for the Windows eligibility matrix: classic normal, frameless, Explorer, UWP/WinUI, Snap, maximized, full-screen, minimized, hidden/cloaked, dialog, shell surface, owned, tool/no-activate, elevated/permission-restricted, and wcenter's own window.
- Add pure adapter tests for Display/Work-area candidate selection, negative-coordinate and mixed-scale geometry, outer-frame target conversion, and nonblocking placement outcomes. Use fake Win32 facts rather than attempting to open a real desktop where possible.
- Add contract tests for CLI parsing and exact status/autostart output, ensuring the Windows implementation reads the same public command vocabulary and exit-code contract. Existing CLI tests are prior art.
- Add Windows Autostart tests against an injected registry-like effect for initial off state, managed marker recognition, unmanaged-value refusal, stale-path status, repair, idempotence, and uninstall-only managed cleanup. The existing XDG Autostart tests are the behavioral prior art.
- Add diagnostics tests for bounded rotation, local timestamps, stderr fallback, required fields, and absence of titles, process names, application names, and unrelated keys. Existing logging tests are the prior art.
- Add control tests for duplicate launch, one daemon per user identity/session, no-instance control failure, Pause/Resume/Status/Quit mapping, local IPC rejection of malformed requests, and resource release. Existing D-Bus process-control tests are the prior art, while the wire protocol itself remains internal.

### Native Windows CI

The Windows runner must build the final executable and MSI, run format and
lint-equivalent checks where available, compile all Platform-conditional code,
and execute noninteractive tests. It must also check the executable's GUI
subsystem where practical, CLI help/version behavior, artifact names and hashes,
MSI structure and per-user install metadata, and absence of accidental Unix-only
module imports. Native X11, D-Bus, and GTK tests remain on the Linux runner.

CI success is build and policy evidence only. It is not physical Windows
acceptance and must not update the compatibility label by itself.

### Human Windows 11 x64 acceptance

Run the following on physical Windows 11 x64 hardware and record the observed
platform/build identity, Display arrangement, scale factors, taskbar setup,
application samples, and original/target geometry:

- Center a classic Win32 application, an Explorer file window, a modern
  UWP/WinUI application, a terminal, a browser, and an Electron/Chromium-style
  application; verify size, Z order, and activation remain unchanged.
- Verify every eligibility boundary: maximized, full-screen, minimized, hidden,
  DWM-cloaked, dialog, shell surface, owned, tool/no-activate, elevated while
  wcenter is unelevated, wcenter itself, and Snap-participating windows.
- Press the Trigger once, hold it to verify no auto-repeat action, test Caps Lock
  and Num Lock variants, and verify Pause neither centers nor forwards the key.
- Confirm a conflicting hotkey causes startup failure and no false-ready state.
- Test one and multiple Displays, negative coordinates, mixed scale factors,
  taskbar on different Displays, taskbar auto-hide, large windows, and windows
  spanning Displays. The selected Work area must exclude the reported taskbar
  region and the outer frame must be within 2 px of the Work-area center.
- Confirm an unresponsive target does not block tray, Trigger, CLI, or another
  Centering request.
- Restart Explorer and verify the tray recovers while the Trigger, status, and
  instance ownership continue.
- Verify duplicate launch, CLI without/with a daemon, Status output, Pause/Resume
  idempotence, Quit/resource release, and per-user isolation with a second
  account or an explicitly documented equivalent.
- Verify managed Autostart from both portable executable and MSI, unmanaged
  same-name refusal, stale-path status/repair, login startup, and MSI uninstall
  cleanup.
- Verify the tray menu, Fallback icon visibility, missing-shell/tray degradation,
  log path/rotation/privacy, portable launch from Explorer and terminal, MSI
  launch from Explorer and terminal, installer handling of a running daemon, and
  the expected unsigned SmartScreen warning.
- Verify existing Linux X11 acceptance still passes before declaring the
  cross-platform feature complete.

## Out of Scope

- Windows 10 support, Windows on ARM64, x86 Windows, macOS, Wayland, or additional Linux distributions beyond the existing compatibility statement.
- Input replay or guaranteed delivery of the Trigger to the focused application.
- Low-level keyboard hooks, keyboard-driver integration, automatic shortcut
  fallback, or a user-configurable Trigger.
- Moving any window other than the current visible Foreground Application
  window, including non-current virtual-desktop windows.
- Altering a target window's size, maximized/full-screen state, Z order, or
  activation; requesting UAC or requiring an elevated daemon.
- Directly centering a window from the tray, CLI, or named-pipe control
  interface.
- Settings/status windows, localization of the tray, notifications, automatic
  updates, or an uninstaller outside the MSI lifecycle.
- MSIX, Microsoft Store distribution, StartupTask, machine-wide installation,
  Authenticode signing, or a WiX major-version migration.
- Creating a reviewed branded product icon or recreating the Ubuntu terminal
  icon. The Fallback icon is the intentional first-release substitute.
- Publishing unverified Windows binaries as Supported Release artifacts.

## Further Notes

- Windows 11 x64 support is product-level, but the current development host is
  Ubuntu and has no physical Windows 11 environment. Implementation can start
  with shared changes, Windows-aware compilation, and hosted Windows CI; the
  final compatibility claim is blocked on the human matrix above.
- Microsoft's documented `RegisterHotKey` behavior supports
  `MOD_NOREPEAT`; Windows documents `DWMWA_EXTENDED_FRAME_BOUNDS` as the
  extended frame rectangle in screen space. These facts guide the design, but
  their behavior with individual applications, DPI changes, and Shell restarts
  still requires the acceptance run.
- `NOTIFYICONDATA.hIcon` requires a valid icon handle. Windows exposes
  `IDI_APPLICATION` as the shared default application icon, which is the
  intentional Fallback icon rather than an implicit reuse of Ubuntu's tray
  behavior.
- The repository's ADRs for X11/EWMH, X11 grab replay, and the Ubuntu Jammy
  release baseline remain the Linux-specific decisions. ADR-0005 through
  ADR-0008 record the cross-platform, Windows artifact, console, and release
  gates.
- Before implementation, review the uncommitted documentation changes in this
  repository. This spec does not create or amend Git commits; Conventional
  Commits are required only when the user explicitly requests a commit.
