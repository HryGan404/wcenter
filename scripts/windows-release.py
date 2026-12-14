#!/usr/bin/env python3
"""Apply the explicit Windows 11 physical-acceptance release gate."""

from __future__ import annotations

import argparse
import importlib.util
import re
import sys
from dataclasses import dataclass
from pathlib import Path, PurePosixPath


class ReleaseGateError(RuntimeError):
    pass


@dataclass(frozen=True)
class AcceptanceGate:
    passed: bool
    record: str | None


@dataclass(frozen=True)
class Promotion:
    tag_name: str
    tag_commit: str
    record_commit: str
    record_path: str


def validate_promotion_input(
    record_path: str,
    *,
    release_tag: str,
    tag_commit: str,
) -> Promotion:
    if not valid_record_reference(record_path):
        raise ReleaseGateError("promotion record path must be repo-relative")
    if not record_path.endswith(".md"):
        raise ReleaseGateError("promotion record path must be a Markdown file")
    if not SEMVER_TAG.fullmatch(release_tag):
        raise ReleaseGateError("promotion tag must be v<semver>")
    if not re.fullmatch(r"[0-9a-f]{40}", tag_commit):
        raise ReleaseGateError("promotion tag commit must be a full lowercase SHA")
    return Promotion(
        tag_name=release_tag,
        tag_commit=tag_commit,
        record_commit="",
        record_path=record_path,
    )


SMARTSCREEN = (
    "The unsigned Windows executable and MSI are Microsoft Defender SmartScreen "
    "warning candidates. Verify the published SHA-256 values before running either "
    "file. The build is not Authenticode-signed."
)

COMMANDS = (
    "blocked-notes",
    "promote-section",
    "validate-record",
    "verify-artifact-manifest",
)
SEMVER_TAG = re.compile(
    r"v(?:0|[1-9]\d*)\.(?:0|[1-9]\d*)\.(?:0|[1-9]\d*)"
    r"(?:-[0-9A-Za-z.-]+)?(?:\+[0-9A-Za-z.-]+)?"
)


def commands() -> set[str]:
    return set(COMMANDS)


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


def validate_promotion(
    *,
    tag_name: str,
    tag_commit: str,
    record_commit: str,
    record_path: str,
    record: dict,
) -> Promotion:
    if not SEMVER_TAG.fullmatch(tag_name):
        raise ReleaseGateError("promotion tag must be v<semver>")
    if not valid_record_reference(record_path):
        raise ReleaseGateError("promotion record path must be repo-relative")
    if record.get("release_tag") != tag_name:
        raise ReleaseGateError("acceptance record release_tag does not match promotion tag")
    if record.get("release_commit") != tag_commit:
        raise ReleaseGateError(
            "acceptance record release_commit does not match the tag commit"
        )
    for name, value in (
        ("tag_commit", tag_commit),
        ("record_commit", record_commit),
    ):
        if name == "record_commit" and value == "":
            continue
        if not re.fullmatch(r"[0-9a-f]{40}", value):
            raise ReleaseGateError(f"promotion {name} must be a full lowercase SHA")
    return Promotion(
        tag_name=tag_name,
        tag_commit=tag_commit,
        record_commit=record_commit,
        record_path=record_path,
    )


def append_blocked_notes(
    path: Path,
    gate: AcceptanceGate,
    *,
    preserve_promoted: bool = False,
) -> None:
    if gate.passed:
        raise ReleaseGateError("blocked release notes require a closed acceptance gate")
    if preserve_promoted and has_promoted_section(path.read_text(encoding="utf-8")):
        return
    rewrite_section(
        path,
        "Windows 11 x64 is a **Windows build** in this repository. A Windows build "
        "is distinct from a **Supported platform**: compiling and passing native "
        "CI does not establish physical Windows 11 acceptance. No Windows artifacts "
        "are attached to this Release, and Windows is not claimed as Supported. Any "
        "unsigned internal Windows build in CI remains unverified.\n\n"
        + SMARTSCREEN,
    )


