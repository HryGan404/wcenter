# Wcenter

Wcenter is a desktop utility that centers the Current window without resizing
it.

## Language

**Platform**:
An operating-system environment with a dedicated wcenter adapter for window
discovery, Work areas, window movement, the Trigger, tray integration,
single-instance control, diagnostics, and Autostart.
_Avoid_: Operating system, OS target

**Supported platform**:
A Platform for which wcenter publishes installable artifacts and has completed
its declared physical acceptance checks.
_Avoid_: Best-effort platform, build target

**Windows build**:
A wcenter executable and installer built for Windows 11 x64 but not yet a
**Supported platform** until physical acceptance is complete.
_Avoid_: Windows support, Windows-compatible release

**Centering**:
Moving the **Current window** without resizing it so that its outer frame is centered in its target **Work area**.
_Avoid_: Maximizing, filling, resizing to center

**Current window**:
The foreground top-level application window when the **Trigger** occurs.
_Avoid_: Last focused window, most recently used window

**Eligible window**:
A normal, visible, top-level application window that supports being moved.
_Avoid_: Active window, client window

**Trigger**:
Pressing the fixed `Ctrl+Alt+C` shortcut while wcenter is running and not in **Pause**.
_Avoid_: Hotkey, command key

**Work area**:
The part of a **Display** available to application windows after the Platform's
panel, taskbar, dock, and similar reserved regions are excluded.
_Avoid_: Display area, screen area, full monitor, virtual desktop

**Logical screen**:
The desktop coordinate space in which windows are positioned.
_Avoid_: Physical monitor, output

**Display**:
A physical or virtual output with its own rectangular coordinate space and
**Work area**.
_Avoid_: Logical screen, screen

**Pause**:
A wcenter state in which **Trigger** presses are ignored while the core process remains running.
_Avoid_: Stop, disable, suspend

**Autostart**:
Starting wcenter automatically when the user's desktop session begins.
_Avoid_: System service, boot startup

**Application window**:
An Eligible window opened by a user-facing desktop application. It excludes
wcenter itself and shell surfaces such as the desktop, taskbar, Start menu,
search, notifications, tooltips, and dialogs.
_Avoid_: Top-level window, foreground window, process window

**Foreground window**:
The visible top-level application window with keyboard focus when the
**Trigger** occurs.
_Avoid_: Last active window, owner window, process main window

**Release artifact**:
A downloadable product file or verification manifest attached to a versioned
GitHub Release for a **Supported platform**. A release may contain a platform
installer, a portable executable, and verification manifests; an unverified
build is not a **Release artifact**.
_Avoid_: Build output, download, binary

**Compatibility level**:
The declared amount of verification for a Platform. Supported requires
installable artifacts, automated or structural checks, and the physical
acceptance checks declared for that Platform. Best-effort means compatibility
may work but is not claimed as verified.
_Avoid_: Fully compatible, universal support, works everywhere

**Candidate icon**:
An unreviewed icon preview that is not a **Release artifact** and is not
installed by a package.
_Avoid_: Placeholder icon, final icon

**Fallback icon**:
The operating system's generic application icon used when wcenter has no
approved product icon; it identifies a tray entry without representing wcenter's
brand.
_Avoid_: Candidate icon, product icon, final icon
