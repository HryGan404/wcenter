#!/usr/bin/env python3
"""Structural checks for the unsigned Windows x64 MSI sources."""

from __future__ import annotations

import re
import struct
import sys
import xml.etree.ElementTree as ET
from pathlib import Path
from urllib.request import urlopen

WIX_NS = "http://schemas.microsoft.com/wix/2006/wi"
UTIL_NS = "http://schemas.microsoft.com/wix/UtilExtension"
NS = {"wix": WIX_NS, "util": UTIL_NS}


def fail(message: str) -> None:
    print(f"Windows MSI structural check failed: {message}", file=sys.stderr)
    raise SystemExit(1)


def main() -> None:
    repo = Path(__file__).resolve().parent.parent
    wix_source = repo / "packaging/windows/wcenter.wxs.in"
    pin = repo / "packaging/windows/WIX_VERSION"
    package_script = repo / "scripts/package-windows.sh"
    rust_source = repo / "src/windows/installer.rs"
    autostart_source = repo / "src/windows/autostart.rs"
    helper_executable = repo / "src/bin/wcenter-installer.rs"

    for required in (
        wix_source,
        pin,
        package_script,
        rust_source,
        autostart_source,
        helper_executable,
    ):
        if not required.exists():
            fail(f"missing {required.relative_to(repo)}")

    if pin.read_text(encoding="utf-8").strip() != "3.14.1":
        fail("WiX must remain pinned to 3.14.1")

    source_text = wix_source.read_text(encoding="utf-8")
    helper_type = ""
    if sys.platform == "win32":
        wix_installer = repo / "target/windows-packaging/wix314.exe"
        if not wix_installer.exists():
            wix_installer.parent.mkdir(parents=True, exist_ok=True)
            with urlopen(
                "https://github.com/wixtoolset/wix3/releases/download/wix3141rtm/wix314.exe"
            ) as response:
                wix_installer.write_bytes(response.read())
        tools = repo / f"target/windows-packaging/wix-{pin.read_text(encoding='utf-8').strip()}"
        tools.mkdir(parents=True, exist_ok=True)
        # A non-zero exit here is almost always "already extracted".
        import subprocess

        subprocess.run(
            [str(wix_installer), "/q", f"/extract:{tools}"],
            check=False,
            stdout=subprocess.DEVNULL,
            stderr=subprocess.DEVNULL,
        )
        stub = repo / "target/windows-packaging/WcenterStructuralCheck.exe"
        stub.parent.mkdir(parents=True, exist_ok=True)
        # Minimal PE32+ placeholder lets candle/light validate the package even
        # though this job is structural rather than an artifact build.
        stub.write_bytes(b"MZ" + bytes(0x3C - 2) + struct.pack("<I", 0x40) + bytes(0x40 - 0x40))
        source_text = source_text.replace(
            "@WCENTER_INSTALLER_HELPER@", str(stub)
        )
        source_text = source_text.replace("@WCENTER_VERSION@", "0.1.0")
        source_text = source_text.replace("@WCENTER_PRODUCT_CODE@", "*")
        source_text = source_text.replace(
            "@WCENTER_EXE@",
            str(stub),
        )
        rendered = repo / "target/windows-packaging/wcenter-structural.wxs"
        rendered.write_text(source_text, encoding="utf-8")
        subprocess.run(
            [
                str(tools / "candle.exe"),
                "-nologo",
                "-arch",
                "x64",
                "-out",
                str(tools / "wcenter.wixobj"),
                str(rendered),
            ],
            check=True,
        )
        subprocess.run(
            [
                str(tools / "light.exe"),
                "-nologo",
                "-ext",
                "WixUIExtension",
                "-out",
                str(tools / "wcenter.msi"),
                str(tools / "wcenter.wixobj"),
            ],
            check=True,
        )
        helper_type = "Built MSI with WiX 3.14.1"
    else:
        source_text = source_text.replace(
            "@WCENTER_INSTALLER_HELPER@", "wcenter-installer.exe"
        )
        source_text = source_text.replace("@WCENTER_VERSION@", "0.1.0")
        source_text = source_text.replace("@WCENTER_PRODUCT_CODE@", "*")
    try:
        root = ET.fromstring(source_text)
    except ET.ParseError as error:
        fail(f"invalid WiX XML: {error}")

    package = root.find("wix:Product/wix:Package", NS)
    if package is None:
        fail("missing Package")
    expected_package = {
        "InstallScope": "perUser",
        "InstallPrivileges": "limited",
        "Platform": "x64",
    }
    for name, expected in expected_package.items():
        if package.get(name) != expected:
            fail(f"Package {name} must be {expected}")

    for path in (
        "wix:Product/wix:MajorUpgrade",
        "wix:Product/wix:MediaTemplate",
        "wix:Product/wix:Property[@Id='WIXUI_INSTALLDIR'][@Value='INSTALLFOLDER']",
        "wix:Product/wix:Directory[@Id='TARGETDIR']/wix:Directory[@Id='LocalAppDataFolder']",
        "wix:Product/wix:Directory[@Id='TARGETDIR']/wix:Directory[@Id='ProgramMenuFolder']",
        "wix:Product/wix:DirectoryRef[@Id='INSTALLFOLDER']",
    ):
        if root.find(path, NS) is None:
            fail(f"missing {path}")
    if root.find("wix:Product/wix:MajorUpgrade", NS).get("AllowSameVersionUpgrades") != "yes":
        fail("same-version upgrades must be testable with distinct ProductCodes")

    install_folder = root.find(
        "wix:Product/wix:Directory[@Id='TARGETDIR']/wix:Directory[@Id='LocalAppDataFolder']"
        "/wix:Directory[@Id='ProgramsFolder']/wix:Directory[@Id='INSTALLFOLDER']",
        NS,
    )
    if install_folder is None or install_folder.get("Name") != "wcenter":
        fail("per-user executable is not installed below LocalAppData Programs")

    start_components = root.findall(
        "wix:Product/wix:DirectoryRef[@Id='WcenterMenuFolder']/wix:Component", NS
    )
    if len(start_components) != 1:
        fail("expected one current-user Start menu component")
    shortcut = start_components[0].find("wix:Shortcut", NS)
    if shortcut is None or shortcut.get("Target") != "[INSTALLFOLDER]wcenter.exe":
        fail("Start menu shortcut must target the installed wcenter.exe")

    sequence = root.find("wix:Product/wix:InstallExecuteSequence", NS)
    if sequence is None:
        fail("missing InstallExecuteSequence")
    if root.find("wix:Product/wix:InstallUISequence", NS) is not None:
        fail("installer lifecycle actions must be in the execute sequence")
    scheduled = {
        action.get("Action"): (
            action.get("Before") or action.get("After"),
            (action.findtext("wix:Condition", default="", namespaces=NS) or "").strip(),
        )
        for action in sequence.findall("wix:Custom", NS)
    }
    stop = scheduled.get("StopResidentBeforeInstall")
    if stop is None or stop[0] != "InstallValidate":
        fail("resident stop action must run before InstallValidate")
    for token in (
        "REMOVE",
        "ALL",
        "UPGRADINGPRODUCTCODE",
        "WIX_UPGRADE_DETECTED",
    ):
        if token not in (stop[1] or ""):
            fail(f"resident stop must cover install, upgrade, and uninstall: {token}")
    cleanup = scheduled.get("CleanManagedAutostart")
    if cleanup is None or cleanup[0] != "RemoveFiles":
        fail("managed Autostart cleanup must run before file removal")
    condition = cleanup[1] or ""
    for token in ("REMOVE", "ALL", "UPGRADINGPRODUCTCODE", "NOT"):
        if token not in condition:
            fail(f"uninstall cleanup condition must include {token}")

    stop_action = root.find(
        "wix:Product/wix:CustomAction[@Id='StopResidentBeforeInstall']", NS
    )
    cleanup_action = root.find(
        "wix:Product/wix:CustomAction[@Id='CleanManagedAutostart']", NS
    )
    for name, action in (
        ("resident stop", stop_action),
        ("managed Autostart cleanup", cleanup_action),
    ):
        if action is None:
            fail(f"missing {name} custom action")
        if action.get("Execute") != "immediate" or action.get("Impersonate") is not None:
            fail(f"{name} must run in the per-user immediate execute sequence")
        if action.get("ExeCommand") is None:
            fail(f"{name} must receive explicit command arguments from Type 18 custom action")
        if action.get("Return") != "check":
            fail(f"{name} must abort the MSI on failure")
        if action.get("BinaryKey") != "WcenterInstallerExe":
            fail(f"{name} must execute the embedded wcenter-installer binary")

    for name, action, executable_action in (
        ("resident stop", stop_action, "stop-daemon"),
        ("managed Autostart cleanup", cleanup_action, "clean-autostart"),
    ):
        value = action.get("ExeCommand", "")
        if executable_action not in value or "[INSTALLFOLDER]" not in value:
            fail(f"{name} must pass an explicit action and install dir")
    if "WixQuietExec" in source_text or "WCENTER_INSTALLER_HELPER_BASE64" in source_text:
        fail("MSI must not use the invalid deferred PowerShell helper design")

    binaries = {
        binary.get("Id"): binary.get("SourceFile")
        for binary in root.findall("wix:Product/wix:Binary", NS)
    }
    if binaries.get("WcenterInstallerExe") is None:
        fail("MSI must carry wcenter-installer.exe as a Binary stream")
    if any("placeholder" in (path or "").lower() for path in binaries.values()):
        fail("MSI helper binary must not be a placeholder")

    forbidden = re.compile(r"(?i)(taskkill|stop-process|terminateprocess|kill\s+-9)")
    if forbidden.search(source_text):
        fail("installer sources must never force-kill a resident process")

    installer_text = rust_source.read_text(encoding="utf-8")
    autostart_text = autostart_source.read_text(encoding="utf-8")
    for fragment in (
        "ControlRequest::Quit",
        "STOP_TIMEOUT",
        "ResidentProbe",
        "parse_helper_args",
        "HELPER_CLEAN_AUTOSTART",
        "HELPER_STOP",
    ):
        if fragment not in installer_text:
            fail(f"installer helper is missing {fragment}")
    if "pub(crate) fn current_user_sid" not in (
        repo / "src/windows/control.rs"
    ).read_text(encoding="utf-8"):
        fail("installer helper must use the current-user SID for session-scoped IPC")
    control_text = (repo / "src/windows/control.rs").read_text(encoding="utf-8")
    if 'PRODUCTION_INSTANCE_SUFFIX: &str = "prod"' not in control_text:
        fail("production instance suffix must be centralized as prod")
    runtime_text = (repo / "src/windows/runtime.rs").read_text(encoding="utf-8")
    if "unwrap_or(PRODUCTION_INSTANCE_SUFFIX)" not in runtime_text:
        fail("resident runtime must default to the production suffix")
    if "installer_instance_names" not in installer_text:
        fail("installer helper must use production instance names")
    if "remove_managed_value" not in autostart_text:
        fail("uninstall cleanup must use the managed-only Autostart path")

    package_text = package_script.read_text(encoding="utf-8")
    for expected in (
        "wcenter-${version}-windows-x64.exe",
        "wcenter-${version}-windows-x64.msi",
        "windows-x64-SHA256SUMS",
        "check-windows-artifacts.py",
        "wcenter-installer.exe",
        "candle.exe",
        "light.exe",
        "$wix_version",
        "check-windows-msi.sh",
    ):
        if expected not in package_text:
            fail(f"package script is missing {expected}")

    workflow = (repo / ".github/workflows/windows-control.yml").read_text(encoding="utf-8")
    if "windows-msi-integration.ps1" not in workflow:
        fail("Windows CI must run the real MSI lifecycle test")
    if workflow.count("shell: bash") < 7:
        fail("Windows CI scripts that depend on bash must declare shell: bash explicitly")
    for action in ("actions/checkout@v4", "dtolnay/rust-toolchain@1.85.0"):
        if action not in workflow:
            fail(f"Windows CI is missing {action}")
    if workflow.count("runs-on: windows-latest") != 1:
        fail("Windows CI must run on the native windows-latest runner")
    for step in (
        "Format",
        "Clippy",
        "Shared and Platform-conditional tests",
        "Build Windows executable and MSI",
        "Windows artifacts, GUI subsystem, and hashes",
        "Windows source and dependency policy",
        "Windows script tests",
        "Release checks",
    ):
        marker = f"- name: {step}"
        start = workflow.find(marker)
        if start == -1:
            fail(f"Windows CI is missing the {step} step")
        end = workflow.find("\n      - ", start + len(marker))
        block = workflow[start : end if end != -1 else len(workflow)]
        if "shell: bash" not in block:
            fail(f"Windows CI step {step} must declare shell: bash")
    release_workflow = (repo / ".github/workflows/release.yml").read_text(encoding="utf-8")
    for expected in (
        "blocked-notes dist/release-notes.md",
        "gh release create",
        "gh release download",
        "verify-release-assets",
        "wcenter_*_amd64.deb",
        "concurrency:",
    ):
        if expected not in release_workflow:
            fail(f"Release workflow is missing Windows gate fragment: {expected}")
    if "continue-on-error" in release_workflow:
        fail("Release jobs must propagate failures")
    if "gh release upload" in release_workflow or "--clobber" in release_workflow:
        fail("Tag release must not replace existing assets")
    if "tags: [\"v*\"]" not in release_workflow:
        fail("Release workflow must run from a version tag")
    if (
        "windows-dist/wcenter-*-windows-x64.exe" in release_workflow
        or "wcenter-windows-release" in release_workflow
        or "windows_acceptance_passed" in release_workflow
    ):
        fail("Tag release must not publish Windows artifacts")
    publish_job = release_workflow[release_workflow.index("  publish:") :]
    if "    needs: build\n" not in publish_job:
        fail("Linux Release publishing must not depend on the Windows build")
    if "    needs: [build, windows-build]" in publish_job:
        fail("Linux Release publishing must not depend on the Windows build")
    promotion = (repo / ".github/workflows/windows-promotion.yml").read_text(
        encoding="utf-8"
    )
    for expected in (
        "workflow_dispatch:",
        "tag_name:",
        "acceptance_record:",
        "refs/tags/${TAG_NAME}^{commit}",
        "gh run download",
        "windows-build-internal",
        "--release-tag",
        "--release-commit",
        "--evidence-root",
        "actions/workflows/release.yml/runs?head_sha=",
        "TAG_COMMIT=\"$TAG_COMMIT\"",
        ".head_branch == env.TAG_NAME",
        "actions/runs/${run_id}/jobs",
        "actions/runs/${run_id}/artifacts",
        "gh release upload",
        "gh release download",
        "windows-x64-build.json",
        "sha256sum -c windows-x64-SHA256SUMS",
        "promote-section",
        "validate-record",
        "verify-artifact-manifest",
        "gh release edit",
        "origin/main",
        'merge-base --is-ancestor "$TAG_COMMIT" "$RECORD_COMMIT"',
    ):
        if expected not in promotion:
            fail(f"Windows promotion workflow is missing {expected}")
    if "gh run list" in promotion or "displayTitle" in promotion:
        fail("Windows promotion must use the stable Actions API fields")
    if "--clobber" in promotion:
        fail("Windows promotion must never replace existing release assets")
    if "Windows build (internal)" not in promotion:
        fail("Windows promotion must verify the Windows build job conclusion")
    if "runs-on: windows-latest" not in release_workflow:
        fail("Release workflow must run the Windows build on windows-latest")
    if "scripts/install-wix.ps1" not in release_workflow:
        fail("Release workflow must install the pinned WiX toolchain")
    if "path: |\n            dist/wcenter-*-windows-x64.exe" not in release_workflow:
        fail("Windows artifact upload must flat-map release files under dist")
    if "target/windows-msi-integration/" in release_workflow:
        fail("Windows release artifact must not include nested integration logs")
    for expected in (
        "--dir dist",
        "--dist dist",
        "--manifest dist/windows-x64-build.json",
        "--local-dir dist",
        "--release-tag \"$RELEASE_TAG\"",
    ):
        if expected not in promotion:
            fail(f"Windows promotion artifact layout is missing {expected}")
    if "windows-dist" in promotion:
        fail("Windows promotion must use the flat dist artifact layout")

    integration = (repo / "scripts/windows-msi-integration.ps1").read_text(encoding="utf-8")
    for expected in ("msiexec", "/l*v", "/qn", "upgrade", "uninstall", "Start-Process $installed"):
        if expected not in integration:
            fail(f"Windows MSI integration test is missing {expected}")
    if "Expand-Archive" in integration:
        fail("Windows MSI integration test must build and run real MSI files")
    if "Start-Process $installed" not in integration or "WaitForExit" not in integration:
        fail("Windows MSI integration test must exercise a running resident")
    for action in ("StopResidentBeforeInstall", "CleanManagedAutostart"):
        if action not in integration:
            fail(f"Windows MSI integration test must verify {action} in msiexec logs")
    windows_process_tests = (repo / "tests/windows_installer.rs").read_text(encoding="utf-8")
    if "spawn_production_resident" not in windows_process_tests:
        fail("Windows process tests must start a production-named resident")
    if 'env_remove("WCENTER_WINDOWS_CONTROL_STATE")' not in windows_process_tests:
        fail("production-named test must omit the test suffix")
    path_tests = (repo / "src/windows/path.rs").read_text(encoding="utf-8")
    for token in ("\\\\?\\UNC\\", "c:/users/alice", "sub\\.."):
        if token not in path_tests:
            fail(f"Windows path equivalence tests are missing {token}")

    print(f"Windows MSI structural checks passed{': ' + helper_type if helper_type else ''}")


if __name__ == "__main__":
    main()
