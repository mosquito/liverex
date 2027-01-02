# LiveRex

**LiveRex is a digital sound recorder. It runs on your computer, and you control it from your phone.**

A small USB microphone, a laptop and a phone are enough for a podcast, an interview or a lecture.
Connect a digital mixer, and every microphone and instrument of a band gets its own track.
Later you open a ready REAPER project, or separate WAV and FLAC files, and mix every track.

![A USB microphone, a USB mixer or audio interface, a MIDI keyboard over USB or Bluetooth, and music from a phone over Bluetooth or AirPlay connect to a small computer with LiveRex, one or all at once. A phone controls it.](docs/src/images/setup.svg)

- Records one microphone, or all channels of several USB devices at once, and keeps them in time. MIDI too, over USB or Bluetooth.
- Saves every change of the metronome's tempo and time signature. The REAPER project gets a tempo map, the stems a MIDI file.
- Never pauses: start it when you arrive, and it records until you finish. REC and Stop only mark the parts that you want.
- Sends MIDI from one device to another, and music from a phone to your speakers or mixer.
- Runs in any browser. There is no app to install.
- Runs on Linux, Windows and macOS: a mini PC, an old laptop, a Raspberry Pi.

**[Download](https://github.com/mosquito/liverex/releases/latest)** for Linux, macOS and Windows.

**Read the [manual](https://mosquito.github.io/liverex/).** It goes step by step from installation to export, in plain words.
To read your local copy, install [mdBook](https://rust-lang.github.io/mdBook/) and run `mdbook serve docs --open`.
`uv run docs/screenshots/take.py` takes its pictures again from the real program (Linux only).

This file has the details for developers. The recorder uses one input as the clock for all selected devices.
The browser demo runs separately.

## Build

Use Rust 1.97 or later, a C compiler, CMake and libclang. Set LIBCLANG_PATH
to the directory that contains the libclang library if necessary.
Cargo builds SQLite and WavPack from source.

- Linux requires pkg-config and the development files of ALSA and PipeWire.
- On macOS, install the Xcode command line tools. Give the terminal access to the microphone.
- On Windows, use the GNU Rust toolchain with MinGW and the MinGW Makefiles generator.

Run these commands from the repository root.

```sh
cargo test --locked
cargo build --locked --release --bin liverex
cargo run --locked --release --bin liverex -- list
```

## Record

Copy the input ID from the first column. Replace INPUT_ID below.
Select a directory with sufficient free space. The first take starts at frame zero.
Capture continues between takes until you finish the project.

```sh
cargo run --locked --release --bin liverex -- new ./recordings "INPUT_ID" 18
```

The device supplies the default sample rate and channel count.
Use 16 through 24 for the precision of PCM24 (default 18), or 32 for float.
The recorder accepts F32, I16, I24 and I32 input.

Enter one command per line.

- `rec` starts a take at the current frame.
- `stop` ends the take. Capture continues.
- `finish` closes the take, writes the remaining frames and closes the project.
  End of input also closes the project.

To continue, use the project directory that the recorder printed at startup.
The device ID, sample rate and channel count must match.

```sh
cargo run --locked --release --bin liverex -- resume ./recordings/2026-12-24_18-30-00
```

The recorder stores settings, segment paths and take boundaries in
`project.sqlite3`. Each start adds a file in `media/<device>/` with the name
`multitrack-YYYY-MM-DD_HH-MM-SS.wv`. Replace spaces with underscores and
slashes with hyphens. A numeric suffix prevents replacement.

## Limits

Memory holds up to ten seconds of each input, within 512 MiB for all inputs together.
Set `LIVEREX_DEPTH` (seconds) and `LIVEREX_RINGS` (MiB) to change this.
If the recorder falls further behind, it puts silence in the hole, reports a dropout and continues.
A clock stream error or five seconds without clock input stops capture.
The recorder writes the queued frames and marks the project incomplete.
The recorder checks free space each second and reserves at least 256 MiB. Use `finish` before you close the terminal.
A forced exit or disk error can leave the project open. Resume accepts
only projects that closed successfully.

## Browser control

Get the click samples with `git lfs pull`. Then build the Rust executable and
start the server. It contains the browser files and the clicks.
Install FFmpeg for every export except RPP with the original files.

```sh
cargo build --release --bin liverex
./target/release/liverex serve
```

Open http://127.0.0.1:8790. Select audio inputs, the clock source, MIDI ports and precision in Settings.
Select **New project** to start capture and the first take. Use **Audio** for
the meters. Hold Stop to end a take. The lock applies to all clients.
To end capture, unlock Stop, end the take and hold **Finish** in Projects.
Select an archived project and hold **Resume** to add a segment.
After you resume, select **REC** to start the next take.
Each input device has its own media directory. A secondary input can
start a new segment after a disconnect. Verify the clock alignment
with a common pulse before a long recording. Use **Recover** to keep
complete audio blocks after a failure. Keep the original media.

With no active project, select devices in **Settings**. Open **Audio**,
select a channel to edit its name and icon, and use **Link** or **Split**
to change stereo pairs. Select **Save template**. During capture, use
the template button in **Audio**. You can also select
**Templates** in an archived project. Enter a name and select **Save new
template**. Select **Use by default for new projects** before saving to use
this layout at startup. In **Projects**, change **Default template** or
select **None** before you start a project.

Templates match each device by ID and input count. Device order can change.
A new project can start with a subset of the devices. Add a missing device
in **Settings** to load its channels from the project template. If you
replace a template, it keeps the settings for absent devices. Load older
templates manually in the original device order and save a new template.
Select **Gate** on a channel to set its threshold, attack, hold, release,
hysteresis and pre-roll. Templates save these settings for each device.
For inputs linked after capture, the template uses the left input gate.
In the template editor, select **All gates**. Select the parameters to
change on all inputs of the selected devices. Hold **Apply**, then save
the template. Other parameters keep their values.

You can start the metronome without a project. Templates store the tempo,
time signature, accents, subdivisions, levels and output routing.
Loading a template does not start the metronome.
During playback, the white line shows the position in the two bars.
Tempo changes keep the current beat position.
You can hear changes as you make them. Select **Apply** to save them.
Select **Cancel** or close the window to restore the previous settings.
During capture, hold **Apply** to change the layout, gates and metronome
settings. A closed gate writes silence. Templates keep the current REC settings.
Resume uses the layout saved in the project.
The recorder stores templates in `.layouts.sqlite3` in the recordings directory.
The same database stores the last audio input selection, clock source, MIDI
inputs, recording precision, template draft and applied metronome settings.
After a restart, the recorder restores available devices and keeps playback
and recording off. Preview changes are temporary. A new project still uses
the default template. Resume uses the settings from the selected project.

In Projects, select an archive to change the stereo layout or export.
Select **Export to USB** to select a drive and a folder. Select **RPP**
for REAPER, **STEMS** for separate tracks, or **LiveRex** to copy the
complete project. STEMS supports WAV, FLAC, ALAC, Opus, Vorbis and AAC.
FLAC and ALAC cannot hold 32-bit float. RAW includes all stored audio. Without
RAW, the export joins takes and inserts silence for disabled channels.
By default RPP copies the original WavPack files to `media/<device>/`. Each
item uses the local input channels and the start offset in its source file.
With FLAC, ALAC, Opus or Vorbis it writes one file for each track to `media/`.
**Markers** and **Events** choose whether an RPP or STEMS export has them.
**Download** sends a project or a local export to the browser as one ZIP file.
Deleted projects and exports move to `.trash` in the recordings directory.
Set `EXPORTS` to change the local export directory. Allow space for the
full source files, including audio between takes. USB operations require access to the selected volume.

Settings shows the recorder time. It can be set by hand while a network time
service runs; that service corrects it once it is online. On Linux this takes
`CAP_SYS_TIME`, which `deploy/liverex.service` gives, and write access to
`/dev/rtc0` for the time to outlive a restart, which `deploy/90-liverex-clock.rules`
gives. `hwclock` writes it; Debian has that in `util-linux-extra`.
Without the capability LiveRex asks `timedatectl`, which needs a polkit rule and
network time off.
The recording timeline uses frames. A clock change affects new file names.

Open Settings to scan for audio and MIDI inputs. During capture, use
Apply to add or remove secondary inputs, select MIDI ports or change
precision. The clock source stays active. An input keeps its channel
numbers when you remove it. Select it again to start a new file.
Precision changes start new files and keep the take open. Use WAV
for a project that contains float audio.

Input Gate starts at −100 dBFS on each new channel. It stays on.
Resume keeps saved thresholds and sets previously disabled gates to
−100 dBFS. A closed gate writes silence even in a RAW export.

The server reads the input list at startup. It uses the current working
`recordings` directory by default. Set `RECORDINGS` to change this path.
Keep the server running during capture. You can close all browser tabs.
Use the local address. By default, the server permits local access without a password.

For the demo and tests only, install Node.js 24 and run `npm --prefix web ci`.
Run `npm --prefix web start` for the separate demo at http://127.0.0.1:8787.
Run `npm --prefix web test` for the web tests. Set `LIVEREX_TEST_INPUT`
to an exact device ID to include a short capture in a temporary directory.
Set `LIVEREX_TEST_SECONDARY` to a second input ID to record both devices
through Finish and Resume. The first device supplies the clock. This test
requires FFmpeg and ffprobe. It checks segment lengths and export timing.
For a mono secondary input, it also compares the exported samples and gaps
with the recorded data. Use a common pulse to measure physical alignment.

### WebSocket

Connect to `/ws` from the same origin. Send JSON-RPC 2.0 requests with
named parameters. Use `state.get` after each connection. A command returns
a state snapshot or an error. Other clients receive `state.changed`.
The server sends disk and time updates as `storage.changed`.

`problems` in the state holds what is wrong now, and `journal` the last 100 events,
newest first, also from before a restart. An event has `at`, `message` and `level`
(`notice`, `warning` or `error`), and sometimes `reason` and `project`. A problem also has `until`: `null` while it
lasts, 0 when LiveRex was restarted before the end.

| Method | Parameters |
| --- | --- |
| `state.get`, `project.start`, `take.start`, `take.stop` | None |
| `recording.set` | `device` (clock ID), `secondary` (IDs), `midi` (IDs), `bits` |
| `project.finish`, `project.resume` | `id` (project directory name) |
| `project.delete`, `project.recover` | `id` |
| `stop.lock` | `locked` (boolean) |
| `marker.add`, `devices.list` | None |
| `tempo.set` | `bpm`, `click` (boolean) |
| `route.set` | `from`, `to` (port IDs), `fromChannel`, `channel` (1 to 16 or `null`), `velocity` (1 to 255, 127 is unchanged) |
| `route.delete` | `from`, `to`, `fromChannel` |
| `audio.route.set` | `from`, `to` (device keys), `fromChannel`, `toChannel`, `pair` (boolean), or `id` and `level` (−60 to 20 dB) |
| `audio.route.delete` | `id` |
| `bluetooth.search` | None |
| `bluetooth.connect`, `bluetooth.forget` | `id` |
| `bluetooth.rename` | `id`, `name` |
| `bluetooth.phone` | `on` (boolean): let a new phone in for two minutes |
| `clock.set` | `local` (`YYYY-MM-DDTHH:MM:SS`) |

Each binary message contains one peak byte per channel in input order.
Zero means silence. Values 1 through 255 map to −100 through 0 dBFS.

## Click samples

The executable contains the recorded clicks. It does not read them from disk.

| Click | Source | Built-in file |
| --- | --- | --- |
| Accent | `click-main.flac` | `accent.wav` |
| Beat | `click-sub.flac` | `beat.wav` |
| Subdivision | `click-div.flac` | `sub.wav` |

Use Git LFS to get the files in `samples/` before the build. Without them
the build stops. Use mono PCM16 WAV files of up to five seconds each.
The recorder converts the clicks to the output sample rate in memory.
The input clock controls the tempo. Without an audio output, Start shows only
the visual beat. Select one channel or a stereo pair. Check the output
route and level before you start the click.

## Clock test

Connect the same isolated pulse to input 1 of both devices. Use a
peak above −12 dBFS and at least two seconds between pulses. Keep the
inputs quiet between pulses. For two float inputs, run this command.

```sh
cargo run --release --bin drift -- "CLOCK_ID" "OTHER_ID" > drift.csv
```

The probe keeps only pulse times. Run it for at least 30 minutes.
Compare the first and last offsets. The drift column compares elapsed
sample time between corresponding pulses. A positive value means that
the second device supplied more frames than expected. Repeat the test
on the recorded files to measure the residual error after correction.

## Archive access

Set `LIVEREX_SMB=smb://liverex/recordings` before startup. Replace
`liverex` with the recorder host name. Use a local disk that supports
hard links. The server creates `.smb/recordings` under `RECORDINGS`.
Reserve `.smb` for the recorder. Each visible folder contains a separate
SQLite snapshot and hard links to closed WavPack files.

Share **only** `.smb/recordings` as `recordings`. Require authentication
and read-only access. Write access to a hard link can damage the original.
On Linux, set the Samba share path to this directory, set `read only = yes`
and `guest ok = no`, and restrict `valid users`. On macOS, use File Sharing
with SMB and Read Only access. On Windows, give the reader group only
Read permission on the SMB share. Do not share the parent directory.

Use one server to control this archive. Resume projects through this
server. It removes the visible path before capture and publishes a new
snapshot after Finish. A client can retain data that it already read.
The server does not install or enable the SMB service.

## Headless operation

On Linux, install the executable as `/opt/liverex/liverex`. It needs no
other files. Give the
`liverex` account access to the audio devices. The service uses
`/var/lib/liverex` for data. It starts another copy of the same executable
for capture. Use Finish before you stop the service. On macOS and Windows,
run `liverex serve` as a user with access to the audio devices.

### HTTP access on Linux

The unit listens on port 80. It requires a dual-stack IPv6 socket
(`net.ipv6.bindv6only=0`) for IPv4 access. Set `LIVEREX_INPUT` to an
input ID to select the initial clock source.
Leave `LIVEREX_ORIGIN` unset for same-origin HTTP. Set `LIVEREX_PASSWORD` in
`/etc/liverex.env`. Use a unique password. Only root must have access
to this file (mode 0600). Enter the password in the sign-in dialog.
The browser saves the password as plain text in localStorage after sign-in.
The server checks an HMAC-signed cookie on each WebSocket connection.
After 24 hours or a server restart, the browser uses the saved password
to sign in again. Clear the site data to remove the password and cookie.
HTTP does not encrypt credentials. Use only trusted devices and networks.
For an upgrade, finish capture and exports. Stop and disable the old
`liverex-wifi.socket` and stop `liverex-wifi.service`. Install
`deploy/liverex.service` in `/etc/systemd/system`. Run
`systemctl daemon-reload`, `systemctl enable liverex` and
`systemctl restart liverex`. For an HTTPS proxy, bind to loopback
with `HOST=127.0.0.1` and `PORT=8790`. Set `LIVEREX_ORIGIN` to the
exact HTTPS origin and preserve the Host and Origin headers.

### Check a WebSocket connection

Run `journalctl -u liverex -o short-precise -f` and reload the page.
Check for `session` with status 204, then `ws` with status 101.
Use the peer address and port to match `ws.open`, `ws.first_request`
and `ws.close`. The first request time is in milliseconds after open.
For a 403 response, check `origin_ok` and `session_ok` in `ws.reject`.
If there is no `ws` event, set `LIVEREX_TRACE_TCP=1` in the service
environment to log each TCP connection. Restart only when capture
and exports are idle. Remove the setting after the test.

### USB on Linux

Install `udisks2`. Run these commands as root from the repository root.

```sh
install -d -m 755 /media
install -m 644 deploy/49-liverex-usb.rules /etc/polkit-1/rules.d/
install -m 644 deploy/90-liverex-usb.rules deploy/90-liverex-audio.rules /etc/udev/rules.d/
install -m 644 deploy/liverex-usb@.service /etc/systemd/system/
systemctl daemon-reload
udevadm control --reload
```

Connect a USB drive. Check the mount path with `lsblk -o NAME,TRAN,FSTYPE,MOUNTPOINT`.
The USB service mounts volumes under `/media/` as the recorder user.
`90-liverex-audio.rules` keeps USB interfaces and hubs from going to sleep.
`90-liverex-usb.rules` sets a 16 MiB writeback limit for each USB disk on kernels
that support `bdi/max_bytes` and `bdi/strict_limit`.
File systems with Unix permissions must allow this user to write to the
destination. Eject each volume in LiveRex before you remove the drive.

## Release

Publish a release on GitHub with a tag such as `v1.2.3`. The `publish` workflow takes the version from the tag,
builds the program for every system and adds the files to the release. The version in `Cargo.toml` stays as it is.
`.github/release.py` has the steps. The manual goes to GitHub Pages with each push to `master`.

## License

[Apache License 2.0](LICENSE)
