#!/usr/bin/env python3
"""Tests for the pre-release acceptance runner."""

import json
import os
from pathlib import Path
import subprocess
import sys
import tempfile
import unittest
from unittest.mock import patch

sys.path.insert(0, str(Path(__file__).resolve().parent))
import pre_release_accept as accept


class PreReleaseAcceptTests(unittest.TestCase):
    def test_repo_version_parses_cargo_toml(self):
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            (root / "crates/retrobox-app").mkdir(parents=True)
            (root / "crates/retrobox-app/Cargo.toml").write_text(
                '[package]\nname = "retrobox-app"\nversion = "0.3.1"\n',
                encoding="utf-8",
            )
            self.assertEqual(accept.repo_version(root), "0.3.1")

    def test_hygiene_rejects_forbidden_untracked_rom(self):
        def fake_run(cmd, cwd=accept.ROOT, env=None, capture=False):
            if cmd[:2] == [sys.executable, "prototype/scripts/check-docs.py"]:
                return subprocess.CompletedProcess(cmd, 0, stdout="OK", stderr="")
            if cmd[:2] == ["bash", "-n"]:
                return subprocess.CompletedProcess(cmd, 0, stdout="", stderr="")
            if cmd[:3] == ["git", "diff", "--check"]:
                return subprocess.CompletedProcess(cmd, 0, stdout="", stderr="")
            if cmd[:2] == ["git", "status"]:
                return subprocess.CompletedProcess(cmd, 0, stdout="?? leak/test.nes\n", stderr="")
            return subprocess.CompletedProcess(cmd, 0, stdout="", stderr="")

        with patch.object(accept, "run_cmd", side_effect=fake_run):
            with self.assertRaisesRegex(RuntimeError, r"Forbidden untracked artifact\(s\): leak/test.nes"):
                accept.check_docs_scripts_hygiene(False)

    def test_run_acceptance_writes_json_and_tracks_pending(self):
        with tempfile.TemporaryDirectory() as tmp:
            report_path = Path(tmp) / "report.json"
            args = accept.build_parser().parse_args([
                "--mode", "quick",
                "--allow-partial-lock",
                "--json-out", str(report_path),
            ])
            with patch.object(accept, "check_core_lock_and_remote", return_value=("PASS", "lock-only")), \
                 patch.object(accept, "check_python_suites", return_value=("PASS", "4 suites")), \
                 patch.object(accept, "check_docs_scripts_hygiene", return_value=("PASS", "ok")), \
                 patch.object(accept, "check_rust", return_value=("PASS", "cargo check")), \
                 patch.object(accept, "run_cmd", return_value=subprocess.CompletedProcess(["git"], 0, stdout="deadbeef\n", stderr="")):
                code = accept.run_acceptance(args)
            self.assertEqual(code, 0)
            report = json.loads(report_path.read_text(encoding="utf-8"))
            self.assertEqual(report["git_head"], "deadbeef")
            statuses = {item["name"]: item["status"] for item in report["results"]}
            self.assertEqual(statuses["core-lock"], "PASS")
            self.assertEqual(statuses["macos-dist"], "PENDING")
            self.assertEqual(statuses["windows-crossover"], "PENDING")
            self.assertEqual(statuses["linux-native"], "PENDING")
            self.assertEqual(statuses["android-release"], "PENDING")
            self.assertEqual(statuses["android-upgrade"], "PENDING")
            self.assertEqual(statuses["release-manifest"], "PENDING")
            self.assertEqual(statuses["cross-platform-physical-signoff"], "PENDING")

    def test_skip_linux_records_skip_gate(self):
        with tempfile.TemporaryDirectory() as tmp:
            report_path = Path(tmp) / "report.json"
            args = accept.build_parser().parse_args([
                "--mode", "quick",
                "--skip-linux",
                "--json-out", str(report_path),
            ])
            with patch.object(accept, "check_core_lock_and_remote", return_value=("PASS", "lock-only")), \
                 patch.object(accept, "check_python_suites", return_value=("PASS", "5 suites")), \
                 patch.object(accept, "check_docs_scripts_hygiene", return_value=("PASS", "ok")), \
                 patch.object(accept, "check_rust", return_value=("PASS", "cargo check")), \
                 patch.object(accept, "run_cmd", return_value=subprocess.CompletedProcess(["git"], 0, stdout="deadbeef\n", stderr="")):
                code = accept.run_acceptance(args)
            self.assertEqual(code, 0)
            report = json.loads(report_path.read_text(encoding="utf-8"))
            statuses = {item["name"]: item["status"] for item in report["results"]}
            self.assertEqual(statuses["linux-native"], "SKIP")

    def test_macos_dist_rejects_dereferenced_symlink_and_bad_commit(self):
        with tempfile.TemporaryDirectory() as tmp:
            dist = Path(tmp)
            app_zip = dist / "RetroBox-0.3.1-macos-arm64.app.zip"
            app_zip.write_bytes(b"zip")
            (dist / "RetroBox-0.3.1-macos-arm64.dmg").write_bytes(b"dmg")
            (dist / "core-provenance-macos-v1.json").write_text(
                json.dumps({"commit": "local-preview-123"}), encoding="utf-8"
            )
            with patch.dict(os.environ, {"GITHUB_SHA": "deadbeef"}):
                with self.assertRaisesRegex(RuntimeError, "Strict commit required"):
                    accept.check_macos_dist(dist, "0.3.1", strict_commit=True)

            fake_app = dist / "unpack"
            res_dir = fake_app / "RetroBox.app/Contents/Resources"
            res_dir.mkdir(parents=True)
            (fake_app / "RetroBox.app/Contents/MacOS").mkdir(parents=True)
            # Plain file instead of symlink for libMoltenVK.dylib -> must fail P1-01 check
            (res_dir / "libMoltenVK.dylib").write_text("../Frameworks/libMoltenVK.dylib", encoding="utf-8")

            class FakeProv:
                @staticmethod
                def check_dist(*_a, **_kw):
                    return None

            def fake_run(cmd, cwd=accept.ROOT, env=None, capture=False):
                if cmd[0] == "ditto":
                    dst = Path(cmd[-1]) / "RetroBox.app/Contents/Resources"
                    dst.mkdir(parents=True, exist_ok=True)
                    (dst / "libMoltenVK.dylib").write_text("../Frameworks/libMoltenVK.dylib", encoding="utf-8")
                    return subprocess.CompletedProcess(cmd, 0, stdout="", stderr="")
                return subprocess.CompletedProcess(cmd, 0, stdout="", stderr="")

            with patch.object(accept, "_load_core_provenance", return_value=FakeProv()), \
                 patch.object(accept, "run_cmd", side_effect=fake_run):
                with self.assertRaisesRegex(RuntimeError, "MoltenVK symlink"):
                    accept.check_macos_dist(dist, "0.3.1")

    def test_android_release_checks_files_and_cert(self):
        with tempfile.TemporaryDirectory() as tmp:
            base = Path(tmp)
            with self.assertRaisesRegex(RuntimeError, "Missing or empty Android release"):
                accept.check_android_release(base, accept.PINNED_ANDROID_CERT_SHA256)
            for name in ("app-release.apk", "app-release.aab", "mapping.txt", "native-debug-symbols.zip"):
                (base / name).write_bytes(b"data")

            def fake_run(cmd, cwd=accept.ROOT, env=None, capture=False):
                if Path(cmd[0]).name == "apksigner":
                    return subprocess.CompletedProcess(cmd, 0, stdout="Signer #1 SHA-256 digest: deadbeef\n", stderr="")
                return subprocess.CompletedProcess(cmd, 0, stdout="", stderr="")

            with patch.object(accept, "find_tool", return_value=Path("/usr/bin/apksigner")), \
                 patch.object(accept, "run_cmd", side_effect=fake_run):
                with self.assertRaisesRegex(RuntimeError, "APK certificate SHA-256 mismatch"):
                    accept.check_android_release(base, accept.PINNED_ANDROID_CERT_SHA256)

    def test_summarize_cargo_test_output(self):
        sample = (
            "test result: ok. 120 passed; 0 failed; 3 ignored; 0 measured; 0 filtered out\n"
            "test result: ok. 5 passed; 0 failed; 1 ignored; 0 measured; 0 filtered out\n"
        )
        self.assertEqual(accept.summarize_cargo_test_output(sample), (2, 125, 0, 4))

    def test_macos_signing_private_vs_notarized(self):
        with tempfile.TemporaryDirectory() as tmp:
            dist = Path(tmp)
            (dist / "RetroBox-0.3.1-macos-arm64.app.zip").write_bytes(b"zip")
            (dist / "RetroBox-0.3.1-macos-arm64.dmg").write_bytes(b"dmg")
            (dist / "core-provenance-macos-v1.json").write_text(
                json.dumps({"commit": "52005488af4b2cf3"}), encoding="utf-8"
            )

            class FakeProv:
                @staticmethod
                def check_dist(*_a, **_kw):
                    return None

            signature = "Signature=adhoc\n"
            gatekeeper = []

            def fake_run(cmd, cwd=accept.ROOT, env=None, capture=False):
                if cmd[0] == "ditto":
                    app = Path(cmd[-1]) / "RetroBox.app"
                    res = app / "Contents/Resources"
                    fw = app / "Contents/Frameworks"
                    mac = app / "Contents/MacOS"
                    res.mkdir(parents=True, exist_ok=True)
                    fw.mkdir(parents=True, exist_ok=True)
                    mac.mkdir(parents=True, exist_ok=True)
                    (fw / "libMoltenVK.dylib").write_bytes(b"mvk")
                    (res / "libMoltenVK.dylib").symlink_to("../Frameworks/libMoltenVK.dylib")
                    for idx in range(26):
                        (res / f"core{idx}_libretro.dylib").write_bytes(b"core")
                    (mac / "retrobox").write_bytes(b"bin")
                    return subprocess.CompletedProcess(cmd, 0, stdout="", stderr="")
                if cmd[:2] == ["codesign", "-dv"]:
                    return subprocess.CompletedProcess(cmd, 0, stdout="", stderr=signature)
                if cmd[0] == "spctl":
                    gatekeeper.append(cmd)
                    return subprocess.CompletedProcess(cmd, gate_result, stdout="", stderr="")
                return subprocess.CompletedProcess(cmd, 0, stdout="", stderr="")

            with patch.object(accept, "_load_core_provenance", return_value=FakeProv()), \
                 patch.object(accept, "run_cmd", side_effect=fake_run):
                status, detail = accept.check_macos_dist(
                    dist, "0.3.1", pubkey_b64="TESTKEY", app_commit="52005488af4b2cf3",
                    strict_commit=True, macos_signing="private",
                )
                self.assertEqual(status, "PASS")
                self.assertIn("signing=private(adhoc)", detail)
                self.assertIn("release-pubkey=verified", detail)
                with self.assertRaisesRegex(RuntimeError, "Notarized macOS signing required"):
                    accept.check_macos_dist(
                        dist, "0.3.1", app_commit="52005488af4b2cf3",
                        strict_commit=True, macos_signing="notarized",
                    )

                signature = "Authority=Developer ID Application: RetroBox\n"
                gate_result = 0
                status, detail = accept.check_macos_dist(dist, "0.3.1", macos_signing="notarized",
                                                         app_commit="52005488af4b2cf3")
                self.assertEqual(status, "PASS")
                self.assertIn("signing=notarized", detail)
                self.assertEqual(gatekeeper[0][:-1], ["spctl", "-a", "-vvv", "-t", "execute"])
                self.assertEqual(Path(gatekeeper[0][-1]).name, "RetroBox.app")
                gate_result = 1
                with self.assertRaisesRegex(RuntimeError, "Gatekeeper"):
                    accept.check_macos_dist(dist, "0.3.1", macos_signing="notarized",
                                            app_commit="52005488af4b2cf3")

    def test_crossover_requires_both_checks_and_never_kills_bottle(self):
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            (root / "cores").mkdir()
            (root / "Shared").mkdir()
            for name in ["wine", "wineserver", "RetroBox.exe"]:
                (root / name).write_bytes(b"MZ")
            for i in range(26):
                (root / "cores" / f"{i}_libretro.dll").write_bytes(b"MZ")

            def check(key="KEY", strict=False):
                return accept.check_windows_crossover(root, "0.3.1", key, "Shared", root, root, strict)

            with patch.object(accept.py_platform, "system", return_value="Darwin"), patch.object(
                    accept.subprocess, "run") as run:
                for key in ["", "KEY"]:
                    self.assertEqual(check(key)[0], "PENDING")
                    self.assertEqual(check(key, True)[0], "FAIL")
                smoke = root / "runtime_smoke.exe"
                smoke.write_bytes(b"MZ")
                self.assertEqual(check(" ")[0], "PENDING")
                self.assertEqual(check("", True)[0], "FAIL")
                for artifact in [root / "RetroBox.exe", root / "cores/1_libretro.dll", smoke]:
                    artifact.write_bytes(b"")
                    with self.assertRaisesRegex(RuntimeError, "Empty"):
                        check()
                    artifact.write_bytes(b"MZ")
                run.assert_not_called()
                ok = subprocess.CompletedProcess([], 0, stdout="", stderr="")
                bad = subprocess.CompletedProcess([], 1, stdout="", stderr="error")
                for results, message in [([bad], "verify-release-build"), ([ok, bad], "runtime_smoke"),
                                         ([ok, ok], "summary")]:
                    run.reset_mock()
                    run.side_effect = results
                    with self.assertRaisesRegex(RuntimeError, message):
                        check()
                    self.assertEqual(run.call_count, len(results))
                    for call in run.call_args_list:
                        self.assertEqual(call.args[0][0], str(root / "wine"))

    def test_host_path_to_wine_and_crossover_check(self):
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            cx_bin = root / "cx/bin"
            bottles = root / "bottles"
            bottle = bottles / "RetroBoxQA"
            win_dir = bottle / "drive_c/RetroBox"
            (win_dir / "cores").mkdir(parents=True)
            cx_bin.mkdir(parents=True)
            (cx_bin / "wine").write_text("#!/bin/sh\n", encoding="utf-8")
            (win_dir / "RetroBox.exe").write_bytes(b"MZ")
            (win_dir / "runtime_smoke.exe").write_bytes(b"MZ")
            for idx in range(26):
                (win_dir / "cores" / f"core{idx}_libretro.dll").write_bytes(b"MZ")

            self.assertEqual(accept.host_path_to_wine(win_dir / "RetroBox.exe", bottle), "C:\\RetroBox\\RetroBox.exe")
            self.assertEqual(accept.host_path_to_wine(root / "external/foo.dll", bottle), f"Z:{str((root / 'external/foo.dll').resolve()).replace('/', chr(92))}")

            calls = []

            def fake_cx(_cx_bin, _bottle, _bottle_dir, cmd_args, extra_env=None, timeout=180):
                calls.append((cmd_args, extra_env))
                if cmd_args[0].endswith("runtime_smoke.exe"):
                    return subprocess.CompletedProcess(
                        cmd_args, 0,
                        stdout="test result: ok. 1 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out\n",
                        stderr="",
                    )
                return subprocess.CompletedProcess(cmd_args, 0, stdout="", stderr="")

            with patch.object(accept.py_platform, "system", return_value="Darwin"), \
                 patch.object(accept, "_run_crossover_cmd", side_effect=fake_cx), \
                 patch.object(accept.subprocess, "run") as other_process:
                status, detail = accept.check_windows_crossover(
                    win_dir, "0.3.1", pubkey_b64="PUBKEY", bottle="RetroBoxQA",
                    cx_bin=cx_bin, bottles_root=bottles,
                )
            self.assertEqual(status, "PASS")
            self.assertIn("26 DLLs", detail)
            self.assertIn("release-pubkey=verified", detail)
            self.assertIn("abi-probe=ok", detail)
            self.assertEqual(len(calls), 2)
            other_process.assert_not_called()


if __name__ == "__main__":
    unittest.main()
