# Install on Linux

You need a system from 2022 or later, for example Debian 12, Ubuntu 22.04 or
Raspberry Pi OS of the same age. A RISC-V board needs a newer one, such as
Debian 13. Open a terminal and follow the steps in order.

## 1. Install the helper programs

On Debian, Ubuntu and Raspberry Pi OS:

```sh
sudo apt install alsa-utils ffmpeg libpipewire-0.3-0
```

On Arch Linux:

```sh
sudo pacman -S alsa-lib ffmpeg libpipewire
```

LiveRex needs the PipeWire library even if you do not use PipeWire. See
[PipeWire or ALSA](reference.md#pipewire-or-alsa).

For [Bluetooth MIDI](midi.md#bluetooth-midi), install `bluez` in the same way and
start its service:

```sh
sudo systemctl enable --now bluetooth
```

## 2. Download and unpack

Set the kind of your computer first:

| Computer | Kind |
| --- | --- |
| Normal PC | `amd64` |
| Raspberry Pi with a 64-bit system | `arm64` |
| Raspberry Pi 2 or later with a 32-bit system | `arm` |
| RISC-V board | `riscv64` |

For a normal PC, run these commands. For another computer, change `amd64` in the
first line.

```sh
KIND=amd64
curl -LO https://github.com/mosquito/liverex/releases/latest/download/liverex-linux-$KIND.tar.gz
tar xf liverex-linux-$KIND.tar.gz
cd liverex-linux-$KIND
```

## 3. Check that it sees your microphone

Connect the microphone or interface and switch it on. Then run:

```sh
./liverex list
```

It must be in the list. If it is not, your user may not have access
to sound devices. On many systems this command helps. Log out and in again
after it.

```sh
sudo usermod -aG audio "$USER"
```

Now [open the recorder](open.md). To make a computer that records by itself after
it is switched on, follow
[A recorder of its own](recorder.md) from step 3.
