# Moving formations on Alpine terrain

On 12 December 2026 the RTX 2080 SUPER delivered a wall-clock 1% low
above 250 FPS over each 40-second run at the default adaptive rate and
at fixed eighth. Fixed eighth came close to the line during the pass
and mid-slope runs. Some four-second windows missed it. Fixed quarter
at eye height and full primary sampling on the ridge missed it outright.

These are viewer runs. The native 2560×1440 output includes streaming,
foliage, the near and far trees, water, lighting, character shadows and
temporal reconstruction. [Formations](../../docs/formations.md) describes
the 32,768 individually moving ECS units, fixed 60 Hz updates, routes,
collision and spacing. It includes the separate 45-second simulation
regression. This workload exercises forest transit. It doesn't include
combat AI, path replanning for every unit per frame or a full battle UI.

## Reproduce

Use a release build, six Rayon threads, warmed scene caches, and the
[private 500 Hz native Wayland setup](native-full-rate.md) with MAILBOX.
The simulation and normal streaming run through the benchmark warmup.
The bench starts timing after warmup. The approach starts moving in
warmup too. For the full-rate row use 20 seconds. The builds here were
`19caa28` and `65a05d6` (adds tripod and support for editor projections).

```sh
RAYON_NUM_THREADS=6 LV_PRESENT=mailbox LV_DUMP_LATENCY=flight.csv LV_DUMP_TIMES=passes.csv \
  target/release/voxel --view --fullscreen --width 2560 --height 1440 --full-start \
  --scene ridgeline --view-pos 45088,1850,12184 --bench-speed 2.75 --bench 40
```

| View | Scene | Extra flight flags |
|---|---|---|
| Approach | ridgeline | `--view-pos 45088,1850,12184 --bench-speed 2.75` |
| Trailhead | trailhead | default flight with elevation following |
| Tripod | trailhead | `--bench-tripod` holds the authored eye position and keeps yaw motion |
| Pass | switchback | `--view-pos 28828,1212,30800 --yaw 0 --pitch -12 --bench-agl 40 --bench-speed 8` |
| Mid-slope | switchback | `--view-pos 28828,1212,30800 --yaw 0 --pitch -12 --bench-agl 40` |
| Overhead | switchback | default |
| Ridge | ridgeline | default |

Auto seeks 280 FPS. It spent 89% of the Trailhead frames and 94% of
Pass and Mid-slope at sixteenth. It used eighth for the remaining frames
and all other auto runs. Append `--eighth`, `--quarter` or `--no-cb` to
hold eighth, quarter or full. These fractions describe fresh primary rays
per frame. The output resolution stays constant.

## Measurements

Submitted counts include warmup and are before per-pixel occlusion.
Peak detailed counts show how many used the near geometry path. The
pass exits the formation. The approach keeps all 32,768 in view through
110 m of travel. Separate depth checks with `crowd_terrain.py` observed
43,550 of 3,006,152 terrain hits at least 50 km away and a maximum
distance of 258.6 km on the ridge.

The wall p99 is the sorted frame interval at zero-based rank
`floor(0.99 × count)`. Its reciprocal gives the 1% low. GPU times cover
render passes. Four-second bins start at the first measured frame and
require over 500 samples. All recorded intervals count, including stalls.

