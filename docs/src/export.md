# Export your music

Export makes files for other programs. It never changes the recording, so you
can export the same project as often as you like.

## What to choose

| Format | You get | Choose it when |
| --- | --- | --- |
| **RPP** | A project for [REAPER](https://www.reaper.fm) with named tracks, pictures, takes, markers, MIDI and a [tempo map](metronome.md#the-tempo-goes-into-the-project) | You mix in REAPER |
| **STEMS** | One file for each channel and the MIDI files | You use any other program, or send the tracks to somebody |
| **LiveRex** | A complete copy of the project (USB or [download](#download-the-whole-project)) | You want a backup |

> [!IMPORTANT]
> **RPP** and **LiveRex** contain the whole evening, with the talk between the
> songs. So does **STEMS** with **RAW Export** switched on. To give away only the
> songs, use **STEMS** and switch **RAW Export** off.

## Export to a USB drive

1. Connect the drive.
2. Open the project and press **Export to USB**.
3. Press the button with the name of the drive. Choose a folder and press
   **Select folder**.

   ![Choose a folder on the USB drive](images/usb.png)

4. Choose the format and press **Export** (or **Copy project**).
5. Wait for **Completed**. Press **Safe eject drive** and remove the drive when
   the button says **Done**.

![The export is complete](images/export-done.png)

Use a drive with the exFAT format if you can. FAT32 cannot store files over
4 GB. LiveRex warns you before it starts if a file would be too large.

## Export to the recorder itself

Press **Export** and choose **Local exports**. The files go to the `exports`
folder of the recorder.

![Export as REAPER project](images/export-rpp.png)

Finished exports stand under the list of projects, the newest first.

![The list of local exports](images/exports.png)

- **Download** saves an **RPP** or **STEMS** export on the device where the page
  is open, as one `.zip` file. The recorder packs the file while it sends it, so
  it needs no extra space.
- **Hold to delete** moves the export to [the trash](files.md#the-trash). The
  recording stays, so you can export it again.

You can download while a recording runs. Over Wi-Fi a long evening takes a while,
so a small format such as Opus helps.

## Download the whole project

Open a finished project and press **Download**. You get the recording as it is:
the database and the WavPack files, in one `.zip` file. It is the same as
**LiveRex** on a USB drive. There is nothing to wait for and no space is needed
on the recorder. To open the music in another program, export it instead.

A program or a script can fetch it as well, from `/projects/<name>.zip`, for
example `/projects/2026-12-26_19-30-00.zip`. With a password it needs the cookie
that the page gets when you sign in.

> [!NOTE]
> The old Linux command `unzip` may refuse a file over 4 GB with the words
> "overlapped components". The file is fine. Use `7z x` or `bsdtar -xf` instead.

## Audio format

| Format | Sound | Size of one hour, 18 channels | For |
| --- | --- | --- | --- |
| **WavPack** | Exact | As recorded, nothing is converted | RPP |
| **WAV** | Exact | About 9 GB | STEMS |
| **FLAC**, **ALAC** | Exact | Less than WAV | RPP, STEMS |
| **Opus**, **Vorbis** | Loses a little | About 1 GB at 128 kbit/s | RPP, STEMS |
| **AAC** | Loses a little | About 1 GB at 128 kbit/s | STEMS |

WAV works everywhere. ALAC and AAC open in Logic and on an iPhone. Take Opus,
Vorbis or AAC to listen, to rehearse and to send, and an exact format to mix.
A 32-bit float recording cannot become FLAC or ALAC. LiveRex needs FFmpeg for
everything except WavPack.

![Choose the bitrate](images/export-opus.png)

**Bitrate** appears for the formats that lose sound. More is better and larger.
It is an average, so loud places can take more than quiet ones. It counts for
each channel, so a stereo file gets twice as much. Opus files always have 48 kHz.

With WavPack, a REAPER project uses the recorded files, with all channels of an
interface in one file. With any other format you get one file for each track,
mono or stereo as you linked the channels, from the beginning of the evening to
the end. So you can still pull an item longer in REAPER.

> [!NOTE]
> REAPER can start an ALAC or Vorbis item one or two samples early. That is less
> than 0.05 ms and the same for all tracks, so they stay together.

## Options for STEMS

![Export as separate files](images/export-stems.png)

- **RAW Export** on: the whole evening, from beginning to end.
- **RAW Export** off: only the takes, one directly after the other. Channels
  that you switched off are silent.
- **Metronome** adds `metronome.mid` with every change of the tempo and the time
  signature. See [The tempo goes into the project](metronome.md#the-tempo-goes-into-the-project).

All files have the same length and start together. In your music program, put
them all at the beginning of the timeline, and they fit.

## Markers and events

RPP and STEMS exports have two more choices. Both are on at first, and a project
remembers what you chose.

| | RPP | STEMS |
|---|---|---|
| **Markers** | Markers on the timeline | `markers.mid` |
| **Events** | Text on the track **Events**, and the full list in the project notes: **File → Project settings → Notes** | `events.txt` |

The events are a list in the order of time: when the recording started and went
on, where sound was lost, and which problems there were. An event that happened when
nothing was recorded is only in the list. If sound was lost, you
also get a marker at each place and a file `dropouts.csv`. Switch **Events** off,
and the export has none of this. The takes always stay in the RPP project.
