# Wcenter MVP specification

Status: The features are implemented on the integration branch, with automated
tests, isolated Xvfb and GNOME 42/Mutter X11 acceptance, and physical
Ubuntu/Xorg acceptance. Physical acceptance covered real tray-host interaction,
login-session Autostart, and independent multi-display setups. The 0.1.0 deb
builds and passes structural checks, but no GitHub Release has been published
yet. All conditions in the MVP completion definition in Section 13 are
satisfied.

Target environment: Ubuntu 22.04, GNOME 42, Xorg, EWMH/X11.
Domain terms: [GLOSSARY.md](../../GLOSSARY.md).

## 1. Product goal

`wcenter` is a resident X11 desktop utility. After the user presses the fixed
`Ctrl+Alt+C` shortcut once, the Current window keeps its size and moves to the
center of its target **Work area**.

The first version focuses on window positioning, the Trigger, and desktop
residency. It does not build a cross-platform abstraction or a configuration
system. Packaging and release automation are delivered separately under
[ADR-0004](../adr/0004-use-a-jammy-baseline-for-linux-releases.md).

## 2. Runtime prerequisites and startup

### RUNTIME-01: Platform checks

The process must connect to an X11 `DISPLAY`. Wayland sessions are not
supported. The root window must provide at least:

- `_NET_ACTIVE_WINDOW`
- `_NET_WORKAREA`
- `_NET_MOVERESIZE_WINDOW`

Startup fails, writes to standard error and the log, and exits with status `1`
when a required EWMH capability is missing, the X server cannot be reached, the
current user's D-Bus session bus cannot be reached, or the Trigger cannot be
registered.

`_GTK_WORKAREAS`, `_NET_FRAME_EXTENTS`, and `_GTK_FRAME_EXTENTS` are optional
capabilities and are used only when present.

### RUNTIME-02: Single instance

The core instance claims ownership through a unique service name on the current
user's session bus. Startup proceeds in this order:

1. Check whether a valid instance already owns the expected service name.
2. If it is owned, print `wcenter is already running`, exit with status `0`, and
   do not grab keys, write Autostart, or initialize the tray.
3. If it is not owned, acquire the service name, then register the Trigger and
   initialize the tray.
4. If later initialization fails, release the service name and end the process.

The implementation does not use a PID file or an additional lock file. D-Bus
releases the name automatically after a process crash.

Recommended stable control addresses:

```text
bus:       org.wcenter.Wcenter
path:      /org/wcenter/Wcenter
interface: org.wcenter.Control1
```

The control interface exposes only Pause, Resume, status queries, Autostart
settings, and Quit. It must not expose a centering action; centering can be
triggered only by the fixed Trigger.

### RUNTIME-03: Lifecycle

- Every process starts in the active state; Pause does not survive across
  processes.
- While paused, the process keeps the shortcut grab but performs no window
  actions.
- `Quit` releases the shortcut grab, unregisters the D-Bus name, and ends the
  process.
- The Autostart entry is independent of the process lifecycle; `Quit` does not
  change whether Autostart is enabled.
- Ordinary operation failures do not display notifications and are written only
  to the log. CLI operations still report their result through text and exit
  status.

## 3. Trigger contract

### TRIGGER-01: Fixed Trigger

- The shortcut is fixed at `Ctrl+Alt+C`.
- Each press triggers one action; neither repeated presses nor a timing window
  is required.
- The shortcut, press count, and repeat interval are not configurable.
- `Caps Lock` and `Num Lock` combinations commonly used as modifiers must
  identify the same shortcut.
- The shortcut is registered on the root window with X11 `XGrabKey`. GNOME
  `move-to-center`, GSettings custom shortcuts, and equivalent mechanisms are
  not used as the action implementation.

### TRIGGER-02: Conflicts and failure

- A `BadAccess` error or equivalent during registration is treated as a
  Trigger conflict.
- Startup reports only `failed to register Ctrl+Alt+C (the shortcut may already
  be in use)` or equivalent wording; it does not guess which process owns the
  shortcut.
