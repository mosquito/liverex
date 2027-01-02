# What is LiveRex?

**LiveRex turns any small computer into a recorder for your mixer.**

Put a mini PC or an old laptop next to the mixer, connect one USB cable, and
press record on your phone. Every microphone and instrument gets its own track.
You need no music program, and nobody has to sit at a screen.

![A USB mixer, a USB recorder and USB MIDI connect to a small computer with LiveRex, one or all at once. A phone controls it.](images/setup.svg)

One mixer is enough. Do you have more? Connect a second interface, a recorder that
works as a USB interface, a keyboard and drum pads. LiveRex records them all
together, in one project.

## Why would I want that?

You play a great song at rehearsal, and nobody recorded it. Or somebody did, on
a phone, and you cannot hear the bass.

Your mixer can do better. A digital mixer with USB, such as the Behringer XR18,
sends every microphone and instrument out as a separate channel. But something
has to record them. Normally that is a computer with a music program: somebody
has to bring it, set it up, watch it, and remember to press record.

With LiveRex, a small box does this job by itself.

- **It never pauses.** Start it when you arrive, and it records until you go
  home. REC and Stop only mark where the songs are. Did you forget to press REC?
  The song is still there.
- **You get separate tracks.** Turn up the vocals, turn down the drums, make a
  demo or a live album. A phone recording cannot do that.
- **It stays out of the way.** The box sits next to the mixer. You look at it on
  your phone when you want to, and the recording goes on when you do not.

## What do I have at the end of the evening?

A project with one track for each channel, already named: *Kick*, *Bass*,
*Vocal*. Copy it to a USB drive and open it at home:

- as a ready project for [REAPER](https://www.reaper.fm), with your songs and
  markers in place, or
- as separate WAV or FLAC files for any other music program,
- as small Opus or AAC files to listen and rehearse.

![All channels during a recording, as you see them on the screen](images/meters.png)

## What else can it do?

- Record **several USB interfaces at once** and keep them in time with each
  other.
- Record **MIDI** from keyboards and pads together with the sound, over USB or
  [Bluetooth](midi.md#bluetooth-midi).
- Play one MIDI device from another: a **route** sends the notes of a keyboard to a
  synthesizer.
- Play [music from a phone](music.md) through the mixer for a rehearsal (on Linux).
- Play a **metronome** into the headphones of the band and save **every change of
  tempo and time signature**. They go into the REAPER project, and with separate
  files you get them as a MIDI file for any other music program.
- Set **noise gates** by listening to the quiet room for a few seconds.
- Remember your **channel names, icons and stereo pairs** for the next time.
- Compress the sound **without loss** to save space.
- **Show you when sound was lost**, for how long and where, and keep the rest in
  time.
- Keep a deleted project in a **trash** for 30 days.

## What do I need?

| | |
| --- | --- |
| **A mixer or audio interface with USB** | It must send its channels to a computer. We use a Behringer XR18. |
| **A small computer** | Almost anything: a mini PC for 200 euros, an old laptop, a Raspberry Pi. |
| **A phone, a tablet or any browser** | There is no app to install. |

**Just want to try it?** LiveRex also runs on the computer that you use every day,
with [Windows, macOS or Linux](install.md).

## What it is not

LiveRex does not mix and does not change what the audience hears. Your mixer
still does that. LiveRex only listens and records.

## Where do I start?

| I want to | Go to |
| --- | --- |
| Build the box for my mixer | [A recorder at the mixer](recorder.md) |
| Try it on my computer | [Use your own computer](install.md) |
| Record. The box is ready. | [Open the recorder](open.md) |
| Play a song from my phone through the mixer | [Play music through the recorder](music.md) |
| Know what the words mean | [Projects, takes and markers](how-it-works.md) |
| Get help now | [Solve a problem](problems.md) |

> [!NOTE]
> The pictures in this book show the real program with a pretend band on two
> interfaces, an XR18 and a Zoom R16, and with a pretend phone.
