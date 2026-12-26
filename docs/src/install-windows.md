# Install on Windows

## 1. Install the tools

- [Git for Windows](https://git-scm.com/download/win). It includes Git LFS.
- [Rust](https://rustup.rs) 1.97 or later, with the **GNU** toolchain. If you
  already have Rust, run
  `rustup default stable-x86_64-pc-windows-gnu`.
- [MSYS2](https://www.msys2.org). It supplies the compiler. In its **MINGW64**
  window, run:

  ```sh
  pacman -S mingw-w64-x86_64-gcc mingw-w64-x86_64-make \
    mingw-w64-x86_64-cmake mingw-w64-x86_64-clang \
    mingw-w64-x86_64-ffmpeg
  ```

Add `C:\msys64\mingw64\bin` to the `Path` environment variable. Then open a new
PowerShell window.

## 2. Get the source code

Replace `REPOSITORY` with the address of the LiveRex repository.

```powershell
git lfs install
git clone REPOSITORY liverex
cd liverex
git lfs pull
```

The last command downloads the metronome sounds. Without them the build stops
and tells you to run it.

## 3. Build

```powershell
$env:CMAKE_GENERATOR = "MinGW Makefiles"
$env:LIBCLANG_PATH = "C:\msys64\mingw64\bin"
cargo build --locked --release --bin liverex
```

This takes a few minutes. The finished program is `target\release\liverex.exe`.

## 4. Allow the microphone

1. Install the driver from the maker of your interface, if there is one.
2. Open **Settings → Privacy & security → Microphone**. Switch on **Let desktop
   apps access your microphone**.
3. Connect the interface and run `.\target\release\liverex.exe list`. Your
   interface must be in the list.

> [!TIP]
> In the power settings, stop the computer and its USB ports from sleeping. A
> sleeping computer does not record.

Now [open the recorder](open.md).
