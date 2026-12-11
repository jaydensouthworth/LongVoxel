#!/bin/sh
# usage: emitter_remap.sh [label]
# What each emitter is in the middle of goes with it when a scene's list
# of emitters changes (docs/design/scene-and-entities.md, step 6): the
# engine's particles keep it by the emitter's place in the list, and are
# told where each has gone when the list is made again
# (`ParticleRenderer::remap_emitters`).
#
# The scene is the yard with two braziers in it, each of which lets off
# its cinders once (emitter_remap.scene.ron, beside this file). The same
# 400 frames are drawn four times with the camera held still (`voxel
# --emitter-test`, emitter_test.rs): with the scene left alone, twice;
# with the yard's lantern - the first emitter of the three - put out of
# use half way and the particles told; and the same with the particles
# told nothing, where the near brazier takes the lantern's place in the
# list and lets off its cinders a second time. The last frames are set
# against the first run's:
#
#   <scratch>/emitters_<label>_kept.png, _kept_again.png, _told.png,
#   _untold.png
#
# It holds ("ok:") if the told run is as near the first as the first is
# to itself, and the untold one is not: the fault has to be one the test
# can see.
#
# Run from the repository root inside `nix develop`, after `cargo build
# --release`. No window; half a minute. It will not start while a viewer
# is open: the two do not fit on the card together. The scene's world is
# the yard's, a megabyte, kept under its own name in the cache.
S=${LV_SCRATCH:-/tmp/longvoxel-measure}; T=$(dirname "$0"); L=${1:-a}
if pgrep -x voxel -a | grep -qE -- '--view( |$)|--bench|--fullscreen'; then
  echo "a viewer is open: not started" >&2; exit 2
fi
mkdir -p "$S"
log="$S/emitters_$L.log"
status=0
./target/release/voxel --scene "$T/emitter_remap.scene.ron" --emitter-test --no-stream --yaw -45 \
  --frames 400 --out "$S/emitters_$L.png" > "$log" 2>&1 || status=$?
grep -E 'emitter-test|ok:|FAILED|rror|panic' "$log" | sed -E 's/^\[[^]]*\] //'
exit "$status"
