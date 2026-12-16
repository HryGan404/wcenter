#!/usr/bin/env python3
"""Run the host's non-installing checks, locally or in CI."""

from __future__ import annotations

import argparse
import os
from pathlib import Path
import subprocess
import sys

ROOT = Path(__file__).resolve().parents[1]
MSVC = "x86_64-pc-windows-msvc"
TEST_FEATURE = "windows-test-runtime"


def commands(host: str, cross_windows: bool):
    python = [sys.executable, "-B"]
    yield ["cargo", "fmt", "--all", "--", "--check"]
    yield [*python, "-m", "unittest", "discover", "-s", "scripts/tests"]
    yield [*python, "scripts/check-windows-msi.py", "--source-only"]
    yield [*python, "scripts/check-windows-policy.py", "--target", MSVC]
    lint = ["cargo", "clippy", "--all-targets", "--locked"]
    yield [*lint, "--", "-D", "warnings"]
    if host == "linux":
        yield ["sh", "scripts/check-windows-shared.sh"]
        if cross_windows:
            yield ["cargo", "check", "--locked", "--all-targets", "--target", MSVC]
            yield [*lint, "--target", MSVC, "--features", TEST_FEATURE, "--", "-D", "warnings"]
        # Several X11 tests exercise the actual release binary.
        yield ["cargo", "build", "--release", "--locked"]
    yield ["cargo", "test", "--all-targets", "--locked"]
    if host == "win32":
        yield [*lint, "--features", TEST_FEATURE, "--", "-D", "warnings"]
        yield ["cargo", "test", "--locked", "--features", TEST_FEATURE,
               "--test", "windows_cli", "--test", "windows_installer",
               "--", "--test-threads=1"]
    else:
        # The ignored X11 checks modify root properties and must share only a
        # disposable display. Mutter tests require a separate desktop session.
        # Each test closes its X connection. A server reset between tests
        # can drop the next connection while Xvfb reinitializes.
        yield ["xvfb-run", "-a", "-s", "-screen 0 1280x1024x24 -noreset", "sh", "-c",
               'export WCENTER_TEST_DISPLAY="$DISPLAY"; exec cargo test --locked '
               '--lib -- --ignored isolated_x11_ real_second_grab_ --test-threads=1']


def main() -> None:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--cross-windows", action="store_true",
                        help="also compile-check MSVC code on Ubuntu (requires rustup target)")
    args = parser.parse_args()
    if sys.platform not in ("linux", "win32"):
        parser.error("run on Ubuntu or Windows")
    if args.cross_windows and sys.platform != "linux":
        parser.error("--cross-windows is for Ubuntu hosts")
    os.environ.setdefault("RUSTUP_TOOLCHAIN", "1.85.0")
    for command in commands(sys.platform, args.cross_windows):
        print("+", *command, flush=True)
        try:
            subprocess.run(command, cwd=ROOT, check=True)
        except FileNotFoundError:
            raise SystemExit(f"Missing {command[0]}. See docs/verification.md") from None
        except subprocess.CalledProcessError as error:
            raise SystemExit(error.returncode) from None
    print(f"Passed on {sys.platform}. Packaging and physical desktop acceptance are separate.")


if __name__ == "__main__":
    main()