SECTION = "## Windows 11 x64"
SECTION_HEADING = re.compile(rf"^{re.escape(SECTION)}[ \t]*$")
LEVEL_TWO_HEADING = re.compile(r"^## [^#].*$")
FENCE = re.compile(r"^ {0,3}(?P<fence>`{3,}|~{3,})(?P<info>.*)$")


def heading_ranges(text: str) -> list[tuple[int, int, str]]:
    headings: list[tuple[int, int, str]] = []
    offset = 0
    fence_character = ""
    fence_length = 0
    for line in text.splitlines(keepends=True):
        content = line.rstrip("\r\n")
        fence = FENCE.match(content)
        if fence is not None:
            marker = fence.group("fence")
            if not fence_character:
                fence_character = marker[0]
                fence_length = len(marker)
            elif marker[0] == fence_character and len(marker) >= fence_length:
                if not fence.group("info").strip():
                    fence_character = ""
                    fence_length = 0
            offset += len(line)
            continue
        if not fence_character and LEVEL_TWO_HEADING.fullmatch(content):
            headings.append((offset, offset + len(line), content))
        offset += len(line)
    return headings


def has_promoted_section(text: str) -> bool:
    headings = heading_ranges(text)
    for index, (start, end, heading) in enumerate(headings):
        if not SECTION_HEADING.fullmatch(heading):
            continue
        section_end = headings[index + 1][0] if index + 1 < len(headings) else len(text)
        section = text[start:section_end]
        return (
            "Windows 11 x64 is a **Supported platform** for this Release."
            in section
            and re.search(r"(?m)^- Release tag: `+v[^`\n]+`+$", section) is not None
            and re.search(r"(?m)^- Acceptance record: `+[^\n]+`+ at `+[0-9a-f]{40}`+$", section)
            is not None
            and SMARTSCREEN in section
        )
    return False


def code_span(value: str) -> str:
    longest = max((len(run) for run in re.findall(r"`+", value)), default=0)
    delimiter = "`" * (longest + 1)
    padding = " " if value.startswith(("`", " ")) or value.endswith(("`", " ")) else ""
    return f"{delimiter}{padding}{value}{padding}{delimiter}"


def rewrite_section(path: Path, body: str) -> None:
    text = path.read_text(encoding="utf-8").rstrip()
    headings = heading_ranges(text)
    target_index = next(
        (
            index
            for index, (_start, _end, heading) in enumerate(headings)
            if SECTION_HEADING.fullmatch(heading)
        ),
        None,
    )
    if target_index is None:
        separator = "\n\n" if text else ""
        path.write_text(
            f"{text}{separator}{SECTION}\n\n{body.rstrip()}\n",
            encoding="utf-8",
        )
        return

    start = headings[target_index][0]
    suffix_start = (
        headings[target_index + 1][0]
        if target_index + 1 < len(headings)
        else None
    )
    prefix = text[:start].rstrip()
    suffix = text[suffix_start:].strip() if suffix_start is not None else ""
    parts = [part for part in (prefix, f"{SECTION}\n\n{body.rstrip()}", suffix) if part]
    path.write_text("\n\n".join(parts) + "\n", encoding="utf-8")


def append_promoted_section(
    path: Path,
    *,
    record: str,
    record_commit: str,
    release_tag: str,
) -> None:
    if any("\n" in value or "\r" in value for value in (record, record_commit, release_tag)):
        raise ReleaseGateError("promotion note values must be single-line")
    if not SEMVER_TAG.fullmatch(release_tag):
        raise ReleaseGateError("promotion note tag must be v<semver>")
    if not re.fullmatch(r"[0-9a-f]{40}", record_commit):
        raise ReleaseGateError("promotion note record commit must be a full SHA")
    rewrite_section(
        path,
        "Windows 11 x64 is a **Supported platform** for this Release.\n\n"
        f"- Release tag: {code_span(release_tag)}\n"
        f"- Acceptance record: {code_span(record)} at {code_span(record_commit)}\n"
        "- Artifact hashes are recorded in `windows-x64-SHA256SUMS`.\n\n"
        + SMARTSCREEN,
    )


