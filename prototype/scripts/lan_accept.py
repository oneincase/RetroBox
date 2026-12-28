"""Run desktop LAN checks or compare a pair of RetroBox JSON reports."""
import argparse
from contextlib import contextmanager
import os
import getpass
import json
import re
import subprocess
import sys
from pathlib import Path


def require(condition, message):
    if not condition:
        raise ValueError(message)


def check_queues(sample):
    for key in ("audio_queue_us", "video_queue_us"):
        stats = sample[key]
        require(isinstance(stats, list) and len(stats) == 4
                and all(type(v) is int and v >= 0 for v in stats)
                and stats == sorted(stats), key + " distribution")
    require(0 < sample["audio_queue_us"][1] <= 125000, "audio backlog")
    require(sample["video_queue_us"][2] <= 17000, "video backlog")


def check_presentation(report):
    p = report["presentation"]
    require(type(p["visible"]) is bool, "missing rendering mode")
    for key in ("playout_us", "render_us", "absolute_skew_us", "render_gap_us"):
        values = p[key]
        require(isinstance(values, list) and len(values) == 4
                and all(type(v) is int and v >= 0 for v in values)
                and values == sorted(values), key + " distribution")
    for key in ("played", "paired", "rendered", "video_later"):
        require(type(p[key]) is int, "invalid " + key)
    require(p["played"] == report["goal"], "missing CPAL timing markers")
    require(0 < p["playout_us"][1] <= 140000, "playout backlog")
    require(0 <= p["video_later"] <= p["paired"], "invalid A/V counts")
    if p["visible"]:
        require(report["goal"] * 0.90 <= p["paired"] == p["rendered"] <= report["goal"],
                "insufficient matched renders")
        require(0 < p["render_us"][1] <= 34000, "render delay")
        require(0 < p["render_gap_us"][2] <= 50000 and p["render_gap_us"][3] <= 150000,
                "render gap")
        require(p["absolute_skew_us"][1] <= 125000, "A/V skew")
    else:
        require(p["rendered"] == p["paired"] == 0, "unexpected headless renders")


