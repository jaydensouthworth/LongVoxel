#!/bin/sh
# usage: ridge_tests.sh <label> [extra voxel args] -- a view of a ridge line against the sky
S=${LV_SCRATCH:-/tmp/longvoxel-measure}; mkdir -p "$S"; T=$(dirname "$0")
label=$1; shift
BASE="--pos 26500,1627.568,29500 --yaw 150 --pitch 3"
for spec in "rise:60 120" "sweep:40 200" "strafe:40 160"; do
  set -- $spec "$@"; pth=$1; n=$2; shift 2
  ./target/release/voxel $BASE --frames $n --path $pth --no-stream --debug 8 "$@" --no-effects --out $S/rt_frame.png 2>&1 | grep -E 'path ends' | sed 's/.*path ends at //' > $S/rt_pose.txt
  ./target/release/voxel --pos 26500,1627.568,29500 $(sed 's/--pos/--view-pos/' $S/rt_pose.txt) --no-stream --frames 96 --debug 8 --no-cb --no-ts --no-effects --out $S/rt_truth.png >/dev/null 2>&1
  cp $S/rt_frame.png $S/rt_frame_$(echo $pth | tr ':' '_')_$label.png
  echo -n "  $label ridge $pth: "; python3 $T/skydiff.py $S/rt_frame.png $S/rt_truth.png
done
