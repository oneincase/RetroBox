"""Run the opt-in, isolated desktop / Android recovery test. No personal DAV or pairing secrets."""
import argparse
import hashlib
import http.server
import os
from pathlib import Path
import runpy
import subprocess
import tempfile
import threading
import time

ROOT = Path(__file__).resolve().parents[2]
helpers = runpy.run_path(str(ROOT / "prototype/scripts/verify-webdav-https.py"))
PACKAGE = "com.retrobox.debug"
DIR = "files/a5-fixture"


def adb(*args, data=None):
    return subprocess.check_output(["adb", *args], input=data, timeout=90)


def private(command, data=None):
    return adb("shell", "-T", f"run-as {PACKAGE} sh -c '{command}'", data=data)


def check(op, slot=0):
    out = adb("shell", "am", "instrument", "-w", "-e", "isolated", op, "-e", "slot", str(slot),
              "-e", "class", "com.retrobox.CloudInstrumentedTest#isolatedProcess",
              PACKAGE+".test/androidx.test.runner.AndroidJUnitRunner")
    if b"OK (1 test)" not in out:
        raise RuntimeError(f"{op} {slot} failed: {out[:550]}")
    print("PASS", op, slot, flush=True)


class Endpoint(helpers["Dav"]):
    def do_GET(self):
        if self.server.denied:
            self.server.rejections += 1
            return self.reply(401)
        return super().do_GET()


def test(root, args, server):
    rom = args.rom.read_bytes()
    if not 16 <= len(rom) <= 128*1024*1024 or rom[:4] != b"NES\x1a" or not rom[6] & 2:
        raise ValueError("Use a battery-backed NES game")
    digest = hashlib.sha256(rom).hexdigest()
    dest = f"{DIR}/nes/{digest}"
    private(f"mkdir -p {dest} && cat > {dest}/game.nes", rom)
    private(f"cat > {DIR}/hash", digest.encode())
    private(f"cat > {DIR}/ca.pem", (root/"ca.pem").read_bytes())
    check("write")
    check("read")
    check("missing")
    check("remove")
    os.mkfifo(root/"invite", 0o600)
    env = dict(os.environ, RB_A5_DIR=str(root), RB_A5_ROM=str(args.rom.resolve()),
               RB_A5_CORE=str(args.core.resolve()), RB_A5_DESKTOP=str(args.desktop.resolve()))
    with subprocess.Popen(["cargo","test","--locked","-p","retrobox-android","--test","desktop_peer",
                           "--","--ignored","--nocapture"], env=env, cwd=ROOT, stdin=subprocess.PIPE,
                          stdout=subprocess.PIPE) as peer:
        try:
            fd = os.open(root/"invite", os.O_RDONLY | os.O_NONBLOCK)
            try:
                deadline = time.monotonic()+180
                while not (code := os.read(fd,6)):
                    if peer.poll() is not None or time.monotonic()>deadline:
                        raise RuntimeError("Desktop peer unavailable")
                    time.sleep(.1)
                private(f"cat > {DIR}/invitation",code)
            finally:
                os.close(fd)
            check("join")
            for line in peer.stdout:
                if b"A5 seeded" in line:
                    break
            else:
                raise RuntimeError("Desktop seed failed")
            server.denied=True
            check("reject")
            assert server.rejections == 1
            server.denied=False
            check("sync")
            check("sync",101)
            check("advance")
            adb("reverse","--remove","tcp:38472")
            try:
                check("offline")
            finally:
                adb("reverse","--no-rebind","tcp:38472","tcp:38472")
            # The offline Android save is newer. Upload it without any conflict prompt.
            check("sync")
            check("sync",101)
            previous = dict(server.objects)
            check("sync")
            check("sync",101)
            assert server.objects == previous
            assert len(server.objects)==2 and server.writes==4
            assert all(data.startswith(b"RBX1") for data,tag in server.objects.values())
            def local_state():
                data = private(f"cat {DIR}/saves/nes/{digest}/slot-0")
                return hashlib.sha256(data.split(b"\n\n", 1)[1]).digest()
            before = local_state()
            peer.stdin.write(b"pull\n")
            peer.stdin.flush()
            out=peer.communicate(timeout=60)[0]
            if peer.returncode or b"A5 desktop restored state and SRAM" not in out:
                raise RuntimeError("Desktop restore failed")
            # The desktop advanced the imported state. Read the new version on Android
            # and actually run the core once more, without a manual winner decision.
            assert server.writes >= 5
            previous = dict(server.objects)
            check("sync")
            check("sync",101)
            assert server.objects == previous
            assert local_state() != before, "desktop progress was not downloaded"
            check("advance")
            print("PASS encrypted HTTPS desktop -> Android -> desktop -> Android")
        finally:
            if peer.poll() is None:
                if not peer.stdin.closed:
                    peer.stdin.close()
            check("remove")


if __name__ == "__main__":
    parser=argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--rom",required=True,type=Path)
    parser.add_argument("--core",required=True,type=Path,help="desktop FCEUmm build to test against Android")
    parser.add_argument("--desktop",type=Path,default=ROOT/"platforms/macos/fceumm_libretro.dylib")
    parser.add_argument("--physical-serial", help="explicit ADB serial of a dedicated test phone with the Debug APK and test APK")
    args=parser.parse_args()
    if args.physical_serial:
        os.environ["ANDROID_SERIAL"] = args.physical_serial
        if adb("get-serialno").decode().strip() != args.physical_serial:
            parser.error("Wrong ADB target")
    emulated = any(adb("shell", "getprop", prop).strip() == b"1"
                   for prop in ("ro.kernel.qemu", "ro.boot.qemu"))
    if emulated == bool(args.physical_serial):
        parser.error("Use --physical-serial only for a dedicated physical test device")
    if not emulated and adb("shell", "ps", "-A", "-o", "NAME").splitlines().count(PACKAGE.encode()):
        parser.error("Close the debug app before isolated testing")
    print("Debug instrumentation:", "emulator" if emulated else "physical phone", flush=True)
    with tempfile.TemporaryDirectory(prefix="a5-") as temp, http.server.HTTPServer(("127.0.0.1",38472),Endpoint) as server:
        root=Path(temp)
        server.socket=helpers["certificates"](root).wrap_socket(server.socket,server_side=True)
        server.objects={}
        server.rejections=server.writes=0
        server.denied=server.drop_next=False
        threading.Thread(target=server.serve_forever,daemon=True).start()
        ports=[]
        private(f"mkdir -p files && mkdir {DIR}")
        try:
            for port in ("tcp:38471","tcp:38472"):
                adb("reverse","--no-rebind",port,port)
                ports.append(port)
            test(root,args,server)
        finally:
            server.shutdown()
            private(f"rm -r {DIR}")
            for port in ports:
                adb("reverse","--remove",port)
