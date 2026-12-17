# Use one console-aware Windows executable

> The physical release requirement is superseded by [ADR-0010](0010-publish-both-platforms-together.md).

Windows will ship one `wcenter.exe` using the GUI subsystem. A normal launch has
no console window; when invoked from a terminal, the same executable attaches to
the parent console so CLI commands retain their shared output and exit-code
contract. The executable registers `Ctrl+Alt+C` with `RegisterHotKey` and
`MOD_NOREPEAT`, keeps that registration while paused, and recreates only its
notification-area icon after the shell broadcasts `TaskbarCreated`.

The named mutex and named pipe that enforce one daemon per user session include
the current user's SID in their names. Window placement uses
`SetWindowPos` with `SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE`; a placement
request never resizes, raises, or activates a window, and wcenter does not wait
for an unresponsive target application.

## Considered Options

- **A console-subsystem executable:** simplifies direct CLI startup but opens a
  persistent console during normal launch and Autostart.
- **Separate GUI and CLI executables:** removes console-mode branching but
  creates two public commands and two artifacts that users must keep together.
- **Dropping the hotkey while paused:** releases the shortcut to other
  applications, but makes Resume fail if another process takes it and weakens
  the distinction between Pause and Quit.

## Consequences

Only successful command output should be visible from a terminal; a normal
launch must not allocate or flash an unsolicited console. Explorer restarts do
not restart the daemon or release the Trigger. Automated tests can cover console
attachment, request handling, and adapter decisions, but real GUI-subsystem
console behavior, shell restart recovery, hotkey conflicts, and nonblocking
placement require human Windows 11 acceptance.
