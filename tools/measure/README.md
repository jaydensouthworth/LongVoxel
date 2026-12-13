# Measurement scripts

Run from the repository root inside `nix develop`, after `cargo build --release`.
Output goes to `$LV_SCRATCH` (default `/tmp/longvoxel-measure`). Each opens no
window; check that no other instance of the viewer holds the GPU first.

- `exact_tests.sh <label>` - the start-depth acceleration must not change the
  image: the same moving path rendered with and without it (`--debug 8`), and
  the share of pixels that differ by more than 24/255. Expect 0.002-0.09%.
- `ab_time.sh <binary> <label>` - steady frame time and p99, per pass, on the
  benchmark flight, a walk and a strafe at ground level, and a fast turn.
- `one_motion.sh <label> <vista|ground> <path> <frames> [args]` - a frame at
  the end of a moving path against the converged still of the same camera:
  ghosts, missing geometry, mean error, sharpness (`skydiff.py`).
- `motion_tests.sh`, `ridge_tests.sh`, `ground_tests.sh <label> [args]` - sets
  of the above for sharp turns, a ridge line against the sky, and the forest.
- `ray_stats.sh <vista|ground|flight|walk|strafe|turn>...` - what the trace
  pass's rays do (`--debug 2`): iterations, start slack, water, farthest hit.
- `lod_lag.sh <label> <bench speed>` - what the streamer's lag costs on
  screen: the view a fast flight ends on, with the tree frozen as the
  streamer left it, against the same view once it has caught up. Prints
  the speed actually flown (the path advances per frame).
- `lod_lag_moving.sh <label> <bench speed>` - the same in the moving
  picture: the flight's last frame as it is, against the last frame of the
  same flight with a pause before each of its last 400 frames, so that the
  tree is never behind (`LV_SLOW_LAST=<frames>:<ms>`). Run twice, the
  reference differs from itself in 2 pixels. 0.10% of the picture at
  48 m/s, 0.05% at 100, 0.95% at 180, 7.2% at 300. (Before blocks were
  ranked by how long they stay in view: 6% and 33%; before rays said
  what they met too coarse: 0.8% at 100, 7.9% at 190.)
- `lod_truth.sh <label> <camera args>` - does a place look from afar like
  what it is made of: one view at full detail and with every cell 4, 16
  and 64 pixels wide, mean colour of each. (The forest placed by the
  engine, 2026-12-09: 95 124 54 in voxels; 96 124 56, 87 115 54 and
  86 116 55 coarser. With blocks kept empty and fills calibrated aslant
  - both off, for what they cost the slowest frames: place.rs,
  `KEEP_EMPTY_FROM` - 96 124 57, 91 118 55 and 93 122 58. The scene's
  own hand-written far forest: 95 123 56, 77 104 49, 50 78 40.)
- `lod_light.sh <label> <camera args>` - is a place lit the same at one
  level of detail as at the next: the view as it is against the same view
  a level coarser, band by band (mean colour, 0-255). A difference of more
  than a few shows on screen as a ring around the camera. Try
  `--view-pos 32268,0,32268 --agl 25 --yaw 160 --pitch -14` (rock),
  `--view-pos 33268,0,31268 --agl 12 --yaw 135 --pitch -14` (meadow),
  `--view-pos 30268,0,33768 --agl 12 --yaw 300 --pitch -14` (snow),
  `--view-pos 30128,1500,30788 --yaw 225 --pitch -12` (forest),
  `--view-pos 34768,0,35268 --agl 20 --yaw 225 --pitch -16` (thin forest
  and rock across a valley; add `--debug 8` to both renders by hand to
  compare the materials alone). Builds a
  second, coarser world in the cache the first time (11 s, 300 MB).
- `long_flight.sh <label>` - the tree after 1700 m of streaming against the
  tree streamed in at one jump to the same place: the frame's cost at rest
  should be the same (it was 3.43 ms against 2.23 before nodes were placed
  near their parents). Also reports refinements turned away for want of
  room, which should be none. Takes three minutes.
- `desktop_load.sh <seconds> <process name>...` - what on the desktop costs
  the viewer frames (this one opens a window): the windowed benchmark with
  the named programs' CPU time sampled beside it, and how the frames went
  when each was busy and when it was idle. On the machine this was written
  on, the terminal the benchmark was started from and the compositor were
  busy in most of the slow frames.

The scripts render with `--no-effects`: the scene's rain and cloud move, or
stand in view of the spawn point, and would be counted as error or flicker.
What they cost is measured by running the same view with and without the
flag (`effects` in the pass times is what is drawn over the frame; the cloud
is in `shade`).

`quiet_frames.py <LV_DUMP_TIMES file>`: the engine's own frame time apart
from what the desktop takes (other programs' GPU work lands in our passes
in slices of 0.3-0.5 ms). To fly the viewer's benchmark track headless:
`voxel --path bench:40@300 --frames 3600` (40 m/s at 300 frames a second;
`bench:16.7` covers the same distance on another track).

`own_frame.py <LV_DUMP_TIMES file> <another> [...]` compares matching
frame numbers from fixed headless runs with `--no-stream`. Column six is
the GPU pass total. Later columns break down trace and liquid work.
Picking each frame's quickest observed GPU total gives an optimistic
estimate. Use all frames of each wall-clock capture for the FPS target.
The benchmark
flight at a quarter of the image a frame, three runs: each has a slowest
hundredth of 3.44 ms and 2.4% of its frames half a millisecond over the
median; not one frame is slow in all three; the quickest of each frame
has a median of 2.72 ms and a slowest hundredth of 2.90 (2.14 and 2.25 at
an eighth). Timing differences alone cannot isolate the cause of a slow
frame. Streaming can also change the work between runs.

`without_tick.py <LV_DUMP_CLOCK file>`: the slowest frame in a hundred of a
windowed run, with and without whatever on the desktop redraws once a
second. (Run from an assistant's tool call, the benchmark meets that
call's running timer once a second: two or three frames of 4-6 ms, half
the slowest hundredth. 251 fps with them, 296 without, in the run this
was written for.)
- `scene_golden.sh <label>` - everything that must not move while the test
  scene is made a scene like any other (`docs/design/scene-and-entities.md`,
  step 0): the world's hashes for its four makings, the streamer against a
  fresh build, the simulation's tests, the unit tests, and the streamer's
  round trip as it stands - one block of text, to be the same as
  `scene_golden.txt` here; beside it the stills and the times.
  `scene_golden.sh --compare <label> <label>` sets two runs side by side.
  The [reference audit](scene-regression.md) explains the changed
  leaf packing and tool precision in the 2026-12-11 reference.
  The same binary run twice (2026-12-10): the blocks the same; the stills
  0.02-0.05/255 from themselves in the mean with 0.002-0.04% of pixels
  beyond 8/255; a mean colour of `lod_truth.sh` 1/255 off; the flights that
  do not stream within 0.02 ms of themselves (2.74-2.76 ms), the turn
  within 0.2. About seventeen minutes a run, and it builds the world four
  times. Its last part is a second scene, the yard (`assets/scenes/yard`,
  `--scene yard`): its world's hash, its streamed tree against a fresh
  build, and a still of it (flat turf to the horizon); and its simulation,
  which is all its file's - twenty crates of its own oak let fall, and
  where they lie six seconds on (`yard_bodies.png`).

The committed scene golden was captured at `6a6c072`, after the fix for
painted materials in fully occupied voxel blocks. All four Alpine variants
kept their previous far-tree hashes and near normals. Their near node and
material hashes changed. Edited near and far trees matched fresh builds
at 300 m and 6 km, and all 21 yard bodies were asleep after the drop.
Against `6a7a0d6`, mean RGB differences were 0.0460/255 on the plain Alpine
still, 0.0222/255 with effects and 0.0454/255 in flight. The yard still
and body drop differed by 0.2526 and 0.2054/255 respectively. Their
packed world also changed. The captured workspace ran 369 tests.

## Verify the release shaders

The full scene golden copies the release executable once and verifies its
shader programs before it opens the world or replaces earlier results.
Every capture, including the forest comparison, runs that same copy. The
standalone check takes an ELF path and uses the current checkout as its
source. Run it from the repository root inside `nix develop`.

```sh
cargo build --locked --release -p voxel-app
python3 tools/measure/verify_shaders.py "${CARGO_TARGET_DIR:-target}/release/voxel"
```

The verifier recompiles the checkout's own `crates/voxel-engine/build.rs`
in a temporary directory and runs its complete glslc recipe. It searches
the loadable ELF segments for each complete SPIR-V module. A mismatch
names the missing program and its expected SHA-256. The script also
works with older checkouts. Run this checkout's script from the older
repository root, or pass `--checkout /path/to/older/checkout` along with
the older executable. Use the checkout's pinned Nix environment for the
matching glslc version. Historical recipes can use Cargo's offline
build-dependency cache.

With Cargo 1.95.0, two worktrees sharing `CARGO_TARGET_DIR` reused the
first worktree's compiled shader build script when both sets of source
files predated the build. Watching the shader directory alone could rerun
that older recipe and leave a variant untouched in the shared output.
The Cargo config now includes the absolute checkout config path in the
build-script fingerprint. Normal builds started from each checkout keep
the shared third-party cache.

To reproduce on two older checkouts, create them before building, give
both the same `CARGO_TARGET_DIR`, and alternate release builds from each
root. Compare a copy of each resulting executable with its matching
source before starting the next build. The old body-reflection release
matched 26 of 27 modules, with `shade_bodies.comp.spv` stale. The
corrected release matched all 27, and a historical terrain release
matched its original 25. Two fixed checkouts with different shader
recipes and one shared target produced the correct 27 programs in
A/B/A order. The B executable matched only 26 against A. The two A
builds also had identical machine code and read-only data sections. The
golden rejected the stale release before writing a capture.

