#!/usr/bin/env python3
"""Apply the explicit Windows 11 physical-acceptance release gate."""

from __future__ import annotations

import argparse
import hashlib
import importlib.util
import json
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
    "verify-release-assets",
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


def append_blocked_notes(path: Path, gate: AcceptanceGate) -> None:
    if gate.passed:
        raise ReleaseGateError("blocked release notes require a closed acceptance gate")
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


def code_span(value: str) -> str:
    longest = max((len(run) for run in re.findall(r"`+", value)), default=0)
    delimiter = "`" * (longest + 1)
    padding = " " if value.startswith(("`", " ")) or value.endswith(("`", " ")) else ""
    return f"{delimiter}{padding}{value}{padding}{delimiter}"


def rewrite_section(path: Path, body: str) -> None:
    text = path.read_text(encoding="utf-8").rstrip()
    headings = heading_ranges(text)
    target_indices = [
        index
        for index, (_start, _end, heading) in enumerate(headings)
        if SECTION_HEADING.fullmatch(heading)
    ]
    if not target_indices:
        separator = "\n\n" if text else ""
        path.write_text(
            f"{text}{separator}{SECTION}\n\n{body.rstrip()}\n",
            encoding="utf-8",
        )
        return

    first_start = headings[target_indices[0]][0]
    prefix = text[:first_start].rstrip()
    between: list[str] = []
    cursor = 0
    for position, target_index in enumerate(target_indices):
        start = headings[target_index][0]
        end = (
            headings[target_index + 1][0]
            if target_index + 1 < len(headings)
            else len(text)
        )
        if position == 0:
            cursor = end
        else:
            chunk = text[cursor:start].strip()
            if chunk:
                between.append(chunk)
            cursor = end
    suffix = text[cursor:].strip() if cursor < len(text) else ""
    parts = [
        part
        for part in (prefix, f"{SECTION}\n\n{body.rstrip()}", *between, suffix)
        if part
    ]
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
        document = module.record_document(path.read_text(encoding="utf-8"), path)
    except Exception as error:
        raise ReleaseGateError(f"cannot read acceptance record: {error}") from error
    validate_promotion(
        tag_name=release_tag,
        tag_commit=release_commit,
        record_commit="",
        record_path="acceptance-record",
        record=document if isinstance(document, dict) else {},
    )


def file_digest(path: Path) -> str:
    digest = hashlib.sha256()
    with path.open("rb") as file:
        for chunk in iter(lambda: file.read(1024 * 1024), b""):
            digest.update(chunk)
    return digest.hexdigest()


def windows_asset_name(name: str) -> bool:
    lowered = name.lower()
    return (
        lowered.endswith((".exe", ".msi", ".sha", ".sha256", ".sha256sum"))
        or "windows" in lowered
    )


def local_release_assets(local_dir: Path, kind: str) -> list[str]:
    if kind == "linux":
        names = sorted(
            path.name
            for path in local_dir.iterdir()
            if path.is_file() and (path.suffix == ".deb" or path.name == "SHA256SUMS")
        )
        if len([name for name in names if name.endswith(".deb")]) != 1:
            raise ReleaseGateError("local Linux release must contain exactly one deb")
        if "SHA256SUMS" not in names:
            raise ReleaseGateError("local Linux release is missing SHA256SUMS")
        return names

    names = sorted(
        path.name
        for path in local_dir.iterdir()
        if path.is_file() and windows_asset_name(path.name)
    )
    expected_suffixes = (".exe", ".msi")
    if (
        len(names) != 4
        or not any(name.endswith(expected_suffixes[0]) for name in names)
        or not any(name.endswith(expected_suffixes[1]) for name in names)
        or "windows-x64-SHA256SUMS" not in names
        or "windows-x64-build.json" not in names
    ):
        raise ReleaseGateError(
            "local Windows release must contain exactly the exe, MSI, checksum, "
            "and build manifests"
        )
    return names


