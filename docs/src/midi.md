# Record MIDI

A keyboard can send two things: its **sound** through an audio cable, and
**MIDI** through USB. MIDI is not sound. It is the list of keys that you
pressed, how hard, and when. With it you can change a wrong note or choose a
different piano sound after the concert.

Record both if you can.

## Switch it on

1. Connect the device and open **Settings**.
2. Tap it under **MIDI input ports**. You can select several.
3. Press **Apply**. You can also do this during a recording.

## Check that it works

Open **MIDI** and play. Each device has 16 channels. A channel lights up when a
message arrives.

![Two MIDI devices are playing](images/midi.png)

MIDI is recorded for the whole project, like the sound. You do not need to start
it.

## Is it in time with the sound?

Yes. Each message is stored at the position in the sound at which it arrived.
This stays right even if some sound is lost.

A message needs a moment to travel from the key to the computer. LiveRex does
not know how long that takes for your device and does not correct it. If the
notes seem late in your music program, move the whole MIDI track a little to the
left.
