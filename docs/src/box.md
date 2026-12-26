# Care for the box

[A recorder at the mixer](recorder.md) shows how to build the box. This
chapter has the rest: updates, the network and the log. The same setup has run on
an x86 mini PC and on a Raspberry Pi 4 with 64-bit Debian. Run the commands as
root.

The page listens on port 80 on all networks of the computer. Projects are in
`/var/lib/liverex/recordings`. To keep them on another disk, set `RECORDINGS` in
`/etc/liverex.env` to a folder that the user `liverex` may write to.

> [!NOTE]
> The service needs a dual-stack IPv6 socket for IPv4 access
> (`net.ipv6.bindv6only=0`, the default on most systems).

## Set it up with Ansible

`deploy/playbook.yaml` prepares a computer with Debian, Ubuntu or Raspberry Pi OS:
LiveRex, USB drives, a Samba share and the Wi-Fi access point. Run it on your own
computer, from a copy of the [source code](https://github.com/mosquito/liverex):

```sh
ansible-playbook -i root@192.168.1.20, deploy/playbook.yaml
```

Write the address of the recorder and keep the comma after it. The playbook asks
for two passwords: one for the page, one for the Wi-Fi. Leave the second one empty
if you do not want an access point. For the access point, the recorder must be
connected with a network cable.

The settings are at the top of the file. Change them with `-e`:

| Setting | Meaning |
| --- | --- |
| `data_dir` | The folder for recordings and exports, `/srv` at first |
| `recorder_hostname` | The name in the network, `liverex` at first |
| `wifi_country` | The country where you use the recorder, such as `DE`. **Set this**: it decides which channels are permitted |
| `wifi_name`, `wifi_channel` | The name and the channel of the Wi-Fi |
| `smb_password` | The password for the share. At first the same as for the page |

The share `liverex` has the whole data folder. Everybody in the network can read
it. The user `liverex` can also change and delete files. These are the original
recordings, so take care.

Run the playbook again to update LiveRex. It stops if a recording is running, but
it does not look for a running export.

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

## Share finished projects on the network

LiveRex can also offer only the finished projects to a Samba share. Set
`LIVEREX_SMB=smb://HOST/recordings` in `/etc/liverex.env`. LiveRex then creates
`.smb/recordings` in its recordings folder. It contains only finished projects,
and a project disappears from it when you resume it.

Share **only this folder**, read-only and with a login. The files in it are the
same files as the originals, so somebody with write access could damage them.
LiveRex itself does not install or start Samba. The
[playbook](#set-it-up-with-ansible) does, and it shares the whole data folder.

## A Wi-Fi of its own

LiveRex needs no internet connection, only a network that the phone can join. The
box can make one itself. We do it with `hostapd`. On a system with
NetworkManager, such as Raspberry Pi OS, two commands do the same. They end the
connection to your own Wi-Fi, so run them with a network cable connected:

```sh
nmcli device wifi hotspot ssid LiveRex password 'choose-a-password'
nmcli connection modify Hotspot connection.autoconnect yes
```

Try this at home first. A Raspberry Pi has no clock that runs without
power, so without internet its time can be wrong. Check the date in **Settings**.

You can correct the time while you record. The sound does not change. LiveRex
only corrects when this recording started, or when you resumed it. The name of
the project folder stays the same.

## See what it does

```sh
journalctl -u liverex -f
```
