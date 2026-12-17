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
| Native checks | Shared-core dependency isolation, release build, D-Bus, X11 and serial checks on an isolated Xvfb display | Native adapter tests, named pipes, CLI processes, installer helper |
| PR CI | Also compile-check MSVC, build and test the deb on Ubuntu 22.04 | Build the GUI executable and MSI, check CLI and hashes, install, upgrade and uninstall on a clean runner |
| Physical acceptance | GNOME/Mutter, real tray, sign-in and multi-display regression | Windows 11 hardware, hotkeys, Explorer, mixed DPI, permissions and sign-in |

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
uses the actual candidate for the upgrade and checks its hash. Public Windows
promotion still requires the [physical acceptance record](windows-11-physical-acceptance.md).
