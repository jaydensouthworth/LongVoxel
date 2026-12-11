#!/bin/sh
# usage: ab_time.sh <binary> <label>
S=${LV_SCRATCH:-/tmp/longvoxel-measure}; mkdir -p "$S"; T=$(dirname "$0")
B=$1; L=$2
G="--view-pos 30128,0,30788 --agl 1.7 --yaw 200 --pitch 2"
t() { name=$1; shift; echo -n "  $L $name: "; "$B" "$@" --no-effects --out $S/tmp_$L.png 2>&1 | grep -E 'frame\(s\)' | grep -oE 'steady.*' ; }
t "flight40 " --frames 1000 --path bench:40
t "flight40 nostream" --frames 1000 --path bench:40 --no-stream
t "groundwalk" --frames 600 $G --path forward:20 --no-stream
t "groundstrafe" --frames 600 $G --path strafe:8 --no-stream
t "turn3    " --frames 200 --path turn:3
