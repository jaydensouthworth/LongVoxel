#!/usr/bin/env python3
"""usage: own_frame.py <LV_DUMP_TIMES file> <LV_DUMP_TIMES file> [...]

Compare GPU totals for matching frames from fixed headless runs.
The quickest observed time for each frame is an optimistic estimate.
Use frame_floor.py on the wall clock for the actual 1% low.

  for r in 1 2; do LV_DUMP_TIMES=/tmp/r$r.txt ./target/release/voxel \\
      --path bench:40@300 --frames 3000 --no-stream; done
  python3 tools/measure/own_frame.py /tmp/r1.txt /tmp/r2.txt
"""
import sys

import math


def gpu_totals(path):
    times = []
    with open(path) as capture:
        for line, data in enumerate(capture, 1):
            fields = data.split()
            # Both the original six columns and the extended dumps put
            # the GPU total before the optional trace breakdown and sheet.
            if len(fields) < 6:
                sys.exit(f"{path}:{line}: expected LV_DUMP_TIMES columns")
            try:
                total = float(fields[5])
            except ValueError:
                sys.exit(f"{path}:{line}: invalid GPU total")
            if not math.isfinite(total) or total <= 0:
                sys.exit(f"{path}:{line}: invalid GPU total")
            times.append(total)
    if not times:
        sys.exit(f"{path}: no frame samples")
    return times


runs = [gpu_totals(path) for path in sys.argv[1:]]
if len(runs) < 2:
    sys.exit(__doc__)
n = len(runs[0])
if any(len(run) != n for run in runs):
    sys.exit("Frame counts differ. Compare runs with the same camera path and frame count.")
skip = n // 10  # the first tenth: history filling
def q(c, p):
    c = sorted(c)
    return c[min(int(len(c) * p), len(c) - 1)]
slow = []
for f, r in zip(sys.argv[1:], runs):
    t = r[skip:n]
    med = q(t, 0.5)
    slow.append({i for i, x in enumerate(t) if x > med + 0.45})
    print(f"{f}: median {med:.2f} ms, slowest 1% {q(t, 0.99):.2f} ms; {len(slow[-1]) * 100 / len(t):.1f}% of frames 0.45 ms over the median")
both = set.intersection(*slow)
print(f"slow in every run: {len(both)} frame(s) of {max(len(s) for s in slow)}")
best = [min(r[i] for r in runs) for i in range(skip, n)]
print(f"the quickest run of each frame: median {q(best, 0.5):.2f} ms, slowest 1% {q(best, 0.99):.2f} ms = {1e3 / q(best, 0.99):.0f} fps")
