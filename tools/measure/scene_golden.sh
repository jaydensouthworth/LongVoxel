#!/bin/sh
# usage: scene_golden.sh <label>
#        scene_golden.sh --compare <label> <label>
# What must not move while the test scene is taken out of main.rs and made
# a scene like any other (docs/design/scene-and-entities.md, step 0). One
# block of text that is the same for the same engine, and beside it the
# numbers that are not (times, and counts that go with how threads fall).
#
#   <scratch>/golden_<label>.txt          the block: diff it against
#                                         tools/measure/scene_golden.txt
#   <scratch>/golden_<label>_varies.txt   times and loose counts: a band,
#                                         not a value
#   <scratch>/golden_<label>/*.png        the stills, to be compared with
#                                         `voxel --diff a.png b.png <tol>`
#
# Run from the repository root inside `nix develop`, after
# `cargo build --release`, with ImageMagick on the path (part 4):
#   nix develop -c nix shell nixpkgs#imagemagick -c sh tools/measure/scene_golden.sh a
# No window. About a quarter of an hour. It builds the world four times
# over (part 2) and leaves the cache holding the default world's files, as
# it found them. It will not start while a viewer is open: the two do not
# fit on the card together.
#
# Part 9 is a second scene, the yard (assets/scenes/yard): what a scene
# made of nothing but the engine's own must go on being - its world, and
# the simulation its file names. Its world is kept in a folder of its own
# in the cache and pushes none of the test scene's out.
S=${LV_SCRATCH:-/tmp/longvoxel-measure}; T=$(dirname "$0")
B=${CARGO_TARGET_DIR:-./target}/release/voxel
if [ "$1" = "--compare" ]; then
  # scene_golden.sh --compare <label> <label>: two runs set side by side.
  # The blocks must be the same text. The stills are never the same
  # picture twice - the same binary run twice: 0.02-0.05/255 in the mean,
  # 0.002-0.04% of pixels beyond 8/255 - so what is asked of them is a
  # mean under 0.1/255 and under 0.1% beyond 8. The times: the flights
  # that do not stream came within 0.02 ms of themselves; the turn, which
  # does, within 0.2. (The yard's still is another matter: level turf seen
  # at a glancing angle is 0.17/255 from itself in the mean, with no more
  # than 16/255 anywhere and a handful of pixels beyond 8; with its crates
  # on it, 0.14/255 and no pixel beyond 8.)
  a=$S/golden_$2; b=$S/golden_$3
  if diff $a.txt $b.txt; then echo "the blocks are the same"; else echo "THE BLOCKS DIFFER"; fi
  for f in still_plain still_all flight yard yard_bodies; do
    # (a run from before there was a yard has no picture of it)
    [ -f $a/$f.png ] && [ -f $b/$f.png ] || continue
    echo -n "$f: "; "$B" --diff $a/$f.png $b/$f.png 8 2>&1 | sed -E 's/^.*\.png: //' | tail -1
  done
  grep -E '^forest, cells|^flight|^ +[^ ]+ (flight40|groundwalk|groundstrafe|turn3)' ${a}_varies.txt | sed "s/^/  $2: /"
  grep -E '^forest, cells|^flight|^ +[^ ]+ (flight40|groundwalk|groundstrafe|turn3)' ${b}_varies.txt | sed "s/^/  $3: /"
  exit 0
fi
L=${1:?usage: scene_golden.sh <label> | --compare <label> <label>}
D=$S/golden_$L
G=$S/golden_$L.txt; V=$S/golden_${L}_varies.txt
if pgrep -x voxel -a | grep -qE -- '--view( |$)|--bench|--fullscreen'; then
  echo "a viewer is open: not started" >&2; exit 2
