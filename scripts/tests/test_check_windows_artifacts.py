from __future__ import annotations

import hashlib
import importlib.util
import json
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

    def test_manifest_and_package_integrity(self):
        module = load_module()
        with tempfile.TemporaryDirectory() as directory:
            dist = Path(directory)
            exe, msi, sums = write_dist(dist)
            module.verify_artifacts(dist, "0.1.0", write_manifest=True)
            manifest = dist / "windows-x64-build.json"
            data = json.loads(manifest.read_text())
            self.assertEqual(data["artifacts"][exe.name]["sha256"], module.sha256(exe))
            module.verify_artifacts(dist, "0.1.0")
            for key in data:
                with self.subTest(key=key):
                    manifest.write_text(json.dumps({**data, key: None}))
                    with self.assertRaises(module.ArtifactError):
                        module.verify_artifacts(dist, "0.1.0")
            manifest.write_text(json.dumps(data))
            for path in (exe, msi, sums, manifest):
                original = path.read_bytes()
                path.unlink()
                with self.assertRaises(module.ArtifactError):
                    module.verify_artifacts(dist, "0.1.0")
                path.write_bytes(original)
            sums.write_bytes(sums.read_bytes() * 2)
            with self.assertRaisesRegex(module.ArtifactError, "duplicate"):
                module.verify_artifacts(dist, "0.1.0")
            write_dist(dist)
            exe.write_bytes(exe.read_bytes() + b"changed")
            with self.assertRaisesRegex(module.ArtifactError, "hash mismatch"):
                module.verify_artifacts(dist, "0.1.0")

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

    def test_msi_must_be_a_compound_file_with_windows_installer_database(self) -> None:
        module = load_module()
        with tempfile.TemporaryDirectory() as directory:
            path = Path(directory) / "wcenter.msi"
            path.write_bytes(msi_bytes())
            module.inspect_msi(path)

            path.write_bytes(b"not an MSI")
            with self.assertRaisesRegex(module.ArtifactError, "MSI"):
                module.inspect_msi(path)

    def test_artifact_names_must_match_the_release_version_exactly(self) -> None:
        module = load_module()
        with tempfile.TemporaryDirectory() as directory:
            dist = Path(directory)
            write_dist(dist)
            with self.assertRaisesRegex(module.ArtifactError, "windows-x64.exe"):
                module.verify_artifacts(dist, "0.2.0", write_manifest=True)


if __name__ == "__main__":
    unittest.main()