| View | Rate | Submitted range | Peak detailed | Frames | Avg FPS | GPU p99 ms | Wall p99 ms | 1% low FPS | Worst 4s p99 ms | Over 4 ms |
|---|---|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| Approach | Auto | 32,768 | 0 | 18,283 | 457.04 | 2.479 | 3.1724 | 315.22 | 3.2044 | 0.06% |
| Approach | 1/8 | 32,768 | 0 | 17,721 | 443.0 | 3.201 | 3.7533 | 266.43 | 3.9519 | 0.536% |
| Trailhead | Auto | 15,946–17,510 | 1,968 | 17,941 | 448.49 | 2.489 | 3.3588 | 297.73 | 3.4809 | 0.084% |
| Trailhead | 1/8 | 15,946–17,511 | 1,970 | 15,836 | 395.86 | 3.088 | 3.7660 | 265.53 | 3.9450 | 0.24% |
| Tripod | Auto | 15,949–17,496 | 1,969 | 14,765 | 369.1 | 2.865 | 3.3042 | 302.65 | 3.4049 | 0.203% |
| Tripod | 1/8 | 15,946–17,501 | 1,970 | 14,901 | 372.51 | 2.881 | 3.3534 | 298.2 | 3.7603 | 0.262% |
| Tripod | 1/4 | 15,946–17,501 | 1,969 | 12,398 | 309.93 | 3.676 | 4.3653 | 229.08 | 4.4106 | 7.751% |
| Pass | Auto | 0–22,651 | 1,240 | 18,628 | 465.68 | 2.523 | 3.3056 | 302.52 | 3.6307 | 0.123% |
| Pass | 1/8 | 0–22,651 | 1,240 | 14,694 | 367.31 | 3.294 | 3.9829 | 251.07 | 4.3498 | 0.912% |
| Mid-slope | Auto | 22,638–27,547 | 1,187 | 16,778 | 419.43 | 2.986 | 3.6739 | 272.19 | 4.0366 | 0.381% |
| Mid-slope | 1/8 | 22,645–27,549 | 1,185 | 14,223 | 355.55 | 3.265 | 3.9631 | 252.33 | 4.0053 | 0.436% |
| Overhead | Auto | 32,768 | 0 | 18,533 | 463.3 | 2.377 | 3.0495 | 327.92 | 3.2815 | 0.081% |
| Overhead | 1/8 | 32,768 | 0 | 18,214 | 455.32 | 2.505 | 3.2407 | 308.58 | 3.4097 | 0.038% |
| Ridge | Auto | 32,768 | 0 | 18,375 | 459.37 | 2.490 | 3.1824 | 314.23 | 3.2253 | 0.049% |
| Ridge | 1/8 | 32,768 | 0 | 18,395 | 459.84 | 2.486 | 3.1803 | 314.44 | 3.2116 | 0.038% |
| Ridge | 1/4 | 32,768 | 0 | 15,118 | 377.91 | 2.999 | 3.8942 | 256.79 | 3.9486 | 0.245% |
| Ridge | Full | 32,768 | 0 | 4,220 | 210.95 | 5.583 | 6.3264 | 158.07 | 6.4655 | 99.976% |

## Retest after the docked editor and backdrop changes

The release built from the working tree for `dbb5793` matched 51 shader
modules. This retests the game viewport in fullscreen with the same
settings and machine as above. These are separate runs. Desktop load
varies, so a higher number here does not isolate an optimization.

| Path | Trace | Submitted | Peak detailed | Frames | Average FPS | GPU p99 ms | Wall p99 ms | 1% low FPS | Slowest 4 s p99 ms | Over 4 ms |
|---|---|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| Approach | Auto | 32,768 | 0 | 17,147 | 428.66 | 2.300 | 2.6971 | 370.77 | 2.7264 | 0.227% |
| Approach | 1/8 | 32,768 | 0 | 19,644 | 491.09 | 1.921 | 2.1416 | 466.94 | 2.2350 | 0.025% |
| Pass | Auto | 0–22,651 | 1,239 | 16,062 | 401.51 | 2.460 | 2.8749 | 347.84 | 2.9351 | 0.311% |
| Pass | 1/8 | 0–22,652 | 1,239 | 16,303 | 407.57 | 2.360 | 2.7851 | 359.05 | 2.9186 | 0.258% |
| Mid-slope | Auto | 22,639–27,547 | 1,186 | 15,263 | 381.55 | 2.358 | 2.7571 | 362.70 | 2.8608 | 0.321% |
| Mid-slope | 1/8 | 22,640–27,547 | 1,185 | 15,102 | 377.53 | 2.369 | 2.7697 | 361.05 | 2.9822 | 0.331% |

The adaptive approach spent 60% of frames at quarter and 40% at eighth.
The adaptive pass spent 14% at quarter, 75% at eighth and 11% at sixteenth.
Adaptive mid-slope stayed at eighth. Each run exchanged 2,582 or 2,583 ticks,
with exactly two waits above 100 µs and zero seeks. Every viewer exited
successfully. Gamescope exited 139 during teardown after each viewer closed.

Alpine without the formations measured 309.38 FPS 1% low on adaptive
(80% quarter), 404.83 at fixed eighth, 289.96 at fixed quarter, 147.51
at full and 310.23 on adaptive with a moving sun (88% eighth). Runs
lasted 40 s except quarter (12 s) and full (20 s). An interrupted eighth
run lacked a result and was repeated from the start.

