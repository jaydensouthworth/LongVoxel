#!/bin/sh
# usage: desktop_load.sh <seconds> <process name>... [-- extra voxel args]
# What on the desktop costs the viewer frames. Runs the windowed benchmark
# (this one opens a window) while sampling the named programs' CPU time,
# and says how the frames went when each was busy and when it was idle.
#   desktop_load.sh 20 niri ghostty Xwayland
S=${LV_SCRATCH:-/tmp/longvoxel-measure}; mkdir -p "$S"; T=$(dirname "$0")
secs=$1; shift
groups=""
# (by process name, not command line: this script's own would match)
while [ $# -gt 0 ] && [ "$1" != "--" ]; do
  groups="$groups $1:$(pgrep -i "$1" | tr '\n' ',')"; shift
done
[ "$1" = "--" ] && shift
python3 $T/sample_cpu.py $((secs + 25)) $S/dl_cpu.json $groups &
LV_DUMP_CLOCK=$S/dl_frames.txt ./target/release/voxel --view --bench $secs "$@" 2>&1 \
  | grep -E 'BENCH internal' | sed -E 's/^.*\] //'
wait
python3 $T/busy_frames.py $S/dl_frames.txt $S/dl_cpu.json
