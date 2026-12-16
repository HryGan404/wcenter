# wcenter

English | [简体中文](README.zh-CN.md)

`wcenter` is a small Linux X11 desktop utility. Press `Ctrl+Alt+C` to move the
Current window to the center of its Work area without changing its size. The
Work area excludes the space occupied by top panels and docks.

## Features

- The Trigger is fixed at `Ctrl+Alt+C`; custom shortcuts are not supported yet.
- Only normal, visible, movable windows are processed. Maximized, fullscreen,
  hidden, desktop, dock, menu, and dialog windows are skipped.
- The utility provides a tray menu, command-line control, desktop-session
  Autostart, and diagnostic logs.
- A session D-Bus name ensures that only one instance runs per session.

## Support

The supported environment is an X11 session on Ubuntu 22.04 x86_64. Package
builds and structural checks run on Ubuntu 22.04 x86_64, and application
behavior has passed isolated Xvfb and GNOME 42/Mutter X11 checks. Full physical
Ubuntu/Xorg acceptance has also passed, including real login-session Autostart,
tray mouse interaction, and independent multi-display testing. Ubuntu 24.04 and
26.04 x86_64 may work but have not completed acceptance testing. Wayland,
Windows, macOS, and non-x86_64 architectures are not supported.

The runtime requires an EWMH-compatible window manager and the user's D-Bus
session bus. The tray also requires a StatusNotifier/AppIndicator host; without
one, the other features continue to work.

The release workflow publishes a Debian package (`.deb`) for each matching
version tag. An AppImage is not available yet.

## Installation

