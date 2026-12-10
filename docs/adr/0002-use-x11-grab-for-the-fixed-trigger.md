# Use an X11 grab for the fixed trigger

The MVP has one fixed Trigger, `Ctrl+Alt+C`, and must work without registering a GNOME custom keybinding. We will use an X11 passive grab on the root window, treat a grab conflict as a startup failure, keep the grab while paused, and provide no centered action through D-Bus or the tray.

## Considered Options

- **GNOME custom shortcut:** can integrate with shell key dispatch, but couples the trigger to GNOME and would require managing user settings.
- **X11 grab with possible application cooperation:** closer to a globally shared shortcut, but requires replay behavior that must not duplicate the action or freeze the keyboard.
- **X11 grab with an exclusive public contract:** predictable and independent of the desktop shell, at the cost of not guaranteeing that the focused application receives the key.

## Consequences

The public MVP contract does not promise that the focused application also receives `Ctrl+Alt+C`. The isolated two-process experiment failed to prove exact forwarding, so ADR-0003 keeps the grab non-replaying with `XAllowEvents(AsyncKeyboard)`. A future replay change requires the same exact-once proof and a new decision record. The application never queries or guesses which process owns a conflicting grab.
