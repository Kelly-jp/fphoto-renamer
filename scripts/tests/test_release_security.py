"""Offline regression tests for version validation and ExifTool downloads."""

import hashlib
import importlib.util
import json
import os
import shutil
import subprocess
import tempfile
import unittest
import zipfile
from pathlib import Path


ROOT = Path(__file__).resolve().parents[2]
DOWNLOAD_SCRIPT = ROOT / "scripts/prepare_bundled_exiftool.sh"
VALIDATOR = ROOT / "scripts/validate_release.py"
SPEC = importlib.util.spec_from_file_location("validate_release", VALIDATOR)
assert SPEC is not None and SPEC.loader is not None
MODULE = importlib.util.module_from_spec(SPEC)
SPEC.loader.exec_module(MODULE)


def workflow_run_script(name):
    # The workflow is deliberately inline so a write-token job need not check out code.
    # Exercise its actual Bash script without needing a separate YAML dependency.
    workflow = (ROOT / ".github/workflows/installer.yml").read_text(encoding="utf-8")
    step = workflow.split(f"- name: {name}\n", 1)[1]
    lines = step.split("        run: |\n", 1)[1].splitlines()
    command = []
    for line in lines:
        if line.strip() and not line.startswith(" " * 10):
            break
        command.append(line[10:])
    return "\n".join(command)


class VersionTests(unittest.TestCase):
    def setUp(self):
        self.temp = tempfile.TemporaryDirectory()
        self.addCleanup(self.temp.cleanup)
        self.root = Path(self.temp.name)
        self.config = self.root / "crates/gui/src-tauri/tauri.conf.json"
        self.config.parent.mkdir(parents=True)

    def write_versions(self, cargo="0.5.9", tauri="0.5.9"):
        (self.root / "Cargo.toml").write_text(
            f"[workspace.package]\nversion = {json.dumps(cargo)}\n", encoding="utf-8"
        )
        self.config.write_text(json.dumps({"version": tauri}), encoding="utf-8")

    def test_build_without_tag_and_valid_release(self):
        self.write_versions()
        self.assertEqual(MODULE.validate_version(self.root), "0.5.9")
        self.assertEqual(MODULE.validate_version(self.root, "v0.5.9"), "0.5.9")

    def test_wrong_or_malformed_tag(self):
        self.write_versions()
        for tag in ("v0.5.8", "0.5.9", "v0.5.9-rc1", "v0.5.9\n", "vfoo", ""):
            with self.subTest(tag=tag), self.assertRaises(ValueError):
                MODULE.validate_version(self.root, tag)

    def test_mismatched_versions(self):
        self.write_versions(tauri="0.6.0")
        with self.assertRaises(ValueError):
            MODULE.validate_version(self.root, "v0.5.9")

    def test_nonstable_version(self):
        self.write_versions("0.5.9-rc1", "0.5.9-rc1")
        with self.assertRaises(ValueError):
            MODULE.validate_version(self.root)

    def test_actual_project_metadata(self):
        self.assertRegex(MODULE.validate_version(ROOT), r"^\d+\.\d+\.\d+$")


