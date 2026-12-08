"""usage: without_tick.py <clock.txt> [more ...]
The slowest frame in a hundred with and without a once-a-second disturbance.

clock.txt: the viewer's LV_DUMP_CLOCK (each measured frame's start, seconds
since the epoch, and its length in ms).

Something that redraws once a second - a clock, a terminal's running
timer - costs the two or three frames that meet it a millisecond or two
each: half a percent of the frames at 400 a second, and most of the
slowest hundredth. This finds the fraction of the second at which the
slowest half-percent of frames cluster, and gives the slowest frame in a
hundred for all frames and for those more than 30 ms away from it. (If
the phase is not near 0, the disturbance is not a wall clock: on the
machine this was written on it was the timer of the tool call that ran
the benchmark.)"""
import collections, sys

for f in sys.argv[1:]:
    fr = [tuple(map(float, l.split())) for l in open(f) if l.strip()]
    n = len(fr)
    dts = sorted(d for _, d in fr)
    thr = dts[int(n * 0.995)]
    ph = collections.Counter(int((t % 1) * 50) for t, d in fr if d >= thr)
    (best, hits), = ph.most_common(1)
    best /= 50
    slow = sum(1 for _, d in fr if d >= thr)
    kept = sorted(d for t, d in fr if abs(((t % 1) - best + 0.5) % 1 - 0.5) > 0.03)
    m = len(kept)
    print(f"{f}: {n} frames, median {dts[n // 2]:.2f} ms; {hits} of the {slow} slowest fall at {best:.2f} of the second")
    print(f"    all frames:              1% low {1000 / dts[int(n * .99)]:.0f} fps ({dts[int(n * .99)]:.2f} ms)")
    print(f"    away from that moment:   1% low {1000 / kept[int(m * .99)]:.0f} fps ({kept[int(m * .99)]:.2f} ms), {100 * m / n:.0f}% of the frames")
