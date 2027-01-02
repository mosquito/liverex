# Use your own computer

This is the fastest way to start: download one file, unpack it and start it
on the computer that you use every day.

If you want a small computer that only records and is always ready, go to
[A recorder of its own](recorder.md) instead.

LiveRex runs on Linux, macOS and Windows. It is one program file. It contains
the web page and the metronome sounds, so there is nothing else to copy.

| System | Good for | Chapter |
| --- | --- | --- |
| **Linux** | A PC or a laptop with Linux | [Linux](install-linux.md) |
| **macOS** | Recording on your own Mac | [macOS](install-macos.md) |
| **Windows** | Recording on your own PC | [Windows](install-windows.md) |

## What you need

- **A microphone or an audio interface** that your computer can record from. A small
  USB microphone is enough.
- **Disk space.** Before compression, one hour of one microphone at 48 kHz takes
  about 0.5 GB, 18 inputs take about 9 GB, and 26 inputs take about 13.5 GB. LiveRex compresses the sound without
  loss, so the real size is usually smaller. The screen shows how much
  time is left.
- **Memory.** Plan 1 to 2 GB for LiveRex. It uses memory as a cushion for
  moments when the disk is slow.
- **FFmpeg**, a free helper program, if you want WAV, FLAC, Opus
  or AAC files. Recording
  works without it.

## Download

Choose the file for your computer. Each link leads to the newest version.

| Computer | File |
| --- | --- |
| Windows PC | [liverex-windows-amd64.zip](https://github.com/mosquito/liverex/releases/latest/download/liverex-windows-amd64.zip) |
| Windows PC with an ARM processor (Snapdragon) | [liverex-windows-arm64.zip](https://github.com/mosquito/liverex/releases/latest/download/liverex-windows-arm64.zip) |
| Mac with an Apple chip (M1 or later) | [liverex-macos-arm64.tar.gz](https://github.com/mosquito/liverex/releases/latest/download/liverex-macos-arm64.tar.gz) |
| Mac with an Intel chip | [liverex-macos-amd64.tar.gz](https://github.com/mosquito/liverex/releases/latest/download/liverex-macos-amd64.tar.gz) |
| Linux PC | [liverex-linux-amd64.tar.gz](https://github.com/mosquito/liverex/releases/latest/download/liverex-linux-amd64.tar.gz) |
| Raspberry Pi with a 64-bit system | [liverex-linux-arm64.tar.gz](https://github.com/mosquito/liverex/releases/latest/download/liverex-linux-arm64.tar.gz) |
| Raspberry Pi 2 or later with a 32-bit system | [liverex-linux-arm.tar.gz](https://github.com/mosquito/liverex/releases/latest/download/liverex-linux-arm.tar.gz) |
| RISC-V board with 64-bit Linux | [liverex-linux-riscv64.tar.gz](https://github.com/mosquito/liverex/releases/latest/download/liverex-linux-riscv64.tar.gz) |

Older versions are on the [releases page](https://github.com/mosquito/liverex/releases).

Then follow the chapter for your system. If you want to change the program or
your computer is not in the table, [build it from the source
code](build.md).

> [!NOTE]
> Recording with a real interface has been tested on Linux and macOS. On Windows
> the program passes its own tests, but nobody has confirmed a recording with a
> real interface yet. On every system, make a test
> recording with your own equipment before an important recording.
