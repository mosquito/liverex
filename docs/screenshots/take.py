# /// script
# requires-python = ">=3.11"
# dependencies = ["dbus-fast", "numpy", "playwright", "python-rtmidi"]
# ///
"""Takes the pictures of the manual from the real program, not from the demo.

Only the hardware is pretend: a private PipeWire offers two audio interfaces, and
bubblewrap hides the real ones. A private D-Bus has a pretend Bluetooth service.
Needs Linux, PipeWire, WirePlumber, D-Bus, bubblewrap and Chromium. Build the program first, then run

    uv run docs/screenshots/take.py [NAME...]
"""

import os
import shutil
import subprocess
import sys
import tempfile
import time
import urllib.request
from pathlib import Path

import walk

HERE = Path(__file__).resolve().parent
ROOT = HERE.parent.parent
PROGRAM = os.environ.get("LIVEREX_BIN", ROOT / "target/release/liverex")
PORT = 8795


def main():
    target = ROOT / "target"
    target.mkdir(exist_ok=True)
    work = Path(tempfile.mkdtemp(prefix="screenshots-", dir=target))
    for name in ("run", "home", "recordings", "exports", "usb/Sessions", "bin"):
        (work / name).mkdir(parents=True)
    shutil.copy(HERE / "lsblk", work / "bin")
    env = os.environ | {
        "PIPEWIRE_RUNTIME_DIR": f"{work}/run",
        "DBUS_SESSION_BUS_ADDRESS": "",
        "XDG_CONFIG_HOME": f"{work}/home",
        "XDG_STATE_HOME": f"{work}/home",
    }
    bluetooth = f"unix:path={work}/run/bluetooth"
    running = []

    def start(name, *command, **extra):
        with open(work / f"{name}.log", "w") as log:
            running.append(subprocess.Popen(command, env=env | extra, stdout=log, stderr=log))

    try:
        start("pipewire", "pipewire", "-c", HERE / "pipewire.conf")
        time.sleep(1)
        start("wireplumber", "wireplumber")
        time.sleep(2)
        start("dbus", "dbus-daemon", "--session", "--nofork", f"--address={bluetooth}")
        time.sleep(0.5)
        start("radio", sys.executable, HERE / "radio.py", bluetooth)
        start("band", sys.executable, HERE / "band.py")
        time.sleep(3)
        sandbox = ["bwrap", "--die-with-parent", "--dev-bind", "/", "/"]
        sandbox += ["--tmpfs", "/proc/asound", "--tmpfs", "/dev/snd", "--dev-bind", "/dev/snd/seq", "/dev/snd/seq"]
        sandbox += ["--tmpfs", "/srv", "--tmpfs", "/mnt"]
        for name, place in (("recordings", "/srv/recordings"), ("exports", "/srv/exports"), ("usb", "/mnt/STUDIO")):
            sandbox += ["--bind", work / name, place]
        start(
            "server", *sandbox, PROGRAM, "serve",
            PATH=f"{work}/bin:{env['PATH']}", HOST="127.0.0.1", PORT=str(PORT), LIVEREX_INPUT="pipewire:xr18",
            DBUS_SYSTEM_BUS_ADDRESS=bluetooth,
            RECORDINGS="/srv/recordings", EXPORTS="/srv/exports",
            # A short buffer, so that a dropout can be shown without a long wait.
            LIVEREX_DEPTH="2",
        )  # fmt: skip
        url = f"http://127.0.0.1:{PORT}"
        for _ in range(50):
            try:
                urllib.request.urlopen(url).close()
                break
            except OSError:
                time.sleep(0.1)
        walk.walk(url, ROOT / "docs/src/images", sys.argv[1:])
    except BaseException:
        for log in work.glob("*.log"):
            lines = [x for x in log.read_text(errors="replace").splitlines() if '"event"' not in x]
            print(f"--- {log.name}", *lines[-10:], sep="\n", file=sys.stderr)
        raise
    finally:
        for process in reversed(running):
            process.terminate()
        for process in running:
            process.wait()
        shutil.rmtree(work)


main()
