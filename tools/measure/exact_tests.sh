#!/bin/sh
# Is the start-depth acceleration exact while moving? Same path with and
# without it: the last frames must agree. usage: exact_tests.sh <label> [args]
S=${LV_SCRATCH:-/tmp/longvoxel-measure}; mkdir -p "$S"; T=$(dirname "$0")
label=$1; shift
for spec in "0 fly:20 160" "0 strafe:40 160" "0 fly:150 160" "1 strafe:8 160" "1 strafe:40 120" "1 sweep:20 160" "1 forward:20 160"; do
  set -- $spec "$@"; g=$1; pth=$2; n=$3; shift 3
  if [ $g = 1 ]; then V="--view-pos 30128,0,30788 --agl 1.7 --yaw 200 --pitch 4"; where=ground; else V=""; where=vista; fi
  ./target/release/voxel $V --frames $n --path $pth --no-stream --debug 8 "$@" --no-effects --out $S/ex_ts.png >/dev/null 2>&1
  ./target/release/voxel $V --frames $n --path $pth --no-stream --debug 8 --no-ts "$@" --no-effects --out $S/ex_ref.png >/dev/null 2>&1
  echo -n "  $label $where $pth: "; ./target/release/voxel --diff $S/ex_ts.png $S/ex_ref.png 24 2>&1 | grep -oE 'mean.*'
done
