# Projects, takes and markers

Think of a tape machine that starts when you arrive and runs until you go home.
While it runs, you put notes on the tape: "interview starts here", "song ends here",
"great answer". That is how LiveRex records.

The phone is only the remote control. If its battery dies, nothing happens to the
recording.

## Three words to know

These three words are on almost every screen.

| Word | What it is | Example |
| --- | --- | --- |
| **Project** | One session. It has all the sound from New project to Finish. | Episode 12, or Tuesday rehearsal |
| **Take** | A part of the project between REC and Stop. | One interview, or one song |
| **Marker** | A single point in time. | "Listen to this again" |

```text
Project   |==================== all sound is kept ====================|
Takes        [--- Take 1 ---]      [-- Take 2 --]   [---- Take 3 ----]
Markers              ^                                    ^
```

The gaps between takes are recorded as well. So if you press REC too late, the
beginning is still in the project.

> [!IMPORTANT]
> This also means that talk in the breaks is recorded. Tell the people in the
> room. Before you give a project to somebody, read
> [what each export contains](export.md#what-to-choose).

## One clock for everything

Every audio interface counts time with its own small clock, and no two clocks
run at exactly the same speed. If you simply recorded two interfaces side by
side, the drums from one would slowly drift away from the vocals of the other.

LiveRex prevents this. You choose one interface as the **Clock Source**. LiveRex
measures how the others drift and corrects them while it records. MIDI follows
the same clock. You need no extra cable between the interfaces.
