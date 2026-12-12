"""Synthesize the two original boot contacts used by the footsteps scene."""
from math import exp, sin, tau
from pathlib import Path
from random import Random
from struct import pack
from wave import open as wave_open

RATE = 48000


def boot(side, seed, tone):
    rng = Random(seed)
    data = bytearray()
    low = mid = 0.0
    # A low heel impact, a softer toe tap and a short scuff.
    for i in range(RATE // 5):
        t = i / RATE
        grit = rng.uniform(-1.0, 1.0)
        low += (grit - low) * 0.045
        mid += (grit - mid) * 0.42
        body = sin(tau * (tone * t + (1 - exp(-65 * t)) * 1.9))
        heel = (1.0 - exp(-2200 * t)) * exp(-37 * t)
        toe = max(t - 0.039, 0)
        tap = (1.0 - exp(-1100 * toe)) * exp(-44 * toe)
        brush = 0.9 * sin(tau * 78 * t) ** 4 + 0.4
        y = heel * (0.42 * body + 0.64 * low + 0.14 * mid)
        y += tap * (0.23 * sin(tau * tone * 1.6 * toe) + 0.47 * low)
        y += (heel + tap) * brush * (0.055 * grit + 0.08 * mid)
        data += pack("<h", round(29000 * y * min(1, (0.2 - t) * 100)))
    with wave_open(str(Path(__file__).with_name(side + ".wav")), "wb") as wav:
        wav.setparams((1, 2, RATE, 0, "NONE", ""))
        wav.writeframes(data)


if __name__ == "__main__":
    boot("left", 1397, 86)
    boot("right", 4193, 78)
