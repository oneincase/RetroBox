"""Install only core inputs matching the reviewed lock, including offline cache hits."""
import concurrent.futures
import hashlib
import json
import os
from pathlib import Path
import re
import shutil
import subprocess
import sys
import tempfile
import zipfile

from core_snapshot import SCRIPTS, archive_url, download, inspect_zip, sources

LOCK = SCRIPTS / "core-inputs-v1.json"
CACHE = Path(os.environ.get("RETROBOX_CORE_CACHE", SCRIPTS.parents[1] / "target/core-inputs"))
TOOLS = {
    "appimagetool": ("AppImage/appimagetool", 715388534,
                     "e8c1169c4af66c3184d7ee110713d4be04befe671fa358e2c1591ee840553b03"),
    "runtime": ("AppImage/type2-runtime", 657374641,
                "617aa77314d57c8b8e4fae9c3f0b35af7b30d5529cb69e98f64f92510ed98a46"),
    "llvm.sh": ("https://apt.llvm.org/llvm.sh", None,
                "03878e08f47b66cc95bc4b544b0db3c6d9ce8d60e6cf2492ae357984330a9eae"),
}


def sha(path):
    h = hashlib.sha256()
    with Path(path).open("rb") as file:
        for chunk in iter(lambda: file.read(1024**2), b""):
            h.update(chunk)
    return h.hexdigest()


def load_lock():
    lock = json.loads(LOCK.read_text())
    expected = {name: base + name + ".zip" for base, names in sources() for name in names}
    if set(lock) != set(expected):
        raise ValueError("core input set changed; review a new snapshot")
    for name, record in lock.items():
        if record["url"] != expected[name] or not all(
            re.fullmatch("[0-9a-f]{64}", record[key]) for key in ("sha256", "member_sha256")
        ):
            raise ValueError(f"invalid lock entry: {name}")
    return lock


def require(path, expected):
    actual = sha(path)
    if actual != expected:
        raise ValueError(f"SHA-256 mismatch: {path.name} expected {expected}, got {actual} ({path.stat().st_size} bytes)")


def install(name, out=None, cache=CACHE):
    record = load_lock()[name]
    cache.mkdir(parents=True, exist_ok=True)
    archive = cache / (record["sha256"] + ".zip")
    if not archive.exists():
        with tempfile.TemporaryDirectory(dir=cache) as tmp:
            candidate = Path(tmp) / (name + ".zip")
            download(archive_url(record["url"], record["date"]), candidate)
            require(candidate, record["sha256"])
            candidate.replace(archive)
    require(archive, record["sha256"])
    if inspect_zip(archive, name) != (record["crc32"], record["member_sha256"]):
        raise ValueError(f"payload mismatch: {name}")
    if out is not None:
        out.mkdir(parents=True, exist_ok=True)
        with tempfile.TemporaryDirectory(dir=out) as tmp, zipfile.ZipFile(archive) as z:
            candidate = Path(tmp) / name
            candidate.write_bytes(z.read(name))
            require(candidate, record["member_sha256"])
            candidate.replace(out / name)
    print("verified", name, flush=True)


def transfer_locked(source, dest):
    # Strictly offline. Never export extra cache entries or replace the lock.
    paths = []
    for name, rec in load_lock().items():
        path = source / (rec["sha256"] + ".zip")
        if path.is_symlink() or not path.is_file():
            raise ValueError(f"missing locked archive: {name}")
        install(name, cache=source)
        paths.append((path, rec["sha256"]))
    dest.mkdir(parents=True, exist_ok=True)
    with tempfile.TemporaryDirectory(dir=dest) as staging:
        for path, digest in paths:
            copied = Path(staging) / path.name
            shutil.copyfile(path, copied)
            require(copied, digest)
            copied.replace(dest / path.name)


def tool(name, out):
    repo, asset, checksum = TOOLS[name]
    with tempfile.TemporaryDirectory(dir=out.parent) as tmp:
        path = Path(tmp) / name
        if asset:
            url = f"https://api.github.com/repos/{repo}/releases/assets/{asset}"
            subprocess.run(["curl", "--proto", "=https", "--proto-redir", "=https",
                            "-fsSL", "--retry", "4", "--retry-all-errors", "--max-time", "240",
                            "-H", "Accept: application/octet-stream", url, "-o", str(path)], check=True)
        else:
            download(repo, path)
        require(path, checksum)
        path.replace(out)


if __name__ == "__main__":
    if sys.argv[1:] == ["prime"]:
        with concurrent.futures.ThreadPoolExecutor(4) as pool:
            list(pool.map(install, (name for _, names in sources() for name in names)))
    elif sys.argv[1] == "check-mac-cache":
        for name, rec in load_lock().items():
            if name.endswith(".dylib") and name != "citra_libretro.dylib":
                if not (CACHE / (rec["sha256"] + ".zip")).is_file():
                    sys.exit("missing reviewed archive: " + name)
                install(name)
    elif sys.argv[1] == "export-locked":
        transfer_locked(CACHE, Path(sys.argv[2]))
    elif sys.argv[1] == "import-locked":
        transfer_locked(Path(sys.argv[2]), CACHE)
    elif sys.argv[1] == "tool":
        tool(sys.argv[2], Path(sys.argv[3]))
    else:
        install(sys.argv[1], Path(sys.argv[2]))
