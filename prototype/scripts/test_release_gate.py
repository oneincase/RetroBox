"""Offline release checks. All keys are ephemeral."""
import base64
import hashlib
import json
import os
from pathlib import Path
import subprocess
import sys
import tempfile
import unittest

from cryptography.exceptions import InvalidSignature
from cryptography.hazmat.primitives import serialization
from cryptography.hazmat.primitives.asymmetric.ed25519 import Ed25519PrivateKey

from release_gate import metadata, verify_keys


def keys():
    seed = os.urandom(32)
    public = Ed25519PrivateKey.from_private_bytes(seed).public_key()
    raw = public.public_bytes(serialization.Encoding.Raw, serialization.PublicFormat.Raw)
    return base64.b64encode(raw).decode(), base64.b64encode(seed).decode()


class ReleaseGateTests(unittest.TestCase):
    def test_manual_and_tag_routes(self):
        for channel in (None, "stable"):
            self.assertEqual(metadata("v0.3.1", channel, "0.3.1")["tag"], "v0.3.1")
        for channel in (None, "beta"):
            for version in ("0.3.1-beta.2", "v0.3.1-rc.1"):
                self.assertEqual(metadata(version, channel, "0.3.1")["tag"], "beta-latest")

    def test_reject_mislabelled_or_invalid_builds(self):
        for raw, channel in [("0.3.1", "beta"), ("0.3.1-beta.1", "stable"),
                             ("0.3.0", "stable"), ("0.3.1-beta.01", None),
                             ("0.3.1\ntag=test", None), ("0.3.1+meta", None)]:
            with self.assertRaises(ValueError):
                metadata(raw, channel, "0.3.1")

    def test_require_matching_keys(self):
        public, private = keys()
        verify_keys(public, private)
        with self.assertRaises(InvalidSignature):
            verify_keys(public, keys()[1])
        for pair in [(public, ""), ("", private)]:
            with self.assertRaises(ValueError):
                verify_keys(*pair)

    def test_joint_release_requires_all_seven_packages(self):
        public, private = keys()
        with tempfile.TemporaryDirectory() as folder:
            output = Path(folder) / "release-v1.json"
            cmd = [sys.executable, str(Path(__file__).with_name("sign-release-manifest.py")),
                   "--version", "0.3.1", "--base-url", "https://example.invalid",
                   "--output", str(output)]
            env = dict(os.environ, RETROBOX_UPDATE_PUBKEY_B64=public,
                       RETROBOX_RELEASE_SIGNING_KEY=private)
            from core_provenance import TARGETS, filenames
            packages = {name for platform in TARGETS for name in filenames(platform, "0.3.1")}
            apk = Path(folder) / "RetroBox-0.3.1-android-arm64.apk"
            workflow = Path(__file__).resolve().parents[2] / ".github/workflows/release.yml"
            for line in workflow.read_text().splitlines():
                if not line.strip().startswith('--artifact "'):
                    continue
                spec = line.split('"')[1].replace("${VERSION}", "0.3.1")
                key, kind, path = spec.split("=")
                file = Path(folder) / Path(path).name
                if file != apk:
                    packages.remove(file.name)
                    file.write_bytes(b"desktop")
                cmd.extend(["--artifact", f"{key}={kind}={file}"])
            self.assertFalse(packages)
            self.assertNotEqual(subprocess.run(cmd, env=env, capture_output=True).returncode, 0)
            apk.write_bytes(b"android")
            subprocess.run(cmd, env=env, check=True)
            artifacts = json.loads(output.read_text())["artifacts"]
            self.assertEqual(len(artifacts), 7)
            self.assertEqual(artifacts["android-arm64-apk"], dict(
                kind="apk", url=f"https://example.invalid/{apk.name}",
                size_bytes=7, sha256=hashlib.sha256(b"android").hexdigest()))
            verify_cmd = [
                sys.executable, str(Path(__file__).with_name("sign-release-manifest.py")),
                "--verify", str(output),
                "--version", "0.3.1",
                "--channel", "stable",
                "--base-url", "https://example.invalid",
                "--dist-dir", folder,
                "--require-all-artifacts",
            ]
            subprocess.run(verify_cmd, env=env, check=True)
            apk.write_bytes(b"tampered")
            self.assertNotEqual(subprocess.run(verify_cmd, env=env, capture_output=True).returncode, 0)
            apk.write_bytes(b"android")
            tampered = json.loads(output.read_text())
            tampered["min_updater_version"] = "0.3.1-rc.1"
            output.write_text(json.dumps(tampered))
            self.assertNotEqual(subprocess.run(verify_cmd, env=env, capture_output=True).returncode, 0)
            self.assertNotEqual(
                subprocess.run(verify_cmd, env=dict(env, RETROBOX_UPDATE_PUBKEY_B64=keys()[0]),
                               capture_output=True).returncode,
                0,
            )

    def test_manifest_round_trip(self):
        public, private = keys()
        with tempfile.TemporaryDirectory() as folder:
            archive = Path(folder) / "test.dmg"
            output = Path(folder) / "release-v1.json"
            cmd = [sys.executable, str(Path(__file__).with_name("sign-release-manifest.py")),
                   "--version", "0.3.1", "--base-url", "https://example.invalid",
                   "--artifact", f"macos-aarch64-dmg=dmg={archive}", "--output", str(output)]
            env = dict(os.environ, RETROBOX_UPDATE_PUBKEY_B64=public,
                       RETROBOX_RELEASE_SIGNING_KEY=private)
            archive.write_bytes(b"")
            self.assertNotEqual(subprocess.run(cmd, env=env, capture_output=True).returncode, 0)
            archive.write_bytes(b"sample")
            subprocess.run(cmd, env=env, check=True)
            manifest = json.loads(output.read_text())
            self.assertEqual(manifest["artifacts"]["macos-aarch64-dmg"]["size_bytes"], 6)
            self.assertTrue(manifest["signature_ed25519"])
            self.assertEqual(manifest["min_updater_version"], "0.3.1-rc.2")
            for old in ("0.2.0", "0.3.1-rc.1", ""):
                self.assertNotEqual(subprocess.run(cmd + ["--min-updater", old], env=env,
                                                    capture_output=True).returncode, 0)
            env["RETROBOX_UPDATE_PUBKEY_B64"] = keys()[0]
            self.assertNotEqual(subprocess.run(cmd, env=env, capture_output=True).returncode, 0)


if __name__ == "__main__":
    unittest.main()
