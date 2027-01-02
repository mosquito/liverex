# Install on Windows

You need a 64-bit Windows 10 or 11.

## 1. Download and unpack

1. Download
   [liverex-windows-amd64.zip](https://github.com/mosquito/liverex/releases/latest/download/liverex-windows-amd64.zip).
   If your PC has an ARM processor, such as Snapdragon, take
   [liverex-windows-arm64.zip](https://github.com/mosquito/liverex/releases/latest/download/liverex-windows-arm64.zip).
2. Right-click the file and choose **Extract All**.
3. Open the new folder until you see `liverex.exe`.

> [!NOTE]
> The program has no signature. If Windows shows **Windows protected your PC**,
> choose **More info** and then **Run anyway**.

If you want WAV, FLAC, Opus or AAC files later, open PowerShell and run
`winget install Gyan.FFmpeg`.

## 2. Allow the microphone

1. Install the driver from the maker of your interface, if there is one.
2. Open **Settings → Privacy & security → Microphone**. Switch on **Let desktop
   apps access your microphone**.
3. Connect the microphone or interface. Right-click an empty place in the LiveRex folder,
   choose **Open in Terminal** and run `.\liverex.exe list`. It must
   be in the list.

> [!TIP]
> In the power settings, stop the computer and its USB ports from sleeping. A
> sleeping computer does not record.

Now [open the recorder](open.md).
