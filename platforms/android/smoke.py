"""Run the first imported A4 library entry against the debug APK on a single unlocked portrait ARM64 device."""
import argparse
import re
import subprocess
import time

PACKAGE = "com.retrobox.debug"
ACTIVITY = PACKAGE + "/com.retrobox.MainActivity"
METRICS = re.compile(
    r"t=(\d+) frames=(\d+) ui=(\d+) submitted=(\d+) callbacks=(\d+) "
    r"audible=(\d+) underruns=(\d+) overruns=(\d+)"
)


def adb(*args, **kwargs):
    return subprocess.check_output(["adb", *args], timeout=60, **kwargs).decode().strip()


def launch():
    result = adb("shell", "am", "start", "-W", "-n", ACTIVITY)
    if "Status: ok" not in result:
        raise RuntimeError(result)
    time.sleep(1)
    return adb("shell", "pidof", PACKAGE)


def log(pid):
    return adb("logcat", "-d", "--pid=" + pid, "-s", "RustStdoutStderr")


def wait_for(pid, marker, previous, timeout=10):
    end = time.monotonic() + timeout
    while time.monotonic() < end:
        events = log(pid)
        if events.count(marker) > previous:
            return
        time.sleep(0.25)
    raise RuntimeError(f"Missing {marker} in {pid}: {events[-500:]}")


def tap(pid, marker):
    before = log(pid).count(marker)
    if marker.endswith("active"):
        y = first_row
    else:
        paused = log(pid).count("RetroBox A1 paused")
        adb("shell", "input", "keyevent", "KEYCODE_BACK")
        wait_for(pid, "RetroBox A1 paused", paused)
        adb("shell", "input", "keyevent", "KEYCODE_BACK")
        time.sleep(0.25)
        y = exit_button
    adb("shell", "input", "tap", str(x), str(y))
    wait_for(pid, marker, before)


def observe(pid, seconds, require_signal):
    # Use the latest active interval only. Wall clock is a timeout, not a pass.
    deadline = time.monotonic() + seconds + 15
    last = None
    while time.monotonic() < deadline:
        interval = log(pid).rsplit("RetroBox A1 active", 1)[-1]
        if "RetroBox A1 closed" in interval or "RetroBox A1 paused" in interval:
            raise RuntimeError("Unexpected interruption")
        samples = METRICS.findall(interval)
        if samples:
            data = tuple(map(int, samples[-1]))
            if data != last:
                if last and any(data[i] <= last[i] for i in range(5)):
                    raise RuntimeError(f"Playback stalled: {last} -> {data}")
                print(f"t={data[0]} frames={data[1]} ui={data[2]} submitted={data[3]} "
                      f"callbacks={data[4]} audible={data[5]} underruns={data[6]} overruns={data[7]}", flush=True)
                last = data
            if data[0] >= seconds:
                if not all(data[1:5]) or (require_signal and not data[5]):
                    raise RuntimeError("No video, audio callback or required nonzero samples")
                return
        time.sleep(0.5 if seconds <= 2 else 2)
    raise RuntimeError("Timed out waiting for playback counters")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--seconds", type=int, default=10)
    parser.add_argument("--cycles", type=int, default=5)
    parser.add_argument("--require-signal", action="store_true")
    opts = parser.parse_args()
    if opts.seconds < 2 or opts.cycles < 1:
        parser.error("Use at least 2 seconds and 1 cycle")
    w, h = map(int, re.findall(r"(\d+)x(\d+)", adb("shell", "wm", "size"))[-1])
    scale = int(re.findall(r"\d+", adb("shell", "wm", "density"))[-1]) / 160
    # First library row and second button of the centered exit dialog.
    first_row = round(216 * scale)
    x, exit_button = w // 2, round(h / 2 + 33 * scale)
    adb("shell", "am", "force-stop", PACKAGE)
    pid = launch()
    if not re.search(r"RetroBox A2 library=[1-9]", log(pid)):
        raise RuntimeError("Import a playable .nes with the system picker first")
    tap(pid, "RetroBox A1 active")
    if "RetroBox A1 ABI FCEUmm" not in log(pid):
        raise RuntimeError("Unexpected core identity")
    observe(pid, opts.seconds, opts.require_signal)
    for i in range(opts.cycles):
        previous = log(pid)
        adb("shell", "input", "keyevent", "KEYCODE_HOME")
        wait_for(pid, "RetroBox A1 paused", previous.count("RetroBox A1 paused"))
        if launch() != pid:
            raise RuntimeError("Process restarted after Home")
        if log(pid).count("RetroBox A1 active") != previous.count("RetroBox A1 active"):
            raise RuntimeError("Game resumed without user input")
        adb("shell", "input", "tap", str(x), str(round(h/2 - 23*scale)))
        wait_for(pid, "RetroBox A1 active", previous.count("RetroBox A1 active"))
        observe(pid, 2, False)
        print(f"Home/resume {i + 1} passed")
    for i in range(opts.cycles):
        tap(pid, "RetroBox A1 closed 已退出游戏")
        time.sleep(0.3)
        tap(pid, "RetroBox A1 active")
        observe(pid, 2, opts.require_signal)
        print(f"Unload/reload {i + 1} passed")
    tap(pid, "RetroBox A1 closed 已退出游戏")
    for i in range(opts.cycles):
        adb("shell", "input", "keyevent", "KEYCODE_BACK")
        time.sleep(0.7)
        pid = launch()
        tap(pid, "RetroBox A1 active")
        observe(pid, 2, opts.require_signal)
        tap(pid, "RetroBox A1 closed 已退出游戏")
        print(f"Back/relaunch {i + 1} passed")
