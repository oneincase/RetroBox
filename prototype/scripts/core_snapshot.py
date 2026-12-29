"""Refresh a candidate lock on demand. Never install or execute the downloads."""
import concurrent.futures
import hashlib
import json
from pathlib import Path
import re
import shutil
import sys
import subprocess
import tempfile
import time
import zipfile

SCRIPTS = Path(__file__).resolve().parent
PLATFORMS = {
    "macos": ("apple/osx/arm64", "sh", "dylib"),
    "linux": ("linux/x86_64", "sh", "so"),
    "windows": ("windows/x86_64", "ps1", "dll"),
}


def sources():
    for platform, (base, script, ext) in PLATFORMS.items():
        text = (SCRIPTS / f"build-cores-{platform}.{script}").read_text(encoding="utf-8")
        marker = "buildbotcores = @(" if ext == "dll" else "buildbot_cores=("
        block = text.lower().split(marker, 1)[1].split(")", 1)[0]
        names = re.findall(r"[a-z0-9_]+_libretro\." + ext, block)
        if not names or len(names) != len(set(names)):
            raise ValueError(f"invalid buildbot manifest: {platform}")
        yield f"https://buildbot.libretro.com/nightly/{base}/latest/", names


def download(url, target):
    subprocess.run(["curl", "--proto", "=https", "--proto-redir", "=https",
                    "-fsSL", "--retry", "4", "--retry-all-errors", "--connect-timeout",
                    "15", "--max-time", "300", "-o", str(target), url], check=True)


def archive_url(url, date):
    # Separate nightly CDN entries. Only the lock digests establish identity.
    if not re.fullmatch(r"[0-9]{4}-[0-9]{2}-[0-9]{2}", date):
        raise ValueError("unexpected index date")
    return f"{url}?retrobox={date}"


def digest(data):
    return hashlib.sha256(data).hexdigest()


def inspect_zip(path, name):
    with zipfile.ZipFile(path) as archive:
        if archive.namelist() != [name] or archive.getinfo(name).file_size > 512 * 1024**2:
            raise ValueError(f"unexpected archive layout: {name}")
        data = archive.read(name)
        return f"{archive.getinfo(name).CRC:08x}", digest(data)


def snapshot(cache=None):
    def fetch(job):
        url, name, date, crc = job
        with tempfile.TemporaryDirectory() as tmp:
            path = Path(tmp) / (name + ".zip")
            download(archive_url(url, date), path)
            actual, member = inspect_zip(path, name)
            if actual != crc:
                raise ValueError(f"upstream index changed during snapshot: {name}")
            print(f"verified {date} {name}", flush=True)
            checksum = digest(path.read_bytes())
            if cache is not None:
                cache.mkdir(parents=True, exist_ok=True)
                shutil.copyfile(path, cache / (checksum + ".zip"))
            return name, dict(url=url, date=date, crc32=crc, sha256=checksum,
                              member_sha256=member)

    jobs = []
    for base, names in sources():
        with tempfile.TemporaryDirectory() as tmp:
            index = Path(tmp) / "index"
            download(base + f".index-extended?review={time.time_ns()}", index)
            entries = {item: (date, crc) for date, crc, item in
                       (line.split() for line in index.read_text().splitlines() if len(line.split()) == 3)}
            for name in names:
                artifact = name + ".zip"
                jobs.append((base + artifact, name, *entries[artifact]))
    with concurrent.futures.ThreadPoolExecutor(4) as pool:
        return dict(pool.map(fetch, jobs))


if __name__ == "__main__":
    print("Refresh only after reviewing upstream changes and source availability.")
    cache = Path("target/core-inputs") if sys.argv[1:] == ["--keep-archives"] else None
    Path("core-inputs-v1.json").write_text(json.dumps(snapshot(cache), sort_keys=True, indent=2) + "\n")
