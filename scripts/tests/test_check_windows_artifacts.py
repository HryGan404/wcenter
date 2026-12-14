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
    struct.pack_into("<H", data, 512, 6)
    data[512 + 2 : 512 + 8] = "Win".encode("utf-16le")
    struct.pack_into("<H", data, 512 + 62, 8)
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


class ArtifactChecksTest(unittest.TestCase):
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
            module.verify_artifacts(
                dist,
                "0.1.0",
                write_manifest=True,
                physical_acceptance_record="docs/windows-11-physical-acceptance.md@abc123",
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
                "docs/windows-11-physical-acceptance.md@abc123",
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
                    physical_acceptance_record=(
                        "docs/windows-11-physical-acceptance.md@abc123"
                    ),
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
