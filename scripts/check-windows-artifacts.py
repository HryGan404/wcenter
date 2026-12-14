#!/usr/bin/env python3
"""Verify Windows x64 build artifacts and label them as an internal build."""

from __future__ import annotations

import argparse
import hashlib
import importlib.util
import json
import struct
import subprocess
import sys
from pathlib import Path
from typing import Callable


class ArtifactError(RuntimeError):
    pass


def sha256(path: Path) -> str:
    digest = hashlib.sha256()
    with path.open("rb") as file:
        for chunk in iter(lambda: file.read(1024 * 1024), b""):
            digest.update(chunk)
    return digest.hexdigest()


def inspect_pe(path: Path) -> tuple[int, int, int]:
    data = path.read_bytes()
    if len(data) < 0x98 or data[:2] != b"MZ":
        raise ArtifactError(f"{path.name} is not a PE executable")
    pe_offset = struct.unpack_from("<I", data, 0x3C)[0]
    if pe_offset + 0x98 > len(data) or data[pe_offset : pe_offset + 4] != b"PE\0\0":
        raise ArtifactError(f"{path.name} has an invalid PE header")
    machine = struct.unpack_from("<H", data, pe_offset + 4)[0]
    optional = pe_offset + 24
    magic = struct.unpack_from("<H", data, optional)[0]
    subsystem = struct.unpack_from("<H", data, optional + 68)[0]
    if machine != 0x8664:
        raise ArtifactError(f"{path.name} is not an x64 PE executable")
    if magic != 0x20B:
        raise ArtifactError(f"{path.name} is not a PE32+ executable")
    if subsystem != 2:
        raise ArtifactError(
            f"{path.name} must use the Windows GUI subsystem (found {subsystem})"
        )
    return machine, magic, subsystem


def inspect_msi(path: Path) -> None:
    data = path.read_bytes()
    if data[:8] != bytes.fromhex("D0CF11E0A1B11AE1"):
        raise ArtifactError(f"{path.name} is not a compound-file MSI")
    if len(data) < 512:
        raise ArtifactError(f"{path.name} has a truncated compound-file header")
    if any(data[8:24]):
        raise ArtifactError(f"{path.name} has a non-canonical compound-file header")
    major, minor = struct.unpack_from("<HH", data, 0x1A)
    if (major, minor) != (3, 0x3E):
        raise ArtifactError(f"{path.name} is not a version 3 MSI compound file")
    if struct.unpack_from("<H", data, 0x20)[0] != 6:
        raise ArtifactError(f"{path.name} has an invalid mini-sector size")
    if struct.unpack_from("<I", data, 0x38)[0] != 4096:
        raise ArtifactError(f"{path.name} has an invalid mini-stream cutoff")
    sector_shift = struct.unpack_from("<H", data, 0x1E)[0]
    if sector_shift not in {9, 12}:
        raise ArtifactError(f"{path.name} has an invalid MSI sector size")
    sector_size = 1 << sector_shift
    first_directory_sector = struct.unpack_from("<I", data, 0x30)[0]
    if first_directory_sector >= 0xFFFFFFFA:
        raise ArtifactError(f"{path.name} has no MSI directory stream")
    directory_offset = (first_directory_sector + 1) * sector_size
    if directory_offset + 64 > len(data):
        raise ArtifactError(f"{path.name} has a truncated MSI directory stream")
    names = []
    for index in range(4):
        entry_offset = directory_offset + index * 128
        if entry_offset + 128 > len(data):
            raise ArtifactError(f"{path.name} has a truncated MSI directory stream")
        name_bytes = struct.unpack_from("<H", data, entry_offset + 64)[0]
        if name_bytes == 0:
            continue
        if name_bytes > 64 or name_bytes % 2:
            raise ArtifactError(f"{path.name} has an invalid MSI directory entry")
        name_length = name_bytes - 2
        if entry_offset + 66 + name_length > len(data):
            raise ArtifactError(f"{path.name} has a truncated MSI directory name")
        names.append(
            data[entry_offset : entry_offset + name_length]
            .decode("utf-16le", errors="strict")
            .rstrip("\x00")
        )
    if "Win" not in names:
        raise ArtifactError(f"{path.name} has no Windows Installer database stream")