## Ridgeline with 65,536 moving units

The release built for `f038615` matched all 52 shader modules. Use the
same fullscreen setup as above and `--scene ridgeline64 --full-start`.
These are measured frames after warmup on the same RTX 2080 SUPER.
The simulation advances every unit, including those outside the view.
Submission counts include units behind trees and hills. The depth test
controls which of those units contribute pixels.

| Path | Trace | Submitted | Peak detailed | Frames | Average FPS | GPU p99 ms | Wall p99 ms | 1% low FPS | Slowest 4 s p99 ms | Over 4 ms |
|---|---|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| Wide | Auto | 65,452–65,536 | 0 | 14,578 | 364.45 | 2.564 | 2.9713 | 336.55 | 3.0466 | 0.398% |
| Wide | 1/8 | 65,454–65,536 | 0 | 17,590 | 439.74 | 2.175 | 2.4046 | 415.87 | 2.4351 | 0.205% |
| Wide | 1/4 | 65,453–65,536 | 0 | 14,034 | 350.81 | 2.582 | 2.9882 | 334.65 | 3.3647 | 0.477% |
| Wide | Full | 65,453–65,536 | 0 | 8,341 | 208.50 | 4.570 | 4.9894 | 200.42 | 5.5212 | 99.976% |
| Round trip | Auto | 65,536 | 0 | 50,677 | 375.38 | 2.523 | 2.9232 | 342.09 | 3.0408 | 0.383% |
| Slope | Auto | 5,510–46,677 | 2,038 | 16,975 | 424.35 | 2.388 | 2.7832 | 359.30 | 2.8968 | 0.224% |
| Slope | 1/8 | 5,509–46,680 | 2,035 | 17,103 | 427.54 | 2.351 | 2.7671 | 361.39 | 2.8156 | 0.222% |
| Lighting | Auto | 41,649–65,536 | 0 | 12,875 | 321.85 | 2.884 | 3.3798 | 295.88 | 3.4772 | 0.544% |

| Path | Extra arguments | Adaptive frames at 1/4, 1/8, 1/16 |
|---|---|---|
| Wide | `--bench-speed 2.75 --bench 40` | 81%, 19%, 0% |
| Round trip | `--bench-speed 0.4 --bench 135` | 79%, 13%, 8% |
| Slope | `--view-pos 45250,1765,11960 --bench-speed 8 --bench-agl 21 --pitch -20 --bench 40` | 21%, 58%, 21% |
| Lighting | `--view-pos 45088,1850,12184 --bench-speed 8 --bench-agl 60 --pitch -12 --bench-sun --bench-lamp --bench 40` | 0%, 77%, 23% |

There were no simulation seeks. The round trip exchanged 8,282 ticks
through warmup and measurement, with ten waits above 100 µs. The 40 s
runs each exchanged 2,582 or 2,583 ticks with 2–15 waits above 100 µs.
One interrupted wide quarter run was restarted in full. All eight
measured viewers exited successfully before Gamescope teardown (139).

A separate settled depth capture with
`python3 tools/measure/crowd_terrain.py <output-dir> --double`
found 44,775 of 2,999,610 terrain hits at or beyond 50 km. The most
distant measured terrain was 258.6 km away. See the
[formation test](../../docs/formations.md) for checks on individual
trips, surface support and close passes.

### Retest after background mesh compilation

The release build of `b92b35b` matched 52/52 shader modules. I repeated
the same Ridgeline64 routes above at 2560×1440, using the same 2080 SUPER.
Time is the wall interval between frames. The round trip ran for 135 s.
Each other route ran for 40 s.

| View | Rate | Submitted | Peak detailed | Frames | Mean FPS | GPU p99 ms | Wall p99 ms | 1% low FPS | Worst 4s p99 ms | Over 4 ms |
|---|---|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| Round trip | Auto | 65,536 | 0 | 48,899 | 362.21 | 2.512 | 2.9124 | 343.36 | 3.0132 | 0.434% |
| Slope | Auto | 5,505–46,683 | 2,037 | 16,680 | 416.97 | 2.387 | 2.7464 | 364.11 | 2.7895 | 0.228% |
| Lighting | Auto | 41,624–65,536 | 0 | 13,288 | 332.18 | 2.963 | 3.4605 | 288.98 | 3.5389 | 0.549% |
| Wide | Full | 65,453–65,536 | 0 | 8,343 | 208.54 | 4.573 | 5.0061 | 199.76 | 5.4791 | 99.976% |

