# wcenter

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="packaging/icons/wcenter-white-symbolic.svg">
  <img src="docs/assets/wcenter.svg" alt="Wcenter logo" width="128" height="128">
</picture>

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

- **Windows 11 x64** — Run the portable EXE or install the per-user MSI.
- **Ubuntu 22.04 x86_64** — Choose **Ubuntu on Xorg** at sign-in.
  Run `echo "$XDG_SESSION_TYPE"` to confirm it prints `x11`. Wcenter needs an
  EWMH-compatible window manager and a D-Bus session bus. On GNOME, the tray
  icon also needs `gnome-shell-extension-appindicator`.

### Windows 11

Download `SHA256SUMS` and one of these files from the
[latest release](https://github.com/HryGan404/wcenter/releases/latest)
into the same empty directory.

- Install `wcenter-<version>-windows-x64.msi` for your account and launch it from Start.
- Save the portable `wcenter-<version>-windows-x64.exe` in a permanent location and double-click it.

Both files are unsigned and may trigger Microsoft Defender SmartScreen.
In PowerShell in the download directory, compare the SHA-256 hash to the entry
for that filename before opening the file.

```powershell
Get-FileHash .\wcenter-*-windows-x64.* -Algorithm SHA256 | Format-List Path, Hash
Get-Content .\SHA256SUMS
```

### Ubuntu X11

Download the `.deb` and `SHA256SUMS` from the
[latest release](https://github.com/HryGan404/wcenter/releases/latest)
into the same empty directory. Run these commands there to identify the deb
from the manifest, verify it and install it.

```bash
deb=$(awk '$2 ~ /^wcenter_[0-9]+\.[0-9]+\.[0-9]+_amd64\.deb$/ {print $2}' SHA256SUMS)
test -f "$deb" && sha256sum --ignore-missing -c SHA256SUMS && sudo apt install "./$deb"
```

Start Wcenter from the applications menu or run `wcenter` in a terminal.

## Usage

Focus a regular window, move it off center, then press
`Ctrl+Alt+C`. The window moves once.
You can drag it elsewhere until you want to center it again.

Wcenter only moves visible, movable application windows. It skips maximized,
fullscreen, and minimized windows, as well as menus and dialogs.

Use the tray menu to **Pause** or **Resume** centering, toggle **Autostart**
at sign-in, or **Quit**. Pausing keeps the shortcut reserved. Restarting
Wcenter resumes centering.

### CLI

With Wcenter running, open another terminal to check its status and enable
autostart. The example uses the default MSI path. For the portable version, set
`$exe` to the full path of the downloaded file.

```powershell
$exe = "$env:LOCALAPPDATA\Programs\wcenter\wcenter.exe"
& $exe status
& $exe autostart on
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

Wcenter supports Windows 11 x64 and Ubuntu 22.04 x86_64 on X11.
Wayland and macOS are unsupported.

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
