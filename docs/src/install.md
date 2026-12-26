# Install

This is the most technical part of the book, and you do it only once. If you
have a friend who is good with computers, this is the chapter to share.

LiveRex runs on Linux, macOS and Windows. It is one program file. It contains
the web page and the metronome sounds, so there is nothing else to copy.

| System | Good for | Chapter |
| --- | --- | --- |
| **Linux** | A small computer that stays in the rehearsal room and starts by itself | [Linux](install-linux.md) |
| **macOS** | Recording on your own Mac | [macOS](install-macos.md) |
| **Windows** | Recording on your own PC | [Windows](install-windows.md) |

## What you need

- **An audio interface** that your computer can record from.
- **Disk space.** Before compression, one hour of 18 inputs at 48 kHz takes
  about 9 GB, and 26 inputs take about 13.5 GB. LiveRex compresses the sound without
  loss, so the real size is usually smaller. The screen shows how much
  time is left.
- **Memory.** Plan 1 to 2 GB for LiveRex. It uses memory as a cushion for
  moments when the disk is slow.
- **FFmpeg**, a free helper program, if you want WAV or FLAC files. Recording
  works without it.

There is no ready-made download yet. You build the program from its source code
with a few commands. The next chapters list them for each system.

> [!NOTE]
> Recording with a real interface has been tested on Linux and macOS. On Windows
> the program builds and passes its own tests. On every system, make a test
> recording with your own equipment before an important evening.
