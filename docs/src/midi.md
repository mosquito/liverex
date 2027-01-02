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

## Bluetooth MIDI

On Linux, LiveRex connects keyboards and controllers with **Bluetooth MIDI** by
itself. You need no other program.

1. Switch the device on and hold it near the recorder. Disconnect it from your
   phone or tablet first, because it talks to only one partner.
2. Open **Settings** and press **Search** under **Bluetooth MIDI**.
3. Press **Connect** next to the name of the device.
4. Tap the device under **MIDI input ports** and press **Apply**.

![Bluetooth devices in the settings](images/bluetooth.png)

LiveRex remembers the device. When it was out of range or switched off, it
connects again by itself, also during a recording. **Rename** gives it a name of your
own, and **Hold to forget** removes it.

If you do not see **Bluetooth MIDI**, the computer has no Bluetooth, or its
[Bluetooth service](install-linux.md#1-install-the-helper-programs) is missing.
On macOS and Windows, connect the device in the settings of the system.

> [!NOTE]
> Radio can fail where a cable does not. For a concert, use USB if the device
> has it.

## Play one device from another

A **route** sends everything from a MIDI input to a MIDI output, for example from
a Bluetooth keyboard to a synthesizer on USB.

1. Open **Settings** and find **Routes**. If there is a **Type**, choose
   **MIDI**.
2. Choose the input under **From** and the output under **To**.
3. Leave the **Channel** below **From** at **All**, or choose the only one to take.
4. Leave the **Channel** below **To** at **As played**, or choose the channel to which the
   synthesizer listens. Then everything goes to this one channel, also drums.
5. Press **Add route**.

![Routes for MIDI and for sound](images/routes.png)

Routes work at once and all the time, with or without a recording. An input can
go to several outputs, and several inputs to one. Each channel of an input can have
its own route. To choose another input channel, remove the route and add a new one.
LiveRex remembers the routes and continues them when a device comes back. **Hold to
remove** ends a route. The
recording stays as you played it, whatever channel or volume you choose.

**Volume** makes the notes of one route softer or louder. At the mark, 127, they stay as
you play them, and 255 makes them twice as hard. The instrument thinks that you play
harder, so its sound can change a little too. No note gets harder than 127.

If a route says **Stopped: the notes came back in a loop**, the synthesizer sends back
what it receives. Switch that off on the synthesizer, or remove the route.

> [!NOTE]
> On Windows, some drivers let only one program use a MIDI device. Such an input
> cannot have a route and be recorded at the same time.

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
not know how long that takes for your device and does not correct it. Only
Bluetooth MIDI tells when a key was pressed, and LiveRex uses that. If the
notes seem late in your music program, move the whole MIDI track a little to the
left.
