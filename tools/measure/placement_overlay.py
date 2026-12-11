#!/usr/bin/env python3
"""Profile cached startup on the actual yard with two sizes of authored list."""
import argparse
import csv
import math
import os
from pathlib import Path
import shutil
import statistics
import subprocess


def generated_yard(original, rows):
    places = []
    for i in range(rows):
        x = 16.0 + (i * 1301 % 3967) / 4.0
        z = 16.0 + (i * 307 % 3943) / 4.0
        places.append(
            f'(id: "scattered.{i}", parts: {{ "Placed": (layer: "props", model: "yard:post"), '
            f'"Transform": (at: ({x}, 32.0, {z})) }}),'
        )
    return original.replace("entities: [", "entities: [\n" + "\n".join(places), 1)


def frame_stats(frames):
    def p99(key):
        values = sorted(float(frame[key]) for frame in frames)
        return values[math.ceil(0.99 * len(values)) - 1]

    avg = statistics.mean(float(f["wall_ms"]) for f in frames)
    return f"{len(frames)} frames, wall mean {avg:.2f} ms, wall p99 {p99('wall_ms'):.2f} ms, GPU p99 {p99('total'):.2f} ms"


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--binary", type=Path, default=Path("target/release/voxel"))
    parser.add_argument("--rows", type=int, nargs="+", default=[1000, 100000])
    parser.add_argument("--frames", type=int, help="override the sampling duration for each scene")
    args = parser.parse_args()
    root = Path(__file__).resolve().parents[2]
    scratch = Path(os.environ.get("LV_SCRATCH", "/tmp/longvoxel-measure")) / "placement_overlay"
    scratch.mkdir(parents=True, exist_ok=True)
    shutil.copyfile(root / "project.ron", scratch / "project.ron")
    src = root / "assets/scenes/yard"
    dest = scratch / "assets/scenes/yard"
    dest.mkdir(parents=True, exist_ok=True)
    shutil.copytree(src / "built.edits", dest / "built.edits", dirs_exist_ok=True)
    original = (src / "yard.scene.ron").read_text()
    file = dest / "yard.scene.ron"
    binary = args.binary.resolve()

    # Both series reopen the same procedural cache. Render once first so
    # compiling the yard and filling an empty cache are outside the samples.
    file.write_text(original)
    common = [str(binary), "--scene", str(file.resolve()), "--path", "strafe:0",
              "--quarter", "--full-start", "--no-sim"]
    with (scratch / "warmup.log").open("w") as output:
        subprocess.run(common + ["--frames", "2", "--out", str(scratch / "warmup.png")],
                       stdout=output, stderr=subprocess.STDOUT, check=True)

    for rows in args.rows:
        count = args.frames if args.frames is not None else (24000 if rows >= 100000 else 6000)
        file.write_text(generated_yard(original, rows))
        results = scratch / f"{rows}.csv"
        log = scratch / f"{rows}.log"
        with log.open("w") as output:
            subprocess.run(
                common + ["--frames", str(count), "--out", str(scratch / f"{rows}.png")],
                env=dict(os.environ, LV_FRAME_TIMES=str(results)),
                stdout=output, stderr=subprocess.STDOUT, check=True,
            )
        with results.open() as csv_file:
            frames = list(csv.DictReader(csv_file))
        if len(frames) != count:
            raise RuntimeError(f"expected {count} frame times in {results}, got {len(frames)}")
        last = int(frames[-1]["rebuilt"])
        settled = next((i for i, f in enumerate(frames) if int(f["rebuilt"]) == last and f["settled"] == "true"), None)
        if settled is None or last == 0:
            raise RuntimeError(f"{rows} placements still streaming or no rebuild recorded; see {log}")
        print(f"{rows} placements, {last} rebuilt regions, settled at frame {settled}")
        print(f"  first frame with pipelines {frames[0]['wall_ms']} ms wall, {frames[0]['total']} ms GPU")
        if settled >= 1:
            print(f"  through final upload after first frame: {frame_stats(frames[1:settled + 1])}")
        if settled + 1 < len(frames):
            print(f"  after settling: {frame_stats(frames[settled + 1:])}")


if __name__ == "__main__":
    main()
