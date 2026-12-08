#!/bin/sh
# usage: ray_stats.sh [case ...]   (vista ground flight walk strafe turn)
S=${LV_SCRATCH:-/tmp/longvoxel-measure}; mkdir -p "$S"; T=$(dirname "$0")
G="--view-pos 30128,0,30788 --agl 1.7 --yaw 200 --pitch 2"
run() { echo "== $1"; shift; ./target/release/voxel "$@" --debug 2 --no-effects --out $S/tmp.png 2>&1 | grep -E 'rays:|by how far|by the sched|frame\(s\)' | sed -E 's/^.*voxel\] //' | cut -c1-460; }
for c in "$@"; do case $c in
  vista) run 'vista rest' --frames 300;;
  ground) run 'ground rest' --frames 300 $G;;
  flight) run 'flight40' --frames 800 --path bench:40;;
  walk) run 'ground walk' --frames 400 $G --path forward:20 --no-stream;;
  strafe) run 'ground strafe' --frames 400 $G --path strafe:8 --no-stream;;
  turn) run 'turn3' --frames 200 --path turn:3;;
esac; done
