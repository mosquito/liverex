"""Steps of a release. NAME is a key of TARGETS, such as linux-arm64.

    python3 .github/release.py version [TAG]    write the version into the sources
    python3 .github/release.py tools NAME       install what the build needs
    python3 .github/release.py build NAME       build the program
    python3 .github/release.py package NAME     pack the program into dist/
    python3 .github/release.py check NAME       start the program from its archive in dist/
    python3 .github/release.py checksums        write dist/SHA256SUMS

TAG is the tag that started the workflow if you leave it out.
Linux and Windows builds run as root on Debian for amd64, macOS builds on a Mac.
"""

import argparse
import hashlib
import io
import os
import re
import shutil
import subprocess
import tarfile
import tempfile
import tomllib
import urllib.request
from dataclasses import dataclass
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
DIST = ROOT / "dist"
# Cargo accepts only full semantic versions.
VERSION = re.compile(r"\d+\.\d+\.\d+(-[0-9A-Za-z.-]+)?")


# Debian has no compiler for Windows on ARM.
LLVM = Path("/opt/llvm-mingw")
LLVM_URL = (
    "https://github.com/mstorsjo/llvm-mingw/releases/download/20261215/"
    "llvm-mingw-20261215-ucrt-ubuntu-22.04-x86_64.tar.xz"
)
LLVM_SHA256 = "7f4e94c4c3a22644d55d161c15c3c0cb4aae2373a83af87e460bb8c0af7058be"


@dataclass
class Target:
    rust: str
    # The prefix of the GNU tools, empty when the compiler of the system fits.
    gnu: str = ""
    packages: tuple = ()
    # The name of the Debian architecture that has the ALSA library.
    debian: str = ""
    emulator: str = ""


TARGETS = {
    "linux-amd64": Target("x86_64-unknown-linux-gnu", debian="amd64"),
    "linux-arm64": Target(
        "aarch64-unknown-linux-gnu", "aarch64-linux-gnu", ("g++-aarch64-linux-gnu",), "arm64", "qemu-aarch64"
    ),
    "linux-arm": Target(
        "armv7-unknown-linux-gnueabihf", "arm-linux-gnueabihf", ("g++-arm-linux-gnueabihf",), "armhf", "qemu-arm"
    ),
    "linux-riscv64": Target(
        "riscv64gc-unknown-linux-gnu", "riscv64-linux-gnu", ("g++-riscv64-linux-gnu",), "riscv64", "qemu-riscv64"
    ),
    "windows-amd64": Target("x86_64-pc-windows-gnu", "x86_64-w64-mingw32", ("g++-mingw-w64-x86-64",)),
    "windows-arm64": Target("aarch64-pc-windows-gnullvm", "aarch64-w64-mingw32"),
    "macos-arm64": Target("aarch64-apple-darwin"),
    "macos-amd64": Target("x86_64-apple-darwin"),
}


def run(*command, **options):
    print("+", *command, flush=True)
    return subprocess.run(command, check=True, **options)


def set_version(tag):
    """Cargo.lock has the version too, and a locked build refuses to update it."""
    version = tag.removeprefix("v")
    if not VERSION.fullmatch(version):
        raise SystemExit(f"The tag must look like 1.2.3 or v1.2.3, not {tag}")
    for name in ("Cargo.toml", "Cargo.lock"):
        path = ROOT / name
        text, count = re.subn(
            r'(?m)^(name = "liverex"\nversion = )"[^"]*"',
            rf'\g<1>"{version}"',
            path.read_text(encoding="utf-8"),
        )
        if count != 1:
            raise SystemExit(f"{name} has no version of liverex")
        path.write_text(text, encoding="utf-8", newline="\n")
    print(version)


def tools(name):
    target = TARGETS[name]
    if not name.startswith("macos"):
        packages = ["g++", "cmake", "make", "pkg-config", "libclang-dev", *target.packages]
        if target.debian:
            run("dpkg", "--add-architecture", target.debian)
            packages.append(f"libasound2-dev:{target.debian}")
        if target.emulator:
            packages.append("qemu-user")
        run("apt-get", "update", "-qq")
        run("apt-get", "install", "-y", "-qq", "--no-install-recommends", *packages)
    if name == "windows-arm64":
        install_llvm()
    run("rustup", "target", "add", target.rust)