The round trip used quarter/eighth/sixteenth tracing in 94/6/0 percent
of frames, the slope 32/47/21 and lighting 0/62/38. No run skipped
ahead in the simulation. The viewers exited 0 and Gamescope exited 139
during teardown. Periodic logs in this build display the manual camera
speed of 40 m/s. The flight path uses the configured benchmark speed.
The speed report now follows that setting as well.

## Authoring a patrol in the full forest

The ignored `forest_change_one_route` regression changes the first
company's order to local X Z of 43 and 5 m. With 10 Rayon workers
and the optimized test profile it took 215 ms to replan the 65,536
units versus 4.211 s to rebuild from scratch. The shared plan reused
the 813,440-cell grid, the atlas and 61,440 paths. It produced the
same 670,414 segments, 60,256 detours and 8,790 relocations. Every
unit's position agreed exactly at ticks 0, 809, 3277, 4725 and 8100.

```sh
RAYON_NUM_THREADS=10 cargo test -p voxel-app --test forest forest_change_one_route -- --ignored --nocapture
```

In the live editor (1920×1080, quarter, six workers, synchronization
validation on) the same update published after 273 ms. A subsequent
undo/redo burst reused every path and published after 80 ms. A run
before map and path sharing took 8.27 s to publish the last worker's
result. These are background latencies, separate from frame times.

### Retest with region editing and shared patrol paths

Release `0d5ed8c`, same private 1440p fullscreen setup and routes as the
background mesh compilation retest. The round trip lasted 135 seconds.
Each other measurement lasted 40 seconds. The first round-trip launch
was interrupted before it reported frame statistics. All four completed
viewer processes returned success. Gamescope returned 139 on teardown
after each viewer closed.

| View | Rate | Submitted | Peak detailed | Frames | Mean FPS | GPU p99 ms | Wall p99 ms | 1% low FPS | Worst 4s p99 ms | Over 4 ms |
|---|---|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| Round trip | Auto | 65,536 | 0 | 48,836 | 361.74 | 2.522 | 2.9217 | 342.27 | 3.3115 | 0.426% |
| Slope | Auto | 5,510–46,678 | 2,037 | 16,560 | 413.98 | 2.391 | 2.7942 | 357.88 | 2.8564 | 0.260% |
| Lighting | Auto | 41,611–65,536 | 0 | 14,391 | 359.76 | 2.616 | 3.1166 | 320.86 | 3.1713 | 0.473% |
| Wide | Full | 65,453–65,536 | 0 | 8,345 | 208.61 | 4.566 | 4.9949 | 200.20 | 5.4493 | 99.988% |

Adaptive quarter/eighth/sixteenth shares were 93/7/0 percent on the round
trip, 31/48/21 on the slope and 0/7/93 with both lights moving.
The number of tick exchanges waiting over 100 µs was 11, 6, 5 and 10 in
table order, with zero seeks. All 65,536 units keep simulating on each
route. The camera and terrain determine how many are submitted. Nearby
actors use detailed geometry. The wide views exercise the posed atlas.

### Adaptive detail and fixed half tracing

The governor from `53541cc` can use full and half tracing when affordable.
Same release settings and 65,536-unit routes as above, 135 seconds for
the round trip, 40 for each shorter flight. Automatic mode targets 280
FPS. The renderer counts the actual submitted rates after warmup.
All four viewers exited 0. The private compositor returned 139 during
shutdown after the viewers had written the measurements.

| View | Rate | Submitted | Peak detailed | Frames | Mean FPS | GPU p99 ms | Wall p99 ms | 1% low FPS | Worst 4s p99 ms | Over 4 ms |
|---|---|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| Round trip | Auto | 65,536 | 0 | 49,146 | 364.04 | 2.525 | 2.9260 | 341.76 | 3.0143 | 0.433% |
| Slope | Auto | 5,511–46,677 | 2,038 | 16,751 | 418.75 | 2.614 | 3.0188 | 331.26 | 3.1014 | 0.269% |
| Lighting | Auto | 41,656–65,536 | 0 | 14,214 | 355.31 | 2.761 | 3.2640 | 306.37 | 3.4424 | 0.443% |
| Wide | Full | 65,453–65,536 | 0 | 8,347 | 208.66 | 4.572 | 4.9955 | 200.18 | 5.0827 | 99.988% |

