from __future__ import annotations

import hashlib
import importlib.util
import json
import subprocess
import struct
import sys
import tempfile
import unittest
from pathlib import Path


ROOT = Path(__file__).resolve().parents[2]
MODULE_PATH = ROOT / "scripts/check-windows-artifacts.py"


def load_module():
    spec = importlib.util.spec_from_file_location("check_windows_artifacts", MODULE_PATH)
    if spec is None or spec.loader is None:
        raise RuntimeError("cannot load Windows artifact checker")
    module = importlib.util.module_from_spec(spec)
    sys.modules[spec.name] = module
    spec.loader.exec_module(module)
    return module


def pe_bytes(subsystem: int, machine: int = 0x8664) -> bytes:
    data = bytearray(512)
    data[:2] = b"MZ"
    struct.pack_into("<I", data, 0x3C, 0x80)
    data[0x80:0x84] = b"PE\0\0"
    struct.pack_into("<H", data, 0x84, machine)
    optional = 0x98
    struct.pack_into("<H", data, optional, 0x20B)
    struct.pack_into("<H", data, optional + 68, subsystem)
    return bytes(data)


def msi_bytes() -> bytes:
    data = bytearray(4096)
    data[:8] = bytes.fromhex("d0cf11e0a1b11ae1")
    sector_shift = 9
    mini_sector_shift = 6
    struct.pack_into("<HH", data, 0x1A, 3, 0x3E)
    struct.pack_into("<HH", data, 0x1E, sector_shift, mini_sector_shift)
    struct.pack_into("<H", data, 0x20, mini_sector_shift)
    struct.pack_into("<I", data, 0x2C, 1)
    struct.pack_into("<I", data, 0x30, 0)
    struct.pack_into("<I", data, 0x38, 4096)
    struct.pack_into("<I", data, 0x3C, 0xFFFFFFFE)
    struct.pack_into("<I", data, 0x44, 0xFFFFFFFE)
    directory = 512

    def entry(
        index: int,
        name: str,
        entry_type: int,
        child: int,
        right: int = 0xFFFFFFFF,
    ) -> None:
        offset = directory + index * 128
        encoded = (name + "\0").encode("utf-16le")
        data[offset : offset + len(encoded)] = encoded
        struct.pack_into("<H", data, offset + 64, len(encoded))
        data[offset + 66] = entry_type
        data[offset + 67] = 1
        struct.pack_into("<I", data, offset + 68, 0xFFFFFFFF)
        struct.pack_into("<I", data, offset + 72, right)
        struct.pack_into("<I", data, offset + 76, child)

    entry(0, "Root Entry", 5, 1)
    entry(1, "_Tables", 2, 3, right=2)
    entry(2, "Win", 2, 0xFFFFFFFF)
    entry(3, "SummaryInformation", 2, 0xFFFFFFFF)
    return bytes(data)


def write_dist(dist: Path) -> tuple[Path, Path, Path]:
    exe = dist / "wcenter-0.1.0-windows-x64.exe"
    msi = dist / "wcenter-0.1.0-windows-x64.msi"
    exe.write_bytes(pe_bytes(2))
    msi.write_bytes(msi_bytes())
    sums = dist / "windows-x64-SHA256SUMS"
    sums.write_text(
        f"{hashlib.sha256(exe.read_bytes()).hexdigest()}  {exe.name}\n"
        f"{hashlib.sha256(msi.read_bytes()).hexdigest()}  {msi.name}\n",
        encoding="utf-8",
    )
    return exe, msi, sums


def write_acceptance_record(
    path: Path,
    exe: Path,
    msi: Path,
    *,
    release_sha: str = "a" * 40,
    version: str = "0.1.0",
) -> None:
    module = importlib.util.spec_from_file_location(
        "record_for_artifacts", ROOT / "scripts/check-windows-release-record.py"
    )
    if module is None or module.loader is None:
        raise RuntimeError("cannot load record checker")
    record_module = importlib.util.module_from_spec(module)
    sys.modules[module.name] = record_module
    module.loader.exec_module(record_module)
    checks = "\n".join(
        f"  - id: {check_id}\n"
        '    result: "[passed]"\n'
        f"    evidence: evidence-{check_id}"
        for check_id in record_module.REQUIRED_CHECK_IDS
    )
    path.write_text(
        "status: passed\n"
        "platform: Windows 11 x64\n"
        f"release_sha: {release_sha}\n"
        "tested_at: 2026-12-15T00:00:00Z\n"
        "tester: Tester\n"
        "windows:\n"
        "  edition: Windows 11 Pro\n"
        "  build: 26100\n"
        "  architecture: x64\n"
        "  physical_hardware: documented laptop\n"
        "artifact:\n"
        f"  version: {version}\n"
        f"  exe_sha256: \"{hashlib.sha256(exe.read_bytes()).hexdigest()}\"\n"
        f"  msi_sha256: \"{hashlib.sha256(msi.read_bytes()).hexdigest()}\"\n"
        "displays:\n"
        "  count: 2\n"
        "  arrangement: side-by-side\n"
        "  scale_factors: 100, 150\n"
        "  taskbar_configuration: primary only\n"
        "results:\n"
        f"{checks}\n"
        "linux_regression:\n"
        "  - id: linux-x11-acceptance\n"
        '    result: "[passed]"\n'
        "    evidence: linux-x11-acceptance.log\n"
        f"    sha256: \"{'2' * 64}\"\n"
        "notes: []\n",
        encoding="utf-8",
    )