def read_checksums(path: Path) -> dict[str, str]:
    checksums: dict[str, str] = {}
    for line_number, line in enumerate(path.read_text(encoding="utf-8").splitlines(), 1):
        if not line.strip():
            continue
        parts = line.split("  ", 1)
        if len(parts) != 2 or len(parts[0]) != 64:
            raise ArtifactError(f"invalid checksum line {line_number}")
        digest, name = parts
        try:
            int(digest, 16)
        except ValueError as error:
            raise ArtifactError(f"invalid checksum line {line_number}") from error
        if name in checksums:
            raise ArtifactError(f"duplicate checksum entry for {name}")
        checksums[name] = digest.lower()
    return checksums


def validate_acceptance(
    path: Path,
    *,
    release_sha: str,
    version: str,
    exe_sha256: str,
    msi_sha256: str,
) -> None:
    module_spec = importlib.util.spec_from_file_location(
        "wcenter_acceptance_record",
        Path(__file__).with_name("check-windows-release-record.py"),
    )
    if module_spec is None or module_spec.loader is None:
        raise ArtifactError("cannot load acceptance record validator")
    module = importlib.util.module_from_spec(module_spec)
    sys.modules[module_spec.name] = module
    module_spec.loader.exec_module(module)
    try:
        module.validate_record(
            path,
            release_sha=release_sha,
            version=version,
            exe_sha256=exe_sha256,
            msi_sha256=msi_sha256,
        )
    except module.RecordError as error:
        raise ArtifactError(f"physical acceptance record is invalid: {error}") from error


def verify_cli(
    executable: Path,
    version: str,
    usage: str,
    run=subprocess.run,
) -> None:
    help_output = run(
        [str(executable), "--help"],
        check=False,
        capture_output=True,
        text=True,
        encoding="utf-8",
        timeout=30,
    )
    if help_output.returncode != 0 or help_output.stdout != f"{usage}\n":
        raise ArtifactError(
            f"{executable.name} --help did not print the public usage contract"
        )
    if help_output.stderr:
        raise ArtifactError(f"{executable.name} --help wrote unexpected stderr")

    version_output = run(
        [str(executable), "--version"],
        check=False,
        capture_output=True,
        text=True,
        encoding="utf-8",
        timeout=30,
    )
    if (
        version_output.returncode != 0
        or version_output.stdout != f"wcenter {version}\n"
    ):
        raise ArtifactError(
            f"{executable.name} --version did not print the release version"
        )
    if version_output.stderr:
        raise ArtifactError(f"{executable.name} --version wrote unexpected stderr")

    invalid_output = run(
        [str(executable), "center"],
        check=False,
        capture_output=True,
        text=True,
        encoding="utf-8",
        timeout=30,
    )
    if invalid_output.returncode != 2 or invalid_output.stderr != f"{usage}\n":
        raise ArtifactError(
            f"{executable.name} did not preserve the invalid-argument exit contract"
        )
    if invalid_output.stdout:
        raise ArtifactError(f"{executable.name} invalid arguments wrote unexpected stdout")


def build_manifest(
    actual: dict[str, str],
    version: str,
    physical_acceptance_record: str | None,
) -> dict[str, object]:
    accepted = bool(physical_acceptance_record)
    return {
        "schema_version": 1,
        "label": (
            "Windows 11 x64 (Supported)"
            if accepted
            else "Windows build (internal)"
        ),
        "release_artifact": accepted,
        "platform": "Windows 11 x64",
        "compatibility": "Supported" if accepted else "Windows build",
        "supported": accepted,
        "physical_acceptance": physical_acceptance_record or False,
        "version": version,
        "wix_version": "3.14.1",
        "artifacts": {
            name: {"sha256": digest} for name, digest in sorted(actual.items())
        },
        "verification_manifest": "windows-x64-SHA256SUMS",
    }


