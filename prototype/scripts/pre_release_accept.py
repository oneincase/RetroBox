#!/usr/bin/env python3
"""Unified pre-release acceptance runner for RetroBox."""

import argparse
from dataclasses import asdict, dataclass
import importlib.util
import json
import os
from pathlib import Path
import platform as py_platform
import re
import shutil
import subprocess
import sys
import tempfile
import time
import zipfile

ROOT = Path(__file__).resolve().parents[2]
PINNED_ANDROID_CERT_SHA256 = "5557c8b4f3c10bd99ac20d7011e0c16cb1e91b611cd8b192e196d858e0fad4c8"
CROSSOVER_BIN = Path("/Applications/CrossOver.app/Contents/SharedSupport/CrossOver/bin")
CROSSOVER_BOTTLES_ROOT = Path.home() / "Library/Application Support/CrossOver/Bottles"
FORBIDDEN_UNTRACKED_SUFFIXES = (
    ".nes", ".fds", ".nds", ".gba", ".gbc", ".gb", ".sfc", ".smc",
    ".z64", ".n64", ".v64", ".iso", ".cso", ".rvz", ".chd", ".3ds",
    ".cia", ".vpk", ".wua", ".wux", ".jks", ".keystore", ".p12",
)
PYTHON_SUITES = (
    "test_release_gate.py",
    "test_core_inputs.py",
    "test_core_release.py",
    "test_lan_accept.py",
    "test_pre_release_accept.py",
)


@dataclass
class GateResult:
    name: str
    status: str  # PASS | FAIL | PENDING | SKIP
    duration_s: float
    detail: str


def repo_version(root=ROOT):
    cargo = (root / "crates/retrobox-app/Cargo.toml").read_text(encoding="utf-8")
    match = re.search(r'^version\s*=\s*"([^"]+)"', cargo, re.MULTILINE)
    if not match:
        raise ValueError("Missing retrobox-app version in Cargo.toml")
    return match.group(1)


def find_crypto_python():
    candidates = [
        sys.executable,
        "/opt/homebrew/bin/python3.14",
        shutil.which("python3.14"),
        "/usr/bin/python3",
        shutil.which("python3"),
    ]
    seen = set()
    for cand in candidates:
        if not cand or cand in seen:
            continue
        seen.add(cand)
        if not Path(cand).exists():
            continue
        probe = subprocess.run(
            [cand, "-c", "import cryptography"],
            stdout=subprocess.DEVNULL,
            stderr=subprocess.DEVNULL,
        )
        if probe.returncode == 0:
            return cand
    return None


def find_tool(pattern_globs, name):
    found = shutil.which(name)
    if found:
        return Path(found)
    sdk_roots = [
        os.environ.get("ANDROID_HOME"),
        os.environ.get("ANDROID_SDK_ROOT"),
        str(Path.home() / "Library/Android/sdk"),
        str(ROOT / "target/android-tools"),
    ]
    for root in sdk_roots:
        if not root:
            continue
        base = Path(root)
        if not base.exists():
            continue
        for glob in pattern_globs:
            matches = sorted(base.glob(glob), reverse=True)
            if matches:
                return matches[0]
    return None


def run_cmd(cmd, cwd=ROOT, env=None, capture=False):
    merged_env = os.environ.copy()
    if env:
        merged_env.update(env)
    return subprocess.run(
        cmd,
        cwd=cwd,
        env=merged_env,
        text=True,
        capture_output=capture,
    )


def _record(results, name, fn):
    start = time.monotonic()
    try:
        status, detail = fn()
    except Exception as exc:  # noqa: BLE001 - report clean gate failure summary
        status, detail = "FAIL", str(exc)
    res = GateResult(name=name, status=status, duration_s=round(time.monotonic() - start, 2), detail=detail)
    results.append(res)
    print(f"[{res.status}] {res.name} ({res.duration_s:.2f}s): {res.detail}", flush=True)
    return res


def check_core_lock_and_remote(allow_partial, with_remote):
    cmd = [sys.executable, "prototype/scripts/core_release.py", "--check-lock"]
    if not allow_partial:
        cmd.append("--require-all")
    if with_remote:
        cmd.append("--check-remote")
    proc = run_cmd(cmd, capture=True)
    if proc.returncode != 0:
        raise RuntimeError((proc.stderr or proc.stdout).strip())
    scope = "partial" if allow_partial else "all-4-platforms"
    mode = "lock+remote" if with_remote else "lock-only"
    return "PASS", f"{mode} ({scope})"


