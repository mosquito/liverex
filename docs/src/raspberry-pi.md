# A Raspberry Pi at the mixer

In this chapter you build the box: a Raspberry Pi that starts with the power and
is ready to record. It needs no screen and no keyboard.

You type some commands, but you only copy them. Plan about half an hour. If you
have never used a terminal, ask a friend to sit next to you. You do it once.

## What you need

- A **Raspberry Pi 4** or later with its power supply
- An **SD card** with 64 GB or more. One hour of an XR18 needs up to 9 GB
- The **USB cable** for your mixer
- A normal computer to prepare the card

## 1. Prepare the card

1. Install [Raspberry Pi Imager](https://www.raspberrypi.com/software/) on your
   computer and start it.
2. Choose your Raspberry Pi, then **Raspberry Pi OS Lite (64-bit)**, then the
   card.
3. Open the settings that Imager offers. Set:
   - the hostname `liverex`
   - a user name and a password
   - the name and password of your Wi-Fi
   - **SSH** on, with a password
4. Write the card, put it into the Raspberry Pi and connect the power.

## 2. Connect to it

Wait two minutes. On your computer, open a terminal (on Windows: PowerShell) and
use the user name that you chose:

```sh
ssh USERNAME@liverex.local
```

Everything below runs in this window, on the Raspberry Pi.

## 3. Install LiveRex

Copy these lines one block at a time.

```sh
sudo apt update
sudo apt install -y alsa-utils ffmpeg udisks2 curl
```

```sh
curl -LO https://github.com/mosquito/liverex/releases/latest/download/liverex-linux-arm64.tar.gz
tar xf liverex-linux-arm64.tar.gz
cd liverex-linux-arm64
```

```sh
sudo useradd --system --home-dir /var/lib/liverex --groups audio liverex
sudo install -D -m 755 liverex /opt/liverex/liverex
sudo install -m 644 deploy/liverex.service /etc/systemd/system/
sudo install -d -m 755 /media
sudo install -m 644 deploy/49-liverex-usb.rules /etc/polkit-1/rules.d/
sudo install -m 644 deploy/90-liverex-usb.rules /etc/udev/rules.d/
sudo install -m 644 deploy/liverex-usb@.service /etc/systemd/system/
```

Choose a password for the page and write it here instead of `my-password`:

```sh
sudo install -m 600 /dev/null /etc/liverex.env
echo 'LIVEREX_PASSWORD=my-password' | sudo tee /etc/liverex.env
```

Start it. From now on it starts by itself.

```sh
sudo systemctl daemon-reload
sudo udevadm control --reload
sudo systemctl enable --now liverex
```

## 4. Connect the mixer

Connect the mixer to the Raspberry Pi with the USB cable and switch it on. On
your phone, in the same Wi-Fi, open

**<http://liverex.local/>**

and enter the password. If the phone does not find this address, use the number
that `hostname -I` shows on the Raspberry Pi, for example
`http://192.168.1.20/`.

You see the first screen. Continue with [Open the recorder](open.md#the-first-screen).

## At a place without Wi-Fi

The phone and the box must be in the same network, but they need no internet. A
small travel router is the simple way: teach the Raspberry Pi its Wi-Fi at home
and bring it along.

The Raspberry Pi can also make its own Wi-Fi. See
[A Wi-Fi of its own](box.md#a-wi-fi-of-its-own).

> [!TIP]
> An SD card is fine to start with. For regular use, record to an SSD: it is
> faster and lives longer. And make a test recording at home before the first
> real evening.