- A failed startup does not retry automatically or switch keys automatically.
- The implementation does not actively scan desktop shortcut databases for
  conflicts.

### TRIGGER-03: Pause

Pause does not release the grab. After receiving an event, the base
implementation immediately ends the passive grab and discards the action.
Whether input is forwarded to the focused application depends on replay
experiments. The user-visible contract is that `Ctrl+Alt+C` does not center a
window while paused.

### TRIGGER-04: Event replay experiment

The public MVP contract does not guarantee that the focused application also
receives `Ctrl+Alt+C`. The isolated experiment is complete, and its conclusion
is recorded in [ADR-0003](../adr/0003-keep-trigger-input-non-replaying.md): the
current X11 implementation keeps replay disabled and continues to use
`XAllowEvents(AsyncKeyboard)`.

Experiment facts:

- Without a grab, an independent test window receives one press and release
  each for Ctrl, Alt, and `c`.
- With a grab, both `AsyncKeyboard` and `ReplayKeyboard` deliver only Ctrl and
  Alt to the test window; the grabbed `c` is not received.
- While active, wcenter centers exactly once for each accepted press. While
  paused, it does not center.
- Repeated Triggers do not create a feedback loop, and Ctrl, Alt, and `c` are
  all released.

Maintenance constraints:

- Continue using non-replaying semantics and keep the fixed X11 grab as the only
  public Trigger path.
- An allow-events failure is logged only, and the daemon continues running.
- Enabling replay in the future requires a new two-process experiment proving
  that the application receives exactly one Trigger, wcenter centers exactly
  once, Pause forwards without centering, no feedback loop occurs, and no key
  remains held. It also requires a new ADR. Replay must not add a D-Bus, CLI, or
  tray centering entry point.
- Regardless of the input semantics, the Paused state must never perform
  centering.

## 4. Target window

On a Trigger, read `_NET_ACTIVE_WINDOW` immediately without delay and without
tracking historical focus. If the Current window is wcenter itself, skip it
silently.

A window is **eligible for centering** only when all of the following are true:

- It is in `_NET_CLIENT_LIST` and is a top-level client window.
- It is mapped and does not have `_NET_WM_STATE_HIDDEN`.
- Its type is `_NET_WM_WINDOW_TYPE_NORMAL`. Under EWMH semantics, a missing type
  may be treated as a normal window. When `NORMAL` is explicit, it may also
  include the single compatible type `_KDE_NET_WM_WINDOW_TYPE_OVERRIDE`.
- `_NET_WM_ALLOWED_ACTIONS` explicitly includes `_NET_WM_ACTION_MOVE`.
- It does not include `_NET_WM_STATE_MAXIMIZED_HORZ`,
  `_NET_WM_STATE_MAXIMIZED_VERT`, or `_NET_WM_STATE_FULLSCREEN`.
- It is not `_NET_WM_WINDOW_TYPE_DESKTOP`, `DOCK`, `TOOLBAR`, `MENU`,
  `UTILITY`, `SPLASH`, `DIALOG`, `DROPDOWN_MENU`, `POPUP_MENU`, `TOOLTIP`,
  `NOTIFICATION`, `COMBO`, or `DND`.
- It does not include an unknown type other than `NORMAL` and the compatible
  `_KDE_NET_WM_WINDOW_TYPE_OVERRIDE` type described above. That override type
  on its own does not make a window normal.

If any condition fails, skip the window silently and record the reason in the
log. Do not unmaximize the window, switch to another desktop, or search for the
previous focused window.

## 5. Work areas and geometry

### GEO-01: Live reads

Every Trigger must read the current desktop, window position and size, frame
extents, and Work area again. Do not cache the display or panel layout from
startup.

### GEO-02: Work-area source

1. If `_GTK_WORKAREAS` is present, has a verified valid format, and maps
   reliably to Logical screen Work areas, use the per-screen Work-area
   candidates.
2. Otherwise, read the current desktop's rectangle from `_NET_WORKAREA` as the
   only fallback Work area.

