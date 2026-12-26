# Install on Linux

Open a terminal and follow the steps in order.

## 1. Install the tools

On Debian, Ubuntu and Raspberry Pi OS:

```sh
sudo apt install git git-lfs build-essential cmake pkg-config libclang-dev libasound2-dev ffmpeg
```

On Arch Linux:

```sh
sudo pacman -S git git-lfs base-devel cmake clang alsa-lib ffmpeg
```

Then install Rust 1.97 or later from [rustup.rs](https://rustup.rs).

## 2. Get the source code

Replace `REPOSITORY` with the address of the LiveRex repository.

```sh
git lfs install
git clone REPOSITORY liverex
cd liverex
git lfs pull
```

The last command downloads the metronome sounds. Without them the build stops
and tells you to run it.

## 3. Build

```sh
cargo build --locked --release --bin liverex
```

This takes a few minutes. The finished program is `target/release/liverex`.

## 4. Check that it sees your interface

Connect the interface and switch it on. Then run:

```sh
./target/release/liverex list
```

Your interface must be in the list. If it is not, your user may not have access
to sound devices. On many systems this command helps. Log out and in again
after it.

```sh
sudo usermod -aG audio "$USER"
```

Now [open the recorder](open.md). To make a computer that records by itself after
it is switched on, see [Set up a recorder box](box.md) later.
