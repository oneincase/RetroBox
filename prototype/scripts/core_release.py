"""Install only explicitly reviewed oneincase/RetroBoxCore release archives."""
import argparse
import concurrent.futures
import json
import os
from pathlib import Path, PurePosixPath
import re
import shutil
import subprocess
import tarfile
import tempfile

from core_inputs import LOCK, sha

REPO = "oneincase/RetroBoxCore"
CHUNK_BYTES = 16 * 1024 * 1024
PIN = Path(__file__).with_name("core-release-v1.json")
TARGET = {"android": "android-arm64", "macos": "macos-arm64",
          "windows": "windows-x86_64", "linux": "linux-x86_64"}


def unpack(archive, dest):
    with tarfile.open(archive, "r|gz") as bundle:
        for item in bundle:
            path = PurePosixPath(item.name)
            if (path.is_absolute() or ".." in path.parts or "\\" in item.name
                    or ":" in item.name or not (item.isdir() or item.isfile())):
                raise ValueError(f"unsafe archive member {item.name}")
            if item.isdir():
                continue
            out = dest / path
            out.parent.mkdir(parents=True, exist_ok=True)
            with out.open("xb") as f:
                shutil.copyfileobj(bundle.extractfile(item), f, 1024 * 1024)
            out.chmod(0o755 if item.mode & 0o111 else 0o644)


def revision(pin, platform):
    return pin.get("platform_commits", {}).get(TARGET[platform], pin["commit"])


def verify(platform, directory, pin):
    android = platform == "android"
    licenses = directory / ("assets/licenses" if android else "licenses")
    binaries = directory / "jniLibs/arm64-v8a" if android else directory
    record = json.loads((licenses / "core-build-v1.json").read_text())
    for key, value in dict(platform=platform, commit=revision(pin, platform),
                           manifest=pin["manifest"], lock=sha(LOCK)).items():
        if record.get(key) != value:
            raise ValueError(f"wrong core provenance: {key}")
    cores = {f.name: sha(f) for f in binaries.glob("*_libretro.*")
             if f.is_file() and not f.is_symlink() and f.stat().st_size}
    if len(cores) != 26 or cores != record["cores"]:
        raise ValueError("expected 26 matching cores")
    files = {f.relative_to(licenses).as_posix(): sha(f) for f in licenses.rglob("*")
             if f.is_file() and f.name != "core-build-v1.json"}
    if not files or files != record["licenses"]:
        raise ValueError("incorrect license or source files")
    return record


def _gh_env():
    env = os.environ.copy()
    if env.get("RETROBOX_CORE_TOKEN"):
        env["GH_TOKEN"] = env["RETROBOX_CORE_TOKEN"]
    return env


def _gh_releases(env):
    cmd = ["gh", "api", f"repos/{REPO}/releases", "--paginate", "--slurp"]
    for attempt in range(3):
        try:
            return json.loads(subprocess.check_output(cmd, env=env))
        except subprocess.CalledProcessError:
            if attempt == 2:
                raise


def verify_lock(pin, require_targets=()):
    version = str(pin.get("version", ""))
    if not re.fullmatch(r"[0-9][0-9A-Za-z.-]*", version):
        raise ValueError(f"invalid core release version: {version!r}")
    if not re.fullmatch(r"[0-9a-f]{40}", str(pin.get("commit", ""))):
        raise ValueError("invalid core release commit")
    if not re.fullmatch(r"[0-9a-f]{64}", str(pin.get("manifest", ""))):
        raise ValueError("invalid core release manifest digest")
    archives = pin.get("archives")
    if not isinstance(archives, dict) or not archives:
        raise ValueError("missing core release archives")
    for target, digest in archives.items():
        if target not in TARGET.values():
            raise ValueError(f"unknown core target in lock: {target}")
        if not re.fullmatch(r"[0-9a-f]{64}", str(digest)):
            raise ValueError(f"invalid archive digest for {target}")
    for target, rev in pin.get("platform_commits", {}).items():
        if target not in TARGET.values() or not re.fullmatch(r"[0-9a-f]{40}", str(rev)):
            raise ValueError(f"invalid platform_commits entry for {target}")
    missing = [t for t in require_targets if t not in archives]
    if missing:
        raise ValueError(f"missing core archive digests for: {', '.join(missing)}")
    return pin


def check_remote(pin, require_targets=()):
    verify_lock(pin, require_targets)
    env = _gh_env()
    releases = _gh_releases(env)
    tag = "cores-v" + pin["version"]
    matches = [r for page in releases for r in page if r["tag_name"] == tag]
    if len(matches) != 1:
        raise ValueError(f"expected unique release {REPO}@{tag}, got {len(matches)}")
    by_name = {a["name"]: a for a in matches[0]["assets"] if a.get("state") == "uploaded"}
    targets = require_targets or tuple(pin["archives"].keys())
    for target in targets:
        name = f"retrobox-cores-{target}-{pin['version']}.tar.gz"
        asset = by_name.get(name)
        if not asset or asset.get("size", 0) <= 0:
            raise ValueError(f"missing uploaded asset {name} in {REPO}@{tag}")
        if asset.get("digest") != f"sha256:{pin['archives'][target]}":
            raise ValueError(f"remote digest mismatch for {name}")
    return matches[0]


