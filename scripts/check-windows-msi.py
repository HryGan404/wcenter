#!/usr/bin/env python3
"""Structural checks for the unsigned Windows x64 MSI sources."""

from __future__ import annotations

import argparse
import re
import subprocess
import sys
import xml.etree.ElementTree as ET
from pathlib import Path

WIX_NS = "http://schemas.microsoft.com/wix/2006/wi"
UTIL_NS = "http://schemas.microsoft.com/wix/UtilExtension"
NS = {"wix": WIX_NS, "util": UTIL_NS}


def fail(message: str) -> None:
    print(f"Windows MSI structural check failed: {message}", file=sys.stderr)
    raise SystemExit(1)


def main() -> None:
    parser = argparse.ArgumentParser()
    parser.add_argument("--source-only", action="store_true", help="validate sources without WiX")
    args = parser.parse_args()
    repo = Path(__file__).resolve().parent.parent
    wix_source = repo / "packaging/windows/wcenter.wxs.in"
    pin = repo / "packaging/windows/WIX_VERSION"
    package_script = repo / "scripts/package-windows.sh"
    for required in (
        wix_source,
        pin,
        package_script,
    ):
        if not required.exists():
            fail(f"missing {required.relative_to(repo)}")

    if pin.read_text(encoding="utf-8").strip() != "3.14.1":
        fail("WiX must remain pinned to 3.14.1")

    source_text = wix_source.read_text(encoding="utf-8")
    helper_type = ""
    if sys.platform == "win32" and not args.source_only:
        tools = repo / "target/windows-packaging"
        tools.mkdir(parents=True, exist_ok=True)
        # Use a real PE for the structural build, before Cargo builds the product.
        stub = Path(sys.executable)
        source_text = source_text.replace(
            "@WCENTER_INSTALLER_HELPER@", str(stub)
        )
        source_text = source_text.replace("@WCENTER_VERSION@", "0.1.0")
        source_text = source_text.replace(
            "@WCENTER_EXE@",
            str(stub),
        )
        rendered = repo / "target/windows-packaging/wcenter-structural.wxs"
        rendered.write_text(source_text, encoding="utf-8")
        subprocess.run(
            [
                "candle.exe",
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
                "light.exe",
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
        "wix:Product[@Name='Wcenter']",
        "wix:Product//wix:Directory[@Id='WcenterMenuFolder'][@Name='Wcenter']",
        "wix:Product/wix:MajorUpgrade",
        "wix:Product/wix:MediaTemplate",
        "wix:Product/wix:Property[@Id='WIXUI_INSTALLDIR'][@Value='INSTALLFOLDER']",
        "wix:Product/wix:Directory[@Id='TARGETDIR']/wix:Directory[@Id='LocalAppDataFolder']",
        "wix:Product/wix:Directory[@Id='TARGETDIR']/wix:Directory[@Id='ProgramMenuFolder']",
        "wix:Product/wix:DirectoryRef[@Id='INSTALLFOLDER']",
    ):
        if root.find(path, NS) is None:
            fail(f"missing {path}")
    if root.find("wix:Product", NS).get("Id") != "*":
        fail("WiX must generate a fresh ProductCode per build")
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

    if shortcut.get("Name") != "Wcenter":
        fail("Start menu shortcut must be named Wcenter")

    sequence = root.find("wix:Product/wix:InstallExecuteSequence", NS)
    if sequence is None:
        fail("missing InstallExecuteSequence")
    if root.find("wix:Product/wix:InstallUISequence", NS) is not None:
        fail("installer lifecycle actions must be in the execute sequence")
    scheduled = {
        action.get("Action"): (
            action.get("Before") or action.get("After"),
            (action.text or "").strip(),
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

    failure_message = root.findtext("wix:Product/wix:UI/wix:Error[@Id='1722']", "", NS)
    if not all(token in failure_message for token in ("[2]", "wcenter quit", "retry")):
        fail("MSI helper failure must identify the action and explain how to quit and retry")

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
    path_tests = (repo / "src/platforms/windows/path.rs").read_text(encoding="utf-8")
    for token in ("\\\\?\\UNC\\", "c:/users/alice", "sub\\.."):
        if token not in path_tests:
            fail(f"Windows path equivalence tests are missing {token}")

    print(f"Windows MSI structural checks passed{': ' + helper_type if helper_type else ''}")


if __name__ == "__main__":
    main()
