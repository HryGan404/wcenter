#!/usr/bin/env python3
"""Apply the explicit Windows 11 physical-acceptance release gate."""

from __future__ import annotations

import argparse
import os
import re
from dataclasses import dataclass
from pathlib import Path, PurePosixPath


class ReleaseGateError(RuntimeError):
    pass


@dataclass(frozen=True)
class AcceptanceGate:
    passed: bool
    record: str | None


SMARTSCREEN = (
    "The unsigned Windows executable and MSI are Microsoft Defender SmartScreen "
    "warning candidates. Verify the published SHA-256 values before running either "
    "file. The build is not Authenticode-signed."
)

COMMANDS = ("gate", "blocked-notes", "release-block")


def commands() -> set[str]:
    return set(COMMANDS)


def github_output(name: str, value: str) -> str:
    if "\n" in value or "\r" in value:
        raise ReleaseGateError("GitHub output values must not contain newlines")
    return f"{name}={value}\n"


def valid_record_reference(record: str) -> bool:
    path, separator, revision = record.partition("@")
    if not path or "://" in record:
        return False
    if separator and not revision.isalnum():
        return False
    if path.endswith("/") or path in {".", ".."}:
        return False
    if "//" in path or "/./" in path:
        return False
    relative = PurePosixPath(path)
    return (
        not relative.is_absolute()
        and ".." not in relative.parts
        and "\\" not in path
    )


def validate_release_tag_target(
    *,
    ref: str,
    ref_type: str,
    tag_target: str,
    release_sha: str,
) -> str:
    if ref_type != "tag" or not ref.startswith("refs/tags/"):
        raise ReleaseGateError("Windows acceptance dispatch requires a tag ref")
    if not re.fullmatch(r"[0-9a-f]{40}", tag_target):
        raise ReleaseGateError("release tag target must be a full lowercase commit SHA")
    if tag_target != release_sha:
        raise ReleaseGateError(
            "release tag target must equal GITHUB_SHA after dereferencing"
        )
    return tag_target


def acceptance_gate(
    value: str,
    record: str,
    event_name: str = "workflow_dispatch",
    *,
    ref: str = "",
    ref_name: str = "",
    ref_type: str = "",
    tag_target: str | None = None,
    release_sha: str | None = None,
) -> AcceptanceGate:
    normalized = value.strip().lower()
    if normalized not in {"true", "false"}:
        raise ReleaseGateError("physical acceptance input must be true or false")
    if normalized == "false":
        return AcceptanceGate(False, None)
    if event_name != "workflow_dispatch":
        raise ReleaseGateError(
            "the Windows physical acceptance gate may only be passed by an "
            "explicit workflow_dispatch"
        )
    expected_ref = f"refs/tags/{ref_name}"
    if not ref_name or ref != expected_ref:
        raise ReleaseGateError("Windows acceptance dispatch requires a tag ref")
    if not tag_target or not release_sha:
        raise ReleaseGateError(
            "Windows acceptance dispatch requires the exact release SHA"
        )
    validate_release_tag_target(
        ref=ref,
        ref_type=ref_type,
        tag_target=tag_target,
        release_sha=release_sha,
    )
    record = record.strip()
    if not record:
        raise ReleaseGateError(
            "passing the physical acceptance gate requires a human acceptance record"
        )
    if not valid_record_reference(record):
        raise ReleaseGateError(
            "physical acceptance record must be a repository-relative path"
        )
    if not release_sha:
        raise ReleaseGateError(
            "physical acceptance requires the exact release SHA"
        )
    if "@" in record:
        recorded_sha = record.rsplit("@", 1)[1]
        if recorded_sha != release_sha:
            raise ReleaseGateError(
                "physical acceptance record must be at the exact release SHA"
            )
    return AcceptanceGate(True, record)


def append_blocked_notes(path: Path, gate: AcceptanceGate) -> None:
    if gate.passed:
        raise ReleaseGateError("blocked release notes require a closed acceptance gate")
    text = path.read_text(encoding="utf-8").rstrip()
    if "\n\n## Windows 11 x64\n\n" in text:
        return
    text += (
        "\n\n## Windows 11 x64\n\n"
        "Windows 11 x64 is a **Windows build** in this repository. A Windows build "
        "is distinct from a **Supported platform**: compiling and passing native "
        "CI does not establish physical Windows 11 acceptance. No Windows artifacts "
        "are attached to this Release, and Windows is not claimed as Supported. Any "
        "unsigned internal Windows build in CI remains unverified.\n\n"
        + SMARTSCREEN
        + "\n"
    )
    path.write_text(text, encoding="utf-8")


def append_release_block(path: Path, gate: AcceptanceGate) -> None:
    text = path.read_text(encoding="utf-8").rstrip()
    if "\n\n## Windows 11 x64\n\n" in text:
        return
    text += "\n\n## Windows 11 x64\n\n"
    if gate.passed:
        text += (
            "Windows 11 x64 is a **Supported platform** for this Release. The "
            f"explicit physical acceptance record is: {gate.record}\n\n"
            "The unsigned executable and MSI may trigger Microsoft Defender "
            "SmartScreen. Verify the published SHA-256 values before running either "
            "file; the files are not Authenticode-signed.\n"
        )
    else:
        text += (
            "Windows 11 x64 is a **Windows build**, not a **Supported platform**. "
            "Native Windows CI does not replace the human physical acceptance "
            "matrix. No Windows artifacts are attached to this Release.\n\n"
            "Any unsigned internal CI Windows build may trigger Microsoft Defender "
            "SmartScreen. It is unverified and is not a Release artifact.\n"
        )
    path.write_text(text, encoding="utf-8")


def main() -> None:
    parser = argparse.ArgumentParser()
    subcommands = parser.add_subparsers(dest="command", required=True)
    gate_parser = subcommands.add_parser("gate")
    gate_parser.add_argument("--github-output", action="store_true")
    blocked_parser = subcommands.add_parser("blocked-notes")
    blocked_parser.add_argument("path", type=Path)
    block_parser = subcommands.add_parser("release-block")
    block_parser.add_argument("path", type=Path)
    arguments = parser.parse_args()

    gate = acceptance_gate(
        os.environ.get("WCENTER_WINDOWS_PHYSICAL_ACCEPTANCE_PASSED", "false"),
        os.environ.get("WCENTER_WINDOWS_ACCEPTANCE_RECORD", ""),
        os.environ.get("GITHUB_EVENT_NAME", "workflow_dispatch"),
        ref=os.environ.get("GITHUB_REF", ""),
        ref_name=os.environ.get("GITHUB_REF_NAME", ""),
        ref_type=os.environ.get("GITHUB_REF_TYPE", ""),
        tag_target=os.environ.get("WCENTER_TAG_TARGET"),
        release_sha=os.environ.get("GITHUB_SHA"),
    )
    if arguments.command == "gate":
        if arguments.github_output:
            output = os.environ.get("GITHUB_OUTPUT")
            if not output:
                raise SystemExit("GITHUB_OUTPUT is required")
            with Path(output).open("a", encoding="utf-8") as file:
                file.write(github_output("passed", "true" if gate.passed else "false"))
                file.write(
                    github_output(
                        "record",
                        gate.record if gate.record is not None else "",
                    )
                )
        print(f"Windows physical acceptance gate passed: {str(gate.passed).lower()}")
    else:
        if arguments.command == "blocked-notes":
            append_blocked_notes(arguments.path, gate)
        else:
            append_release_block(arguments.path, gate)


if __name__ == "__main__":
    main()
