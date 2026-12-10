# Use X11/EWMH for MVP centering

The MVP must center the Current window on X11 while remaining separate from any one desktop shell. We will read `_NET_ACTIVE_WINDOW`, resolve the target work area from EWMH or its verified GTK work-area extension, and move the window through `_NET_MOVERESIZE_WINDOW`; GNOME's `move-to-center` action and external utilities such as `wmctrl` are reference or test tools, not runtime dependencies.

## Considered Options

- **GNOME `move-to-center`:** delegates geometry to the shell, but binds the core action to GNOME settings and gives less control over eligibility and fallback behavior.
- **External `wmctrl`/`xdotool`:** short to implement, but adds process execution and opaque failure modes to a resident desktop tool.
- **Native X11/EWMH:** keeps the behavior testable and leaves a clear platform boundary for future backends.

## Consequences

A single logical screen is the reliable MVP target. Independent multi-display placement is best-effort because per-display work areas require a verified `_GTK_WORKAREAS` adapter and otherwise fall back to the current desktop's `_NET_WORKAREA`. Missing frame extents fall back to client geometry rather than guessed desktop decoration sizes.