class DownloadTests(unittest.TestCase):
    def setUp(self):
        self.temp = tempfile.TemporaryDirectory()
        self.addCleanup(self.temp.cleanup)
        self.root = Path(self.temp.name)
        self.fixture = self.root / "archive"
        self.fixture.write_bytes(b"abc")
        self.expected = hashlib.sha256(b"abc").hexdigest()
        self.script = self.root / "scripts/prepare_bundled_exiftool.sh"
        self.script.parent.mkdir()
        shutil.copyfile(DOWNLOAD_SCRIPT, self.script)
        self.bin = self.root / "bin"
        self.bin.mkdir()
        self.log = self.root / "curl.log"
        stub = self.bin / "curl"
        stub.write_text("""#!/bin/bash
set -euo pipefail
output=''
url=''
while (( $# )); do
  case "$1" in
    -o) output="$2"; shift 2 ;;
    https://*) url="$1"; shift ;;
    *) shift ;;
  esac
done
printf '%s\\n' "$url" >> "$MOCK_CURL_LOG"
if [[ "$url" == https://example.invalid/valid ]]; then
  printf abc > "$output"
else
  printf tampered > "$output"
fi
""", encoding="utf-8")
        stub.chmod(0o755)
        self.env = dict(os.environ, PATH=str(self.bin) + os.pathsep + os.environ["PATH"],
                        MOCK_CURL_LOG=str(self.log))
        self.env.pop("EXIFTOOL_VERSION", None)

    def shell_function(self, command, *args):
        return subprocess.run(["bash", "-c", 'source "$1"; shift; ' + command,
                               "bash", str(self.script), *map(str, args)], env=self.env,
                              capture_output=True, text=True, check=False)

    def test_hash_verification(self):
        result = self.shell_function('verify_archive_sha256 "$@"', self.fixture, self.expected)
        self.assertEqual(result.returncode, 0, result.stderr)
        self.fixture.write_bytes(b"tampered")
        result = self.shell_function('verify_archive_sha256 "$@"', self.fixture, self.expected)
        self.assertNotEqual(result.returncode, 0)
        self.assertIn("SHA-256 verification failed", result.stderr)

    def test_only_verified_mirror_is_accepted(self):
        output = self.root / "download"
        result = self.shell_function('download_with_fallback "$@"', output, self.expected,
                                     "https://example.invalid/bad", "https://example.invalid/valid")
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertEqual(output.read_bytes(), b"abc")
        self.assertEqual(self.log.read_text().splitlines(),
                         ["https://example.invalid/bad", "https://example.invalid/valid"])

    def test_unknown_version_never_downloads(self):
        result = subprocess.run(["bash", str(self.script), "macos", "0.0.0"], env=self.env,
                                capture_output=True, text=True, check=False)
        self.assertNotEqual(result.returncode, 0)
        self.assertIn("no reviewed SHA-256", result.stderr)
        self.assertFalse(self.log.exists())

    def test_tampered_archive_does_not_replace_existing_bundle(self):
        for target in ("macos", "windows"):
            with self.subTest(target=target):
                self.log.unlink(missing_ok=True)
                folder = self.root / f"crates/gui/src-tauri/resources/bin/{target}"
                folder.mkdir(parents=True)
                marker = folder / "existing"
                marker.write_bytes(b"keep me")
                result = subprocess.run(["bash", str(self.script), target, "13.70"], env=self.env,
                                        capture_output=True, text=True, check=False)
                self.assertNotEqual(result.returncode, 0)
                self.assertIn("SHA-256 verification failed", result.stderr)
                self.assertEqual(marker.read_bytes(), b"keep me")
                self.assertEqual(len(self.log.read_text().splitlines()), 2)

    def test_pinned_official_checksums(self):
        expected = {
            "macos": "ccbdf91d0d1ce9e2178f543eade27fc68353b9ee9f69f153d97506a4705484b9",
            "windows": "e57d6ad01bbfe958f42fecdf9d5ff9aaa8ab6307910fc7a9fef0a34454fabd77",
        }
        for target, digest in expected.items():
            result = self.shell_function('expected_archive_sha256 "$@"', target, "13.70")
            self.assertEqual(result.returncode, 0)
            self.assertEqual(result.stdout.strip(), digest)


class DraftGuardTests(unittest.TestCase):
    def setUp(self):
        self.temp = tempfile.TemporaryDirectory()
        self.addCleanup(self.temp.cleanup)
        self.root = Path(self.temp.name)
        self.log = self.root / "created"
        self.bin = self.root / "bin"
        self.bin.mkdir()
        gh_stub = self.bin / "gh"
        gh_stub.write_text("""#!/bin/bash
set -euo pipefail
if [[ "$1" == api ]]; then
  if [[ "$2" == repos/*/commits/refs%2Ftags%2F* ]]; then
    printf '%s\\n' "$MOCK_COMMIT"
  elif [[ "$2" == --paginate ]]; then
    printf '%s\\n' "$MOCK_RELEASES"
    exit "${MOCK_API_STATUS:-0}"
  else
    exit 2
  fi
elif [[ "$1" == release && "$2" == create ]]; then
  printf '%s\\n' "$@" > "$MOCK_CREATE_LOG"
else
  exit 2
fi
""", encoding="utf-8")
        gh_stub.chmod(0o755)
        self.commit = "a" * 40
        self.env = dict(os.environ, PATH=str(self.bin) + os.pathsep + os.environ["PATH"],
                        GITHUB_REPOSITORY="example/repo", RELEASE_TAG="v0.5.9",
                        RELEASE_COMMIT=self.commit, MOCK_COMMIT=self.commit,
                        MOCK_RELEASES='[[]]', MOCK_API_STATUS="0", MOCK_CREATE_LOG=str(self.log))
        # Exercise the actual inline publishing command, without network or a real GitHub token.
        self.command = workflow_run_script("Create a draft without replacing an existing release")

    def run_guard(self, **env):
        self.log.unlink(missing_ok=True)
        return subprocess.run(["bash", "-c", self.command], env=dict(self.env, **env), cwd=self.root,
                              capture_output=True, text=True, check=False)

    def test_can_create_only_when_no_release_exists(self):
        result = self.run_guard(MOCK_RELEASES='[[{"tag_name":"v0.5.8","draft":false}],[]]')
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertIn("--draft", self.log.read_text())
        self.assertIn("--verify-tag", self.log.read_text())

    def test_existing_release_or_draft_on_later_page_blocks_creation(self):
        for draft in (True, False):
            with self.subTest(draft=draft):
                pages = [[{"tag_name": "v0.5.8"}], [{"tag_name": "v0.5.9", "draft": draft}]]
                result = self.run_guard(MOCK_RELEASES=json.dumps(pages))
                self.assertNotEqual(result.returncode, 0)
                self.assertFalse(self.log.exists())

    def test_fail_closed_on_api_failure_or_invalid_response(self):
        for overrides in ({"MOCK_API_STATUS": "1"}, {"MOCK_RELEASES": "bad"},
                          {"MOCK_RELEASES": "[]"}, {"MOCK_RELEASES": "[[{}]]"}):
            with self.subTest(overrides=overrides):
                result = self.run_guard(**overrides)
                self.assertNotEqual(result.returncode, 0)
                self.assertFalse(self.log.exists())

    def test_moved_tag_blocks_creation(self):
        result = self.run_guard(MOCK_COMMIT="b" * 40)
        self.assertNotEqual(result.returncode, 0)
        self.assertFalse(self.log.exists())


