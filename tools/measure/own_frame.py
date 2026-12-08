#!/usr/bin/env python3
"""usage: own_frame.py <LV_DUMP_TIMES file> <LV_DUMP_TIMES file> [...]

What the engine's own frame takes, apart from what else uses the GPU:
two or more runs of exactly the same frames (a headless --path with
--no-stream: the streamer's timing differs from run to run), and of each
frame the quickest of them. A frame slow in one run and not in another
was not slow for anything the engine did.

  for r in 1 2; do LV_DUMP_TIMES=/tmp/r$r.txt ./target/release/voxel \\
      --path bench:40@300 --frames 3000 --no-stream; done
  python3 tools/measure/own_frame.py /tmp/r1.txt /tmp/r2.txt
"""
import sys

runs = [[[float(x) for x in l.split()] for l in open(f) if l.strip()] for f in sys.argv[1:]]
if len(runs) < 2:
    sys.exit(__doc__)
n = min(len(r) for r in runs)
skip = n // 10  # the first tenth: history filling
def q(c, p):
    c = sorted(c)
    return c[min(int(len(c) * p), len(c) - 1)]
slow = []
for f, r in zip(sys.argv[1:], runs):
    t = [v[-1] for v in r[skip:n]]
    med = q(t, 0.5)
    slow.append({i for i, x in enumerate(t) if x > med + 0.45})
    print(f"{f}: median {med:.2f} ms, slowest 1% {q(t, 0.99):.2f} ms; {len(slow[-1]) * 100 / len(t):.1f}% of frames 0.45 ms over the median")
both = set.intersection(*slow)
print(f"slow in every run: {len(both)} frame(s) of {max(len(s) for s in slow)}")
best = [min(r[i][-1] for r in runs) for i in range(skip, n)]
print(f"the quickest run of each frame: median {q(best, 0.5):.2f} ms, slowest 1% {q(best, 0.99):.2f} ms = {1e3 / q(best, 0.99):.0f} fps")
