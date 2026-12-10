# Wcenter

Wcenter is an X11 desktop utility that centers the Current window without resizing it.

## Language

**Centering**:
Moving the **Current window** without resizing it so that its outer frame is centered in its target **Work area**.
_Avoid_: Maximizing, filling, resizing to center

**Current window**:
The top-level client reported by `_NET_ACTIVE_WINDOW` when the **Trigger** occurs.
_Avoid_: Last focused window, most recently used window

**Eligible window**:
A normal, visible, top-level application window that supports being moved.
_Avoid_: Active window, client window

**Trigger**:
Pressing the fixed `Ctrl+Alt+C` shortcut while wcenter is running and not in **Pause**.
_Avoid_: Hotkey, command key

**Work area**:
The part of a **Logical screen** available to application windows after desktop panels and docks are excluded.
_Avoid_: Display area, screen area, full monitor

**Logical screen**:
The X11 desktop coordinate space in which windows are positioned.
_Avoid_: Physical monitor, output

**Pause**:
A wcenter state in which **Trigger** presses are ignored while the core process remains running.
_Avoid_: Stop, disable, suspend

**Autostart**:
Starting wcenter automatically when the user's desktop session begins.
_Avoid_: System service, boot startup