`_NET_WORKAREA` supplies one rectangle per desktop; do not assume it is
naturally split by physical monitor. The data layout of `_GTK_WORKAREAS` must be
confirmed with an X11 probe before implementation. If the format is unknown or
the project cannot verify it, do not guess at a parser.

The Work area must already exclude space occupied by top panels, docks, and
similar elements. The target is the center of the Work area, not the center of
the whole display.

### GEO-03: Target Work-area selection

For each candidate Work area, calculate its intersection area with the window
outer frame and choose the candidate with the largest area.

If the intersection is zero or there is a tie, prefer the primary Logical screen
Work area when the environment identifies one unambiguously. If it cannot be
identified, choose the first candidate in a stable order based on candidate
attributes and log that a fallback was used. This selection provides best-effort
support for independent multi-display setups and does not expand the single
Logical screen commitment.

### GEO-04: Outer frame

Read frame extents in this order:

1. `_NET_FRAME_EXTENTS`, in the format `[left, right, top, bottom]`.
2. `_GTK_FRAME_EXTENTS`, in the same format.
3. If both are missing, use the absolute client geometry directly.

When extents are present:

```text
outer_x = client_x - left
outer_y = client_y - top
outer_w = client_w + left + right
outer_h = client_h + top + bottom
```

### GEO-05: Position formula

Represent the Work area as `(wa_x, wa_y, wa_w, wa_h)` and the outer frame as
`(outer_w, outer_h)`. The target outer-frame top-left corner is:

```text
target_x = wa_x + floor((wa_w - outer_w) / 2)
target_y = wa_y + floor((wa_h - outer_h) / 2)
```

Requirements:

- Use integer floor division, not floating point.
- Negative coordinates are allowed; use the formula when a Work area or display
  has negative coordinates.
- If the window is larger than the Work area, still center it, allowing equal
  overflow on both sides or vertically. Do not clamp or resize it.
- Request the move through EWMH `_NET_MOVERESIZE_WINDOW` and preserve the
  window's width and height.
- Convert coordinates into the message's client or outer-frame semantics before
  sending it. The observable result is that the outer-frame center aligns with
  the Work-area center.
- External tools such as `wmctrl` or `xdotool` may be used only as test
  references, not as runtime dependencies.

When frame extents are missing, use the absolute client geometry observable
through a tool such as `xwininfo` as the outer-frame fallback. Do not guess GNOME
decoration dimensions.

## 6. Tray

### TRAY-01: Protocol and menu

Use the StatusNotifierItem/AppIndicator protocol. The menu has exactly three
English labels:

```text
Pause        (while active; Resume while paused)
Autostart    (checked state comes from the actual file)
Quit
```

- Left-click and right-click both open only the menu; they do not center
  directly or toggle Pause.
- Do not provide `Center now`, a status window, or a settings window.
- Do not display success, failure, or ordinary-skip notifications.

### TRAY-02: Missing host

If no StatusNotifierWatcher/Host is found at startup:

- Write a warning to standard error and the log.
- Continue starting the core features, Trigger, and D-Bus control.
- Do not show a dialog or treat a missing tray as a startup failure.

In 0.1.0, losing the host required a process restart to restore the icon.
After 0.1.0, keep the initialized indicator alive so it automatically
re-registers when the watcher returns.

## 7. Autostart

### AUTO-01: File and defaults

- Autostart is disabled by default.
- The path is fixed at
  `${XDG_CONFIG_HOME:-~/.config}/autostart/wcenter.desktop`.
- Status is determined by whether the file exists, has valid contents, and
  includes the `X-Wcenter-Managed=true` marker. Do not persist intent
  separately.
- Implement desktop-session Autostart only; do not create a systemd system
  service.

### AUTO-02: Write rules

When enabling:

1. Check that the current executable path exists and is executable.
2. Atomically write the managed Autostart entry.
3. Set `Exec=` to the fully quoted absolute path of the current executable.
4. Use a marker such as `X-Wcenter-Managed=true` to claim ownership.

