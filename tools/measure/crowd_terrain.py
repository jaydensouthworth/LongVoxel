#!/usr/bin/env python3
"""Verify forest grass detail at eye level and distant terrain behind moving units.

Run from the project root after building voxel in release mode. The first
pass may have to generate three terrain caches. Captures are unscaled.
    python3 tools/measure/crowd_terrain.py /tmp/forest-test
    python3 tools/measure/crowd_terrain.py /tmp/forest-double --double
Use --check-only to remeasure the saved depth buffers.
"""
import argparse
import array
from collections import Counter
from math import cos, isfinite, radians, sin, sqrt, tan
from pathlib import Path
import subprocess
import sys

W, H = 2560, 1440
EYE = "28892,1177.45,30752"
VIEW = ["--yaw", "-11", "--pitch", "-5"]
SHOTS = {
    "stale": ["--scene", "switchback", "--no-stream", "--view-pos", EYE, *VIEW],
    "full": ["--scene", "switchback", "--no-stream", "--pos", EYE, *VIEW],
    "settled": ["--scene", "switchback", "--settle-first", "--view-pos", EYE, *VIEW],
    "field": ["--scene", "ridgeline"],
    "field64": ["--scene", "ridgeline64"],
}


def capture(binary, directory, name):
    time = "10.125" if name == "field64" else "0.55"
    args = [str(binary), "--full-start", "--no-cb", "--frames", "40",
            "--width", str(W), "--height", str(H), "--animation-time", time,
            "--depth-out", str(directory / f"{name}.f32"),
            "--out", str(directory / f"{name}.png"), *SHOTS[name]]
    log = directory / f"{name}.log"
    print(f"Capturing {name} ({log})", flush=True)
    with log.open("w") as output:
        subprocess.run(args, check=True, stdout=output, stderr=subprocess.STDOUT)


def load_depth(path):
    data = array.array("f", path.read_bytes())
    if sys.byteorder == "big":
        data.byteswap()
    if len(data) != W * H:
        raise ValueError(f"{path}: expected {W}x{H} little-endian float depths")
    return data


def planes(depth):
    """Reconstruct ground Y for nearby hits below the walkers.

    The frame is fully traced. Frame 39 uses offset 7 in frameJitter()
    from frame.glsl. Settlement adds multiples of 3000 frames. Accept a
    top face only when its height agrees with a voxel plane to 0.125 mm.
    Vertical sides can coincide by chance, so require broad support.
    """
    scale = 2 * tan(radians(30)) / H
    a, b = sin(radians(-5)), cos(radians(-5))
    dx, dy = (0.0625 - .5) * .7, (.889 - .5) * .7
    counts = Counter()
    for y in range(H * 7 // 10, H, 4):
        ny = (H / 2 - y - .5 - dy) * scale
        for x in range(0, W, 4):
            t = depth[x + y * W]
            if not 0 < t <= 9:
                continue
            nx = (x + .5 + dx - W / 2) * scale
            height = (1177.45 + t * (a + ny * b) / sqrt(1 + nx * nx + ny * ny)) * 16
            if abs(height - round(height)) < .002:
                counts[round(height)] += 1
    return counts


def verify(directory, shots):
    for name in shots:
        total = 65536 if name == "field64" else 32768
        log = (directory / f"{name}.log").read_text()
        if f"{total} ECS units" not in log or f"{total} grounded" not in log:
            raise ValueError(f"{name}: scene missing walkers")
        depth = load_depth(directory / f"{name}.f32")
        if name in ("field", "field64"):
            distances = [m for m in depth if isfinite(m) and m >= 50_000]
            print(f"{name}: {total:,} walkers, {len(distances):,} terrain hits >=50 km, "
                  f"furthest {max(distances, default=0)/1000:.1f} km")
            if len(distances) < 1000 or f"submitted {total}..{total}" not in log:
                raise ValueError(f"expected distant terrain with all {total:,} walkers submitted")
            continue
        if name == "settled" and "0 pending, 0 out-of-space" not in log:
            raise ValueError("terrain refinement did not complete")
        hist = planes(depth)
        bins = [sum(v for k, v in hist.items() if k % 4 == r) for r in range(4)]
        print(f"{name}: {sum(bins):,} plane samples, 6.25 cm height bins mod 4 {bins}")
        if sum(bins) < 10000:
            raise ValueError("too few ground plane hits, check camera and jitter phase")
        if name == "stale":
            if bins[0] < .98 * sum(bins):
                raise ValueError("expected frozen overflight terrain at 25 cm spacing")
        elif min(bins) < .1 * sum(bins) or not any(
                all(hist[k + i] >= 100 for i in range(4)) for k in hist):
            raise ValueError(f"{name}: lost fine grass detail")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("directory", type=Path)
    parser.add_argument("--binary", type=Path, default=Path("target/release/voxel"))
    parser.add_argument("--check-only", action="store_true")
    parser.add_argument("--double", action="store_true",
                        help="only check the 65,536 walker Ridgeline view")
    args = parser.parse_args()
    shots = [name for name in SHOTS if (name == "field64") == args.double]
    if not args.check_only:
        args.directory.mkdir(parents=True, exist_ok=False)
        for shot in shots:
            capture(args.binary, args.directory, shot)
    verify(args.directory, shots)
