# What is protected, and what is not

LiveRex does a lot to keep your recording. It cannot do everything. This page
tells you honestly where the limits are.

| What happens | What LiveRex does | What you may lose |
| --- | --- | --- |
| The browser closes, or the Wi-Fi fails | The recording continues | Nothing |
| The computer is busy for a moment | Memory holds the sound, normally up to 10 seconds | Nothing |
| It is busy for longer | Puts silence in the hole and reports a dropout | The time in the hole. Everything after it stays in place |
| Another interface is disconnected | Records the rest and reconnects it when it returns | Its sound while it was away |
| The Clock Source is disconnected | Stops. The project then needs [Recover](problems.md#the-recording-stopped) | Everything after that moment |
| The disk is almost full | Warns below 5 GB. Stops before it is full. The project then needs Recover | Everything after the stop |
| LiveRex crashes | Keeps the files. You can recover them | Usually about the last second |

## What you must know

**After a failure, the recording does not start again by itself.** Look at the
recorder from time to time, or keep the page open on a tablet.

**A power cut is a risk.** LiveRex saves to the disk about once a second, but we
have not tested real power cuts. A disk, and especially an SD card, can lose
more when the power goes. Use a laptop with a battery or a small UPS.

**One disk is one copy.** Copy the project to a second disk on the same evening.

**Very short losses can stay hidden.** If the driver of the interface reports a
loss, LiveRex marks it. If it says nothing, LiveRex finds losses of about 10 ms
or more by the clock. Shorter ones are not reported.
