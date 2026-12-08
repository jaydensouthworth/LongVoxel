#!/bin/sh
# usage: lod_lag.sh <label> <bench speed> [extra voxel args]
# What the streamer's lag costs on screen: the view a fast flight ends on,
# drawn to convergence with the tree frozen as the streamer had left it,
# against the same view once the streamer has caught up (both --debug 8).
# The speed actually flown is printed: the path advances per frame.
S=${LV_SCRATCH:-/tmp/longvoxel-measure}; mkdir -p "$S"; T=$(dirname "$0")
label=$1; v=$2; shift 2
LV_FROZEN=$S/lag_frozen.png ./target/release/voxel --frames 2600 --path bench:$v --settle --debug 8 "$@" --no-effects --out $S/lag_settled.png 2>&1 \
  | grep -E 'flight:|lod stream' | sed -E 's/^.*(voxel|stream)\] //; s/coarsest waiting block: //; s/, [0-9]+ out-of-space.*//' | cut -c1-150 | tr '\n' ' '
echo; echo -n "  $label bench:$v on screen, frozen vs settled: "
./target/release/voxel --diff $S/lag_frozen.png $S/lag_settled.png 8 2>&1 | grep -oE 'mean.*'
cp $S/lag_frozen.png $S/lag_frozen_${label}_$v.png; cp $S/lag_settled.png $S/lag_settled_${label}_$v.png