def check_python_suites():
    py = find_crypto_python()
    if not py:
        raise RuntimeError("No Python interpreter with cryptography installed found")
    skip_self = os.environ.get("RETROBOX_SKIP_ACCEPT_SELF_TEST") == "1"
    ran = []
    for suite in PYTHON_SUITES:
        if skip_self and suite == "test_pre_release_accept.py":
            continue
        proc = run_cmd([py, f"prototype/scripts/{suite}"], capture=True)
        if proc.returncode != 0:
            raise RuntimeError(f"{suite} failed:\n{(proc.stderr or proc.stdout).strip()}")
        ran.append(suite)
    return "PASS", f"{len(ran)} suites via {Path(py).name}"


def check_docs_scripts_hygiene(require_actionlint=False):
    docs = run_cmd([sys.executable, "prototype/scripts/check-docs.py"], capture=True)
    if docs.returncode != 0:
        raise RuntimeError((docs.stderr or docs.stdout).strip())
    scripts = sorted((ROOT / "prototype/scripts").glob("*.sh"))
    for script in scripts:
        syntax = run_cmd(["bash", "-n", str(script)], capture=True)
        if syntax.returncode != 0:
            raise RuntimeError(f"bash -n failed for {script.name}: {syntax.stderr.strip()}")
    diff_chk = run_cmd(["git", "diff", "--check"], capture=True)
    if diff_chk.returncode != 0:
        raise RuntimeError(f"git diff --check failed:\n{diff_chk.stdout.strip()}")
    status = run_cmd(["git", "status", "--porcelain", "--untracked-files=normal"], capture=True)
    if status.returncode != 0:
        raise RuntimeError(f"git status failed: {status.stderr.strip()}")
    bad_untracked = []
    for line in status.stdout.splitlines():
        if not line.startswith("?? "):
            continue
        rel = line[3:].strip()
        low = rel.lower()
        if low.endswith(FORBIDDEN_UNTRACKED_SUFFIXES):
            bad_untracked.append(rel)
    if bad_untracked:
        raise RuntimeError(f"Forbidden untracked artifact(s): {', '.join(bad_untracked)}")
    actionlint = shutil.which("actionlint")
    if not actionlint and Path("/tmp/rb-power.5WgI0b/actionlint").is_file():
        actionlint = "/tmp/rb-power.5WgI0b/actionlint"
    lint_note = "actionlint=pending"
    if actionlint:
        workflows = [str(p) for p in sorted((ROOT / ".github/workflows").glob("*.yml"))]
        lint = run_cmd([actionlint, *workflows], capture=True)
        if lint.returncode != 0:
            raise RuntimeError(f"actionlint failed:\n{(lint.stderr or lint.stdout).strip()}")
        lint_note = "actionlint=ok"
    elif require_actionlint:
        raise RuntimeError("actionlint binary not found")
    return "PASS", f"docs ok, {len(scripts)} sh scripts ok, whitespace/untracked ok, {lint_note}"


def summarize_cargo_test_output(stdout):
    passed = failed = ignored = binaries = 0
    pattern = re.compile(r"test result: \w+\.\s+(\d+)\s+passed;\s+(\d+)\s+failed;\s+(\d+)\s+ignored;")
    for line in stdout.splitlines():
        match = pattern.search(line)
        if match:
            binaries += 1
            passed += int(match.group(1))
            failed += int(match.group(2))
            ignored += int(match.group(3))
    return binaries, passed, failed, ignored


def check_rust(run_tests):
    env = {"CARGO_INCREMENTAL": "0", "RUSTFLAGS": "-D warnings"}
    chk = run_cmd(["cargo", "check", "--locked", "--workspace", "--all-targets"], env=env, capture=True)
    if chk.returncode != 0:
        raise RuntimeError((chk.stderr or chk.stdout)[-2000:])
    if not run_tests:
        return "PASS", "cargo check --locked --workspace --all-targets (-D warnings)"
    tst = run_cmd(["cargo", "test", "--locked", "--workspace", "--no-fail-fast"], env=env, capture=True)
    if tst.returncode != 0:
        raise RuntimeError((tst.stderr or tst.stdout)[-2500:])
    binaries, passed, failed, ignored = summarize_cargo_test_output(tst.stdout)
    return "PASS", f"cargo check & test ({passed} passed, {failed} failed, {ignored} ignored across {binaries} binaries)"


