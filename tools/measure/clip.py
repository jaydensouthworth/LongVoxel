#!/usr/bin/env python3
"""Encode an LV_DUMP_FRAMES recording from the game's own frame timestamps."""
import argparse
from bisect import bisect_right
from pathlib import Path
import re
import subprocess

FRAME = re.compile(r"(\d+)-(\d+)-(\d+)x(\d+)\.rgba")


def read_frames(folder):
    frames, timestamps = [], []
    size = None
    for path in sorted(folder.glob("*.rgba")):
        match = FRAME.fullmatch(path.name)
        if not match:
            continue
        _, us, w, h = map(int, match.groups())
        if size and size != (w, h):
            raise ValueError(f"Window resized at {path.name}. Encode each extent separately.")
        if timestamps and timestamps[-1] >= us:
            raise ValueError(f"Overlapping sessions at {path.name}. Use one directory per take.")
        if path.stat().st_size != w * h * 4:
            raise ValueError(f"Short frame at {path.name}. Wait for the capture to finish.")
        size = w, h
        frames.append(path)
        timestamps.append(us)
    if len(frames) < 2:
        raise ValueError("Expected at least two .rgba frames")
    return frames, timestamps, size


def samples(times, fps):
    # Only whole, already-rendered frames. No interpolation across edges.
    # A slow source will hold the most recent frame until its successor.
    count = ((times[-1] - times[0]) * fps + 999999) // 1000000
    for tick in range(count + 1):
        yield bisect_right(times, times[0] + tick * 1000000 // fps) - 1


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("directory", type=Path)
    parser.add_argument("output", type=Path)
    parser.add_argument("--fps", type=int, default=60)
    parser.add_argument("--all-frames", action="store_true",
                        help="show every source frame exactly once, at a constant frame rate")
    args = parser.parse_args()
    if args.fps <= 0:
        parser.error("--fps must be positive")
    frames, times, (w, h) = read_frames(args.directory)
    seq = range(len(times)) if args.all_frames else samples(times, args.fps)
    command = [
        "ffmpeg", "-nostdin", "-loglevel", "error", "-n",
        "-f", "rawvideo", "-framerate", str(args.fps), "-pix_fmt", "rgba",
        "-video_size", f"{w}x{h}", "-i", "-", "-an", "-vf", "pad=ceil(iw/2)*2:ceil(ih/2)*2",
        "-c:v", "libx264", "-pix_fmt", "yuv420p", "-preset", "veryfast",
        "-crf", "13", "-movflags", "+faststart", str(args.output),
    ]
    with subprocess.Popen(command, stdin=subprocess.PIPE) as process:
        for i in seq:
            process.stdin.write(frames[i].read_bytes())
        process.stdin.close()
        if process.wait():
            raise SystemExit("Video encoding failed")
    print(f"{len(frames)} source frames over {(times[-1] - times[0]) / 1e6:.3f} s")


if __name__ == "__main__":
    main()
