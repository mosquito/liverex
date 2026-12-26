# How LiveRex works

Think of a tape machine that starts when you arrive and runs until you go home.
While it runs, you put notes on the tape: "song starts here", "song ends here",
"great solo". That is LiveRex.

## From the stage to your tracks

1. Microphones and instruments go into your **audio interface**.
2. The interface sends every input to the **recorder**, a computer that runs
   LiveRex, over USB.
3. The recorder writes all of it to its **disk**, all the time.
4. You watch and control it from a **browser**, on the same computer or on a
   phone.
5. Afterwards you **export** the tracks and mix them.

The browser is only a remote control. The recorder does the work. If your phone
runs out of battery, nothing happens to the recording.

## Project, take, marker

These three words are on almost every screen.

| Word | What it is | Example |
| --- | --- | --- |
| **Project** | One evening. It has all the sound from New project to Finish. | Tuesday rehearsal |
| **Take** | A part of the project between REC and Stop. | One song |
| **Marker** | A single point in time. | "Listen to this again" |

```text
Project   |==================== all sound is kept ====================|
Takes        [--- Take 1 ---]      [-- Take 2 --]   [---- Take 3 ----]
Markers              ^                                    ^
```

The gaps between takes are recorded as well. So if you press REC too late, the
beginning of the song is still in the project.

> [!IMPORTANT]
> This also means that talk between songs is recorded. Tell the people in the
> room. Before you give a project to somebody, read
> [what each export contains](export.md#what-to-choose).

## One clock for everything

Every audio interface counts time with its own small clock, and no two clocks
run at exactly the same speed. If you simply recorded two interfaces side by
side, the drums from one would slowly drift away from the vocals of the other.

LiveRex prevents this. You choose one interface as the **Clock Source**. LiveRex
measures how the others drift and corrects them while it records. MIDI follows
the same clock. You need no extra cable between the interfaces.
