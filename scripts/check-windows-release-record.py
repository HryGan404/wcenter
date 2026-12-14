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


def validate_record(
    path: Path,
    *,
    release_sha: str,
    version: str,
    exe_sha256: str,
    msi_sha256: str,
) -> None:
    if path.stat().st_size > MAX_RECORD_BYTES:
        raise RecordError("acceptance record is too large")
    text = path.read_text(encoding="utf-8")
    if re.search(r"(?m)^(?:<<<<<<< |=======$|>>>>>>> )", text):
        raise RecordError("acceptance record contains unresolved merge markers")
    placeholder_scope = re.sub(r"(?ms)^notes:\n(?:  - .*\n)*", "", text)
    if PLACEHOLDER.search(placeholder_scope):
        raise RecordError("acceptance record contains a placeholder")
    try:
        document = yaml.load(text, Loader=UniqueKeyLoader)
    except RecordError:
        raise
    except yaml.YAMLError as error:
        raise RecordError(f"acceptance record is invalid YAML: {error}") from error
    if not isinstance(document, dict):
        raise RecordError("acceptance record must be a YAML mapping")
    if document.get("status") != "passed":
        raise RecordError("physical Windows acceptance record is not marked passed")
    if re.search(r"(?m)^\s*[^#\n]+:[ \t]+(?:null|~)[ \t]*$", text):
        raise RecordError("acceptance record contains an empty null field")
    expected = {
        "release_sha": release_sha,
        "artifact.version": version,
        "artifact.exe_sha256": exe_sha256.lower(),
        "artifact.msi_sha256": msi_sha256.lower(),
    }
    if not re.fullmatch(r"[0-9a-f]{40}", release_sha):
        raise RecordError("acceptance record release_sha must be a full lowercase SHA")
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
        evidence = check.get("evidence")
        if not isinstance(evidence, str) or not evidence.strip():
            raise RecordError(f"acceptance record check {check_id} has no evidence")
        if PLACEHOLDER.search(evidence):
            raise RecordError(
                f"acceptance record check {check_id} has placeholder evidence"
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
        evidence = check.get("evidence")
        if not isinstance(evidence, str) or not evidence.strip():
            raise RecordError("acceptance record Linux regression has no evidence")
        if PLACEHOLDER.search(evidence):
            raise RecordError("acceptance record Linux regression has placeholder evidence")
        digest = check.get("sha256")
        if not isinstance(digest, str) or not HASH.fullmatch(digest):
            raise RecordError("acceptance record Linux regression has no valid hash")


def main() -> None:
    parser = argparse.ArgumentParser()
    parser.add_argument("path", type=Path)
    parser.add_argument("--release-sha", required=True)
    parser.add_argument("--version", required=True)
    parser.add_argument("--exe-sha256", required=True)
    parser.add_argument("--msi-sha256", required=True)
    arguments = parser.parse_args()
    try:
        validate_record(
            arguments.path,
            release_sha=arguments.release_sha,
            version=arguments.version,
            exe_sha256=arguments.exe_sha256,
            msi_sha256=arguments.msi_sha256,
        )
    except RecordError as error:
        raise SystemExit(f"Windows acceptance record check failed: {error}") from error
    print("Physical Windows acceptance record is complete")


if __name__ == "__main__":
    main()
