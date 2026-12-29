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


def main() -> int:
    ap = argparse.ArgumentParser()
    ap.add_argument("--version", required=True)
    ap.add_argument("--channel", choices=["stable", "beta"], default="stable")
    ap.add_argument("--base-url", required=True)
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
    ap.add_argument("--output", required=True)
    args = ap.parse_args()

    # Both feeds must keep the RC1 updater away from in-place replacements.
    minimum = re.fullmatch(r"(0|[1-9][0-9]*)\.(0|[1-9][0-9]*)\.(0|[1-9][0-9]*)(?:-rc\.([1-9][0-9]*))?", args.min_updater)
    if not minimum or tuple(map(int, minimum.groups()[:3])) < (0, 3, 1) or args.min_updater == "0.3.1-rc.1":
        ap.error("Minimum updater must be 0.3.1-rc.2 or newer")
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
        "channel": args.channel,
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
        from cryptography.hazmat.primitives.asymmetric.ed25519 import Ed25519PublicKey
        key = Ed25519PublicKey.from_public_bytes(base64.b64decode(args.verify_key_b64, validate=True))
        key.verify(base64.b64decode(manifest["signature_ed25519"]), payload)

    out_path = pathlib.Path(args.output)
    out_path.write_text(json.dumps(manifest, indent=2, ensure_ascii=False) + "\n", encoding="utf-8")
    print(f"Wrote signed manifest -> {out_path} ({len(artifacts)} artifacts)")
    return 0


if __name__ == "__main__":
    sys.exit(main())
