"""Release metadata and key checks shared by preflight and signing."""
import base64
import os
from pathlib import Path
import re
import runpy

from cryptography.hazmat.primitives.asymmetric.ed25519 import Ed25519PublicKey

sign = runpy.run_path(str(Path(__file__).with_name("sign-release-manifest.py")))["sign_ed25519"]


def metadata(raw, channel, cargo_version):
    version = raw.removeprefix("v")
    if not re.fullmatch(r"(?:0|[1-9][0-9]*)(?:\.(?:0|[1-9][0-9]*)){2}", cargo_version):
        raise ValueError("Expected numeric Cargo release base")
    if version == cargo_version:
        expected = "stable"
    elif re.fullmatch(re.escape(cargo_version) + r"-(?:beta|rc)\.[1-9][0-9]*", version):
        expected = "beta"
    else:
        raise ValueError(f"Expected {cargo_version} or matching -beta.N / -rc.N version")
    if channel is not None and channel != expected:
        raise ValueError("Channel and version disagree")
    beta = expected == "beta"
    return dict(version=version, channel=expected, tag="beta-latest" if beta else "v" + version,
                prerelease=str(beta).lower())


def verify_keys(public, private):
    if not public or not private:
        raise ValueError("Both release signing key and updater public key are required")
    key = Ed25519PublicKey.from_public_bytes(base64.b64decode(public, validate=True))
    payload = b"RetroBox release key check"
    key.verify(base64.b64decode(sign(payload, private)), payload)


if __name__ == "__main__":
    manual = os.environ["GITHUB_EVENT_NAME"] == "workflow_dispatch"
    cargo = Path("crates/retrobox-app/Cargo.toml").read_text()
    base = re.search(r'^version = "([^"]+)"', cargo, re.M)[1]
    values = metadata(os.environ["INPUT_VERSION"] if manual else os.environ["GITHUB_REF_NAME"],
                      os.environ["INPUT_CHANNEL"] if manual else None, base)
    if os.getenv("CORES_RUN_ID") and not re.fullmatch(r"[1-9][0-9]*", os.environ["CORES_RUN_ID"]):
        raise ValueError("Expected a numeric core run ID")
    verify_keys(os.environ["RETROBOX_UPDATE_PUBKEY_B64"], os.environ["RETROBOX_RELEASE_SIGNING_KEY"])
    with open(os.environ["GITHUB_OUTPUT"], "a") as output:
        for name, value in values.items():
            print(f"{name}={value}", file=output)