def _fetch_asset(url, part, expected_size, env, byte_range=None):
    cmd = ["gh", "api", url, "-H", "Accept: application/octet-stream"]
    if byte_range is not None:
        cmd.extend(["-H", f"Range: bytes={byte_range[0]}-{byte_range[1]}"])
    for attempt in range(4):
        try:
            with part.open("wb") as f:
                result = subprocess.run(
                    cmd,
                    stdout=f,
                    env=env,
                    timeout=180 if byte_range else 600,
                )
        except subprocess.TimeoutExpired:
            result = subprocess.CompletedProcess(cmd, 124)
        if result.returncode == 0 and part.stat().st_size == expected_size:
            return part
        if attempt == 3:
            raise RuntimeError(f"failed to download {url} ({byte_range or 'full'})")
    return part


def download(pin, name, output):
    # The normal gh login can see drafts owned by the maintainer. CI can
    # use a separate read token. Never store credentials in the lock.
    env = _gh_env()
    releases = _gh_releases(env)
    matches = [a for page in releases for r in page
               if r["tag_name"] == "cores-v" + pin["version"]
               for a in r["assets"] if a["name"] == name and a["state"] == "uploaded"]
    if len(matches) != 1:
        raise ValueError(f"cannot access {REPO}/{name}, check draft access")
    asset = matches[0]
    size = int(asset["size"])
    if size <= 0:
        raise ValueError(f"invalid asset size for {name}: {size}")
    url = f"repos/{REPO}/releases/assets/{asset['id']}"
    if size <= CHUNK_BYTES:
        _fetch_asset(url, output, size, env)
        return
    with tempfile.TemporaryDirectory(dir=output.parent) as tmp:
        ranges = [(start, min(start + CHUNK_BYTES, size) - 1)
                  for start in range(0, size, CHUNK_BYTES)]

        def fetch_part(item):
            idx, (start, end) = item
            return _fetch_asset(url, Path(tmp) / f"part-{idx}", end - start + 1, env, (start, end))

        with concurrent.futures.ThreadPoolExecutor(max_workers=4) as pool:
            parts = list(pool.map(fetch_part, enumerate(ranges)))
        with output.open("wb") as out:
            for part in parts:
                with part.open("rb") as src:
                    shutil.copyfileobj(src, out, 1024 * 1024)


def fetch(platform, cache):
    pin = json.loads(PIN.read_text())
    target = TARGET[platform]
    digest = pin["archives"].get(target, "")
    if not re.fullmatch("[0-9a-f]{64}", digest):
        raise ValueError(f"no approved RetroBoxCore release for {target}")
    name = f"retrobox-cores-{target}-{pin['version']}.tar.gz"
    cache.mkdir(parents=True, exist_ok=True)
    archive = cache / name
    if not archive.exists():
        with tempfile.TemporaryDirectory(dir=cache) as tmp:
            part = Path(tmp) / name
            download(pin, name, part)
            if sha(part) != digest:
                raise ValueError(f"download checksum mismatch: {name}")
            part.replace(archive)
    elif sha(archive) != digest:
        raise ValueError(f"cache checksum mismatch: {archive}")
    return archive, pin


def install(platform, dest, cache):
    archive, pin = fetch(platform, cache)
    dest.parent.mkdir(parents=True, exist_ok=True)
    with tempfile.TemporaryDirectory(dir=dest.parent) as tmp:
        stage = Path(tmp) / "bundle"
        unpack(archive, stage)
        verify(platform, stage, pin)
        if dest.exists():
            raise FileExistsError(f"requires fresh destination: {dest}")
        stage.rename(dest)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--verify", action="store_true")
    parser.add_argument("--check-lock", action="store_true")
    parser.add_argument("--check-remote", action="store_true")
    parser.add_argument("--require-all", action="store_true")
    parser.add_argument("platform", choices=TARGET, nargs="?")
    parser.add_argument("dest", type=Path, nargs="?")
    parser.add_argument("--cache", type=Path, default=os.environ.get(
        "RETROBOX_CORE_ARCHIVES", "target/core-releases"))
    args = parser.parse_args()
    pin = json.loads(PIN.read_text())
    req = tuple(TARGET.values()) if args.require_all else ()
    if args.check_lock or args.check_remote:
        if args.platform is not None or args.dest is not None or args.verify:
            parser.error("--check-lock/--check-remote do not accept platform/dest/--verify")
        verify_lock(pin, req)
        print(f"Verified core lock {pin['version']} ({len(pin['archives'])} archives)")
        if args.check_remote:
            check_remote(pin, req)
            print(f"Verified remote draft cores-v{pin['version']} ({len(pin['archives'])} archives)")
    elif args.platform is None:
        parser.error("platform is required unless --check-lock or --check-remote is set")
    elif args.dest is None:
        if args.verify:
            parser.error("--verify requires an installed directory")
        fetch(args.platform, args.cache)
    elif args.verify:
        verify(args.platform, args.dest, pin)
    else:
        install(args.platform, args.dest, args.cache)
