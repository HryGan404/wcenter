#!/usr/bin/env python3
"""Validate a physical Windows acceptance record before opening the release gate."""

from __future__ import annotations

import argparse
import re
from pathlib import Path

try:
    import yaml
except ImportError as error:
    raise SystemExit("PyYAML is required to validate the Windows acceptance record") from error


class RecordError(RuntimeError):
    pass


class UniqueKeyLoader(yaml.BaseLoader):
    pass


def _construct_unique_mapping(loader, node, deep=False):
    mapping = {}
    for key_node, value_node in node.value:
        key = loader.construct_object(key_node, deep=deep)
        if key in mapping:
            raise RecordError(f"acceptance record duplicates key {key}")
        mapping[key] = loader.construct_object(value_node, deep=deep)
    return mapping


UniqueKeyLoader.add_constructor(
    yaml.resolver.BaseResolver.DEFAULT_MAPPING_TAG,
    _construct_unique_mapping,
)


REQUIRED_CHECK_IDS = (
    "application-classic-win32",
    "application-explorer",
    "application-modern-uwp-winui",
    "application-terminal",
    "application-browser",
    "application-electron",
    "eligibility-maximized",
    "eligibility-fullscreen",
    "eligibility-minimized-hidden",
    "eligibility-dwm-cloaked",
    "eligibility-dialog-shell",
    "eligibility-owned-tool-noactivate",
    "eligibility-elevated",
    "eligibility-wcenter-self",
    "eligibility-snap",
    "trigger-single-no-repeat",
    "trigger-caps-num",
    "trigger-conflict",
    "trigger-pause",
    "display-single",
    "display-multiple-negative",
    "display-mixed-dpi-taskbar",
    "display-oversized-spanning",
    "geometry-two-pixel-and-state",
    "responsive-window",
    "explorer-restart",
    "cli-single-instance",
    "autostart-portable-msi",
    "autostart-managed-refusal-repair",
    "agent-login-startup",
    "tray-fallback-degradation",
    "diagnostics-rotation-privacy",
    "installation-portable-msi-terminal-explorer",
    "installation-running-daemon",
    "unsigned-smartscreen",
)

HASH = re.compile(r"(?i)^[0-9a-f]{64}$")
LINUX_REGRESSION_ID = "linux-x11-acceptance"
MAX_RECORD_BYTES = 128 * 1024
PLACEHOLDER = re.compile(
    r"(?i)\b(?:todo|tbd|placeholder|not[ -]?performed|"
    r"not[ -]?verified|pending|incomplete|failed)\b"
)
REQUIRED_CHECK_ARTIFACTS = {
    "application-classic-win32",
    "application-explorer",
    "application-modern-uwp-winui",
    "application-terminal",
    "application-browser",
    "application-electron",
    "geometry-two-pixel-and-state",
    "unsigned-smartscreen",
}
YAML_FENCE = re.compile(r"^ {0,3}`{3,}yaml[ \t]*$")
FENCE_CLOSE = re.compile(r"^ {0,3}`{3,}[ \t]*$")


def value(document: dict, dotted: str) -> object:
    current: object = document
    for part in dotted.split("."):
        if not isinstance(current, dict) or part not in current:
            raise RecordError(f"acceptance record is missing {dotted}")
        current = current[part]
    return current


def require_text(document: dict, dotted: str) -> str:
    current = value(document, dotted)
    if not isinstance(current, str) or not current.strip():
        raise RecordError(f"acceptance record has no completed {dotted}")
    if PLACEHOLDER.search(current):
        raise RecordError(f"acceptance record contains a placeholder in {dotted}")
    return current