def validate_record_binding(
    path: Path,
    *,
    release_tag: str,
    release_commit: str,
) -> None:
    module_spec = importlib.util.spec_from_file_location(
        "promotion_record",
        Path(__file__).with_name("check-windows-release-record.py"),
    )
    if module_spec is None or module_spec.loader is None:
        raise ReleaseGateError("cannot load acceptance record validator")
    module = importlib.util.module_from_spec(module_spec)
    sys.modules[module_spec.name] = module
    module_spec.loader.exec_module(module)
    try:
        document = module.yaml.load(
            path.read_text(encoding="utf-8"),
            Loader=module.UniqueKeyLoader,
        )
    except Exception as error:
        raise ReleaseGateError(f"cannot read acceptance record: {error}") from error
    validate_promotion(
        tag_name=release_tag,
        tag_commit=release_commit,
        record_commit="",
        record_path="acceptance-record",
        record=document if isinstance(document, dict) else {},
    )


def verify_artifact_manifest(
    path: Path,
    *,
    release_commit: str,
) -> None:
    import json

    manifest = json.loads(path.read_text(encoding="utf-8"))
    if not manifest.get("supported") or not manifest.get("release_artifact"):
        raise ReleaseGateError("promotion did not produce Supported artifacts")
    if manifest.get("compatibility") != "Supported":
        raise ReleaseGateError("promotion manifest compatibility is not Supported")
    if manifest.get("label") != "Windows 11 x64 (Supported)":
        raise ReleaseGateError("promotion manifest label is not Supported")
    if manifest.get("platform") != "Windows 11 x64":
        raise ReleaseGateError("promotion manifest platform is not Windows 11 x64")
    if not str(manifest.get("physical_acceptance", "")).endswith(
        f"@{release_commit}"
    ):
        raise ReleaseGateError("promotion manifest is not bound to the tag commit")
    artifacts = manifest.get("artifacts")
    if not isinstance(artifacts, dict) or len(artifacts) != 2:
        raise ReleaseGateError("promotion manifest must list exactly two artifacts")


def main() -> None:
    parser = argparse.ArgumentParser()
    subcommands = parser.add_subparsers(dest="command", required=True)
    blocked_parser = subcommands.add_parser("blocked-notes")
    blocked_parser.add_argument("path", type=Path)
    blocked_parser.add_argument("--preserve-promoted", action="store_true")
    block_parser = subcommands.add_parser("promote-section")
    block_parser.add_argument("path", type=Path)
    block_parser.add_argument("--record", required=True)
    block_parser.add_argument("--record-commit", required=True)
    block_parser.add_argument("--release-tag", required=True)
    validate_parser = subcommands.add_parser("validate-record")
    validate_parser.add_argument("--record", required=True, type=Path)
    validate_parser.add_argument("--release-tag", required=True)
    validate_parser.add_argument("--release-commit", required=True)
    manifest_parser = subcommands.add_parser("verify-artifact-manifest")
    manifest_parser.add_argument("--manifest", required=True, type=Path)
    manifest_parser.add_argument("--release-commit", required=True)
    arguments = parser.parse_args()

    if arguments.command == "blocked-notes":
        append_blocked_notes(
            arguments.path,
            AcceptanceGate(False, None),
            preserve_promoted=arguments.preserve_promoted,
        )
    elif arguments.command == "promote-section":
        append_promoted_section(
            arguments.path,
            record=arguments.record,
            record_commit=arguments.record_commit,
            release_tag=arguments.release_tag,
        )
    elif arguments.command == "validate-record":
        try:
            validate_record_binding(
                arguments.record,
                release_tag=arguments.release_tag,
                release_commit=arguments.release_commit,
            )
        except ReleaseGateError as error:
            raise SystemExit(f"Windows promotion record failed: {error}") from error
    else:
        try:
            verify_artifact_manifest(
                arguments.manifest,
                release_commit=arguments.release_commit,
            )
        except ReleaseGateError as error:
            raise SystemExit(f"Windows artifact manifest failed: {error}") from error


if __name__ == "__main__":
    main()
