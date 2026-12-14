#!/usr/bin/env python3
"""Structural checks for the unsigned Windows x64 MSI sources."""

from __future__ import annotations

import base64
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
    helper = repo / "packaging/windows/Invoke-WcenterInstaller.ps1"
    pin = repo / "packaging/windows/WIX_VERSION"
    package_script = repo / "scripts/package-windows.sh"
    rust_source = repo / "src/windows/installer.rs"
    autostart_source = repo / "src/windows/autostart.rs"

    for required in (
        wix_source,
        helper,
        pin,
        package_script,
        rust_source,
        autostart_source,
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
        helper_source = helper.read_text(encoding="utf-8")
        source_text = source_text.replace(
            "@WCENTER_INSTALLER_HELPER_BASE64@",
            base64.b64encode(helper_source.encode("utf-16le")).decode(),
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
            "@WCENTER_INSTALLER_HELPER_BASE64@", base64.b64encode(b"placeholder").decode()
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
        "wix:Product/wix:MajorUpgrade",
        "wix:Product/wix:MediaTemplate",
        "wix:Product/wix:Property[@Id='WIXUI_INSTALLDIR'][@Value='INSTALLFOLDER']",
        "wix:Product/wix:Directory[@Id='TARGETDIR']/wix:Directory[@Id='LocalAppDataFolder']",
        "wix:Product/wix:Directory[@Id='TARGETDIR']/wix:Directory[@Id='ProgramMenuFolder']",
        "wix:Product/wix:DirectoryRef[@Id='INSTALLFOLDER']",
    ):
        if root.find(path, NS) is None:
            fail(f"missing {path}")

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
    scheduled = {
        action.get("Action"): (
            action.get("Before") or action.get("After"),
            (action.findtext("wix:Condition", default="", namespaces=NS) or "").strip(),
        )
        for action in sequence.findall("wix:Custom", NS)
    }
    stop_setup = scheduled.get("SetStopResidentCommand")
    if stop_setup is None or stop_setup[0] != "StopResidentBeforeInstall":
        fail("resident stop command must be set before the deferred action")
    stop = scheduled.get("StopResidentBeforeInstall")
    if stop is None or stop[0] != "InstallFiles":
        fail("resident stop custom action must run before InstallFiles")
    cleanup = scheduled.get("CleanManagedAutostart")
    if cleanup is None or cleanup[0] != "RemoveFiles":
        fail("managed Autostart cleanup must run before RemoveFiles")
    set_cleanup = scheduled.get("SetCleanManagedAutostartCommand")
    if set_cleanup is None or set_cleanup[0] != "CleanManagedAutostart":
        fail("managed Autostart setup must run before CleanManagedAutostart")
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
        if action.get("Execute") != "deferred" or action.get("Impersonate") != "yes":
            fail(f"{name} must be deferred and impersonate the current user")
        if action.get("Return") != "check":
            fail(f"{name} must abort the MSI on failure")
        if action.get("BinaryKey") != "WixCA" or action.get("DllEntry") != "WixQuietExec":
            fail(f"{name} must use the pinned WixQuietExec helper")

    set_actions = root.findall("wix:Product/wix:CustomAction", NS)
    command_values = [
        action.get("Value", "")
        for action in set_actions
        if action.get("Property") == "WixQuietExecCmdLine"
    ]
    if len(command_values) != 2:
        fail("expected exactly two WixQuietExec command setup actions")
    joined_commands = "\n".join(command_values)
    if "powershell.exe" not in joined_commands or "-EncodedCommand" not in joined_commands:
        fail("custom actions must invoke the encoded PowerShell helper")
    if "[WCENTER_INSTALLER_HELPER_BASE64]" not in joined_commands:
        fail("custom actions must use the embedded helper payload")
    actions = " ".join(
        action.get("Value", "")
        for action in set_actions
        if action.get("Property") == "WCENTER_INSTALLER_ACTION"
    )
    for action in ("stop-daemon", "clean-autostart"):
        if action not in actions:
            fail(f"custom actions must set the {action} helper action")

    helper_text = helper.read_text(encoding="utf-8")
    required_helper_fragments = (
        "stop-daemon",
        "clean-autostart",
        "WCENTER_INSTALLER_ACTION",
        "param(",
    )
    for fragment in required_helper_fragments:
        if fragment not in helper_text:
            fail(f"installer helper is missing {fragment}")
    forbidden = re.compile(r"(?i)(taskkill|stop-process|terminateprocess|kill\s+-9)")
    if forbidden.search(helper_text) or forbidden.search(source_text):
        fail("installer sources must never force-kill a resident process")

    installer_text = rust_source.read_text(encoding="utf-8")
    autostart_text = autostart_source.read_text(encoding="utf-8")
    for fragment in (
        "ControlRequest::Quit",
        "STOP_TIMEOUT",
        "ResidentProbe",
        "HELPER_CLEAN_AUTOSTART",
        "HELPER_STOP",
    ):
        if fragment not in installer_text:
            fail(f"installer helper is missing {fragment}")
    if "remove_managed_value" not in autostart_text:
        fail("uninstall cleanup must use the managed-only Autostart path")

    package_text = package_script.read_text(encoding="utf-8")
    for expected in (
        "wcenter-${version}-windows-x64.exe",
        "wcenter-${version}-windows-x64.msi",
        "candle.exe",
        "light.exe",
        "$wix_version",
        "check-windows-msi.sh",
    ):
        if expected not in package_text:
            fail(f"package script is missing {expected}")

    print(f"Windows MSI structural checks passed{': ' + helper_type if helper_type else ''}")


if __name__ == "__main__":
    main()
