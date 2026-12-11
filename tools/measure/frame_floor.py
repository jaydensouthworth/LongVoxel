#!/usr/bin/env python3
"""Check the wall-clock 1% low of each measured viewer flight."""

import argparse
import csv
import math
from pathlib import Path


def frame_times(path):
    times = []
    with path.open(newline="") as clock:
        latency = clock.readline().startswith("draw,clock,interval_ms,")
        clock.seek(0)
        rows = csv.reader(clock, strict=True) if latency else (line.split() for line in clock)
        if latency:
            columns = len(next(rows))
        for number, fields in enumerate(rows, 2 if latency else 1):
            if latency:
                if len(fields) != columns:
                    raise ValueError(f"{path}:{number}: incomplete latency sample")
                fields = fields[1:3]
            if len(fields) != 2:
                raise ValueError(f"{path}:{number}: expected a timestamp and a frame interval in ms")
            try:
                timestamp, interval = map(float, fields)
            except ValueError as error:
                raise ValueError(f"{path}:{number}: invalid frame sample") from error
            if not math.isfinite(timestamp) or not math.isfinite(interval) or interval <= 0:
                raise ValueError(f"{path}:{number}: invalid frame sample")
            times.append(interval)
    if not times:
        raise ValueError(f"{path}: empty clock capture")
    return sorted(times)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--fps", type=float, default=250, help="minimum 1%% low in each run (default: 250)")
    parser.add_argument("clock", nargs="+", type=Path, help="LV_DUMP_CLOCK or LV_DUMP_LATENCY from a timed viewer run")
    args = parser.parse_args()
    if not math.isfinite(args.fps) or args.fps <= 0:
        parser.error("--fps must be a finite positive number")
    passed = True
    for path in args.clock:
        try:
            times = frame_times(path)
        except (OSError, ValueError, csv.Error) as error:
            parser.exit(2, f"{error}\n")
        # Same percentile index as the viewer. Keep every measured interval.
        p99_ms = times[len(times) * 99 // 100]
        meets = p99_ms <= 1000 / args.fps
        passed &= meets
        verdict = "PASS" if meets else "MISS"
        print(f"{verdict} {path}: {len(times)} frames, p99 {p99_ms:.4f} ms, 1% low {1000 / p99_ms:.2f} fps")
    return 0 if passed else 1


if __name__ == "__main__":
    raise SystemExit(main())