class ReleaseAssetTests(unittest.TestCase):
    def setUp(self):
        self.temp = tempfile.TemporaryDirectory()
        self.addCleanup(self.temp.cleanup)
        self.root = Path(self.temp.name)
        self.version = "0.5.9"
        self.assets = [
            "installer/installer-macos-dmg/fphoto-renamer_0.5.9_aarch64.dmg",
            "installer/installer-windows-msi/fphoto-renamer_0.5.9_x64_en-US.msi",
            "cli/cli-macOS/fphoto-renamer-cli-macos-universal.tar.gz",
            "cli/cli-Windows/fphoto-renamer-cli-windows-x86_64.exe",
        ]
        for name in self.assets:
            source = self.root / "downloaded" / name
            source.parent.mkdir(parents=True)
            source.write_text(name, encoding="utf-8")
        self.final = self.root / "release-assets"

    def run_step(self, name):
        return subprocess.run(["bash", "-c", workflow_run_script(name)], cwd=self.root,
                              env=dict(os.environ, RELEASE_VERSION=self.version),
                              capture_output=True, text=True, check=False)

    def prepare(self):
        result = self.run_step("Prepare release assets and checksums")
        self.assertEqual(result.returncode, 0, result.stderr)

    def test_four_artifacts_and_manifest_verified(self):
        self.prepare()
        self.assertEqual(len(list(self.final.iterdir())), 5)
        self.assertEqual(len((self.final / "SHA256SUMS").read_text().splitlines()), 4)
        result = self.run_step("Verify release assets")
        self.assertEqual(result.returncode, 0, result.stderr)

    def test_missing_required_artifact_blocks_preparation(self):
        (self.root / "downloaded" / self.assets[0]).unlink()
        result = self.run_step("Prepare release assets and checksums")
        self.assertNotEqual(result.returncode, 0)

    def test_tampered_asset_is_rejected(self):
        self.prepare()
        (self.final / Path(self.assets[1]).name).write_bytes(b"tampered")
        self.assertNotEqual(self.run_step("Verify release assets").returncode, 0)

    def test_incomplete_manifest_is_rejected(self):
        self.prepare()
        manifest = self.final / "SHA256SUMS"
        manifest.write_text(manifest.read_text().splitlines()[0] + "\n", encoding="utf-8")
        self.assertNotEqual(self.run_step("Verify release assets").returncode, 0)

    def make_archive(self, extra=None):
        self.prepare()
        archive_dir = self.root / "verified-release-zips"
        archive_dir.mkdir()
        with zipfile.ZipFile(archive_dir / "artifact.zip", "w") as archive:
            for source in self.final.iterdir():
                archive.write(source, source.name)
            if extra:
                archive.writestr(extra, "invalid")
        shutil.rmtree(self.final)

    def test_verified_artifact_archive_is_extracted_and_checked(self):
        self.make_archive()
        result = self.run_step("Extract verified release archive")
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertEqual(self.run_step("Verify release assets").returncode, 0)

    def test_unexpected_archive_member_is_rejected_before_extraction(self):
        self.make_archive(extra="../outside")
        self.assertNotEqual(self.run_step("Extract verified release archive").returncode, 0)
        self.assertFalse(self.final.exists())
        self.assertFalse((self.root / "outside").exists())

    def test_extra_artifact_is_rejected(self):
        self.prepare()
        (self.final / "unexpected.txt").write_bytes(b"extra")
        self.assertNotEqual(self.run_step("Verify release assets").returncode, 0)


if __name__ == "__main__":
    unittest.main()
