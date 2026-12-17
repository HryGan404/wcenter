from __future__ import annotations

import importlib.util
import re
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
    checks = "\n".join(
        f"  - id: {check_id}\n"
        '    result: "[passed]"\n'
        f"    evidence: https://evidence.invalid/{check_id}.md\n"
        f"    command: wcenter-acceptance {check_id}\n"
        "    output_summary: observed pass\n"
        + (
            "    geometry:\n"
            "      original: {x: 10, y: 20, width: 800, height: 600}\n"
            "      target: {x: 560, y: 240, width: 800, height: 600}\n"
            "      display: DISPLAY1\n"
            "      work_area: {x: 0, y: 0, width: 1920, height: 1080}\n"
            "      scale_percent: 150\n"
            if check_id == "geometry-two-pixel-and-state"
            else ""
        )
        for check_id in load_module().REQUIRED_CHECK_IDS
    )
    return (
        "status: passed\n"
        "release_tag: v0.1.0\n"
        "platform: Windows 11 x64\n"
        f"release_commit: {'a' * 40}\n"
        "tested_at: 2026-12-15T00:00:00Z\n"
        "tester: Tester\n"
        "windows:\n"
        "  edition: Windows 11 Pro\n"
        "  build: 26100\n"
        "  architecture: x64\n"
        "  physical_hardware: documented laptop\n"
        "artifact:\n"
        "  version: 0.1.0\n"
        "  manifest: windows-x64-SHA256SUMS\n"
        f"  exe_sha256: \"{'0' * 64}\"\n"
        f"  msi_sha256: \"{'1' * 64}\"\n"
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
    )