def verify_release_assets(
    *,
    kind: str,
    local_dir: Path,
    remote_dir: Path | None,
    remote_names_file: Path,
    release_tag: str | None = None,
    release_commit: str | None = None,
) -> str:
    local_names = local_release_assets(local_dir, kind)
    remote_names = {
        line.strip()
        for line in remote_names_file.read_text(encoding="utf-8").splitlines()
        if line.strip()
    }
    unexpected_windows = sorted(
        name
        for name in remote_names
        if windows_asset_name(name) and name not in local_names
    )
    if unexpected_windows:
        raise ReleaseGateError(
            "Release contains unexpected Windows assets: "
            + ", ".join(unexpected_windows)
        )

    present = sorted(name for name in local_names if name in remote_names)
    if kind == "linux":
        if present != local_names:
            missing = sorted(set(local_names) - set(present))
            raise ReleaseGateError(
                "existing Release is missing Linux assets: " + ", ".join(missing)
            )
        if remote_dir is None:
            raise ReleaseGateError("Linux release verification requires downloaded assets")
        for name in local_names:
            local = local_dir / name
            remote = remote_dir / name
            if not remote.is_file() or file_digest(local) != file_digest(remote):
                raise ReleaseGateError(
                    f"existing Linux Release asset does not match local build: {name}"
                )
        sums = (remote_dir / "SHA256SUMS").read_text(encoding="utf-8")
        if sums != (local_dir / "SHA256SUMS").read_text(encoding="utf-8"):
            raise ReleaseGateError("existing Linux checksum manifest is stale")
        return "linux-assets-verified"

    if not present:
        return "windows-assets-absent"
    if len(present) != len(remote_names) or present != local_names:
        raise ReleaseGateError(
            "existing Windows Release assets are incomplete; refusing to overwrite"
        )
    if remote_dir is None:
        raise ReleaseGateError("Windows release verification requires downloaded assets")
    if not release_tag or not release_commit:
        raise ReleaseGateError("Windows asset verification requires release binding")
    for name in local_names:
        local = local_dir / name
        remote = remote_dir / name
        if not remote.is_file() or file_digest(local) != file_digest(remote):
            raise ReleaseGateError(
                f"existing Windows Release asset does not match verified build: {name}"
            )
    verify_artifact_manifest(
        remote_dir / "windows-x64-build.json",
        release_commit=release_commit,
    )
    manifest = json.loads(
        (remote_dir / "windows-x64-build.json").read_text(encoding="utf-8")
    )
    if release_tag not in str(manifest.get("physical_acceptance", "")):
        raise ReleaseGateError("existing Windows manifest is bound to another tag")
    return "windows-assets-verified"


def verify_artifact_manifest(
    path: Path,
    *,
    release_commit: str,
) -> None:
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
    block_parser = subcommands.add_parser("promote-section")
    block_parser.add_argument("path", type=Path)
    block_parser.add_argument("--record", required=True)
    block_parser.add_argument("--record-commit", required=True)
    block_parser.add_argument("--release-tag", required=True)
    validate_parser = subcommands.add_parser("validate-record")
    validate_parser.add_argument("--record", required=True, type=Path)
    validate_parser.add_argument("--release-tag", required=True)
    validate_parser.add_argument("--release-commit", required=True)
    assets_parser = subcommands.add_parser("verify-release-assets")
    assets_parser.add_argument("--kind", choices=("linux", "windows"), required=True)
    assets_parser.add_argument("--local-dir", type=Path, required=True)
    assets_parser.add_argument("--remote-dir", type=Path)
    assets_parser.add_argument("--remote-names", type=Path, required=True)
    assets_parser.add_argument("--release-tag")
    assets_parser.add_argument("--release-commit")
    manifest_parser = subcommands.add_parser("verify-artifact-manifest")
    manifest_parser.add_argument("--manifest", required=True, type=Path)
    manifest_parser.add_argument("--release-commit", required=True)
    arguments = parser.parse_args()

    if arguments.command == "blocked-notes":
        append_blocked_notes(arguments.path, AcceptanceGate(False, None))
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
    elif arguments.command == "verify-release-assets":
        try:
            state = verify_release_assets(
                kind=arguments.kind,
                local_dir=arguments.local_dir,
                remote_dir=arguments.remote_dir,
                remote_names_file=arguments.remote_names,
                release_tag=arguments.release_tag,
                release_commit=arguments.release_commit,
            )
        except ReleaseGateError as error:
            raise SystemExit(f"Release asset verification failed: {error}") from error
        print(state)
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