def verify_artifacts(
    dist: Path,
    version: str,
    write_manifest: bool = False,
    physical_acceptance_record: str | None = None,
    acceptance_record: Path | None = None,
    release_sha: str | None = None,
    acceptance_validator: Callable[..., None] | None = None,
) -> None:
    exe_name = f"wcenter-{version}-windows-x64.exe"
    msi_name = f"wcenter-{version}-windows-x64.msi"
    exe = dist / exe_name
    msi = dist / msi_name
    sums = dist / "windows-x64-SHA256SUMS"
    build_manifest_path = dist / "windows-x64-build.json"

    for required in (exe, msi, sums):
        if not required.is_file():
            raise ArtifactError(f"missing required artifact {required.name}")

    inspect_pe(exe)
    inspect_msi(msi)
    expected_names = {exe_name, msi_name}
    checksums = read_checksums(sums)
    if set(checksums) != expected_names:
        raise ArtifactError("checksum manifest must list exactly the exe and MSI")

    actual = {exe_name: sha256(exe), msi_name: sha256(msi)}
    for name, expected in checksums.items():
        if actual[name] != expected:
            raise ArtifactError(f"hash mismatch for {name}")

    if acceptance_record is not None:
        if not release_sha:
            raise ArtifactError("acceptance record requires the release SHA")
        if not acceptance_record.is_file():
            raise ArtifactError("acceptance record does not exist")
        validator = acceptance_validator or validate_acceptance
        try:
            validator(
                acceptance_record,
                release_sha=release_sha,
                version=version,
                exe_sha256=actual[exe_name],
                msi_sha256=actual[msi_name],
            )
        except Exception as error:
            raise ArtifactError(
                f"physical acceptance record is invalid: {error}"
            ) from error
        physical_acceptance_record = f"{acceptance_record.name}@{release_sha}"
    elif physical_acceptance_record is not None:
        raise ArtifactError(
            "Supported labeling requires a validated acceptance record, not a string"
        )
    accepted = physical_acceptance_record is not None
    manifest = build_manifest(actual, version, physical_acceptance_record)
    if write_manifest:
        build_manifest_path.write_text(
            json.dumps(manifest, indent=2, sort_keys=True) + "\n",
            encoding="utf-8",
        )
    elif not build_manifest_path.is_file():
        raise ArtifactError("missing windows-x64-build.json")
    else:
        existing = json.loads(build_manifest_path.read_text(encoding="utf-8"))
        if existing.get("supported") != accepted:
            raise ArtifactError(
                "Windows build manifest does not match the physical acceptance gate"
            )
        if existing != manifest:
            raise ArtifactError("Windows build manifest is stale or mislabeled")


def main() -> None:
    parser = argparse.ArgumentParser()
    parser.add_argument("--dist", type=Path, required=True)
    parser.add_argument("--version", required=True)
    parser.add_argument("--write-manifest", action="store_true")
    parser.add_argument("--physical-acceptance-record")
    parser.add_argument("--acceptance-record", type=Path)
    parser.add_argument("--release-sha")
    parser.add_argument("--check-cli", action="store_true")
    arguments = parser.parse_args()
    if arguments.physical_acceptance_record is not None:
        raise ArtifactError(
            "Supported labeling requires --acceptance-record with --release-sha"
        )
    if arguments.acceptance_record is not None and arguments.release_sha is None:
        raise ArtifactError("--acceptance-record requires --release-sha")
    if arguments.release_sha is not None and arguments.acceptance_record is None:
        raise ArtifactError("--release-sha requires --acceptance-record")
    dist = arguments.dist.resolve()
    verify_artifacts(
        dist,
        arguments.version,
        arguments.write_manifest,
        arguments.physical_acceptance_record,
        arguments.acceptance_record.resolve() if arguments.acceptance_record else None,
        arguments.release_sha,
    )
    if arguments.check_cli:
        verify_cli(
            dist / f"wcenter-{arguments.version}-windows-x64.exe",
            arguments.version,
            "usage: wcenter [--help|-h|--version|pause|resume|status|quit] | "
            "wcenter autostart on|off|status",
        )
    label = (
        "Supported"
        if arguments.physical_acceptance_record
        else "internal Windows build"
    )
    print(f"Windows x64 artifacts and hashes verified as {label}")


if __name__ == "__main__":
    main()