fi
# Another worktree can replace the shared release executable mid-capture.
# Verify and render the same private copy for the whole run.
snapshot=$(mktemp -d "${TMPDIR:-/tmp}/longvoxel-golden-elf.XXXXXXXX") || exit $?
trap 'rm -f "$snapshot/voxel"; rmdir "$snapshot"' EXIT
trap 'exit 1' HUP INT TERM
cp "$B" "$snapshot/voxel" || exit $?
B=$snapshot/voxel
python3 "$T/verify_shaders.py" "$B" || exit $?
mkdir -p "$D" || exit $?
: > "$G"; : > "$V"
say() { echo "$@" | tee -a "$G"; }
# (a log line without its stamp and source)
bare() { sed -E 's/^\[[^]]*\] //'; }
# Run the measurement before filtering its output. A pipeline ending in
# tee otherwise reports success when the renderer or the tests fail.
log=$D/last-command.log
capture() {
  "$@" > "$log" 2>&1 || {
    status=$?
    echo "measurement failed ($status): $*" >&2
    tail -30 "$log" >&2
    exit "$status"
  }
}

say "== 1. the cached world, loaded"
# A fresh checkout can start without this revision's cache. The first run
# then populates it. Record the actual load on the following run.
for attempt in 1 2; do
  "$B" --frames 2 --no-sim --out "$D/plain.png" > "$D/cache_load.log" 2>&1 || {
    tail -20 "$D/cache_load.log" >&2
    exit 1
  }
  if grep -q 'loaded cached near world' "$D/cache_load.log" && grep -q 'loaded cached far world' "$D/cache_load.log"; then
    break
  fi
  if [ "$attempt" = 2 ]; then
    echo "Alpine did not load both cached trees on its second run" >&2
    exit 1
  fi
done
grep -E 'loaded cached (near|far) world' "$D/cache_load.log" | bare \
  | sed -E 's/ in [0-9.]+ s$//' | tee -a "$G"

say "== 2. the world, built afresh (LV_WORLD_HASH)"
for f in --no-placed --scene-forest --no-forest ""; do
  say "   ${f:-default}"
  LV_WORLD_HASH=1 capture "$B" $f --frames 1 --no-sim --out $D/hash.png
  grep -E 'world: nodes [0-9a-f]+' "$log" | bare | tee -a "$G"
done

say "== 3. stills at the spawn (still_plain.png, still_all.png beside the block)"
capture "$B" --no-stream --no-effects --frames 96 --out $D/still_plain.png
grep -iE '[Ee]rror|panic' "$log" | cut -c1-200 | tee -a "$G"
capture "$B" --no-stream --frames 300 --out $D/still_all.png
grep -iE '[Ee]rror|panic' "$log" | cut -c1-200 | tee -a "$G"
sha256sum $D/still_plain.png $D/still_all.png | sed -E "s# .*/# #" | tee -a "$V"

say "== 4. the streamer against a fresh build, with edits; the forest against its voxels"
capture "$B" --stream-test 300,0,0 --edit-test --no-sim
grep -E 'tree: streamed|FAILED|[Ee]rror|panic' "$log" | bare \
  | sed -E 's/ \(.*$//' | tee -a "$G"
# (a mean colour of these moves by 1/255 from one run to the next: the
# other file)
if command -v magick >/dev/null; then
  LV_BIN="$B" LV_SCRATCH=$D sh $T/lod_truth.sh forest --view-pos 30128,0,30788 --agl 80 --yaw 225 --pitch -38 >> "$V"
  say "   lod_truth.sh forest: $(grep -c '^forest, cells' "$V") sizes of cell, in the other file"
else
  say "   (no ImageMagick: lod_truth.sh not run)"
fi

