"""usage: sample_cpu.py <seconds> <out.json> <label>:<pid>,<pid>... ...
CPU time of each group of processes (all their threads), sampled several
thousand times a second: /proc/<pid>/task/*/schedstat."""
import sys, time, os, json
dur, out = float(sys.argv[1]), sys.argv[2]
names, files = [], []
for group in sys.argv[3:]:
    label, _, pids = group.partition(':')
    fs = []
    for p in filter(None, pids.split(',')):
        # (a process may have gone since it was looked up)
        try:
            tasks = os.listdir(f'/proc/{p}/task')
        except OSError:
            continue
        for t in tasks:
            try:
                fs.append(open(f'/proc/{p}/task/{t}/schedstat'))
            except OSError:
                pass
    if fs:
        names.append(label)
        files.append(fs)
end = time.time() + dur
rows = []
while time.time() < end:
    r = [time.time()]
    for fs in files:
        tot = 0
        for f in fs:
            try:
                f.seek(0)
                tot += int(f.read().split()[0])
            except (OSError, ValueError, IndexError):
                pass
        r.append(tot)
    rows.append(r)
json.dump({'names': names, 'rows': rows}, open(out, 'w'))
