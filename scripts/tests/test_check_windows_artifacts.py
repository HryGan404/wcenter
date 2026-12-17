from __future__ import annotations

import hashlib
import importlib.util
import json
import subprocess
import struct
import sys
import tempfile
import unittest
import unittest.mock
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
    return chained_msi_bytes(3, 2)


def chained_msi_bytes(major: int, tables_index: int) -> bytes:
    if major == 3:
        sector_shift = 9
    elif major == 4:
        sector_shift = 12
    else:
        raise ValueError("fixture major must be 3 or 4")
    sector_size = 1 << sector_shift
    header_size = sector_size
    sector_count = 3
    data = bytearray(header_size + sector_count * sector_size)
    data[:8] = bytes.fromhex("d0cf11e0a1b11ae1")
    struct.pack_into("<HH", data, 0x18, 0x3E, major)
    struct.pack_into("<H", data, 0x1C, 0xFFFE)
    struct.pack_into("<H", data, 0x1E, sector_shift)
    struct.pack_into("<H", data, 0x20, 6)
    directory_sectors = 2
    struct.pack_into("<I", data, 0x28, directory_sectors if major == 4 else 0)
    struct.pack_into("<I", data, 0x2C, 1)
    struct.pack_into("<I", data, 0x30, 1)
    struct.pack_into("<I", data, 0x38, 4096)
    struct.pack_into("<I", data, 0x3C, 0xFFFFFFFE)
    struct.pack_into("<I", data, 0x44, 0xFFFFFFFE)
    struct.pack_into("<I", data, 0x48, 0)
    struct.pack_into("<I", data, 0x4C, 0)
    for index in range(1, 109):
        struct.pack_into("<I", data, 0x4C + index * 4, 0xFFFFFFFF)

    fat_offset = header_size
    struct.pack_into("<I", data, fat_offset, 0xFFFFFFFE)
    struct.pack_into("<I", data, fat_offset + 4, 2)
    struct.pack_into("<I", data, fat_offset + 8, 0xFFFFFFFE)

    entries_per_sector = sector_size // 128

    def set_entry(index: int, name: str, entry_type: int, child: int, right: int) -> None:
        directory_sector = 1 + index // entries_per_sector
        local_index = index % entries_per_sector
        offset = header_size + directory_sector * sector_size + local_index * 128
        encoded = (name + "\0").encode("utf-16le")
        data[offset : offset + len(encoded)] = encoded
        struct.pack_into("<H", data, offset + 64, len(encoded))
        data[offset + 66] = entry_type
        data[offset + 67] = 1
        struct.pack_into("<I", data, offset + 68, 0xFFFFFFFF)
        struct.pack_into("<I", data, offset + 72, right)
        struct.pack_into("<I", data, offset + 76, child)

    set_entry(0, "Root Entry", 5, 1, 0xFFFFFFFF)
    root = header_size + sector_size
    data[root + 80 : root + 96] = bytes.fromhex("84100c0000000000c000000000000046")
    set_entry(1, "Win", 2, 0xFFFFFFFF, tables_index)
    set_entry(tables_index, "\u4840\u3f7f\u4164\u422f\u4836", 2, 0xFFFFFFFF, 0xFFFFFFFF)
    return bytes(data)


def cfb_directory_entries_per_sector(major: int) -> int:
    return (1 << (9 if major == 3 else 12)) // 128


def chained_msi_with_cycle() -> bytes:
    data = bytearray(chained_msi_bytes(3, 5))
    fat_offset = 512
    struct.pack_into("<I", data, fat_offset + 4, 1)
    return bytes(data)


def chained_msi_with_bad_directory_index() -> bytes:
    data = bytearray(chained_msi_bytes(3, 5))
    directory_offset = 1024
    struct.pack_into("<I", data, directory_offset + 76, 0x00FF_0000)
    return bytes(data)


def chained_msi_with_directory_tree_cycle() -> bytes:
    data = bytearray(chained_msi_bytes(3, 5))
    directory_offset = 1024
    struct.pack_into("<I", data, directory_offset + 128 + 68, 1)
    return bytes(data)


