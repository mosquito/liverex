# Install on macOS

You need macOS 11 or later. Open the **Terminal** app and follow the steps in
order.

## 1. Download and unpack

On a Mac with an Apple chip:

```sh
curl -LO https://github.com/mosquito/liverex/releases/latest/download/liverex-macos-arm64.tar.gz
tar xf liverex-macos-arm64.tar.gz
cd liverex-macos-arm64
```

On a Mac with an Intel chip:

```sh
curl -LO https://github.com/mosquito/liverex/releases/latest/download/liverex-macos-amd64.tar.gz
tar xf liverex-macos-amd64.tar.gz
cd liverex-macos-amd64
```

> [!NOTE]
> The program has no Apple signature. If you download the file with a browser
> instead, macOS refuses to open it. Then run `xattr -d com.apple.quarantine
> liverex` in the unpacked folder.

If you want WAV, FLAC, ALAC, Opus or AAC files later, install
[Homebrew](https://brew.sh) and run `brew install ffmpeg`. This FFmpeg cannot
write Vorbis: take Opus instead.

## 2. Allow the microphone

macOS treats every audio input as a microphone. Without permission, a recording
contains only silence.

1. Connect the microphone or interface and run `./liverex list`. It must be in the
   list.
2. When macOS asks whether Terminal may use the microphone, choose **Allow**.
3. If it does not ask, open **System Settings → Privacy & Security →
   Microphone** and switch on **Terminal**.

> [!TIP]
> Keep the Mac on its charger and stop it from sleeping during a session. A
> sleeping computer does not record.

Now [open the recorder](open.md).
