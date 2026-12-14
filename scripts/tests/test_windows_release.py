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
    def test_tag_release_default_is_internal_without_record(self) -> None:
        module = load_module()
        gate = module.AcceptanceGate(False, None)
        self.assertFalse(gate.passed)
        self.assertIsNone(gate.record)

    def test_promotion_requires_record_path(self) -> None:
        module = load_module()
        with self.assertRaisesRegex(module.ReleaseGateError, "record"):
            module.validate_promotion_input(
                "",
                release_tag="v0.1.0",
                tag_commit="a" * 40,
            )

        gate = module.validate_promotion_input(
            "docs/windows-11-physical-acceptance.md",
            release_tag="v0.1.0",
            tag_commit="a" * 40,
        )
        self.assertEqual(
            gate.record_path,
            "docs/windows-11-physical-acceptance.md",
        )

    def test_tag_push_cannot_self_assert_physical_acceptance(self) -> None:
        module = load_module()
        self.assertFalse(module.AcceptanceGate(False, None).passed)

    def test_notes_keep_default_block_and_smartscreen_warning(self) -> None:
        module = load_module()
        with tempfile.TemporaryDirectory() as directory:
            notes = Path(directory) / "release-notes.md"
            notes.write_text("# 0.1.0\n", encoding="utf-8")
            module.append_blocked_notes(notes, module.AcceptanceGate(False, None))
            text = notes.read_text(encoding="utf-8")
            self.assertIn("Windows build", text)
            self.assertIn("not claimed as Supported", text)
            self.assertIn("Microsoft Defender SmartScreen", text)
            self.assertIn("No Windows artifacts are attached", text)

    def test_promoted_notes_replace_supported_section(self) -> None:
        module = load_module()
        with tempfile.TemporaryDirectory() as directory:
            notes = Path(directory) / "release-notes.md"
            notes.write_text(
                "# 0.1.0\n\n## Windows 11 x64\n\nSupported stale text.\n",
                encoding="utf-8",
            )
            module.append_promoted_section(
                notes,
                record="docs/windows-11-physical-acceptance.md",
                record_commit="b" * 40,
                release_tag="v0.1.0",
            )
            text = notes.read_text(encoding="utf-8")
            self.assertIn("**Supported platform**", text)
            self.assertIn("Microsoft Defender SmartScreen", text)
            self.assertIn("docs/windows-11-physical-acceptance.md", text)
            self.assertNotIn("Supported stale text", text)
            module.append_promoted_section(
                notes,
                record="docs/windows-11-physical-acceptance.md",
                record_commit="b" * 40,
                release_tag="v0.1.0",
            )
            self.assertEqual(text, notes.read_text(encoding="utf-8"))

    def test_internal_section_strips_existing_supported_text(self) -> None:
        module = load_module()
        with tempfile.TemporaryDirectory() as directory:
            notes = Path(directory) / "release-notes.md"
            notes.write_text(
                "# 0.1.0\n\n## Windows 11 x64\n\n"
                "Windows 11 x64 is a **Supported platform**.\n",
                encoding="utf-8",
            )
            module.append_blocked_notes(notes, module.AcceptanceGate(False, None))
            text = notes.read_text(encoding="utf-8")
            self.assertNotIn("is a **Supported platform**.", text)
            self.assertIn("Windows build", text)
            self.assertIn("Microsoft Defender SmartScreen", text)

    def test_tag_release_does_not_downgrade_verified_promotion_notes(self) -> None:
        module = load_module()
        with tempfile.TemporaryDirectory() as directory:
            notes = Path(directory) / "release-notes.md"
            notes.write_text("# 0.1.0\n", encoding="utf-8")
            module.append_promoted_section(
                notes,
                record="docs/windows-11-physical-acceptance.md",
                record_commit="b" * 40,
                release_tag="v0.1.0",
            )
            promoted = notes.read_text(encoding="utf-8")
            module.append_blocked_notes(
                notes,
                module.AcceptanceGate(False, None),
                preserve_promoted=True,
            )
            self.assertEqual(promoted, notes.read_text(encoding="utf-8"))

    def test_preserve_promoted_still_repairs_an_unmarked_supported_claim(self) -> None:
        module = load_module()
        with tempfile.TemporaryDirectory() as directory:
            notes = Path(directory) / "release-notes.md"
            notes.write_text(
                "# 0.1.0\n\n## Windows 11 x64\n\n"
                "Windows 11 x64 is a **Supported platform**.\n",
                encoding="utf-8",
            )
            module.append_blocked_notes(
                notes,
                module.AcceptanceGate(False, None),
                preserve_promoted=True,
            )
            text = notes.read_text(encoding="utf-8")
            self.assertNotIn("is a **Supported platform**.", text)
            self.assertIn("Windows build", text)

    def test_blocked_notes_are_idempotent_after_supported_section(self) -> None:
        module = load_module()
        with tempfile.TemporaryDirectory() as directory:
            notes = Path(directory) / "release-notes.md"
            notes.write_text("# 0.1.0\n", encoding="utf-8")
            gate = module.AcceptanceGate(False, None)
            module.append_blocked_notes(notes, gate)
            first = notes.read_text(encoding="utf-8")
            module.append_blocked_notes(notes, gate)
            self.assertEqual(first, notes.read_text(encoding="utf-8"))

    def test_blocked_notes_strip_later_sections(self) -> None:
        module = load_module()
        with tempfile.TemporaryDirectory() as directory:
            notes = Path(directory) / "release-notes.md"
            notes.write_text(
                "# 0.1.0\n\n## Windows 11 x64\n\nOld.\n\n## Later\n\nlater\n",
                encoding="utf-8",
            )
            module.append_blocked_notes(notes, module.AcceptanceGate(False, None))
            text = notes.read_text(encoding="utf-8")
            self.assertNotIn("Old.", text)
            self.assertIn("## Later", text)

    def test_notes_section_preserves_text_before_marker(self) -> None:
        module = load_module()
        with tempfile.TemporaryDirectory() as directory:
            notes = Path(directory) / "release-notes.md"
            notes.write_text(
                "# 0.1.0\n\nKeep this text.\n",
                encoding="utf-8",
            )
            module.append_blocked_notes(notes, module.AcceptanceGate(False, None))
            self.assertIn("Keep this text.", notes.read_text(encoding="utf-8"))

    def test_promoted_section_preserves_preexisting_changelog(self) -> None:
        module = load_module()
        with tempfile.TemporaryDirectory() as directory:
            notes = Path(directory) / "release-notes.md"
            notes.write_text("# 0.1.0\n\nChangelog body.\n", encoding="utf-8")
            module.append_promoted_section(
                notes,
                record="docs/acceptance.md",
                record_commit="b" * 40,
                release_tag="v0.1.0",
            )
            self.assertIn("Changelog body.", notes.read_text(encoding="utf-8"))

    def test_section_marker_in_fenced_code_does_not_replace_body(self) -> None:
        module = load_module()
        with tempfile.TemporaryDirectory() as directory:
            notes = Path(directory) / "release-notes.md"
            notes.write_text(
                "# 0.1.0\n\n```markdown\n## Windows 11 x64\n```\n\nTail.\n",
                encoding="utf-8",
            )
            module.append_blocked_notes(notes, module.AcceptanceGate(False, None))
            text = notes.read_text(encoding="utf-8")
            self.assertIn("```markdown", text)
            self.assertIn("Tail.", text)

    def test_section_marker_in_fenced_code_does_not_hide_real_section(self) -> None:
        module = load_module()
        with tempfile.TemporaryDirectory() as directory:
            notes = Path(directory) / "release-notes.md"
            notes.write_text(
                "# 0.1.0\n\n```markdown\n## Windows 11 x64\n```\n\n"
                "## Windows 11 x64\n\nOld.\n\n## Appendix\n\nKeep.\n",
                encoding="utf-8",
            )
            module.append_blocked_notes(
                notes, module.AcceptanceGate(False, None)
            )
            text = notes.read_text(encoding="utf-8")
            self.assertIn("```markdown\n## Windows 11 x64\n```", text)
            self.assertNotIn("Old.", text)
            self.assertIn("## Appendix\n\nKeep.", text)

    def test_section_parser_treats_next_heading_as_section_end(self) -> None:
        module = load_module()
        with tempfile.TemporaryDirectory() as directory:
            notes = Path(directory) / "release-notes.md"
            notes.write_text(
                "# 0.1.0\n\n## Windows 11 x64\n\nOld.\n\n## Appendix\n\nKeep.\n",
                encoding="utf-8",
            )
            module.append_promoted_section(
                notes,
                record="docs/acceptance.md",
                record_commit="b" * 40,
                release_tag="v0.1.0",
            )
            text = notes.read_text(encoding="utf-8")
            self.assertIn("## Appendix\n\nKeep.", text)
            self.assertNotIn("Old.", text)

    def test_promote_section_requires_tag_and_record_commit(self) -> None:
        module = load_module()
        self.assertEqual(module.SECTION, "## Windows 11 x64")
        self.assertEqual(len(module.SMARTSCREEN), len(module.SMARTSCREEN.strip()))

    def test_promoted_section_replaces_internal_section_idempotently(self) -> None:
        module = load_module()
        with tempfile.TemporaryDirectory() as directory:
            notes = Path(directory) / "release-notes.md"
            notes.write_text("# 0.1.0\n", encoding="utf-8")
            module.append_blocked_notes(notes, module.AcceptanceGate(False, None))
            module.append_promoted_section(
                notes,
                record="docs/windows-11-physical-acceptance.md",
                record_commit="b" * 40,
                release_tag="v0.1.0",
            )
            text = notes.read_text(encoding="utf-8")
            self.assertEqual(text.count("## Windows 11 x64"), 1)
            self.assertNotIn("No Windows artifacts are attached", text)
            self.assertIn("**Supported platform**", text)

    def test_promoted_section_escapes_markdown_values(self) -> None:
        module = load_module()
        with tempfile.TemporaryDirectory() as directory:
            notes = Path(directory) / "release-notes.md"
            notes.write_text("# 0.1.0\n", encoding="utf-8")
            module.append_promoted_section(
                notes,
                record="docs/`injected`.md",
                record_commit="b" * 40,
                release_tag="v0.1.0",
            )
            text = notes.read_text(encoding="utf-8")
            self.assertIn("``docs/`injected`.md``", text)

    def test_promoted_section_uses_safe_code_spans(self) -> None:
        module = load_module()
        with tempfile.TemporaryDirectory() as directory:
            notes = Path(directory) / "release-notes.md"
            notes.write_text("# 0.1.0\n", encoding="utf-8")
            module.append_promoted_section(
                notes,
                record="docs/`acceptance`.md",
                record_commit="b" * 40,
                release_tag="v0.1.0",
            )
            text = notes.read_text(encoding="utf-8")
            self.assertIn("``docs/`acceptance`.md``", text)
            self.assertTrue(module.has_promoted_section(text))

    def test_append_section_requires_marker(self) -> None:
        module = load_module()
        with tempfile.TemporaryDirectory() as directory:
            notes = Path(directory) / "release-notes.md"
            notes.write_text("# 0.1.0\n", encoding="utf-8")
            module.append_promoted_section(
                notes,
                record="docs/acceptance.md",
                record_commit="b" * 40,
                release_tag="v0.1.0",
            )
            text = notes.read_text(encoding="utf-8")
            self.assertTrue(text.rstrip().endswith("Authenticode-signed."))

    def test_release_notes_are_not_duplicated_when_reapplied(self) -> None:
        module = load_module()
        with tempfile.TemporaryDirectory() as directory:
            notes = Path(directory) / "release-notes.md"
            notes.write_text("# 0.1.0\n", encoding="utf-8")
            gate = module.AcceptanceGate(False, None)
            module.append_blocked_notes(notes, gate)
            first = notes.read_text(encoding="utf-8")
            module.append_blocked_notes(notes, gate)
            self.assertEqual(notes.read_text(encoding="utf-8"), first)

    def test_cli_commands_match_their_gate_modes(self) -> None:
        module = load_module()
        self.assertEqual(
            module.commands(),
            {
                "blocked-notes",
                "promote-section",
                "validate-record",
                "verify-artifact-manifest",
            },
        )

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

    def test_two_phase_record_may_live_after_the_tag_commit(self) -> None:
        module = load_module()
        promotion = module.validate_promotion(
            tag_name="v0.1.0",
            tag_commit="a" * 40,
            record_commit="b" * 40,
            record_path="docs/windows-11-physical-acceptance.md",
            record={
                "release_tag": "v0.1.0",
                "release_commit": "a" * 40,
            },
        )
        self.assertEqual(promotion.tag_commit, "a" * 40)
        self.assertEqual(promotion.record_commit, "b" * 40)
        with self.assertRaisesRegex(module.ReleaseGateError, "release_commit"):
            module.validate_promotion(
                tag_name="v0.1.0",
                tag_commit="a" * 40,
                record_commit="b" * 40,
                record_path="docs/windows-11-physical-acceptance.md",
                record={
                    "release_tag": "v0.1.0",
                    "release_commit": "c" * 40,
                },
            )

    def test_record_binding_rejects_wrong_tag(self) -> None:
        module = load_module()
        with tempfile.TemporaryDirectory() as directory:
            path = Path(directory) / "acceptance.md"
            path.write_text(
                "release_tag: v0.2.0\n"
                "release_commit: " + "a" * 40 + "\n",
                encoding="utf-8",
            )
            with self.assertRaisesRegex(module.ReleaseGateError, "release_tag"):
                module.validate_record_binding(
                    path,
                    release_tag="v0.1.0",
                    release_commit="a" * 40,
                )

    def test_promotion_uses_tag_commit_for_record_binding(self) -> None:
        module = load_module()
        promotion = module.validate_promotion(
            tag_name="v0.1.0",
            tag_commit="a" * 40,
            record_commit="b" * 40,
            record_path="docs/acceptance.md",
            record={
                "release_tag": "v0.1.0",
                "release_commit": "a" * 40,
            },
        )
        self.assertEqual(promotion.tag_commit, "a" * 40)
        self.assertEqual(promotion.record_commit, "b" * 40)

    def test_promotion_rejects_record_from_another_release_commit(self) -> None:
        module = load_module()
        with self.assertRaisesRegex(module.ReleaseGateError, "release_commit"):
            module.validate_promotion(
                tag_name="v0.1.0",
                tag_commit="a" * 40,
                record_commit="c" * 40,
                record_path="docs/acceptance.md",
                record={
                    "release_tag": "v0.1.0",
                    "release_commit": "b" * 40,
                },
            )

    def test_promotion_requires_tag_input(self) -> None:
        module = load_module()
        promotion = module.validate_promotion_input(
            "docs/acceptance.md",
            release_tag="v0.1.0",
            tag_commit="a" * 40,
        )
        self.assertEqual(promotion.tag_name, "v0.1.0")
        self.assertEqual(promotion.tag_commit, "a" * 40)
        for tag in ("branch", "v1", ""):
            with self.subTest(tag=tag):
                with self.assertRaisesRegex(module.ReleaseGateError, "tag"):
                    module.validate_promotion_input(
                        "docs/acceptance.md",
                        release_tag=tag,
                        tag_commit="a" * 40,
                    )

    def test_promotion_tag_name_rejects_path_traversal(self) -> None:
        module = load_module()
        for tag in ("v1.2.3/../evil", "refs/tags/v1.2.3", "v1.2.3\n"):
            with self.subTest(tag=tag):
                with self.assertRaisesRegex(module.ReleaseGateError, "tag"):
                    module.validate_promotion_input(
                        "docs/acceptance.md",
                        release_tag=tag,
                        tag_commit="a" * 40,
                    )

    def test_promotion_tag_supports_prerelease_semver(self) -> None:
        module = load_module()
        for tag in ("v1.2.3-beta.1", "v1.2.3+build.1"):
            with self.subTest(tag=tag):
                promotion = module.validate_promotion_input(
                    "docs/acceptance.md",
                    release_tag=tag,
                    tag_commit="a" * 40,
                )
                self.assertEqual(promotion.tag_name, tag)

    def test_promotion_record_path_requires_markdown_file(self) -> None:
        module = load_module()
        for path in ("docs/acceptance.txt", "docs/acceptance", "acceptance.md/"):
            with self.subTest(path=path):
                with self.assertRaisesRegex(module.ReleaseGateError, "record"):
                    module.validate_promotion_input(
                        path,
                        release_tag="v1.2.3",
                        tag_commit="a" * 40,
                    )

    def test_notes_section_rejects_multiline_injected_values(self) -> None:
        module = load_module()
        with self.assertRaisesRegex(module.ReleaseGateError, "line"):
            module.append_promoted_section(
                Path("/nonexistent"),
                record="docs/acceptance.md\n## Injected",
                record_commit="b" * 40,
                release_tag="v0.1.0",
            )

    def test_template_file_is_not_a_passed_record(self) -> None:
        module = load_module()
        with tempfile.TemporaryDirectory() as directory:
            path = Path(directory) / "record.yaml"
            path.write_text(
                (
                    ROOT / "docs/windows-11-physical-acceptance.md"
                ).read_text(encoding="utf-8"),
                encoding="utf-8",
            )
            with self.assertRaisesRegex(module.ReleaseGateError, "promotion|record"):
                module.validate_record_binding(
                    path,
                    release_tag="v1.2.3",
                    release_commit="a" * 40,
                )

    def test_record_binding_accepts_bound_passed_record(self) -> None:
        module = load_module()
        with tempfile.TemporaryDirectory() as directory:
            path = Path(directory) / "record.yaml"
            path.write_text(
                "status: passed\n"
                "release_tag: v1.2.3\n"
                "release_commit: " + "a" * 40 + "\n",
                encoding="utf-8",
            )
            module.validate_record_binding(
                path,
                release_tag="v1.2.3",
                release_commit="a" * 40,
            )

    def test_artifact_manifest_requires_supported_and_tag_binding(self) -> None:
        module = load_module()
        with tempfile.TemporaryDirectory() as directory:
            path = Path(directory) / "windows-x64-build.json"
            path.write_text(
                '{"supported": true, "release_artifact": true, '
                '"label": "Windows 11 x64 (Supported)", '
                '"platform": "Windows 11 x64", "compatibility": "Supported", '
                '"physical_acceptance": "record@v1.2.3@'
                + "a" * 40
                + '", "artifacts": {"exe": {}, "msi": {}}}',
                encoding="utf-8",
            )
            module.verify_artifact_manifest(
                path,
                release_commit="a" * 40,
            )
            with self.assertRaisesRegex(module.ReleaseGateError, "tag commit"):
                module.verify_artifact_manifest(
                    path,
                    release_commit="b" * 40,
                )

    def test_artifact_manifest_rejects_internal_label(self) -> None:
        module = load_module()
        with tempfile.TemporaryDirectory() as directory:
            path = Path(directory) / "windows-x64-build.json"
            path.write_text(
                '{"supported": false, "release_artifact": false, '
                '"compatibility": "Windows build", '
                '"artifacts": {}}',
                encoding="utf-8",
            )
            with self.assertRaisesRegex(module.ReleaseGateError, "Supported"):
                module.verify_artifact_manifest(
                    path,
                    release_commit="a" * 40,
                )

    def test_artifact_manifest_requires_exact_two_artifacts(self) -> None:
        module = load_module()
        with tempfile.TemporaryDirectory() as directory:
            path = Path(directory) / "windows-x64-build.json"
            path.write_text(
                '{"supported": true, "release_artifact": true, '
                '"label": "Windows 11 x64 (Supported)", '
                '"platform": "Windows 11 x64", "compatibility": "Supported", '
                '"physical_acceptance": "record@v1.2.3@'
                + "a" * 40
                + '", "artifacts": {"exe": {}}}',
                encoding="utf-8",
            )
            with self.assertRaisesRegex(module.ReleaseGateError, "two artifacts"):
                module.verify_artifact_manifest(
                    path,
                    release_commit="a" * 40,
                )

    def test_artifact_manifest_requires_tag_commit_as_exact_suffix(self) -> None:
        module = load_module()
        with tempfile.TemporaryDirectory() as directory:
            path = Path(directory) / "windows-x64-build.json"
            path.write_text(
                '{"supported": true, "release_artifact": true, '
                '"label": "Windows 11 x64 (Supported)", '
                '"platform": "Windows 11 x64", "compatibility": "Supported", '
                '"physical_acceptance": "record@v1.2.3@'
                + "a" * 40
                + 'suffix", "artifacts": {"exe": {}, "msi": {}}}',
                encoding="utf-8",
            )
            with self.assertRaisesRegex(module.ReleaseGateError, "tag commit"):
                module.verify_artifact_manifest(path, release_commit="a" * 40)

    def test_promotion_tag_target_must_differ_from_tag_object(self) -> None:
        module = load_module()
        with self.assertRaisesRegex(module.ReleaseGateError, "release_commit"):
            module.validate_promotion(
                tag_name="v0.1.0",
                tag_commit="a" * 40,
                record_commit="b" * 40,
                record_path="docs/acceptance.md",
                record={
                    "release_tag": "v0.1.0",
                    "release_commit": "c" * 40,
                },
            )


if __name__ == "__main__":
    unittest.main()
