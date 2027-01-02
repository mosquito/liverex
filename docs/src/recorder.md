# A recorder of its own

In this chapter you turn a small computer into a recorder. It starts with the
power, is ready to record, and needs no screen and no keyboard.

You type some commands, but you only copy them. Plan about an hour. If you have
never installed Linux, ask a friend to sit next to you. You do it once.

## What you need

- **A computer.** Take what you have:

  | Computer | Good to know |
  | --- | --- |
  | Mini PC | Small and quiet. A cheap one is enough |
  | Old laptop | Its battery protects the recording if the power fails |
  | Raspberry Pi 4 or later | The smallest. Records to an SD card or an SSD |

- **Free disk space.** One hour of one microphone needs up to 0.5 GB, and one hour of a
  mixer with 18 channels up to 9 GB.
- **Your microphone, interface or mixer** with its USB cable.

> [!WARNING]
> Step 1 deletes everything on that computer. Save what you need first.

## 1. Put Linux on it

**Mini PC or old laptop.** Install [Debian](https://www.debian.org/distrib/) from
a USB stick. In the installer:

- Enter `liverex` as the hostname.
- Leave the root password **empty**. Then your own user may install programs.
- In the list of software, switch off the desktop and switch on **SSH server**.

**Raspberry Pi.** Install
[Raspberry Pi Imager](https://www.raspberrypi.com/software/) on another computer
and choose **Raspberry Pi OS Lite (64-bit)**. In its settings, enter the hostname
`liverex`, a user name and password and your Wi-Fi, and switch on **SSH**.

## 2. Connect to it

You can type on the computer itself. It is easier to copy the commands from
another one. Open a terminal there (on Windows: PowerShell) and use the user name
that you chose:

```sh
ssh USERNAME@liverex.local
```

If it does not find `liverex.local`, use the number that `hostname -I` shows on
the recorder.

## 3. Install LiveRex

Copy these lines one block at a time.

```sh
sudo apt update
sudo apt install -y alsa-utils ffmpeg libpipewire-0.3-0 udisks2 polkitd util-linux-extra bluez curl avahi-daemon
```

For a Raspberry Pi, change `amd64` in the first line to `arm64`.

```sh
KIND=amd64
curl -LO https://github.com/mosquito/liverex/releases/latest/download/liverex-linux-$KIND.tar.gz
tar xf liverex-linux-$KIND.tar.gz
cd liverex-linux-$KIND
```

```sh
sudo useradd --system --home-dir /var/lib/liverex --groups audio liverex
sudo install -D -m 755 liverex /opt/liverex/liverex
sudo install -m 644 deploy/liverex.service /etc/systemd/system/
sudo install -d -m 755 /media
sudo install -m 644 deploy/49-liverex-usb.rules /etc/polkit-1/rules.d/
sudo install -m 644 deploy/90-liverex-usb.rules deploy/90-liverex-audio.rules deploy/90-liverex-clock.rules /etc/udev/rules.d/
sudo install -m 644 deploy/liverex-usb@.service /etc/systemd/system/
```

Choose a password for the page and write it here instead of `my-password`:

```sh
sudo install -m 600 /dev/null /etc/liverex.env
echo 'LIVEREX_PASSWORD=my-password' | sudo tee /etc/liverex.env
```

No other program on this computer uses the interface, so LiveRex can have it
[for itself](reference.md#pipewire-or-alsa):

```sh
echo 'LIVEREX_BACKEND=alsa' | sudo tee -a /etc/liverex.env
```

Audio routes and [music from a phone](music.md) do not work this way. They need
PipeWire, and you can [change to it later](reference.md#pipewire-or-alsa).

Start it. From now on it starts by itself.

```sh
sudo systemctl daemon-reload
sudo udevadm control --reload
sudo udevadm trigger --action=change --subsystem-match=rtc --subsystem-match=usb
sudo systemctl enable --now liverex
```

**On a laptop**, also run this. Otherwise it goes to sleep and stops recording when
you close the lid.

```sh
sudo install -d /etc/systemd/logind.conf.d
printf '[Login]\nHandleLidSwitch=ignore\nHandleLidSwitchExternalPower=ignore\n' | sudo tee /etc/systemd/logind.conf.d/lid.conf
sudo systemctl restart systemd-logind
```

## 4. Connect the microphone or mixer

Connect it to the recorder with the USB cable and switch it on. On
your phone, in the same Wi-Fi, open

**<http://liverex.local/>**

and enter the password. If the phone does not find this address, use the number,
for example `http://192.168.1.20/`.

You see the first screen. Continue with [Open the recorder](open.md#the-first-screen).

## At a place without Wi-Fi

The phone and the box must be in the same network, but they need no internet. A
small travel router is the simple way: connect the recorder to it with a cable and
bring it along.

The recorder can also make its own Wi-Fi. See
[A Wi-Fi of its own](box.md#a-wi-fi-of-its-own).

> [!TIP]
> Make a test recording at home before the first important one. On a Raspberry Pi,
> an SD card is fine to start with. For regular use, take an SSD: it is faster and
> lives longer.