class AcceptanceRecordTest(unittest.TestCase):
    def record_arguments(self):
        return {
            "release_tag": "v0.1.0",
            "release_commit": "a" * 40,
            "version": "0.1.0",
            "exe_sha256": "0" * 64,
            "msi_sha256": "1" * 64,
        }

    def test_unperformed_template_cannot_open_the_gate(self) -> None:
        module = load_module()
        with self.assertRaisesRegex(
            module.RecordError, "not marked passed|placeholder|YAML"
        ):
            module.validate_record(
                ROOT / "docs/windows-11-physical-acceptance.md",
                **self.record_arguments(),
            )

    def test_template_is_explicitly_not_performed(self) -> None:
        text = (ROOT / "docs/windows-11-physical-acceptance.md").read_text(
            encoding="utf-8"
        )
        self.assertIn("Status: **not performed**", text)
        self.assertIn("status: not-performed", text)
        self.assertIn("  - id: application-classic-win32\n", text)
        self.assertIn("linux_regression:\n  - id: linux-x11-acceptance\n", text)
        self.assertNotIn("linux_regression: []", text)
        self.assertIn("refs/tags/<tag>^{commit}", text)
        self.assertIn("release_tag: v1.2.3", text)
        self.assertIn("release_commit: null", text)
        self.assertEqual(text.count("command: null"), 36)
        self.assertEqual(text.count("output_summary: null"), 36)
        self.assertEqual(text.count("evidence: null"), 36)
        self.assertIn("original: {x: null, y: null, width: null, height: null}", text)
        self.assertEqual(text.count("```yaml"), 1)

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
            with self.assertRaisesRegex(
                module.RecordError, "null|completed|hash|placeholder|YAML"
            ):
                module.validate_record(path, **self.record_arguments())

    def test_markdown_fenced_record_uses_only_yaml_block(self) -> None:
        module = load_module()
        with tempfile.TemporaryDirectory() as directory:
            path = Path(directory) / "record.md"
            path.write_text(
                "# Acceptance\n\n"
                "Intro text that is not YAML.\n\n"
                "```yaml\n"
                + complete_record()
                + "```\n\n## Appendix\n\nNot part of the record.\n",
                encoding="utf-8",
            )
            module.validate_record(path, **self.record_arguments())

    def test_markdown_record_requires_exactly_one_yaml_fence(self) -> None:
        module = load_module()
        with tempfile.TemporaryDirectory() as directory:
            path = Path(directory) / "record.md"
            path.write_text(
                "# Acceptance\n\n" + complete_record(),
                encoding="utf-8",
            )
            with self.assertRaisesRegex(module.RecordError, "exactly one"):
                module.validate_record(path, **self.record_arguments())

            path.write_text(
                "```yaml\n"
                + complete_record()
                + "```\n```yaml\n"
                + complete_record()
                + "```\n",
                encoding="utf-8",
            )
            with self.assertRaisesRegex(module.RecordError, "exactly one"):
                module.validate_record(path, **self.record_arguments())

    def test_complete_passed_record_is_accepted(self) -> None:
        module = load_module()
        with tempfile.TemporaryDirectory() as directory:
            path = Path(directory) / "record.yaml"
            path.write_text(complete_record(), encoding="utf-8")
            module.validate_record(
                path,
                **self.record_arguments(),
            )

    def test_schema_matches_runtime_check_ids(self) -> None:
        module = load_module()
        text = (ROOT / "docs/windows-11-physical-acceptance.md").read_text(
            encoding="utf-8"
        )
        start = text.index("```yaml\n") + len("```yaml\n")
        end = text.index("```", start)
        document = module.yaml.load(text[start:end], Loader=module.UniqueKeyLoader)
        ids = [check["id"] for check in document["results"]]
        self.assertEqual(ids, list(module.REQUIRED_CHECK_IDS))

    def test_complete_record_has_no_template_placeholders(self) -> None:
        module = load_module()
        with tempfile.TemporaryDirectory() as directory:
            path = Path(directory) / "record.yaml"
            path.write_text(complete_record(), encoding="utf-8")
            self.assertIsNone(module.PLACEHOLDER.search(path.read_text(encoding="utf-8")))

    def test_notes_may_describe_a_resolved_failure_without_blocking(self) -> None:
        module = load_module()
        with tempfile.TemporaryDirectory() as directory:
            path = Path(directory) / "record.yaml"
            path.write_text(
                complete_record().replace(
                    "notes: []",
                    "notes:\n  - an earlier failed attempt was retested and passed",
                ),
                encoding="utf-8",
            )
            module.validate_record(path, **self.record_arguments())

    def test_notes_field_cannot_hide_missing_matrix_data(self) -> None:
        module = load_module()
        with tempfile.TemporaryDirectory() as directory:
            path = Path(directory) / "record.yaml"
            path.write_text(
                complete_record().replace(
                    "notes: []",
                    "notes:\n  - TODO later\nresults: []",
                ),
                encoding="utf-8",
            )
            with self.assertRaisesRegex(module.RecordError, "YAML|results|missing checks"):
                module.validate_record(path, **self.record_arguments())

    def test_duplicate_top_level_keys_are_rejected(self) -> None:
        module = load_module()
        with tempfile.TemporaryDirectory() as directory:
            path = Path(directory) / "record.yaml"
            path.write_text(
                complete_record() + "status: passed\n",
                encoding="utf-8",
            )
            with self.assertRaisesRegex(module.RecordError, "duplicate"):
                module.validate_record(path, **self.record_arguments())

    def test_passed_record_with_null_results_is_rejected(self) -> None:
        module = load_module()
        with tempfile.TemporaryDirectory() as directory:
            path = Path(directory) / "record.yaml"
            path.write_text(
                complete_record().replace("notes: []", "notes: null"),
                encoding="utf-8",
            )
            with self.assertRaisesRegex(module.RecordError, "null"):
                module.validate_record(
                    path,
                    **self.record_arguments(),
                )

    def test_passed_record_with_empty_identity_is_rejected(self) -> None:
        module = load_module()
        with tempfile.TemporaryDirectory() as directory:
            path = Path(directory) / "record.yaml"
            path.write_text(
                complete_record().replace("tester: Tester", "tester:"),
                encoding="utf-8",
            )
            with self.assertRaisesRegex(module.RecordError, "tester"):
                module.validate_record(
                    path,
                    **self.record_arguments(),
                )

    def test_passed_record_with_invalid_artifact_hash_is_rejected(self) -> None:
        module = load_module()
        with tempfile.TemporaryDirectory() as directory:
            path = Path(directory) / "record.yaml"
            path.write_text(
                complete_record().replace("0" * 64, "not-a-hash"),
                encoding="utf-8",
            )
            with self.assertRaisesRegex(module.RecordError, "hash|does not match"):
                module.validate_record(
                    path,
                    **self.record_arguments(),
                )

    def test_uppercase_record_hashes_match_lowercase_digests(self) -> None:
        module = load_module()
        with tempfile.TemporaryDirectory() as directory:
            path = Path(directory) / "record.yaml"
            path.write_text(
                complete_record()
                .replace("0" * 64, "A" * 64)
                .replace("1" * 64, "B" * 64),
                encoding="utf-8",
            )
            module.validate_record(
                path,
                release_tag="v0.1.0",
                release_commit="a" * 40,
                version="0.1.0",
                exe_sha256="a" * 64,
                msi_sha256="b" * 64,
            )

    def test_every_required_check_must_have_nonempty_evidence(self) -> None:
        module = load_module()
        with tempfile.TemporaryDirectory() as directory:
            path = Path(directory) / "record.yaml"
            for check_id in module.REQUIRED_CHECK_IDS:
                with self.subTest(check_id=check_id):
                    path.write_text(
                        complete_record().replace(
                            f"https://evidence.invalid/{check_id}.md",
                            "",
                        ),
                        encoding="utf-8",
                    )
                    with self.assertRaisesRegex(module.RecordError, "evidence"):
                        module.validate_record(path, **self.record_arguments())

    def test_evidence_requires_reference_command_and_summary(self) -> None:
        module = load_module()
        with tempfile.TemporaryDirectory() as directory:
            path = Path(directory) / "record.yaml"
            for line, label in (
                (
                    f"    evidence: https://evidence.invalid/{module.REQUIRED_CHECK_IDS[0]}.md\n",
                    "evidence|reference",
                ),
                (
                    "    command: wcenter-acceptance application-classic-win32\n",
                    "command",
                ),
                ("    output_summary: observed pass\n", "output_summary"),
            ):
                with self.subTest(field=label):
                    path.write_text(
                        complete_record().replace(line, "", 1),
                        encoding="utf-8",
                    )
                    with self.assertRaisesRegex(module.RecordError, label):
                        module.validate_record(path, **self.record_arguments())

    def test_relative_evidence_reference_must_exist(self) -> None:
        module = load_module()
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            path = root / "record.yaml"
            path.write_text(
                complete_record().replace(
                    "evidence: https://evidence.invalid/application-classic-win32.md",
                    "evidence: docs/evidence/application-classic-win32.md",
                ),
                encoding="utf-8",
            )
            with self.assertRaisesRegex(module.RecordError, "does not exist"):
                module.validate_record(
                    path,
                    **{
                        **self.record_arguments(),
                        "evidence_root": root,
                    },
                )

    def test_relative_evidence_reference_can_come_from_evidence_root(self) -> None:
        module = load_module()
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            evidence = root / "docs/evidence/eligibility-maximized.md"
            evidence.parent.mkdir(parents=True)
            evidence.write_text("observed\n", encoding="utf-8")
            path = root / "record.yaml"
            text = complete_record()
            text = text.replace(
                "https://evidence.invalid/eligibility-maximized.md",
                "docs/evidence/eligibility-maximized.md",
            )
            path.write_text(
                text,
                encoding="utf-8",
            )
            module.validate_record(
                path,
                **{
                    **self.record_arguments(),
                    "evidence_root": root,
                },
            )

    def test_relative_evidence_root_rejects_parent_escape(self) -> None:
        module = load_module()
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            outside = root.parent / "outside-evidence.md"
            outside.write_text("outside\n", encoding="utf-8")
            path = root / "record.yaml"
            path.write_text(
                complete_record().replace(
                    "https://evidence.invalid/eligibility-maximized.md",
                    "../outside-evidence.md",
                ),
                encoding="utf-8",
            )
            with self.assertRaisesRegex(module.RecordError, "does not exist"):
                module.validate_record(
                    path,
                    **{
                        **self.record_arguments(),
                        "evidence_root": root,
                    },
                )

    def test_key_checks_require_artifact_uris(self) -> None:
        module = load_module()
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            check_id = "application-classic-win32"
            relative = root / f"docs/evidence/{check_id}.md"
            relative.parent.mkdir(parents=True)
            relative.write_text("observed\n", encoding="utf-8")
            path = root / "record.yaml"
            path.write_text(
                complete_record().replace(
                    f"https://evidence.invalid/{check_id}.md",
                    f"docs/evidence/{check_id}.md",
                ),
                encoding="utf-8",
            )
            with self.assertRaisesRegex(module.RecordError, "artifact URI"):
                module.validate_record(
                    path,
                    **{
                        **self.record_arguments(),
                        "evidence_root": root,
                    },
                )

    def test_linux_evidence_must_be_a_uri_or_relative_file(self) -> None:
        module = load_module()
        with tempfile.TemporaryDirectory() as directory:
            path = Path(directory) / "record.yaml"
            path.write_text(
                complete_record().replace(
                    "https://evidence.invalid/linux-x11-acceptance.log",
                    "file:///tmp/linux-x11-acceptance.log",
                ),
                encoding="utf-8",
            )
            with self.assertRaisesRegex(module.RecordError, "unresolvable"):
                module.validate_record(path, **self.record_arguments())

    def test_linux_evidence_hash_must_be_nonempty_and_structured(self) -> None:
        module = load_module()
        with tempfile.TemporaryDirectory() as directory:
            path = Path(directory) / "record.yaml"
            path.write_text(
                complete_record().replace(
                    f"    sha256: \"{'2' * 64}\"",
                    "    sha256: \"TODO\"",
                ),
                encoding="utf-8",
            )
            with self.assertRaisesRegex(module.RecordError, "placeholder|hash"):
                module.validate_record(path, **self.record_arguments())

    def test_geometry_check_requires_structured_observations(self) -> None:
        module = load_module()
        with tempfile.TemporaryDirectory() as directory:
            path = Path(directory) / "record.yaml"
            for field in ("original", "target", "display", "work_area", "scale_percent"):
                with self.subTest(field=field):
                    text = complete_record()
                    text = "\n".join(
                        line
                        for line in text.splitlines()
                        if not (
                            field == "original"
                            and "original:" in line
                            or field == "target"
                            and "target:" in line
                            or field == "display"
                            and "display:" in line
                            or field == "work_area"
                            and "work_area:" in line
                            or field == "scale_percent"
                            and "scale_percent:" in line
                        )
                    )
                    path.write_text(text + "\n", encoding="utf-8")
                    with self.assertRaisesRegex(module.RecordError, f"geometry.*{field}"):
                        module.validate_record(path, **self.record_arguments())

    def test_geometry_check_requires_command_and_output_summary(self) -> None:
        module = load_module()
        with tempfile.TemporaryDirectory() as directory:
            path = Path(directory) / "record.yaml"
            text = complete_record()
            text = text.replace(
                "    command: wcenter-acceptance geometry-two-pixel-and-state\n",
                "",
            )
            path.write_text(text, encoding="utf-8")
            with self.assertRaisesRegex(module.RecordError, "command"):
                module.validate_record(path, **self.record_arguments())

    def test_geometry_values_must_be_numeric_and_fit_center(self) -> None:
        module = load_module()
        with tempfile.TemporaryDirectory() as directory:
            path = Path(directory) / "record.yaml"
            for old, new, label in (
                (
                    "original: {x: 10, y: 20, width: 800, height: 600}",
                    "original: {x: left, y: 20, width: 800, height: 600}",
                    "geometry.original",
                ),
                (
                    "target: {x: 560, y: 240, width: 800, height: 600}",
                    "target: {x: 0, y: 0, width: 800, height: 600}",
                    "2 px",
                ),
                (
                    "target: {x: 560, y: 240, width: 800, height: 600}",
                    "target: {x: 560, y: 240, width: 801, height: 600}",
                    "resized",
                ),
                (
                    "original: {x: 10, y: 20, width: 800, height: 600}",
                    "original: {x: 10, y: 20, width: 0, height: 600}",
                    "original size",
                ),
            ):
                with self.subTest(label=label):
                    path.write_text(
                        complete_record().replace(old, new),
                        encoding="utf-8",
                    )
                    with self.assertRaisesRegex(module.RecordError, label):
                        module.validate_record(path, **self.record_arguments())

    def test_geometry_original_center_is_not_used_instead_of_target(self) -> None:
        module = load_module()
        with tempfile.TemporaryDirectory() as directory:
            path = Path(directory) / "record.yaml"
            path.write_text(
                complete_record().replace(
                    "target: {x: 560, y: 240, width: 800, height: 600}",
                    "target: {x: 0, y: 0, width: 800, height: 600}",
                ),
                encoding="utf-8",
            )
            with self.assertRaisesRegex(module.RecordError, "2 px"):
                module.validate_record(path, **self.record_arguments())

    def test_geometry_scale_percent_must_be_numeric(self) -> None:
        module = load_module()
        with tempfile.TemporaryDirectory() as directory:
            path = Path(directory) / "record.yaml"
            path.write_text(
                complete_record().replace(
                    "scale_percent: 150",
                    "scale_percent: mixed",
                ),
                encoding="utf-8",
            )
            with self.assertRaisesRegex(module.RecordError, "scale_percent"):
                module.validate_record(path, **self.record_arguments())

    def test_geometry_scale_percent_must_be_positive(self) -> None:
        module = load_module()
        with tempfile.TemporaryDirectory() as directory:
            path = Path(directory) / "record.yaml"
            path.write_text(
                complete_record().replace(
                    "scale_percent: 150",
                    "scale_percent: 0",
                ),
                encoding="utf-8",
            )
            with self.assertRaisesRegex(module.RecordError, "scale_percent"):
                module.validate_record(path, **self.record_arguments())

    def test_geometry_display_identity_is_bounded(self) -> None:
        module = load_module()
        with tempfile.TemporaryDirectory() as directory:
            path = Path(directory) / "record.yaml"
            path.write_text(
                complete_record().replace(
                    "display: DISPLAY1",
                    "display: " + "x" * 129,
                ),
                encoding="utf-8",
            )
            with self.assertRaisesRegex(module.RecordError, "display.*long"):
                module.validate_record(path, **self.record_arguments())

    def test_geometry_display_identity_cannot_hide_injection(self) -> None:
        module = load_module()
        with tempfile.TemporaryDirectory() as directory:
            path = Path(directory) / "record.yaml"
            path.write_text(
                complete_record().replace(
                    "display: DISPLAY1",
                    'display: "DISPLAY1\\n## Injected"',
                ),
                encoding="utf-8",
            )
            with self.assertRaisesRegex(module.RecordError, "display"):
                module.validate_record(path, **self.record_arguments())

    def test_geometry_center_uses_doubled_coordinates(self) -> None:
        module = load_module()
        with tempfile.TemporaryDirectory() as directory:
            path = Path(directory) / "record.yaml"
            path.write_text(
                complete_record().replace(
                    "target: {x: 560, y: 240, width: 800, height: 600}",
                    "target: {x: 561, y: 240, width: 800, height: 600}",
                ),
                encoding="utf-8",
            )
            module.validate_record(path, **self.record_arguments())

    def test_negative_coordinates_are_valid_geometry(self) -> None:
        module = load_module()
        with tempfile.TemporaryDirectory() as directory:
            path = Path(directory) / "record.yaml"
            path.write_text(
                complete_record()
                .replace(
                    "original: {x: 10, y: 20, width: 800, height: 600}",
                    "original: {x: -1000, y: 20, width: 800, height: 600}",
                )
                .replace(
                    "target: {x: 560, y: 240, width: 800, height: 600}",
                    "target: {x: -1040, y: 240, width: 800, height: 600}",
                )
                .replace(
                    "work_area: {x: 0, y: 0, width: 1920, height: 1080}",
                    "work_area: {x: -1600, y: 0, width: 1920, height: 1080}",
                ),
                encoding="utf-8",
            )
            module.validate_record(path, **self.record_arguments())

    def test_linux_regression_requires_a_matrix_id_and_hash(self) -> None:
        module = load_module()
        with tempfile.TemporaryDirectory() as directory:
            path = Path(directory) / "record.yaml"
            path.write_text(
                complete_record().replace(
                    "  - id: linux-x11-acceptance\n",
                    "",
                ),
                encoding="utf-8",
            )
            with self.assertRaisesRegex(
                module.RecordError, "Linux regression|linux_regression"
            ):
                module.validate_record(path, **self.record_arguments())

            path.write_text(
                complete_record().replace(
                    f"    sha256: \"{'2' * 64}\"",
                    '    sha256: "not-a-hash"',
                ),
                encoding="utf-8",
            )
            with self.assertRaisesRegex(module.RecordError, "hash"):
                module.validate_record(path, **self.record_arguments())

    def test_linux_regression_id_must_be_known(self) -> None:
        module = load_module()
        with tempfile.TemporaryDirectory() as directory:
            path = Path(directory) / "record.yaml"
            path.write_text(
                complete_record().replace(
                    "linux-x11-acceptance",
                    "not-the-linux-regression",
                ),
                encoding="utf-8",
            )
            with self.assertRaisesRegex(module.RecordError, "Linux regression"):
                module.validate_record(path, **self.record_arguments())

    def test_empty_matrix_is_rejected(self) -> None:
        module = load_module()
        with tempfile.TemporaryDirectory() as directory:
            path = Path(directory) / "record.yaml"
            path.write_text(
                complete_record().split("results:\n", 1)[0] + "results: []\n",
                encoding="utf-8",
            )
            with self.assertRaisesRegex(module.RecordError, "results|missing checks"):
                module.validate_record(path, **self.record_arguments())

    def test_incomplete_matrix_is_rejected(self) -> None:
        module = load_module()
        with tempfile.TemporaryDirectory() as directory:
            path = Path(directory) / "record.yaml"
            text = complete_record()
            missing = module.REQUIRED_CHECK_IDS[0]
            text = text.replace(
                f"  - id: {missing}\n"
                '    result: "[passed]"\n'
                f"    evidence: https://evidence.invalid/{missing}.md\n"
                f"    command: wcenter-acceptance {missing}\n"
                "    output_summary: observed pass\n",
                "",
            )
            path.write_text(text, encoding="utf-8")
            with self.assertRaisesRegex(module.RecordError, "missing"):
                module.validate_record(
                    path,
                    **self.record_arguments(),
                )

    def test_failed_or_placeholder_check_is_rejected(self) -> None:
        module = load_module()
        with tempfile.TemporaryDirectory() as directory:
            path = Path(directory) / "record.yaml"
            path.write_text(
                complete_record().replace(
                    'result: "[passed]"',
                    'result: "[failed]"',
                    1,
                ),
                encoding="utf-8",
            )
            with self.assertRaisesRegex(module.RecordError, "passed|placeholder"):
                module.validate_record(
                    path,
                    **self.record_arguments(),
                )

            path.write_text(
                complete_record().replace(
                    "https://evidence.invalid/application-classic-win32.md",
                    "TODO",
                ),
                encoding="utf-8",
            )
            with self.assertRaisesRegex(module.RecordError, "placeholder"):
                module.validate_record(
                    path,
                    **self.record_arguments(),
                )

    def test_zero_displays_are_rejected(self) -> None:
        module = load_module()
        with tempfile.TemporaryDirectory() as directory:
            path = Path(directory) / "record.yaml"
            path.write_text(
                complete_record().replace("  count: 2", "  count: 0"),
                encoding="utf-8",
            )
            with self.assertRaisesRegex(module.RecordError, "count"):
                module.validate_record(
                    path,
                    **self.record_arguments(),
                )

    def test_record_size_budget_is_bounded(self) -> None:
        module = load_module()
        with tempfile.TemporaryDirectory() as directory:
            path = Path(directory) / "record.yaml"
            path.write_text(
                complete_record() + "\n" + "x" * 200_000,
                encoding="utf-8",
            )
            with self.assertRaisesRegex(module.RecordError, "too large"):
                module.validate_record(path, **self.record_arguments())

    def test_unresolved_merge_markers_are_rejected(self) -> None:
        module = load_module()
        with tempfile.TemporaryDirectory() as directory:
            path = Path(directory) / "record.yaml"
            path.write_text(
                complete_record().replace(
                    "tester: Tester", "<<<<<<< HEAD\ntester: Tester\n=======\n"
                ),
                encoding="utf-8",
            )
            with self.assertRaisesRegex(module.RecordError, "merge markers"):
                module.validate_record(path, **self.record_arguments())

    def test_duplicate_matrix_ids_are_rejected(self) -> None:
        module = load_module()
        with tempfile.TemporaryDirectory() as directory:
            path = Path(directory) / "record.yaml"
            first = module.REQUIRED_CHECK_IDS[0]
            path.write_text(
                complete_record().replace(
                    f"  - id: {module.REQUIRED_CHECK_IDS[1]}",
                    f"  - id: {first}",
                    1,
                ),
                encoding="utf-8",
            )
            with self.assertRaisesRegex(module.RecordError, "duplicates"):
                module.validate_record(path, **self.record_arguments())

    def test_linux_regression_failure_and_placeholder_are_rejected(self) -> None:
        module = load_module()
        with tempfile.TemporaryDirectory() as directory:
            path = Path(directory) / "record.yaml"
            path.write_text(
                complete_record().replace('result: "[passed]"', 'result: "[failed]"'),
                encoding="utf-8",
            )
            with self.assertRaisesRegex(
                module.RecordError, "passed|failed|placeholder"
            ):
                module.validate_record(path, **self.record_arguments())

            path.write_text(
                complete_record().replace(
                    "https://evidence.invalid/linux-x11-acceptance.log",
                    "TBD",
                ),
                encoding="utf-8",
            )
            with self.assertRaisesRegex(module.RecordError, "placeholder"):
                module.validate_record(path, **self.record_arguments())

    def test_wrong_version_hashes_and_release_commit_are_rejected(self) -> None:
        module = load_module()
        cases = (
            ("version", "0.2.0", "a" * 40, "0" * 64, "1" * 64),
            ("exe_sha256", "0.1.0", "a" * 40, "3" * 64, "1" * 64),
            ("msi_sha256", "0.1.0", "a" * 40, "0" * 64, "3" * 64),
            ("release_commit", "0.1.0", "b" * 40, "0" * 64, "1" * 64),
        )
        with tempfile.TemporaryDirectory() as directory:
            path = Path(directory) / "record.yaml"
            path.write_text(complete_record(), encoding="utf-8")
            for label, version, release_commit, exe_hash, msi_hash in cases:
                with self.subTest(label=label):
                    with self.assertRaisesRegex(module.RecordError, label):
                        module.validate_record(
                            path,
                            release_tag="v0.1.0",
                            release_commit=release_commit,
                            version=version,
                            exe_sha256=exe_hash,
                            msi_sha256=msi_hash,
                        )

    def test_test_time_platform_and_build_identity_are_required(self) -> None:
        module = load_module()
        with tempfile.TemporaryDirectory() as directory:
            path = Path(directory) / "record.yaml"
            for field, replacement, label in (
                ("tested_at", "tested_at: 2026-12-15", "tested_at"),
                ("platform", "platform: Windows 10 x64", "platform"),
                ("build", "  build:", "build"),
            ):
                with self.subTest(field=field):
                    text = complete_record()
                    if field == "tested_at":
                        text = text.replace(
                            "tested_at: 2026-12-15T00:00:00Z", replacement
                        )
                    elif field == "platform":
                        text = text.replace(
                            "platform: Windows 11 x64", replacement
                        )
                    else:
                        text = text.replace("  build: 26100", replacement)
                    path.write_text(text, encoding="utf-8")
                    with self.assertRaisesRegex(module.RecordError, label):
                        module.validate_record(path, **self.record_arguments())

    def test_missing_platform_build_fields_are_rejected(self) -> None:
        module = load_module()
        with tempfile.TemporaryDirectory() as directory:
            path = Path(directory) / "record.yaml"
            for line, label in (
                ("platform: Windows 11 x64\n", "platform"),
                ("  build: 26100\n", "build"),
                ("tested_at: 2026-12-15T00:00:00Z\n", "tested_at"),
            ):
                with self.subTest(field=label):
                    path.write_text(
                        complete_record().replace(line, ""),
                        encoding="utf-8",
                    )
                    with self.assertRaisesRegex(module.RecordError, label):
                        module.validate_record(path, **self.record_arguments())

    def test_release_commit_format_is_required(self) -> None:
        module = load_module()
        with tempfile.TemporaryDirectory() as directory:
            path = Path(directory) / "record.yaml"
            path.write_text(complete_record(), encoding="utf-8")
            with self.assertRaisesRegex(module.RecordError, "release_commit"):
                module.validate_record(
                    path,
                    release_tag="v0.1.0",
                    release_commit="short",
                    version="0.1.0",
                    exe_sha256="0" * 64,
                    msi_sha256="1" * 64,
                )


if __name__ == "__main__":
    unittest.main()