Tick exchanges waiting over 100 µs numbered 11, 6, 5 and 7 respectively.
There were no seeks. Quarter/eighth/sixteenth shares were 92.2/7.8/0,
8.9/91.1/0 and 0/12.0/88.0 percent. The controller is sensitive to
bursts. A separate run before the FIFO fallback change spent 86.9% of
the slope at quarter and 54.5% of lighting at eighth, with 315.03 and
290.88 FPS respectively at the 1% low. The wide auto flight in that run
reached 333.97 with 99% at quarter.

Fixed rates provide a comparison independent of the governor. With the
renderer from `684d34a` over 40 seconds, wide at half reached 255.23
FPS at the 1% low (3.9181 ms, worst four seconds 4.2773 ms), slope at
half reached 216.84 (4.6117 ms), and lighting at eighth reached 287.26
(3.4812 ms). More stable detail under load and faster full-rate traversal
remain open goals.

## Live orders on the ridge

Use the same native 2560×1440 fullscreen path with `--scene ridgeline64
--view --fullscreen --full-start --bench 40 --bench-orders`. Append the
options for one row. Use the same cache preparation as above.

| Run | Additional arguments |
| --- | --- |
| Wide | `--bench-speed 0.4` |
| Slope | `--view-pos 45250,1765,11960 --bench-speed 8 --bench-agl 21 --pitch -20` |
| Lighting | `--view-pos 45088,1850,12184 --bench-speed 8 --bench-agl 60 --pitch -12 --bench-sun --bench-lamp` |
| Full | `--bench-speed 2.75 --no-cb` |

After the three-second warmup, drag-select over the moving units at
0.6 s, aim a rally at the centre of the terrain view at 1.1 s, translate
all ranks 8 m east and 5 m along Z at 3 s, and divert the first company
another 75 m by 33 m at 10 s. Halt it at 17 s, return it at 18 s, return
all units at 23 s and clear the selection at 29 s. The benchmark uses
the regular input queue, interpolated snapshot, voxel ray, worker, unit
illumination, selection highlighting and overlay. The low view brings
the detailed rigs into range. The high view exercises the distant poses
and forest traversal together. The number of walkers stays at 65,536.

At `b95c879` the 40-second results on the RTX 2080 SUPER were

| View | Rate | Submitted | Peak detailed | Frames | Mean FPS | GPU p99 ms | Wall p99 ms | 1% low FPS | Worst 4s p99 ms | Over 4 ms |
| --- | --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| Wide | Auto | 65,536 | 0 | 14,564 | 364.07 | 2.487 | 2.8811 | 347.09 | 2.9822 | 0.439% |
| Slope | Auto | 6,885–46,676 | 2,154 | 14,485 | 362.10 | 2.639 | 3.0654 | 326.22 | 3.2118 | 0.414% |
| Lighting | Auto | 39,273–65,536 | 0 | 14,010 | 350.22 | 2.759 | 3.2520 | 307.50 | 3.2907 | 0.464% |
| Full | Full | 65,308–65,536 | 0 | 8,379 | 209.45 | 4.553 | 4.9782 | 200.88 | 5.4059 | 99.988% |

Quarter/eighth/sixteenth shares were 99.0/1.0/0, 72.4/27.6/0 and
0/27.2/72.8 percent. All three adaptive runs displayed the requested
simulation tick on every measured frame. Full reused the prior pose
on six frames with a peak lag of one tick. All four runs finished with
zero pending routes and zero seeks. The full quality target remains open.

Time to route is a different measurement. The wide selection contained
18,898 units. Its first 128 assignments arrived 18 ms after issue on
the simulation thread. The subsequent army-wide translation superseded
3,794 outstanding routes. The first replacement batch took 16.2 ms.
All 65,536 translations and returns succeeded in each run. At the
eight-batch cap in this revision an army-wide order took about 1.08 s
to finish assigning. The lighting run's initial pointer rally could
not place 380 of 10,943 selected units near their reserved offsets.
They retained the old route. Destinations depend on camera timing and
selection, terrain and the bounds of the local walk map.

