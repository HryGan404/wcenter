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


CFB_FREE = 0xFFFFFFFF
CFB_END = 0xFFFFFFFE
MAX_CFB_SECTORS = 1_000_000
MAX_DIRECTORY_ENTRIES = 250_000
MAX_DIRECTORY_TREE_NODES = 250_000
MAX_CFB_BYTES = 512 * 1024 * 1024


def cfb_sector(data: bytes, index: int, sector_size: int, header_size: int) -> bytes:
    start = header_size + index * sector_size
    end = start + sector_size
    if index < 0 or start < header_size or end > len(data):
        raise ArtifactError(f"compound-file sector {index} is out of bounds")
    return data[start:end]


def cfb_chain(
    fat: list[int],
    start: int,
    name: str,
) -> list[int]:
    chain: list[int] = []
    seen: set[int] = set()
    current = start
    while current != CFB_END:
        if current in seen:
            raise ArtifactError(f"compound-file {name} chain contains a cycle")
        if current >= len(fat) or current >= 0xFFFFFFFA:
            raise ArtifactError(f"compound-file {name} chain is out of bounds")
        seen.add(current)
        chain.append(current)
        if len(chain) > MAX_CFB_SECTORS:
            raise ArtifactError(f"compound-file {name} chain is too long")
        current = fat[current]
    return chain