def stage_macos_core_root(tmp_dir, explicit_dir=None):
    core_root = Path(tmp_dir) / "core-repo"
    dist_macos = core_root / "dist" / "macos"
    if explicit_dir:
        src = Path(explicit_dir).resolve()
        if not (src / "fceumm_libretro.dylib").is_file():
            raise RuntimeError(f"Missing fceumm_libretro.dylib in {src}")
        (core_root / "dist").mkdir(parents=True, exist_ok=True)
        dist_macos.symlink_to(src)
    else:
        sibling = ROOT.parent / "RetroBoxCore" / "dist" / "macos"
        if len(list(sibling.glob("*_libretro.dylib"))) >= 26:
            (core_root / "dist").mkdir(parents=True, exist_ok=True)
            dist_macos.symlink_to(sibling)
            fb = ROOT.parent / "RetroBoxCore" / "assets" / "freebios"
            if fb.is_dir():
                (core_root / "assets").mkdir(parents=True, exist_ok=True)
                (core_root / "assets" / "freebios").symlink_to(fb)
        else:
            proc = run_cmd([sys.executable, "prototype/scripts/core_release.py", "macos", str(dist_macos)], capture=True)
            if proc.returncode != 0:
                raise RuntimeError((proc.stderr or proc.stdout).strip())
    if not (core_root / "assets" / "freebios").exists():
        candidate_fb = dist_macos / "freebios"
        fallback_fb = ROOT / "platforms" / "macos" / "freebios"
        target_fb = candidate_fb if candidate_fb.is_dir() else fallback_fb
        if target_fb.is_dir():
            (core_root / "assets").mkdir(parents=True, exist_ok=True)
            (core_root / "assets" / "freebios").symlink_to(target_fb)
    return core_root


def check_core_abi_probe(explicit_dir=None):
    if py_platform.system() != "Darwin":
        return "PENDING", f"ABI probe runs per-OS; current host is {py_platform.system()}"
    with tempfile.TemporaryDirectory() as tmp:
        core_root = stage_macos_core_root(tmp, explicit_dir)
        proc = run_cmd(
            [
                "cargo", "test", "--locked", "-p", "retrobox-app", "--test", "runtime_smoke",
                "all_bundled_cores_pass_abi_and_loader_probe", "--", "--ignored", "--nocapture",
            ],
            env={"RETROBOX_CORE_DIR": str(core_root)},
            capture=True,
        )
        if proc.returncode != 0:
            raise RuntimeError((proc.stderr or proc.stdout)[-2000:])
    return "PASS", "26 cores passed macOS ABI & loader probe"


def check_webdav_https():
    proc = run_cmd([sys.executable, "prototype/scripts/verify-webdav-https.py"], capture=True)
    if proc.returncode != 0:
        raise RuntimeError((proc.stderr or proc.stdout)[-2000:])
    passes = [line.strip() for line in proc.stdout.splitlines() if line.startswith("PASS ")]
    if len(passes) != 3:
        raise RuntimeError(f"Expected 3 WebDAV phases, got output:\n{proc.stdout}")
    return "PASS", "; ".join(passes)


def _load_core_provenance():
    path = Path(__file__).with_name("core_provenance.py")
    spec = importlib.util.spec_from_file_location("core_provenance", path)
    mod = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(mod)
    return mod


