# Development verification

Run `python scripts/verify.py` from the repository root on either development
host. The script stops on the first failed command. It uses Rust 1.85.0 by
default and respects an explicit `RUSTUP_TOOLCHAIN` override. Keep the default
when reproducing CI.

## Setup

Install Git, rustup, and Python 3.10 or later. CI uses Python 3.12. In a Python
virtual environment, run these commands once.

```text
rustup toolchain install 1.85.0 --profile minimal --component rustfmt --component clippy
python -m pip install PyYAML==6.0.2
```

- On Ubuntu 22.04 x86_64, install the native dependencies below.

  ```bash
  sudo apt update
  sudo apt install build-essential pkg-config libx11-dev libgtk-3-dev \
    libayatana-appindicator3-dev desktop-file-utils dbus-x11 xvfb x11-utils xdotool
  ```

  Use `python3 -m venv .venv` and `source .venv/bin/activate` to create and
  activate a virtual environment. Keep Cargo's default target directory so
  the X11 tests can find `target/release/wcenter`.
- On Windows 11 x64, install the Visual Studio C++ build tools and Windows SDK.
  Use the x64 MSVC rustup host in PowerShell. Create the environment with
  `py -3 -m venv .venv` and activate it with `.\.venv\Scripts\Activate.ps1`.
  The daily checks use native Rust and Python. Git Bash and WiX are only
  needed for packaging.

## What runs where

| Stage | Ubuntu | Windows |
| --- | --- | --- |
| Both hosts | Rustfmt, Clippy, Rust service tests, Python release tests, MSI source and Windows dependency checks | Same checks with the Windows Rust target |
| Native window checks | X11 placement, eligibility and grabs on an isolated Xvfb display | Win32 monitor enumeration and placement of a private hidden window, adapter eligibility and geometry tests |
| Process control | D-Bus, single instance and Autostart tests | Named pipes, single instance and installer helper tests |
| Package and CLI | Extract the deb, install, reinstall, check and remove it | Check portable EXE, install a fixture, upgrade to the candidate MSI, check and uninstall it |
| Optional desktop regression | GNOME/Mutter, real tray, sign-in and multi-display | Hotkeys, Explorer, mixed DPI, permissions and sign-in |

Both builds run the [same CLI checks](../scripts/check-cli.py) on the packaged
and installed executables. They verify help, version, invalid arguments,
stdout, stderr and exit codes. The Win32 test uses a system window owned by
the test thread. It exercises placement without taking focus. Desktop
regression testing remains useful for interactions with other applications.

The two PR jobs run for changes from either host. Check both results before
merging. A Linux cross-check cannot run Windows binaries. WSL exercises the
Linux path. Use native Windows for Windows behavior.

To include the same MSVC compile check as Ubuntu CI, install the target once
and pass the extra flag. This check compiles the production and integration
configurations without a Windows linker.

```bash
rustup target add --toolchain 1.85.0 x86_64-pc-windows-msvc
python scripts/verify.py --cross-windows
```

Windows process tests opt in to `windows-test-runtime` in debug builds only.
They use a separate mutex and pipe per test, disabled Autostart, and no real
hotkey, tray or log. To repeat just these tests in PowerShell, run

```powershell
cargo +1.85.0 test --locked --features windows-test-runtime --test windows_cli --test windows_installer -- --test-threads=1
```

Keep installation tests on a disposable runner. The [release workflow](releasing.md)
uses the actual candidate for the upgrade and checks its hash. See the
[Windows desktop checklist](windows-11-physical-acceptance.md) for optional
regression checks. Neither platform requires a manual acceptance record.