def chained_msi_with_invalid_name_length() -> bytes:
    data = bytearray(chained_msi_bytes(3, 5))
    directory_offset = 1024
    struct.pack_into("<H", data, directory_offset + 128 + 64, 66)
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
    release_tag: str = "v0.1.0",
    release_commit: str = "a" * 40,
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
        f"    evidence: https://evidence.invalid/{check_id}.md\n"
        f"    command: wcenter-acceptance {check_id}\n"
        "    output_summary: observed pass"
        + (
            "\n    geometry:\n"
            "      original: {x: 10, y: 20, width: 800, height: 600}\n"
            "      target: {x: 560, y: 240, width: 800, height: 600}\n"
            "      display: DISPLAY1\n"
            "      work_area: {x: 0, y: 0, width: 1920, height: 1080}\n"
            "      scale_percent: 150"
            if check_id == "geometry-two-pixel-and-state"
            else ""
        )
        for check_id in record_module.REQUIRED_CHECK_IDS
    )
    path.write_text(
        "# Physical acceptance\n\n"
        "```yaml\n"
        "status: passed\n"
        f"release_tag: {release_tag}\n"
        "platform: Windows 11 x64\n"
        f"release_commit: {release_commit}\n"
        "tested_at: 2026-12-15T00:00:00Z\n"
        "tester: Tester\n"
        "windows:\n"
        "  edition: Windows 11 Pro\n"
        "  build: 26100\n"
        "  architecture: x64\n"
        "  physical_hardware: documented laptop\n"
        "artifact:\n"
        f"  version: {version}\n"
        "  manifest: windows-x64-SHA256SUMS\n"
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
        "    evidence: https://evidence.invalid/linux-x11-acceptance.log\n"
        "    command: cargo test --all-targets --locked\n"
        "    output_summary: Linux X11 acceptance passed\n"
        f"    sha256: \"{'2' * 64}\"\n"
        "notes: []\n"
        "```\n",
        encoding="utf-8",
    )


def write_internal_dist(dist: Path) -> tuple[Path, Path, Path]:
    exe, msi, sums = write_dist(dist)
    module = load_module()
    module.verify_artifacts(dist, "0.1.0", write_manifest=True)
    return exe, msi, sums


def tamper_internal_manifest(dist: Path) -> None:
    manifest_path = dist / "windows-x64-build.json"
    manifest = json.loads(manifest_path.read_text(encoding="utf-8"))
    manifest["artifacts"] = {}
    manifest_path.write_text(json.dumps(manifest), encoding="utf-8")


