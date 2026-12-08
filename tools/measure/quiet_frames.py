"""usage: quiet_frames.py <times.txt> [more.txt ...]
What a frame costs the engine itself, apart from what the desktop takes.

times.txt: a run's LV_DUMP_TIMES (headless or the viewer): per frame, the
milliseconds of front (pyramid, schedule), trace, light, shade, resolve,
and the frame's total.

Other programs' GPU work - the compositor's above all - comes in slices of
0.3-0.5 ms that land in whichever pass is running, so a pass has two
times: its own, and its own plus a slice. For each pass this prints its
quiet time (the tenth percentile: a frame in ten is quicker), the share of
frames in which it took 0.2 ms more than that, and how much more on
average; then the sum of the quiet times, which is the engine's own frame,
beside the total's percentiles, which are what the desktop made of it."""
import sys

NAMES = ['front', 'trace', 'light', 'shade', 'resolve']
for f in sys.argv[1:]:
    a = [list(map(float, l.split())) for l in open(f) if l.strip()][30:]
    n = len(a)
    quiet = [sorted(r[c] for r in a)[n // 10] for c in range(5)]
    tot = sorted(r[5] for r in a)
    print(f"{f}: {n} frames; the passes' quiet times sum to {sum(quiet):.2f} ms; "
          f"total p10 {tot[n // 10]:.2f} p50 {tot[n // 2]:.2f} p90 {tot[int(n * .9)]:.2f} p99 {tot[int(n * .99)]:.2f}")
    for c in range(5):
        more = [r[c] - quiet[c] for r in a if r[c] > quiet[c] + 0.2]
        print(f"    {NAMES[c]:8s} {quiet[c]:.2f} ms; in {100 * len(more) / n:3.0f}% of frames "
              f"+{(sum(more) / len(more) if more else 0):.2f}")