def check_macos_dist(dist_dir, version, pubkey_b64="", rc1_app=None, nes_rom=None,
                     app_commit=None, strict_commit=False, macos_signing="private"):
    dist = Path(dist_dir)
    if not dist.is_dir():
        raise RuntimeError(f"macOS dist directory not found: {dist}")
    prov_path = dist / "core-provenance-macos-v1.json"
    if not prov_path.is_file():
        raise RuntimeError(f"Missing core provenance manifest: {prov_path}")
    rec = json.loads(prov_path.read_text(encoding="utf-8"))
    rec_commit = str(rec.get("commit", ""))
    if strict_commit and rec_commit.startswith("local-preview-"):
        raise RuntimeError(f"Strict commit required, found preview commit: {rec_commit}")
    target_commit = app_commit or os.environ.get("GITHUB_SHA") or rec_commit
    if not target_commit:
        raise RuntimeError("Missing app commit in provenance manifest and environment")
    if strict_commit and target_commit.startswith("local-preview-"):
        raise RuntimeError(f"Strict commit required, found preview commit: {target_commit}")
    prov = _load_core_provenance()
    prev_sha = os.environ.get("GITHUB_SHA")
    os.environ["GITHUB_SHA"] = target_commit
    try:
        prov.check_dist(dist, version, ("macos",))
    finally:
        if prev_sha is None:
            os.environ.pop("GITHUB_SHA", None)
        else:
            os.environ["GITHUB_SHA"] = prev_sha
    app_zip = dist / f"RetroBox-{version}-macos-arm64.app.zip"
    with tempfile.TemporaryDirectory() as tmp:
        ext = Path(tmp) / "unpacked"
        ext.mkdir()
        unpack = run_cmd(["ditto", "-x", "-k", str(app_zip), str(ext)], capture=True)
        if unpack.returncode != 0:
            raise RuntimeError(f"ditto unpack failed: {unpack.stderr.strip()}")
        app = ext / "RetroBox.app"
        if not app.is_dir():
            raise RuntimeError("Missing RetroBox.app after ditto unpack")
        molten_link = app / "Contents/Resources/libMoltenVK.dylib"
        if not molten_link.is_symlink():
            raise RuntimeError(f"MoltenVK symlink was dereferenced/missing: {molten_link}")
        cores = list((app / "Contents/Resources").glob("*_libretro.dylib"))
        if len(cores) != 26:
            raise RuntimeError(f"Expected 26 bundled dylibs, found {len(cores)}")
        sign = run_cmd(["codesign", "--verify", "--deep", "--strict", str(app)], capture=True)
        if sign.returncode != 0:
            raise RuntimeError(f"codesign --verify failed: {sign.stderr.strip()}")
        sign_info = run_cmd(["codesign", "-dv", "--verbose=4", str(app)], capture=True)
        if sign_info.returncode != 0:
            raise RuntimeError(f"codesign -dv failed: {(sign_info.stderr or sign_info.stdout).strip()}")
        sign_text = f"{sign_info.stdout}\n{sign_info.stderr}"
        is_adhoc = "Signature=adhoc" in sign_text
        authorities = [
            line.split("=", 1)[1].strip()
            for line in sign_text.splitlines()
            if line.startswith("Authority=")
        ]
        if macos_signing == "notarized":
            if is_adhoc or not authorities:
                raise RuntimeError("Notarized macOS signing required, found ad-hoc/unsigned bundle")
            spctl = run_cmd(["spctl", "-a", "-vvv", "-t", "install", str(app)], capture=True)
            if spctl.returncode != 0:
                raise RuntimeError(f"spctl Gatekeeper check failed: {(spctl.stderr or spctl.stdout).strip()}")
            signing_note = f"signing=notarized({authorities[0]})"
        else:
            ident = "adhoc" if is_adhoc else (authorities[0] if authorities else "custom")
            signing_note = f"signing=private({ident})"
        notes = [f"provenance({target_commit[:16]})+dmg+zip ok, {len(cores)} cores, symlink+codesign ok, {signing_note}"]
        exe = app / "Contents/MacOS/retrobox"
        if pubkey_b64:
            vr = run_cmd([str(exe), "--verify-release-build", version, pubkey_b64], capture=True)
            if vr.returncode != 0:
                raise RuntimeError("--verify-release-build rejected embedded version/pubkey")
            notes.append("release-pubkey=verified")
        else:
            notes.append("release-pubkey=not-checked")
        if rc1_app and nes_rom:
            rc1 = run_cmd(
                [
                    "cargo", "test", "--locked", "-p", "retrobox-app", "--test", "nes_runtime",
                    "rc1_migration::public_worker_to_current_restart", "--", "--ignored", "--nocapture",
                ],
                env={
                    "RETROBOX_RC1_APP": str(Path(rc1_app).resolve()),
                    "RETROBOX_NES_ROM": str(Path(nes_rom).resolve()),
                    "RETROBOX_TEST_BINARY": str(exe),
                },
                capture=True,
            )
            if rc1.returncode != 0:
                raise RuntimeError((rc1.stderr or rc1.stdout)[-2000:])
            notes.append("rc1-migration=ok")
    return "PASS", ", ".join(notes)


def host_path_to_wine(host_path, bottle_dir):
    resolved = Path(host_path).expanduser().resolve()
    drive_c = (Path(bottle_dir).expanduser().resolve() / "drive_c").resolve()
    try:
        rel = resolved.relative_to(drive_c)
        return "C:\\" + "\\".join(rel.parts) if rel.parts else "C:\\"
    except ValueError:
        return "Z:\\" + str(resolved).lstrip("/").replace("/", "\\")