For an independent traversal check run `cargo test -p voxel-app --test
forest forest_player_orders -- --ignored --nocapture`. This verifies
distinct destinations, clearance, terrain support and speed during
an order, a diversion and a return while routing proceeds. It does
not measure presentation or require a GPU.

### Faster assignment

Repeating the same trials with 32 batches per tick and a 2.5 ms
budget checked between batches gave these results. Time in the last
two columns runs from issuing the plan on the simulation thread to
applying its final route. It excludes pointer processing, travel and
time until the last unit reaches its destination.

| View | Frames | Mean FPS | GPU p99 ms | Wall p99 ms | 1% low FPS | Worst 4s p99 ms | Over 4 ms | Translate ms | Return ms |
| --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| Wide | 14,536 | 363.37 | 2.492 | 2.8845 | 346.68 | 2.9194 | 0.440% | 281.7 | 267.4 |
| Slope | 13,932 | 348.28 | 2.746 | 3.1593 | 316.53 | 3.2026 | 0.445% | 266.6 | 268.2 |
| Lighting | 13,514 | 337.83 | 2.763 | 3.2598 | 306.77 | 3.3813 | 0.481% | 267.2 | 283.6 |
| Full | 8,350 | 208.73 | 4.565 | 4.9852 | 200.59 | 5.2555 | 100% | 299.4 | 267.5 |

All 65,536 translations and returns were accepted each time. The
simulation lagged by one tick on 4, 0, 4 and 1 measured frames and
never fell further behind. Wide and Slope each ran 99% quarter and
1% eighth. Lighting ran 45.5% eighth and 54.5% sixteenth. Slope reached
2,137 detailed walkers and submitted 6,878 to 46,676. Rate choices
differ from the preceding runs, so the change in FPS cannot be
attributed to the batch limit alone.

## Rally through the forest

The 65,536 walkers in `ridgeline64` have 112 m of additional navigation
coverage on every side. A right click at (884, 445) in a 1760×1050
editor, from the spawn view with the profiler dock open, reached ground
at (45114.5554, 1731.9375, 11730.5194) m. Before expanding the map,
5,391 unit destinations fell outside its usable area. Early arrivals
could also stop late arrivals permanently. The roster and the game
overlay count actual arrivals separately from completed route requests.

Run the two checks with `cargo test -p voxel-app --test forest -- forest_camp_rally --ignored --nocapture`
and `cargo test -p voxel-app --test forest -- forest_double --ignored --nocapture`.
These are simulation checks. The second also fills the render inputs.
The timings below use 60 Hz simulation steps.

- The click replay starts at tick 341. It assigns 1,024 routes per tick
  while the remaining walkers continue their original patrols. All
  65,536 goals were distinct and reachable. 57,812 needed detours and
  9,280 moved to neighbouring open slots. No step cut a blocked corner.
  All 396,886,016 steps stayed supported and under 4 m/s. All 109,744
  staggered probes of the actual 6.25 cm voxel source passed. All
  walkers remained within 12.5 cm of their goals for the last four
  seconds, with 1.21 mm the largest remaining horizontal error.
- The full 135 s patrol checked 530,841,600 steps and probed every
  walker against the voxel source. None intersected a solid or lacked
  support. Every walker moved more than 3 m in the first 10 s, travelled
  over 30 m and returned within 8 m of its start.
- Spacing remains soft. Sampling once a second, the worst observed
  count of pairs closer than 35 cm was nine during the rally and three
  on patrol. The maximum horizontal lag behind a route guide was about
  13.3 m on the rally. These are separate from render latency.

The following fullscreen flights use the same path as above. A flight
lasting longer than 42 s adds one more command, a rally of the entire
army around a point 26.5 m east and 50.5 m along +Z from the initial
mean position. The 175 s wide run leaves the order in effect for the
remainder of the flight, including the time after everyone arrives.


| View | Frames | Mean FPS | GPU p99 ms | Wall p99 ms | 1% low FPS | Worst 4s p99 ms | Over 4 ms | Translate ms | Return ms |
| --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| Wide, 175 s | 63,435 | 362.48 | 2.580 | 2.9752 | 336.11 | 3.2421 | 0.452% | 267.0 | 266.5 |
| Slope, 40 s | 15,143 | 378.54 | 2.681 | 3.0961 | 322.99 | 3.1472 | 0.429% | 266.8 | 268.3 |
| Lighting, 40 s | 13,850 | 346.20 | 2.906 | 3.3836 | 295.54 | 3.5699 | 0.462% | 267.9 | 282.3 |
| Full, 40 s | 8,374 | 209.31 | 4.557 | 4.9858 | 200.57 | 5.4543 | 99.964% | 267.4 | 268.4 |