def record_document(text: str, path: Path) -> dict:
    if path.suffix.lower() not in {".md", ".markdown"}:
        return yaml.load(text, Loader=UniqueKeyLoader)
    lines = text.splitlines(keepends=True)
    starts = [index for index, line in enumerate(lines) if YAML_FENCE.fullmatch(line.rstrip("\r\n"))]
    if len(starts) != 1:
        raise RecordError("acceptance Markdown must contain exactly one ```yaml fence")
    start = starts[0] + 1
    ends = [
        index
        for index in range(start, len(lines))
        if FENCE_CLOSE.fullmatch(lines[index].rstrip("\r\n"))
    ]
    if not ends:
        raise RecordError("acceptance Markdown YAML fence is not closed")
    end = ends[0]
    if any(YAML_FENCE.fullmatch(line.rstrip("\r\n")) for line in lines[end + 1 :]):
        raise RecordError("acceptance Markdown must contain exactly one YAML record")
    document = yaml.load("".join(lines[start:end]), Loader=UniqueKeyLoader)
    if not isinstance(document, dict):
        raise RecordError("acceptance record must be a YAML mapping")
    return document


def has_null(value: object) -> bool:
    if value is None:
        return True
    if isinstance(value, dict):
        return any(has_null(item) for item in value.values())
    if isinstance(value, list):
        return any(has_null(item) for item in value)
    return False


def scrub_notes(value: object) -> object:
    if isinstance(value, dict):
        return {
            key: scrub_notes(item) for key, item in value.items() if key != "notes"
        }
    if isinstance(value, list):
        return [scrub_notes(item) for item in value]
    return value


