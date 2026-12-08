#!/bin/sh
# usage: one_motion.sh <label> <vista|ground> <path> <frames> [extra voxel args]
# A frame at the end of a moving path against the converged still of the
# same camera (the still is rendered once per path and kept).
S=${LV_SCRATCH:-/tmp/longvoxel-measure}; mkdir -p "$S"; T=$(dirname "$0")
label=$1; where=$2; pth=$3; n=$4; shift 4
BASE=""; [ $where = ground ] && BASE="--view-pos 30128,0,30788 --agl 1.7 --yaw 200 --pitch 4"
./target/release/voxel $BASE --frames $n --path $pth --no-stream --debug 8 "$@" --no-effects --out $S/om_frame.png 2>&1 | grep -E 'path ends' | sed 's/.*path ends at //' > $S/om_pose.txt
key=$(echo "$where $pth $n" | tr ' :' '__')
if [ ! -f $S/om_truth_$key.png ]; then
  ./target/release/voxel $(sed 's/--pos/--view-pos/' $S/om_pose.txt) --no-stream --frames 96 --debug 8 --no-cb --no-ts --no-effects --out $S/om_truth_$key.png >/dev/null 2>&1
fi
cp $S/om_frame.png $S/om_frame_${key}_$label.png
echo -n "  $label $where $pth: "; python3 $T/skydiff.py $S/om_frame.png $S/om_truth_$key.png