Cargo reads project config from the invoking directory and its parents.
For historical checkouts or a build launched outside the repository, a
fresh target directory also recovers from a mismatch. From the intended
checkout, run the following then pass the resulting binary to the check. [Cargo configuration lookup](https://doc.rust-lang.org/cargo/reference/config.html#hierarchical-structure)

```sh
target_dir=$(mktemp -d)
CARGO_TARGET_DIR="$target_dir" cargo build --locked --release -p voxel-app
python3 /path/to/tools/measure/verify_shaders.py "$target_dir/release/voxel"
```

## Alpine fullscreen frame-time profile

On 2026-12-11, revision `783fcc6` ran the authored Alpine scene on an
NVIDIA GeForce RTX 2080 SUPER. The compositor reported a 2560×1440 fullscreen
window on DP-4 at 165 Hz. Vulkan used a five-image MAILBOX swapchain. Frame
rates here count presented engine frames. The monitor refreshes at 165 Hz.

Build the release viewer and run this from the repository root, changing
the last flag for each trial in the order shown below. Streaming, effects
and simulation used the scene defaults. Each trial used its own process
and the existing world cache.

```sh
LV_MONITOR=2560x1440 ./target/release/voxel \
  --scene assets/scenes/alpine/alpine.scene.ron --view --fullscreen \
  --bench 12 --full-start --quarter
```

The first successful present starts a three-second warmup. Replacing the
swapchain restarts the clock. The viewer then measures 12 seconds on its
benchmark flight. The 1% low is the reciprocal of p99 wall-clock frame
time. GPU p99 is measured independently by Vulkan timestamps.

| Trial | Rays per frame | Measured frames | Seconds | Average fps | 1% low fps | Frame p99 ms | GPU p99 ms |
| --- | --- | ---: | ---: | ---: | ---: | ---: | ---: |
| 1 | Quarter | 3,207 | 12.007 | 267 | 222 | 4.508 | 3.693 |
| 2 | Eighth | 4,093 | 12.002 | 341 | 274 | 3.652 | 2.867 |
| 3 | Eighth | 4,083 | 12.003 | 340 | 272 | 3.671 | 2.870 |
| 4 | Quarter | 3,193 | 12.001 | 266 | 216 | 4.627 | 3.711 |

Averaged over the slowest 1% of GPU frames, ray tracing took
2.658–2.727 ms at quarter rate and 1.802–1.836 ms at eighth rate.
Resolve took 0.627–0.670 ms and 0.807–0.812 ms respectively. Both
quarter-rate flights exceeded the 4.000 ms wall-clock budget for a 250 fps
1% low. Both eighth-rate flights cleared it. This measures a single scene,
flight and display configuration. Set `LV_DUMP_CLOCK`, `LV_DUMP_TIMES`
and `LV_DUMP_PHASES` to distinct output filenames for raw samples.

Set `LV_DUMP_LATENCY=/tmp/flight.latency.csv` on a timed run to attribute slow
wall-clock frames. The CSV joins to `LV_DUMP_CLOCK` by its `clock` column.
For the wall interval ending at draw N, use the presentation wait, driver
call, intentional gap and queue submit from draw N−1. Find the GPU times
for the presented frame by matching its `presented` ID to `gpu_frame`.
GPU setup and the output copy have their own columns. Missing values are
empty. An immediate-present swapchain can present the current submission.
The awake fence wait and GPU pass timings overlap. `submit_ms` ends when
the queue submission returns. `post_submit_ms` includes the remaining
viewer work up to timing collection, including any immediate present
or diagnostic fence wait. In `LV_DUMP_PHASES`, column 6 now measures
submission alone. Column 11 holds the time after submission.

Check the 250 fps floor across recorded flights with
`python3 tools/measure/frame_floor.py trial1.clock.csv trial2.clock.csv`.
It reads the wall-clock captures written by `LV_DUMP_CLOCK` or the
`interval_ms` column in `LV_DUMP_LATENCY`, prints each run's p99 and 1%
low, and exits with status 1 if any flight misses the floor. Invalid or
missing captures produce status 2. Pass `--tail-mean` to check a stricter
floor using the mean duration of the slowest 1% of frames (rounded up),
then converting that duration to fps. Use `--fps 144` for a 6.944 ms
budget. Both figures are printed on every run.

The same command on `6a6c072` includes the painted-material preservation,
emissive lighting and editor inspector. The inspector was closed during
the flight. Both runs loaded the full near and far trees from cache.

| Trial | Measured frames | Average fps | 1% low fps | Frame p99 ms | GPU p99 ms | 0.1% low fps |
| --- | ---: | ---: | ---: | ---: | ---: | ---: |
| 1 | 3,236 | 270 | 226 | 4.43 | 3.69 | 176 |
| 2 | 3,234 | 269 | 218 | 4.58 | 3.71 | 173 |

Both flights averaged 2.13 ms in trace and 0.58 ms in resolve. The
wall-clock p99 exceeded the 4.00 ms target by 0.43 and 0.58 ms.

The child-mask test and compact child rank in the ray traversal were
compared on the same shots, tracing a fixed quarter of the image, with
streaming and effects off. Two 1,200-frame Alpine flights at 40 m/s and
300 simulated frames/s took 1.90/1.91 ms in trace before and 1.88/1.89 ms
after choosing the mask half before shifting. Two ground strafes took
1.47/1.48 ms before and 1.44/1.44 ms after. The 320-frame forest geometry
pass gave a maximum RGB difference of 1/255 across the new and old builds,
also seen when repeating the original. The flight's lit-image mean
difference was 0.0221/255 across builds and 0.0228/255 between repeats of
the original. These are headless RTX 2080 SUPER measurements at 2560×1440.

The next comparison, `8b96c49` and `2df87cb`, reused the cell width for
the low-corner mask and clamped integral offsets. In baseline/candidate/
candidate/baseline order, flight trace took 1.88/1.86/1.87/1.88 ms and
ground trace 1.44/1.42/1.42/1.45 ms. Retaining the same camera, geometry
debug differed by at most 1/255. Lit flight differed by 0.0222/255
between builds and 0.0231/255 between baseline repeats. Ground differed
by 0.0045/255 and 0.0054/255 respectively.

For all three measured binaries, an independent `glslc -O
--target-env=vulkan1.3` build of each commit's 25 shader programs,
including the statistics, sway and coarse variants, matched the complete
SPIR-V bytes embedded in its executable. Primary-trace SHA-256 prefixes
in commit order were `aa42cb94fee0ae9c`, `ef0527e251dedc17` and
`bc1da2210f249bb9`.

A follow-up sign-based cell-exit test (`806b88b`) matched the forest
geometry within 1/255. Two runs per shader averaged 1.8661 ms in trace on
the flight with the existing exit test and 1.8668 ms with the candidate.
On the ground they averaged 1.3264 and 1.3263 ms. The existing cell-exit
test stays in the renderer.

### Traversal stack and quarter-rate resolve

On an RTX 2080 SUPER the Alpine flight compares the original shaders
(`edefadd`), the workgroup traversal stack (`c989684`) and the stack plus
quarter-rate resolve (`2ad3f82`). To reproduce each revision from a full
cached Alpine scene, build its release binary and run from the project root.

```sh
nix develop -c cargo build --release -p voxel-app
nix develop -c env LV_DUMP_TIMES=/tmp/alpine-pass-times.txt target/release/voxel \
  --scene assets/scenes/alpine/alpine.scene.ron --width 2560 --height 1440 \
  --quarter --no-stream --no-effects --full-start --path bench:40@300 --frames 4200 \
  --out /tmp/alpine-quarter.png
```

The comparison used the same executable and selected GLSL modules compiled
with `glslc --target-env=vulkan1.3 -O`. The diagnostic renderer took two
extra timestamps around reflection work. Its GPU frame total sums the
same passes as the release. The sample comprises frames 1,051–4,200.
The primary-ray column times the scheduled primary-ray dispatch. The
slowest 1% column averages the 31 longest complete GPU frames in each run.

| Shaders, run | Primary rays mean ms | Resolve mean ms | Full GPU mean ms | Full GPU p99 ms | Slowest 1% mean ms |
| --- | ---: | ---: | ---: | ---: | ---: |
| Original, 1 | 1.526 | 0.548 | 2.744 | 2.904 | 3.232 |
| Stack, 1 | 1.393 | 0.548 | 2.597 | 2.754 | 3.010 |
| Stack, 2 | 1.392 | 0.547 | 2.595 | 2.740 | 2.994 |
| Original, 2 | 1.524 | 0.546 | 2.737 | 2.890 | 3.145 |
| Stack and resolve, 1 | 1.388 | 0.492 | 2.536 | 2.682 | 2.989 |
| Stack and resolve, 2 | 1.391 | 0.492 | 2.540 | 2.685 | 2.961 |

The streamed flight with effects enabled ran once per stack variant.
Original/stack GPU p99 was 3.441/3.272 ms, and the wall-clock 1% low was
208/149 fps. Streamer progress and CPU contention differed between runs.
The fixed-world flights above isolate the GPU change. The desktop flight
measures the 4.00 ms goal with presentation and the simulation thread.

For a render check, replace the flight path with
`--view-pos 30128,0,30788 --agl 2.8 --yaw 200 --pitch 2 --path forward:20
--frames 320 --debug 8`. At 2560×1440 and 1279×719, the stack plus phase
permutation differed from the original by at most 1/255 on every pixel.
The final release matched all 25 independently compiled SPIR-V modules
and passed 320 frames with Vulkan synchronization validation enabled.
On the lit flight the mean RGB difference was 0.0389–0.0395/255 across
builds and 0.0390/255 between original repeats. A 900-frame 8 m/s strafe
at the lake (`--view-pos 29781.7,1153.8,30121.2 --yaw 183 --pitch -8
--path strafe:8`) differed from three originals by 0.0925–0.1058/255.
The originals differed from one another by 0.0906–0.1021/255.

The stack uses 3 KiB of compute workgroup memory. Every invocation writes
and reads its own ancestor indices. At quarter rate the resolve maps its
128 local invocations onto the same 32×4 pixels in a different order. Each
run of 32 local indices visits the same phase of 32 adjacent 2×2 quads.
This permutation uses no subgroup operations. It covers every pixel once
at any hardware subgroup width. The performance figures are from the RTX 2080 SUPER.

Validation covers specialization with the actual 32×4 pipeline values.
`12ca2de` passed validation before specialization but the validation layer
reported `VUID-VkPipelineShaderStageCreateInfo-pSpecializationInfo-06849`
when freezing a vector constant. Scalar arithmetic in `2ad3f82` passes
both that layer check and this offline reproduction:

```sh
glslc --target-env=vulkan1.3 -O -I crates/voxel-engine/shaders \
  crates/voxel-engine/shaders/resolve.comp -o /tmp/resolve.spv
spirv-opt --set-spec-const-default-value "0:32 1:4" --freeze-spec-const \
  --fold-spec-const-op-composite --eliminate-dead-const /tmp/resolve.spv -o /tmp/resolve-32x4.spv
spirv-val --target-env vulkan1.3 /tmp/resolve-32x4.spv
```

### Fullscreen traversal and resolve comparison

The native 1440p Alpine flight above ran twice on each integrated build,
in the order shown. Each used fixed-quarter tracing, the default effects,
streaming and threaded simulation. The inspector was closed. The old build
was `6a6c072`. The new build was `cecb665`, including the validated
workgroup stack and resolve changes. All 25 embedded shader modules in
each executable matched a fresh compile.

| Build | Frames | Average fps | 1% low fps | Frame p99 ms | GPU p99 ms | Present-call p99 ms after fence |
| --- | ---: | ---: | ---: | ---: | ---: | ---: |
| Old, first | 3,259 | 272 | 225 | 4.45 | 3.68 | 0.08 |
| New, first | 3,385 | 282 | 165 | 6.07 | 3.42 | 2.24 |
| New, second | 3,486 | 290 | 234 | 4.27 | 3.46 | 0.21 |
| Old, second | 3,238 | 270 | 225 | 4.44 | 3.70 | 0.14 |

The releases in this table discarded the first quarter of the present-call
samples for that diagnostic. Wall-clock and GPU p99 use the three-second
warmup. Subsequent viewers use the same warmup frame index for present calls.
The new build reduced GPU p99 in both flights. The first new flight also
had a much longer presentation tail after the GPU fence had signalled.
The cause of that variation remains open. Neither new flight achieved the
4.00 ms wall-clock p99 target.

### Fullscreen editor and play frame times

Four native 2560×1440 Alpine flights used the same release (`9e8e0af`),
fixed-quarter rays, streaming, effects and five MAILBOX swapchain images.
The command above used `--view` for play and `--edit` for the inspector.
The inspector was open with no selection. Edit mode pauses the simulation.
Each run measured 12 seconds after the three-second warmup on the final
swapchain. The first run built the procedural cache before opening the window.
All 27 shader modules in the tested release matched the checkout.

| Mode and order | Frames | Average fps | 1% low fps | Wall p99 ms | GPU passes p99 ms | Post-fence present call p99 ms |
| --- | ---: | ---: | ---: | ---: | ---: | ---: |
| Play 1 | 3,504 | 292 | 233.96 | 4.2742 | 3.436 | 0.624 |
| Inspector 1 | 3,497 | 291 | 231.84 | 4.3133 | 3.451 | 0.362 |
| Inspector 2 | 3,479 | 290 | 200.95 | 4.9764 | 3.444 | 0.672 |
| Play 2 | 3,498 | 291 | 234.82 | 4.2586 | 3.466 | 0.387 |

Using submitted frame IDs, all but the first measured interval per run
could be paired with its presentation and GPU timings. Of the 137 slowest
paired intervals across the four runs, 84 spent at least 0.5 ms in the
presentation call after the GPU fence signalled, 19 spent at least 0.5 ms
submitting, and 11 had GPU passes totalling at least 4 ms. These counts
can overlap. In the slower inspector run, 24 of the slowest 34 intervals
included a presentation call of at least 0.5 ms. Its GPU passes stayed
below 4 ms throughout the measured run. What the driver waited on inside
those calls is unresolved.

The largest stalls recur by draw ID. Five positions in each group of
853 draws recur roughly 170–171 draws apart. The 21 positions per flight
accounted for 84 of the 137 slowest wall intervals across the four
flights. At 65 of those positions the post-fence presentation call took
at least 1.5 ms. At the other 19, queue submission took at least 1.5 ms.
The corresponding wall intervals were 4.988–7.401 ms. GPU setup, passes
and output copy together took at most 3.692 ms on those frames. The
other intervals had wall p99 of 4.040, 4.008, 4.253 and 3.934 ms in
trial order.

A private 384×216 yard on Xwayland selected IMMEDIATE with five or six
images. Each run covered 41 expected native phase positions. No call at
those positions took 1.5 ms. Requests for MAILBOX on Xwayland fell back
to FIFO. A headless Gamescope Wayland output provided an actual
five-image MAILBOX control on the same RTX. Across 14,517 yard frames,
42 of 43 events spaced exactly 341 draws apart spent at least 1.5 ms in
presentation. The remaining event spent 1.80 ms in submission one draw
earlier. This reproduces a periodic delay under a different compositor
and scene. Its frequency in draws differs from the desktop flights.

The same private Wayland output running the 2560×1440 Alpine flight on
`9e8e0af` recorded ten presentation stalls at draw IDs 1000 + 341k.
The calls took 1.779–2.123 ms and the corresponding wall intervals took
4.908–5.704 ms. All eleven halfway positions stayed below 0.06 ms,
including one draw on either side. Compilation overlapped this run and
additional stalls clustered near its end. Use the desktop table above
for the frame-rate comparison. The viewer wrote all 3,512 measured
rows before the private Gamescope process exited with signal 11.

To repeat this timing capture without opening a desktop window, run the
following from the repository root inside `nix develop` on a host with
Gamescope. The child needs the Nix shell's Vulkan library path. Check
the realized swapchain mode, image count and measured frame count in
the log when comparing releases.

```sh
env -u DISPLAY -u WAYLAND_DISPLAY gamescope --backend headless --expose-wayland \
  -w 2560 -h 1440 -W 2560 -H 1440 -r 165 -- \
  env -u DISPLAY LD_LIBRARY_PATH="$LD_LIBRARY_PATH" LV_PRESENT=mailbox LV_SWAP_IMAGES=5 \
  LV_DUMP_CLOCK=/tmp/alpine-private.clock LV_DUMP_LATENCY=/tmp/alpine-private.csv \
  "$PWD/target/release/voxel" --scene assets/scenes/alpine/alpine.scene.ron \
  --fullscreen --edit --bench 12 --full-start --quarter > /tmp/alpine-private.log 2>&1
```

### Reusing the completed frame fence for presentation

The usual five-image swapchain finishes the image's layout transition, signals
its render fence and waits for that fence on the host before presenting the
image. Commit `4a1991c` omits the redundant render-complete semaphore signal
and wait on this path. Acquisition still waits on its semaphore on the GPU.
Immediate presentation and `LV_NO_AWAKE=1` keep the per-image render-complete
semaphores. Vulkan makes previously available image writes visible to the
presentation engine. [Vulkan presentation semantics](https://docs.vulkan.org/refpages/latest/refpages/source/vkQueuePresentKHR.html).

The private Gamescope command above was run with release builds from
`1f10b96` and `4a1991c`, on the same RTX 2080 SUPER with NVIDIA 595.71.05.
Each executable matched all 27 shader modules from its checkout. Each row
uses the measured frame clock and verifies the presented draw ID and the GPU
timestamp's draw ID.

| Alpine inspector, 2560×1440 | Frames | Average fps | 1% low fps | Wall p99 ms | GPU passes p99 ms | Periodic stalls |
| --- | ---: | ---: | ---: | ---: | ---: | ---: |
| Control 1 | 3,648 | 303.8 | 227.8 | 4.3892 | 3.078 | 11 |
| Candidate 1 | 3,675 | 306.2 | 264.1 | 3.7865 | 3.083 | 7 |
| Candidate 2 | 3,678 | 306.4 | 278.7 | 3.5881 | 3.079 | 7 |
| Control 2 | 3,656 | 304.6 | 235.2 | 4.2520 | 3.088 | 11 |

Count a slot when its presentation or submission takes at least 1.5 ms,
allowing one draw on either side. In both controls the events landed every
341 draws. In the candidates they landed every 512 draws. Thirteen of the
fourteen candidate stalls occurred in presentation, and one occurred in
submission one draw earlier. There were also 11 and three off-slot calls
over the threshold in the controls and zero in the candidates. Other frame
costs varied across trials. These measurements use a private Wayland output;
desktop Play and inspector need their own frame-rate results.

The 384×216 yard control used the same command with the smaller internal and
output sizes, the yard scene, `--no-stream --no-sim --no-effects` and four
measured seconds. In 19,907 control frames all 59 slow calls were spaced exactly 341 draws apart. In 19,847 candidate frames all 38 were spaced exactly 512 draws apart. The median call at those positions took 1.598 and 1.842 ms respectively.

A diagnostic put presentation on another graphics queue of the same family,
after submitting the next frame. All 33 slow yard calls split into one
presentation every 512 draws and one submission every 1,024. In a 1440p Alpine
pair the median time in the GPU passes rose from 2.78 to 3.06 ms with the
second queue. Using a host fence for acquisition still produced a slow call
every 512 draws. The released implementation keeps one graphics queue and
the acquisition semaphore.

On the original single-queue yard control, application-thread instruction
pointers were sampled every 100 µs and aligned with the clocks of 56
periodic stalls. Of 1,195 samples in those intervals, 1,120 were inside
`libnvidia-eglcore.so.595.71.05`. Median thread CPU time between the first
and last sample in each interval was 1.996 ms, against 2.005 ms elapsed.
An independent all-syscall trace located a 1.537–1.928 ms gap between two
short `close` calls on every one of 31 periodic stalls. These controls
identify time executing in the user-space driver. The driver routine's
purpose is unknown.

Khronos synchronization validation ran on the normal MAILBOX path, a
two-image MAILBOX swapchain presenting the current draw, and the deferred
driver-wait fallback. Their final-build traces contain 14,400, 7,983 and
13,823 frames respectively. A private Xwayland resize from 640×360 to
551×401 produced 14,511 measured frames after recreation. All four traces
matched their wall clocks and their expected presented and GPU frame IDs,
with no Vulkan validation errors. Gamescope screenshots from the same
stationary 640×360 yard material view differed by 0.060 levels per RGB
channel on average and at most four levels out of 255.

### Native desktop frame times after the presentation change

These four 12-second fullscreen **Play** flights used the same two verified
release executables as the private Gamescope series, on the same machine.
Alpine streamed during the flight with simulation and effects enabled,
fixed-quarter rays and five MAILBOX images at 2560×1440. The desktop
monitor ran at 165 Hz. The clock measures engine frame intervals.

| Release | Frames | Mean fps | 1% low fps | Wall p99 ms | GPU passes p99 ms | Draws with present or submit ≥1.5 ms |
| --- | ---: | ---: | ---: | ---: | ---: | ---: |
| Baseline 1 | 3,503 | 291.82 | 236.22 | 4.2334 | 3.44 | 21 |
| Changed 1 | 3,484 | 290.20 | 237.85 | 4.2043 | 3.46 | 17 |
| Changed 2 | 3,481 | 290.01 | 230.44 | 4.3396 | 3.47 | 17 |
| Baseline 2 | 3,485 | 290.29 | 226.87 | 4.4079 | 3.47 | 22 |

In the first baseline flight the 21 long calls occurred every 170 or
171 draws. In the first changed flight all 17 occurred every 204 or
205 draws. Both changed flights exceeded the 4.00 ms wall budget.

### Native frame attribution and primary-ray grouping

Four 2560×1440 desktop Play flights compared `1f10b96` and `4a1991c` in
ABBA order. Each row pairs the wall interval at draw N with the presentation
and submission at draw N−1 and the GPU timestamps for its presented frame.
The last two columns omit only the phase-matched recurring driver calls.
Two additional calls of at least 1.5 ms in the second control remain included.

| Native Play | Wall p99 ms | Recurring slots | Remaining wall p99 ms | Remaining intervals ≥4 ms |
| --- | ---: | ---: | ---: | ---: |
| Control 1 | 4.2334 | 21 | 3.9233 | 24 |
| Candidate 1 | 4.2043 | 17 | 3.9730 | 30 |
| Candidate 2 | 4.3396 | 17 | 4.0811 | 40 |
| Control 2 | 4.4079 | 20 | 4.0895 | 41 |

Across each candidate flight, median GPU setup, passes and copy took 3.092
and 3.098 ms. In the remaining intervals of at least 4 ms, those medians rose
to 3.555 and 3.515 ms. Median time in the trace pass rose from 1.834 to 2.276 ms
and from 1.836 to 2.200 ms. Median submission stayed at 0.005 ms. After
subtracting the GPU work, measured present and submit calls and the fixed
0.2 ms gap from each slow wall interval, both medians were 0.098 ms. The
CPU preparation before the awake fence wait took 0.108 and 0.124 ms on those
frames. Device and host clocks were measured separately, so the remaining
time cannot be divided exactly between queue delay and host scheduling.

An experiment at `b838c96` grouped each 32 primary rays into a 16×2 screen
region. The original Morton ordering at `4a1991c` covered 8×4. A 100-frame
`--debug 2` flight traced 921,600 pattern rays per frame at 27.1 traversal
iterations per ray in both builds. The share of active subgroup lanes
fell from 44% to 42%. The following GPU timings use the same headless Alpine
path, 4,200 frames per run, the first 320 omitted, on the RTX 2080 SUPER.
Both binaries matched all 27 shader modules of their respective checkouts.

| Ray group, in trial order | Schedule p99 ms | Trace p99 ms | Total GPU passes p99 ms |
| --- | ---: | ---: | ---: |
| 8×4 | 0.119 | 1.744 | 2.679 |
| 16×2 | 0.109 | 1.784 | 2.713 |
| 16×2 | 0.109 | 1.782 | 2.710 |
| 8×4 | 0.119 | 1.747 | 2.690 |

The 1279×719 material-color images matched pixel for pixel after 320
frames. The final lit images differed by 0.028 RGB levels on average out
of 255, with 0.020 between the two controls. Across matched flight frames,
16×2 added a median 0.030 ms of tracing and 0.024 ms to the GPU passes.
The renderer retains the original Morton ordering. To reproduce the
fixed flight, use `--scene assets/scenes/alpine/alpine.scene.ron --width
2560 --height 1440 --no-stream --no-effects --quarter --full-start --path
bench:40@300 --frames 4200` with `LV_DUMP_TIMES` set.

### Primary-ray node loads

The 16-byte world node contains two occupancy-mask words, a base index and
metadata. The primary shader reads these four words as one aligned
storage-buffer vector and unpacks them into the existing node fields.
The world bytes, node indices, ray order and sampling rate are identical.
Only the primary, sway and statistics trace modules changed. All three
binaries matched 27/27 shaders when checked against their source trees.

On an RTX 2080 SUPER, the first 100 diagnostic frames averaged 12 descents
and 6.1 levels climbed per pattern ray. A separate experiment at
`57e18dd` tried four-component integer texel fetches with a storage-buffer
fallback for indices beyond the device's texel view. That implementation
added 0.057 ms median trace time across matched frames. The aligned
storage-buffer version (`f59bf81`) saved 0.077 ms and traced faster in
98.9% of matched frames. Production uses the existing storage descriptor.

| Fixed Alpine 1440p flight, in order | Trace median ms | Trace p99 ms | All GPU passes p99 ms |
| --- | ---: | ---: | ---: |
| Original `07b808b` | 1.626 | 1.738 | 2.669 |
| Texel buffer | 1.683 | 1.807 | 2.737 |
| Texel buffer | 1.692 | 1.806 | 2.743 |
| Original | 1.635 | 1.743 | 2.679 |
| Aligned storage vector | 1.559 | 1.657 | 2.594 |
| Aligned storage vector | 1.559 | 1.659 | 2.597 |
| Original | 1.632 | 1.741 | 2.680 |

Each run used the 4,200-frame headless quarter-rate command above, dropping
the first 320 frames. The final 1279×719 material-colour pictures after 320
frames matched byte for byte across all three versions. Against the first
original, the two aligned-vector lit pictures differed by 0.0194 and
0.0198 RGB levels out of 255. The two further originals differed by
0.0190 and 0.0194. A 180-frame, full-rate lake strafe at 1279×719 with
effects enabled differed from two originals by 0.203 and 0.212 RGB
levels. Those originals differed from one another by 0.200.

A private Gamescope Wayland Play flight kept streaming, simulation and
effects enabled. The actual swapchain was 2560×1440, five images, MAILBOX
in all four runs. Each used `--view --fullscreen --quarter --full-start
--bench 12` with a three-second warmup.

| Private Play flight | Trace p99 ms | All GPU passes p99 ms | Wall p99 ms | Wall 1% low fps |
| --- | ---: | ---: | ---: | ---: |
| Original | 2.010 | 3.050 | 3.5436 | 282.2 |
| Aligned storage vector | 1.938 | 2.987 | 3.6581 | 273.4 |
| Aligned storage vector | 1.926 | 2.966 | 4.9262 | 203.0 |
| Original | 2.042 | 3.177 | 3.9359 | 254.1 |

The trace improvement repeated with presentation enabled. The second
aligned-vector run missed the 4 ms wall budget. For its 37 slowest wall
intervals, matching by submitted GPU frame gave a median of 2.896 ms
for setup, passes and output copy. On 18 of those intervals, present and
submit calls took over 1 ms combined. A separate 17 intervals had at
least 1 ms left after GPU work, those calls and the 0.2 ms gap. The
captures do not distinguish how much of that time was spent queued on
the device and how much was host scheduling.

The native desktop Play flight used the same pinned executables, scene,
settings and twelve-second measurement. Each flight ended on the same
2560×1440 B8G8R8A8 five-image MAILBOX swapchain. The aligned reads saved
0.073–0.085 ms of trace p99 across the controls and candidates. Both
candidate runs missed the 250 fps wall target.

| Native Play flight | Frames | Trace p99 ms | GPU passes p99 ms | Wall p99 ms | Wall 1% low fps | Wall p99 excluding recurring calls ms | Remaining intervals ≥4 ms |
| --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| Original | 3,490 | 2.405 | 3.470 | 4.4298 | 225.74 | 4.1379 | 40 |
| Aligned storage vector | 3,568 | 2.324 | 3.401 | 4.2072 | 237.69 | 4.0564 | 43 |
| Aligned storage vector | 3,585 | 2.320 | 3.392 | 4.0568 | 246.50 | 3.8710 | 24 |
| Original | 3,485 | 2.397 | 3.461 | 4.2155 | 237.22 | 4.0037 | 36 |

The wall interval at draw N was paired with presentation and submission
at draw N−1. The GPU frame recorded at draw N matched that earlier
presentation ID in every pair. Clock and GPU-pass totals also matched
their respective capture files. Every run had 13 long present calls and
four long submit calls on draw IDs 196, 400, 605 or 810 modulo 819.
Their median call duration ranged from 1.855 to 1.881 ms across runs. The
last two columns omit these 17 matched intervals and retain off-phase
stalls. The first measured interval has no preceding call in the capture.

In the candidates' remaining intervals of at least 4 ms, median setup,
passes and copy rose to 3.506 and 3.676 ms from 2.991 and 2.987 ms over
all paired intervals. Median trace rose from 1.754 and 1.752 ms to 2.110
and 2.290 ms. Present and submit also took at least 0.5 ms combined in
18 of the first candidate's 43 remaining slow intervals and six of the
second's 24. Two off-phase present calls crossed 1.5 ms in the first
candidate and one in the last control. All four trials are included.

### Full-rate tracing at 2560×1440

Later 40-second native Wayland flights measured primary traversal and
presentation separately, using full-rate Alpine and the ordinary streaming
world. [Native full-rate results and depth comparisons](native-full-rate.md)

On the RTX 2080 SUPER, `--no-cb` traces one primary ray per output pixel.
The 100-frame statistics run reported 3,686,400 pattern rays and zero hole
rays per frame. At the same output dimensions, `--quarter` traced 921,600
pattern rays and another 5,212 rays for holes. Full-rate pattern rays took
24.3 traversal iterations on average and quarter-rate rays took 27.1.
The counts came from separate `--debug 2 --no-stream` runs on the flight
path. The timed runs kept ordinary shading, effects, simulation and world
streaming active.

| Alpine flight in run order | Trace p50 ms | Trace p99 ms | GPU passes p99 ms | Headless wall p99 ms | Headless wall 1% low fps |
| --- | ---: | ---: | ---: | ---: | ---: |
| Quarter | 1.710 | 1.928 | 3.106 | 4.428 | 225.84 |
| Full | 4.858 | 5.498 | 7.307 | 8.459 | 118.22 |
| Full | 4.888 | 5.647 | 7.362 | 8.199 | 121.96 |
| Quarter | 1.715 | 1.942 | 3.118 | 4.336 | 230.64 |

Each row covers the last 3,880 of 4,200 frames, using the viewer's
percentile index. All four flights ended at the same position and camera
angles. Primary tracing alone exceeded 4 ms in all 7,760 measured full-rate
frames and consumed 75% of the median GPU frame. Inside that stage,
the plain primary walk took 4.076/4.104 ms median and the sway dispatch
took 0.736/0.741 ms. Those two dispatches, which include per-hit
processing, took at least 4.622 and 4.652 ms across the two runs.
At p99 the full-rate scheduler cost 0.405–0.406 ms, shading cost
0.480–0.483 ms, and resolve cost 0.490–0.492 ms. Halving each measured
frame's trace time while holding its other passes fixed projects a GPU
p99 of 4.524 and 4.544 ms. To reach 4.000 ms on GPU passes alone would
require a 2.45× and 2.48× trace speedup under that assumption.

The same four headless flights were repeated on `9edaa84` after integrating
the camera-cut fix and terrain point-light shadows. In quarter/full/full/quarter
order, wall-clock 1% lows measured 228.37 / 124.01 / 123.54 / 231.09 fps.
The corresponding total GPU p99s were 3.090 / 7.272 / 7.305 / 3.105 ms.
Full-rate primary tracing took 5.494 and 5.402 ms p99 and exceeded 4 ms in
all 7,760 measured full-rate frames. All 29 release shader modules matched
the integrated source. These runs used the default beam setting (off).

On `43b95c1`, the opt-in `--beam` query checks how far a ray can start
from the eye while staying in empty space. The previous tile-corner
estimate lost 154 foreground pixels on a 321×181 thin-post fixture. The
replacement matched all eight full and sparse material images in the
fixture, and 49,738 primary rays used a positive start on its moving frame.
Run `cargo test -p voxel-scene --test beam -- --ignored --nocapture` to
repeat the check.

Four more 1440p Alpine flights used the same full-rate command below, in
beam off/on/on/off order. Wall-clock 1% lows were 123.96 / 123.32 / 124.09 /
124.37 fps. Total GPU p99 was 7.252 / 7.360 / 7.315 / 7.221 ms. In the two
off/on endpoint comparisons, 0.102–0.108% of pixels differed by more than
8/255 in a colour channel. Repeats with the same setting differed at
0.106–0.109%. The option stays disabled by default.

A private Gamescope Wayland Play cross-check used ordinary game
presentation at each fixed rate, with a three-second warmup and a
twelve-second capture. Both runs selected 2560×1440 five-image MAILBOX.
On the Ryzen 7 9800X3D, the host preparation, uploads and command
recording together took 0.183/0.859 ms median/p99 at full rate and
0.115/0.258 ms at quarter rate. Waiting for the preceding GPU frame
took 6.489/9.630 ms and 2.788/3.140 ms, respectively. Full-rate GPU
passes reached 7.319 ms p99 and wall reached 10.803 ms (92.57 fps
1% low). Quarter reached 2.980 ms GPU and 3.545 ms wall (282.06 fps
1% low). Each presentation figure comes from one private run.

At the final moving frame of the ordinary streaming flight, a quarter
capture differed from a full-rate reference by 6.277–6.279/255 mean
pixel error across all four pairings. Each pixel's error is the largest
absolute difference among its RGB channels. The error exceeded 8/255
at 24.72–24.73% of pixels. The two full-rate runs differed at this level
at 0.126% of pixels, and the quarter-rate repeats at 0.063%.

A second comparison captured eight successive moving frames (320–327)
with the world held fixed and all effects enabled. The quarter-rate
picture differed by over 8/255 at 24.57% of pixels against either
full-rate repeat. The full-rate repeats differed at 0.332% of pixels.
Averaged across RGB channels, the quarter-to-full absolute error was
4.374/255 and the full-repeat error was 0.101/255. Across the seven
transitions, the absolute difference between the two captures' signed
frame-to-frame colour changes averaged 3.572/255, with 0.075/255
between the full-rate repeats.

The following command runs inside `nix develop` from the checkout root.
All 29 modules in the measured release matched `6fa7b00`. Its SHA-256
after `strip --strip-debug` was
`43cd84961ba6237fd7e56b75ee2d2040a54466590701f84df68292396efc3906`.

```bash
out=$(mktemp -d)
bin=./target/release/voxel
python3 tools/measure/verify_shaders.py "$bin"
scene=(--scene assets/scenes/alpine/alpine.scene.ron --width 2560 --height 1440
       --full-start --path bench:40@300)
for tag in quarter1 full1 full2 quarter2; do
    case "$tag" in full*) rate=--no-cb ;; quarter*) rate=--quarter ;; esac
    LV_FRAME_TIMES="$out/$tag.csv" "$bin" "${scene[@]}" "$rate" --frames 4200 \
        --out "$out/$tag.png" >"$out/$tag.log" 2>&1
done
python3 - "$out" <<'PYTHON'
import csv, sys
from pathlib import Path
for label in ("quarter1", "full1", "full2", "quarter2"):
    with (Path(sys.argv[1]) / f"{label}.csv").open() as f:
        rows = list(csv.DictReader(f))[320:]
    def p99(field):
        return sorted(float(row[field]) for row in rows)[int(0.99 * len(rows))]
    print(label, "trace/GPU/wall p99 ms", p99("trace"), p99("total"), p99("wall_ms"),
          "wall 1% low fps", round(1000 / p99("wall_ms"), 2))
PYTHON
```

To capture the moving reference using the same `scene`, `bin`, and `out`
variables, run the following separately from the timing flights. The
built-in image comparison reports the largest channel error per pixel.
It exits nonzero when any pixel exceeds the tolerance.

```bash
for tag in full_a quarter full_b; do
    case "$tag" in quarter) rate=--quarter ;; *) rate=--no-cb ;; esac
    LV_SEQ="$out/$tag:1:320" "$bin" "${scene[@]}" "$rate" --no-stream --frames 328 \
        --out "$out/$tag.png" >"$out/$tag.log" 2>&1
done
"$bin" --diff "$out/full_a_00320.png" "$out/quarter_00320.png" 8
```

#### Four-row tile order

The experiment at `410a944` dispatched full-rate 32×32 ray tiles in
four-row bands to bring nearby parts of the world tree closer together
in execution order. Each tile kept its original rays and their Morton
order. The comparison used the same 4,200-frame streaming flight and
dropped the first 320 frames. Both release binaries matched all 29
shader modules of their respective checkouts. The 1279×719 material
images after 320 frames matched in every pixel.

| Full-rate trial | Trace median ms | Trace p99 ms | GPU passes p99 ms | Headless wall 1% low fps |
| --- | ---: | ---: | ---: | ---: |
| Original | 4.857 | 5.395 | 7.258 | 124.04 |
| Four-row bands | 4.841 | 5.339 | 7.242 | 123.81 |
| Four-row bands | 4.862 | 5.405 | 7.245 | 122.82 |
| Original | 4.888 | 5.664 | 7.350 | 121.99 |

Across matching camera frame numbers, the bands saved 0.020 ms of
median trace time and 0.018 ms of total GPU time. The first control had
a lower trace p99 than the second banded run. Both trial wall lows fell
inside the control range. Production retains the original tile order.

#### Empty child groups in the 64-way primary walk

The shipping walk can cross an empty 2×2×2 octant of a node in one step.
Two experiments started from `a5a6ba3` and used the two existing 32-bit
occupancy words. The half-layer variant (`1482d1d`) joined four empty
octants into a 4×2×4 box and stepped to its first ray exit. The directional
variant (`5cfe522`) kept cubic exits. It skipped to the whole node's
boundary if every occupied child was behind the ray on the vertical axis.
Both changed the primary trace only and ran the extra mask test after the
existing octant test had succeeded.

The counts on the 100-frame Alpine diagnostic were 24.3 iterations per
ray for the original walk, 23.6 for the half-layer, and 24.0 for the
directional variant. All three traced 3,686,400 primary rays per frame,
with 11.1 descents, 5.1 levels climbed and 48% active lanes.

| Full-rate Alpine flight in order | Trace median ms | Trace p99 ms | GPU passes p99 ms | Headless wall 1% low fps |
| --- | ---: | ---: | ---: | ---: |
| Original | 4.834 | 5.350 | 7.042 | 121.63 |
| Half-layer | 4.916 | 5.611 | 7.343 | 121.07 |
| Half-layer | 4.944 | 5.660 | 7.335 | 119.46 |
| Original | 4.889 | 5.424 | 7.293 | 118.62 |
| Directional | 4.926 | 5.638 | 7.348 | 116.02 |
| Directional | 4.942 | 5.737 | 7.405 | 119.02 |
| Original | 4.879 | 5.393 | 7.231 | 118.56 |

The middle control closes the first ABBA series and opens the second.
For each of the 3,880 measured frame numbers, the mean of the two
candidate trace times was compared with the mean of the two controls.
The half-layer added 0.067 ms at the median and was slower at 97.1% of
frame numbers. The directional variant added 0.050 ms and was slower
at 97.0%. The normal renderer retains the existing octant walk.

At 1279×719 on the moving flight, the original material view repeated
exactly. The half-layer changed eight of 919,601 output pixels and the
directional variant changed one, each by 1/255. The separate depth
diagnostic at `7b904ef` copied the renderer's R32F primary-ray image
before tone mapping. With simulation and effects disabled, the stored
depth words matched the corresponding original for every pixel of four
views (1,549,092 comparisons per candidate). These were moving Alpine
(1279×719, frame 319), a grazing lake strafe (769×433, frame 95), and
the glass/rod/wall fixture at its usual origin and translated by
(+204800, 0, −204800) m (513×289, frame 31). The latter two comparison
pairs include 132,885 and 132,867 surface hits. Depth words reserve the
lowest bit for the renderer's gas mask.

The timing commands and percentile calculation are in the full-rate
section above. Use `--no-cb` for every flight and save the executable
after each build, then pass its matching checkout to
`tools/measure/verify_shaders.py`. All three releases matched 29/29
modules. The stripped SHA-256 prefixes for original, half-layer and
directional binaries were `4fed8d9ac4ed`, `b9db7fd595db` and
`fc2a137c3e82`. The counts used `--debug 2 --no-stream --frames 100`.
The material captures used `--debug 8 --no-stream --frames 320 --width
1279 --height 719` on the same path.

#### RTX ray queries against occupied subtrees

The private Vulkan benchmark at `c5c78f9` captured all 3,686,400 ray starts,
the exact camera and all primary depths at frame 319 of the full-rate Alpine
flight on an RTX 2080 SUPER (NVIDIA 595.71.05). The capture used `4ead080`,
whose executable matched all 29 shader modules. Both the 63,594,649-node
near tree and the 43,452,725-node far tree came from the ordinary 2560×1440
world cache. Streaming, effects and simulation were disabled for the matching
captures. The material array was placed in host memory to fit the available
VRAM. The timing table below measures a separate compute program with
device-local geometry, output and temporal-start buffers.

Each box covers an occupied near subtree. Within 2,048 m of the flight
anchor the boxes refine to the size shown, or stop on an earlier terminal
node. Outside this corridor they use a 1,024 m target. The query stops
at the near-root exit, content ceiling, standard near/far handoff or
coarse-LOD limit, whichever comes first. A ray already inside a box has
zero newly established travel there. The eye was inside both the 256 m
and 64 m covers. Repeating their ray queries from the eye improved zero
starts on this frame. The table starts each hardware query at the existing
temporal bound instead.

| Local target | Boxes | BLAS / scratch MB | Full BLAS build ms | Ray control / scheduled query ms | Rays advanced >1 voxel | Median gain on those rays |
| --- | ---: | ---: | ---: | ---: | ---: | ---: |
| 256 m | 6,703 | 0.26 / 0.51 | 0.293 | 0.376 / 0.714 | 0.001% | 3.77 m |
| 64 m | 13,935 | 0.53 / 1.06 | 0.348 | 0.317 / 0.684 | 5.639% | 5.91 m |
| 16 m | 156,138 | 5.92 / 11.89 | 0.824 | 0.318 / 0.748 | 7.253% | 5.68 m |
| 4 m | 3,375,767 | 127.86 / 257.09 | 13.271 | 0.317 / 0.952 | 26.174% | 4.34 m |

The control computes a direction, reads the recorded start and writes one
float per pixel. Each dispatch median uses 64 timestamped runs after 16
warmups. Query cost above that control was 0.431 ms at 16 m and 0.635 ms
at 4 m. Comparing all outputs to the stored R32F depths found zero new
starts beyond the observed surface in all four captures.
One original temporal start already exceeded its observed hit. The 16 m
outputs repeated bit for bit with the Vulkan validation layer enabled.

For the 4 m cover the AABB input occupied another 81.02 MB. Splitting it
into 1,024 m regions produced 30 local groups and one coarser exterior
group. The largest local group contained 232,312 boxes. Its GPU rebuild
took 1.040 ms median, with 8.80 MB of structure and 17.69 MB of scratch.
The exterior group took 0.436 ms. A TLAS with the same 31 regional bounds
took 0.063 ms to build and 0.011 ms to refit at fixed topology and bounds.
These are GPU-command times for this scene. CPU extraction, uploads,
no-change detection, a hard per-frame edit budget and publication of new
geometry alongside the correct SVO generation are additional streaming work.

#### Replaying subtree bounds in the actual primary walk

An offline replay installed the exported hardware bounds into the ordinary
ray list on frame 319 only. The scheduler kept its existing gaps and only
raised starts in plain primary tiles. The original control went through
the same buffer and scheduler operation. The `56dea48` control alternated ordinary and candidate starts in the same
command buffer and timestamped each plain primary dispatch. Of 64 dispatches
in ABBA order the first eight warmed up the GPU. Each of the 14 remaining
quartets supplied one paired difference, averaging its two controls and
its two candidates. These timings exclude scheduling and production of the
starts. Commands and extraction code are available at `e870c8e`.

| Start replay | Original walk median ms | Candidate walk median ms | Median paired difference ms |
| --- | ---: | ---: | ---: |
| Original replayed as candidate | 8.653 | 8.622 | -0.034 |
| 16 m boxes | 8.704 | 8.627 | -0.050 |
| 4 m boxes | 8.639 | 8.591 | -0.048 |
| Observed hit minus 1 m | 8.611 | 7.204 | -1.398 |

| Input on frame 319 | Iterations per ray | Descents | Descents before first step | Levels climbed | Lanes active |
| --- | ---: | ---: | ---: | ---: | ---: |
| Original temporal start | 22.8 | 10.4 | 4.7 | 4.6 | 48% |
| 16 m boxes | 22.8 | 10.4 | 4.7 | 4.6 | 48% |
| 4 m boxes | 22.5 | 10.3 | 4.7 | 4.5 | 47% |
| Observed hit minus 1 m | 11.4 | 6.8 | 5.2 | 1.0 | 76% |

The 4 m query advanced 26.174% of the rays by more than one voxel, but
removed just 0.3 traversal iterations per ray on average. As an
optimistic offline reference, the separate recorded primary depth gave
each ray a start one metre in front of its observed hit, clipped at the
ordinary 17.96 km near/far handoff. This removed half the iterations and
increased active lane occupancy by 28 percentage points. Initial descents
still averaged 5.2. A start that accurate has to be found within the frame
budget before these potential savings can translate into throughput.

All 3,686,400 stored depth words matched the original when replaying either
hardware bound and the saved-hit reference. The 16 m and 4 m material
views at 2560×1440 matched the original in every output channel. A separate
run of the standalone 16 m query with Vulkan synchronization validation
enabled reproduced both bound buffers bit for bit and emitted zero
synchronization diagnostics.

The desktop's reported spare video memory fell to 1.25 GB during this
series. A normal device-local replay ran out of memory. The RTX control
above instead placed the SVO nodes, materials and normals in host-visible
memory at `abde626`. It kept the complete 2560×1440 renderer and both
unchanged world trees on the original GPU. Earlier fully device-local
production flights measured about 4–5 ms for the primary stage; these
host-backed walk times cannot establish an equivalent frame-time saving.

A separate opt-in control at `8f7fe77` enabled the driver's Vulkan
pageable device-local memory feature. On this same full geometry it could
request all of the normal device-local world allocations and finish the
320-frame run. On frames 32–318 the median GPU frame was 286.315 ms
and p99 was 368.631 ms. The original control depth matched bit for bit.
This establishes a startup route under pressure. The timing cost under
pressure makes it unsuitable for qualifying the target. [Vulkan pageable
device-local memory](https://docs.vulkan.org/refpages/latest/refpages/source/VK_EXT_pageable_device_local_memory.html)

The measured walk savings for the two hardware covers were each about
0.05 ms, close to the 0.034 ms null-control difference. The standalone
queries added 0.431 and 0.635 ms above their ray-generation and I/O
control. The portable SVO walk remains the production path. An end-to-end
streaming flight with device-local resident trees, a different camera or
active sway would require fresh validation and timing. This experiment
demonstrates the value of locating a much tighter surface interval on the
captured frame. It establishes no 250 FPS result.

### Fullscreen present-stage control

A second 2560×1440 five-image MAILBOX series on the same RTX 2080 SUPER used
`8b96c49`, a corrected clear-to-blit dependency for letterboxed output, and
four separate eight-second measurements after the three-second warmup.
All four rendered the fixed-quarter Alpine benchmark. The diagnostic
stage change waited on the swapchain acquire semaphore at BLIT|CLEAR. The
normal path waited at ALL_COMMANDS.

| Trial | Stream/effects/simulation | Acquire stage | Frames | Average fps | 1% low fps | Frame p99 ms | GPU p99 ms |
| --- | --- | --- | ---: | ---: | ---: | ---: | ---: |
| 1 | On | Normal | 2,185 | 273 | 225 | 4.44 | 3.49 |
| 2 | Off | Normal | 2,462 | 308 | 251 | 3.99 | 3.25 |
| 3 | On | BLIT and CLEAR | 2,184 | 273 | 216 | 4.64 | 3.50 |
| 4 | On | Normal | 2,187 | 273 | 224 | 4.46 | 3.51 |

Subtracting timed GPU passes from wall time reveals a recurring peak about
every 171 frames in all four captures. Sampling at an interval of 512/3
frames at a fitted phase gave median residuals of 2.05–2.36 ms, compared
with 0.38–0.47 ms for all samples. The same analysis on 23,584 settled
headless yard frames gave 0.35–0.37 ms at every phase. The source of the
fullscreen peak remains unverified. The shipped semaphore wait stays at
ALL_COMMANDS.

## Grounded character steps

Run `nix develop -c cargo test --release -p voxel-scene --test character_stairs measure_grounded_voxel_step_cost -- --ignored --nocapture`. The benchmark reads the authored stair scene, warms the collision cache for 2,000 controller ticks, then measures 12,000 ticks at 250 Hz. It repeats the cases in reverse order. The stair route had 191 rises or drops in each measured pass.

| Grounded motion | Maximum step | CPU p50, µs | CPU p99, µs |
| --- | ---: | ---: | ---: |
| Flat, walking | 0 m | 0.320 | 0.410–0.430 |
| Flat, walking | 0.25 m | 0.330 | 0.420 |
| Ascending and descending authored treads | 0.25 m | 0.480–0.489 | 0.860 |
| Pushing against a tall wall | 0 m | 0.170 | 0.210 |
| Pushing against a tall wall | 0.25 m | 1.620 | 1.960 |

These December 11, 2026 measurements cover one player's CPU movement update with warm collision data. The wall case includes checking clearance for four possible voxel rises. The Alpine integration test separately checks a natural one-voxel rise at X=30,112.054 m, Z=30,774 m.

## Yard edit layers

`voxel-scene`'s ignored `time_one_and_two_nonempty_edit_layers` test measures a full CPU build of the shipped yard at generation angle 0.004, followed by three camera moves from the spawn to the pond, northeast and back. Each move drains streamer packets until settled. One case puts the pit and water shapes in the same file. The other stores the exact same shapes in separate nonempty layers. The test compares every initial node, material and packed normal byte and checks for streamer capacity misses.

On the Ryzen 7 9800X3D, two runs with five samples per case after warm-up gave these elapsed times. The test alternated which case ran first. Other release builds shared the host during these measurements.

| Nonempty edit layers | Full build median (range), ms | Three camera moves median (range), ms |
| --- | ---: | ---: |
| 1 | 240 (118–972) | 1,286 (1,279–2,526) |
| 2 | 295 (113–1,173) | 1,341 (1,054–2,148) |

The spread limits how precisely these runs isolate the second layer's overhead. In a separate run with the normal idle-priority streamer and unrestricted CPU affinity, the last three paired samples were 117.0–117.7 ms versus 115.9–118.0 ms for the build and 1,274–1,276 ms versus 1,267–1,272 ms for streaming. These times cover loading and streaming work across multiple frames.

Reproduce the table inside `nix develop` on a Linux machine with CPUs 6 and 7 available. Run the command twice for ten timed samples of each configuration.

```sh
RAYON_NUM_THREADS=2 LV_GEN_THREADS=2 LV_NO_SCHED_IDLE=1 taskset -c 6,7 nice -n 10 \
  cargo test --release -p voxel-scene --test yard_pond time_one_and_two_nonempty_edit_layers -- --ignored --nocapture
```

## Cached yard placement uploads

Run `RAYON_NUM_THREADS=4 nix develop -c python3 tools/measure/placement_overlay.py`
from a release build. The script adds 1,000 and 100,000 scattered posts to
copies of the shipped yard under `LV_SCRATCH`, keeps the archived pond, warms
the shared procedural cache and measures a stationary 2560×1440 headless
quarter-rate camera. Simulation is disabled. The CSV records each frame's
wall duration, GPU timestamps, rebuilt region count and pending upload bytes.
The first frame includes pipeline setup. The upload sample starts on the
second frame and includes the frame on which the final rebuild settles.

RTX 2080 SUPER, 2026-12-11, before upload compaction:

| Posts | Regions | Settled frame (zero based) | First frame wall/GPU ms | Upload wall/GPU p99 ms | Steady wall/GPU p99 ms |
| ---: | ---: | ---: | ---: | ---: | ---: |
| 1,000 | 1,044 | 7 | 26.53 / 8.50 | 15.44 / 13.12 | 3.21 / 1.44 |
| 100,000 | 3,930 | 315 | 4.38 / 1.30 | 19.82 / 2.88 | 2.10 / 1.45 |

At 100,000 posts the longest upload frame took 22.83 ms wall and 1.34 ms of
timed GPU passes. The two steady samples cover 5,992 and 23,684 frames.

Worker-side packet compaction in `4734dda` sorts and combines writes before
the render thread records the Vulkan copies. The following runs used the
same camera, 6,000 frames for 1,000 posts and 24,000 frames for 100,000.
Both upload paths rebuilt 1,044 and 3,930 regions respectively and reached
the streamer's settled state. The repeat pair ran alongside release builds.

| Run | Posts | Frames through settling, excluding first | Upload wall p99 ms | Steady wall p99 ms | Steady GPU p99 ms |
| --- | ---: | ---: | ---: | ---: | ---: |
| Original, first | 1,000 | 7 | 15.44 | 3.21 | 1.44 |
| Packed, first | 1,000 | 115 | 2.23 | 1.92 | 1.34 |
| Original, repeat | 1,000 | 1,478 | 5.00 | 6.46 | 1.20 |
| Packed, repeat | 1,000 | 1,052 | 5.43 | 6.20 | 1.20 |
| Original, first | 100,000 | 315 | 19.82 | 2.10 | 1.45 |
| Packed, first | 100,000 | 323 | 2.40 | 3.21 | 1.46 |
| Original, repeat | 100,000 | 3,201 | 9.21 | 5.56 | 1.44 |
| Packed, repeat | 100,000 | 2,710 | 7.51 | 5.33 | 1.44 |

In the 100,000-post scene, selecting upload frames with at least 4 MiB of
queued copies isolates the largest batches. In the first run, both paths
had 40 such frames. Median / maximum wall time fell from 7.04 / 22.83 ms
to 2.03 / 2.43 ms. In the repeat with CPU contention the original had 41
samples at 10.08 / 84.83 ms, and the packed path had 38 at 2.96 / 8.52 ms.
Medians average the two middle samples for even counts. Full-frame wall
p99 in the packed repeat exceeded the 4 ms budget during upload and after
settling. These are headless CPU/GPU frame intervals on a stationary yard.
The fullscreen Alpine flight measures the user's 250 fps floor with travel,
simulation and presentation active.

The Vulkan synchronization gate uses the same stationary 100,000-post scene,
`LONGVOXEL_VALIDATE=1`, and a `vk_layer_settings.txt` containing
`khronos_validation.validate_sync = true` in `VK_LAYER_SETTINGS_PATH`.
The installed Khronos validation layer (1.4.363) reported ten
`SYNC-HAZARD-WRITE-AFTER-WRITE` errors in the old uploader on `33a4c19`.
The first 1,000-frame sleep-priority check of the integrated uploader ended
before any packet arrived. The full check on `464e8f7` used 6,000 frames
and `LV_NO_SCHED_IDLE=1`. All 3,930 region rebuilds settled at frame 338,
the pending upload reached 62,504,405 bytes, and the enabled layer reported
zero validation errors. A separate 1,000-frame run with the default worker
priority also settled all 3,930 regions at frame 313. The CPU mirror checked
the streamed tree against a fresh build, including reachable node records,
material bytes and packed normals at 0, 1,000 and 100,000 extra placements.

## Body-to-body sunlight

Each frame the body bounds hierarchy finds which casters can reach a
receiver along the sun direction. A receiver with one possible caster
tests its posed voxels directly. Multiple candidates use the hierarchy
and stop on the first opaque voxel. The direct and reflected body shaders
share the query. It runs only on sunlit faces, excludes the receiver, and
uses the current geometry independently of the cached terrain lighting.
Shadows are sampled at the centre of each visible voxel face. Moving
prefabs retain the same coarse voxel representation used for their image.

The real Vulkan fixture places its camera, terrain, and nearby rigid
bodies at both signed 204.8 km sites. An independent CPU ray/box oracle
predicts the shadow of a rotated L-shaped voxel model, including
its missing quadrant. At both sites, 340 receiver voxels were dark in the
first pose, 342 after moving, and 679 for two casters. All sampled voxels
agreed with the oracle, including 199 rays through the holes in the two
casters. Rotating the receiver agreed on all 2,037 sampled faces, 344
of them shadowed. The next frame after removal restored all 2,160 samples.
A transparent caster and a body in the terrain wall's existing shadow
added zero dark samples. The previous renderer at `9e8e0af` darkened
zero of the 340 expected initial samples. The release matched all 27 shader
modules. Only the body fragment shader and the body-aware water shader
changed. The fixture, the water-reflection regression and a 160-frame yard
run with three simulated bodies passed Khronos synchronization validation.

The 2560×1440 quarter-rate fixture timed 200 steady frames per case on
the RTX 2080 SUPER. Cells show two runs in milliseconds. The crowd had a
receiver, two nearby casters and 125 off-axis bodies.

| Bodies | Original body pass p50 | Body shadows p50 | Original full GPU p99 | Body shadows full GPU p99 |
| --- | ---: | ---: | ---: | ---: |
| Empty after removing the crowd | 0.000 / 0.000 | 0.000 / 0.000 | 1.473 / 1.472 | 1.464 / 1.474 |
| Receiver alone | 0.163 / 0.163 | 0.163 / 0.163 | 1.653 / 1.683 | 1.905 / 1.894 |
| One caster and receiver | 0.174 / 0.174 | 0.192 / 0.191 | 1.666 / 1.665 | 2.541 / 1.679 |
| 128 bodies | 0.184 / 0.184 | 0.253 / 0.253 | 1.669 / 1.685 | 1.736 / 1.750 |

On the CPU, the additional candidate selection took a median 3.05 µs
for 128 scattered bodies and 420.50 µs for the renderer's 4,096-body
limit. The corresponding p99s were 3.46 and 485.45 µs. Scenes with
many overlapping casters can require more voxel queries per receiver. This CPU timing
uses an already built hierarchy. The table measures the fixture's GPU
time. The fullscreen benchmark measures presentation and the 250 fps
1% low target.

```sh
cargo test --release -p voxel-engine --lib bodies::bounds::tests
cargo test --release -p voxel-engine --lib time_sun_candidate_selection -- --ignored --nocapture
cargo test --release -p voxel-scene --test body_sun_shadows -- --ignored --nocapture --test-threads=1
```

Run inside `nix develop`. Set `LV_BODY_SHADOW_IMAGES` to save the
individual poses and controls. Use the Khronos synchronization settings
documented above for the image test. Run the timing test separately with
validation off.

## Point-light shadows between moving bodies

At both signed 204.8 km sites, the Vulkan test compares each visible
receiver voxel with an independent CPU ray from its face to the lamp.
A posed L-shaped caster shadowed 780 of 780 expected voxels. Moving the
lamp and adding a second caster shadowed 1,351 of 1,351. Rotating the
receiver shadowed 791 of 791. Light reached the receiver through the
model holes and glass, and past a caster placed behind the lamp. Removing
the casters restored all 2,160 samples on the following frame. Switching
off the last lamp and switching it on again changed the receiver on each
next frame. The control shader darkened zero of the expected 780 voxels.

The shader uses a sunlight-only pipeline when the scene has no point
lights. These are two 200-frame runs per build in the 2560×1440 headless
body room on the RTX 2080 SUPER. Each cell gives the two median body-pass
times in milliseconds. The crowd has 128 bodies including the receiver.

| Lights and bodies | Before point-light shadows | With point-light shadows |
| --- | ---: | ---: |
| Sun, one caster and receiver | 0.190 / 0.191 | 0.179 / 0.178 |
| Sun, crowd | 0.252 / 0.252 | 0.234 / 0.234 |
| Point light, one caster and receiver | 0.201 / 0.201 | 0.250 / 0.250 |
| Point light, crowd | 0.216 / 0.216 | 0.326 / 0.326 |

With the point light and crowd, whole-frame GPU p99 went from
1.706 / 1.712 ms to 1.868 / 2.382 ms. To reproduce the point-light timing
inside `nix develop`, run the following with Vulkan validation disabled.

```sh
LV_BODY_POINT_BENCH=1 cargo test --release -p voxel-scene --test body_sun_shadows body_shadow_gpu_times -- --ignored --nocapture
```

## Moving voxel bodies in water

The terrain mirror cache contains world-tree hits. The water shader now
tests the current pose of opaque voxel bodies before shading its terrain
or sky sample. A bounding-volume hierarchy skips groups of bodies. Only a
ray that hits body voxels needs a terrain occlusion query. The renderer
keeps the body sample out of the terrain cache so an old pose cannot
reappear from a cached hit. Each resampled water pixel can replace its
previous body colour immediately.

The test room contains a red L-shaped body above dark water. At
2560×1440, after a 48-frame translation and rotation, the direct and
reflected centroids moved 577.5 and 556.0 pixels respectively. The old
renderer at `d61bf57` drew 56,178 red pixels in the initial direct view
and zero in the reflection. The new renderer drew 73,664 red reflection
pixels in that pose and 69,312 after movement. The missing quadrant of
the L appeared on the expected side in both views. Removing the resting
body cleared all 69,312 pixels within four quarter-rate frames. Closing
an opaque shutter across the reflection ray or replacing the water with
solid floor left the direct body visible and cleared the reflection.

RTX 2080 SUPER, quarter-rate at 2560×1440, two runs of each build. Each
cell gives the result of both runs, in ms. Each condition rendered 128
frames and measured the last 80 with GPU timestamps.

| Room condition | Original shade p50 | Body reflections shade p50 | Original full GPU p99 | Body reflections full GPU p99 |
| --- | ---: | ---: | ---: | ---: |
| Empty after removal | 0.438 / 0.441 | 0.441 / 0.443 | 3.533 / 3.553 | 4.300 / 3.550 |
| One visible moving body | 0.440 / 0.442 | 0.650 / 0.649 | 3.709 / 4.147 | 4.683 / 3.926 |
| One visible, 127 off-axis | 0.438 / 0.442 | 0.705 / 0.705 | 4.438 / 4.408 | 3.982 / 4.867 |
| Solid floor with body | 0.302 / 0.303 | 0.382 / 0.382 | 2.226 / 2.230 | 2.817 / 3.053 |

The GPU-only room p99 exceeded 4.00 ms on some runs. The separate empty
Alpine flight used the 1,200-frame quarter-rate command above with
`--path bench:40@300 --no-stream --no-effects --full-start`. For the
last 900 frames, in baseline/candidate/candidate/baseline order, median
shade was 0.113 ms in all four, and median full GPU time was
2.603/2.611/2.611/2.615 ms. Mean colour difference was 0.0240/255
between builds and 0.0238/255 between baseline repeats. Windowed
presentation has its own benchmark above.

The 640×400 fixture and 300-frame 1440p yard run with two simulated
bodies passed Khronos synchronization validation. Independent compilation
found all 27 shader programs inside the release executable at `cc77a77`,
including `shade_bodies.comp.spv`, `resolve_bodies.comp.spv`, and the
byte-identical original `shade.comp.spv` and `resolve.comp.spv` for the
empty scene. These commands repeat the bounds and GPU tests from the
repository root.

```sh
nix develop -c cargo test --release -p voxel-engine --lib bodies::bounds::tests
nix develop -c env LV_BODY_REFLECTION_1440P=1 cargo test --release \
  -p voxel-scene --test body_reflections -- --ignored --nocapture
```

Set `LV_BODY_REFLECTION_IMAGES` to a directory to save each fixture
image. Use the validation settings from the preceding section to check
synchronization separately from timing.


### Atmosphere lighting at the eye

The renderer computes sun irradiance and the two atmospheric densities at the
camera once per frame. The CPU sky integral reuses the Fibonacci directions and
air masses. Against the preceding implementation, 8,192 combinations of sun,
altitude, haze and intensity matched bit-for-bit in all 98,304 RGB components.
In two alternating pairs of 12,000 evaluations on the Ryzen 7 9800X3D, the
median fell from 4.85–4.86 µs to 2.34–2.37 µs per call.

Two fixed-world 4,200-frame RTX 2080 SUPER Alpine flights per build at native
1440p gave mean shading times of 0.117 ms before and 0.114–0.115 ms after.
Whole GPU frame p99 was 2.683/2.698 ms before and 2.694/2.692 ms after
over the last 3,150 frames of each flight. Both binaries matched all 25
shader modules in their respective source trees. Repeating the original
flight gave a mean RGB difference of 0.0385/255. Across builds it was
0.0385–0.0387/255. Other paired views covered a hazy sunset in the yard,
a clear noon and Alpine from 10,000 m altitude.

### Half-precision history rounding trial

A resolve variant rounded positive normal colours by adding ten dither bits
to the float32 significand and clearing its low thirteen bits. It used the
binary16 subnormal step below 2⁻¹⁴. On the fixed-world 1440p quarter-rate
flight, mean resolve time was 0.4932/0.4961 ms with the release rule and
0.4925/0.4926 ms with the trial. The four 4,200-frame runs used one diagnostic
executable that reported loading each selected module. An earlier invocation
without module overrides was excluded. The difference was within the spread
between control runs, so the release keeps its existing rounding rule.

## Checking the final frame before presentation

For a short visual check, set `LV_DUMP_FRAMES` to a fresh directory when
starting the windowed viewer. While `record` exists in that directory the
viewer copies each complete swapchain image, including game UI, before
presentation. Create the marker once the camera is ready. Remove it to stop.
Wait for the next two frames or exit the viewer normally so pending copies
finish. Use one take at one window size per directory.

```sh
# With the viewer running with LV_DUMP_FRAMES=/tmp/lv-take
touch /tmp/lv-take/record
# After a short take
rm /tmp/lv-take/record
python3 tools/measure/clip.py /tmp/lv-take /tmp/review.mp4 --fps 60
```

These are uncompressed RGBA8 frames (about 8 MB each at 1920×1080).
Watch free space and turn off frame dumps for timing runs. Writes are
synchronous once each in-flight slot's normal fence signals. The file name
gives the submission index, elapsed microseconds sampled when preparing the
copy and window dimensions. The encoder requires ffmpeg with libx264. It
uses the latest completed image for each timestamp. Add `--all-frames` to
inspect every source frame at a fixed playback rate. Neither mode combines
pixels from different frames.
