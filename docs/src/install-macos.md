# Install on macOS

Open the **Terminal** app and follow the steps in order.

## 1. Install the tools

Install Apple's command line tools. A window opens and asks you to confirm.

```sh
xcode-select --install
```

Install [Homebrew](https://brew.sh), then the other tools:

```sh
brew install git-lfs cmake ffmpeg
```

Then install Rust 1.97 or later from [rustup.rs](https://rustup.rs).

## 2. Get the source code

Replace `REPOSITORY` with the address of the LiveRex repository.

```sh
git lfs install
git clone REPOSITORY liverex
cd liverex
git lfs pull
```

The last command downloads the metronome sounds. Without them the build stops
and tells you to run it.

## 3. Build

```sh
cargo build --locked --release --bin liverex
```

This takes a few minutes. The finished program is `target/release/liverex`.

## 4. Allow the microphone

macOS treats every audio input as a microphone. Without permission, a recording
contains only silence.

1. Connect the interface and run `./target/release/liverex list`. Your interface
   must be in the list.
2. When macOS asks whether Terminal may use the microphone, choose **Allow**.
3. If it does not ask, open **System Settings → Privacy & Security →
   Microphone** and switch on **Terminal**.

> [!TIP]
> Keep the Mac on its charger and stop it from sleeping during a session. A
> sleeping computer does not record.

Now [open the recorder](open.md).