When disabling, remove only the fixed file managed by wcenter. If an
unrecognized, non-managed file already exists at the fixed path, neither
overwrite nor remove it; preserve its state and log the event.

If writing or removing fails, continue reading the menu state from the actual
file contents and log the error. Do not attempt a system-level installation.
Moving the executable does not automatically update an existing Autostart entry.

## 8. CLI

### CLI-01: Entry points

There are seven stable top-level entry points:

```text
wcenter
wcenter --version
wcenter pause
wcenter resume
wcenter status
wcenter quit
wcenter autostart on|off|status
```

`wcenter` is the launch entry point; `pause`, `resume`, `status`, `quit`, and
`autostart` are control entry points. Control commands must connect to an
existing instance in the current session and return `1` if none exists. A control
command must not start a second core instance merely to perform its action.
`--version` is an informational command that prints `wcenter <version>`, returns
`0`, and does not require a running instance or connection to X11 or D-Bus.

### CLI-02: Output

`status` prints exactly:

```text
running (active|paused)
trigger: Ctrl+Alt+C
autostart: on|off
```

`pause`, `resume`, and Autostart changes are idempotent and return `0` on
success. `quit` returns `0` after the request is accepted and the connection
completes. The first version does not promise JSON output.

### CLI-03: Exit codes

- `0`: Success, an idempotent operation, or an ordinary launch that detected an
  existing instance.
- `1`: Failure to register the Trigger, connect to D-Bus, query status, change
  Autostart, or request Quit.
- `2`: Invalid command-line arguments.

Do not provide a `center` subcommand that bypasses the fixed Trigger.

## 9. Logging

### LOG-01: Location and rotation

- Write to both standard error and
  `${XDG_STATE_HOME:-~/.local/state}/wcenter/wcenter.log`.
- Use local time.
- Limit each active and rotated file to 1 MiB (1,048,576 bytes).
- Retain only the current `wcenter.log` and one `wcenter.log.1`.
- If writing would exceed the current file limit, replace the current file with
  `wcenter.log.1` atomically or in an equivalent safe manner, then create a new
  file for the write.
- Do not create timestamped archives or retain more history.

### LOG-02: Contents

Record at least:

- Startup, exit, and Pause/Resume state changes.
- The fixed shortcut name and whether registration succeeded.
- The Current window ID, original coordinates, and target coordinates for every
  Trigger.
- Reason for each silent skip.
- X11, D-Bus, tray, Autostart, and logging operation errors.

Do not log window titles, application names, or other keys the user pressed.
The fixed shortcut name is application configuration and may be logged.

If the log directory or file is not writable, continue the core features and
write only to standard error. A logging failure must not prevent window
centering.

## 10. Architecture

The MVP is a single Rust executable:

- `x11rb`: X11, EWMH properties, `XGrabKey`, and window movement.
- GTK 3 + Ayatana AppIndicator: StatusNotifierItem/AppIndicator tray.
- Session D-Bus: single instance and control interface.
- Rust's native file and logging capabilities: XDG Autostart and rotating logs.

The implementation should separate platform-specific code from pure geometry and
state logic, with at least boundaries for the window system adapter, Trigger
state, Work-area selection, Autostart, and logging. This keeps future platform
work possible, but the first version must not claim support for other platforms.

See [ADR-0001](../adr/0001-use-x11-ewmh-for-centering.md) and
[ADR-0002](../adr/0002-use-x11-grab-for-the-fixed-trigger.md) for details.

## 11. Testing and acceptance

### TEST-01: Automated tests

The following pure logic must have unit tests:

- Work-area intersection area, ties, zero intersection, and fallback.
- Floor division, negative coordinates, oversized windows, and equal overflow in
  the centering formula.
- Outer-frame calculation with and without frame extents.
- Window eligibility based on type, state, and allowed actions.
- Active/Paused transitions and idempotent operations.
- Mapping D-Bus control commands to internal actions.
- Creating and removing Autostart files, refusing to overwrite unrelated files,
  and preserving state after failure.