class ArtifactChecksTest(unittest.TestCase):
    def test_msi_magic_is_rejected_when_cfb_header_is_not_real(self) -> None:
        module = load_module()
        with tempfile.TemporaryDirectory() as directory:
            path = Path(directory) / "wcenter.msi"
            path.write_bytes(bytes.fromhex("d0cf11e0a1b11ae1") + b"\0" * 504)
            with self.assertRaisesRegex(module.ArtifactError, "compound-file|MSI"):
                module.inspect_msi(path)

    def test_gui_subsystem_pe_is_accepted(self) -> None:
        module = load_module()
        with tempfile.TemporaryDirectory() as directory:
            path = Path(directory) / "wcenter.exe"
            path.write_bytes(pe_bytes(2))
            self.assertEqual(module.inspect_pe(path), (0x8664, 0x20B, 2))

    def test_console_subsystem_pe_is_rejected(self) -> None:
        module = load_module()
        with tempfile.TemporaryDirectory() as directory:
            path = Path(directory) / "wcenter.exe"
            path.write_bytes(pe_bytes(3))
            with self.assertRaisesRegex(module.ArtifactError, "GUI subsystem"):
                module.inspect_pe(path)

    def test_manifest_hashes_must_match_and_label_the_build_internal(self) -> None:
        module = load_module()
        with tempfile.TemporaryDirectory() as directory:
            dist = Path(directory)
            exe, msi, _sums = write_dist(dist)

            module.verify_artifacts(dist, "0.1.0", write_manifest=True)

            manifest = json.loads(
                (dist / "windows-x64-build.json").read_text(encoding="utf-8")
            )
            self.assertEqual(manifest["label"], "Windows build (internal)")
            self.assertEqual(manifest["compatibility"], "Windows build")
            self.assertFalse(manifest["supported"])
            self.assertFalse(manifest["release_artifact"])
            self.assertFalse(manifest["physical_acceptance"])
            self.assertEqual(
                set(manifest["artifacts"]),
                {exe.name, msi.name},
            )

            exe, msi, sums = write_dist(dist)
            write_acceptance_record(dist / "acceptance.md", exe, msi)
            module.verify_artifacts(
                dist,
                "0.1.0",
                write_manifest=True,
                acceptance_record=dist / "acceptance.md",
                release_sha="a" * 40,
            )
            accepted = json.loads(
                (dist / "windows-x64-build.json").read_text(encoding="utf-8")
            )
            self.assertEqual(accepted["label"], "Windows 11 x64 (Supported)")
            self.assertEqual(accepted["compatibility"], "Supported")
            self.assertTrue(accepted["supported"])
            self.assertTrue(accepted["release_artifact"])
            self.assertEqual(
                accepted["physical_acceptance"],
                "acceptance.md@" + "a" * 40,
            )

            sums.write_text(
                "0" * 64 + f"  {exe.name}\n"
                f"{hashlib.sha256(msi.read_bytes()).hexdigest()}  {msi.name}\n",
                encoding="utf-8",
            )
            with self.assertRaisesRegex(module.ArtifactError, "hash"):
                module.verify_artifacts(
                    dist,
                    "0.1.0",
                    acceptance_record=dist / "acceptance.md",
                    release_sha="a" * 40,
                )

    def test_supported_label_requires_exact_record_hashes(self) -> None:
        module = load_module()
        with tempfile.TemporaryDirectory() as directory:
            dist = Path(directory)
            exe, msi, _sums = write_dist(dist)
            record = dist / "acceptance.md"
            write_acceptance_record(record, exe, msi)
            original = record.read_text(encoding="utf-8")

            for label, replacement in (
                ("version", "  version: 0.1.0\n"),
                ("exe", f"  exe_sha256: \"{'0' * 64}\"\n"),
                ("msi", f"  msi_sha256: \"{'1' * 64}\"\n"),
            ):
                with self.subTest(label=label):
                    if label == "version":
                        broken = original.replace("  version: 0.1.0", "  version: 9.9.9")
                    else:
                        actual = hashlib.sha256(
                            (exe if label == "exe" else msi).read_bytes()
                        ).hexdigest()
                        broken = original.replace(
                            f"  {label}_sha256: \"{actual}\"",
                            replacement,
                        )
                    record.write_text(broken, encoding="utf-8")
                    with self.assertRaisesRegex(
                        module.ArtifactError, "acceptance record|does not match"
                    ):
                        module.verify_artifacts(
                            dist,
                            "0.1.0",
                            write_manifest=True,
                            acceptance_record=record,
                            release_sha="a" * 40,
                        )
            record.write_text(original, encoding="utf-8")
            module.verify_artifacts(
                dist,
                "0.1.0",
                write_manifest=True,
                acceptance_record=record,
                release_sha="a" * 40,
            )

    def test_manual_acceptance_label_is_rejected(self) -> None:
        module = load_module()
        with tempfile.TemporaryDirectory() as directory:
            dist = Path(directory)
            write_dist(dist)
            with self.assertRaisesRegex(module.ArtifactError, "validated acceptance"):
                module.verify_artifacts(
                    dist,
                    "0.1.0",
                    write_manifest=True,
                    physical_acceptance_record="manual-label",
                )

    def test_record_validator_failure_is_not_reported_as_supported(self) -> None:
        module = load_module()
        with tempfile.TemporaryDirectory() as directory:
            dist = Path(directory)
            write_dist(dist)
            record = dist / "acceptance.md"
            record.write_text("status: passed\n", encoding="utf-8")
            with self.assertRaisesRegex(module.ArtifactError, "record"):
                module.verify_artifacts(
                    dist,
                    "0.1.0",
                    write_manifest=True,
                    acceptance_record=record,
                    release_sha="a" * 40,
                )

    def test_record_from_another_release_sha_is_rejected(self) -> None:
        module = load_module()
        with tempfile.TemporaryDirectory() as directory:
            dist = Path(directory)
            exe, msi, _sums = write_dist(dist)
            record = dist / "acceptance.md"
            write_acceptance_record(record, exe, msi, release_sha="b" * 40)
            with self.assertRaisesRegex(module.ArtifactError, "release_sha"):
                module.verify_artifacts(
                    dist,
                    "0.1.0",
                    write_manifest=True,
                    acceptance_record=record,
                    release_sha="a" * 40,
                )

    def test_acceptance_record_requires_release_sha(self) -> None:
        module = load_module()
        with tempfile.TemporaryDirectory() as directory:
            dist = Path(directory)
            write_dist(dist)
            with self.assertRaisesRegex(module.ArtifactError, "release SHA"):
                module.verify_artifacts(
                    dist,
                    "0.1.0",
                    write_manifest=True,
                    acceptance_record=dist / "acceptance.md",
                )

    def test_msi_must_be_a_compound_file_with_windows_installer_database(self) -> None:
        module = load_module()
        with tempfile.TemporaryDirectory() as directory:
            path = Path(directory) / "wcenter.msi"
            path.write_bytes(msi_bytes())
            module.inspect_msi(path)

            path.write_bytes(b"not an MSI")
            with self.assertRaisesRegex(module.ArtifactError, "MSI"):
                module.inspect_msi(path)

    def test_windows_executable_help_and_version_are_observable(self) -> None:
        module = load_module()
        with tempfile.TemporaryDirectory() as directory:
            dist = Path(directory)
            exe = dist / "wcenter-0.1.0-windows-x64.exe"
            exe.write_bytes(pe_bytes(2))
            version = "0.1.0"
            usage = (
                "usage: wcenter [--help|-h|--version|pause|resume|status|quit] | "
                "wcenter autostart on|off|status"
            )
            calls = []

            def run(command, **kwargs):
                calls.append((command, kwargs))
                if command[-1] == "--version":
                    return subprocess.CompletedProcess(
                        command, 0, f"wcenter {version}\n", ""
                    )
                if command[-1] == "center":
                    return subprocess.CompletedProcess(command, 2, "", f"{usage}\n")
                return subprocess.CompletedProcess(command, 0, f"{usage}\n", "")

            module.verify_cli(exe, version, usage, run=run)
            self.assertEqual(
                [call[0][-1] for call in calls],
                ["--help", "--version", "center"],
            )
            self.assertTrue(all(call[1]["encoding"] == "utf-8" for call in calls))

    def test_artifact_names_must_match_the_release_version_exactly(self) -> None:
        module = load_module()
        with tempfile.TemporaryDirectory() as directory:
            dist = Path(directory)
            write_dist(dist)
            with self.assertRaisesRegex(module.ArtifactError, "windows-x64.exe"):
                module.verify_artifacts(dist, "0.2.0", write_manifest=True)


if __name__ == "__main__":
    unittest.main()
