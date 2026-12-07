"""Compare a moving frame with the converged still of the same camera
(both --debug 8): where is sky shown for ground (missing geometry), and
ground for sky (ghosts)? How far off is it overall, and is it as sharp?
usage: skydiff.py frame.png truth.png"""
import sys
import os; sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
from pngstat import read_png
w, h, a = read_png(sys.argv[1])
_, _, b = read_png(sys.argv[2])
def sky(buf, i):
    r, g, bl = buf[i], buf[i + 1], buf[i + 2]
    return bl - r > 35 and bl > g
miss = ghost = n = big = 0
l1 = 0
la = [0] * (w * h)
lb = [0] * (w * h)
for p in range(w * h):
    i = p * 4
    sa, sb = sky(a, i), sky(b, i)
    n += 1
    d = max(abs(a[i] - b[i]), abs(a[i + 1] - b[i + 1]), abs(a[i + 2] - b[i + 2]))
    # (a pale sky sits on the classifier's threshold: count only clear cases)
    if sa and not sb and d > 24: miss += 1
    if sb and not sa and d > 24: ghost += 1
    if d > 8: big += 1
    l1 += d
    la[p] = a[i] + 2 * a[i + 1] + a[i + 2]
    lb[p] = b[i] + 2 * b[i + 1] + b[i + 2]
# sharpness: total luminance difference between neighbours, frame over truth
ga = gb = 0
for y in range(0, h - 1, 2):
    row = y * w
    for x in range(0, w - 1):
        p = row + x
        ga += abs(la[p] - la[p + 1]) + abs(la[p] - la[p + w])
        gb += abs(lb[p] - lb[p + 1]) + abs(lb[p] - lb[p + w])
print(f"sky where there is ground {100 * miss / n:.3f}% | ground where there is sky {100 * ghost / n:.3f}% | beyond 8/255 {100 * big / n:.2f}% | mean error {l1 / n:.2f}/255 | sharpness {100 * ga / max(gb, 1):.1f}%")
