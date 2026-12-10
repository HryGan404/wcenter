# Keep the fixed Trigger input non-replaying

The fixed `Ctrl+Alt+C` Trigger will continue to consume the grabbed key with
`XAllowEvents(AsyncKeyboard)`. It will not enable
`XAllowEvents(ReplayKeyboard)`, and the public contract still does not promise
that the focused application receives the Trigger.

## Considered Options

- **Enable `ReplayKeyboard`:** potentially lets the focused application receive
  the Trigger as well as wcenter. This requires the focused application to
  receive exactly one Trigger press and release, wcenter to center exactly once,
  paused wcenter to forward without centering, and all modifier keys to be
  released.
- **Keep `AsyncKeyboard`:** guarantees the existing exclusive X11 grab behavior,
  preserving predictable Trigger delivery to wcenter while not claiming to
  cooperate with application shortcuts.

## Experiment

The isolated probe used an Xvfb display with no window manager. A target
application and a grabbing client were separate processes. The grabbing client
registered the four common Ctrl+Alt+C modifier variants and a test supervisor
injected the key sequence with XTEST; the integration test uses a second
supervisor connection with a minimal EWMH move observer. Separate control runs
established:

1. With no grab, the target received three presses and three releases: Ctrl, Alt,
   and `c`.
2. With a grab and `AsyncKeyboard`, the target received Ctrl and Alt but not the
   grabbed `c`.
3. With a grab and `ReplayKeyboard`, the target again received Ctrl and Alt but
   not the grabbed `c`.
4. A wcenter daemon run against an independent `xev` target centered exactly
   once, but the target recorded zero Ctrl+Alt+C presses and releases.

Replay therefore failed the required exact-forwarding condition in the isolated
environment. It did not provide a stable benefit over the existing non-replay
path, and the observed incomplete modifier sequence is a stuck-input risk. The
production adapter remains non-replaying.

## Consequences

- The only public Trigger remains one `Ctrl+Alt+C` press through the root-window
  grab. There is no D-Bus or CLI centering action.
- Active presses center at most once per accepted press. Paused presses are
  consumed by the grab and never center.
- Tests must continue to prove zero application Trigger forwarding, exactly one
  action per active press, zero action while paused, no feedback loop over
  repeated presses, and no held Ctrl/Alt/C keycodes.
- A future replay change requires a new ADR and must repeat the two-process
  experiment against the supported Ubuntu GNOME/Xorg environment. Passing that
  experiment may enable replay as an internal enhancement, but must not create a
  second public action path or change the stated public contract.
- An X11 error while allowing Trigger events is logged and the daemon continues;
  such a processing error is not a reason to terminate the resident process.