def cfb_directory_names(
    data: bytes,
    fat: list[int],
    first_directory_sector: int,
    sector_size: int,
    header_size: int,
    expected_directory_sectors: int | None = None,
) -> dict[str, int]:
    directory_sectors = cfb_chain(fat, first_directory_sector, "directory")
    if (
        expected_directory_sectors is not None
        and len(directory_sectors) != expected_directory_sectors
    ):
        raise ArtifactError(
            "compound-file directory sector count does not match its FAT chain"
        )
    directory = b"".join(
        cfb_sector(data, sector, sector_size, header_size)
        for sector in directory_sectors
    )
    entries = len(directory) // 128
    if entries > MAX_DIRECTORY_ENTRIES:
        raise ArtifactError("compound-file directory has too many entries")

    def entry_name(index: int) -> tuple[str, int, int, int, int]:
        if index >= entries:
            raise ArtifactError("compound-file directory index is out of bounds")
        offset = index * 128
        name_bytes = struct.unpack_from("<H", directory, offset + 64)[0]
        entry_type = directory[offset + 66]
        if name_bytes == 0:
            return "", entry_type, CFB_FREE, CFB_FREE, CFB_FREE
        if name_bytes > 64 or name_bytes % 2:
            raise ArtifactError("compound-file directory name is invalid")
        name_length = name_bytes - 2
        if offset + 66 + name_length > offset + 128:
            raise ArtifactError("compound-file directory name is too long")
        name = (
            directory[offset : offset + name_length]
            .decode("utf-16le", errors="strict")
            .rstrip("\x00")
        )
        left, right, child = struct.unpack_from("<III", directory, offset + 68)
        return name, entry_type, left, right, child

    root = entry_name(0)
    if root[1] != 5:
        raise ArtifactError("compound-file root entry is missing")
    if root[2] != CFB_FREE or root[3] != CFB_FREE:
        raise ArtifactError("compound-file root entry is not a root node")
    entries_by_name: dict[str, int] = {}
    visited: set[int] = set()
    pending = [root[4]]
    while pending:
        index = pending.pop()
        if index == CFB_FREE:
            continue
        if index >= entries:
            raise ArtifactError("compound-file directory index is out of bounds")
        if index in visited:
            raise ArtifactError("compound-file directory tree contains a cycle")
        visited.add(index)
        if len(visited) > MAX_DIRECTORY_TREE_NODES:
            raise ArtifactError("compound-file directory tree is too large")
        name, entry_type, left, right, child = entry_name(index)
        if entry_type in {1, 2, 5} and name:
            entries_by_name[name] = entry_type
        pending.extend((left, right, child))
    return entries_by_name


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
    file_size = path.stat().st_size
    if file_size > MAX_CFB_BYTES:
        raise ArtifactError(f"{path.name} exceeds the compound-file size budget")
    with path.open("rb") as file:
        data = file.read()
    if data[:8] != bytes.fromhex("D0CF11E0A1B11AE1"):
        raise ArtifactError(f"{path.name} is not a compound-file MSI")
    if len(data) < 512:
        raise ArtifactError(f"{path.name} has a truncated compound-file header")
    if any(data[8:24]):
        raise ArtifactError(f"{path.name} has a non-canonical compound-file header")
    minor, major = struct.unpack_from("<HH", data, 0x18)
    if (major, minor) not in {(3, 0x3E), (4, 0x3E)}:
        raise ArtifactError(f"{path.name} has an unsupported compound-file version")
    mini_sector_shift = struct.unpack_from("<H", data, 0x20)[0]
    if mini_sector_shift != 6:
        raise ArtifactError(f"{path.name} has an invalid mini-sector size")
    mini_stream_cutoff = struct.unpack_from("<I", data, 0x38)[0]
    if mini_stream_cutoff != 4096:
        raise ArtifactError(f"{path.name} has an invalid mini-stream cutoff")
    sector_shift = struct.unpack_from("<H", data, 0x1E)[0]
    if (
        sector_shift not in {9, 12}
        or (major == 3 and sector_shift != 9)
        or (major == 4 and sector_shift != 12)
    ):
        raise ArtifactError(f"{path.name} has an invalid MSI sector size")
    if len(data) < (1 << sector_shift):
        raise ArtifactError(f"{path.name} has a truncated MSI header sector")
    sector_size = 1 << sector_shift
    directory_sector_count = struct.unpack_from("<I", data, 0x28)[0]
    if major == 4 and directory_sector_count == 0:
        raise ArtifactError(f"{path.name} has no CFB v4 directory sectors")
    if major == 3 and directory_sector_count != 0:
        raise ArtifactError(f"{path.name} has a non-zero major-3 directory sector count")
    if directory_sector_count > MAX_DIRECTORY_ENTRIES:
        raise ArtifactError(f"{path.name} has too many CFB v4 directory sectors")
    num_fat_sectors = struct.unpack_from("<I", data, 0x2C)[0]
    if num_fat_sectors == 0 or num_fat_sectors > MAX_CFB_SECTORS:
        raise ArtifactError(f"{path.name} has an invalid FAT sector count")
    entries_per_sector = sector_size // 4
    difat_entries = [
        struct.unpack_from("<I", data, 0x4C + index * 4)[0]
        for index in range(109)
    ]
    difat_sector = struct.unpack_from("<I", data, 0x44)[0]
    difat_count = struct.unpack_from("<I", data, 0x48)[0]
    if difat_sector != CFB_END:
        if difat_count > MAX_CFB_SECTORS:
            raise ArtifactError(f"{path.name} has an excessive DIFAT sector count")
        seen_difat: set[int] = set()
        current_difat = difat_sector
        for _ in range(difat_count):
            if current_difat in seen_difat:
                raise ArtifactError(f"{path.name} has a cyclic DIFAT chain")
            seen_difat.add(current_difat)
            sector = cfb_sector(data, current_difat, sector_size, sector_size)
            difat_entries.extend(
                struct.unpack_from(f"<{entries_per_sector - 1}I", sector)
            )
            current_difat = struct.unpack_from("<I", sector, sector_size - 4)[0]
    fat_sectors = [
        sector for sector in difat_entries if sector != CFB_FREE
    ]
    if len(fat_sectors) < num_fat_sectors:
        raise ArtifactError(f"{path.name} has a truncated DIFAT")
    fat = []
    for sector_index in fat_sectors[:num_fat_sectors]:
        fat.extend(
            struct.unpack_from(
                f"<{entries_per_sector}I",
                cfb_sector(data, sector_index, sector_size, sector_size),
            )
        )
    if len(fat) > MAX_CFB_SECTORS:
        fat = fat[:MAX_CFB_SECTORS]
    first_directory_sector = struct.unpack_from("<I", data, 0x30)[0]
    if first_directory_sector >= 0xFFFFFFFA:
        raise ArtifactError(f"{path.name} has no MSI directory stream")
    entries = cfb_directory_names(
        data,
        fat,
        first_directory_sector,
        sector_size,
        sector_size,
        directory_sector_count if major == 4 else None,
    )
    # Windows Installer database CLSID and the MSI-encoded _Tables stream.
    root = (first_directory_sector + 1) * sector_size
    if data[root + 80 : root + 96] != bytes.fromhex("84100c0000000000c000000000000046"):
        raise ArtifactError(f"{path.name} has no Windows Installer database CLSID")
    if entries.get("\u4840\u3f7f\u4164\u422f\u4836") != 2:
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
    release_tag: str,
    release_commit: str,
    version: str,
    exe_sha256: str,
    msi_sha256: str,
    evidence_root: Path | None = None,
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
            release_tag=release_tag,
            release_commit=release_commit,
            version=version,
            exe_sha256=exe_sha256,
            msi_sha256=msi_sha256,
            evidence_root=evidence_root,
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
    release_tag: str | None = None,
    release_commit: str | None = None,
    evidence_root: Path | None = None,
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
    build_manifest_path_required = dist / "windows-x64-build.json"
    if acceptance_record is not None and not build_manifest_path_required.is_file():
        raise ArtifactError("missing internal windows-x64-build.json")
    if acceptance_record is not None:
        internal_manifest = json.loads(
            build_manifest_path_required.read_text(encoding="utf-8")
        )
        actual_internal = {
            exe_name: sha256(exe),
            msi_name: sha256(msi),
        }
        expected_internal = build_manifest(actual_internal, version, None)
        if internal_manifest != expected_internal:
            raise ArtifactError(
                "promotion requires the unmodified internal Windows build manifest"
            )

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
        if not release_tag or not release_commit:
            raise ArtifactError("acceptance record requires release tag and commit")
        if not acceptance_record.is_file():
            raise ArtifactError("acceptance record does not exist")
        validator = acceptance_validator or validate_acceptance
        try:
            validator(
                acceptance_record,
                release_tag=release_tag,
                release_commit=release_commit,
                version=version,
                exe_sha256=actual[exe_name],
                msi_sha256=actual[msi_name],
                evidence_root=evidence_root,
            )
        except Exception as error:
            raise ArtifactError(
                f"physical acceptance record is invalid: {error}"
            ) from error
        physical_acceptance_record = (
            f"{acceptance_record.name}@{release_tag}@{release_commit}"
        )
    elif physical_acceptance_record is not None:
        raise ArtifactError(
            "Supported labeling requires a validated acceptance record, not a string"
        )
    accepted = physical_acceptance_record is not None
    manifest = build_manifest(actual, version, physical_acceptance_record)

    if write_manifest:
        if acceptance_record is None and build_manifest_path.is_file():
            existing = json.loads(build_manifest_path.read_text(encoding="utf-8"))
            if existing.get("supported") is True:
                raise ArtifactError(
                    "an internal rebuild cannot replace Supported artifacts"
                )
            if existing.get("label") != "Windows build (internal)":
                raise ArtifactError(
                    "an internal rebuild requires an internal build manifest"
                )
        if not sums.is_file():
            raise ArtifactError("missing Windows checksum manifest")
        build_manifest_path.write_text(
            json.dumps(manifest, indent=2, sort_keys=True) + "\n",
            encoding="utf-8",
        )
    elif not build_manifest_path.is_file():
        raise ArtifactError("missing windows-x64-build.json")
    else:
        existing = json.loads(build_manifest_path.read_text(encoding="utf-8"))
        if existing.get("artifacts") != manifest["artifacts"]:
            raise ArtifactError("Windows build manifest artifact hashes are stale")
        existing_version = existing.get("version")
        if existing_version != version:
            raise ArtifactError("Windows build manifest version is stale")
        if accepted and existing.get("label") == "Windows build (internal)":
            # The promotion job maps the immutable internal artifact set to the
            # accepted record, then rewrites the manifest in place.
            existing = manifest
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
    parser.add_argument("--release-tag")
    parser.add_argument("--release-commit")
    parser.add_argument("--evidence-root", type=Path)
    parser.add_argument("--check-cli", action="store_true")
    arguments = parser.parse_args()
    if arguments.check_cli and sys.platform != "win32":
        parser.error("--check-cli requires native Windows; omit it for offline artifact checks")
    if arguments.physical_acceptance_record is not None:
        raise ArtifactError(
            "Supported labeling requires --acceptance-record with release tag/commit"
        )
    if arguments.acceptance_record is not None and (
        arguments.release_tag is None or arguments.release_commit is None
    ):
        raise ArtifactError(
            "--acceptance-record requires --release-tag and --release-commit"
        )
    if (
        arguments.release_tag is not None or arguments.release_commit is not None
    ) and arguments.acceptance_record is None:
        raise ArtifactError("release tag/commit requires --acceptance-record")
    dist = arguments.dist.resolve()
    verify_artifacts(
        dist,
        arguments.version,
        arguments.write_manifest,
        arguments.physical_acceptance_record,
        arguments.acceptance_record.resolve() if arguments.acceptance_record else None,
        arguments.release_tag,
        arguments.release_commit,
        arguments.evidence_root.resolve() if arguments.evidence_root else None,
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
