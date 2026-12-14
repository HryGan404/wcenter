# Expose Windows runtime control events

The Windows resident runtime accepts Pause, Resume, and Quit through a private
`WM_APP` message handled by the same message-only-window thread that receives
`WM_HOTKEY`. The message loop owns the one `ApplicationService`; control events
call that service directly. `Pause` does not call `UnregisterHotKey`, and
`Resume` does not register the Trigger again. The message-only window exposes a
small cloneable control handle that only posts the private command while its
shared liveness lock excludes window destruction.

## Considered Options

- **A second runtime Active/Paused state:** could let another thread inspect and
  mutate state, but would duplicate the service's authoritative state and make
  hotkey and control races possible.
- **A shared Mutex around ApplicationService:** could coordinate threads, but
  would extend service lock contention into the message loop and make the
  existing service seam a general cross-thread runtime API.
- **Private same-thread window messages:** preserves service-thread affinity,
  reuses the existing message loop, and keeps hotkey registration lifetime
  independent from Pause.

## Consequences

The runtime control seam is internal and does not implement the #17 named-pipe
protocol, CLI status/control, a tray control surface, or any public centering
entry point. A control handle stores no raw pointer surface and uses a shared
liveness check so a post cannot race window destruction. A failed post is
reported to the caller. Quit releases the hotkey after the message loop exits,
and the same message loop remains running after ordinary Trigger errors.
