#!/usr/bin/env python3
"""Makes assets/sounds/arrival.wav, Homeflight's notification sound: two high clear notes a fifth apart
that ring over each other (mono, 16 bit, 44.1 kHz). Synthesised here, so no licence is needed.

Usage: python3 -I tools/sounds/make.py          writes the file
       python3 -I tools/sounds/make.py --check  fails unless the committed file is what this gives
"""

import math
import struct
import sys
import wave
from pathlib import Path

PATH = Path(__file__).resolve().parents[2] / "assets" / "sounds" / "arrival.wav"
RATE = 44100
PEAK = 0.5
LENGTH = 0.95
ATTACK = 0.008
# The partials as (ratio, level, how much faster than the note it decays).
PARTIALS = [(1, 1.0, 1.0), (2.76, 0.12, 3.0), (1.003, 0.5, 1.0)]
# Each note: start (s), frequency (Hz), decay (s), level.
NOTES = [(0.0, 880.0, 0.22, 0.7), (0.17, 1318.51, 0.26, 0.9)]


def render():
    total = int(LENGTH * RATE)
    out = [0.0] * total
    for start, frequency, decay, level in NOTES:
        first = int(start * RATE)
        phase = 0.0
        for i in range(total - first):
            t = i / RATE
            phase += 2 * math.pi * frequency / RATE
            rise = 0.5 - 0.5 * math.cos(math.pi * min(t / ATTACK, 1.0))
            value = sum(
                size * math.sin(ratio * phase) * math.exp(-t * faster / decay)
                for ratio, size, faster in PARTIALS
            )
            out[first + i] += level * rise * value
    # The last 60 ms fade to silence, so that it never ends in a click.
    fade = int(0.06 * RATE)
    for i in range(fade):
        out[total - 1 - i] *= i / fade
    top = max(map(abs, out))
    return [round(PEAK * v / top * 32767) for v in out]


def committed():
    with wave.open(str(PATH), "rb") as file:
        shape = (file.getnchannels(), file.getsampwidth(), file.getframerate())
        frames = file.readframes(file.getnframes())
    return shape, [sample for (sample,) in struct.iter_unpack("<h", frames)]


def main():
    samples = render()
    if sys.argv[1:] == ["--check"]:
        shape, found = committed()
        # One step of 16 bits: the maths library may round differently on another machine.
        if shape != (1, 2, RATE) or len(found) != len(samples):
            sys.exit(f"{PATH.name}: not the format or length make.py gives")
        if any(abs(a - b) > 1 for a, b in zip(found, samples)):
            sys.exit(f"{PATH.name}: not what make.py gives")
        return
    with wave.open(str(PATH), "wb") as file:
        file.setnchannels(1)
        file.setsampwidth(2)
        file.setframerate(RATE)
        file.writeframes(b"".join(struct.pack("<h", v) for v in samples))


main()
