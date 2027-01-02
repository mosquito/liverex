# Play music through the recorder

For a rehearsal, your phone can play a song through the mixer. You can also hear any
other input on any output. This needs a recorder on Linux with
[PipeWire](reference.md#pipewire-or-alsa).

## Make a route

A **route** sends an audio input to an audio output.

1. Open **Settings** and find **Routes**.
2. Choose **Audio** under **Type**.
3. Choose the input under **From** and the output under **To**. The numbers are the
   channels.
4. Press **Add route**.

![A song from AirPlay and a phone go to the mixer](images/routes.png)

A route works at once and all the time, with or without a recording. LiveRex remembers
it and continues it when a device comes back. **Hold to remove** ends it. A
recording stays as it is, because it comes from the inputs and not from the routes.

**Volume** makes one route quieter or up to 20 dB louder, so you can balance several
sources that play on the same outputs. At the mark, 0 dB, the sound stays as it
is. Above it a loud source can distort, because nothing limits it.

> [!WARNING]
> A route from the mixer back to the same mixer can make a loud howl. Turn the
> faders down before you try it.

If you hear nothing, look at the mixer. It decides which of its channels plays the
sound from USB, and many mixers let you choose the USB channels for it.

## From an iPhone, iPad or Mac: AirPlay

LiveRex does not receive AirPlay by itself. A program beside it does, such as
[Shairport Sync](https://github.com/mikebrady/shairport-sync). Somebody technical sets
it up once: see [An input for AirPlay](reference.md#an-input-for-airplay).

1. Connect the phone to the same network, or to the Wi-Fi of the recorder.
2. Play a song, press the AirPlay button and choose the recorder.
3. Make a route from **AirPlay** to your mixer. You need to do this only once.

The volume of the phone also sets the volume here.

## From any phone: Bluetooth

The phone plays to the recorder like to a Bluetooth speaker. PipeWire takes the sound,
and LiveRex lets the phone in. PipeWire needs
[a few settings](reference.md#phones-over-bluetooth) for it, once.

1. Open **Settings** and press **Connect a phone** under **Music from a phone**.
2. Open the Bluetooth settings of the phone and choose the recorder. It can be seen for
   two minutes.
3. Make a route from the phone to your mixer.

A phone stays in the list while it is away. Its route says **Waiting for music** when the
phone is connected and does not play.

Many phones have the same name. Press **Rename** and call each one after its owner. The
new name is also in the routes. An empty name brings the old one back.

A phone can be connected and still play to nobody, for example after an update of the
recorder. LiveRex sees that and gets the sound back within half a minute.

A known phone connects without the button. **Hold to forget** removes it. At all other
times the recorder accepts no new phone. For a second phone, press the button again.

If you do not see **Music from a phone**, PipeWire does not take sound from Bluetooth.
Check [its settings](reference.md#phones-over-bluetooth).

## Record the music

**AirPlay** and a connected phone are inputs like all others. To record the music, add
the input as [another input of the project](inputs.md).

You can choose a phone before the project starts, also while it is away or silent. Its
track begins when the music does. A phone cannot be the Clock Source, because it is not
there between the songs.
