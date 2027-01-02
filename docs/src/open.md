# Open the recorder

## Start LiveRex

**A recorder of its own** starts by itself. Open <http://liverex.local/> on your
phone, or the address that you were given, and go on with
[the first screen](#the-first-screen).

**On your own computer**, open a terminal in the unpacked LiveRex folder and start it:

| System | Command |
| --- | --- |
| Linux, macOS | `./liverex serve` |
| Windows | `.\liverex.exe serve` |

Leave this window open. **It is the recorder.** If you close it, recording stops.

Now open a browser on the same computer and go to
[http://127.0.0.1:8790](http://127.0.0.1:8790).

## The first screen

![The first screen, before any recording](images/first-start.png)

The screen has three parts that are always in the same place.

- **At the top**: the four pages **Projects**, **Audio**, **MIDI** and
  **Settings**, the free disk space, **Events** and the state of the recorder. *Idle*
  means that nothing is being recorded. *Capturing* means that it is. **Events** lists
  [what happened and what went wrong](problems.md).
- **On the right**: the metronome and your markers.
- **At the bottom**: the clock and the big buttons **REC**, **Stop**, the lock
  and **Marker**.

### Buttons that you hold

Important buttons do not react to a short tap, so that nobody stops a recording by
accident. **Hold them for about a second**, until the red colour has gone all
the way around the button. If you change your mind, let go early.

## Use a phone or a tablet

By default, only the computer itself can open the page. To allow other devices
in your network, stop LiveRex and start it with a password.

On Linux and macOS:

```sh
HOST=0.0.0.0 LIVEREX_PASSWORD='choose-a-password' ./liverex serve
```

On Windows, in PowerShell:

```powershell
$env:HOST = "0.0.0.0"
$env:LIVEREX_PASSWORD = "choose-a-password"
.\liverex.exe serve
```

If a firewall asks, allow access on private networks only. On the phone, open
`http://ADDRESS:8790`, where `ADDRESS` is the network address of the computer,
for example `192.168.1.20`.

Several people can open the page at once. They all see and control the same
recorder.

> [!WARNING]
> The connection is not encrypted. Use it only in a network that you trust, and
> choose a password that you use nowhere else.
