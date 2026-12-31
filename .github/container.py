"""Starts an image and checks that LiveRex finds everything it calls.

python3 .github/container.py IMAGE [PLATFORM]    PLATFORM is such as linux/arm64
"""

import subprocess
import sys
import time
import tomllib
import urllib.request
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
# The encoder and the file name for every format of an export.
FORMATS = {
    "pcm_s24le": "wav",
    "flac": "flac",
    "alac": "m4a",
    "aac": "m4a",
    "libopus": "opus",
    "libvorbis": "ogg",
}


def docker(*arguments):
    done = subprocess.run(["docker", *arguments], check=False, capture_output=True, text=True)
    if done.returncode:
        raise SystemExit(f"docker {' '.join(arguments)}\n{done.stdout}{done.stderr}")
    return done.stdout.strip()


def page(address):
    """An emulated program needs some seconds before it answers."""
    for _ in range(120):
        try:
            with urllib.request.urlopen(f"http://{address}/", timeout=5) as response:
                return response.read().decode()
        except OSError:
            time.sleep(0.5)
    raise SystemExit("The page does not answer")


def check(name, address):
    if "LiveRex" not in page(address):
        raise SystemExit("The page is not from LiveRex")
    expected = tomllib.loads((ROOT / "Cargo.toml").read_text(encoding="utf-8"))["package"]["version"]
    version = docker("exec", name, "liverex", "--version")
    if version.split() != ["liverex", expected]:
        raise SystemExit(f"The program says {version!r}, expected {expected}")
    for encoder, kind in FORMATS.items():
        sound = ["-f", "lavfi", "-i", "sine=duration=1:sample_rate=48000"]
        docker("exec", name, "ffmpeg", "-v", "error", *sound, "-c:a", encoder, f"/tmp/{encoder}.{kind}")
    docker("exec", name, "lsblk", "-J", "--tree", "-o", "PATH,TYPE,TRAN,FSTYPE,LABEL,MOUNTPOINT,MAJ:MIN")
    docker("exec", name, "which", "udisksctl")
    # These two fail with the ones of BusyBox.
    docker("exec", name, "date", "--version")
    docker("exec", name, "hwclock", "--systohc", "--noadjfile", "--utc", "--test", "--version")
    print(docker("exec", name, "uname", "-m"), version)


def main():
    image, *platform = sys.argv[1:]
    options = ["--platform", platform[0]] if platform else []
    name = docker("run", "--detach", "--publish", "127.0.0.1::80", "--env", "LIVEREX_PASSWORD=check", *options, image)
    try:
        check(name, docker("port", name, "80").splitlines()[0])
        docker("stop", name)
        code = docker("inspect", "--format", "{{.State.ExitCode}}", name)
        if code != "0":
            raise SystemExit(f"LiveRex stopped with code {code}")
    except SystemExit:
        subprocess.run(["docker", "logs", name], check=False)
        raise
    finally:
        docker("rm", "--force", "--volumes", name)


if __name__ == "__main__":
    main()
