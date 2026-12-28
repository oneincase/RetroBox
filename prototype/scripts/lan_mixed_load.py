"""macOS LAN acceptance under concurrent compilation, Spotlight import and disk I/O."""
import argparse
from concurrent.futures import ThreadPoolExecutor
import json
import os
from pathlib import Path
import shutil
import subprocess
import sys
import tempfile
import threading
import time

from lan_accept import loopback, compare, require


def compile_unit(root, worker, iteration):
    # Synthetic inputs only. No workspace build locks or user source paths.
    subprocess.run(["/usr/bin/clang", "-O2", "-c", "load.c", "-o", f"{worker}.o"],
                   cwd=root, check=True, timeout=20, stdout=subprocess.DEVNULL,
                   stderr=subprocess.DEVNULL)


def index_batch(root, worker, iteration):
    folder = root / "index"
    folder.mkdir(exist_ok=True)
    for i in range(128):
        (folder / f"sample{i}.txt").write_text(f"iteration {iteration} item {i}\n" +
                                                "RetroBox scheduling benchmark.\n" * 512)
    subprocess.run(["/usr/bin/mdimport", "-i", str(folder)], check=True, timeout=15,
                   stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)


def disk_round(root, worker, iteration):
    import fcntl
    block = os.urandom(1024 * 1024)
    with (root / "scratch.bin").open("w+b", buffering=0) as disk:
        fcntl.fcntl(disk, fcntl.F_NOCACHE, 1)
        for _ in range(16):
            require(disk.write(block) == len(block), "short write")
        os.fsync(disk.fileno())
        disk.seek(0)
        for _ in range(16):
            require(disk.read(len(block)) == block, "disk verification failed")


def confirmed_files(folder):
    expected = {folder / f"sample{i}.txt" for i in range(128)}
    deadline = time.monotonic() + 12
    while True:
        raw = subprocess.check_output(["/usr/bin/mdfind", "-0", "-onlyin", str(folder),
                                       'kMDItemContentType == "public.plain-text"'], timeout=10)
        found = {Path(os.fsdecode(p)) for p in raw.split(b"\0") if p}
        if expected <= found or time.monotonic() >= deadline:
            return len(expected & found)
        time.sleep(.25)


def validate(counts, indexed, elapsed):
    require(elapsed <= 90, "load safety timeout")
    require(all(n >= 2 for n in counts), "incomplete concurrent load")
    require(indexed == 128, "Spotlight did not confirm all filenames")


def run(args):
    require(sys.platform == "darwin", "macOS required")
    require(600 <= args.frames <= 3600 and args.frames % 60 == 0, "600..3600 frames in steps of 60")
    require(1 <= args.jobs <= min((os.cpu_count() or 1)*2, 20), "invalid compiler count")
    require(not args.directory.exists(), "use a new report directory")
    require(shutil.disk_usage(args.scratch).free >= 2**30, "need 1 GiB free")
    if args.render:
        os.environ["RETROBOX_LAN_RENDER"] = "1"
    stop = threading.Event()
    with tempfile.TemporaryDirectory(prefix="lan-load-", dir=args.scratch) as tmp:
        root = Path(tmp).resolve()
        (root / "load.c").write_text("".join(
            f"unsigned f{i}(unsigned x){{for(int n=0;n<256;n++) x=(x+{i}u)*33u^(x>>7); return x;}}\n"
            for i in range(320)))
        start = time.monotonic()
        counts = [0] * (args.jobs + 2)

        def work(op, worker, period):
            while not stop.is_set() and time.monotonic() - start < 90:
                tick = time.monotonic()
                op(root, worker, counts[worker])
                counts[worker] += 1
                stop.wait(max(0, tick + period - time.monotonic()))

        with ThreadPoolExecutor(max_workers=len(counts)) as pool:
            tasks = [pool.submit(work, compile_unit, i, 0) for i in range(args.jobs)]
            tasks += [pool.submit(work, index_batch, -2, 1), pool.submit(work, disk_round, -1, .5)]
            try:
                while not all(counts):
                    for task in tasks:
                        if task.done():
                            task.result()
                            raise ValueError("load ended before measurement")
                    time.sleep(.05)
                initial = counts.copy()
                begin = time.monotonic()
                host, guest = loopback(args.exe, args.rom, args.frames, args.directory)
                during = [b - a for a, b in zip(initial, counts)]
                elapsed = time.monotonic() - start
            finally:
                stop.set()
            for task in tasks:
                task.result()
        indexed = confirmed_files(root / "index")
        stats = dict(compilers=args.jobs, objects=sum(during[:-2]), imports=during[-2],
                     indexed=indexed, write_mib=during[-1]*16, read_mib=during[-1]*16,
                     interval_ms=round((elapsed - (begin - start))*1000))
        (args.directory / "load.json").write_text(json.dumps(stats, indent=2))
        print(stats, flush=True)
        validate(during, indexed, elapsed)
        compare(*(json.loads(p.read_text()) for p in (host, guest)), render=args.render)
        print("PASS mixed load loopback")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("exe")
    parser.add_argument("rom")
    parser.add_argument("directory", type=Path)
    parser.add_argument("--scratch", type=Path, default=Path("target"))
    parser.add_argument("--frames", type=int, default=3600)
    parser.add_argument("--render", action="store_true")
    parser.add_argument("--jobs", type=int, default=12)
    try:
        run(parser.parse_args())
    except (ValueError, OSError, subprocess.SubprocessError) as error:
        sys.exit("FAIL " + str(error))
