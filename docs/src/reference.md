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

## Environment variables

Set these before you start `liverex serve`.

| Variable | Default | Meaning |
| --- | --- | --- |
| `HOST` | `127.0.0.1` | Address to listen on. Anything but the local address requires a password |
| `PORT` | `8790` | Port of the web page |
| `LIVEREX_PASSWORD` | none | Password for the page |
| `LIVEREX_ORIGIN` | none | The exact HTTPS address, if a proxy adds encryption |
| `RECORDINGS` | `recordings` | Folder for projects |
| `EXPORTS` | `exports` | Folder for local exports |
| `LIVEREX_INPUT` | none | ID of the interface to select at the first start |
| `LIVEREX_SMB` | none | Address of the [network share](box.md#share-finished-projects-on-the-network) |
| `LIVEREX_TRACE_TCP` | none | Set to `1` to log each connection |

The following ones change how LiveRex protects the recording. The defaults are
chosen for reliability. Change them only to solve a known problem.

| Variable | Default | Meaning |
| --- | --- | --- |
| `LIVEREX_DEPTH` | `10` | Seconds of sound that memory can hold for each interface |
| `LIVEREX_RINGS` | `512` | Limit for this memory in MiB, for all interfaces together. If it is too small for an interface, LiveRex refuses that interface |
| `LIVEREX_PERIOD` | `4096` | Size of the blocks that LiveRex asks the driver for. `0` leaves the choice to the driver |
| `LIVEREX_WARMUP` | `32` | Blocks used to measure the start time of an interface |

## An encrypted connection

LiveRex has no HTTPS of its own. Put a proxy in front of it, let LiveRex listen
on `127.0.0.1`, and set `LIVEREX_ORIGIN` to the HTTPS address. The proxy must
pass on the `Host` and `Origin` headers and WebSocket connections.