def _run_crossover_cmd(cx_bin, bottle, bottle_dir, cmd_args, extra_env=None, timeout=180):
    env = os.environ.copy()
    env["CX_BOTTLE"] = bottle
    env["WINEPREFIX"] = str(Path(bottle_dir).expanduser().resolve())
    if extra_env:
        env.update(extra_env)
    return subprocess.run(
        [str(Path(cx_bin) / "wine"), *cmd_args],
        cwd=ROOT,
        env=env,
        text=True,
        capture_output=True,
        timeout=timeout,
    )


def _stop_crossover_bottle(cx_bin, bottle, bottle_dir):
    wineserver = Path(cx_bin) / "wineserver"
    if not wineserver.is_file():
        return
    env = os.environ.copy()
    env["CX_BOTTLE"] = bottle
    env["WINEPREFIX"] = str(Path(bottle_dir).expanduser().resolve())
    try:
        subprocess.run([str(wineserver), "-k"], env=env, capture_output=True, timeout=15)
    except Exception:  # noqa: BLE001 - best-effort cleanup
        pass


def check_windows_crossover(win_dir, version, pubkey_b64="", bottle="RetroBoxQA",
                            cx_bin=CROSSOVER_BIN, bottles_root=CROSSOVER_BOTTLES_ROOT):
    if py_platform.system() != "Darwin":
        return "PENDING", f"CrossOver runner requires macOS; current host is {py_platform.system()}"
    win_path = Path(win_dir).expanduser().resolve()
    exe = win_path / "RetroBox.exe"
    if not exe.is_file():
        raise RuntimeError(f"Missing RetroBox.exe in Windows stage dir: {win_path}")
    dlls = list((win_path / "cores").glob("*_libretro.dll"))
    if len(dlls) != 26:
        raise RuntimeError(f"Expected 26 Windows *_libretro.dll cores in {win_path / 'cores'}, found {len(dlls)}")
    wine_bin = Path(cx_bin) / "wine"
    bottle_dir = Path(bottles_root).expanduser().resolve() / bottle
    if not wine_bin.is_file():
        raise RuntimeError(f"CrossOver wine binary not found: {wine_bin}")
    if not bottle_dir.is_dir():
        raise RuntimeError(f"CrossOver bottle directory not found: {bottle_dir}")

    win_exe = host_path_to_wine(exe, bottle_dir)
    win_root = host_path_to_wine(win_path, bottle_dir)
    notes = [f"bottle={bottle}", f"{len(dlls)} DLLs"]
    try:
        if pubkey_b64:
            vr = _run_crossover_cmd(
                cx_bin, bottle, bottle_dir,
                [win_exe, "--verify-release-build", version, pubkey_b64],
                timeout=120,
            )
            if vr.returncode != 0:
                raise RuntimeError(f"Windows --verify-release-build failed: {(vr.stderr or vr.stdout)[-1000:]}")
            notes.append("release-pubkey=verified")
        else:
            notes.append("release-pubkey=not-checked")

        smoke_exe = win_path / "runtime_smoke.exe"
        if smoke_exe.is_file():
            win_smoke = host_path_to_wine(smoke_exe, bottle_dir)
            smoke = _run_crossover_cmd(
                cx_bin, bottle, bottle_dir,
                [win_smoke, "all_bundled_cores_pass_abi_and_loader_probe", "--ignored", "--nocapture"],
                extra_env={"RETROBOX_CORE_DIR": win_root},
                timeout=180,
            )
            if smoke.returncode != 0:
                raise RuntimeError(f"CrossOver runtime_smoke failed: {(smoke.stderr or smoke.stdout)[-1500:]}")
            _, passed, failed, _ = summarize_cargo_test_output(smoke.stdout)
            if passed < 1 or failed != 0:
                raise RuntimeError(f"Unexpected CrossOver runtime_smoke summary: passed={passed}, failed={failed}")
            notes.append("abi-probe=ok")
        else:
            notes.append("abi-probe=skipped(no runtime_smoke.exe)")
    finally:
        _stop_crossover_bottle(cx_bin, bottle, bottle_dir)
    return "PASS", ", ".join(notes)


