"""Offline negative tests for the core input and release gates."""
import core_snapshot as snapshot
import json
import os
from pathlib import Path
import tarfile
import tempfile
import unittest
from unittest.mock import patch
import zipfile

import core_inputs as inputs
import core_provenance as gate


class CoreInputs(unittest.TestCase):
    def setUp(self):
        temp = tempfile.TemporaryDirectory()
        self.addCleanup(temp.cleanup)
        self.root = Path(temp.name)

    def test_snapshot_retains_exact_bytes_for_offline_verification(self):
        name = "fixture_libretro.so"
        path = self.root / "sample.zip"
        with zipfile.ZipFile(path, "w") as z:
            z.writestr(name, b"expected")
        crc, _ = inputs.inspect_zip(path, name)

        def download(url, dest):
            if ".index-extended?review=" in url:
                dest.write_text(f"2026-12-27 {crc} {name}.zip")
            else:
                self.assertEqual(url, f"https://fixture/{name}.zip?retrobox=2026-12-27")
                dest.write_bytes(path.read_bytes())

        with patch.object(snapshot, "sources", return_value=[("https://fixture/", [name])]), \
                patch.object(snapshot, "download", download):
            lock = snapshot.snapshot(self.root)
        with patch.object(inputs, "load_lock", return_value=lock), \
                patch.object(inputs, "download", side_effect=AssertionError):
            inputs.install(name, self.root / "out", self.root)
        self.assertEqual((self.root / "out" / name).read_bytes(), b"expected")

    def test_inventory_is_complete(self):
        self.assertEqual(len(inputs.load_lock()), 61)
        for platform in gate.TARGETS:
            self.assertEqual(len(gate.expected(platform)), 26)

    def test_cache_tampering_and_wrong_payload_leave_existing_core_untouched(self):
        name = "fixture_libretro.so"
        out = self.root / "out"
        out.mkdir()
        path = self.root / "sample.zip"
        with zipfile.ZipFile(path, "w") as z:
            z.writestr(name, b"expected")
        crc, member = inputs.inspect_zip(path, name)
        rec = dict(sha256=inputs.sha(path), member_sha256=member, crc32=crc)
        cached = path.rename(self.root / (rec["sha256"] + ".zip"))
        with patch.object(inputs, "load_lock", return_value={name: rec}):
            inputs.install(name, out, self.root)
            rec["member_sha256"] = "0" * 64
            with self.assertRaisesRegex(ValueError, "payload mismatch"):
                inputs.install(name, out, self.root)
            cached.write_bytes(b"changed")
            with self.assertRaisesRegex(ValueError, "SHA-256 mismatch"):
                inputs.install(name, out, self.root)
        self.assertEqual((out / name).read_bytes(), b"expected")

    def test_wrong_member_and_extra_file_rejected(self):
        for names in [("../other",), ("core", "other")]:
            path = self.root / "test.zip"
            with zipfile.ZipFile(path, "w") as z:
                for name in names:
                    z.writestr(name, b"sample")
            with self.assertRaises(ValueError):
                inputs.inspect_zip(path, "core")

    def test_bad_tool_cannot_replace_existing_binary(self):
        target = self.root / "tool"
        target.write_bytes(b"previous")
        with patch.object(inputs, "download", side_effect=lambda url, dest: dest.write_bytes(b"bad")):
            with self.assertRaisesRegex(ValueError, "SHA-256 mismatch"):
                inputs.tool("llvm.sh", target)
        self.assertEqual(target.read_bytes(), b"previous")

    def test_artifact_requires_origin_workflow_success_commit_expiry_and_digest(self):
        repo = {"full_name": "org/project"}
        run = dict(id=123, path=".github/workflows/cores-ci.yml", status="completed",
                   conclusion="success", head_sha="expected", event="workflow_dispatch",
                   repository=repo, head_repository=repo)
        item = dict(id=1, expired=False, name="cores-linux-x86_64", digest="sha256:" + "1"*64,
                    workflow_run={"id": 123, "head_sha": "expected"})

        def select(meta, artifacts):
            return gate.select_artifact(meta, artifacts, "org/project", "expected", "123", item["name"])

        self.assertEqual(select(run, [item]), item)
        for key, value in [("path", "other.yml"), ("status", "queued"), ("conclusion", "failure"),
                           ("head_sha", "other"), ("event", "pull_request"),
                           ("head_repository", {"full_name": "fork/project"})]:
            with self.assertRaises(ValueError):
                select(dict(run, **{key: value}), [item])
        for invalid in [[], [item, item], [dict(item, expired=True)], [dict(item, digest=None)],
                        [dict(item, workflow_run={"id": 124, "head_sha": "expected"})]]:
            with self.assertRaises(ValueError):
                select(run, invalid)

    def test_final_archives_require_correct_core_location_and_content(self):
        for platform, prefix, suffix in [
            ("windows", "RetroBox/cores", ".zip"), ("macos", "RetroBox.app/Contents/Resources", ".zip"),
            ("linux", "RetroBox.AppDir/usr/lib/retrobox/cores", ".tar.gz")
        ]:
            folder = self.root / platform
            folder.mkdir()
            for name in gate.expected(platform):
                (folder / name).write_bytes(name.encode())
            package = self.root / (platform + suffix)
            if suffix == ".zip":
                with zipfile.ZipFile(package, "w") as z:
                    for p in folder.iterdir():
                        z.write(p, prefix + "/" + p.name)
            else:
                with tarfile.open(package, "w:gz") as tar:
                    tar.add(folder, prefix)
            self.assertEqual(gate.inspect_package(platform, package), gate.inventory(platform, folder))
            next(folder.iterdir()).write_bytes(b"unexpected")
            self.assertNotEqual(gate.inspect_package(platform, package), gate.inventory(platform, folder))
        with zipfile.ZipFile(self.root / "bad.zip", "w") as z:
            z.writestr("wrong/gambatte_libretro.dll", b"wrong")
        with self.assertRaises(ValueError):
            gate.inspect_package("windows", self.root / "bad.zip")

    @patch.dict(os.environ, GITHUB_SHA="candidate")
    def test_signing_rechecks_all_six_files(self):
        version = "0.3.1"
        for platform in gate.TARGETS:
            record = dict(commit="candidate", platform=platform, lock=gate.sha(gate.LOCK),
                          staged=dict.fromkeys(gate.expected(platform), "1"*64), packages={})
            for name in gate.filenames(platform, version):
                path = self.root / name
                path.write_bytes(name.encode())
                record["packages"][name] = gate.sha(path)
            (self.root / f"core-provenance-{platform}-v1.json").write_text(json.dumps(record))
        gate.check_dist(self.root, version)
        for platform in gate.TARGETS:
            for name in gate.filenames(platform, version):
                path = self.root / name
                path.write_bytes(b"substituted")
                with self.assertRaisesRegex(ValueError, "SHA-256 mismatch"):
                    gate.check_dist(self.root, version)
                path.write_bytes(name.encode())


if __name__ == "__main__":
    unittest.main()
