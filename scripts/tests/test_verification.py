"""Check both host plans and exercise publishing without a live release."""

import hashlib
from pathlib import Path
import runpy
import shutil
import subprocess
import sys
import tempfile
import unittest

import yaml

from test_check_windows_artifacts import write_dist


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

    def test_ci_and_release_share_native_builds(self):
        for name in ("ci", "release"):
            jobs = yaml.safe_load((ROOT / f".github/workflows/{name}.yml").read_text())["jobs"]
            for platform, runner in (("linux", "ubuntu-22.04"), ("windows", "windows-latest")):
                job = jobs[platform]
                self.assertEqual(job["runs-on"], runner)
                action = f"./.github/actions/build-{platform}"
                self.assertIn(action, [step.get("uses") for step in job["steps"]])
                steps = yaml.safe_load((ROOT / action / "action.yml").read_text())["runs"]["steps"]
                commands = [step["run"] for step in steps if "run" in step]
                self.assertTrue(any("scripts/verify.py" in cmd for cmd in commands))
                self.assertTrue(all("shell" in step for step in steps if "run" in step))
                if platform == "windows":
                    self.assertIn("./scripts/windows-msi-integration.ps1", commands)
                    self.assertIn("check-cli.py", (ROOT / "scripts/windows-msi-integration.ps1").read_text())
                    self.assertIn("check-cli.py", (ROOT / "scripts/package-windows.sh").read_text())
                else:
                    self.assertIn("./scripts/check-deb.sh", commands)
                    self.assertIn("check-cli.py", (ROOT / "scripts/check-deb.sh").read_text())
                    self.assertTrue(any("check-cli.py /usr/bin/wcenter" in cmd for cmd in commands))
            if name == "release":
                self.assertEqual(set(jobs["publish"]["needs"]), {"linux", "windows"})
                self.assertNotIn("if", jobs["publish"])

    def test_cli_contract(self):
        cli = runpy.run_path(str(ROOT / "scripts/check-cli.py"))
        def run(command, **kwargs):
            arg = command[-1]
            text = "wcenter 0.1.0\n" if arg == "--version" else cli["USAGE"] + "\n"
            invalid = arg == "center"
            return subprocess.CompletedProcess(command, 2 if invalid else 0,
                                               "" if invalid else text, text if invalid else "")
        cli["verify_cli"](Path("wcenter"), "0.1.0", run)
        with self.assertRaises(SystemExit):
            cli["verify_cli"](Path("wcenter"), "0.2.0", run)

    @unittest.skipUnless(sys.platform == "linux", "publishing runs on Ubuntu")
    def test_release_notes_and_windows_examples(self):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            (root / "scripts").mkdir()
            script = "scripts/check-release-version.sh"
            shutil.copy(ROOT / script, root / script)
            (root / "Cargo.toml").write_text('version = "1.2.3"\n')
            (root / "Cargo.lock").write_text('[[package]]\nname = "wcenter"\nversion = "1.2.3"\n')
            changelog = root / "CHANGELOG.md"
            changelog.write_text("## [1.2.3]\nChanges\n## [1.2.2]\nOlder notes\n")
            examples = ("wcenter_1.2.3_amd64.deb\nwcenter-1.2.3-windows-x64.exe\n"
                        "wcenter-1.2.3-windows-x64.msi\nGet-FileHash wcenter-1.2.3-windows-x64.*\n")
            readmes = [root / "README.md", root / "README.zh-CN.md"]
            for path in readmes:
                path.write_text(examples)

            def generate():
                return subprocess.run(["bash", script, "v1.2.3"], cwd=root,
                                      capture_output=True, text=True, timeout=10)

            for path in readmes:
                for ext in ("exe", "msi", "*"):
                    with self.subTest(file=path.name, ext=ext):
                        path.write_text(examples + f"wcenter-1.2.2-windows-x64.{ext}\n")
                        self.assertNotEqual(generate().returncode, 0)
                        path.write_text(examples)
            for existing in ("", "Both are unsigned. SmartScreen may warn. See windows-x64-SHA256SUMS.\n"):
                with self.subTest(existing=existing):
                    changelog.write_text(f"## [1.2.3]\nChanges\n{existing}## [1.2.2]\nOlder notes\n")
                    result = generate()
                    self.assertEqual(result.returncode, 0, result.stderr)
                    notes = (root / "dist/release-notes.md").read_text()
                    self.assertNotIn("Older notes", notes)
                    self.assertIn("unsigned", notes)
                    self.assertEqual(notes.count("SmartScreen"), 1)
                    self.assertIn("windows-x64-SHA256SUMS", notes)

    @unittest.skipUnless(sys.platform == "linux", "publishing runs on Ubuntu")
    def test_publish_complete_release_once_and_reject_drift(self):
        fake = """
gh() {
    case "$1 $2" in
        "release view")
            test -d remote || return 1
            case "$*" in
                *assets*) ls remote ;;
                *body*) cat body ;;
                *isDraft*) if test -f published; then echo false; else echo true; fi ;;
            esac ;;
        "release create")
            mkdir remote
            echo create >> calls
            cp "$9" body
            shift 9
            cp "$@" remote/ ;;
        "release download") cp -r remote "$5" ;;
        "release edit") test "$4" = "--draft=false"; touch published; echo publish >> calls ;;
        *) return 1 ;;
    esac
}
source scripts/publish-release.sh v0.1.0
"""
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            dist = root / "packages"
            dist.mkdir()
            (root / "dist").mkdir()
            (root / "dist/release-notes.md").write_text("Release notes\n\n")
            (root / "scripts").symlink_to(ROOT / "scripts", target_is_directory=True)
            exe, msi, _ = write_dist(dist)
            verify = runpy.run_path(str(ROOT / "scripts/check-windows-artifacts.py"))["verify_artifacts"]
            verify(dist, "0.1.0", write_manifest=True)
            deb = dist / "wcenter_0.1.0_amd64.deb"
            deb.write_bytes(b"deb")
            digest = hashlib.sha256(deb.read_bytes()).hexdigest()
            (dist / "SHA256SUMS").write_text(f"{digest}  ./{deb.name}\n")

            def publish():
                return subprocess.run(["bash", "-c", fake], cwd=root,
                                      capture_output=True, text=True, timeout=15)

            for path in (exe, msi, deb):
                data = path.read_bytes()
                path.unlink()
                self.assertNotEqual(publish().returncode, 0)
                path.write_bytes(data)
            self.assertFalse((root / "calls").exists())
            (root / "remote").mkdir()
            shutil.copytree(dist, root / "remote", dirs_exist_ok=True)
            for body in ("", "Edited draft\n"):
                (root / "body").write_text(body)
                result = publish()
                self.assertNotEqual(result.returncode, 0)
                self.assertIn("draft", result.stderr.lower())
                self.assertFalse((root / "calls").exists())
            (root / "body").write_bytes(b"Release notes\r\n")
            result = publish()
            self.assertEqual(result.returncode, 0, result.stderr)
            self.assertEqual((root / "calls").read_text(), "publish\n")
            shutil.rmtree(root / "remote")
            (root / "published").unlink()
            (root / "calls").unlink()
            for _ in range(2):
                result = publish()
                self.assertEqual(result.returncode, 0, result.stderr)
            remote = root / "remote" / msi.name
            remote.write_bytes(b"changed")
            self.assertNotEqual(publish().returncode, 0)
            remote.unlink()
            self.assertNotEqual(publish().returncode, 0)
            self.assertEqual((root / "calls").read_text(), "create\npublish\n")