def check_android_release(android_dir, expected_cert_sha256, expected_version=None, expected_vcode=None):
    base = Path(android_dir)
    required = ["app-release.apk", "app-release.aab", "mapping.txt", "native-debug-symbols.zip"]
    missing = [name for name in required if not (base / name).is_file() or (base / name).stat().st_size == 0]
    if missing:
        raise RuntimeError(f"Missing or empty Android release file(s): {', '.join(missing)}")
    apk = base / "app-release.apk"
    aab = base / "app-release.aab"

    apksigner = find_tool(["build-tools/*/apksigner"], "apksigner")
    if not apksigner:
        raise RuntimeError("apksigner not found under PATH, ANDROID_HOME, or target/android-tools")
    cert_proc = run_cmd([str(apksigner), "verify", "--print-certs", str(apk)], capture=True)
    if cert_proc.returncode != 0:
        raise RuntimeError(f"apksigner verify failed: {cert_proc.stderr.strip()}")
    if expected_cert_sha256.lower() not in cert_proc.stdout.lower():
        raise RuntimeError(f"APK certificate SHA-256 mismatch (expected {expected_cert_sha256})")

    aab_proc = run_cmd(["jarsigner", "-J-Duser.language=en", "-verify", str(aab)], capture=True)
    if aab_proc.returncode != 0 or "jar verified." not in aab_proc.stdout:
        raise RuntimeError(f"jarsigner verify failed for AAB: {(aab_proc.stderr or aab_proc.stdout).strip()}")

    readelf = find_tool(["ndk/*/toolchains/llvm/prebuilt/*/bin/llvm-readelf"], "llvm-readelf")
    if not readelf:
        raise RuntimeError("llvm-readelf not found in NDK or PATH")
    with zipfile.ZipFile(apk) as zf, tempfile.TemporaryDirectory() as tmp:
        names = set(zf.namelist())
        so_entries = [n for n in names if n.startswith("lib/arm64-v8a/") and n.endswith(".so")]
        lic_entries = [n for n in names if n.startswith("assets/licenses/") and not n.endswith("/")]
        required_assets = [
            "assets/licenses/THIRD_PARTY.md",
            "assets/licenses/RetroBox-LICENSE",
            "assets/freebios/bios7.bin",
            "assets/freej2me/freej2me-android.dex",
        ]
        missing_assets = [a for a in required_assets if a not in names]
        if len(so_entries) != 27:
            raise RuntimeError(f"Expected 27 arm64-v8a .so files in APK, found {len(so_entries)}")
        if len(lic_entries) < 26 or missing_assets:
            raise RuntimeError(f"Compliance assets incomplete in APK (licenses={len(lic_entries)}, missing={missing_assets})")
        for entry in so_entries:
            out = Path(tmp) / Path(entry).name
            out.write_bytes(zf.read(entry))
            elf = run_cmd([str(readelf), "-lW", str(out)], capture=True)
            if elf.returncode != 0:
                raise RuntimeError(f"llvm-readelf failed on {entry}")
            loads = [ln for ln in elf.stdout.splitlines() if ln.strip().startswith("LOAD")]
            if not loads or any(ln.split()[-1] not in ("0x4000", "0x10000") for ln in loads):
                raise RuntimeError(f"Invalid ELF page alignment in {entry}")

    with zipfile.ZipFile(aab) as zf:
        dbg = [n for n in zf.namelist() if n.startswith("BUNDLE-METADATA/com.android.tools.build.debugsymbols/arm64-v8a/")]
        if len(dbg) < 26:
            raise RuntimeError(f"Expected native debug symbols in AAB, found {len(dbg)}")

    ver_note = ""
    aapt2 = find_tool(["build-tools/*/aapt2"], "aapt2")
    if aapt2:
        badging = run_cmd([str(aapt2), "dump", "badging", str(apk)], capture=True)
        if badging.returncode == 0:
            first = badging.stdout.splitlines()[0]
            if expected_version and f"versionName='{expected_version}'" not in first:
                raise RuntimeError(f"APK versionName mismatch: {first}")
            if expected_vcode and f"versionCode='{expected_vcode}'" not in first:
                raise RuntimeError(f"APK versionCode mismatch: {first}")
            ver_note = ", badging verified"
    return "PASS", f"cert {expected_cert_sha256[:12]}..., AAB+debugsyms({len(dbg)}) verified, {len(so_entries)} ELFs 16KB-aligned, {len(lic_entries)} licenses{ver_note}"


