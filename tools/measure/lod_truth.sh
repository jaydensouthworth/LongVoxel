#!/bin/sh
# usage: lod_truth.sh <label> <camera args> [extra voxel args]
# Does the world look, from afar, like what it is made of? One view at
# full detail, and the same view with every cell 4, 16 and 64 pixels
# wide - the coarser worlds a source gives for those sizes, drawn large
# enough to see (--lod-bias and --gen-bias TOGETHER: a coarser world is
# a LARGER --gen-bias; a smaller one is a world many times the size).
# Printed: the mean colour of the lower 55% of each frame (aim the camera
# so that is what is being judged), to set against the first line.
#   lod_truth.sh forest --view-pos 30128,0,30788 --agl 80 --yaw 225 --pitch -38
# needs ImageMagick (nix shell nixpkgs#imagemagick -c ...)
S=${LV_SCRATCH:-/tmp/longvoxel-measure}; mkdir -p "$S"
label=$1; shift
for b in 1 4 16 64; do
  "${LV_BIN:-./target/release/voxel}" "$@" --no-far --lod-bias $b --gen-bias $b --frames 300 --settle --no-effects --no-sim \
    --out $S/truth_${label}_$b.png 2>&1 | grep -iE "rror|panic|too large" | cut -c1-200
  magick $S/truth_${label}_$b.png -alpha off -gravity south -crop 100%x55%+0+0 +repage -resize "1x1!" \
    -format "$label, cells $b px: %[fx:int(255*r)] %[fx:int(255*g)] %[fx:int(255*b)]\n" info:
done
