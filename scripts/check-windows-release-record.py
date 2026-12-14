#!/usr/bin/env python3
"""Validate a physical Windows acceptance record before opening the release gate."""

from __future__ import annotations

import argparse
import re
from pathlib import Path


class RecordError(RuntimeError):
    pass


REQUIRED_SECTIONS = (
    "applications",
    "eligibility",
    "trigger",
    "geometry",
    "responsiveness",
    "explorer_restart",
    "cli_and_single_instance",
    "autostart",
    "installation",
    "diagnostics",
    "unsigned_smartscreen",
    "linux_regression",
)

REQUIRED_VALUES = (
    ("tested_at", 0),
    ("tester", 0),
    ("architecture", 2),
    ("edition", 2),
    ("build", 2),
    ("physical_hardware", 2),
    ("version", 2),
    ("exe_sha256", 2),
    ("msi_sha256", 2),
    ("count", 2),
    ("arrangement", 2),
    ("scale_factors", 2),
    ("taskbar_configuration", 2),
)

HASH = re.compile(r"(?i)^[0-9a-f]{64}$")


def validate_record(path: Path) -> None:
    text = path.read_text(encoding="utf-8")
    if not re.search(r"(?m)^status:\s*passed\s*$", text):
        raise RecordError("physical Windows acceptance record is not marked passed")
    for name, indent in REQUIRED_VALUES:
        pattern = (
            rf"(?m)^ {{{indent}}}{re.escape(name)}:"
            r"[ \t]+(\S.*)$"
        )
        values = re.findall(pattern, text)
        if len(values) != 1:
            raise RecordError(f"acceptance record has no completed {name} value")
        if name == "architecture" and values[0] != "x64":
            raise RecordError("acceptance record architecture must be x64")
    for name in ("exe_sha256", "msi_sha256"):
        values = re.findall(rf"(?m)^  {name}:[ \t]+(\S.*)$", text)
        if len(values) != 1 or not HASH.fullmatch(values[0]):
            raise RecordError(f"acceptance record has no valid {name} hash")
    for section in REQUIRED_SECTIONS:
        if not re.search(rf"(?m)^  {re.escape(section)}:\s*\[.*\]\s*$", text):
            raise RecordError(f"acceptance record has no completed {section} result")
    if "null" in text:
        raise RecordError("acceptance record still contains an empty null field")


def main() -> None:
    parser = argparse.ArgumentParser()
    parser.add_argument("path", type=Path)
    arguments = parser.parse_args()
    try:
        validate_record(arguments.path)
    except RecordError as error:
        raise SystemExit(f"Windows acceptance record check failed: {error}") from error
    print("Physical Windows acceptance record is complete")


if __name__ == "__main__":
    main()
