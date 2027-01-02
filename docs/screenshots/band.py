"""Plays an endless pretend band into the pretend interfaces, with MIDI."""

import subprocess
import threading
import time

import numpy as np
import rtmidi

RATE = 48000
BEAT = RATE // 2  # 120 BPM
BAR = 4 * BEAT
LOOP = 4 * BAR
rng = np.random.default_rng(1)


def hits(positions, seconds, tone, noise, level):
    """A drum: a decaying tone and a decaying noise at each position."""
    out = np.zeros(LOOP)
    n = int(RATE * seconds)
    t = np.arange(n) / RATE
    shape = np.exp(-t * 5 / seconds)
    for at in positions:
        body = (1 - noise) * np.sin(2 * np.pi * tone * t) + noise * rng.uniform(-1, 1, n)
        end = min(LOOP, at + n)
        out[at:end] += (level * shape * body)[: end - at]
    return out


def line(notes, length, level, wobble=0.0):
    """An instrument that plays one note after another."""
    out = np.zeros(LOOP)
    step = LOOP // len(notes)
    t = np.arange(step) / RATE
    for i, hz in enumerate(notes):
        if hz:
            tone = sum(np.sin(2 * np.pi * hz * k * t) / k for k in (1, 2, 3))
            out[i * step : (i + 1) * step] = (
                level * tone * np.exp(-t * length) * (1 + wobble * np.sin(2 * np.pi * 5 * t))
            )
    return out


beats = range(0, LOOP, BEAT)
kick = hits([b for i, b in enumerate(beats) if i % 2 == 0], 0.25, 55, 0.1, 0.7)
snare = hits([b for i, b in enumerate(beats) if i % 2 == 1], 0.2, 190, 0.6, 0.55)
hat = hits(range(0, LOOP, BEAT // 2), 0.06, 8000, 0.95, 0.2)
toms = hits([LOOP - BEAT, LOOP - BEAT // 2], 0.35, 110, 0.15, 0.5)
bass = line([55, 55, 65, 65, 73, 73, 49, 49] * 2, 1.5, 0.3)
guitar = line([220, 262, 330, 262] * 4, 2.0, 0.18)
lead = line([440, 0, 392, 349, 330, 0, 294, 330], 1.0, 0.2, 0.2)
keys = line([262, 330, 349, 294], 0.6, 0.12)
vocal = line([330, 349, 392, 0, 440, 392, 349, 0], 0.5, 0.25, 0.3)
back = np.roll(vocal, BAR) * 0.5
room = 0.25 * (kick + snare + hat + toms) + 0.1 * (bass + guitar)

XR18 = [
    kick,
    snare,
    hat,
    toms,
    toms * 0.8,
    room + hat,
    room + hat * 0.8,
    bass,
    guitar,
    lead,
    keys,
    keys * 0.9,
    vocal,
    back,
    back * 0.8,
    line([196, 247, 294, 247] * 2, 1.2, 0.15),
    0 * kick,
    0 * kick,
]
R16 = [room, room * 0.9, back * 0.7, vocal * 0.2, bass * 0.4, guitar * 0.5, 0 * kick, 0 * kick]


def play(node, name, tracks):
    """A player that pretends to be an input."""
    data = np.stack([t + rng.normal(0, 0.0004, LOOP) for t in tracks], axis=1)
    block = (np.clip(data, -1, 1) * 32767).astype("<i2").tobytes()
    ports = ",".join(f"AUX{i}" for i in range(len(tracks))) if len(tracks) > 2 else "FL,FR"
    about = f'{{ node.name = "{node}" node.description = "{name}" media.class = Audio/Source audio.channels = {len(tracks)} }}'
    pipe = subprocess.Popen(
        ["pw-cat", "--playback", "--raw", "--target", "0", "--rate", str(RATE), "--format", "s16"]
        + ["--channels", str(len(tracks)), "--channel-map", ports, "--properties", about, "-"],
        stdin=subprocess.PIPE,
    )
    try:
        while True:
            pipe.stdin.write(block)
    except BrokenPipeError:
        pass


def midi():
    ports = []
    for name in ("Keyboard", "Drum pads"):
        port = rtmidi.MidiOut(name=name)
        port.open_virtual_port("MIDI 1")
        ports.append(port)
    keyboard, pads = ports
    synthesizer = rtmidi.MidiIn(name="Synthesizer")
    synthesizer.open_virtual_port("MIDI 1")
    chords = [(60, 64, 67), (64, 67, 71), (65, 69, 72), (62, 65, 69)]
    beat = 0
    while True:
        for channel, note in ((0, chords[beat // 4 % 4][beat % 3]), (1, 48)):
            keyboard.send_message([0x90 | channel, note, 90])
        pads.send_message([0x99, 36 if beat % 2 == 0 else 38, 110])
        time.sleep(0.12)
        for channel, note in ((0, chords[beat // 4 % 4][beat % 3]), (1, 48)):
            keyboard.send_message([0x80 | channel, note, 0])
        pads.send_message([0x89, 36 if beat % 2 == 0 else 38, 0])
        time.sleep(0.13)
        beat += 1


song = [vocal + bass, guitar + bass]
for args in (
    (play, ("xr18", "XR18", XR18)),
    (play, ("r16", "Zoom R16", R16)),
    (play, ("airplay", "AirPlay", song)),
    (play, ("bluez_input.A0_00_00_00_00_01.1", "Anna's phone", song)),
    (midi, ()),
):
    threading.Thread(target=args[0], args=args[1], daemon=True).start()
print("playing", flush=True)
threading.Event().wait()
