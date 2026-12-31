# Build from the source code

You need this only if you want to change LiveRex or if there is no
[ready-made file](install.md#download) for your computer.

## 1. Install the tools

You need Rust 1.97 or later from [rustup.rs](https://rustup.rs), and these:

**Debian, Ubuntu, Raspberry Pi OS**

```sh
sudo apt install git git-lfs build-essential cmake pkg-config libclang-dev libasound2-dev
```

**Arch Linux**

```sh
sudo pacman -S git git-lfs base-devel cmake clang alsa-lib
```

**macOS**, with [Homebrew](https://brew.sh)

```sh
xcode-select --install
brew install git-lfs cmake
```

**Windows**: [Git](https://git-scm.com/download/win) and
[MSYS2](https://www.msys2.org). In the **MINGW64** window of MSYS2, run:

```sh
pacman -S mingw-w64-x86_64-gcc mingw-w64-x86_64-make \
    mingw-w64-x86_64-cmake mingw-w64-x86_64-clang
```

Add `C:\msys64\mingw64\bin` to the `Path` environment variable. Then open a new
PowerShell window and run:

```powershell
rustup default stable-x86_64-pc-windows-gnu
$env:CMAKE_GENERATOR = "MinGW Makefiles"
$env:LIBCLANG_PATH = "C:\msys64\mingw64\bin"
```

## 2. Get the source code

```sh
git lfs install
git clone https://github.com/mosquito/liverex.git
cd liverex
git lfs pull
```

The last command downloads the metronome sounds. Without them the build stops
and tells you to run it.

## 3. Build

```sh
cargo build --locked --release --bin liverex
```

The program is `target/release/liverex`, or `target\release\liverex.exe` on
Windows.

## Build the container image

With Docker or Podman you need none of the programs above, only the source code:

```sh
docker build -t liverex .
```

The image has LiveRex, FFmpeg and the tools for USB drives. GitHub builds it for
`amd64`, `arm64` and `riscv64`: `ghcr.io/mosquito/liverex:edge` from the newest
source code, and `ghcr.io/mosquito/liverex:latest` from the newest release.