def check_android_upgrade(serial, baseline_apk, apk, cert_sha256):
    adb = shutil.which("adb") or str(ROOT / "target/android-tools/platform-tools/adb")
    state = run_cmd([adb, "-s", serial, "get-state"], capture=True)
    if state.returncode != 0 or state.stdout.strip() != "device":
        raise RuntimeError(f"Device {serial} not ready ({(state.stderr or state.stdout).strip()})")
    model = run_cmd([adb, "-s", serial, "shell", "getprop", "ro.product.model"], capture=True).stdout.strip()
    qemu = run_cmd([adb, "-s", serial, "shell", "getprop", "ro.kernel.qemu"], capture=True).stdout.strip()
    kind = "emulator" if qemu == "1" else "physical-device"
    proc = run_cmd([
        sys.executable,
        "platforms/android/verify_upgrade.py",
        "--serial", serial,
        "--apk", str(apk),
        "--baseline", str(baseline_apk),
        "--cert-sha256", cert_sha256,
    ], capture=True)
    if proc.returncode != 0:
        raise RuntimeError((proc.stderr or proc.stdout).strip())
    return "PASS", f"{kind} ({model}, {serial}): upgrade verified"


def check_manifest(manifest_path, pubkey_b64, dist_dir=None, version=None, channel=None, require_all=False):
    py = find_crypto_python()
    if not py:
        raise RuntimeError("No Python interpreter with cryptography installed found")
    cmd = [py, "prototype/scripts/sign-release-manifest.py", "--verify", str(manifest_path)]
    if pubkey_b64:
        cmd.extend(["--verify-key-b64", pubkey_b64])
    if dist_dir:
        cmd.extend(["--dist-dir", str(dist_dir)])
    if version:
        cmd.extend(["--version", version])
    if channel:
        cmd.extend(["--channel", channel])
    if require_all:
        cmd.append("--require-all-artifacts")
    proc = run_cmd(cmd, capture=True)
    if proc.returncode != 0:
        raise RuntimeError((proc.stderr or proc.stdout).strip())
    return "PASS", proc.stdout.strip()


def run_acceptance(args):
    results = []
    version = args.version or repo_version()
    full = args.mode == "full"

    _record(results, "core-lock", lambda: check_core_lock_and_remote(
        args.allow_partial_lock, full or args.with_remote))
    _record(results, "python-tests", check_python_suites)
    _record(results, "docs-and-hygiene", lambda: check_docs_scripts_hygiene(args.require_actionlint))
    _record(results, "rust-workspace", lambda: check_rust(full or args.with_rust_test))

    if full or args.with_abi_probe:
        _record(results, "core-abi-probe", lambda: check_core_abi_probe(args.macos_core_dir))
    else:
        results.append(GateResult("core-abi-probe", "SKIP", 0.0, "skipped in quick mode"))

    if full and not args.skip_webdav:
        _record(results, "webdav-https", check_webdav_https)
    else:
        results.append(GateResult("webdav-https", "SKIP", 0.0, "skipped in quick mode" if not args.skip_webdav else "--skip-webdav"))

    if args.macos_dist:
        _record(results, "macos-dist", lambda: check_macos_dist(
            args.macos_dist, version, args.pubkey_b64, args.rc1_app, args.nes_rom,
            args.app_commit, args.strict_commit, args.macos_signing))
    else:
        results.append(GateResult("macos-dist", "PENDING", 0.0, "pass --macos-dist to verify packaged .app.zip/.dmg"))

    if args.windows_crossover_dir:
        _record(results, "windows-crossover", lambda: check_windows_crossover(
            args.windows_crossover_dir, version, args.pubkey_b64, args.windows_crossover_bottle))
    else:
        results.append(GateResult("windows-crossover", "PENDING", 0.0, "pass --windows-crossover-dir to verify Windows stage via CrossOver"))

    if args.skip_linux:
        results.append(GateResult("linux-native", "SKIP", 0.0, "skipped by user (--skip-linux)"))
    else:
        results.append(GateResult("linux-native", "PENDING", 0.0, "run Linux AppImage/AppDir QA natively or pass --skip-linux"))

    if args.android_dir:
        _record(results, "android-release", lambda: check_android_release(
            args.android_dir, args.android_cert_sha256, version, args.android_version_code))
    else:
        results.append(GateResult("android-release", "PENDING", 0.0, "pass --android-dir to verify signed APK/AAB & ELFs"))

    if args.android_serial and args.android_baseline:
        apk = args.android_apk or (Path(args.android_dir) / "app-release.apk" if args.android_dir else None)
        if not apk:
            results.append(GateResult("android-upgrade", "FAIL", 0.0, "pass --android-dir or --android-apk with --android-serial"))
        else:
            _record(results, "android-upgrade", lambda: check_android_upgrade(
                args.android_serial, args.android_baseline, apk, args.android_cert_sha256))
    else:
        results.append(GateResult("android-upgrade", "PENDING", 0.0, "pass --android-serial + --android-baseline for live in-place upgrade"))

    if args.manifest:
        _record(results, "release-manifest", lambda: check_manifest(
            args.manifest, args.pubkey_b64, args.manifest_dist_dir, version,
            args.channel, args.require_all_manifest_artifacts))
    else:
        results.append(GateResult("release-manifest", "PENDING", 0.0, "pass --manifest to verify signed release-v1.json"))

    remaining = []
    if not args.android_serial:
        remaining.append("re-attach Android device for automated --android-upgrade")
    remaining.append("native Windows hardware gameplay/NSIS installer")
    remaining.append("Linux skipped (--skip-linux)" if args.skip_linux else "native Linux gameplay/AppImage")
    if args.macos_signing != "notarized":
        remaining.append("Apple Developer ID notarization (private signing enabled)")
    results.append(GateResult(
        "cross-platform-physical-signoff",
        "PENDING",
        0.0,
        "; ".join(remaining),
    ))

    if args.json_out:
        git_head = run_cmd(["git", "rev-parse", "HEAD"], capture=True).stdout.strip()
        report = {
            "version": version,
            "mode": args.mode,
            "git_head": git_head,
            "host": f"{py_platform.system()}-{py_platform.machine()}",
            "results": [asdict(r) for r in results],
        }
        out_path = Path(args.json_out)
        out_path.parent.mkdir(parents=True, exist_ok=True)
        out_path.write_text(json.dumps(report, indent=2, ensure_ascii=False) + "\n", encoding="utf-8")

    failed = [r for r in results if r.status == "FAIL"]
    pending = [r for r in results if r.status == "PENDING"]
    passed = [r for r in results if r.status == "PASS"]
    print(
        f"\nAcceptance summary: {len(passed)} passed, {len(failed)} failed, {len(pending)} pending",
        flush=True,
    )
    return 1 if failed else 0