def check(report, role):
    require(report["role"] == role and report["schema"] in (1, 2, 3, 4), "role or schema")
    require(report["core"] == "FCEUmm@(SVN)e13f3b0210", "unexpected core")
    require(report["error"] is None and report["failed"] is None, "session failed")
    goal = report["goal"]
    require(type(goal) is int and 60 <= goal <= 5184000 and goal % 60 == 0, "goal")
    require(report["frames"] == report["seq"] == goal and report["dropped"] == 0,
            "incomplete frame sequence")
    require(report["verified"] >= goal - 1, "missing final digest")
    require(report["moving"] is True and report["signal"] is True, "static or silent")
    require(report["audio_submitted"] > 0, "missing PCM")
    if report["schema"] >= 2:
        require(report["audio_received"] == report["audio_submitted"], "PCM delivery mismatch")
        require(report["nonzero_output_frames"] > 0, "no signal before mute")
    require(report["underruns"] == report["overruns"] == report["starvation_events"] == 0,
            "audio starvation or overflow")
    require(report["frame_gap_us"][2] <= 34000 and report["frame_gap_us"][3] <= 100000,
            "frame jitter")
    peaks = report["cache_peaks"]
    require(len(peaks) == 3 and all(0 <= n <= limit for n, limit in zip(peaks, (613, 613, 13))),
            "cache limit exceeded")
    gate = report["gate_wait"]
    require(0 <= gate["p95_us"] <= gate["p99_us"] <= gate["max_us"] <= gate["total_us"],
            "gate wait distribution")
    if report["schema"] == 4:
        check_presentation(report)
    if report["schema"] >= 3:
        check_queues(report)
    windows = report["windows"]
    require(len(windows) == (goal + 3599) // 3600, "missing windows")
    callbacks = elapsed = seq = wait = received = submitted = 0
    verified = -1
    for index, w in enumerate(windows, 1):
        end = min(index * 3600, goal)
        if report["schema"] >= 3:
            check_queues(w)
        if report["schema"] >= 2:
            require(received < w["audio_received"] <= w["audio_submitted"] <= report["audio_submitted"],
                    "window PCM delivery")
            require(submitted < w["audio_submitted"], "PCM submission stopped")
            received, submitted = w["audio_received"], w["audio_submitted"]
        require(w["seq"] == w["frames"] == end, "window sequence")
        require(verified <= w["verified"] <= report["verified"], "checkpoint regression")
        require(wait <= w["gate_wait_us"] <= gate["total_us"], "gate wait regression")
        require(w["underruns"] == w["overruns"] == w["starvation_events"] == 0,
                "window audio fault")
        verified, wait = w["verified"], w["gate_wait_us"]
        require(w["callback_frames"] > callbacks, "audio device stopped")
        require(w["p99_us"] <= 34000 and w["max_us"] <= 100000, "window jitter")
        milliseconds = w["elapsed_ms"] - elapsed
        require(milliseconds > 0 and 59 <= (end - seq) * 1000 / milliseconds <= 62,
                "window FPS")
        callbacks, elapsed, seq = w["callback_frames"], w["elapsed_ms"], end
    if report["schema"] >= 2:
        require(received == submitted == report["audio_submitted"], "incomplete final window")
    require(0 <= report["duration_ms"] - elapsed <= 1000, "inconsistent duration")
    require(report["callback_frames"] >= callbacks, "callback regression")
    require(59 <= goal * 1000 / report["duration_ms"] <= 62, "average FPS")


def compare(host, guest, desktop=False, render=False):
    for role, report in (("host", host), ("guest", guest)):
        try:
            check(report, role)
        except (KeyError, ValueError, TypeError, IndexError, ZeroDivisionError) as error:
            raise ValueError(f"{role} {error}") from error
    require(host["schema"] == guest["schema"], "mixed report versions")
    if host["schema"] >= 2:
        for key in ("loopback", "debug_assertions"):
            require(type(host[key]) is bool and host[key] is guest[key], key + " mismatch")
    if host["schema"] == 4:
        require(host["presentation"]["visible"] == guest["presentation"]["visible"],
                "mixed rendering modes")
    if desktop or render:
        require(host["schema"] == 4, "render checks need current reports")
        require(host["presentation"]["visible"], "missing --render output")
    if desktop:
        require(not host["debug_assertions"], "debug build")
        require(not host["loopback"], "loopback endpoint")
        require(guest.get("host_on_guest") is False, "local or unknown host address on guest")
        require(min(host["duration_ms"], guest["duration_ms"]) >= 1800000, "less than 30 minutes")
    for key in ("pair", "av"):
        require(re.fullmatch("[0-9a-f]{64}", host[key]), key)
    for key in ("pair", "version", "goal", "av", "audio_submitted"):
        require(host[key] == guest[key], key + " mismatch")


@contextmanager
def cpu_load(count, frames):
    """Bound synthetic CPU saturation to a short smoke test, even on parent death."""
    require(0 <= count <= min(3 * (os.cpu_count() or 1), 32), "invalid worker count")
    require(not count or 60 <= frames <= 3600, "load runs limited to 3600 frames")
    workers = []
    try:
        for _ in range(count):
            workers.append(subprocess.Popen([
                sys.executable, "-c",
                "import time; end=time.monotonic()+90\nwhile time.monotonic()<end: sum(range(10000))"
            ]))
        yield
        require(all(p.poll() is None for p in workers), "load stopped early")
    finally:
        for process in workers:
            if process.poll() is None:
                process.terminate()
            process.wait()


def loopback(exe, rom, frames, directory):
    """Keep the invitation in a pipe even when running unattended."""
    directory.mkdir()
    host = directory / "host.json"
    guest = directory / "guest.json"
    command = [exe, "--lan-accept"]
    with subprocess.Popen(command + ["host", rom, str(frames), str(host), "127.0.0.1"],
                          stdout=subprocess.PIPE, stderr=subprocess.DEVNULL) as process:
        try:
            result = subprocess.run(command + ["guest", rom, str(frames), str(guest)],
                                    stdin=process.stdout, stdout=subprocess.DEVNULL,
                                    stderr=subprocess.DEVNULL)
            require(result.returncode == 0, "guest collection failed")
            require(process.wait(timeout=15) == 0, "host collection failed")
        finally:
            if process.poll() is None:
                process.terminate()
    return host, guest


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    commands = parser.add_subparsers(dest="action", required=True)
    diff = commands.add_parser("compare")
    diff.add_argument("host", type=Path)
    diff.add_argument("guest", type=Path)
    diff.add_argument("--long", action="store_true", help="require 30 minutes per endpoint")
    diff.add_argument("--desktop", action="store_true",
                      help="require 30 minutes, non-loopback and debug assertions disabled")
    local = commands.add_parser("loopback", help="single-machine smoke test")
    local.add_argument("--render", action="store_true", help="show Slint preview windows")
    local.add_argument("exe")
    local.add_argument("rom")
    local.add_argument("directory", type=Path)
    local.add_argument("--frames", type=int, default=7200)
    local.add_argument("--load-workers", type=int, default=0, help="CPU load for up to 3600 frames, max 3 per logical CPU or 32 total")
    for role in ("host", "guest"):
        run = commands.add_parser(role)
        run.add_argument("--render", action="store_true", help="show Slint preview")
        run.add_argument("exe")
        run.add_argument("rom")
        run.add_argument("report")
        run.add_argument("--frames", type=int, default=108600)
        if role == "host":
            run.add_argument("--bind", required=True)
    args = parser.parse_args()
    if getattr(args, "render", False):
        os.environ["RETROBOX_LAN_RENDER"] = "1"
    if args.action == "loopback":
        with cpu_load(args.load_workers, args.frames):
            args.host, args.guest = loopback(args.exe, args.rom, args.frames, args.directory)
        args.desktop = False
        args.long = False
        print("Single-machine loopback")
    if args.action in ("compare", "loopback"):
        host, guest = (json.loads(p.read_text(encoding="utf8")) for p in (args.host, args.guest))
        compare(host, guest, args.desktop, getattr(args, "render", False))
        duration = min(host["duration_ms"], guest["duration_ms"])
        require(not args.long or duration >= 1800000, "less than 30 minutes")
        for report in (host, guest):
            print(report["role"], report["os"],
                  f'{report["frames"] * 1000 / report["duration_ms"]:.2f} FPS',
                  "gap P99/max (us)", *report["frame_gap_us"][2:],
                  "gate P99 (us)", report["gate_wait"]["p99_us"],
                  "cache peaks", report["cache_peaks"])
            if report["schema"] >= 3:
                print("audio queue P50/P95/P99/max (us)", *report["audio_queue_us"],
                      "video queue P50/P95/P99/max (us)", *report["video_queue_us"])
            if report["schema"] == 4:
                p = report["presentation"]
                print("CPAL estimated P95 (us)", p["playout_us"][1],
                      "matched", p["paired"], "render P95 (us)", p["render_us"][1],
                      "absolute A/V P95 (us)", p["absolute_skew_us"][1])
        if args.desktop:
            print("Confirm two physical desktops, network and package provenance separately")
        print("PASS", host["goal"], "frames", duration / 1000, "s",
              "30 min covered" if duration >= 1800000 else "short run")
        return 0

    command = [args.exe, "--lan-accept", args.action, args.rom, str(args.frames), args.report]
    if args.action == "guest":
        invite = getpass.getpass("One-time invite: ").strip()
        return subprocess.run(command, input=(invite + "\n").encode(),
                              stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL).returncode

    require(sys.stdout.isatty(), "host requires a private terminal")
    with subprocess.Popen(command + [args.bind], stdout=subprocess.PIPE,
                          stderr=subprocess.DEVNULL) as process:
        try:
            invite = process.stdout.readline(1024).strip()
            if invite:
                print(invite.decode("ascii"), flush=True)
            return process.wait()
        except BaseException:
            process.terminate()
            raise


if __name__ == "__main__":
    try:
        sys.exit(main())
    except (ValueError, KeyError, TypeError, IndexError, OSError, ZeroDivisionError, subprocess.TimeoutExpired) as error:
        sys.exit("FAIL " + str(error))