def install_llvm():
    print("+ download", LLVM_URL, flush=True)
    with urllib.request.urlopen(LLVM_URL) as response:
        data = response.read()
    if hashlib.sha256(data).hexdigest() != LLVM_SHA256:
        raise SystemExit("The llvm-mingw archive has a wrong checksum")
    with tempfile.TemporaryDirectory(dir=LLVM.parent) as work:
        with tarfile.open(fileobj=io.BytesIO(data)) as archive:
            archive.extractall(work, filter="tar")
        next(Path(work).iterdir()).rename(LLVM)


def build(name):
    target = TARGETS[name]
    env = dict(os.environ)
    if target.gnu:
        rust, gnu = target.rust.replace("-", "_"), target.gnu
        env |= {
            f"CARGO_TARGET_{rust.upper()}_LINKER": f"{gnu}-gcc",
            f"CC_{rust}": f"{gnu}-gcc",
            f"CXX_{rust}": f"{gnu}-g++",
            f"AR_{rust}": f"{gnu}-ar",
            f"BINDGEN_EXTRA_CLANG_ARGS_{rust}": f"--sysroot=/usr/{gnu} -I/usr/{gnu}/include",
            "PKG_CONFIG_ALLOW_CROSS": "1",
            "PKG_CONFIG_LIBDIR": f"/usr/lib/{gnu}/pkgconfig:/usr/share/pkgconfig",
        }
    if name == "windows-arm64":
        env["PATH"] = f"{LLVM / 'bin'}{os.pathsep}{env['PATH']}"
        env[f"BINDGEN_EXTRA_CLANG_ARGS_{rust}"] = f"--target=aarch64-w64-windows-gnu --sysroot={LLVM / gnu}"
        # Otherwise the program needs libunwind.dll next to it.
        env[f"CARGO_TARGET_{rust.upper()}_RUSTFLAGS"] = "-C target-feature=+crt-static"
    run("cargo", "build", "--locked", "--release", "--bin", "liverex", "--target", target.rust, env=env)


def package(name):
    """The file name has no version, so that a link to the latest release stays the same."""
    windows = name.startswith("windows")
    DIST.mkdir(exist_ok=True)
    with tempfile.TemporaryDirectory() as work:
        folder = Path(work) / f"liverex-{name}"
        folder.mkdir()
        program = "liverex.exe" if windows else "liverex"
        shutil.copy2(ROOT / "target" / TARGETS[name].rust / "release" / program, folder)
        shutil.copy(ROOT / "LICENSE", folder)
        if name.startswith("linux"):
            shutil.copytree(ROOT / "deploy", folder / "deploy")
        kind = "zip" if windows else "gztar"
        print(shutil.make_archive(str(DIST / folder.name), kind, work, folder.name))


def check(name):
    """Starts the program without the build tools, as on the computer of a user."""
    env = dict(os.environ)
    if name.startswith("windows"):
        env["PATH"] = str(Path(env["SYSTEMROOT"]) / "System32")
    expected = tomllib.loads((ROOT / "Cargo.toml").read_text(encoding="utf-8"))["package"]["version"]
    emulator = TARGETS[name].emulator
    with tempfile.TemporaryDirectory() as work:
        shutil.unpack_archive(next(DIST.glob(f"liverex-{name}.*")), work)
        program = next(path for path in Path(work).rglob("liverex*") if path.is_file())
        command = [*([emulator] if emulator else []), str(program), "--version"]
        output = run(*command, env=env, capture_output=True, text=True).stdout
    if output.split() != ["liverex", expected]:
        raise SystemExit(f"The program says {output!r}, expected {expected}")
    print(output, end="")


def checksums():
    files = sorted(path for path in DIST.iterdir() if path.name != "SHA256SUMS")
    lines = [f"{hashlib.sha256(path.read_bytes()).hexdigest()}  {path.name}\n" for path in files]
    (DIST / "SHA256SUMS").write_text("".join(lines), newline="\n")
    print("".join(lines), end="")


def main():
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    commands = parser.add_subparsers(dest="command", required=True)
    version = commands.add_parser("version")
    version.add_argument("tag", nargs="?", default=os.environ.get("GITHUB_REF_NAME", ""))
    version.set_defaults(step=lambda args: set_version(args.tag))
    for step in (tools, build, package, check):
        command = commands.add_parser(step.__name__)
        command.add_argument("name", choices=TARGETS)
        command.set_defaults(step=lambda args, step=step: step(args.name))
    commands.add_parser("checksums").set_defaults(step=lambda args: checksums())
    args = parser.parse_args()
    args.step(args)


if __name__ == "__main__":
    main()
