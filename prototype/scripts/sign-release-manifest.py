#!/usr/bin/env python3
"""Generate and Ed25519-sign RetroBox release-v1.json matching crates/retrobox-app/src/updater.rs."""

from __future__ import annotations

import argparse
import base64
import datetime
import hashlib
import json
import os
import pathlib
import re
import sys


def sha256_file(path: pathlib.Path) -> tuple[str, int]:
    h = hashlib.sha256()
    size = 0
    with path.open("rb") as f:
        for chunk in iter(lambda: f.read(65536), b""):
            h.update(chunk)
            size += len(chunk)
    return h.hexdigest(), size


def canonical_signing_bytes(unsigned_manifest: dict) -> bytes:
    # Field order matches retrobox-app/src/updater.rs::UnsignedManifest & ReleaseArtifact verbatim.
    ordered_artifacts = {}
    for key in sorted(unsigned_manifest["artifacts"].keys()):
        art = unsigned_manifest["artifacts"][key]
        ordered_artifacts[key] = {
            "kind": art["kind"],
            "url": art["url"],
            "sha256": art["sha256"],
            "size_bytes": art["size_bytes"],
        }
    ordered = {
        "schema": unsigned_manifest["schema"],
        "version": unsigned_manifest["version"],
        "channel": unsigned_manifest["channel"],
        "published_at": unsigned_manifest["published_at"],
        "notes_en": unsigned_manifest["notes_en"],
        "notes_zh": unsigned_manifest["notes_zh"],
        "min_updater_version": unsigned_manifest["min_updater_version"],
        "artifacts": ordered_artifacts,
    }
    return json.dumps(ordered, separators=(",", ":"), ensure_ascii=False).encode("utf-8")


def sign_ed25519(payload: bytes, seed_b64: str) -> str:
    try:
        from cryptography.hazmat.primitives.asymmetric.ed25519 import Ed25519PrivateKey
    except ImportError as exc:
        raise RuntimeError(
            "cryptography package is required to sign release-v1.json"
        ) from exc

    raw = base64.b64decode(seed_b64.strip())
    if len(raw) == 32:
        priv = Ed25519PrivateKey.from_private_bytes(raw)
    else:
        from cryptography.hazmat.primitives.serialization import load_der_private_key

        priv = load_der_private_key(raw, password=None)
    sig = priv.sign(payload)
    return base64.b64encode(sig).decode("ascii")


EXPECTED_ARTIFACTS = {
    "android-arm64-apk": ("apk", "RetroBox-{version}-android-arm64.apk"),
    "macos-aarch64-dmg": ("dmg", "RetroBox-{version}-macos-arm64.dmg"),
    "macos-aarch64-app-zip": ("app-zip", "RetroBox-{version}-macos-arm64.app.zip"),
    "windows-x86_64-portable": ("portable-zip", "RetroBox-{version}-windows-x86_64-portable.zip"),
    "windows-x86_64-installer": ("nsis-installer", "RetroBox-{version}-windows-x86_64-setup.exe"),
    "linux-x86_64-appimage": ("appimage", "RetroBox-{version}-linux-x86_64.AppImage"),
    "linux-x86_64-tar": ("tar-gz", "RetroBox-{version}-linux-x86_64.tar.gz"),
}


def validate_min_updater(min_updater: str) -> None:
    # Both feeds must keep the RC1 updater away from in-place replacements.
    minimum = re.fullmatch(
        r"(0|[1-9][0-9]*)\.(0|[1-9][0-9]*)\.(0|[1-9][0-9]*)(?:-rc\.([1-9][0-9]*))?",
        min_updater,
    )
    if not minimum or tuple(map(int, minimum.groups()[:3])) < (0, 3, 1) or min_updater == "0.3.1-rc.1":
        raise ValueError("Minimum updater must be 0.3.1-rc.2 or newer")


def verify_ed25519(payload: bytes, sig_b64: str, pubkey_b64: str) -> None:
    from cryptography.hazmat.primitives.asymmetric.ed25519 import Ed25519PublicKey

    raw_pub = base64.b64decode(pubkey_b64.strip(), validate=True)
    if len(raw_pub) != 32 or not any(raw_pub):
        raise ValueError("Invalid or unconfigured Ed25519 public key")
    key = Ed25519PublicKey.from_public_bytes(raw_pub)
    key.verify(base64.b64decode(sig_b64.strip(), validate=True), payload)


