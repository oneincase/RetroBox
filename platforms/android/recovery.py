"""Opt-in A4 regression on an isolated, unlocked 1080x2160 420 dpi AVD.
Requires a playable first library entry. Writes slot 0 and automatic saves.
"""
import argparse
import re
import time
from smoke import PACKAGE, adb, launch, log, wait_for

ACTIVE = "RetroBox A1 active"
PAUSED = "RetroBox A1 paused"
AUTO = "RetroBox A4 committed slot=99 "
BACK = "input keyevent BACK"


def tap(x, y):
    return f"input tap {4*x} {4*y}"


def action(cmd, marker=None):
    before = log(pid).count(marker) if marker else 0
    adb("shell", cmd)
    if marker:
        wait_for(pid, marker, before)
    time.sleep(0.25)


def digest(marker):
    return re.findall(marker + r"([a-f0-9]{64})", log(pid))[-1]


def resume(previous):
    if log(pid).count(ACTIVE) != previous or adb("shell", "pidof", PACKAGE) != pid:
        raise RuntimeError("Unexpected resume or process recreation")
    action(tap(135, 254), ACTIVE)


def cold():
    adb("shell", "am", "force-stop", PACKAGE)
    return launch()


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--isolated-avd", action="store_true", required=True)
    parser.add_argument("--rounds", type=int, default=3)
    parser.add_argument("--cycles", type=int, default=10)
    args = parser.parse_args()
    if adb("shell", "getprop", "ro.kernel.qemu") != "1":
        parser.error("Use a dedicated emulator")
    if "1080x2160" not in adb("shell", "wm", "size") or "420" not in adb("shell", "wm", "density"):
        parser.error("Expected 1080x2160 at 420 dpi")
    adb("shell", "wm", "user-rotation", "lock", "0")
    pid = cold()
    action(tap(135, 140), ACTIVE)
    for i in range(args.rounds):
        action(BACK, AUTO)
        action(tap(78, 292))
        manual = "RetroBox A4 committed slot=0 "
        action(tap(78, 292), manual)
        action(tap(190, 292), "RetroBox A4 restored slot=0 " + digest(manual))
        action(BACK)
        action(BACK)
        action(tap(135, 292), "RetroBox A1 closed 已退出游戏")
        saved = digest(AUTO)
        pid = cold()
        action(tap(135, 140), "RetroBox A4 restored auto " + saved)
        wait_for(pid, ACTIVE, 0)
        print("manual + exit + cold restore", i + 1, saved, flush=True)
    for i in range(args.cycles):
        for event in ("home", "sleep", "rotate"):
            previous = log(pid).count(ACTIVE)
            if event == "home":
                action("input keyevent HOME", AUTO)
                if launch() != pid:
                    raise RuntimeError("Activity restarted")
            elif event == "sleep":
                action("input keyevent 223", AUTO)
                time.sleep(0.8)
                action("input keyevent 224; wm dismiss-keyguard")
                time.sleep(0.8)
            else:
                action("wm user-rotation lock 1", AUTO)
                time.sleep(0.8)
                action("wm user-rotation lock 0")
                time.sleep(0.8)
            resume(previous)
            print(event, i + 1, flush=True)
    action("input keyevent HOME", AUTO)
    saved = digest(AUTO)
    pid = cold()
    action(tap(135, 140), "RetroBox A4 restored auto " + saved)
    wait_for(pid, ACTIVE, 0)
    print("background kill + cold restore", saved)
