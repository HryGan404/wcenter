from __future__ import annotations

import importlib.util
import sys
import tempfile
import unittest
from pathlib import Path


ROOT = Path(__file__).resolve().parents[2]
MODULE_PATH = ROOT / "scripts/windows-release.py"


def load_module():
    spec = importlib.util.spec_from_file_location("windows_release", MODULE_PATH)
    if spec is None or spec.loader is None:
        raise RuntimeError("cannot load Windows release helper")
    module = importlib.util.module_from_spec(spec)
    sys.modules[spec.name] = module
    spec.loader.exec_module(module)
    return module


class WindowsReleaseGateTest(unittest.TestCase):
    def test_default_gate_is_blocked_without_a_record(self) -> None:
        module = load_module()
        gate = module.acceptance_gate("false", "")
        self.assertFalse(gate.passed)
        self.assertIsNone(gate.record)

    def test_passed_gate_requires_an_explicit_human_record(self) -> None:
        module = load_module()
        with self.assertRaisesRegex(module.ReleaseGateError, "record"):
            module.acceptance_gate("true", "")

        gate = module.acceptance_gate(
            "true",
            "docs/windows-11-physical-acceptance.md",
            release_sha="abc123",
        )
        self.assertTrue(gate.passed)
        self.assertEqual(
            gate.record,
            "docs/windows-11-physical-acceptance.md",
        )

    def test_tag_push_cannot_self_assert_physical_acceptance(self) -> None:
        module = load_module()
        with self.assertRaisesRegex(module.ReleaseGateError, "workflow_dispatch"):
            module.acceptance_gate(
                "true",
                "docs/windows-11-physical-acceptance.md",
                event_name="push",
                release_sha="abc123",
            )

    def test_notes_keep_default_block_and_smartscreen_warning(self) -> None:
        module = load_module()
        with tempfile.TemporaryDirectory() as directory:
            notes = Path(directory) / "release-notes.md"
            notes.write_text("# 0.1.0\n", encoding="utf-8")
            module.append_blocked_notes(notes, module.acceptance_gate("false", ""))
            text = notes.read_text(encoding="utf-8")
            self.assertIn("Windows build", text)
            self.assertIn("not claimed as Supported", text)
            self.assertIn("Microsoft Defender SmartScreen", text)
            self.assertIn("No Windows artifacts are attached", text)

    def test_accepted_notes_label_windows_supported_and_keep_warning(self) -> None:
        module = load_module()
        with tempfile.TemporaryDirectory() as directory:
            notes = Path(directory) / "release-notes.md"
            notes.write_text("# 0.1.0\n", encoding="utf-8")
            gate = module.acceptance_gate(
                "true",
                "docs/windows-11-physical-acceptance.md",
                release_sha="abc123",
            )
            module.append_release_block(notes, gate)
            text = notes.read_text(encoding="utf-8")
            self.assertIn("**Supported platform**", text)
            self.assertIn("Microsoft Defender SmartScreen", text)
            self.assertIn("docs/windows-11-physical-acceptance.md", text)

            with self.assertRaisesRegex(module.ReleaseGateError, "closed"):
                module.append_blocked_notes(notes, gate)

    def test_release_notes_are_not_duplicated_when_reapplied(self) -> None:
        module = load_module()
        with tempfile.TemporaryDirectory() as directory:
            notes = Path(directory) / "release-notes.md"
            notes.write_text("# 0.1.0\n", encoding="utf-8")
            gate = module.acceptance_gate("false", "")
            module.append_blocked_notes(notes, gate)
            first = notes.read_text(encoding="utf-8")
            module.append_blocked_notes(notes, gate)
            self.assertEqual(notes.read_text(encoding="utf-8"), first)

    def test_cli_commands_match_their_gate_modes(self) -> None:
        module = load_module()
        self.assertEqual(
            module.commands(),
            {"gate", "blocked-notes", "release-block"},
        )

    def test_gate_outputs_are_machine_readable(self) -> None:
        module = load_module()
        with tempfile.TemporaryDirectory() as directory:
            output = Path(directory) / "output"
            output.write_text("", encoding="utf-8")
            self.assertEqual(
                module.github_output("passed", "true"),
                "passed=true\n",
            )
            self.assertEqual(
                module.github_output("record", ""),
                "record=\n",
            )
            with self.assertRaisesRegex(module.ReleaseGateError, "newlines"):
                module.github_output("record", "a\nb")

    def test_record_path_cannot_escape_the_release_commit(self) -> None:
        module = load_module()
        self.assertTrue(module.valid_record_reference("docs/acceptance.md"))
        self.assertFalse(
            module.valid_record_reference("https://example.invalid/result")
        )
        self.assertFalse(module.valid_record_reference("../acceptance.md"))
        self.assertFalse(module.valid_record_reference("/tmp/acceptance.md"))
        self.assertFalse(module.valid_record_reference("docs/acceptance.md@"))
        self.assertFalse(module.valid_record_reference("@abc"))

    def test_record_path_cannot_include_git_revision_suffixes(self) -> None:
        module = load_module()
        self.assertFalse(module.valid_record_reference("docs/acceptance.md@HEAD~1"))
        self.assertFalse(module.valid_record_reference("docs/acceptance.md@abc:file"))
        self.assertFalse(module.valid_record_reference("docs/./acceptance.md"))
        self.assertFalse(module.valid_record_reference("docs//acceptance.md"))

    def test_gate_uses_exact_release_sha_for_record(self) -> None:
        module = load_module()
        gate = module.acceptance_gate(
            "true",
            "docs/acceptance.md",
            release_sha="a" * 40,
        )
        self.assertTrue(gate.passed)
        self.assertEqual(gate.record, "docs/acceptance.md")
        with self.assertRaisesRegex(module.ReleaseGateError, "exact release SHA"):
            module.acceptance_gate(
                "true",
                "docs/acceptance.md",
                release_sha=None,
            )

    def test_gate_rejects_record_from_another_sha(self) -> None:
        module = load_module()
        with self.assertRaisesRegex(module.ReleaseGateError, "exact release SHA"):
            module.acceptance_gate(
                "true",
                f"docs/acceptance.md@{'b' * 40}",
                release_sha="a" * 40,
            )


if __name__ == "__main__":
    unittest.main()
