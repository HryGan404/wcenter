"""Check the public CLI of a packaged executable on either host."""

import argparse
from pathlib import Path
import subprocess


USAGE = (
    "usage: wcenter [--help|-h|--version|pause|resume|status|quit] | "
    "wcenter autostart on|off|status"
)


def verify_cli(executable: Path, version: str, run=subprocess.run) -> None:
    for argument, code, stdout, stderr in (
        ("--help", 0, USAGE, ""),
        ("-h", 0, USAGE, ""),
        ("--version", 0, f"wcenter {version}", ""),
        ("center", 2, "", USAGE),
    ):
        result = run([str(executable), argument], capture_output=True, text=True,
                     encoding="utf-8", timeout=30)
        expected = (code, stdout and stdout + "\n", stderr and stderr + "\n")
        actual = (result.returncode, result.stdout, result.stderr)
        if actual != expected:
            raise SystemExit(f"{executable} {argument}: expected {expected!r}, got {actual!r}")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("executable", type=Path)
    parser.add_argument("version")
    args = parser.parse_args()
    verify_cli(args.executable.resolve(), args.version)
