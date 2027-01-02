# Settings and commands

## Commands

| Command | What it does |
| --- | --- |
| `liverex --version` | Shows the version |
| `liverex serve` | Starts the recorder with its web page |
| `liverex list` | Lists the audio inputs with their IDs |
| `liverex inputs`, `outputs`, `midi`, `midi-outputs` | Lists devices as JSON |
| `liverex recover PROJECT` | Recovers a project folder, like the button on the page |
| `liverex new FOLDER INPUT_ID [BITS]` | Records one interface without a web page |
| `liverex resume PROJECT` | Continues such a recording |

`new` and `resume` read commands from the keyboard, one on each line: `rec`,
`stop` and `finish`. `BITS` is 16 to 24, or 32 for float. The default is 18.

## PipeWire or ALSA

On Linux, LiveRex can reach your interfaces in two ways:

| `--backend` | Meaning |
| --- | --- |
| `pipewire` | The default. Other programs can use the interface at the same time |
| `alsa` | LiveRex opens the interface directly and has it for itself |

The option works with every command, for example `liverex serve --backend=alsa`.
For a service, set `LIVEREX_BACKEND` instead. If both are there, the option counts.

If PipeWire is not running when LiveRex starts, LiveRex uses ALSA. The top of the
screen then shows **No PipeWire**, and the settings explain what to do. LiveRex does
not change over while it runs: start PipeWire, then restart LiveRex.

The names of the interfaces change with the sound system, but LiveRex recognizes the
interface: the selected inputs, the channel settings and the metronome output stay, and
you can resume a project that was recorded in the other way. With two interfaces of the
same model, LiveRex may not know which one you mean. It then shows the input as offline
until you choose.

PipeWire runs for one user. LiveRex finds it only if it runs as the same user.
LiveRex does not start PipeWire. In a container, it needs the socket `pipewire-0` of the
computer, `XDG_RUNTIME_DIR` set to the folder with it, and the folder `/run/udev` to
recognize the interfaces.

On a recorder that LiveRex has for itself, this takes four steps: install `pipewire` and
`wireplumber`, let them start for the user `liverex` without a login
(`loginctl enable-linger liverex`), set `XDG_RUNTIME_DIR` for the service to
`/run/user/` with the number of this user, and remove `LIVEREX_BACKEND=alsa` from
`/etc/liverex.env`.

WirePlumber should use the profile **Pro Audio** for the interface. Then LiveRex gets all
channels in their own order.

> [!NOTE]
> On a desktop, the ALSA list can also contain entries such as **PipeWire Sound
> Server** or **Default**. They lead back to PipeWire. Choose the entry with the name
> of the interface.

## Phones over Bluetooth

[Music from a phone](music.md#from-any-phone-bluetooth) needs BlueZ, PipeWire with its
Bluetooth part (on Debian the package `libspa-0.2-bluetooth`) and WirePlumber 0.5 or
later. Without more settings, WirePlumber sends a phone to the first output at once. This
file makes the phone an input for LiveRex instead. Save it as
`/etc/wireplumber/wireplumber.conf.d/90-liverex.conf` and restart WirePlumber.

```text
wireplumber.profiles = {
  main = {
    # Bluetooth works without somebody at the screen.
    monitor.bluez.seat-monitoring = disabled
    # LiveRex talks to Bluetooth MIDI devices itself.
    monitor.bluez-midi = disabled
  }
}
monitor.bluez.properties = {
  bluez5.roles = [ a2dp_sink ]
}
monitor.bluez.rules = [
  {
    matches = [ { node.name = "~bluez_input.*" } ]
    actions = { update-props = {
      bluez5.media-source-role = "input"
      # 300 ms, because the packets of a phone come late now and then.
      bluez5.decode-buffer.latency = 13230
      node.async = true
    } }
  }
]
```

The role `a2dp_sink` makes the computer a loudspeaker and nothing else. On a computer
with Bluetooth headphones, leave `monitor.bluez.properties` out.

## An input for AirPlay

A receiver such as Shairport Sync plays like any program, and LiveRex records inputs, not
programs. So give PipeWire an input with a place for the receiver to play in. Save this as
`/etc/pipewire/pipewire.conf.d/90-liverex.conf` and restart PipeWire.

```text
context.modules = [
  {
    name = libpipewire-module-loopback
    args = {
      node.description = "AirPlay"
      audio.position = [ FL FR ]
      capture.props = {
        node.name = "liverex-in.airplay"
        media.class = Audio/Sink
        priority.session = 0
      }
      playback.props = {
        node.name = "airplay"
        media.class = Audio/Source
        priority.session = 0
      }
    }
  }
]
```

Keep both names. LiveRex hides an output whose name begins with `liverex-in.`, and it
begins `airplay` as a stereo pair. Then send the receiver there, in the settings of
Shairport Sync:

```text
general = {
  name = "LiveRex";
  output_backend = "pipewire";
};
pipewire = {
  sink_target = "liverex-in.airplay";
};
```

Shairport Sync must be built with PipeWire, and it must run as the same user as PipeWire.

## Environment variables

Set these before you start `liverex serve`.

| Variable | Default | Meaning |
| --- | --- | --- |
| `HOST` | `127.0.0.1` | Address to listen on. Anything but the local address requires a password |
| `PORT` | `8790` | Port of the web page |
| `LIVEREX_BACKEND` | `pipewire` | Linux only: `pipewire` or `alsa`, like the option `--backend` |
| `LIVEREX_PASSWORD` | none | Password for the page |
| `LIVEREX_ORIGIN` | none | The exact HTTPS address, if a proxy adds encryption |
| `RECORDINGS` | `recordings` | Folder for projects |
| `EXPORTS` | `exports` | Folder for local exports |
| `LIVEREX_TRASH` | `.trash` in the recordings folder | Folder for [deleted projects and exports](files.md#the-trash) |
| `LIVEREX_TRASH_DAYS` | `30` | Days until something in the trash is erased |
| `LIVEREX_TRASH_FREE` | a tenth of the disk, at least 20 | GB that must stay free. With less, the oldest things in the trash are erased earlier |
| `LIVEREX_INPUT` | none | ID of the interface to select at the first start |
| `LIVEREX_SMB` | none | Address of the [network share](box.md#share-finished-projects-on-the-network) |
| `LIVEREX_TRACE_TCP` | none | Set to `1` to log each connection |

The following ones change how LiveRex protects the recording. The defaults are
chosen for reliability. Change them only to solve a known problem.

| Variable | Default | Meaning |
| --- | --- | --- |
| `LIVEREX_DEPTH` | `10` | Seconds of sound that memory can hold for each interface |
| `LIVEREX_RINGS` | `512` | Limit for this memory in MiB, for all interfaces together. If it is too small for an interface, LiveRex refuses that interface |
| `LIVEREX_PERIOD` | `4096` | Size of the blocks that LiveRex asks for. `0` leaves the choice to the driver. PipeWire has a limit of its own, often `2048` |
| `LIVEREX_WARMUP` | `32` | Blocks used to measure the start time of an interface |

## An encrypted connection

LiveRex has no HTTPS of its own. Put a proxy in front of it, let LiveRex listen
on `127.0.0.1`, and set `LIVEREX_ORIGIN` to the HTTPS address. The proxy must
pass on the `Host` and `Origin` headers and WebSocket connections.