def build_parser():
    ap = argparse.ArgumentParser(description=__doc__)
    ap.add_argument("--mode", choices=["quick", "full"], default="quick")
    ap.add_argument("--version", help="Release version override (defaults to Cargo.toml)")
    ap.add_argument("--allow-partial-lock", action="store_true")
    ap.add_argument("--with-remote", action="store_true")
    ap.add_argument("--with-rust-test", action="store_true")
    ap.add_argument("--with-abi-probe", action="store_true")
    ap.add_argument("--skip-webdav", action="store_true")
    ap.add_argument("--require-actionlint", action="store_true")
    ap.add_argument("--macos-core-dir", type=Path)
    ap.add_argument("--macos-dist", type=Path)
    ap.add_argument("--macos-signing", choices=["private", "notarized"], default="private")
    ap.add_argument("--app-commit")
    ap.add_argument("--strict-commit", action="store_true")
    ap.add_argument("--pubkey-b64", default=os.getenv("RETROBOX_UPDATE_PUBKEY_B64", ""))
    ap.add_argument("--rc1-app", type=Path)
    ap.add_argument("--nes-rom", type=Path)
    ap.add_argument("--windows-crossover-dir", type=Path)
    ap.add_argument("--windows-crossover-bottle", default="RetroBoxQA")
    ap.add_argument("--skip-linux", action="store_true")
    ap.add_argument("--android-dir", type=Path)
    ap.add_argument("--android-apk", type=Path)
    ap.add_argument("--android-baseline", type=Path)
    ap.add_argument("--android-serial")
    ap.add_argument("--android-version-code")
    ap.add_argument("--android-cert-sha256", default=PINNED_ANDROID_CERT_SHA256)
    ap.add_argument("--manifest", type=Path)
    ap.add_argument("--manifest-dist-dir", type=Path)
    ap.add_argument("--channel", choices=["stable", "beta"])
    ap.add_argument("--require-all-manifest-artifacts", action="store_true")
    ap.add_argument("--json-out", type=Path)
    return ap


if __name__ == "__main__":
    sys.exit(run_acceptance(build_parser().parse_args()))
