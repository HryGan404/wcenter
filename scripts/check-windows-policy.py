#!/usr/bin/env python3
"""Reject Linux toolkits and Unix/web runtime dependencies from Windows builds."""

from __future__ import annotations

import argparse
import re
import subprocess
from dataclasses import dataclass
from pathlib import Path


FORBIDDEN_DEPENDENCIES = {
    "appindicator3",
    "dbus",
    "fd-lock",
    "fs2",
    "gtk",
    "libdbus-sys",
    "libc",
    "nix",
    "rustix",
    "webkit2gtk",
    "webview2",
    "wry",
    "x11",
    "x11-dl",
    "x11rb",
    "x11rb-protocol",
    "xcb",
}

SOURCE_PATTERNS = {
    "dbus": re.compile(r"\b(?:dbus|libdbus)\b", re.IGNORECASE),
    "fd-lock": re.compile(r"\bfd[_-]lock\b", re.IGNORECASE),
    "fs2": re.compile(r"\bfs2::|\bFileExt::lock_(?:exclusive|shared)\b"),
    "gtk": re.compile(r"\b(?:gtk|appindicator)\b", re.IGNORECASE),
    "libc": re.compile(r"\blibc::"),
    "nix::": re.compile(r"\bnix::"),
    "rustix::": re.compile(r"\brustix::"),
    "std::os::fd": re.compile(r"std::os::fd"),
    "std::os::unix": re.compile(r"std::os::unix"),
    "unix-lock": re.compile(
        r"(?i)(?:\bflock\s*\(|\bfcntl\s*\(|\blockf\s*\(|"
        r"\bFileExt::lock_(?:exclusive|shared)\b)"
    ),
    "webview2": re.compile(r"\bwebview2\b", re.IGNORECASE),
    "wry": re.compile(r"\bwry\b", re.IGNORECASE),
    "x11": re.compile(r"(?:\buse\s+(?:x11|x11rb)\b|\bx11rb::|\bx11rb\s*=)", re.IGNORECASE),
    "xcb": re.compile(r"\bxcb\b", re.IGNORECASE),
    "xdg": re.compile(r"(?:\bxdg::|\buse\s+xdg\b|\bXDG_[A-Z_]+\b)"),
}


@dataclass(frozen=True)
class Finding:
    path: Path
    line: int
    pattern: str


def forbidden_dependencies(tree: str) -> list[str]:
    found: set[str] = set()
    for line in tree.splitlines():
        package = line.strip().split(" ", 1)[0]
        if package in FORBIDDEN_DEPENDENCIES:
            found.add(package)
    return sorted(found)


def windows_source_files(repo: Path) -> list[Path]:
    files = sorted((repo / "src/platforms/windows").glob("**/*.rs"))
    for relative in (
        "build.rs",
        "src/main.rs",
        "src/application.rs",
        "src/cli.rs",
        "src/effects.rs",
        "src/effects/autostart.rs",
        "src/effects/diagnostics.rs",
        "src/platforms.rs",
        "src/system.rs",
    ):
        files.append(repo / relative)
    return files


def forbidden_source_references(repo: Path) -> list[Finding]:
    findings: list[Finding] = []
    for path in windows_source_files(repo):
        for line_number, line in enumerate(
            path.read_text(encoding="utf-8").splitlines(), 1
        ):
            for name, pattern in SOURCE_PATTERNS.items():
                if pattern.search(line):
                    findings.append(Finding(path, line_number, name))
    return findings


def forbidden_manifest_dependencies(repo: Path) -> list[str]:
    cargo = (repo / "Cargo.toml").read_text(encoding="utf-8")
    windows_section = cargo.split('[target.\'cfg(target_os = "windows")\'.dependencies]', 1)
    windows_dependencies = windows_section[1] if len(windows_section) == 2 else ""
    found = []
    for dependency in sorted(FORBIDDEN_DEPENDENCIES):
        if re.search(rf"(?m)^\s*{re.escape(dependency)}\s*=", windows_dependencies):
            found.append(dependency)
    return found


def cargo_tree(repo: Path, target: str) -> str:
    result = subprocess.run(
        [
            "cargo",
            "tree",
            "--manifest-path",
            str(repo / "Cargo.toml"),
            "--target",
            target,
            "--locked",
            "--edges",
            "normal",
            "--prefix",
            "none",
            "--no-dedupe",
        ],
        check=True,
        capture_output=True,
        text=True,
    )
    return result.stdout


def main() -> None:
    parser = argparse.ArgumentParser()
    parser.add_argument("--repo", type=Path, default=Path(__file__).parent.parent)
    parser.add_argument(
        "--target",
        choices=["x86_64-pc-windows-msvc", "x86_64-pc-windows-gnu"],
    )
    arguments = parser.parse_args()
    repo = arguments.repo.resolve()
    target = arguments.target
    if target is None:
        host = subprocess.run(
            ["rustc", "-vV"], check=True, capture_output=True, text=True
        ).stdout.splitlines()
        host_target = next(
            line.removeprefix("host: ")
            for line in host
            if line.startswith("host: ")
        )
        if not host_target.startswith("x86_64-pc-windows-"):
            raise SystemExit("--target is required on a non-Windows host")
        target = host_target

    dependencies = sorted(
        set(forbidden_dependencies(cargo_tree(repo, target)))
        | set(forbidden_manifest_dependencies(repo))
    )
    findings = forbidden_source_references(repo)
    if dependencies or findings:
        for dependency in dependencies:
            print(f"forbidden Windows dependency: {dependency}")
        for finding in findings:
            print(
                f"forbidden Windows source reference: "
                f"{finding.path.relative_to(repo)}:{finding.line}: {finding.pattern}"
            )
        raise SystemExit(1)
    print(f"Windows dependency and source policy passed for {target}")


if __name__ == "__main__":
    main()
