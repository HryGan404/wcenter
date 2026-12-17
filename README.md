# Wcenter

![Wcenter logo](docs/assets/wcenter.svg)

Center the current window on Windows 11 and Ubuntu X11 with Ctrl+Alt+C, without resizing it.

English · [简体中文](README.zh-CN.md)

Wcenter runs in the background. Press the shortcut to center the focused window
in the space left by the taskbar, panels, and dock. If the window spans two
displays, Wcenter chooses the work area that contains more of the window.

## Table of Contents

- [Install](#install)
  - [Dependencies](#dependencies)
  - [Windows 11](#windows-11)
  - [Ubuntu X11](#ubuntu-x11)
- [Usage](#usage)
  - [CLI](#cli)
- [Support](#support)
- [Troubleshooting](#troubleshooting)
- [Contributing](#contributing)
- [License](#license)

## Install

### Dependencies

- **Windows 11 x64** — Install Visual Studio C++ Build Tools, the Windows SDK,
  and [rustup](https://rustup.rs/) with the x64 MSVC toolchain.
- **Ubuntu 22.04 x86_64** — Choose **Ubuntu on Xorg** at sign-in.
  Run `echo "$XDG_SESSION_TYPE"` to confirm it prints `x11`. Wcenter needs an
  EWMH-compatible window manager and a D-Bus session bus. On GNOME, the tray
  icon also needs `gnome-shell-extension-appindicator`.

### Windows 11

Download and extract the source for this revision, or use your local checkout.
Open PowerShell in the repository root and build the executable.

```powershell
rustup toolchain install 1.85.0 --profile minimal
cargo +1.85.0 build --locked --release --bin wcenter
```

Double-click `target\release\wcenter.exe` in File Explorer to start Wcenter.
Its icon appears in the taskbar notification area.

### Ubuntu X11

Download the `.deb` and `SHA256SUMS` from the same
[GitHub release](https://github.com/HryGan404/wcenter/releases).
In the download directory, verify the checksum and install the package.
This example uses version 0.1.1.

```bash
sha256sum -c SHA256SUMS && sudo apt install ./wcenter_0.1.1_amd64.deb
```

Start Wcenter from the applications menu or run `wcenter` in a terminal.

## Usage

Focus a regular window, move it off center, then press
<kbd>Ctrl</kbd> + <kbd>Alt</kbd> + <kbd>C</kbd>. The window moves once.
You can drag it elsewhere until you want to center it again.

Wcenter only moves visible, movable application windows. It skips maximized,
fullscreen, and minimized windows, as well as menus and dialogs.

Use the tray menu to **Pause** or **Resume** centering, toggle **Autostart**
at sign-in, or **Quit**. Pausing keeps the shortcut reserved. Restarting
Wcenter resumes centering.

### CLI

With Wcenter running, open another terminal to check its status and enable
autostart. On Windows, run these commands from the repository root.

```powershell
.\target\release\wcenter.exe status
.\target\release\wcenter.exe autostart on
```

On Ubuntu, use the installed command.

```bash
wcenter status
wcenter autostart on
```

| Argument | Action |
| --- | --- |
| No arguments | Start Wcenter or exit if it is already running |
| `status` | Show the run state, shortcut, and autostart setting |
| `pause` / `resume` | Pause or resume centering |
| `autostart on` / `autostart off` | Enable or disable launch at sign-in |
| `autostart status` | Show the autostart setting |
| `quit` | Stop the current instance |
| `--version` | Print the version even when Wcenter is stopped |

Autostart stores the absolute path to the executable. Before moving it or
removing the deb, run `autostart off` through the running instance. After a
move, start Wcenter from its new location and enable autostart again.

## Support

The current stable release does not support Windows 11 x64. Use the
[Windows source build](#windows-11). The [deb](#ubuntu-x11) targets
Ubuntu 22.04 x86_64 with X11. Wayland and macOS are unsupported.

## Troubleshooting

If Wcenter fails to start, check whether another app has registered
`Ctrl+Alt+C`. The shortcut is fixed. If a window stays put, check that
`status` shows `running (active)` and try a window that isn't maximized.

Logs record shortcut conflicts and reasons for skipping windows. They omit
window titles and application names.

| Desktop | Log file |
| --- | --- |
| Windows | `%LOCALAPPDATA%\wcenter\logs\wcenter.log` |
| Ubuntu | `${XDG_STATE_HOME:-$HOME/.local/state}/wcenter/wcenter.log` |

## Contributing

Questions and bug reports are welcome in [GitHub Issues](https://github.com/HryGan404/wcenter/issues).
For window placement issues, include your desktop, display layout, and steps to reproduce.

Pull requests are welcome. Follow [Conventional Commits](https://www.conventionalcommits.org/).
Set up the [development dependencies](docs/verification.md) and run
`python scripts/verify.py` on Windows or Ubuntu before submitting changes.

## License

[MIT](LICENSE) © 2026 HryGan404.
