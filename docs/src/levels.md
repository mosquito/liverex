# Watch levels and set gates

## The meters

![The meters of the first interface](images/meters.png)

Open **Audio** during a recording. Each channel has a meter. Zero is at the top
and is the loudest possible level.

- **The bar moves** when somebody speaks or plays: the channel works.
- **The bar stays empty**: check the cable and the microphone.
- **The bar reaches 0**: the sound is too loud and distorts. Turn down the
  **gain on the microphone, interface or mixer**. LiveRex cannot repair it later. Peaks
  between −18 and −6 leave enough room for a laugh or a loud chorus.

The arrows at the top show more channels. The list at the top left changes to
another interface.

![The second interface](images/second-interface.png)

## The input gate

A gate is a door for sound. While the sound is louder than the **threshold**,
the door is open. When it gets quieter, the door closes, and LiveRex writes pure
silence. This removes hum and noise from silent microphones and makes the files
smaller.

> [!WARNING]
> A closed gate removes sound for good. If you are not sure, leave the threshold
> at −100. At this setting the gate lets practically everything through.

The orange line in the meter is the threshold. The part of a bar below it is
gray.

### Set a gate

Tap **Input Gate** below a channel.

![The settings of one gate](images/gate.png)

The easiest way is to let LiveRex listen:

1. Ask everybody to be **quiet**, but leave the microphones on.
2. Hold **Hold for Auto · 5 s**, or **Hold for Auto Gate · All channels · 8 s**
   to set all channels together.
3. Wait in silence until it is done.
4. Speak softly, or play the quietest part of a song. If the start or the end of a word
   or a note is missing, move the threshold down.

To change several gates before a project, use **All gates** on the **Audio**
page.

### Advanced settings

You rarely need these.

| Setting | Meaning | Default |
| --- | --- | --- |
| Attack | How fast the door opens | 2 ms |
| Hold | How long it stays open after the sound gets quiet | 120 ms |
| Release | How slowly it closes | 250 ms |
| Hysteresis | How much quieter the sound must get before it closes | 4 dB |
| Pre-roll | How much sound before the opening is kept | 40 ms |
