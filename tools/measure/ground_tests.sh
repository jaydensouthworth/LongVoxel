#!/bin/sh
# usage: ground_tests.sh <label> [extra voxel args] -- moving through the forest at eye height
S=${LV_SCRATCH:-/tmp/longvoxel-measure}; mkdir -p "$S"; T=$(dirname "$0")
label=$1; shift
BASE="--view-pos 30128,0,30788 --agl 1.7 --yaw 200 --pitch 4"
for spec in "strafe:8 160" "strafe:40 120" "forward:20 160" "turn:3 40"; do
  set -- $spec "$@"; pth=$1; n=$2; shift 2
  ./target/release/voxel $BASE --frames $n --path $pth --no-stream --debug 8 "$@" --no-effects --out $S/gt_frame.png 2>&1 | grep -E 'path ends' | sed 's/.*path ends at //' > $S/gt_pose.txt
  ./target/release/voxel $(sed 's/--pos/--view-pos/' $S/gt_pose.txt) --no-stream --frames 96 --debug 8 --no-cb --no-ts --no-effects --out $S/gt_truth.png >/dev/null 2>&1
  cp $S/gt_frame.png $S/gt_frame_$(echo $pth | tr ':' '_')_$label.png; cp $S/gt_truth.png $S/gt_truth_$(echo $pth | tr ':' '_').png
  echo -n "  $label ground $pth: "; python3 $T/skydiff.py $S/gt_frame.png $S/gt_truth.png
done
