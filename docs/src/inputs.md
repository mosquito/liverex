# Choose your inputs

Connect and switch on your interfaces and MIDI devices first. Then open
**Settings**. LiveRex looks for devices each time you open this page.

![The settings page](images/settings.png)

## Audio interfaces

Tap every microphone and interface that you want to record. Selected ones are green. LiveRex
records all inputs of each interface, so you cannot forget one.

## Clock Source

If you selected more than one interface, choose the **Clock Source**. All other
devices follow its clock.

Choose **the device that you trust most**: the best interface or the mixer, with a good cable
and its own power supply. A phone cannot be the Clock Source. The choice matters when a
cable comes loose:

| What is disconnected | What happens |
| --- | --- |
| Another interface | Only its tracks stop. LiveRex keeps trying to reconnect it. When it is back, it continues at the right place. |
| The Clock Source | The whole recording stops, because nothing keeps time any more. |

## Sample format

You can leave this as it is. The default, 24-bit PCM with 18 effective bits, is
a good balance between quality and size.

- **More bits** keep more of the very quiet details and make larger files. The
  orange number shows the level below which sound becomes silence.
- **32-bit float** stores exactly what the interface delivers and needs the most
  space. You can export it in every format except FLAC.

No format can repair sound that was already too loud at the interface. Leave
some room when you set the gain.

## MIDI input ports

Tap the keyboards, pads and other MIDI devices that you want to record. See
[Record MIDI](midi.md).

## Bluetooth and routes

Below the MIDI ports you connect [Bluetooth MIDI devices](midi.md#bluetooth-midi) and
[phones that play music](music.md#from-any-phone-bluetooth), and you set up **routes**
from [one MIDI device to another](midi.md#play-one-device-from-another) or from
[an audio input to an output](music.md). All this works at once. You do not press
**Apply** for it.

## Date and time

Projects are named after the date and time, so check the clock at the bottom of
the page. The name next to it is the time zone. To change it, see
[Date, time and time zone](box.md#date-time-and-time-zone). If the computer is not online
and the clock is wrong, use **Set manually**. It works with automatic network time on, too: once the computer is online,
network time corrects the clock again.

## Apply

Press **Apply**. LiveRex remembers the selection, also after a restart.
