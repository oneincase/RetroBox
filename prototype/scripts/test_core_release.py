"""Offline tests of the archive boundary, independent of GitHub and core binaries."""
import io
import json
from pathlib import Path
import tarfile
import tempfile
import unittest
from unittest.mock import patch

import core_release as release


class CoreRelease(unittest.TestCase):
    def setUp(self):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.root = Path(tmp.name)
        self.out = self.root / "installed"
        self.archive = self.root / "retrobox-cores-android-arm64-v1.tar.gz"
        self.pin = dict(version="v1", commit="a" * 40, manifest="b" * 64, archives={})
        self.source = self.root / "source"
        self.libs = self.source / "jniLibs/arm64-v8a"
        self.libs.mkdir(parents=True)
        self.legal = self.source / "assets/licenses"
        self.legal.mkdir(parents=True)
        for i in range(26):
            (self.libs / f"lib{i}_libretro.so").write_bytes(bytes([i]))
        license_file = self.legal / "license"
        license_file.write_text("example")
        self.record = dict(platform="android", lock=release.sha(release.LOCK),
                           manifest=self.pin["manifest"], commit=self.pin["commit"],
                           cores={f.name: release.sha(f) for f in self.libs.iterdir()},
                           licenses={"license": release.sha(license_file)})
        self.pack()

    def pack(self):
        (self.legal / "core-build-v1.json").write_text(json.dumps(self.record))
        with tarfile.open(self.archive, "w:gz") as bundle:
            bundle.add(self.source, arcname=".")
        self.pin["archives"]["android-arm64"] = release.sha(self.archive)

    def install(self):
        with patch.object(release, "PIN") as pin:
            pin.read_text.return_value = json.dumps(self.pin)
            release.install("android", self.out, self.root)

    def test_offline_and_existing_output(self):
        self.install()
        self.assertEqual(release.verify("android", self.out, self.pin), self.record)
        with self.assertRaises(FileExistsError):
            self.install()
        self.assertEqual(release.verify("android", self.out, self.pin), self.record)

    def test_cache_corruption(self):
        self.archive.write_bytes(b"tampered")
        with self.assertRaisesRegex(ValueError, "checksum"):
            self.install()
        self.assertFalse(self.out.exists())

    def test_bad_download_never_enters_cache(self):
        self.archive.unlink()
        with patch.object(release, "download", side_effect=lambda p, n, f: f.write_bytes(b"x")):
            with self.assertRaisesRegex(ValueError, "checksum"):
                self.install()
        self.assertFalse(self.archive.exists())
        self.assertFalse(self.out.exists())

    def test_wrong_revision_or_platform(self):
        for key in ("commit", "platform", "manifest", "lock"):
            with self.subTest(field=key), patch.dict(self.record, {key: "wrong"}):
                self.pack()
                with self.assertRaisesRegex(ValueError, "provenance"):
                    self.install()
                self.assertFalse(self.out.exists())

    def test_bad_inventory_or_license(self):
        (self.legal / "license").write_text("modified")
        self.pack()
        with self.assertRaisesRegex(ValueError, "license"):
            self.install()
        (self.libs / "lib0_libretro.so").unlink()
        self.pack()
        with self.assertRaisesRegex(ValueError, "26"):
            self.install()
        self.assertFalse(self.out.exists())

    def test_reject_unsafe_members(self):
        for name, kind in [("../escaped", tarfile.REGTYPE), ("/tmp/escaped", tarfile.REGTYPE),
                           ("C:/escaped", tarfile.REGTYPE), ("..\\escaped", tarfile.REGTYPE),
                           ("link", tarfile.SYMTYPE), ("link", tarfile.LNKTYPE)]:
            with self.subTest(name=name, kind=kind):
                with tarfile.open(self.archive, "w:gz") as bundle:
                    entry = tarfile.TarInfo(name)
                    entry.type = kind
                    entry.linkname = "../escaped"
                    bundle.addfile(entry, io.BytesIO())
                self.pin["archives"]["android-arm64"] = release.sha(self.archive)
                with self.assertRaisesRegex(ValueError, "unsafe"):
                    self.install()
                self.assertFalse(self.out.exists())

    def test_chunked_download_retries_truncated_parts(self):
        payload = b"retrobox-core-chunk-" * 40
        pin = dict(version="1")
        releases = [[dict(tag_name="cores-v1", assets=[
            dict(id=42, name="bundle.tar.gz", state="uploaded", size=len(payload))
        ])]]
        seen_ranges = []
        seen_timeouts = []
        attempts = {}

        def fake_run(cmd, stdout=None, env=None, timeout=None):
            seen_timeouts.append(timeout)
            range_hdr = next((c for c in cmd if c.startswith("Range: bytes=")), "")
            seen_ranges.append(range_hdr)
            start, end = map(int, range_hdr.split("=")[1].split("-"))
            count = attempts.get(start, 0) + 1
            attempts[start] = count
            if start == 0 and count == 1:
                stdout.write(payload[:5])
                return type("Res", (), {"returncode": 1})()
            if start == 0 and count == 2:
                raise release.subprocess.TimeoutExpired(cmd, timeout or 1)
            stdout.write(payload[start:end + 1])
            return type("Res", (), {"returncode": 0})()

        out = self.root / "downloaded.tar.gz"
        with patch.object(release, "CHUNK_BYTES", 128), \
             patch.object(release.subprocess, "check_output", return_value=json.dumps(releases).encode()), \
             patch.object(release.subprocess, "run", side_effect=fake_run):
            release.download(pin, "bundle.tar.gz", out)
        self.assertEqual(out.read_bytes(), payload)
        self.assertTrue(seen_timeouts and all(t == 180 for t in seen_timeouts))
        self.assertGreater(len(seen_ranges), len(range(0, len(payload), 128)) + 1)

    def test_verify_lock_and_check_remote(self):
        full_pin = dict(
            version="2026.12.30-rc.1",
            commit="a" * 40,
            manifest="b" * 64,
            archives={t: str(i) * 64 for i, t in enumerate(release.TARGET.values(), start=1)},
        )
        release.verify_lock(full_pin, tuple(release.TARGET.values()))
        incomplete = dict(full_pin, archives={"android-arm64": "1" * 64})
        with self.assertRaisesRegex(ValueError, "missing core archive digests"):
            release.verify_lock(incomplete, tuple(release.TARGET.values()))
        releases = [[dict(
            tag_name="cores-v" + full_pin["version"],
            assets=[dict(name=f"retrobox-cores-{t}-{full_pin['version']}.tar.gz",
                         state="uploaded", size=123, digest=f"sha256:{d}")
                    for t, d in full_pin["archives"].items()],
        )]]
        with patch.object(release.subprocess, "check_output",
                          side_effect=[release.subprocess.CalledProcessError(1, "gh"), json.dumps(releases).encode()]):
            release.check_remote(full_pin, tuple(release.TARGET.values()))
        releases[0][0]["assets"][0]["digest"] = "sha256:" + ("9" * 64)
        with patch.object(release.subprocess, "check_output", return_value=json.dumps(releases).encode()):
            with self.assertRaisesRegex(ValueError, "remote digest mismatch"):
                release.check_remote(full_pin, tuple(release.TARGET.values()))


if __name__ == "__main__":
    unittest.main()
