"""usage: busy_frames.py <frames.txt> <cpu.json> [window ms]
Which other programs were busy when our frames ran long.

frames.txt: the viewer's LV_DUMP_CLOCK (a frame's start, seconds since the
epoch, and its length in ms). cpu.json: sample_cpu.py's output. A program
counts as busy for a frame if it used CPU in the window before the frame's
end - the same window for every frame, so that a long frame is no likelier
to be called busy than a short one."""
import json, bisect, sys
fr = [tuple(map(float, l.split())) for l in open(sys.argv[1]) if l.strip()]
d = json.load(open(sys.argv[2]))
W = float(sys.argv[3]) if len(sys.argv) > 3 else 5.0
rows = d['rows']; ts = [r[0] for r in rows]; names = d['names']

def cpu_at(k, t):
    j = bisect.bisect_left(ts, t)
    if j <= 0 or j >= len(ts):
        return None
    a, b = rows[j - 1], rows[j]
    return a[k] + (b[k] - a[k]) * (t - a[0]) / max(b[0] - a[0], 1e-9)

recs = []
for begin, dt in fr:
    v = []
    for k in range(1, len(names) + 1):
        a, b = cpu_at(k, begin - W / 1000.0), cpu_at(k, begin)
        v.append(None if a is None or b is None else (b - a) / 1e6)
    if all(x is not None for x in v):
        recs.append((dt, v))

def stats(dts):
    dts = sorted(dts)
    if len(dts) < 200:
        return None
    return 1000.0 / (sum(dts) / len(dts)), 1000.0 / dts[int(len(dts) * 0.99)], 100.0 * sum(1 for x in dts if x > 4.0) / len(dts)

def line(label, dts):
    s = stats(dts)
    share = 100.0 * len(dts) / max(len(recs), 1)
    if s is None:
        print("  %-34s %5.1f%% of frames (too few to say)" % (label + ':', share))
    else:
        print("  %-34s %5.1f%% of frames: %3.0f fps, 1%% low %3.0f, %5.2f%% over 4 ms" % ((label + ':', share) + s))

print("%d frames, window %.0f ms" % (len(recs), W))
line("all frames", [r[0] for r in recs])
for k, name in enumerate(names):
    # busier than it usually is: the compositor is never idle while we draw
    use = sorted(r[1][k] for r in recs)
    mid = max(use[len(use) // 2], 0.02)
    line("%s quiet" % name, [r[0] for r in recs if r[1][k] <= mid])
    line("%s busy" % name, [r[0] for r in recs if r[1][k] > mid])
