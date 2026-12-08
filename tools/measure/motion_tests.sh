#!/bin/sh
# usage: motion_tests.sh <label> [extra voxel args]  -- run from the repo, inside nix develop
S=${LV_SCRATCH:-/tmp/longvoxel-measure}; mkdir -p "$S"; T=$(dirname "$0")
label=$1; shift
BIN=${LV_BIN:-./target/release/voxel}  # (another build, to compare with)
for spec in "turn:3 40" "turn:8 24" "sweep:150 200" "fly:150 240"; do
  set -- $spec "$@"; pth=$1; n=$2; shift 2
  $BIN --frames $n --path $pth --no-stream --debug 8 "$@" --no-effects --out $S/mt_frame.png 2>&1 | grep -E 'path ends' | sed 's/.*path ends at //' > $S/mt_pose.txt
  $BIN $(sed 's/--pos/--view-pos/' $S/mt_pose.txt) --no-stream --frames 96 --debug 8 --no-cb --no-ts --no-effects --out $S/mt_truth.png >/dev/null 2>&1
  echo -n "  $label $pth: "; python3 $T/skydiff.py $S/mt_frame.png $S/mt_truth.png
done
