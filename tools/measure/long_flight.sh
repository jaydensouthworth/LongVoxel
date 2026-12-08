#!/bin/sh
# usage: long_flight.sh <label> [extra voxel args]
# Does a long flight leave the tree slower to trace than it found it?
# 1700 m of the benchmark path with streaming on, then the frame's cost at
# rest where it ends - against the same place reached in one jump, where
# everything around the camera was streamed in at once.
S=${LV_SCRATCH:-/tmp/longvoxel-measure}; mkdir -p "$S"
label=$1; shift
LV_REST_COST=1 ./target/release/voxel --frames 13500 --path bench:13.3 --settle "$@" --no-effects --out $S/lf.png 2>&1 \
  | grep -E 'at rest where|path ends at|lod stream' | sed -E 's/^.*(voxel|stream)\] //' > $S/lf.txt
echo "  $label, flown: $(grep 'at rest' $S/lf.txt | sed 's/at rest where the path ended: //')"
echo "  $label, $(grep 'lod stream' $S/lf.txt | sed -E 's/ \| streamer time.*//')"
P=$(grep 'path ends' $S/lf.txt | sed 's/.*path ends at //; s/--pos/--view-pos/')
LV_REST_COST=1 ./target/release/voxel $P --frames 300 --settle "$@" --no-effects --out $S/lf.png 2>&1 \
  | grep -E 'at rest where' | sed -E 's/^.*voxel\] //; s/at rest where the path ended: //' | sed "s/^/  $label, jumped: /"