- Single-old-file rotation after the log reaches 1 MiB.

### TEST-02: Local manual matrix

On Ubuntu GNOME/Xorg, verify at least:

- One normal window each from a GTK/GNOME application, an
  Electron/Chromium-style application, and a terminal.
- Pressing `Ctrl+Alt+C` once centers the window without changing its size.
- Maximized, fullscreen, and minimized windows are skipped silently.
- Top panels and docks are excluded from the center; the window center lands in
  the Work area described by `_NET_WORKAREA`.
- A window larger than the Work area overflows equally on both sides or
  vertically.
- A window without frame extents is accepted using client geometry.
- The Trigger does not move a window while paused and works again after Resume.
- Repeated launches leave only one instance.
- Tray Pause/Resume, Autostart, and Quit work.
- Core and CLI features remain usable without a tray host.
- Startup fails when a simulated Trigger conflict exists.
- The Current window being ineligible results in a silent skip.
- After switching desktops or changing the display layout, the next Trigger uses
  the live Work area.

Synthetic X11 test windows may cover the oversized-window boundary. Independent
multi-display testing should be performed manually on a best-effort basis, but a
single Logical screen is a blocking acceptance condition.

### TEST-03: Precision

- With outer-frame extents, the outer-frame center and Work-area center differ by
  no more than 2 px.
- Without outer-frame extents, the absolute client-geometry center and Work-area
  center differ by no more than 2 px.
- Compositor shadows, rounded corners, and visual decoration are excluded from
  precision evaluation.
- Record original and target coordinates in the log for each sample.

### TEST-04: Trigger replay probe

Use independent test processes to record key events. The committed isolated tests
lock in the current decision:

- While active, the test window receives zero Triggers and wcenter centers exactly
  once for each press.
- While paused, the test window receives zero Triggers and the window does not
  move at all.
- Three consecutive Triggers produce three centers with no extra feedback, and
  all injected modifiers and `c` are released.
- If a future replay experiment succeeds and changes the ADR, this test must be
  changed at the same time to assert that the test window receives exactly one
  Trigger press and release; the existing assertions must not simply be
  loosened.

This probe remains a maintenance gate, not a public feature promise of the MVP.

## 12. Known limitations

- The focused application is not guaranteed to receive the shortcut.
- Wayland and other platforms are not supported.
- The shortcut, press count, timing window, and custom actions are not
  configurable.
- There is no settings window, status window, notification, or immediate-center
  action in the menu.
- Shortcut conflicts do not trigger automatic retries or fallback shortcuts.
- Multi-Logical-screen and GNOME-specific Work-area geometry are best-effort.
- The `_GTK_WORKAREAS_D<n>` format `CARDINAL[4] = x,y,w,h` has been probed in the
  isolated Xvfb and GNOME/Mutter environments. The complete mapping from
  independent monitors to their corresponding Work areas has not been confirmed
  on the target machine.
- `_KDE_NET_WM_WINDOW_TYPE_OVERRIDE` is accepted only when the window also
  explicitly includes `_NET_WM_WINDOW_TYPE_NORMAL` and `_NET_WM_ACTION_MOVE`.
  A real Weixin installation has not been verified.
- If the tray host is missing at startup, the icon requires a process
  restart once the host is available.
- The first version does not provide an uninstaller. Removing the deb or binary
  does not automatically disable Autostart.

## 13. MVP completion definition

The MVP is complete only when all of the following conditions are satisfied. All
conditions are satisfied:

1. The source builds on Ubuntu 22.04/GNOME 42/Xorg; the build machine has the
   GTK 3 and Ayatana AppIndicator development packages installed.
2. Unit tests pass.
3. `wcenter` startup, single-instance behavior, Trigger centering,
   Pause/Resume, Quit, Autostart, and logging pass manual acceptance.
4. The menu works when a tray is present, and the degradation path works when no
   tray host exists.
5. Window-movement precision satisfies TEST-03.
6. The replay experiment has a clear conclusion. Whether it succeeds or fails,
   it must not change this specification's public Trigger contract.
