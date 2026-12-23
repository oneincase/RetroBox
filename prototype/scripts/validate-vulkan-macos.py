#!/usr/bin/env python3
"""Run a Vulkan test with an isolated validation layer for MoltenVK 1.4.2."""

import hashlib
import json
import os
from pathlib import Path
import platform
import re
import subprocess
import sys
import tarfile
import tempfile

ROOT = Path(__file__).resolve().parents[2]
CACHE = ROOT / "target" / "vulkan-validation"
# Homebrew/homebrew-core fc06878461704657101ae7628312a7d40cb4f027
# 1.4.357 still includes provisional VK_KHR_portability_subset in its registry.
BOTTLES = {
    "27": "4f4eb5928500192712b7c78e04a5b14be015b71cdb961c2f2a6bd9b97de5f487",
    "26": "9a77e56359809bc73b5fc6491dd24ad4b11cecde64b64a5608cde480d0fd0f50",
    "15": "444cc47f5ce0cd35ebaf2e945b05d9c4ed7ce79251876fac187d8cafa48231a9",
    "14": "ce01443872d6b2df90ae8cf64d3f338844cd8da14e14bbe943ef408cae77798a",
}
PACKAGE = "vulkan-validationlayers/1.4.357.0"
LAYER = "libVkLayer_khronos_validation.dylib"
MANIFEST = "VkLayer_khronos_validation.json"


def bottle(work):
    digest = BOTTLES.get(platform.mac_ver()[0].split(".")[0])
    if platform.machine() != "arm64" or not digest:
        sys.exit("Expected Apple Silicon with macOS 14, 15, 26 or 27")
    archive = CACHE / (digest + ".tar.gz")
    candidate = archive
    if not archive.exists():
        candidate = work / "bottle.tar.gz"
        repo = "homebrew/core/vulkan-validationlayers"
        curl = ["curl", "--fail", "--silent", "--show-error", "--location", "--retry", "2"]
        auth = subprocess.check_output(curl + [
            f"https://ghcr.io/token?service=ghcr.io&scope=repository:{repo}:pull"
        ])
        subprocess.run(curl + ["--header", "@-", "--output", candidate,
                               f"https://ghcr.io/v2/{repo}/blobs/sha256:{digest}"],
                       input=f"Authorization: Bearer {json.loads(auth)['token']}\n",
                       text=True, check=True)
    if hashlib.sha256(candidate.read_bytes()).hexdigest() != digest:
        sys.exit(f"Validation layer checksum mismatch: {candidate}")
    if candidate != archive:
        candidate.replace(archive)
    return archive


def validation_env(work):
    prefix = Path(subprocess.check_output(["brew", "--prefix"], text=True).strip())
    loader = prefix / "lib/libvulkan.dylib"
    driver = ROOT / "platforms/macos/libMoltenVK.dylib"
    if not driver.exists():
        driver = prefix / "lib/libMoltenVK.dylib"
    if not loader.exists() or not driver.exists():
        sys.exit("Missing Vulkan loader or MoltenVK. See docs/vulkan-acceptance-macos-v1.0.md")
    lib = work / LAYER
    with tarfile.open(bottle(work)) as archive:
        lib.write_bytes(archive.extractfile(f"{PACKAGE}/lib/{LAYER}").read())
        manifest = json.load(archive.extractfile(
            f"{PACKAGE}/share/vulkan/explicit_layer.d/{MANIFEST}"))
    changes = []
    for suffix in ("", "-opt"):
        path = f"opt/spirv-tools/lib/libSPIRV-Tools{suffix}.dylib"
        if not (prefix / path).exists():
            sys.exit(f"Missing {prefix / path}. Install spirv-tools with Homebrew.")
        changes.extend(["-change", f"@@HOMEBREW_PREFIX@@/{path}", prefix / path])
    subprocess.run(["install_name_tool", *changes, lib], check=True)
    subprocess.run(["codesign", "-fs", "-", lib], check=True)

    layers = work / "layers"
    layers.mkdir()
    manifest["layer"]["library_path"] = str(lib)
    (layers / MANIFEST).write_text(json.dumps(manifest))
    icd = work / "MoltenVK_icd.json"
    icd.write_text(json.dumps({"file_format_version": "1.0.0", "ICD": {
        "library_path": str(driver), "api_version": "1.4.0", "is_portability_driver": True
    }}))
    return dict(os.environ, RETROBOX_VULKAN_LIBRARY=str(loader), RETROBOX_VULKAN_VALIDATION="1",
                VK_LAYER_PATH=str(layers), VK_DRIVER_FILES=str(icd), VK_LOADER_DEBUG="layer",
                VK_LAYER_VALIDATE_SYNC="1")


def validate(command, work):
    # Cargo can return success even when the Vulkan layer reports an error.
    active = False
    errors = 0
    with subprocess.Popen(command, env=validation_env(work), cwd=ROOT, stdout=subprocess.PIPE,
                          stderr=subprocess.STDOUT, text=True, errors="replace") as proc:
        for line in proc.stdout:
            print(line, end="", flush=True)
            if 'Inserted device layer "VK_LAYER_KHRONOS_validation"' in line and str(work / LAYER) in line:
                active = True
            if re.search(r"Validation (Error|Warning)|SYNC-HAZARD|THREADING ERROR|VUID-", line):
                errors += 1
    if proc.returncode:
        return proc.returncode
    if not active or errors:
        print(f"Validation failed (device layer active={active}, diagnostic lines={errors})",
              file=sys.stderr)
        return 1
    print("Khronos device validation 1.4.357 active, no validation diagnostics.")
    return 0


if __name__ == "__main__":
    CACHE.mkdir(parents=True, exist_ok=True)
    with tempfile.TemporaryDirectory(dir=CACHE) as tmp:
        sys.exit(validate(sys.argv[1:] or [
            "cargo", "test", "-p", "retrobox-video", "shared_queue_submission_stress",
            "--", "--ignored", "--nocapture"
        ], Path(tmp)))