def validate_record(
    path: Path,
    *,
    release_tag: str,
    release_commit: str,
    version: str,
    exe_sha256: str,
    msi_sha256: str,
    evidence_root: Path | None = None,
) -> None:
    if path.stat().st_size > MAX_RECORD_BYTES:
        raise RecordError("acceptance record is too large")
    text = path.read_text(encoding="utf-8")
    if re.search(r"(?m)^(?:<<<<<<< |=======$|>>>>>>> )", text):
        raise RecordError("acceptance record contains unresolved merge markers")
    try:
        document = record_document(text, path)
    except RecordError:
        raise
    except yaml.YAMLError as error:
        raise RecordError(f"acceptance record is invalid YAML: {error}") from error
    if not isinstance(document, dict):
        raise RecordError("acceptance record must be a YAML mapping")
    if document.get("status") != "passed":
        raise RecordError("physical Windows acceptance record is not marked passed")
    if has_null(document.get("results")):
        raise RecordError("acceptance record contains an empty null field")
    notes = document.get("notes")
    if "notes" in document and (
        notes is None or (isinstance(notes, str) and notes in {"null", "~"})
    ):
        raise RecordError("acceptance record has a null notes field")
    normalized = yaml.safe_dump(scrub_notes(document), sort_keys=False)
    if PLACEHOLDER.search(normalized):
        raise RecordError("acceptance record contains a placeholder")
    expected = {
        "release_tag": release_tag,
        "release_commit": release_commit,
        "artifact.version": version,
        "artifact.manifest": "windows-x64-SHA256SUMS",
        "artifact.exe_sha256": exe_sha256.lower(),
        "artifact.msi_sha256": msi_sha256.lower(),
    }
    if not re.fullmatch(
        r"v(?:0|[1-9]\d*)\.(?:0|[1-9]\d*)\.(?:0|[1-9]\d*)"
        r"(?:-[0-9A-Za-z.-]+)?(?:\+[0-9A-Za-z.-]+)?",
        release_tag,
    ):
        raise RecordError("acceptance record release_tag must be v<semver>")
    if not re.fullmatch(r"[0-9a-f]{40}", release_commit):
        raise RecordError(
            "acceptance record release_commit must be a full lowercase SHA"
        )
    for dotted, expected_value in expected.items():
        actual = require_text(document, dotted)
        if dotted in {"artifact.exe_sha256", "artifact.msi_sha256"}:
            if not HASH.fullmatch(actual):
                raise RecordError(f"acceptance record {dotted} has an invalid hash")
            actual = actual.lower()
        if actual != expected_value:
            raise RecordError(
                f"acceptance record {dotted} does not match the release artifact"
            )

    for name in (
        "platform",
        "tested_at",
        "tester",
        "windows.edition",
        "windows.build",
        "windows.physical_hardware",
        "displays.arrangement",
        "displays.scale_factors",
        "displays.taskbar_configuration",
    ):
        require_text(document, name)
    if value(document, "windows.architecture") != "x64":
        raise RecordError("acceptance record architecture must be x64")
    if value(document, "platform") != "Windows 11 x64":
        raise RecordError("acceptance record platform must be Windows 11 x64")
    if not re.fullmatch(
        r"\d{4}-\d{2}-\d{2}T\d{2}:\d{2}:\d{2}Z",
        require_text(document, "tested_at"),
    ):
        raise RecordError(
            "acceptance record tested_at must be an RFC 3339 UTC timestamp"
        )
    try:
        count = int(value(document, "displays.count"))
    except (TypeError, ValueError) as error:
        raise RecordError("acceptance record displays.count must be positive") from error
    if count < 1:
        raise RecordError("acceptance record displays.count must be positive")

    results = value(document, "results")
    if not isinstance(results, list):
        raise RecordError("acceptance record results must be a non-empty list")
    observed: dict[str, dict] = {}
    for check in results:
        if not isinstance(check, dict):
            raise RecordError("acceptance record result entries must be mappings")
        check_id = check.get("id")
        if not isinstance(check_id, str) or not check_id:
            raise RecordError("acceptance record result has no check id")
        if check_id in observed:
            raise RecordError(f"acceptance record duplicates check {check_id}")
        observed[check_id] = check
    missing = set(REQUIRED_CHECK_IDS) - set(observed)
    extra = set(observed) - set(REQUIRED_CHECK_IDS)
    if missing:
        raise RecordError(f"acceptance record missing checks: {', '.join(sorted(missing))}")
    if extra:
        raise RecordError(f"acceptance record has unknown checks: {', '.join(sorted(extra))}")
    for check_id, check in observed.items():
        if check.get("result") != "[passed]":
            raise RecordError(f"acceptance record check {check_id} is not explicitly [passed]")
        validate_evidence(
            check,
            f"acceptance record check {check_id}",
            evidence_root,
        )
        if check_id in REQUIRED_CHECK_ARTIFACTS:
            reference = check.get("evidence")
            if not isinstance(reference, str) or not re.match(r"https?://", reference):
                raise RecordError(
                    f"acceptance record check {check_id} requires an artifact URI"
                )
        if check_id == "geometry-two-pixel-and-state":
            geometry = check.get("geometry")
            if not isinstance(geometry, dict):
                raise RecordError(
                    "acceptance record geometry check has no geometry observations"
                )
            for field in ("original", "target", "work_area"):
                rectangle = geometry.get(field)
                if not isinstance(rectangle, dict):
                    raise RecordError(
                        f"acceptance record geometry.{field} is missing"
                    )
                for component in ("x", "y", "width", "height"):
                    if component not in rectangle:
                        raise RecordError(
                            f"acceptance record geometry.{field}.{component} is missing"
                        )
                    try:
                        int(rectangle[component])
                    except (TypeError, ValueError) as error:
                        raise RecordError(
                            f"acceptance record geometry.{field}.{component} is not numeric"
                        ) from error
                if int(rectangle["width"]) <= 0 or int(rectangle["height"]) <= 0:
                    raise RecordError(
                        f"acceptance record geometry.{field} size must be positive"
                    )
            for field in ("display", "scale_percent"):
                if not isinstance(geometry.get(field), str) or not geometry[field].strip():
                    raise RecordError(
                        f"acceptance record geometry.{field} is missing"
                    )
            if not re.fullmatch(r"[0-9]+", geometry["scale_percent"]):
                raise RecordError(
                    "acceptance record geometry.scale_percent must be numeric"
                )
            if int(geometry["scale_percent"]) <= 0:
                raise RecordError(
                    "acceptance record geometry.scale_percent must be positive"
                )
            if len(geometry["display"]) > 128:
                raise RecordError("acceptance record geometry.display is too long")
            if any(character in geometry["display"] for character in "\r\n"):
                raise RecordError("acceptance record geometry.display has newlines")
            target = geometry["target"]
            work_area = geometry["work_area"]
            target_center_x = 2 * int(target["x"]) + int(target["width"])
            work_area_center_x = 2 * int(work_area["x"]) + int(work_area["width"])
            target_center_y = 2 * int(target["y"]) + int(target["height"])
            work_area_center_y = 2 * int(work_area["y"]) + int(work_area["height"])
            if (
                abs(target_center_x - work_area_center_x) > 4
                or abs(target_center_y - work_area_center_y) > 4
            ):
                raise RecordError(
                    "acceptance record geometry outer frame is not within 2 px"
                )
            if (
                int(geometry["original"]["width"]) != int(target["width"])
                or int(geometry["original"]["height"]) != int(target["height"])
            ):
                raise RecordError(
                    "acceptance record geometry target resized the window"
                )
            if (
                int(geometry["original"]["width"]) <= 0
                or int(geometry["original"]["height"]) <= 0
            ):
                raise RecordError(
                    "acceptance record geometry original size must be positive"
                )

    linux = value(document, "linux_regression")
    if not isinstance(linux, list) or not linux:
        raise RecordError("acceptance record linux_regression must be non-empty")
    for check in linux:
        if not isinstance(check, dict):
            raise RecordError("acceptance record linux_regression entry must be a mapping")
        if check.get("result") != "[passed]":
            raise RecordError("acceptance record Linux regression is not [passed]")
        check_id = check.get("id")
        if check_id != LINUX_REGRESSION_ID:
            raise RecordError(
                "acceptance record Linux regression must use "
                f"{LINUX_REGRESSION_ID}"
            )
        validate_evidence(
            check,
            "acceptance record Linux regression",
            evidence_root,
        )
        digest = check.get("sha256")
        if not isinstance(digest, str) or not HASH.fullmatch(digest):
            raise RecordError("acceptance record Linux regression has no valid hash")


