"""Check both host plans and exercise the promotion shell without a live release."""

import hashlib
import json
import os
from pathlib import Path
import runpy
import subprocess
import sys
import tempfile
import unittest

import yaml


ROOT = Path(__file__).resolve().parents[2]


class VerificationTest(unittest.TestCase):
    def test_windows_checks_are_native_and_do_not_install_packages(self):
        commands = runpy.run_path(str(ROOT / "scripts/verify.py"))["commands"]
        plan = list(commands("win32", False))
        self.assertTrue(any("windows_cli" in cmd and "windows_installer" in cmd
                            and "windows-test-runtime" in cmd for cmd in plan))
        self.assertTrue(all(cmd[0] in ("cargo", sys.executable) for cmd in plan))
        self.assertFalse(any("--release" in cmd and "--features" in cmd for cmd in plan))

    def test_ubuntu_only_cross_compiles_foreign_targets(self):
        commands = runpy.run_path(str(ROOT / "scripts/verify.py"))["commands"]
        native = list(commands("linux", False))
        xvfb = next(cmd for cmd in native if cmd[0] == "xvfb-run")
        self.assertIn("-noreset", xvfb[xvfb.index("-s") + 1].split())
        extra = [cmd for cmd in commands("linux", True) if cmd not in native]
        self.assertTrue(extra)
        for cmd in extra:
            self.assertIn(cmd[1], ("check", "clippy"))
            self.assertIn("x86_64-pc-windows-msvc", cmd)

    @unittest.skipUnless(sys.platform == "linux", "promotion runs in Bash on Ubuntu")
    def test_ubuntu_promotion_uploads_once_and_verifies_every_retry(self):
        workflow = yaml.safe_load((ROOT / ".github/workflows/windows-promotion.yml").read_text())
        steps = workflow["jobs"]["promote"]["steps"]
        shell = {step["name"]: step["run"] for step in steps if "run" in step and "name" in step}
        self.assertFalse(any("--check-cli" in code for code in shell.values()))
        # The fake gh operates on the temporary remote directory only. Leave
        # hashing, manifest validation and the workflow's exit handling real.
        fake_gh = r"""
gh() {
    case "$1 $2" in
        "release view") ls remote ;;
        "release upload") echo upload >> calls; shift 3; cp "$@" remote/ ;;
        "release download") cp remote/* "${!#}/" ;;
        *) return 1 ;;
    esac
}
"""
        script = fake_gh + shell["Upload accepted Windows artifacts"] + "\n" + shell["Verify uploaded asset hashes"]
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            dist = root / "dist"
            remote = root / "remote"
            dist.mkdir()
            remote.mkdir()
            (remote / "SHA256SUMS").touch()
            (root / "scripts").symlink_to(ROOT / "scripts", target_is_directory=True)
            names = [f"wcenter-1.0.0-windows-x64.{ext}" for ext in ("exe", "msi")]
            for name in names:
                (dist / name).write_bytes(b"candidate")
            digest = hashlib.sha256(b"candidate").hexdigest()
            (dist / "windows-x64-SHA256SUMS").write_text(
                "".join(f"{digest}  {name}\n" for name in names)
            )
            build = runpy.run_path(str(ROOT / "scripts/check-windows-artifacts.py"))["build_manifest"]
            commit = "a" * 40
            manifest = build(dict.fromkeys(names, digest), "1.0.0", "log.md@v1.0.0@" + commit)
            (dist / "windows-x64-build.json").write_text(json.dumps(manifest))

            def promote():
                return subprocess.run(
                    ["bash", "-eo", "pipefail", "-c", script], cwd=root,
                    env=dict(os.environ, TAG_NAME="v1.0.0", TAG_COMMIT=commit,
                             RUNNER_TEMP=directory, TMPDIR=directory),
                    capture_output=True, text=True, timeout=15,
                )

            for _ in range(2):
                result = promote()
                self.assertEqual(result.returncode, 0, result.stderr)
            (remote / names[0]).write_bytes(b"changed")
            self.assertNotEqual(promote().returncode, 0)
            (remote / "windows-x64-build.json").unlink()
            self.assertNotEqual(promote().returncode, 0)
            self.assertEqual((root / "calls").read_text(), "upload\n")
