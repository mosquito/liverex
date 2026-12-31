# Files on the disk

Each project is one folder. It is complete in itself.

```text
recordings/
├── 2026-12-26_19-30-00/           one project
│   ├── project.sqlite3            takes, markers, MIDI, settings, dropouts
│   └── media/
│       ├── XR18/
│       │   └── multitrack-2026-12-26_19-30-00.wv
│       └── Zoom_R16/
│           └── multitrack-2026-12-26_19-30-00.wv
└── .layouts.sqlite3               your templates and last settings
```

- A `.wv` file is [WavPack](https://www.wavpack.com): compressed without loss,
  with all channels of one interface. REAPER can open it.
- An interface gets another file when it was disconnected, when you change the
  sample format, or when you resume the project. The database knows where each
  file belongs.

> [!WARNING]
> Do not rename, move or edit files inside a project folder. To work with the
> sound, [export it](export.md).

## Rescue the sound by hand

Even without LiveRex, the free program `wvunpack` from
[WavPack](https://www.wavpack.com) can turn a file into a multichannel WAV:

```sh
wvunpack multitrack-2026-12-26_19-30-00.wv
```

Work on a copy.

## Copy or delete a project

Finish the active project first. Then copy the whole folder with the normal tools
of the system.

To delete a project, open it on the page and hold **Hold to delete**. Its folder
moves to the trash.

## The trash

Deleted projects and exports are in the folder `.trash` inside the recordings
folder. `LIVEREX_TRASH` can [name another folder](reference.md#environment-variables). LiveRex
does not show the trash on the page.

```text
.trash/deleted-2026-12-31_15-20-00/recordings/2026-12-26_19-30-00
```

This project was deleted on 31 December at 15:20. To get it back, move the folder
`2026-12-26_19-30-00` back to the recordings folder and restart LiveRex. An export
goes back to the exports folder and needs no restart.

LiveRex erases what is in the trash after 30 days. When less than a tenth of the
disk is free, or less than 20 GB, it does not wait and erases the oldest first,
until there is enough space or the trash is empty. **Events**
on the page shows what was erased and why. LiveRex never erases a
recording that is not in the trash. When somebody sets the clock forward, the 30
days start later by the same time.

To free the space at once, delete the folders in the trash. LiveRex leaves other
files that you put there alone.

If the exports or recordings are on another disk than the trash, what you delete
there stays on that disk, in a folder `.trash` of its own.
