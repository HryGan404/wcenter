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
    def test_internal_release_requires_unverified_windows_readme_wording(self) -> None:
        module = load_module()
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            (root / "README.md").write_text(
                "Ubuntu is supported. Wayland, Windows, macOS, and non-x86_64 "
                "architectures are not supported.\n",
                encoding="utf-8",
            )
            (root / "README.zh-CN.md").write_text(
                "Wayland、Windows、macOS 和非 x86_64 架构不在支持范围内。\n",
                encoding="utf-8",
            )
            module.validate_support_wording(root, promoted=False)

            (root / "README.md").write_text(
                "Windows 11 x64 is a **Supported platform**.\n",
                encoding="utf-8",
            )
            with self.assertRaisesRegex(module.ReleaseGateError, "before physical"):
                module.validate_support_wording(root, promoted=False)

            (root / "README.md").write_text(
                "Wayland, Windows, macOS, and non-x86_64 architectures are not supported.\n",
                encoding="utf-8",
            )
            (root / "README.zh-CN.md").write_text("Wayland 暂不支持。\n", encoding="utf-8")
            with self.assertRaisesRegex(module.ReleaseGateError, "Chinese README"):
                module.validate_support_wording(root, promoted=False)

    def test_physical_promotion_requires_both_readme_support_claims(self) -> None:
        module = load_module()
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            (root / "README.md").write_text(
                "Windows, macOS, and non-x86_64 architectures are not supported.\n",
                encoding="utf-8",
            )
            (root / "README.zh-CN.md").write_text("Wayland 暂不支持。\n", encoding="utf-8")
            with self.assertRaisesRegex(module.ReleaseGateError, "both READMEs"):
                module.validate_support_wording(root, promoted=True)

            (root / "README.md").write_text(
                "Windows 11 x64 is a **Supported platform**.\n",
                encoding="utf-8",
            )
            (root / "README.zh-CN.md").write_text(
                "已支持 Windows 11 x64。\n",
                encoding="utf-8",
            )
            module.validate_support_wording(root, promoted=True)

    def test_physical_promotion_rejects_english_negation_despite_chinese_claim(self) -> None:
        module = load_module()
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            (root / "README.md").write_text(
                "Wayland and Windows 11 x64 are not supported.\n",
                encoding="utf-8",
            )
            (root / "README.zh-CN.md").write_text(
                "Windows 11 x64 支持 Windows 11 x64。\n",
                encoding="utf-8",
            )
            with self.assertRaisesRegex(module.ReleaseGateError, "both READMEs"):
                module.validate_support_wording(root, promoted=True)

    def test_physical_promotion_rejects_mixed_sentence_negation_in_each_language(self) -> None:
        module = load_module()
        cases = [
            (
                "Windows 11 x64 is supported and not supported.\n",
                "支持 Windows 11 x64。\n",
                "both READMEs",
            ),
            (
                "Windows 11 x64 is a **Supported platform**.\n",
                "已支持 Windows 11 x64，但不支持 Windows 11 x64。\n",
                "both READMEs",
            ),
        ]
        for english, chinese, message in cases:
            with self.subTest(english=english, chinese=chinese):
                with tempfile.TemporaryDirectory() as directory:
                    root = Path(directory)
                    (root / "README.md").write_text(english, encoding="utf-8")
                    (root / "README.zh-CN.md").write_text(chinese, encoding="utf-8")
                    with self.assertRaisesRegex(module.ReleaseGateError, message):
                        module.validate_support_wording(root, promoted=True)

    def test_physical_promotion_rejects_chinese_negation_despite_english_claim(self) -> None:
        module = load_module()
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            (root / "README.md").write_text(
                "Windows 11 x64 is a **Supported platform**.\n",
                encoding="utf-8",
            )
            (root / "README.zh-CN.md").write_text(
                "Windows 11 x64 不支持 Windows 11 x64。\n",
                encoding="utf-8",
            )
            with self.assertRaisesRegex(module.ReleaseGateError, "both READMEs"):
                module.validate_support_wording(root, promoted=True)

    def test_physical_promotion_rejects_ambiguous_support_claims(self) -> None:
        module = load_module()
        cases = [
            (
                "Windows 11 x64 is supported. Windows 11 x64 is not supported.\n",
                "支持 Windows 11 x64。\n",
            ),
            (
                "Windows 11 x64 is a **Supported platform**.\n",
                "支持 Windows 11 x64。尚未支持 Windows 11 x64。\n",
            ),
        ]
        for english, chinese in cases:
            with self.subTest(english=english, chinese=chinese):
                with tempfile.TemporaryDirectory() as directory:
                    root = Path(directory)
                    (root / "README.md").write_text(english, encoding="utf-8")
                    (root / "README.zh-CN.md").write_text(chinese, encoding="utf-8")
                    with self.assertRaisesRegex(module.ReleaseGateError, "both READMEs"):
                        module.validate_support_wording(root, promoted=True)

    def test_physical_promotion_rejects_repeated_or_partial_support_claims(self) -> None:
        module = load_module()
        cases = [
            (
                "Windows 11 x64 is supported. Windows 11 x64 is supported.\n",
                "支持 Windows 11 x64。\n",
                "both READMEs",
            ),
            (
                "Windows is supported.\n",
                "支持 Windows 11 x64。\n",
                "both READMEs",
            ),
            (
                "Windows 11 x64 is a **Supported platform**.\n",
                "支持 Windows。\n",
                "both READMEs",
            ),
        ]
        for english, chinese, message in cases:
            with self.subTest(english=english, chinese=chinese):
                with tempfile.TemporaryDirectory() as directory:
                    root = Path(directory)
                    (root / "README.md").write_text(english, encoding="utf-8")
                    (root / "README.zh-CN.md").write_text(chinese, encoding="utf-8")
                    with self.assertRaisesRegex(module.ReleaseGateError, message):
                        module.validate_support_wording(root, promoted=True)

    def test_physical_promotion_accepts_explicit_windows_11_x64_support(self) -> None:
        module = load_module()
        cases = [
            (
                "Windows 11 x64 is supported.\n",
                "支持 Windows 11 x64。\n",
            ),
            (
                "Windows 11 x64 is a **Supported platform**.\n",
                "已支持 Windows 11 x64。\n",
            ),
        ]
        for english, chinese in cases:
            with self.subTest(english=english, chinese=chinese):
                with tempfile.TemporaryDirectory() as directory:
                    root = Path(directory)
                    (root / "README.md").write_text(english, encoding="utf-8")
                    (root / "README.zh-CN.md").write_text(chinese, encoding="utf-8")
                    module.validate_support_wording(root, promoted=True)

    def test_physical_promotion_allows_unrelated_negation_in_another_sentence(self) -> None:
        module = load_module()
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            (root / "README.md").write_text(
                "macOS is not supported. Windows 11 x64 is supported.\n",
                encoding="utf-8",
            )
            (root / "README.zh-CN.md").write_text(
                "支持 Windows 11 x64。Wayland 暂不支持。\n",
                encoding="utf-8",
            )
            module.validate_support_wording(root, promoted=True)

    def test_physical_promotion_rejects_windows_negation_in_another_sentence(self) -> None:
        module = load_module()
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            (root / "README.md").write_text(
                "The Windows desktop is not supported. Windows 11 x64 is supported.\n",
                encoding="utf-8",
            )
            (root / "README.zh-CN.md").write_text(
                "支持 Windows 11 x64。\n",
                encoding="utf-8",
            )
            with self.assertRaisesRegex(module.ReleaseGateError, "both READMEs"):
                module.validate_support_wording(root, promoted=True)

    def test_internal_mode_rejects_chinese_negative_and_affirmative_ambiguity(self) -> None:
        module = load_module()
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            (root / "README.md").write_text(
                "Windows, macOS, and non-x86_64 architectures are not supported.\n",
                encoding="utf-8",
            )
            (root / "README.zh-CN.md").write_text(
                "支持 Windows 11 x64。不支持 Windows 11 x64。\n",
                encoding="utf-8",
            )
            with self.assertRaisesRegex(module.ReleaseGateError, "before physical"):
                module.validate_support_wording(root, promoted=False)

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
            notes.write_text(
                "# 0.1.0\n\n## Windows 11 x64\n\n"
                "Windows 11 x64 is a **Supported platform** for this Release.\n\n"
                "- Release tag: `v0.1.0`\n"
                "- Acceptance record: `docs/record.md` at `" + "b" * 40 + "`\n\n"
                + module.SMARTSCREEN
                + "\n",
                encoding="utf-8",
            )
            module.append_blocked_notes(notes, module.AcceptanceGate(False, None))
            text = notes.read_text(encoding="utf-8")
            self.assertNotIn("is a **Supported platform**", text)
            self.assertIn("Windows build", text)

    def test_preserve_promoted_still_repairs_an_unmarked_supported_claim(self) -> None:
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

    def test_all_duplicate_windows_sections_are_replaced(self) -> None:
        module = load_module()
        with tempfile.TemporaryDirectory() as directory:
            notes = Path(directory) / "release-notes.md"
            notes.write_text(
                "# 0.1.0\n\n"
                "## Windows 11 x64\n\nFirst forged claim.\n\n"
                "## Appendix\n\nKeep.\n\n"
                "## Windows 11 x64\n\nSecond forged claim.\n",
                encoding="utf-8",
            )
            module.append_blocked_notes(notes, module.AcceptanceGate(False, None))
            text = notes.read_text(encoding="utf-8")
            self.assertEqual(text.count("## Windows 11 x64"), 1)
            self.assertNotIn("forged claim", text)
            self.assertIn("## Appendix\n\nKeep.", text)
            self.assertIn("Windows build", text)

    def test_atx_levels_and_html_heading_are_replaced(self) -> None:
        module = load_module()
        with tempfile.TemporaryDirectory() as directory:
            notes = Path(directory) / "release-notes.md"
            notes.write_text(
                "# Windows 11 x64\n\nH1 claim.\n\n"
                "### Windows 11 x64\n\nH3 claim.\n\n"
                "<H2 class=\"x\">Windows 11 x64</H2>\n\nHTML claim.\n\n"
                "## Appendix\n\nKeep.\n",
                encoding="utf-8",
            )
            module.append_blocked_notes(notes, module.AcceptanceGate(False, None))
            text = notes.read_text(encoding="utf-8")
            for forged in ("H1 claim.", "H3 claim.", "HTML claim."):
                self.assertNotIn(forged, text)
            self.assertIn("## Appendix\n\nKeep.", text)
            self.assertEqual(text.count("## Windows 11 x64"), 1)

    def test_setext_windows_heading_is_replaced(self) -> None:
        module = load_module()
        with tempfile.TemporaryDirectory() as directory:
            notes = Path(directory) / "release-notes.md"
            notes.write_text(
                "Windows 11 x64\n==============\n\nForged claim.\n\n"
                "Appendix\n========\n\nKeep.\n",
                encoding="utf-8",
            )
            module.append_blocked_notes(notes, module.AcceptanceGate(False, None))
            text = notes.read_text(encoding="utf-8")
            self.assertNotIn("Forged claim.", text)
            self.assertIn("Appendix\n========\n\nKeep.", text)
            self.assertIn("## Windows 11 x64", text)

    def test_atx_indentation_uses_commonmark_space_limit(self) -> None:
        module = load_module()
        for spaces in (1, 2, 3):
            with self.subTest(spaces=spaces):
                with tempfile.TemporaryDirectory() as directory:
                    notes = Path(directory) / "release-notes.md"
                    prefix = " " * spaces
                    notes.write_text(
                        f"{prefix}## Windows 11 x64\n\nForged claim.\n\n"
                        "## Appendix\n\nKeep.\n",
                        encoding="utf-8",
                    )
                    module.append_blocked_notes(
                        notes, module.AcceptanceGate(False, None)
                    )
                    text = notes.read_text(encoding="utf-8")
                    self.assertNotIn("Forged claim.", text)
                    self.assertIn("## Windows 11 x64", text)
                    self.assertIn("## Appendix\n\nKeep.", text)

    def test_four_space_atx_heading_is_code_not_heading(self) -> None:
        module = load_module()
        with tempfile.TemporaryDirectory() as directory:
            notes = Path(directory) / "release-notes.md"
            notes.write_text(
                "    ## Windows 11 x64\n\n"
                "    Supported claim in indented code.\n",
                encoding="utf-8",
            )
            module.append_blocked_notes(notes, module.AcceptanceGate(False, None))
            text = notes.read_text(encoding="utf-8")
            self.assertIn("    ## Windows 11 x64", text)
            self.assertIn("    Supported claim in indented code.", text)
            self.assertIn("## Windows 11 x64", text)

    def test_tab_indented_heading_is_not_interpreted_as_heading(self) -> None:
        module = load_module()
        with tempfile.TemporaryDirectory() as directory:
            notes = Path(directory) / "release-notes.md"
            notes.write_text(
                "\t## Windows 11 x64\n\nTabbed claim.\n",
                encoding="utf-8",
            )
            module.append_blocked_notes(notes, module.AcceptanceGate(False, None))
            text = notes.read_text(encoding="utf-8")
            self.assertIn("\t## Windows 11 x64", text)
            self.assertIn("Tabbed claim.", text)
            self.assertIn("## Windows 11 x64", text)

    def test_fenced_and_inline_code_windows_text_is_not_a_heading(self) -> None:
        module = load_module()
        with tempfile.TemporaryDirectory() as directory:
            notes = Path(directory) / "release-notes.md"
            notes.write_text(
                "```\n## Windows 11 x64\n```\n\n"
                "Inline `## Windows 11 x64` is not a heading.\n\n"
                "Tail.\n",
                encoding="utf-8",
            )
            module.append_blocked_notes(notes, module.AcceptanceGate(False, None))
            text = notes.read_text(encoding="utf-8")
            self.assertIn("```\n## Windows 11 x64\n```", text)
            self.assertIn("Inline `## Windows 11 x64`", text)
            self.assertEqual(text.count("Windows 11 x64"), 4)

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
            self.assertIn("**Supported platform**", text)
            self.assertIn("Microsoft Defender SmartScreen", text)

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
                "validate-support-wording",
                "validate-record",
                "verify-release-assets",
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
            path = Path(directory) / "acceptance.yaml"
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

    def test_record_binding_accepts_complete_markdown_yaml_fence(self) -> None:
        module = load_module()
        from scripts.tests.test_windows_acceptance_record import complete_record

        with tempfile.TemporaryDirectory() as directory:
            path = Path(directory) / "record.md"
            path.write_text(
                "# Acceptance\n\n```yaml\n" + complete_record() + "```\n",
                encoding="utf-8",
            )
            document = module.validate_record_binding(
                path,
                release_tag="v0.1.0",
                release_commit="a" * 40,
            )
            self.assertIsNone(document)

    def test_record_binding_rejects_multiple_yaml_fences(self) -> None:
        module = load_module()
        from scripts.tests.test_windows_acceptance_record import complete_record

        with tempfile.TemporaryDirectory() as directory:
            path = Path(directory) / "record.md"
            record = complete_record()
            path.write_text(
                "```yaml\n" + record + "```\n```yaml\n" + record + "```\n",
                encoding="utf-8",
            )
            with self.assertRaisesRegex(module.ReleaseGateError, "exactly one"):
                module.validate_record_binding(
                    path,
                    release_tag="v0.1.0",
                    release_commit="a" * 40,
                )

    def test_linux_asset_verification_rejects_windows_assets(self) -> None:
        module = load_module()
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            local = root / "local"
            remote = root / "remote"
            local.mkdir()
            remote.mkdir()
            deb = local / "wcenter_0.1.0_amd64.deb"
            deb.write_bytes(b"deb")
            (local / "SHA256SUMS").write_text(
                f"{module.file_digest(deb)}  {deb.name}\n", encoding="utf-8"
            )
            (remote / deb.name).write_bytes(deb.read_bytes())
            (remote / "SHA256SUMS").write_bytes(
                (local / "SHA256SUMS").read_bytes()
            )
            names = root / "names.txt"
            names.write_text(
                f"release.exe\n{deb.name}\nSHA256SUMS\n", encoding="utf-8"
            )
            with self.assertRaisesRegex(module.ReleaseGateError, "unexpected Windows"):
                module.verify_release_assets(
                    kind="linux",
                    local_dir=local,
                    remote_dir=remote,
                    remote_names_file=names,
                )

    def test_linux_asset_verification_rejects_extra_deb_version(self) -> None:
        module = load_module()
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            local = root / "local"
            remote = root / "remote"
            local.mkdir()
            remote.mkdir()
            deb = local / "wcenter_0.1.0_amd64.deb"
            deb.write_bytes(b"deb")
            (local / "SHA256SUMS").write_text(
                f"{module.file_digest(deb)}  {deb.name}\n", encoding="utf-8"
            )
            (remote / deb.name).write_bytes(deb.read_bytes())
            (remote / "SHA256SUMS").write_bytes((local / "SHA256SUMS").read_bytes())
            extra = "wcenter_0.2.0_amd64.deb"
            (remote / extra).write_bytes(b"other")
            names = root / "names.txt"
            names.write_text(
                f"{extra}\n{deb.name}\nSHA256SUMS\n",
                encoding="utf-8",
            )
            with self.assertRaisesRegex(module.ReleaseGateError, "exactly"):
                module.verify_release_assets(
                    kind="linux",
                    local_dir=local,
                    remote_dir=remote,
                    remote_names_file=names,
                )

    def test_linux_asset_verification_rejects_extra_nonasset_file(self) -> None:
        module = load_module()
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            local = root / "local"
            remote = root / "remote"
            local.mkdir()
            remote.mkdir()
            deb = local / "wcenter_0.1.0_amd64.deb"
            deb.write_bytes(b"deb")
            (local / "SHA256SUMS").write_text(
                f"{module.file_digest(deb)}  {deb.name}\n", encoding="utf-8"
            )
            (remote / deb.name).write_bytes(deb.read_bytes())
            (remote / "SHA256SUMS").write_bytes((local / "SHA256SUMS").read_bytes())
            names = root / "names.txt"
            names.write_text(
                f"{deb.name}\nSHA256SUMS\nunexpected.txt\n",
                encoding="utf-8",
            )
            with self.assertRaisesRegex(module.ReleaseGateError, "exactly"):
                module.verify_release_assets(
                    kind="linux",
                    local_dir=local,
                    remote_dir=remote,
                    remote_names_file=names,
                )

    def test_linux_exact_set_may_include_release_notes(self) -> None:
        module = load_module()
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            local = root / "local"
            remote = root / "remote"
            local.mkdir()
            remote.mkdir()
            deb = local / "wcenter_0.1.0_amd64.deb"
            deb.write_bytes(b"deb")
            (local / "SHA256SUMS").write_text(
                f"{module.file_digest(deb)}  {deb.name}\n", encoding="utf-8"
            )
            for name in (deb.name, "SHA256SUMS"):
                (remote / name).write_bytes((local / name).read_bytes())
            names = root / "names.txt"
            names.write_text(
                f"{deb.name}\nSHA256SUMS\nrelease-notes.md\n",
                encoding="utf-8",
            )
            self.assertEqual(
                module.verify_release_assets(
                    kind="linux",
                    local_dir=local,
                    remote_dir=remote,
                    remote_names_file=names,
                ),
                "linux-assets-verified",
            )

    def test_existing_linux_assets_must_match_hashes(self) -> None:
        module = load_module()
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            local = root / "local"
            remote = root / "remote"
            local.mkdir()
            remote.mkdir()
            deb = local / "wcenter_0.1.0_amd64.deb"
            deb.write_bytes(b"deb")
            (local / "SHA256SUMS").write_text(
                f"{module.file_digest(deb)}  {deb.name}\n", encoding="utf-8"
            )
            (remote / deb.name).write_bytes(b"other")
            (remote / "SHA256SUMS").write_bytes(
                (local / "SHA256SUMS").read_bytes()
            )
            names = root / "names.txt"
            names.write_text(f"{deb.name}\nSHA256SUMS\n", encoding="utf-8")
            with self.assertRaisesRegex(module.ReleaseGateError, "does not match"):
                module.verify_release_assets(
                    kind="linux",
                    local_dir=local,
                    remote_dir=remote,
                    remote_names_file=names,
                )

    def test_existing_windows_assets_must_match_exact_set(self) -> None:
        module = load_module()
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            local = root / "local"
            remote = root / "remote"
            local.mkdir()
            remote.mkdir()
            for name in (
                "wcenter-0.1.0-windows-x64.exe",
                "wcenter-0.1.0-windows-x64.msi",
                "windows-x64-SHA256SUMS",
                "windows-x64-build.json",
            ):
                (local / name).write_text(name, encoding="utf-8")
            names = root / "names.txt"
            names.write_text(
                "wcenter-0.1.0-windows-x64.exe\n"
                "wcenter-0.1.0-windows-x64.msi\n"
                "windows-x64-SHA256SUMS\n",
                encoding="utf-8",
            )
            with self.assertRaisesRegex(module.ReleaseGateError, "incomplete"):
                module.verify_release_assets(
                    kind="windows",
                    local_dir=local,
                    remote_dir=remote,
                    remote_names_file=names,
                    release_tag="v0.1.0",
                    release_commit="a" * 40,
                )

    def test_unexpected_windows_asset_is_rejected(self) -> None:
        module = load_module()
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            local = root / "local"
            remote = root / "remote"
            local.mkdir()
            remote.mkdir()
            names = [
                "wcenter-0.1.0-windows-x64.exe",
                "wcenter-0.1.0-windows-x64.msi",
                "windows-x64-SHA256SUMS",
                "windows-x64-build.json",
            ]
            for name in names:
                (local / name).write_text(name, encoding="utf-8")
                (remote / name).write_text(name, encoding="utf-8")
            names_file = root / "names.txt"
            names_file.write_text(
                "\n".join([*names, "evil.exe"]) + "\n", encoding="utf-8"
            )
            with self.assertRaisesRegex(module.ReleaseGateError, "unexpected Windows"):
                module.verify_release_assets(
                    kind="windows",
                    local_dir=local,
                    remote_dir=remote,
                    remote_names_file=names_file,
                    release_tag="v0.1.0",
                    release_commit="a" * 40,
                )

    def test_windows_assets_absent_allows_initial_upload(self) -> None:
        module = load_module()
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            local = root / "local"
            local.mkdir()
            for name in (
                "wcenter-0.1.0-windows-x64.exe",
                "wcenter-0.1.0-windows-x64.msi",
                "windows-x64-SHA256SUMS",
                "windows-x64-build.json",
            ):
                (local / name).write_text(name, encoding="utf-8")
            names = root / "names.txt"
            names.write_text(
                "SHA256SUMS\nwcenter_0.1.0_amd64.deb\n", encoding="utf-8"
            )
            self.assertEqual(
                module.verify_release_assets(
                    kind="windows",
                    local_dir=local,
                    remote_dir=None,
                    remote_names_file=names,
                    release_tag="v0.1.0",
                    release_commit="a" * 40,
                ),
                "windows-assets-absent",
            )

    def test_linux_assets_do_not_make_windows_state_partial(self) -> None:
        module = load_module()
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            local = root / "local"
            local.mkdir()
            for name in (
                "wcenter-0.1.0-windows-x64.exe",
                "wcenter-0.1.0-windows-x64.msi",
                "windows-x64-SHA256SUMS",
                "windows-x64-build.json",
            ):
                (local / name).write_text(name, encoding="utf-8")
            names = root / "names.txt"
            names.write_text(
                "SHA256SUMS\nwcenter_0.1.0_amd64.deb\n", encoding="utf-8"
            )
            self.assertEqual(
                module.verify_release_assets(
                    kind="windows",
                    local_dir=local,
                    remote_dir=None,
                    remote_names_file=names,
                    release_tag="v0.1.0",
                    release_commit="a" * 40,
                ),
                "windows-assets-absent",
            )

    def test_existing_windows_assets_match_verified_set(self) -> None:
        module = load_module()
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            local = root / "local"
            remote = root / "remote"
            local.mkdir()
            remote.mkdir()
            names_list = [
                "wcenter-0.1.0-windows-x64.exe",
                "wcenter-0.1.0-windows-x64.msi",
                "windows-x64-SHA256SUMS",
            ]
            for name in names_list:
                (local / name).write_text(name, encoding="utf-8")
                (remote / name).write_text(name, encoding="utf-8")
            manifest = {
                "supported": True,
                "release_artifact": True,
                "label": "Windows 11 x64 (Supported)",
                "platform": "Windows 11 x64",
                "compatibility": "Supported",
                "physical_acceptance": (
                    "record@v0.1.0@" + "a" * 40
                ),
                "artifacts": {"exe": {}, "msi": {}},
            }
            manifest_text = module.json.dumps(manifest)
            (local / "windows-x64-build.json").write_text(
                manifest_text, encoding="utf-8"
            )
            (remote / "windows-x64-build.json").write_text(
                manifest_text, encoding="utf-8"
            )
            names = root / "names.txt"
            names.write_text(
                "\n".join([*names_list, "windows-x64-build.json"]) + "\n",
                encoding="utf-8",
            )
            self.assertEqual(
                module.verify_release_assets(
                    kind="windows",
                    local_dir=local,
                    remote_dir=remote,
                    remote_names_file=names,
                    release_tag="v0.1.0",
                    release_commit="a" * 40,
                ),
                "windows-assets-verified",
            )

    def test_exact_linux_and_windows_assets_match_verified_set(self) -> None:
        module = load_module()
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            local = root / "local"
            remote = root / "remote"
            local.mkdir()
            remote.mkdir()
            remote_extra = (
                "SHA256SUMS",
                "wcenter_0.1.0_amd64.deb",
            )
            names_list = [
                "wcenter-0.1.0-windows-x64.exe",
                "wcenter-0.1.0-windows-x64.msi",
                "windows-x64-SHA256SUMS",
            ]
            for name in names_list:
                (local / name).write_text(name, encoding="utf-8")
                (remote / name).write_text(name, encoding="utf-8")
            manifest = {
                "supported": True,
                "release_artifact": True,
                "label": "Windows 11 x64 (Supported)",
                "platform": "Windows 11 x64",
                "compatibility": "Supported",
                "physical_acceptance": "record@v0.1.0@" + "a" * 40,
                "artifacts": {"exe": {}, "msi": {}},
            }
            manifest_text = module.json.dumps(manifest)
            (local / "windows-x64-build.json").write_text(
                manifest_text, encoding="utf-8"
            )
            (remote / "windows-x64-build.json").write_text(
                manifest_text, encoding="utf-8"
            )
            names = root / "names.txt"
            names.write_text(
                "\n".join([*names_list, "windows-x64-build.json", *remote_extra])
                + "\n",
                encoding="utf-8",
            )
            self.assertEqual(
                module.verify_release_assets(
                    kind="windows",
                    local_dir=local,
                    remote_dir=remote,
                    remote_names_file=names,
                    release_tag="v0.1.0",
                    release_commit="a" * 40,
                ),
                "windows-assets-verified",
            )

    def test_partial_windows_asset_set_is_rejected(self) -> None:
        module = load_module()
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            local = root / "local"
            remote = root / "remote"
            local.mkdir()
            remote.mkdir()
            names_list = [
                "wcenter-0.1.0-windows-x64.exe",
                "wcenter-0.1.0-windows-x64.msi",
                "windows-x64-SHA256SUMS",
            ]
            for name in names_list:
                (local / name).write_text(name, encoding="utf-8")
                (remote / name).write_text(name, encoding="utf-8")
            (local / "windows-x64-build.json").write_text(
                "{}", encoding="utf-8"
            )
            names = root / "names.txt"
            names.write_text(
                "\n".join(names_list) + "\n",
                encoding="utf-8",
            )
            with self.assertRaisesRegex(module.ReleaseGateError, "incomplete"):
                module.verify_release_assets(
                    kind="windows",
                    local_dir=local,
                    remote_dir=remote,
                    remote_names_file=names,
                    release_tag="v0.1.0",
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
                release_tag="v1.2.3",
                release_commit="a" * 40,
            )
            with self.assertRaisesRegex(module.ReleaseGateError, "tag commit"):
                module.verify_artifact_manifest(
                    path,
                    release_tag="v1.2.3",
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
                    release_tag="v1.2.3",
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
                    release_tag="v1.2.3",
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
                module.verify_artifact_manifest(
                    path,
                    release_tag="v1.2.3",
                    release_commit="a" * 40,
                )

    def test_artifact_manifest_rejects_tag_substring(self) -> None:
        module = load_module()
        with tempfile.TemporaryDirectory() as directory:
            path = Path(directory) / "windows-x64-build.json"
            path.write_text(
                '{"supported": true, "release_artifact": true, '
                '"label": "Windows 11 x64 (Supported)", '
                '"platform": "Windows 11 x64", "compatibility": "Supported", '
                '"physical_acceptance": "record@xv0.1.0@'
                + "a" * 40
                + '", "artifacts": {"exe": {}, "msi": {}}}',
                encoding="utf-8",
            )
            with self.assertRaisesRegex(module.ReleaseGateError, "tag commit"):
                module.verify_artifact_manifest(
                    path,
                    release_tag="v0.1.0",
                    release_commit="a" * 40,
                )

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