def verify_manifest_file(
    manifest_path: pathlib.Path,
    verify_key_b64: str,
    *,
    expected_version: str | None = None,
    expected_channel: str | None = None,
    expected_base_url: str | None = None,
    dist_dir: pathlib.Path | None = None,
    require_all_artifacts: bool = False,
) -> dict:
    manifest = json.loads(manifest_path.read_text(encoding="utf-8"))
    if manifest.get("schema") != 1:
        raise ValueError(f"Unsupported manifest schema: {manifest.get('schema')}")
    if not verify_key_b64.strip():
        raise ValueError("Verification public key is required")
    validate_min_updater(str(manifest.get("min_updater_version", "")))
    if expected_version is not None and manifest.get("version") != expected_version.lstrip("v"):
        raise ValueError(f"Manifest version mismatch: {manifest.get('version')} != {expected_version}")
    if expected_channel is not None and manifest.get("channel") != expected_channel:
        raise ValueError(f"Manifest channel mismatch: {manifest.get('channel')} != {expected_channel}")
    artifacts = manifest.get("artifacts")
    if not isinstance(artifacts, dict) or not artifacts:
        raise ValueError("Manifest contains no artifacts")
    payload = canonical_signing_bytes(manifest)
    verify_ed25519(payload, str(manifest.get("signature_ed25519", "")), verify_key_b64)

    if require_all_artifacts and set(artifacts.keys()) != set(EXPECTED_ARTIFACTS.keys()):
        missing = sorted(set(EXPECTED_ARTIFACTS) - set(artifacts))
        extra = sorted(set(artifacts) - set(EXPECTED_ARTIFACTS))
        raise ValueError(f"Unexpected artifact set (missing={missing}, extra={extra})")

    base = expected_base_url.rstrip("/") if expected_base_url else None
    ver = str(manifest.get("version", ""))
    for key, art in artifacts.items():
        url = str(art.get("url", ""))
        if not url.startswith("https://"):
            raise ValueError(f"Artifact {key} must use https:// URL: {url}")
        filename = url.rsplit("/", 1)[-1]
        if base and url != f"{base}/{filename}":
            raise ValueError(f"Artifact {key} URL mismatch: {url}")
        if key in EXPECTED_ARTIFACTS:
            exp_kind, exp_tpl = EXPECTED_ARTIFACTS[key]
            if art.get("kind") != exp_kind:
                raise ValueError(f"Artifact {key} kind mismatch: {art.get('kind')} != {exp_kind}")
            if require_all_artifacts and filename != exp_tpl.format(version=ver):
                raise ValueError(f"Artifact {key} filename mismatch: {filename}")
        if not re.fullmatch(r"[0-9a-f]{64}", str(art.get("sha256", ""))) or int(art.get("size_bytes", 0)) <= 0:
            raise ValueError(f"Artifact {key} has invalid sha256 or size_bytes")
        if dist_dir is not None:
            local = dist_dir / filename
            if not local.is_file():
                raise ValueError(f"Missing local artifact for {key}: {local}")
            actual_sha, actual_size = sha256_file(local)
            if actual_size != art["size_bytes"] or actual_sha != art["sha256"]:
                raise ValueError(f"Local artifact mismatch for {key}: {local}")
    return manifest


def main() -> int:
    ap = argparse.ArgumentParser()
    ap.add_argument("--verify", type=pathlib.Path, help="Verify an existing signed release-v1.json")
    ap.add_argument("--dist-dir", type=pathlib.Path, help="Verify local artifact sizes and SHA-256 sums")
    ap.add_argument("--require-all-artifacts", action="store_true")
    ap.add_argument("--version")
    ap.add_argument("--channel", choices=["stable", "beta"])
    ap.add_argument("--base-url")
    ap.add_argument("--notes-en", default="RetroBox desktop release")
    ap.add_argument("--notes-zh", default="RetroBox 桌面版更新")

    ap.add_argument("--min-updater", default="0.3.1-rc.2")
    ap.add_argument(
        "--artifact",
        action="append",
        default=[],
        help="Spec formatted as KEY=KIND=/path/to/file",
    )
    ap.add_argument("--signing-key-b64", default=os.getenv("RETROBOX_RELEASE_SIGNING_KEY", ""))
    ap.add_argument("--verify-key-b64", default=os.getenv("RETROBOX_UPDATE_PUBKEY_B64", ""))
    ap.add_argument("--output")
    args = ap.parse_args()

    if args.verify is not None:
        manifest = verify_manifest_file(
            args.verify,
            args.verify_key_b64,
            expected_version=args.version,
            expected_channel=args.channel,
            expected_base_url=args.base_url,
            dist_dir=args.dist_dir,
            require_all_artifacts=args.require_all_artifacts,
        )
        print(f"Verified signed manifest -> {args.verify} ({len(manifest['artifacts'])} artifacts)")
        return 0

    if not args.version or not args.base_url or not args.output:
        ap.error("--version, --base-url, and --output are required when signing")
    channel = args.channel or "stable"

    try:
        validate_min_updater(args.min_updater)
    except ValueError as exc:
        ap.error(str(exc))
    artifacts = {}
    base = args.base_url.rstrip("/")
    for spec in args.artifact:
        parts = spec.split("=", 2)
        if len(parts) != 3:
            raise SystemExit(f"Invalid --artifact spec: {spec}")
        key, kind, file_str = parts
        fpath = pathlib.Path(file_str)
        digest, size = sha256_file(fpath)
        if not size or key in artifacts:
            raise SystemExit(f"Empty or duplicate release artifact: {key}")
        artifacts[key] = {
            "kind": kind,
            "url": f"{base}/{fpath.name}",
            "sha256": digest,
            "size_bytes": size,
        }

    manifest = {
        "schema": 1,
        "version": args.version.lstrip("v"),
        "channel": channel,
        "published_at": datetime.datetime.now(datetime.timezone.utc).strftime(
            "%Y-%m-%dT%H:%M:%SZ"
        ),
        "notes_en": args.notes_en,
        "notes_zh": args.notes_zh,
        "min_updater_version": args.min_updater,
        "artifacts": artifacts,
    }
    payload = canonical_signing_bytes(manifest)
    if not args.signing_key_b64.strip() or not artifacts:
        raise SystemExit("Signing key and release artifacts are required")
    manifest["signature_ed25519"] = sign_ed25519(payload, args.signing_key_b64)
    if args.verify_key_b64:
        verify_ed25519(payload, manifest["signature_ed25519"], args.verify_key_b64)

    out_path = pathlib.Path(args.output)
    out_path.write_text(json.dumps(manifest, indent=2, ensure_ascii=False) + "\n", encoding="utf-8")
    print(f"Wrote signed manifest -> {out_path} ({len(artifacts)} artifacts)")
    return 0


if __name__ == "__main__":
    sys.exit(main())