The long rally received 128 routes in 16.9 ms and the last batch in
767.0 ms. All 65,536 reached their slots on tick 7955, about 87 s
of travel after the order, with 57,179 detours and 9,263 relocated
slots. No destination was reported unreachable on any of the four
flights. The wide view reused poses on 159 frames, at most two ticks
behind. Lighting reused poses on six frames, up to one tick behind.
No lag was reported on the other two flights after warmup.

The 1440p output frame rate depends on adaptive primary tracing.
The wide run used quarter rate for 88.2% of frames and eighth for
11.8%. Slope used 57.4% quarter, 29.7% eighth and 12.9% sixteenth.
Lighting used 35% eighth and 65% sixteenth. Full tracing still misses
the 4 ms goal. All viewers exited successfully. As in the earlier
tests the private Gamescope process could crash during teardown after
writing the result.

## Docked editor viewport

Use `--edit --fullscreen --width 2560 --height 1440 --scene ridgeline64
--full-start --bench-speed 0.4 --bench 24`. These flights move the
authoring camera with the 65,536-unit scene mounted. Play simulation
is paused. Streaming remains active. Keep the default docks and fixed
quarter-rate preview. The RTX 2080 SUPER ran a release build with
validation off, native Wayland and mailbox presentation under the same
private 500 Hz compositor. Each row uses all wall intervals after 3 s
of warmup.

| Trace area | Draws | Avg FPS | 1% low FPS | Wall p99 ms | Worst 4 s p99 ms | Over 4 ms | GPU p99 ms |
| --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| Whole window before fit | 7,401 | 308 | 213.12 | 4.6923 | 5.4396 | 6.729% | 3.519 |
| Visible viewport | 11,529 | 480 | 359.95 | 2.7782 | 3.8156 | 0.139% | 2.115 |
| Whole window before fit | 7,638 | 318 | 229.56 | 4.3561 | 4.6180 | 2.815% | 3.384 |
| Visible viewport | 11,377 | 474 | 334.52 | 2.9894 | 3.1806 | 0.044% | 2.134 |

The window remains 1440p. The old renderer traced the whole allocation
and reduced it into the center pane. The fitted renderer keeps those
allocations but works at the visible pane size, up to the requested
maximum. Fullscreen standalone games still trace the requested area.
For a resize check with validation, run `cargo test -p voxel-engine
--test wide_rays moving_viewport -- --ignored`. The test pans the lens
through a sunlit horizon and checks depth and color against a dedicated
259 by 147 target, including the edges after a same-aspect resize.

### Capturing the profiler and game

Repeat the docked flight with `--profiler --bench 40 --bench-screenshot`.
For the standalone game use `--view --bench 60 --bench-speed 0.4
--bench-orders --bench-screenshot` with the same fullscreen and startup
flags. The screenshot copies the last frame, then encodes the PNG after
the slot fence. The profiler in that image shows the rolling sample
window. The table uses the whole measurement interval.

| Scene and mode | Frames | Avg FPS | 1% low FPS | Wall p99 ms | Worst 4 s p99 ms | Over 4 ms | GPU p99 ms |
| --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| Ridge, edit, profiler, quarter 1818×990 | 19,395 | 485 | 371.90 | 2.6889 | 2.718 | 0.036% | 2.083 |
| Ridge, moving rally, adaptive 2560×1440 | 26,097 | 435 | 337.42 | 2.9637 | 3.2532 | 0.119% | 2.726 |
| Waystation, edit, profiler, tripod 12 s | 12,657 | 1,055 | 711.14 | 1.4062 | 1.569 | 0% | 0.641 |

The rally gave 65,536 walkers routes in 783.9 ms of elapsed time
while rendering continued. It ran at eighth rate for 93% of frames
and sixteenth rate for 7%. Measure fixed rates independently. The
tripod scene is a small instrument check. Nested Xwayland captures
with Vulkan synchronization validation can show as little as 29 FPS.
The panel and its CSV identify the presentation mode, dimensions,
trace rate and validation state for that reason.
