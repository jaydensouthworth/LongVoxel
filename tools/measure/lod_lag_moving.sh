#!/bin/sh
# usage: lod_lag_moving.sh <label> <bench speed> [extra voxel args]
# What the streamer's lag costs in the moving picture: the last frame of a
# fast flight as it is, against the last frame of the same flight - the
# same steps of the camera, frame for frame - with a pause before each of
# its last 400 frames, so that the tree is never behind (both --debug 8).
# (lod_lag.sh compares stills drawn to convergence where the flight ends;
# this compares what is on screen while flying.)
S=${LV_SCRATCH:-/tmp/longvoxel-measure}; mkdir -p "$S"; T=$(dirname "$0")
label=$1; v=$2; shift 2
./target/release/voxel --frames 2600 --path bench:$v --debug 8 "$@" --no-effects --out $S/mov_fast.png 2>&1 \
  | grep -E 'flight:' | sed -E 's/^.*(voxel|stream)\] //; s/coarsest waiting block: //' | cut -c1-110 | tr '\n' ' '
LV_SLOW_LAST=400:40 ./target/release/voxel --frames 2600 --path bench:$v --debug 8 "$@" --no-effects --out $S/mov_ref.png >/dev/null 2>&1
echo; echo -n "  $label bench:$v, the moving frame against the same with no lag: "
./target/release/voxel --diff $S/mov_fast.png $S/mov_ref.png 8 2>&1 | grep -oE 'mean.*'
cp $S/mov_fast.png $S/mov_fast_${label}_$v.png; cp $S/mov_ref.png $S/mov_ref_${label}_$v.png
