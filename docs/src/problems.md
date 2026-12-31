# Solve a problem

First look at the state at the top of the screen. If it is orange, tap it. It
opens a short report: which devices are active and what happened.

![The system status](images/status.png)

## The recording stopped

The orange text gives the reason.

![A project that did not finish](images/incomplete.png)

**During a show, record first and repair later:**

1. Check the cable and the power of the interface.
2. Press **New project**. You are recording again, in a new project.

The old project is safe. After the show, open it. It is marked **Incomplete**.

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

## Dropouts

A dropout is a place where sound was lost. LiveRex fills it with silence, so that
everything after it stays in time.

During the recording, tap the state at the top. The report lists each dropout as
it happens.

![Dropouts in the system status](images/status-dropout.png)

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

## My interface is not in the list

- Is it on, and is the cable in? Open **Settings** again to repeat the search.
- Is another program using it? Close music programs and video calls.
- Can the system see it? Check its sound settings.
- On macOS and Windows, check the permission for the microphone.

## A channel is silent

- Does the meter on the mixer move? If not, the problem is before LiveRex.
- Is the bar gray? Then the gate is closed. Move the threshold down.
- Are **all** channels silent on macOS? Allow the microphone for Terminal and
  start LiveRex again.

## The page does not open

- Is LiveRex running? Look at its window.
- Is the address right, with `http://` and `:8790` at the end?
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