say "== 5. the simulation's tests"
# (how many pieces a blast makes goes with when its dig's thread lands:
# the counts are in the other file, and here what must hold of them. How
# many pieces hang at the end is with the counts: none or one, of some
# 1,300, from one run to the next of the same binary - TODO.md.)
capture "$B" --blast-test 12 --pitch -33
grep -E 'written into the world|kept up|fell behind|FAILED' "$log" | bare > $D/blast.txt
cat $D/blast.txt | cut -c1-400 >> "$V"
sed -nE 's/^written into the world: [0-9]+ pieces \(([0-9]+) moving, ([0-9]+) with nothing under them[^;]*; ([0-9]+) hang now\) and [0-9]+ things come down whole \(([0-9]+) moving, ([0-9]+) with nothing[^;]*; ([0-9]+) hang now\).*/   blast-test: pieces moving \1, unheld \2; whole things moving \4, unheld \5, hanging \6/p' $D/blast.txt | tee -a "$G"
grep -oE 'it kept up|it fell behind' $D/blast.txt | sed 's/^/   blast-test: /' | tee -a "$G"
capture "$B" --hang-test --pitch -33
grep -E '^.*(ok:|FAILED)' "$log" | bare | cut -c1-240 | tee -a "$G"
# (300 s of it: the lake has given back what it took by 230 s, or 255 s
# in a run whose ground came late - the steps do not wait for the clock,
# and at 240 s one run in nine was caught still at it)
capture "$B" --lake-test 300 --dig 12
grep -E ' 300 s:|kept up|fell behind|FAILED' "$log" | bare > $D/lake.txt
cut -c1-400 $D/lake.txt >> "$V"
# Stepped tiles and lake uptake depend on delivery of the dig. Both full counts are in the timing log.
sed -nE 's/^ *300 s: ([0-9]+) tiles .*/   lake-test at 300 s: \1 tiles/p' $D/lake.txt | tee -a "$G"
grep -oE 'it kept up|it fell behind' $D/lake.txt | sed 's/^/   lake-test: /' | tee -a "$G"
capture "$B" --spring-test 120 --spring 400 --pitch -28
grep -E ' 120 s:|kept up|fell behind|FAILED' "$log" | bare > $D/spring.txt
cut -c1-400 $D/spring.txt >> "$V"
sed -nE 's/^ *120 s: ([0-9]+) tiles .* ([0-9]+) m3 lying over what any lake had.*/   spring-test at 120 s: \1 tiles, \2 m3 lying/p' $D/spring.txt | tee -a "$G"
grep -oE 'it kept up|it fell behind' $D/spring.txt | sed 's/^/   spring-test: /' | tee -a "$G"

say "== 6. the benchmark flight (its last frame: flight.png; its times: the other file)"
capture "$B" --frames 1000 --path bench:40 --no-stream --quarter --no-effects --out $D/flight.png
grep -E 'frame\(s\)' "$log" | grep -oE 'steady.*' | sed 's/^/flight, a quarter: /' >> "$V"
LV_SCRATCH=$D sh "$T/ab_time.sh" "$B" "$L" >> "$V"

say "== 7. cargo test --workspace"
capture cargo test --release --offline --workspace
grep -E '^test result|FAILED|panicked' "$log" | sed -E 's/; finished in [0-9.]+s//' | tee -a "$G"

say "== 8. the streamer six kilometres on, as it stands"
capture "$B" --stream-test 6000,0,0 --edit-test --no-sim
grep -E 'tree: streamed|wall six|FAILED|panic' "$log" | bare \
  | sed -E 's/ \([0-9]+ nodes.*$//; s/(size [0-9]+).*/\1/' | cut -c1-200 | tee -a "$G"

say "== 9. a second scene, the yard: built afresh, and streamed (its still: yard.png)"
LV_WORLD_HASH=1 capture "$B" --scene yard --frames 96 --out $D/yard.png
grep -E 'world: nodes [0-9a-f]+|[Ee]rror|panic' "$log" | bare | cut -c1-200 | tee -a "$G"
capture "$B" --scene yard --stream-test 20,0,0 --no-sim
grep -E 'tree: streamed|FAILED|[Ee]rror|panic' "$log" | bare \
  | sed -E 's/ \(.*$//' | tee -a "$G"
# (its simulation, which is all its file's: twenty of its one kind of
# body, a crate of its own oak, let fall on the turf and lying there six
# seconds on - yard_bodies.png. What the steps cost is in the other file.)
capture "$B" --scene yard --bodies 20 --frames 400 --out $D/yard_bodies.png
grep -E '^.*(simulation: |bodies between )|[Ee]rror|panic' "$log" | bare > $D/yard_bodies.txt
cut -c1-400 $D/yard_bodies.txt >> "$V"
sed -nE 's/^simulation: ([0-9]+) bodies, .*; ([0-9]+) awake, .*/   yard, one suspended crate and twenty dropped: \1 bodies, \2 awake/p; /^bodies between /s/^/   /p' $D/yard_bodies.txt | tee -a "$G"
grep -iE '[Ee]rror|panic' $D/yard_bodies.txt | cut -c1-200 | tee -a "$G"
echo "block: $G   times and loose counts: $V   stills: $D"
