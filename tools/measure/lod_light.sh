#!/bin/sh
# usage: lod_light.sh <label> <camera args...>
# Is a place lit the same at one level of detail as at the next? The view
# as it is, against the same view with everything built and drawn a level
# coarser (--gen-bias 2 --lod-bias 2): what stands at some row of the
# screen in voxels in the one stands there in cells of 25 cm in the
# other, and so on outwards. Prints the mean colour of six bands of rows
# in each (0-255). Where they differ by more than a few, the change from
# one level to the next shows as a line across the landscape - a ring
# around the camera. Needs ImageMagick's `magick`.
# (2026-12-08: rock slope, snow, forest from above and from low over it,
# the lake, meadow, and thin forest near the treeline seen across a
# valley, all within 1-7. Before faces turned from the sun were lit as
# their surface is, grass stopped shading the turf it stands on, and the
# far forest's cover went by its crowns: rock 24-31 apart, meadow 17-20,
# thin forest 11-17.)
# (Seen from a height, looking steeply down, a wood showed more:
# `--view-pos 30128,2100,30788 --yaw 225 --pitch -50` had its nearest
# bands 11-14 apart, where trees go from quarter-metre cells to metre
# ones and stood in every metre they touched - 5-7 since a tree stands
# in a metre only where it covers half of it. Check a change to trees or
# to the far forest from above as well as from the side.)
# (Still apart, 2026-12-08: a valley's forest seen from 4.6 km up,
# `--view-pos 30128,6000,30788 --yaw 225 --pitch -14`, in the bands
# nearest the camera, 6-10 - where sixteen-metre blocks of four-metre
# forest columns begin to be drawn as one cell each, at about 8 km. The
# materials agree; the columns stand at their trees' heights and are a
# fifth in each other's shade, and a block drawn as one is not. A darker
# mix for the coarser, sampled columns does not touch it - those begin
# at 31 km - and would only set them apart from the blocks drawn as one.)
S=${LV_SCRATCH:-/tmp/longvoxel-measure}; mkdir -p "$S"
label=$1; shift
./target/release/voxel "$@" --frames 500 --settle --no-effects --out $S/lodlight_${label}_full.png 2>&1 | grep -iE 'error|panic'
./target/release/voxel "$@" --gen-bias 2.0 --lod-bias 2.0 --frames 500 --settle --no-effects --out $S/lodlight_${label}_half.png 2>&1 | grep -iE 'error|panic'
for r in 300 500 700 900 1100 1300; do
  echo -n "  $label rows $r-$((r+100)): as it is "
  magick $S/lodlight_${label}_full.png -alpha off -crop 2560x100+0+$r +repage -resize '1x1!' -format "%[fx:int(255*r)] %[fx:int(255*g)] %[fx:int(255*b)]" info:
  echo -n " | a level coarser "
  magick $S/lodlight_${label}_half.png -alpha off -crop 2560x100+0+$r +repage -resize '1x1!' -format "%[fx:int(255*r)] %[fx:int(255*g)] %[fx:int(255*b)]\n" info:
done
