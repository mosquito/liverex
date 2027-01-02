# Solve a problem

First look at the state at the top of the screen. If it is orange or red, it names the
problem. Tap **Events** next to it.

- **Now** shows what is wrong at this moment, since when, and why.
- **Earlier** shows what happened before: problems with their start and end,
  dropouts, failed exports, and when each project started and finished.

Each event has a level:

| Level | Example |
| --- | --- |
| Notice, grey | A project started. A phone stopped playing |
| Warning, orange | A device is offline. Sound was lost. Low disk space |
| Error, red | The recording stopped. An export failed |

The button blinks when there is a new warning or error, until you open it. LiveRex keeps the
last 100 events, also after a restart. `LiveRex started` without `LiveRex stopped`
before it means that the power or the program failed.

Tap the state itself to see which devices are active.

![The system status](images/status.png)

## The recording stopped

The orange text gives the reason.

![A project that did not finish](images/incomplete.png)

**If people are waiting, record first and repair later:**

1. Check the cable and the power of the interface.
2. Press **New project**. You are recording again, in a new project.

The old project is safe. Later, open it. It is marked **Incomplete**.

1. Press **Recover complete audio blocks**.
2. LiveRex checks the files and keeps all sound that is whole. It tells you
   which part is missing. This can take a while for a long project.

![The project after the recovery](images/recovered.png)

Now you can export it like any other project.

| Reason | What to do |
| --- | --- |
| No PipeWire | The recorder still works. See [PipeWire or ALSA](reference.md#pipewire-or-alsa) |
| Input lost | The Clock Source was disconnected or sent no sound data for five seconds. Check its cable, its power and the USB hub |
| Low disk space | Copy projects to another disk and [free some space](projects.md#free-some-space) |
| Recorder killed, or Recorder exited | The system ended the program, or it failed. Give the report to the technical person |

## A device is offline

LiveRex watches the selected devices during a recording. When one of them is lost,
the recording goes on without it. When the device is back, LiveRex connects it again.

A MIDI device can come back under another number. Then it stays offline, and
**Events** gives the new number. Select that one in **Settings** and switch the old
one off.

## Dropouts

A dropout is a place where sound was lost. LiveRex fills it with silence, so that
everything after it stays in time.

During the recording, tap **Events** at the top. It lists each dropout as it
happens.

![A dropout in the events](images/status-dropout.png)

Later you find them in the project.

![The dropouts of a project](images/dropouts.png)

Each line shows the device, the reason, the time and the length. `~` means that
the length was measured with the clock and is not exact.

| Reason | Meaning |
| --- | --- |
| overflow | The recorder was too busy or the disk was too slow |
| xrun | The computer did not collect the sound from the interface in time |
| unreported | Sound is missing, but the driver did not say why |
| offline | The device was disconnected |

A single short dropout can happen. If you see them often:

- Close other programs on the recorder.
- Connect the interface directly, without a USB hub, and try another cable.
- Record to a fast internal disk or SSD, not to an SD card or a USB stick.

## My microphone or interface is not in the list

- Is it on, and is the cable in? Open **Settings** again to repeat the search.
- Is another program using it? Close music programs and video calls.
- Does the top of the screen say **No PipeWire**? See
  [PipeWire or ALSA](reference.md#pipewire-or-alsa).
- Can the system see it? Check its sound settings.
- On macOS and Windows, check the permission for the microphone.

## A channel is silent

- Is the microphone switched on? Does the meter on the mixer or interface move? If not,
  the problem is before LiveRex.
- Is the bar gray? Then the gate is closed. Move the threshold down.
- Are **all** channels silent on macOS? Allow the microphone for Terminal and
  start LiveRex again.

## A route makes no sound

- **Not connected**: one of the two devices is off or unplugged.
- **Waiting for music**: the phone is connected, but it does not play.
- No message: the sound arrives at the output. Look at the volume of the route, and at
  the mixer: does a channel listen to these USB channels?

## The page does not open

- Is LiveRex running? Look at its window.
- Is the address right? It begins with `http://`. On your own computer it ends with
  `:8790`, and a recorder of its own needs no number.
- Is the phone in the same network, and did you
  [set a password](open.md#use-a-phone-or-a-tablet)?

The recording does not depend on the page. If a project was active, it continues.

## A button does nothing

- **Stop**: hold it. If the lock is orange, hold the lock first.
- **Finish** says *Take active*: hold **Stop** first.
- **Resume** is gray: read the text below it. Connect the missing interface,
  finish the active project, or recover this one.
- **Export** is gray: the project needs **Recover**, or another export is
  running.
