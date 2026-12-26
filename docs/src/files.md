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

Finish the active project first. Then copy or delete the whole folder with the
normal tools of the system. Restart LiveRex after you delete a project.

If LiveRex [shares projects on the network](box.md#share-finished-projects-on-the-network),
also delete the folder with the same name in `recordings/.smb/recordings`. The
space becomes free only when both are gone.
