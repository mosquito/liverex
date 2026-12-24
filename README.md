# LiveRex

The Rust recorder captures one input device. The browser demo runs separately.

## Build

Use Rust 1.97 or later, a C compiler, CMake and libclang. Set LIBCLANG_PATH
to the directory that contains the libclang library if necessary.
Cargo builds SQLite and WavPack from source.

- Linux requires pkg-config and the ALSA development files.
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
Select a directory with sufficient free space. Capture starts immediately
and includes all audio between takes until you finish the project.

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
`project.sqlite3`. Each start adds a file in `media/input-1/` with the name
`multitrack-YYYY-MM-DD_HH-MM-SS.wv`. A numeric suffix prevents replacement.

## Limits

The queue holds up to five seconds of input, with a limit of 256 MiB.
A full queue, a stream error or five seconds without input stops capture.
The recorder writes the queued frames and marks the project incomplete.
Check disk space manually. Use `finish` before you close the terminal.
A forced exit or disk error can leave the project open. Resume accepts
only projects that closed successfully.
