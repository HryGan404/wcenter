from __future__ import annotations

import importlib.util
import sys
import tempfile
import unittest
from pathlib import Path


ROOT = Path(__file__).resolve().parents[2]
MODULE_PATH = ROOT / "scripts/check-windows-release-record.py"


def load_module():
    spec = importlib.util.spec_from_file_location(
        "check_windows_release_record", MODULE_PATH
    )
    if spec is None or spec.loader is None:
        raise RuntimeError("cannot load acceptance record checker")
    module = importlib.util.module_from_spec(spec)
    sys.modules[spec.name] = module
    spec.loader.exec_module(module)
    return module


def complete_record() -> str:
    sections = "\n".join(
        f"  {name}: [passed]" for name in load_module().REQUIRED_SECTIONS
    )
    return (
        "status: passed\n"
        "tested_at: 2026-12-15T00:00:00Z\n"
        "tester: Tester\n"
        "windows:\n"
        "  edition: Windows 11 Pro\n"
        "  build: 26100\n"
        "  architecture: x64\n"
        "  physical_hardware: documented laptop\n"
        "artifact:\n"
        "  version: 0.1.0\n"
        f"  exe_sha256: {'0' * 64}\n"
        f"  msi_sha256: {'1' * 64}\n"
        "displays:\n"
        "  count: 2\n"
        "  arrangement: side-by-side\n"
        "  scale_factors: 100, 150\n"
        "  taskbar_configuration: primary only\n"
        "results:\n"
        f"{sections}\n"
        "notes: []\n"
    )


class AcceptanceRecordTest(unittest.TestCase):
    def test_unperformed_template_cannot_open_the_gate(self) -> None:
        module = load_module()
        with self.assertRaisesRegex(module.RecordError, "not marked passed"):
            module.validate_record(ROOT / "docs/windows-11-physical-acceptance.md")

    def test_template_is_explicitly_not_performed(self) -> None:
        text = (ROOT / "docs/windows-11-physical-acceptance.md").read_text(
            encoding="utf-8"
        )
        self.assertIn("Status: **not performed**", text)
        self.assertIn("status: not-performed", text)

    def test_template_cannot_be_renamed_into_a_passed_record(self) -> None:
        module = load_module()
        with tempfile.TemporaryDirectory() as directory:
            path = Path(directory) / "record.yaml"
            text = (ROOT / "docs/windows-11-physical-acceptance.md").read_text(
                encoding="utf-8"
            )
            path.write_text(
                text.replace("status: not-performed", "status: passed"),
                encoding="utf-8",
            )
            with self.assertRaisesRegex(module.RecordError, "null|completed|hash"):
                module.validate_record(path)

    def test_complete_passed_record_is_accepted(self) -> None:
        module = load_module()
        with tempfile.TemporaryDirectory() as directory:
            path = Path(directory) / "record.yaml"
            path.write_text(complete_record(), encoding="utf-8")
            module.validate_record(path)

    def test_passed_record_with_null_results_is_rejected(self) -> None:
        module = load_module()
        with tempfile.TemporaryDirectory() as directory:
            path = Path(directory) / "record.yaml"
            path.write_text(
                complete_record().replace("notes: []", "notes: null"),
                encoding="utf-8",
            )
            with self.assertRaisesRegex(module.RecordError, "null"):
                module.validate_record(path)

    def test_passed_record_with_empty_identity_is_rejected(self) -> None:
        module = load_module()
        with tempfile.TemporaryDirectory() as directory:
            path = Path(directory) / "record.yaml"
            path.write_text(
                complete_record().replace("tester: Tester", "tester:"),
                encoding="utf-8",
            )
            with self.assertRaisesRegex(module.RecordError, "tester"):
                module.validate_record(path)

    def test_passed_record_with_invalid_artifact_hash_is_rejected(self) -> None:
        module = load_module()
        with tempfile.TemporaryDirectory() as directory:
            path = Path(directory) / "record.yaml"
            path.write_text(
                complete_record().replace("0" * 64, "not-a-hash"),
                encoding="utf-8",
            )
            with self.assertRaisesRegex(module.RecordError, "hash"):
                module.validate_record(path)


if __name__ == "__main__":
    unittest.main()
