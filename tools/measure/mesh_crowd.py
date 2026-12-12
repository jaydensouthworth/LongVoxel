#!/usr/bin/env python3
"""Generate a private project and measure posed triangle shadows and reflections.

    python3 tools/measure/mesh_crowd.py /tmp/courier-perf --counts 1 64 256
    LV_NO_MESH_RT=1 python3 tools/measure/mesh_crowd.py /tmp/courier-software

Each run retains scene files, screenshots, logs and the original per-pass
timings. These are offscreen GPU measurements. Use the fullscreen flight
and frame_floor.py to check the frame budget seen by a player.
"""
import argparse
from math import isfinite
import os
from pathlib import Path
import shutil
import statistics
import subprocess

ROOT = Path(__file__).resolve().parents[2]
SCENE = """(
    format: 1, name: "courier", role: Scene,
    defs: {
        "world": {"main": (voxel_m: 0.0625, depth: 5, block: 16, place_seed: 1)},
        "material": {
            @pool
            "floor": (id: 1, look: Hard(albedo: (0.18, 0.23, 0.21))),
        },
        "layer": {"floor": (is: Generator(kind: "core:flat", with: (top_m: 8.0, surface: "@surface")))},
        "mesh": {"fox": (file: "courier.glb")},
    },
    entities: [
        @lamp
        (id: "sun", parts: {"Sun": (azimuth_deg: 340.0, elevation_deg: 39.0)}),
        (id: "view", parts: {"Spawn": (), "View": (fov_deg: 54.0),
            "Transform": (at: (42.0, 11.0, 32.0), rot: YawPitch(180.0, @pitch))}),
        @actors
    ],
)
"""
LAMP = """(id:"torch", parts:{"Transform":(at:(34.,12.,32.)),
            "Light":(color:(1.,0.3,0.1),intensity:140.,radius_m:14.)}),"""
POOL = '"pool":(id:2,look:Clear(scatter:(0.02,0.08,0.12),absorb:(1.,0.2,0.15),f0:0.3)),'


def scene(count, mode):
    rows = []
    width = min(16, count)
    for i in range(count):
        row, column = divmod(i, width)
        x = 32.0 - row * 1.65
        z = 32 + (column - (width - 1) * 0.5) * 1.2 + (row % 2) * 0.5
        phase = (19 * i % 120) / 100
        rows.append(
            '(id:"c%d", parts:{"Transform":(at:(%.3f,8.,%.3f)), '
            '"MeshActor":(mesh:"fox",clip:"stride",phase_s:%.3f)}),' % (i, x, z, phase)
        )
    water = mode in ("water", "both")
    return (SCENE.replace("@pool", POOL if water or mode == "unused" else "")
            .replace("@surface", "pool" if water else "floor")
            .replace("@pitch", "-14.0" if water else "-5.0")
            .replace("@lamp", LAMP if mode in ("lamp", "both") else "")
            .replace("@actors", "\n        ".join(rows)))


def run(args, count, mode):
    folder = args.folder.resolve()
    name = f"{mode}-{count}"
    layer = folder / f"{name}.scene.ron"
    layer.write_text(scene(count, mode))
    times = folder / f"{name}.passes"
    command = [str(args.binary.resolve()), "--scene", str(layer), "--no-sim",
               "--full-start", "--width", "2560", "--height", "1440",
               "--" + args.rate, "--frames", str(args.frames),
               "--out", str(folder / f"{name}.png")]
    with (folder / f"{name}.log").open("w") as log:
        subprocess.run(command, cwd=folder, check=True, stdout=log, stderr=subprocess.STDOUT,
                       env=dict(os.environ, LV_DUMP_TIMES=str(times)))
    data = [list(map(float, row.split())) for row in times.read_text().splitlines()]
    if len(data) != args.frames or any(len(row) < 6 or not all(map(isfinite, row)) for row in data):
        raise ValueError(f"incomplete timestamp capture in {times}")
    measured = data[32:]
    total = sorted(row[5] for row in measured)
    print(f"{name:15} {statistics.median(total):8.3f} {total[int(len(total)*.99)]:8.3f}"
          f" {statistics.median(row[3] for row in measured):8.3f}", flush=True)


def main():
    cli = argparse.ArgumentParser(description=__doc__)
    cli.add_argument("folder", type=Path, help="new folder for this run")
    cli.add_argument("--binary", type=Path, default=ROOT / "target/release/voxel")
    cli.add_argument("--frames", type=int, default=384)
    cli.add_argument("--rate", choices=["eighth", "quarter", "no-cb", "sixteenth"], default="eighth")
    cli.add_argument("--counts", nargs="+", type=int, default=[1, 64, 256])
    cli.add_argument("--modes", nargs="+", choices=["dry", "unused", "lamp", "water", "both"],
                     default=["dry", "lamp", "water", "both"])
    args = cli.parse_args()
    if args.frames < 132 or min(args.counts) < 1:
        cli.error("use at least 132 frames (32 warmup and 100 measured) and positive counts")
    args.folder.mkdir(parents=True)
    shutil.copyfile(ROOT / "project.ron", args.folder / "project.ron")
    shutil.copyfile(ROOT / "assets/scenes/courier/courier.glb", args.folder / "courier.glb")
    print(f"GPU milliseconds at 2560x1440 --{args.rate}, {args.frames - 32} measured frames")
    print("scene             median      p99    shade")
    for mode in args.modes:
        for count in args.counts:
            run(args, count, mode)


if __name__ == "__main__":
    main()
