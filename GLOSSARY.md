# Wcenter

Use **Wcenter** in the user interface and prose. Keep `wcenter` lowercase in
commands, package names, file paths, and system identifiers.

## Window selection and placement

- **Trigger** — A press of the fixed `Ctrl+Alt+C` shortcut while Wcenter runs.
- **Foreground window** — The top-level window that has keyboard focus.
- **Current window** — The foreground window at the instant of the Trigger.
  If it is ineligible, Wcenter skips the action without selecting another window.
- **Application window** — A user-facing application window, excluding Wcenter
  itself, dialogs, tooltips and desktop shell surfaces.
- **Eligible window** — A normal, visible, movable application window that
  meets the platform's placement rules. Maximized, minimized and fullscreen
  windows are excluded.
- **Logical screen** — The coordinate space in which windows are positioned.
  It can span multiple displays.
- **Display** — A physical or virtual output with its own rectangular bounds.
- **Work area** — The region available to applications after the desktop
  reserves space for panels, docks or taskbars.
- **Centering** — Moving the current window so its outer frame is centered
  in the selected work area, preserving its size.

## Session behavior

- **Pause** — The running process keeps the shortcut registered and ignores
  Triggers until resumed.
- **Autostart** — Launching Wcenter when the user signs in to a desktop session.

## Platforms and releases

- **Platform** — An operating system and window system served by a distinct
  set of native Wcenter adapters, such as Linux X11 or Windows.
- **Compatibility level** — The assurance offered for a platform. Best-effort
  means compatibility is possible but unverified.
- **Supported platform** — A platform with published installable artifacts
  that has passed its required automated and physical checks.
- **Windows build** — The Windows executable and installer produced by a build.
  Build success alone does not establish platform support.
- **Release artifact** — A product file or verification manifest published
  on a versioned GitHub Release for a supported platform.