From [GitHub Releases](https://github.com/HryGan404/wcenter/releases), download
`wcenter_<version>_amd64.deb` and `SHA256SUMS`, place both files in the same
directory, and run:

```bash
sha256sum -c SHA256SUMS
sudo apt install ./wcenter_0.1.1_amd64.deb
wcenter --version
```

The deb installs the executable at `/usr/bin/wcenter`, along with a desktop
entry, the English and Chinese READMEs, the license, and the copyright file. It
does not launch the utility, enable Autostart, or create a system service.

On Ubuntu GNOME, the tray icon requires
`gnome-shell-extension-appindicator`.

### Build from source

The following commands use Ubuntu 22.04 as an example. First install the build
dependencies and Rust 1.85.0:

```bash
sudo apt update
sudo apt install build-essential pkg-config libx11-dev libgtk-3-dev libayatana-appindicator3-dev
curl --proto '=https' --tlsv1.2 -sSf https://sh.rustup.rs | sh
rustup toolchain install 1.85.0 --profile minimal --component rustfmt --component clippy
```

Build and run from the repository root:

```bash
cargo +1.85.0 build --release --locked
./target/release/wcenter
```

To invoke `wcenter` from any directory, install it under your home directory:

```bash
install -Dm755 target/release/wcenter "$HOME/.local/bin/wcenter"
```

Make sure `$HOME/.local/bin` is in `PATH`. When Autostart is enabled, the
entry's `Exec=` contains the absolute path of the current executable. After
moving the executable, run `wcenter autostart off` and `wcenter autostart on`
again.

## Quick start

Confirm that the desktop is using X11/Xorg, then start `wcenter`:

```bash
wcenter
```

The utility stays resident and does not return the terminal prompt while it is
running. Switch to a normal application window, drag it away from the center,
and press `Ctrl+Alt+C` to center it in its Work area. Stop the utility with:

```bash
wcenter quit
```

## Usage

### Trigger

`wcenter` registers `Ctrl+Alt+C` exclusively. Every press reads the Current
window and Work area again.

A window is moved only when all of the following are true:

- `_NET_ACTIVE_WINDOW` points to the window;
- the window is in the window manager's client list;
- the window is visible and not hidden;
- the window is neither maximized nor fullscreen and permits movement;
- an explicit `_NET_WM_WINDOW_TYPE_NORMAL` may be combined only with
  `_KDE_NET_WM_WINDOW_TYPE_OVERRIDE`; the window must explicitly allow
  `_NET_WM_ACTION_MOVE`;
- the window is not a dialog, menu, tooltip, desktop, dock, or another special
  window type.

Windows that do not meet these conditions are skipped, and the reason is logged.
If another X11 client already owns the Trigger, startup fails. `wcenter` does not
switch shortcuts automatically.

### Command line

```text
wcenter [--version|pause|resume|status|quit]
wcenter autostart on|off|status
```

| Command | Description |
| --- | --- |
| `wcenter` | Start the resident instance; exit immediately if one already exists |
| `wcenter --version` | Print `wcenter <version>` |
| `wcenter pause` | Pause the current process lifetime |
| `wcenter resume` | Resume the current process lifetime |
| `wcenter status` | Print the run, Trigger, and Autostart status |
| `wcenter quit` | Stop the current instance |
| `wcenter autostart on` | Enable Autostart |
| `wcenter autostart off` | Disable Autostart |
| `wcenter autostart status` | Print the Autostart status |

Except for `--version`, control commands require an existing `wcenter` instance
in the current session.

`wcenter status` produces output in this format:

```text
running (active)
trigger: Ctrl+Alt+C
autostart: off
```

`pause` and `resume` are idempotent. A Pause lasts only for the current process
lifetime; a restart returns to the active state. While paused, `wcenter` still
holds the shortcut grab but does not center windows.

Exit codes:

| Exit code | Meaning |
| --- | --- |
| `0` | Success, an idempotent operation, or an existing instance was detected |
| `1` | Unable to connect to the instance, Trigger registration failed, or an operation failed |
| `2` | Invalid command-line arguments |

### Tray

The launcher and tray share the monochrome Aperture icon. Desktops with
symbolic icon support can recolor it. The tray also selects graphite or white
based on the GTK theme. Contrast may vary on panels that use an independent
theme and do not recolor symbolic icons.

The tray menu is always in English and contains only `Pause`/`Resume`,
`Autostart`, and `Quit`. The StatusNotifier menu does not provide a centering
action. If the tray host temporarily disappears after the icon has been
registered, the icon returns automatically when the host comes back.

### Autostart

The Autostart entry has a fixed path:

```text
${XDG_CONFIG_HOME:-$HOME/.config}/autostart/wcenter.desktop
```

`wcenter` only modifies or removes a valid Autostart entry. The entry must
contain a `[Desktop Entry]` group, `Type=Application`, a non-empty `Name`, an
absolute `Exec` path, and exactly one `X-Wcenter-Managed=true` marker. Parsing
also rejects duplicate groups or key fields. If another file already exists at
that path, it is not overwritten. Uninstalling the deb does not remove an
Autostart entry that the user enabled. While an instance is running, disable it
before uninstalling:

```bash
wcenter autostart off
```

### Logs

Diagnostics are written to both standard error and:

```text
${XDG_STATE_HOME:-$HOME/.local/state}/wcenter/wcenter.log
```

The log records the process lifecycle, Trigger registration results, window
IDs, original and target coordinates, Work areas, window skip reasons, and X11,
D-Bus, tray, Autostart, and logging errors. It does not record window titles,
application names, or other keys.

Each log file is limited to 1 MiB. When the limit is exceeded, the old file is
rotated to `wcenter.log.1`, and only one previous log is retained. If logging
fails, diagnostics are still written to standard error.

## Implementation and architecture

### Trigger flow

```text
Ctrl+Alt+C
    │
    ▼
X11 passive key grab ─────► ApplicationService
                              │
                    ┌─────────┼──────────┐
                    ▼         ▼          ▼
              Current window  Work area     Window move
              EWMH/RandR      GTK/EWMH      _NET_MOVERESIZE_WINDOW
```

A Trigger is processed as follows:

1. `X11WindowSystem` registers `Ctrl+Alt+C` on the root window.
2. `ApplicationService` checks whether the process is paused.
3. It reads the Current window from `_NET_ACTIVE_WINDOW`.
4. It checks the mapped state, window type, `_NET_WM_STATE`, and
   `_NET_WM_ALLOWED_ACTIONS`.
5. It reads `_GTK_WORKAREAS_D<n>`; if the property is absent or malformed, it
   reads the current desktop's `_NET_WORKAREA`.
6. It combines the client geometry with `_NET_FRAME_EXTENTS` or
   `_GTK_FRAME_EXTENTS` to calculate the outer frame and target position.
7. It asks the window manager to move the window with
   `_NET_MOVERESIZE_WINDOW`, passing the original client size.

If the window intersects multiple Work areas, the utility chooses the one with
the largest intersection. If intersections tie, it uses the primary Work area
reported by RandR when that area is among the tied candidates; otherwise it uses
the candidate with the lowest index. With no intersection, it prefers an
identifiable primary Work area and otherwise uses the candidate with the lowest
index.

### Modules

```text
src/
├── main.rs              # process entry point and exit codes
├── cli.rs               # command-line parsing and output
├── application.rs       # run state, centering rules, and request interface
├── system.rs            # WindowSystem trait and window-system data
├── lib.rs               # shared library entry point
├── bin/
│   └── wcenter-installer.rs  # Windows MSI helper
├── effects.rs           # shared effect interfaces
├── effects/
│   ├── autostart.rs     # managed startup configuration
│   └── diagnostics.rs   # runtime diagnostics
├── platforms.rs         # Platform module selection
└── platforms/
    ├── windows.rs       # Windows entry point
    ├── linux.rs         # Linux entry point
    ├── linux/
    │   ├── daemon.rs    # resident process and event loop
    │   ├── control.rs   # D-Bus ownership and control interface
    │   ├── x11.rs       # X11/EWMH adapter
    │   ├── tray.rs      # StatusNotifier/dbusmenu adapter
    │   ├── autostart.rs # XDG Autostart files
    │   └── logging.rs   # standard error and rotating log
    └── windows/
        ├── cli.rs       # Windows command dispatch
        ├── runtime.rs   # resident process and event loop
        ├── control.rs   # named-pipe control interface
        ├── window.rs    # Win32 window adapter
        ├── hotkey.rs    # Win32 Trigger and message window
        ├── tray.rs      # notification-area adapter
        ├── autostart.rs # current-user Run value
        ├── diagnostics.rs
        ├── installer.rs
        └── path.rs
```

`ApplicationService` owns the Active/Paused state and handles `Pause`, `Resume`,
`Status`, `Autostart`, `Trigger`, and `Quit` requests. The Trigger, CLI, tray,
and D-Bus all route operations through this service.

`system.rs` defines `WindowSystem`, and `platforms/linux/x11.rs` implements it.
EWMH property reads, key grabs, geometry calculations, and move requests live in
the X11 adapter. `platforms/linux/control.rs` exposes the D-Bus control interface
at `org.wcenter.Wcenter`, `/org/wcenter/Wcenter`, and `org.wcenter.Control1`.

### Startup

At startup, the utility first requests its session D-Bus name. If the name is
already owned, it exits without connecting to X11. After acquiring the name, it
connects to X11, checks the required EWMH capabilities, registers
`Ctrl+Alt+C`, initializes the tray, and enters the event loop.

A Trigger conflict causes startup to fail. A tray initialization failure is only
logged and does not affect the core features. A single Trigger processing error
during runtime is logged, and the process continues.

## Development

Use the same [verification entry point](docs/verification.md) on Ubuntu and
Windows. Install Rust 1.85.0 with rustfmt and Clippy, plus Python 3.10 or newer.
Ubuntu also needs these dependencies.

```bash
sudo apt update
sudo apt install build-essential pkg-config libx11-dev libgtk-3-dev \
  libayatana-appindicator3-dev desktop-file-utils dbus-x11 xvfb x11-utils xdotool
```

Run the following in an activated Python virtual environment. On Windows, use
native PowerShell and the MSVC toolchain. The checks leave installed packages
and existing wcenter instances alone.

```text
python -m pip install PyYAML==6.0.2
python scripts/verify.py
```

Ubuntu developers can add `--cross-windows` for an MSVC compile check.
Native Windows CI and [physical desktop acceptance](docs/windows-11-physical-acceptance.md)
cover the remaining platform behavior.

Build and check the deb on Ubuntu:

```bash
./scripts/package-deb.sh
./scripts/check-deb.sh
./scripts/checksums.sh
```

When Git has no usable maintainer identity, packaging accepts
`WCENTER_MAINTAINER_EMAIL` (and optionally `WCENTER_MAINTAINER_NAME`).

The deb is written to `dist/`. The check script verifies its control fields,
declared dependencies, that every resolved ELF library belongs to an installed
package, key runtime libraries and their package ownership, installation paths,
directory and file modes, Desktop Entry, and `wcenter --version`.

### Code conventions

`ApplicationService` owns the Active/Paused state and the centering rules. The
window system, Autostart, and logging plug in through the `WindowSystem`,
`Autostart`, and `Diagnostics` interfaces. Every Trigger reads the Current window
and Work area again, and `Ctrl+Alt+C` is the only public centering entry point.

Add a decision record under `docs/adr/` when desktop compatibility, Trigger
behavior, or the release baseline changes. See [GLOSSARY.md](GLOSSARY.md) for
domain terms and [docs/specs/mvp.md](docs/specs/mvp.md) for the behavioral
specification.

### Commits and releases

Commit messages follow Conventional Commits, for example:

```text
feat: support a new window eligibility rule
fix: keep tray state in sync after autostart failures
docs: clarify installation prerequisites
```

CI checks formatting, runs Clippy and tests, builds the release binary and deb,
and generates SHA256 checksums on Ubuntu 22.04. The `ubuntu-22.04` runner is
deprecated and must be replaced before GitHub retires it in April 2027.

Release tags use the `v<semver>` format. The tag version must match the release
version in `Cargo.toml` and `CHANGELOG.md`, and the version-qualified download
examples in both READMEs. See
[docs/releasing.md](docs/releasing.md) for the complete process.

## Known limitations

- Wayland is not supported.
- The focused application is not guaranteed to receive `Ctrl+Alt+C`.
- A single Logical screen is the reliable support scope.
- Independent multi-display selection uses the window's intersection with each
  Work area, but GNOME-specific layouts remain best-effort.
- When frame extents are missing, the client geometry is used. Shadows drawn by
  the compositor do not participate in the calculation.
- If no tray host is available at startup, restart `wcenter` once the host is available.
- An AppImage, automatic updates, and a settings UI are not available yet.

## Verification status

Normal-window centering, size preservation, Work-area calculation, Pause/Resume,
Quit, single-instance behavior, Trigger conflicts, StatusNotifier control,
Autostart file management, and log rotation have been verified in Xvfb, a
private D-Bus session, and GNOME 42.9/Mutter X11.

Physical Ubuntu/Xorg acceptance, Autostart from a real login session, mouse
interaction with the tray icon, and independent physical multi-display testing
have now passed on the target Ubuntu 22.04/Xorg machine.

## License

wcenter is available under the [MIT License](LICENSE).
