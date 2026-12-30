"""Check an in-place standalone APK upgrade on one explicitly selected QA device."""
import argparse
import hashlib
import os
from pathlib import Path
import re
import subprocess
import tempfile
import time

PACKAGE = "com.retrobox"
TOOLS = Path(os.environ.get("ANDROID_HOME", Path.home() / "Library/Android/sdk")) / "build-tools/36.0.0"


def run(*cmd):
    return subprocess.check_output(cmd, text=True, timeout=300).strip()


def required(pattern, text):
    match = re.search(pattern, text, re.M)
    if not match:
        raise ValueError("Missing expected release package metadata")
    return match[1]


def inspect(apk, pin):
    certs = run(TOOLS / "apksigner", "verify", "--print-certs", apk)
    if re.findall(r"^Signer #\d+ certificate SHA-256 digest: (\w+)$", certs, re.M) != [pin]:
        raise ValueError("Certificate mismatch. Preserve the existing installation and its data.")
    info = run(TOOLS / "aapt2", "dump", "badging", apk)
    if not info.startswith(f"package: name='{PACKAGE}' ") or "application-debuggable" in info:
        raise ValueError("Expected a non-debuggable com.retrobox release")
    return int(required(r"versionCode='(\d+)'", info))


def digest(path):
    h = hashlib.sha256()
    with path.open("rb") as f:
        for block in iter(lambda: f.read(1024 * 1024), b""):
            h.update(block)
    return h.digest()


def upgrade(serial, apk, baseline, pin):
    def adb(*cmd):
        return run("adb", "-s", serial, *cmd)

    def installed():
        entries = adb("shell", "pm", "path", PACKAGE).splitlines()
        if len(entries) != 1 or not entries[0].endswith("/base.apk"):
            raise ValueError("Expected a standalone installation, not a split or missing APK")
        with tempfile.TemporaryDirectory() as tmp:
            current = Path(tmp) / "installed.apk"
            adb("pull", entries[0].removeprefix("package:"), current)
            code = inspect(current, pin)
            checksum = digest(current)
        uid = required(r"^package:com\.retrobox uid:(\d+)$",
                       adb("shell", "pm", "list", "packages", "-U", PACKAGE))
        first = required(r"firstInstallTime=([^\n]+)", adb("shell", "dumpsys", "package", PACKAGE))
        return code, checksum, uid, first

    def launch():
        result = adb("shell", "am", "start", "-W", "-n", PACKAGE + "/.MainActivity")
        if "Status: ok" not in result:
            raise RuntimeError("Release launch failed")
        time.sleep(5)
        if not adb("shell", "pidof", PACKAGE):
            raise RuntimeError("Application exited during startup")

    if not re.fullmatch("[0-9a-f]{64}", pin):
        raise ValueError("Expected pinned lowercase SHA-256 certificate digest")
    target = inspect(apk, pin)
    target_hash = digest(apk)
    emulator = any(adb("shell", "getprop", prop) == "1" for prop in ("ro.kernel.qemu", "ro.boot.qemu"))
    print("Device:", "emulator" if emulator else "physical", adb("shell", "getprop", "ro.product.model"),
          "API", adb("shell", "getprop", "ro.build.version.sdk"), "page", adb("shell", "getconf", "PAGE_SIZE"))
    if "package:" + PACKAGE not in adb("shell", "pm", "list", "packages", PACKAGE).splitlines():
        if not baseline or inspect(baseline, pin) >= target:
            raise ValueError("Fresh device needs an older signed --baseline APK")
        adb("install", baseline)
        launch()
        adb("shell", "am", "force-stop", PACKAGE)
    elif PACKAGE in adb("shell", "ps", "-A", "-o", "NAME").splitlines():
        raise RuntimeError("Close RetroBox before upgrading")
    before = installed()
    if before[0] >= target:
        raise ValueError("Refusing a downgrade or reinstall")
    if baseline and before[1] != digest(baseline):
        raise ValueError("Installed APK differs from selected baseline")
    adb("install", "-r", apk)
    if installed() != (target, target_hash, *before[2:]):
        raise RuntimeError("Installed bytes, version, UID or first install time mismatch")
    launch()
    print(f"PASS upgrade {before[0]} -> {target}, exact APK, certificate, UID, first install time and launch")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--serial", required=True)
    parser.add_argument("--baseline", type=Path)
    parser.add_argument("--apk", type=Path, required=True)
    parser.add_argument("--cert-sha256", required=True)
    args = parser.parse_args()
    upgrade(args.serial, args.apk, args.baseline, args.cert_sha256)