def validate_evidence(
    check: dict,
    label: str,
    evidence_root: Path | None,
) -> None:
    reference = check.get("evidence")
    if not isinstance(reference, str) or not reference.strip():
        raise RecordError(f"{label} has no evidence reference")
    if PLACEHOLDER.search(reference):
        raise RecordError(f"{label} has placeholder evidence")
    if re.match(r"https?://", reference):
        pass
    elif evidence_root is not None:
        path = (evidence_root / reference).resolve()
        root = evidence_root.resolve()
        if root not in path.parents or not path.is_file():
            raise RecordError(f"{label} evidence reference does not exist")
    else:
        raise RecordError(f"{label} has an unresolvable evidence reference")
    command = check.get("command")
    if not isinstance(command, str) or not command.strip():
        raise RecordError(f"{label} has no evidence command")
    summary = check.get("output_summary")
    if not isinstance(summary, str) or not summary.strip():
        raise RecordError(f"{label} has no output_summary")


def main() -> None:
    parser = argparse.ArgumentParser()
    parser.add_argument("path", type=Path)
    parser.add_argument("--release-tag", required=True)
    parser.add_argument("--release-commit", required=True)
    parser.add_argument("--version", required=True)
    parser.add_argument("--exe-sha256", required=True)
    parser.add_argument("--msi-sha256", required=True)
    arguments = parser.parse_args()
    try:
        validate_record(
            arguments.path,
            release_tag=arguments.release_tag,
            release_commit=arguments.release_commit,
            version=arguments.version,
            exe_sha256=arguments.exe_sha256,
            msi_sha256=arguments.msi_sha256,
        )
    except RecordError as error:
        raise SystemExit(f"Windows acceptance record check failed: {error}") from error
    print("Physical Windows acceptance record is complete")


if __name__ == "__main__":
    main()
