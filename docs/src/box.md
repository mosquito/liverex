# Set up a recorder box

This chapter is for the technical person. It turns a small Linux computer into a
recorder that starts with the power and needs no screen. It has been used on an
x86 mini PC and on a Raspberry Pi 4 with 64-bit Debian.

## Install the service

[Download and unpack LiveRex](install-linux.md) first. Then run these commands as
root in the unpacked folder:

```sh
useradd --system --home-dir /var/lib/liverex --groups audio liverex
install -D -m 755 liverex /opt/liverex/liverex
install -m 644 deploy/liverex.service /etc/systemd/system/
install -m 600 /dev/null /etc/liverex.env
```

Put a password into `/etc/liverex.env`:

```sh
LIVEREX_PASSWORD=choose-a-password
```

Start it:

```sh
systemctl daemon-reload
systemctl enable --now liverex
```

The page is now at `http://ADDRESS/`, without a port number. The service listens
on port 80, on all networks of the computer. It keeps projects in
`/var/lib/liverex/recordings`.

> [!NOTE]
> The service needs a dual-stack IPv6 socket for IPv4 access
> (`net.ipv6.bindv6only=0`, the default on most systems).

## Update

Never update during a recording. Open the page and check that the state is
**Idle** and that no export is running. Then unpack the new version and run in its
folder:

```sh
install -m 755 liverex /opt/liverex/liverex.new
cp -p /opt/liverex/liverex /opt/liverex/liverex.old
mv /opt/liverex/liverex.new /opt/liverex/liverex
systemctl restart liverex
```

To go back, copy `liverex.old` over `liverex` and restart the service.

## USB drives

To mount USB drives automatically under `/media`, install `udisks2` and the
rules from the same folder:

```sh
install -d -m 755 /media
install -m 644 deploy/49-liverex-usb.rules /etc/polkit-1/rules.d/
install -m 644 deploy/90-liverex-usb.rules /etc/udev/rules.d/
install -m 644 deploy/liverex-usb@.service /etc/systemd/system/
systemctl daemon-reload
udevadm control --reload
```

## Share finished projects on the network

LiveRex can offer finished projects to a Samba share. Set
`LIVEREX_SMB=smb://HOST/recordings` in `/etc/liverex.env`. LiveRex then creates
`.smb/recordings` in its recordings folder. It contains only finished projects,
and a project disappears from it when you resume it.

Share **only this folder**, read-only and with a login. The files in it are the
same files as the originals, so somebody with write access could damage them.
LiveRex does not install or start Samba.

## A Wi-Fi of its own

A box with its own access point (for example with `hostapd`) works in places
without a network. LiveRex needs no internet connection. Without one, the clock
of a computer that has no battery-backed clock can be wrong after a power cut.
Check the date in **Settings**.

## See what it does

```sh
journalctl -u liverex -f
```
