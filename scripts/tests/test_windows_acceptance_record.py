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
    checks = "\n".join(
        f"  - id: {check_id}\n"
        '    result: "[passed]"\n'
        f"    evidence: evidence-{check_id}"
        for check_id in load_module().REQUIRED_CHECK_IDS
    )
    return (
        "status: passed\n"
        "platform: Windows 11 x64\n"
        f"release_sha: {'a' * 40}\n"
        "tested_at: 2026-12-15T00:00:00Z\n"
        "tester: Tester\n"
        "windows:\n"
        "  edition: Windows 11 Pro\n"
        "  build: 26100\n"
        "  architecture: x64\n"
        "  physical_hardware: documented laptop\n"
        "artifact:\n"
        "  version: 0.1.0\n"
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
        "    evidence: linux-x11-acceptance.log\n"
        f"    sha256: \"{'2' * 64}\"\n"
        "notes: []\n"
    )


class AcceptanceRecordTest(unittest.TestCase):
    def record_arguments(self):
        return {
            "release_sha": "a" * 40,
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
                release_sha="a" * 40,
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
                            f"evidence-{check_id}",
                            "",
                        ),
                        encoding="utf-8",
                    )
                    with self.assertRaisesRegex(module.RecordError, "evidence"):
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
                f"    evidence: evidence-{missing}\n",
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
                complete_record().replace("evidence-application-classic-win32", "TODO"),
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
                    "evidence: linux-x11-acceptance.log",
                    "evidence: TBD",
                ),
                encoding="utf-8",
            )
            with self.assertRaisesRegex(module.RecordError, "placeholder"):
                module.validate_record(path, **self.record_arguments())

    def test_wrong_version_hashes_and_release_sha_are_rejected(self) -> None:
        module = load_module()
        cases = (
            ("version", "0.2.0", "a" * 40, "0" * 64, "1" * 64),
            ("exe_sha256", "0.1.0", "a" * 40, "3" * 64, "1" * 64),
            ("msi_sha256", "0.1.0", "a" * 40, "0" * 64, "3" * 64),
            ("release_sha", "0.1.0", "b" * 40, "0" * 64, "1" * 64),
        )
        with tempfile.TemporaryDirectory() as directory:
            path = Path(directory) / "record.yaml"
            path.write_text(complete_record(), encoding="utf-8")
            for label, version, release_sha, exe_hash, msi_hash in cases:
                with self.subTest(label=label):
                    with self.assertRaisesRegex(module.RecordError, label):
                        module.validate_record(
                            path,
                            release_sha=release_sha,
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

    def test_release_sha_format_is_required(self) -> None:
        module = load_module()
        with tempfile.TemporaryDirectory() as directory:
            path = Path(directory) / "record.yaml"
            path.write_text(complete_record(), encoding="utf-8")
            with self.assertRaisesRegex(module.RecordError, "release_sha"):
                module.validate_record(
                    path,
                    release_sha="short",
                    version="0.1.0",
                    exe_sha256="0" * 64,
                    msi_sha256="1" * 64,
                )


if __name__ == "__main__":
    unittest.main()