class ArtifactChecksTest(unittest.TestCase):
    def test_msi_accepts_cfb_v3_512_byte_sectors(self) -> None:
        module = load_module()
        with tempfile.TemporaryDirectory() as directory:
            path = Path(directory) / "wcenter-v3.msi"
            path.write_bytes(chained_msi_bytes(3, 5))
            module.inspect_msi(path)

    def test_msi_accepts_cfb_v4_4096_byte_sectors(self) -> None:
        module = load_module()
        with tempfile.TemporaryDirectory() as directory:
            path = Path(directory) / "wcenter-v4.msi"
            path.write_bytes(chained_msi_bytes(4, 40))
            module.inspect_msi(path)

    def test_msi_major4_requires_header_difat_entries(self) -> None:
        module = load_module()
        with tempfile.TemporaryDirectory() as directory:
            path = Path(directory) / "wcenter-major4.msi"
            data = bytearray(chained_msi_bytes(4, 40))
            self.assertEqual(len(data), 16384)
            path.write_bytes(data)
            module.inspect_msi(path)

    def test_major4_directory_count_must_fit_declared_payload(self) -> None:
        module = load_module()
        with tempfile.TemporaryDirectory() as directory:
            path = Path(directory) / "wcenter-major4-count.msi"
            data = bytearray(chained_msi_bytes(4, 40))
            struct.pack_into("<I", data, 0x28, 4)
            path.write_bytes(data)
            with self.assertRaisesRegex(module.ArtifactError, "directory sector"):
                module.inspect_msi(path)

    def test_major3_directory_count_must_match_fat_chain(self) -> None:
        module = load_module()
        with tempfile.TemporaryDirectory() as directory:
            path = Path(directory) / "wcenter-major3-count.msi"
            data = bytearray(chained_msi_bytes(3, 5))
            struct.pack_into("<I", data, 0x28, 2)
            path.write_bytes(data)
            with self.assertRaisesRegex(module.ArtifactError, "directory|FAT"):
                module.inspect_msi(path)

    def test_major4_directory_sector_count_must_fit_data(self) -> None:
        module = load_module()
        with tempfile.TemporaryDirectory() as directory:
            path = Path(directory) / "wcenter-short-major4.msi"
            data = bytearray(chained_msi_bytes(4, 40))
            struct.pack_into("<I", data, 0x28, 4)
            path.write_bytes(data)
            with self.assertRaisesRegex(module.ArtifactError, "directory|bounds"):
                module.inspect_msi(path)

    def test_real_wix_v4_msi_remains_accepted(self) -> None:
        module = load_module()
        candidates = (
            ROOT / "target/windows-packaging/wcenter.msi",
            ROOT / "target/windows-packaging/wix-3.14.1/wcenter.msi",
        )
        existing = next((path for path in candidates if path.is_file()), None)
        if existing is not None:
            module.inspect_msi(existing)

    def test_tables_stream_can_appear_after_first_four_entries(self) -> None:
        module = load_module()
        with tempfile.TemporaryDirectory() as directory:
            path = Path(directory) / "wcenter-late-win.msi"
            path.write_bytes(chained_msi_bytes(3, 5))
            module.inspect_msi(path)

    def test_tables_stream_can_cross_directory_fat_sector(self) -> None:
        module = load_module()
        with tempfile.TemporaryDirectory() as directory:
            path = Path(directory) / "wcenter-fat-win.msi"
            entries = cfb_directory_entries_per_sector(4)
            path.write_bytes(chained_msi_bytes(4, entries + 2))
            module.inspect_msi(path)

    def test_msi_requires_database_clsid(self) -> None:
        module = load_module()
        with tempfile.TemporaryDirectory() as directory:
            path = Path(directory) / "wrong-class.msi"
            data = bytearray(msi_bytes())
            data[1024 + 80] = 0
            path.write_bytes(data)
            with self.assertRaisesRegex(module.ArtifactError, "CLSID"):
                module.inspect_msi(path)

    def test_tables_storage_entry_is_rejected(self) -> None:
        module = load_module()
        with tempfile.TemporaryDirectory() as directory:
            path = Path(directory) / "wcenter-win-storage.msi"
            data = bytearray(chained_msi_bytes(3, 5))
            struct.pack_into("<H", data, 0x1E, 9)
            tables_offset = 1024 + 5 * 128
            data[tables_offset + 66] = 1
            path.write_bytes(data)
            with self.assertRaisesRegex(module.ArtifactError, "database stream"):
                module.inspect_msi(path)

    def test_tables_stream_entry_is_accepted(self) -> None:
        module = load_module()
        data = chained_msi_bytes(3, 5)
        entries = module.cfb_directory_names(
            data,
            list(struct.unpack_from("<128I", data, 512)),
            1,
            512,
            512,
        )
        self.assertEqual(entries["\u4840\u3f7f\u4164\u422f\u4836"], 2)

    def test_directory_fat_cycle_is_rejected(self) -> None:
        module = load_module()
        with tempfile.TemporaryDirectory() as directory:
            path = Path(directory) / "wcenter-cycle.msi"
            path.write_bytes(chained_msi_with_cycle())
            with self.assertRaisesRegex(module.ArtifactError, "cycle"):
                module.inspect_msi(path)

    def test_directory_tree_out_of_bounds_is_rejected(self) -> None:
        module = load_module()
        with tempfile.TemporaryDirectory() as directory:
            path = Path(directory) / "wcenter-bounds.msi"
            path.write_bytes(chained_msi_with_bad_directory_index())
            with self.assertRaisesRegex(module.ArtifactError, "out of bounds"):
                module.inspect_msi(path)

    def test_directory_tree_cycle_is_rejected(self) -> None:
        module = load_module()
        with tempfile.TemporaryDirectory() as directory:
            path = Path(directory) / "wcenter-tree-cycle.msi"
            path.write_bytes(chained_msi_with_directory_tree_cycle())
            with self.assertRaisesRegex(module.ArtifactError, "cycle"):
                module.inspect_msi(path)

    def test_invalid_directory_name_length_is_rejected(self) -> None:
        module = load_module()
        with tempfile.TemporaryDirectory() as directory:
            path = Path(directory) / "wcenter-name-length.msi"
            path.write_bytes(chained_msi_with_invalid_name_length())
            with self.assertRaisesRegex(module.ArtifactError, "name"):
                module.inspect_msi(path)

    def test_cfb_header_rejects_invalid_sector_major_combinations(self) -> None:
        module = load_module()
        with tempfile.TemporaryDirectory() as directory:
            path = Path(directory) / "wcenter-invalid-header.msi"
            for major, shift in ((2, 9), (3, 12), (4, 9), (4, 10)):
                with self.subTest(major=major, shift=shift):
                    data = bytearray(chained_msi_bytes(4 if major == 4 else 3, 5))
                    struct.pack_into("<H", data, 0x1A, major)
                    struct.pack_into("<H", data, 0x1E, shift)
                    path.write_bytes(data)
                    with self.assertRaisesRegex(
                        module.ArtifactError, "compound-file|sector|version"
                    ):
                        module.inspect_msi(path)

    def test_cfb_large_difat_chain_is_bounded(self) -> None:
        module = load_module()
        with tempfile.TemporaryDirectory() as directory:
            path = Path(directory) / "wcenter-difat-loop.msi"
            data = bytearray(chained_msi_bytes(3, 5))
            struct.pack_into("<I", data, 0x44, 2)
            struct.pack_into("<I", data, 0x48, module.MAX_CFB_SECTORS + 1)
            path.write_bytes(data)
            with self.assertRaisesRegex(module.ArtifactError, "DIFAT|bounds"):
                module.inspect_msi(path)

    def test_cfb_mini_stream_cutoff_is_dynamic_to_major(self) -> None:
        module = load_module()
        with tempfile.TemporaryDirectory() as directory:
            path = Path(directory) / "wcenter-cutoff.msi"
            data = bytearray(chained_msi_bytes(4, 40))
            struct.pack_into("<I", data, 0x38, 512)
            path.write_bytes(data)
            with self.assertRaisesRegex(module.ArtifactError, "cutoff"):
                module.inspect_msi(path)

    def test_cfb_sector_operators_cannot_cause_unbounded_reads(self) -> None:
        module = load_module()
        data = chained_msi_bytes(3, 5)
        self.assertEqual(len(module.cfb_sector(data, 0, 512, 512)), 512)
        for index in (-1, 2**63):
            with self.subTest(index=index):
                with self.assertRaisesRegex(module.ArtifactError, "out of bounds"):
                    module.cfb_sector(data, index, 512, 512)

    def test_cfb_chain_rejects_special_and_out_of_bounds_links(self) -> None:
        module = load_module()
        for start, fat, message in (
            (1, [module.CFB_END, 0xFFFFFFFD], "out of bounds"),
            (1, [module.CFB_END, 5_000_000], "out of bounds"),
            (1, [module.CFB_END, 1], "cycle"),
        ):
            with self.subTest(start=start, fat=fat):
                with self.assertRaisesRegex(module.ArtifactError, message):
                    module.cfb_chain(fat, start, "test")

    def test_cfb_chain_length_limit_is_enforced(self) -> None:
        module = load_module()
        fat = list(range(1, 5)) + [module.CFB_END]
        with unittest.mock.patch.object(module, "MAX_CFB_SECTORS", 3):
            with self.assertRaisesRegex(module.ArtifactError, "too long"):
                module.cfb_chain(fat, 0, "test")

    def test_directory_tree_node_limit_is_enforced(self) -> None:
        module = load_module()
        data = bytearray(chained_msi_bytes(3, 5))
        directory_offset = 1024
        struct.pack_into("<I", data, directory_offset + 76, 2)
        struct.pack_into("<I", data, directory_offset + 128 + 68, 0xFFFFFFFF)
        struct.pack_into("<I", data, directory_offset + 128 + 72, 3)
        struct.pack_into("<I", data, directory_offset + 128 + 76, 0xFFFFFFFF)
        struct.pack_into("<I", data, directory_offset + 256 + 72, 4)
        for index in (2, 3, 4):
            offset = directory_offset + index * 128
            name = f"Entry{index}".encode("utf-16le") + b"\0\0"
            data[offset : offset + len(name)] = name
            struct.pack_into("<H", data, offset + 64, len(name))
            data[offset + 66] = 2
        fat_data = bytearray(data)
        fat = list(
            struct.unpack_from(
                "<128I",
                bytes(fat_data[512 : 512 + 512]),
            )
        )
        with unittest.mock.patch.object(module, "MAX_DIRECTORY_TREE_NODES", 1):
            with self.assertRaisesRegex(module.ArtifactError, "too large"):
                module.cfb_directory_names(bytes(data), fat, 1, 512, 512)

    def test_cfb_size_budget_rejects_declared_sector_overflow(self) -> None:
        module = load_module()
        with tempfile.TemporaryDirectory() as directory:
            path = Path(directory) / "wcenter-huge.msi"
            data = bytearray(chained_msi_bytes(3, 5))
            struct.pack_into("<I", data, 0x2C, module.MAX_CFB_SECTORS + 1)
            path.write_bytes(data)
            with self.assertRaisesRegex(module.ArtifactError, "FAT sector count|size budget"):
                module.inspect_msi(path)

    def test_cfb_file_size_budget_is_checked_before_reading(self) -> None:
        module = load_module()
        with tempfile.TemporaryDirectory() as directory:
            path = Path(directory) / "wcenter-large.msi"
            with path.open("wb") as file:
                file.truncate(module.MAX_CFB_BYTES + 1)
            with self.assertRaisesRegex(module.ArtifactError, "size budget"):
                module.inspect_msi(path)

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

            exe, msi, sums = write_internal_dist(dist)
            write_acceptance_record(dist / "acceptance.md", exe, msi)
            module.verify_artifacts(
                dist,
                "0.1.0",
                write_manifest=True,
                acceptance_record=dist / "acceptance.md",
                release_tag="v0.1.0",
                release_commit="a" * 40,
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
                "acceptance.md@v0.1.0@" + "a" * 40,
            )

            sums.write_text(
                "0" * 64 + f"  {exe.name}\n"
                f"{hashlib.sha256(msi.read_bytes()).hexdigest()}  {msi.name}\n",
                encoding="utf-8",
            )
            with self.assertRaisesRegex(module.ArtifactError, "hash|manifest"):
                module.verify_artifacts(
                    dist,
                    "0.1.0",
                    acceptance_record=dist / "acceptance.md",
                    release_tag="v0.1.0",
                    release_commit="a" * 40,
                )

    def test_supported_label_requires_exact_record_hashes(self) -> None:
        module = load_module()
        with tempfile.TemporaryDirectory() as directory:
            dist = Path(directory)
            exe, msi, _sums = write_internal_dist(dist)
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
                            release_tag="v0.1.0",
                            release_commit="a" * 40,
                        )
            record.write_text(original, encoding="utf-8")
            module.verify_artifacts(
                dist,
                "0.1.0",
                write_manifest=True,
                acceptance_record=record,
                release_tag="v0.1.0",
                release_commit="a" * 40,
            )

    def test_manual_acceptance_label_is_rejected(self) -> None:
        module = load_module()
        with tempfile.TemporaryDirectory() as directory:
            dist = Path(directory)
            write_internal_dist(dist)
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
            write_internal_dist(dist)
            record = dist / "acceptance.md"
            record.write_text("status: passed\n", encoding="utf-8")
            with self.assertRaisesRegex(module.ArtifactError, "record"):
                module.verify_artifacts(
                    dist,
                    "0.1.0",
                    write_manifest=True,
                    acceptance_record=record,
                    release_tag="v0.1.0",
                    release_commit="a" * 40,
                )

    def test_record_from_another_release_tag_is_rejected(self) -> None:
        module = load_module()
        with tempfile.TemporaryDirectory() as directory:
            dist = Path(directory)
            exe, msi, _sums = write_internal_dist(dist)
            record = dist / "acceptance.md"
            write_acceptance_record(record, exe, msi, release_tag="v0.2.0")
            with self.assertRaisesRegex(module.ArtifactError, "release_tag"):
                module.verify_artifacts(
                    dist,
                    "0.1.0",
                    write_manifest=True,
                    acceptance_record=record,
                    release_tag="v0.1.0",
                    release_commit="a" * 40,
                )

    def test_record_from_another_release_commit_is_rejected(self) -> None:
        module = load_module()
        with tempfile.TemporaryDirectory() as directory:
            dist = Path(directory)
            exe, msi, _sums = write_internal_dist(dist)
            record = dist / "acceptance.md"
            write_acceptance_record(record, exe, msi, release_commit="b" * 40)
            with self.assertRaisesRegex(module.ArtifactError, "release_commit"):
                module.verify_artifacts(
                    dist,
                    "0.1.0",
                    write_manifest=True,
                    acceptance_record=record,
                    release_tag="v0.1.0",
                    release_commit="a" * 40,
                )

    def test_msi_with_missing_tables_stream_is_rejected(self) -> None:
        module = load_module()
        with tempfile.TemporaryDirectory() as directory:
            path = Path(directory) / "wcenter-no-win.msi"
            data = bytearray(chained_msi_bytes(3, 5))
            directory_offset = 1024
            for index in range(1, 4):
                offset = directory_offset + index * 128
                data[offset : offset + 128] = b"\0" * 128
            struct.pack_into("<I", data, directory_offset + 68, 0xFFFFFFFF)
            struct.pack_into("<I", data, directory_offset + 72, 0xFFFFFFFF)
            struct.pack_into("<I", data, directory_offset + 76, 0xFFFFFFFF)
            path.write_bytes(data)
            with self.assertRaisesRegex(module.ArtifactError, "Win|database"):
                module.inspect_msi(path)

    def test_acceptance_record_requires_release_tag_and_commit(self) -> None:
        module = load_module()
        with tempfile.TemporaryDirectory() as directory:
            dist = Path(directory)
            write_internal_dist(dist)
            with self.assertRaisesRegex(module.ArtifactError, "release tag and commit"):
                module.verify_artifacts(
                    dist,
                    "0.1.0",
                    write_manifest=True,
                    acceptance_record=dist / "acceptance.md",
                )

    def test_promotion_accepts_record_commit_after_tag_commit(self) -> None:
        module = load_module()
        with tempfile.TemporaryDirectory() as directory:
            dist = Path(directory)
            exe, msi, _sums = write_internal_dist(dist)
            record = dist / "acceptance.md"
            tag_commit = "a" * 40
            record_commit = "b" * 40
            write_acceptance_record(record, exe, msi, release_commit=tag_commit)
            module.verify_artifacts(
                dist,
                "0.1.0",
                write_manifest=True,
                acceptance_record=record,
                release_tag="v0.1.0",
                release_commit=tag_commit,
            )
            manifest = json.loads(
                (dist / "windows-x64-build.json").read_text(encoding="utf-8")
            )
            self.assertIn(tag_commit, manifest["physical_acceptance"])
            self.assertNotIn(record_commit, manifest["physical_acceptance"])
            self.assertEqual(manifest["label"], "Windows 11 x64 (Supported)")
            self.assertTrue(manifest["release_artifact"])

    def test_promotion_rejects_mismatched_internal_manifest(self) -> None:
        module = load_module()
        with tempfile.TemporaryDirectory() as directory:
            dist = Path(directory)
            exe, msi, _sums = write_internal_dist(dist)
            record = dist / "acceptance.md"
            write_acceptance_record(record, exe, msi)
            tamper_internal_manifest(dist)
            with self.assertRaisesRegex(
                module.ArtifactError, "manifest|stale|mislabeled"
            ):
                module.verify_artifacts(
                    dist,
                    "0.1.0",
                    write_manifest=False,
                    acceptance_record=record,
                    release_tag="v0.1.0",
                    release_commit="a" * 40,
                )

    def test_promotion_rejects_presupported_internal_manifest(self) -> None:
        module = load_module()
        with tempfile.TemporaryDirectory() as directory:
            dist = Path(directory)
            exe, msi, _sums = write_internal_dist(dist)
            record = dist / "acceptance.md"
            write_acceptance_record(record, exe, msi)
            manifest_path = dist / "windows-x64-build.json"
            manifest = json.loads(manifest_path.read_text(encoding="utf-8"))
            manifest["label"] = "Windows 11 x64 (Supported)"
            manifest_path.write_text(json.dumps(manifest), encoding="utf-8")
            with self.assertRaisesRegex(module.ArtifactError, "internal Windows"):
                module.verify_artifacts(
                    dist,
                    "0.1.0",
                    write_manifest=True,
                    acceptance_record=record,
                    release_tag="v0.1.0",
                    release_commit="a" * 40,
                )

    def test_promotion_requires_tag_commit_match_in_manifest(self) -> None:
        module = load_module()
        with tempfile.TemporaryDirectory() as directory:
            dist = Path(directory)
            exe, msi, _sums = write_internal_dist(dist)
            record = dist / "acceptance.md"
            write_acceptance_record(record, exe, msi)
            manifest_path = dist / "windows-x64-build.json"
            original = manifest_path.read_text(encoding="utf-8")
            for field, value in (
                ("physical_acceptance", "acceptance.md@v0.1.0@" + "b" * 40),
                ("artifacts", {}),
            ):
                with self.subTest(field=field):
                    manifest = json.loads(original)
                    manifest[field] = value
                    manifest_path.write_text(json.dumps(manifest), encoding="utf-8")
                    with self.assertRaisesRegex(module.ArtifactError, "manifest"):
                        module.verify_artifacts(
                            dist,
                            "0.1.0",
                            acceptance_record=record,
                            release_tag="v0.1.0",
                            release_commit="a" * 40,
                        )

    def test_internal_build_requires_internal_display_name(self) -> None:
        module = load_module()
        with tempfile.TemporaryDirectory() as directory:
            dist = Path(directory)
            write_internal_dist(dist)
            manifest_path = dist / "windows-x64-build.json"
            manifest = json.loads(manifest_path.read_text(encoding="utf-8"))
            manifest["label"] = "Windows build"
            manifest_path.write_text(json.dumps(manifest), encoding="utf-8")
            with self.assertRaisesRegex(module.ArtifactError, "manifest"):
                module.verify_artifacts(
                    dist,
                    "0.1.0",
                    write_manifest=False,
                )

    def test_internal_manifest_version_must_match(self) -> None:
        module = load_module()
        with tempfile.TemporaryDirectory() as directory:
            dist = Path(directory)
            write_internal_dist(dist)
            manifest_path = dist / "windows-x64-build.json"
            manifest = json.loads(manifest_path.read_text(encoding="utf-8"))
            manifest["version"] = "9.9.9"
            manifest_path.write_text(json.dumps(manifest), encoding="utf-8")
            with self.assertRaisesRegex(module.ArtifactError, "version is stale"):
                module.verify_artifacts(
                    dist,
                    "0.1.0",
                    write_manifest=False,
                )

    def test_internal_manifest_wix_version_must_match(self) -> None:
        module = load_module()
        with tempfile.TemporaryDirectory() as directory:
            dist = Path(directory)
            write_internal_dist(dist)
            manifest_path = dist / "windows-x64-build.json"
            manifest = json.loads(manifest_path.read_text(encoding="utf-8"))
            manifest["wix_version"] = "4.0.0"
            manifest_path.write_text(json.dumps(manifest), encoding="utf-8")
            with self.assertRaisesRegex(module.ArtifactError, "stale|mislabeled"):
                module.verify_artifacts(
                    dist,
                    "0.1.0",
                    write_manifest=False,
                )

    def test_internal_manifest_must_name_verification_file(self) -> None:
        module = load_module()
        with tempfile.TemporaryDirectory() as directory:
            dist = Path(directory)
            write_internal_dist(dist)
            manifest_path = dist / "windows-x64-build.json"
            manifest = json.loads(manifest_path.read_text(encoding="utf-8"))
            manifest["verification_manifest"] = "SHA256SUMS"
            manifest_path.write_text(json.dumps(manifest), encoding="utf-8")
            with self.assertRaisesRegex(module.ArtifactError, "stale|mislabeled"):
                module.verify_artifacts(
                    dist,
                    "0.1.0",
                    write_manifest=False,
                )

    def test_promotion_requires_checksum_manifest_file(self) -> None:
        module = load_module()
        with tempfile.TemporaryDirectory() as directory:
            dist = Path(directory)
            exe, msi, sums = write_internal_dist(dist)
            sums.unlink()
            record = dist / "acceptance.md"
            write_acceptance_record(record, exe, msi)
            with self.assertRaisesRegex(
                module.ArtifactError, "checksum manifest|SHA256SUMS"
            ):
                module.verify_artifacts(
                    dist,
                    "0.1.0",
                    acceptance_record=record,
                    release_tag="v0.1.0",
                    release_commit="a" * 40,
                )

    def test_internal_rebuild_cannot_downgrade_supported_manifest(self) -> None:
        module = load_module()
        with tempfile.TemporaryDirectory() as directory:
            dist = Path(directory)
            exe, msi, _sums = write_internal_dist(dist)
            record = dist / "acceptance.md"
            write_acceptance_record(record, exe, msi)
            module.verify_artifacts(
                dist,
                "0.1.0",
                write_manifest=True,
                acceptance_record=record,
                release_tag="v0.1.0",
                release_commit="a" * 40,
            )
            write_dist(dist)
            exe.write_bytes(pe_bytes(2) + b"new-build")
            sums = dist / "windows-x64-SHA256SUMS"
            sums.write_text(
                f"{hashlib.sha256(exe.read_bytes()).hexdigest()}  {exe.name}\n"
                f"{hashlib.sha256((dist / 'wcenter-0.1.0-windows-x64.msi').read_bytes()).hexdigest()}  wcenter-0.1.0-windows-x64.msi\n",
                encoding="utf-8",
            )
            with self.assertRaisesRegex(module.ArtifactError, "Supported artifacts"):
                module.verify_artifacts(dist, "0.1.0", write_manifest=True)

    def test_internal_rebuild_over_other_hashes_requires_internal_manifest(self) -> None:
        module = load_module()
        with tempfile.TemporaryDirectory() as directory:
            dist = Path(directory)
            exe, msi, _sums = write_internal_dist(dist)
            record = dist / "acceptance.md"
            write_acceptance_record(record, exe, msi)
            module.verify_artifacts(
                dist,
                "0.1.0",
                write_manifest=True,
                acceptance_record=record,
                release_tag="v0.1.0",
                release_commit="a" * 40,
            )
            manifest_path = dist / "windows-x64-build.json"
            manifest = json.loads(manifest_path.read_text(encoding="utf-8"))
            manifest["supported"] = False
            manifest_path.write_text(json.dumps(manifest), encoding="utf-8")
            write_dist(dist)
            exe.write_bytes(pe_bytes(2) + b"new-build")
            sums = dist / "windows-x64-SHA256SUMS"
            sums.write_text(
                f"{hashlib.sha256(exe.read_bytes()).hexdigest()}  {exe.name}\n"
                f"{hashlib.sha256((dist / 'wcenter-0.1.0-windows-x64.msi').read_bytes()).hexdigest()}  wcenter-0.1.0-windows-x64.msi\n",
                encoding="utf-8",
            )
            with self.assertRaisesRegex(module.ArtifactError, "artifact hashes|manifest"):
                module.verify_artifacts(dist, "0.1.0", write_manifest=True)

    def test_internal_rebuild_with_internal_manifest_can_update(self) -> None:
        module = load_module()
        with tempfile.TemporaryDirectory() as directory:
            dist = Path(directory)
            write_internal_dist(dist)
            exe = dist / "wcenter-0.1.0-windows-x64.exe"
            exe.write_bytes(pe_bytes(2) + b"rebuilt")
            write_dist(dist)
            module.verify_artifacts(dist, "0.1.0", write_manifest=True)

    def test_internal_rebuild_cannot_reset_equivalent_promoted_manifest(self) -> None:
        module = load_module()
        with tempfile.TemporaryDirectory() as directory:
            dist = Path(directory)
            exe, msi, _sums = write_internal_dist(dist)
            record = dist / "acceptance.md"
            write_acceptance_record(record, exe, msi)
            module.verify_artifacts(
                dist,
                "0.1.0",
                write_manifest=True,
                acceptance_record=record,
                release_tag="v0.1.0",
                release_commit="a" * 40,
            )
            with self.assertRaisesRegex(module.ArtifactError, "Supported artifacts"):
                module.verify_artifacts(dist, "0.1.0", write_manifest=True)

    def test_promotion_can_repeat_for_same_tag_and_record(self) -> None:
        module = load_module()
        with tempfile.TemporaryDirectory() as directory:
            dist = Path(directory)
            exe, msi, _sums = write_internal_dist(dist)
            record = dist / "acceptance.md"
            write_acceptance_record(record, exe, msi)
            for _ in range(2):
                module.verify_artifacts(
                    dist,
                    "0.1.0",
                    write_manifest=False,
                    acceptance_record=record,
                    release_tag="v0.1.0",
                    release_commit="a" * 40,
                )

    def test_promotion_does_not_require_internal_manifest_report_flag(self) -> None:
        module = load_module()
        with tempfile.TemporaryDirectory() as directory:
            dist = Path(directory)
            exe, msi, _sums = write_internal_dist(dist)
            record = dist / "acceptance.md"
            write_acceptance_record(record, exe, msi)
            module.verify_artifacts(
                dist,
                "0.1.0",
                write_manifest=True,
                acceptance_record=record,
                release_tag="v0.1.0",
                release_commit="a" * 40,
            )

    def test_promotion_manifest_contains_exact_hashes_and_no_record_sha(self) -> None:
        module = load_module()
        with tempfile.TemporaryDirectory() as directory:
            dist = Path(directory)
            exe, msi, _sums = write_internal_dist(dist)
            record = dist / "acceptance.md"
            write_acceptance_record(record, exe, msi)
            module.verify_artifacts(
                dist,
                "0.1.0",
                write_manifest=True,
                acceptance_record=record,
                release_tag="v0.1.0",
                release_commit="a" * 40,
            )
            manifest = json.loads(
                (dist / "windows-x64-build.json").read_text(encoding="utf-8")
            )
            self.assertEqual(
                manifest["artifacts"][exe.name]["sha256"],
                hashlib.sha256(exe.read_bytes()).hexdigest(),
            )
            self.assertNotIn("record_sha", manifest)

    def test_internal_manifest_accepts_current_artifacts(self) -> None:
        module = load_module()
        with tempfile.TemporaryDirectory() as directory:
            dist = Path(directory)
            exe, msi, _sums = write_internal_dist(dist)
            record = dist / "acceptance.md"
            write_acceptance_record(record, exe, msi)
            module.verify_artifacts(
                dist,
                "0.1.0",
                write_manifest=False,
                acceptance_record=record,
                release_tag="v0.1.0",
                release_commit="a" * 40,
            )

    def test_internal_manifest_cannot_be_relabelled_without_record(self) -> None:
        module = load_module()
        with tempfile.TemporaryDirectory() as directory:
            dist = Path(directory)
            write_internal_dist(dist)
            manifest_path = dist / "windows-x64-build.json"
            manifest = json.loads(manifest_path.read_text(encoding="utf-8"))
            manifest["label"] = "Windows 11 x64 (Supported)"
            manifest["supported"] = True
            manifest_path.write_text(json.dumps(manifest), encoding="utf-8")
            with self.assertRaisesRegex(module.ArtifactError, "manifest"):
                module.verify_artifacts(
                    dist,
                    "0.1.0",
                    write_manifest=False,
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
