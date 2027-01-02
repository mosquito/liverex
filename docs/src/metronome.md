# Use the metronome

The metronome does two things. It plays a click for the band, and it **writes the
tempo of the whole session into your project**.

At home, the grid of your music program then fits what you played. You can cut on
the bar, copy a chorus, add drums or correct MIDI notes, and everything falls into
place.

The metronome is for music. Recording works without it, and a podcast does not need it.

## Start and stop

Use the box on the right of the screen.

- **−** and **+** change the tempo by one beat per minute.
- **Tap tempo**: tap in time with the music, and LiveRex works out the tempo.
- **Start** and **Stop** switch the click. The coloured bars show the beat.

If the button says **Visual only**, LiveRex found no audio output. You see the
beat but hear nothing.

## The tempo goes into the project

Every song has its own tempo, and some change it in the middle. LiveRex remembers
**each change** of the tempo and the time signature, and the exact place in the
recording where you made it.

```text
Song      [---- Song 1 ----]   [--------- Song 2 ---------]   [- Song 3 -]
Tempo     120                  92               98            140
Beats     4/4                  6/8                            4/4
```

When you [export](export.md), all these changes go along:

- **REAPER**: the project has a tempo map. The bars and beats on the timeline
  change where you changed them.
- **STEMS**: switch on **Metronome**, and you get `metronome.mid`. It has every
  change of the tempo and the time signature. Import it together with the tracks,
  and let your music program use its tempo. If you export only the takes, the
  tempo moves along with them.

For the best result, set the tempo before each song and press **Start** on the
first beat. A new bar begins there.

> [!NOTE]
> LiveRex saves the tempo that you **set**. It does not listen to the band and
> guess. If you play without the click, the grid fits only as well as you kept the
> tempo.

**The click itself is not mixed into your tracks**, unless a microphone hears it.

## Settings

Tap the time signature, for example **4/4**.

![The metronome settings](images/metronome.png)

- **Rhythm**: the tempo, the time signature, which beats are accented and how
  many steps each beat has.
- **Click**: the volume of each kind of click.
- **USB interface** and **USB output**: where the click comes out. Choose the
  outputs that lead to the headphones of the band.

If the metronome is running, you hear each change at once. **Apply** keeps the
changes. **Cancel** goes back.

> [!WARNING]
> Turn the volume down and check the output **before** the audience arrives. The
> wrong output sends the click to the loudspeakers.
