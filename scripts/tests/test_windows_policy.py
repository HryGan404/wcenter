from __future__ import annotations

import importlib.util
import sys
import tempfile
import unittest
from pathlib import Path


ROOT = Path(__file__).resolve().parents[2]
MODULE_PATH = ROOT / "scripts/check-windows-policy.py"


def load_module():
    spec = importlib.util.spec_from_file_location("check_windows_policy", MODULE_PATH)
    if spec is None or spec.loader is None:
        raise RuntimeError("cannot load Windows policy checker")
    module = importlib.util.module_from_spec(spec)
    sys.modules[spec.name] = module
    spec.loader.exec_module(module)
    return module


class WindowsPolicyTest(unittest.TestCase):
    def test_native_windows_dependency_tree_contains_no_linux_toolkit(self) -> None:
        module = load_module()
        tree = "wcenter v0.1.0\nwindows-sys v0.61.2\nthiserror v2.0.21\n"
        self.assertEqual(module.forbidden_dependencies(tree), [])

        tree += "gtk v0.18.2\nx11rb v0.13.2\ndbus v0.9.12\n"
        self.assertEqual(
            module.forbidden_dependencies(tree),
            ["dbus", "gtk", "x11rb"],
        )
        tree += (
            "libc v0.2.177\nnix v0.30.1\nrustix v1.0.4\n"
            "fs2 v0.4.3\nfd-lock v4.0.4\n"
        )
        self.assertEqual(
            module.forbidden_dependencies(tree),
            [
                "dbus",
                "fd-lock",
                "fs2",
                "gtk",
                "libc",
                "nix",
                "rustix",
                "x11rb",
            ],
        )

    def test_windows_sources_reject_unix_and_web_runtime_imports(self) -> None:
        module = load_module()
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            clean = root / "src/platforms/windows"
            clean.mkdir(parents=True)
            for relative in (
                "build.rs",
                "src/main.rs",
                "src/application.rs",
                "src/cli.rs",
                "src/effects.rs",
                "src/effects/autostart.rs",
                "src/effects/diagnostics.rs",
                "src/platforms.rs",
                "src/system.rs",
            ):
                path = root / relative
                path.parent.mkdir(parents=True, exist_ok=True)
                path.write_text("", encoding="utf-8")
            (clean / "window.rs").write_text(
                "use windows_sys::Win32::UI::WindowsAndMessaging;\n",
                encoding="utf-8",
            )
            self.assertEqual(module.forbidden_source_references(root), [])

            (clean / "bad.rs").write_text(
                "use std::os::unix::fs::MetadataExt;\n"
                "let _ = x11rb::connect(None);\n"
                "webview2::launch();\n"
                "nix::unistd::close(1);\n"
                "rustix::fs::flock(1, rustix::fs::FlockOperation::LockExclusive);\n"
                "fs2::FileExt::lock_exclusive(&file);\n"
                "fd_lock::RwLock::new(file);\n",
                encoding="utf-8",
            )
            findings = module.forbidden_source_references(root)
            self.assertEqual(
                sorted({finding.pattern for finding in findings}),
                [
                    "fd-lock",
                    "fs2",
                    "nix::",
                    "rustix::",
                    "std::os::unix",
                    "unix-lock",
                    "webview2",
                    "x11",
                ],
            )

    def test_forbidden_windows_manifest_dependency_is_rejected(self) -> None:
        module = load_module()
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            (root / "Cargo.toml").write_text(
                "[dependencies]\n"
                "thiserror = \"2\"\n"
                "[target.'cfg(target_os = \"windows\")'.dependencies]\n"
                "windows-sys = \"0.61\"\n"
                "gtk = \"0.18\"\n"
                "nix = \"0.30\"\n"
                "rustix = \"1\"\n"
                "fs2 = \"0.4\"\n"
                "fd-lock = \"4\"\n",
                encoding="utf-8",
            )
            self.assertEqual(
                module.forbidden_manifest_dependencies(root),
                ["fd-lock", "fs2", "gtk", "nix", "rustix"],
            )


if __name__ == "__main__":
    unittest.main()
