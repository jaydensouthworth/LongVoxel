# Native full-rate Alpine presentation and traversal

The 2026-12-11 Alpine flight ran at 2560×1440 on the RTX 2080 SUPER with 3,686,400
primary pixels per frame. The desktop had approximately 6 GiB of available
video memory before the run. The full near and far trees held 63,594,649
and 43,452,725 nodes on startup, using 3.05 GB of GPU space with 3.73 GB
reserved for the world. The viewer kept its ordinary streaming, 60 Hz
simulation, lighting, weather and effects. The benchmark reports wall-clock
frame intervals and GPU timestamps independently.

[Renderer startup](renderer-startup.md) covers initial compilation,
recreating a viewport and reusing pipelines across launches.

## Presentation

The control release is `ecd4e0b`. The trial at `8cd09be` adds a second
output to the temporal resolve shader on native-size UNORM swapchains that
support storage writes. The shader writes the normal half-float history
and the acquired BGRA8 image. The production control converts its history
into the acquired image with a blit. All four trials ran under a private
500 Hz headless Gamescope compositor on the AMD integrated adapter, using
native Wayland and a five-image Vulkan MAILBOX swapchain on the NVIDIA
adapter. Each process used the same cached world and six Rayon threads.
The first successful presentation on the final swapchain started a
three-second warmup followed by a 40-second measured flight.

Run this command from the project directory inside that compositor with
the appropriate release executable and a fresh label for each flight.

```sh
env -u DISPLAY LV_PRESENT=mailbox RAYON_NUM_THREADS=6 \
  LV_DUMP_LATENCY="$label.csv" LV_DUMP_TIMES="$label.gpu" \
  "$binary" --scene alpine --view --fullscreen --width 2560 --height 1440 \
  --no-cb --full-start --bench 40
```

| In run order | Frames | Resolve median ms | Copy median ms | GPU passes p99 ms | Wall p99 ms | Wall 1% low fps |
| --- | ---: | ---: | ---: | ---: | ---: | ---: |
| Control | 4,776 | 0.486 | 0.097 | 8.071 | 10.762 | 92.92 |
| Direct | 4,858 | 0.515 | 0.000 | 7.336 | 11.483 | 87.08 |
| Direct | 4,843 | 0.517 | 0.000 | 8.046 | 9.845 | 101.58 |
| Control | 4,779 | 0.482 | 0.097 | 8.153 | 10.165 | 98.38 |

Writing the acquired image added 0.029–0.035 ms to the median resolve
and eliminated the separate 0.097 ms median blit. The two direct wall
p99 measurements fall on opposite sides of the control range. The
renderer keeps the blit. An earlier fixed-frame headless Alpine flight
measured 123.54–124.01 fps at the 1% low with the scene defaults. Its
scripted camera and lack of a swapchain make it a separate measurement.
[Earlier full-rate Alpine timings](README.md#full-rate-tracing-at-25601440)

The compact arch fixture also ran at 2560×1440 under private XWayland.
Independent material-view screenshots using the original blit and the
experimental direct path differed at 10,651 pixels, with a maximum channel
difference of 1/255. At a 1081×719 render size on the same surface the
trial selected the ordinary scaling blit. Those independent captures
differed at 13,328 pixels with a maximum channel difference of 5/255.
The screenshots came from separate interactive frames.

## Primary traversal

The primary ray used to calculate a child address for a fine cell and a
different address for an octant. Revision `13f3972` uses the six-bit child
address for both decisions. Its high Z bit selects the occupancy-mask word.
The high X and Y bits select the eight cells of its octant within that word.
Empty octants, coarse hits and individual children retain their original
world-space extent.

An initial comparison froze the world and disabled effects for all six
runs. Each headless 2560×1440 run followed `--no-cb --full-start --path
bench:40@300 --frames 1600 --no-stream --no-effects`. The table covers the
last 1,280 identical camera frame numbers. The distance-bound trial at
`57bb334` checks one combined bound for a ray reaching its known-empty gap
or its maximum distance. Each trial is independent.

| In run order | Trace median ms | Trace p99 ms | GPU passes median ms | GPU passes p99 ms |
| --- | ---: | ---: | ---: | ---: |
| Control | 4.765 | 5.141 | 6.066 | 6.618 |
| Shared address | 4.434 | 4.743 | 5.734 | 6.356 |
| Distance bound | 4.696 | 6.372 | 5.999 | 7.901 |
| Distance bound | 4.684 | 5.192 | 5.990 | 6.695 |
| Shared address | 4.416 | 4.779 | 5.713 | 6.296 |
| Control | 4.789 | 6.278 | 6.090 | 7.857 |

Compared at matching frame numbers, the shared address saved a median
0.341 ms of primary tracing and 0.344 ms of total GPU pass time.
It traced faster at 98.9% of the measured frame numbers. The separate
distance-bound trial changed median trace time by -0.079 ms. The production
change applies the shared-address calculation to the primary and sway walks.

Four native flights compared the production traversal with its control,
using the private Wayland setup above with weather, simulation and effects.
The last control from the presentation comparison opens this series.

| In run order | Frames | Trace median ms | Trace p99 ms | GPU passes p99 ms | Present call p99 ms | Wall p99 ms | Wall 1% low fps |
| --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| Control | 4,779 | 5.183 | 6.409 | 8.153 | 0.081 | 10.165 | 98.38 |
| Shared address | 4,970 | 4.473 | 5.364 | 7.113 | 3.526 | 11.726 | 85.28 |
| Shared address | 5,035 | 4.583 | 5.701 | 7.334 | 0.083 | 9.189 | 108.83 |
| Control | 4,601 | 5.292 | 6.588 | 8.304 | 1.275 | 10.596 | 94.38 |

The first shared-address run began streaming refinements later than the
other flights. Its final two-second report counted 1.13 million refinements.
The second counted 3.90 million, alongside 3.91 and 3.67 million in the
controls. The wall time includes driver presentation and scheduling. Both
shared-address flights reduced GPU p99 by at least 0.819 ms against the
controls. Their wall p99s fell on either side of the control range. All
four flights exceeded the 4 ms wall p99 required for a 250 fps 1% low.

For a direct comparison with the earlier headless result, the next four
runs followed `--no-cb --full-start --path bench:40@300 --frames 4200`
with the authored scene defaults and streaming enabled. Each used the same
cached project and six Rayon threads. The last 3,880 samples supply the
percentiles.

| In run order | Trace median ms | Trace p99 ms | GPU passes p99 ms | Wall p99 ms | Wall 1% low fps |
| --- | ---: | ---: | ---: | ---: | ---: |
| Control | 4.916 | 6.310 | 8.229 | 11.495 | 86.99 |
| Shared address | 4.556 | 5.928 | 7.845 | 8.626 | 115.93 |
| Shared address | 4.568 | 5.933 | 7.862 | 8.724 | 114.62 |
| Control | 5.071 | 6.530 | 8.436 | 9.166 | 109.10 |

## Geometry checks

The moving 1279×719 Alpine material view matched across all 919,601 pixels
at frame 319 with `--debug 8 --no-cb --full-start --no-stream --no-effects
--no-sim --path bench:40@300`. A separate diagnostic at `64b82a0` copied
the renderer's primary R32F depth image. The diagnostic loaded the primary,
sway and statistics shader modules from each matching timed release. Every
one of the 1,400,835 depth words compared equal.

| View | Dimensions | Frames rendered | Depth words compared |
| --- | ---: | ---: | ---: |
| Moving Alpine | 1279×719 | 320 | 919,601 |
| Grazing lake, strafe at 8 m/s | 769×433 | 96 | 332,977 |
| Glass, rods and wall translated by (+204.8, 0, −204.8) km | 513×289 | 32 | 148,257 |

The depth runs used the same fixed full-rate flags with simulation,
streaming and effects disabled. The lake starts at
`--view-pos 29781.7,1153.8,30121.2 --yaw 183 --pitch -8`. Both the lake
and translated fixture used `--no-ts`. The signed fixture is
`crates/voxel-scene/tests/data/beam-posts.scene.ron` with the same offset
applied to the camera and every placed entity. Independent recompilation
matched all 29 shader modules in the timed production executable and all
31 in the direct-presentation trial. [Release shader verification](README.md#verify-the-release-shaders)

## Same-adapter and cross-adapter flights

Revision `09e5d25` passed the independent check of all 29 release shaders.
These flights used the 2560×1440 fullscreen command above, the same cached
world, native Wayland, six workers and the private 500 Hz compositor. The
GPU rendering Alpine was the RTX 2080 SUPER throughout. The first four
flights used the AMD adapter for the compositor. The remaining flights ran
the compositor on the RTX card. This is a controlled virtual display, so
the results should be checked again on a physical display.

The default adaptive setting targets 280 fps. Fixed quarter uses
`--quarter` and full uses `--no-cb`. Each row includes every measured wall
interval after the three-second warmup. GPU pass times exclude setup and
the output copy. The 1% low is 1,000 divided by the wall time in ms at
zero-based sorted index `floor(0.99 × frames)`.

| Compositor | Measured s | Rate | Frames | Avg fps | Trace p99 ms | GPU passes p99 ms | Wall p99 ms | 1% low fps | Over 4 ms |
| --- | ---: | --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| AMD | 12 | Adaptive | 3,331 | 277.5 | 1.936 | 2.910 | 4.995 | 200.21 | 13.72% |
| AMD | 12 | Quarter | 2,511 | 209.2 | 3.185 | 4.447 | 6.575 | 152.10 | 99.84% |
| AMD | 12 | Quarter | 2,522 | 210.0 | 3.134 | 4.378 | 6.670 | 149.93 | 99.80% |
| AMD | 12 | Adaptive | 3,304 | 275.3 | 2.096 | 3.077 | 5.174 | 193.27 | 15.44% |
| NVIDIA | 12 | Adaptive | 5,904 | 491.9 | 1.522 | 2.569 | 3.219 | 310.62 | 0.10% |
| NVIDIA | 12 | Quarter | 3,646 | 303.8 | 2.441 | 3.903 | 4.708 | 212.39 | 8.91% |
| NVIDIA | 12 | Adaptive | 5,883 | 490.2 | 1.667 | 2.619 | 3.207 | 311.80 | 0.10% |
| NVIDIA | 12 | Quarter | 3,640 | 303.3 | 2.477 | 3.967 | 4.719 | 211.90 | 8.74% |
| NVIDIA | 12 | Adaptive | 5,800 | 483.3 | 1.778 | 2.672 | 3.345 | 298.92 | 0.29% |
| NVIDIA | 40 | Quarter | 12,049 | 301.2 | 2.617 | 3.946 | 4.777 | 209.35 | 9.64% |
| NVIDIA | 40 | Full | 5,635 | 140.8 | 7.154 | 8.942 | 9.613 | 104.03 | 100.00% |
| NVIDIA | 40 | Full | 5,622 | 140.5 | 7.395 | 9.286 | 10.067 | 99.33 | 100.00% |
| NVIDIA | 40 | Quarter | 12,045 | 301.1 | 2.667 | 3.948 | 4.772 | 209.54 | 9.17% |
| NVIDIA | 40 | Adaptive | 19,751 | 493.8 | 1.356 | 2.497 | 3.245 | 308.19 | 0.12% |
| NVIDIA | 40 | Adaptive | 19,571 | 489.2 | 1.352 | 2.513 | 3.266 | 306.21 | 0.12% |

The adaptive setting met the 250 fps floor only in the same-adapter
flights. In the two 40-second flights it traced one sixteenth of pixels
on 94% of frames and one eighth on 6%. The corresponding share at one
sixteenth was 81–82% for the shorter same-adapter flights and 78% for
both cross-adapter flights. At full rate the ordinary pattern-ray walk
alone took 6.138 and 6.249 ms p99. It exceeded the entire 4 ms frame
budget at the median as well.

Gamescope 3.16.23 on NVIDIA exited with signal 11 during shutdown after
the viewer wrote its final report. From the first NVIDIA quarter-rate
flight onward a separate wrapper recorded viewer exit status 0 before
the compositor closed. The first NVIDIA flight has a full capture and
summary but lacks the separate exit record. The subsequent two 12-second
adaptive repeats and both 40-second repeats include it.

## Decoding after traversal

The shaders in `a997e42` finish the tree walk at an occupied cell and
look up the material after the loop. More lanes in a subgroup can now
perform those reads together, even if they reached their cells on
different iterations. A hit always has content in its octant, so only
the tree level and the octant LOD choice determine its extent. The
entry-distance calculation retains the same floating-point operations.

The control used the previous shaders from `09e5d25`. The trial was a
release build during work on the Assets panel, with the panel closed.
All 29 independently compiled shader modules matched the release binary
and the modules used for depth comparisons. No settings or rates changed
within a fixed-rate pair.

### Isolated GPU timing

These runs reused a static Alpine world at 2560×1440. The command used
`--full-start --path bench:40@300 --frames 1600 --no-stream --no-effects`
with either `--no-cb` or `--quarter`. Each row covers frames 320–1599.
All columns are milliseconds. This isolates the shader change from
window presentation and streamed world updates.

| Rate | Decode | Trace median | Trace p99 | GPU passes median | GPU passes p99 |
| --- | --- | ---: | ---: | ---: | ---: |
| Full | In loop | 4.416 | 6.492 | 5.712 | 7.838 |
| Full | After | 3.961 | 6.043 | 5.258 | 7.351 |
| Full | After | 3.956 | 6.038 | 5.251 | 7.348 |
| Full | In loop | 4.427 | 6.500 | 5.725 | 8.188 |
| Quarter | In loop | 1.536 | 2.337 | 2.451 | 3.660 |
| Quarter | After | 1.417 | 2.187 | 2.334 | 3.521 |
| Quarter | After | 1.414 | 2.176 | 2.332 | 3.504 |
| Quarter | In loop | 1.539 | 2.334 | 2.457 | 3.678 |

### Fullscreen with streaming, effects and simulation

The same RTX 2080 SUPER handled both rendering and the private 500 Hz
Gamescope compositor. Native Wayland used five MAILBOX images at
2560×1440. All ten 40-second runs retained every frame after three
seconds of warmup. The viewer exited successfully each time. The
compositor exited with status 139 during shutdown after each viewer exit.
The table is in run order.

| Rate | Decode | Frames | Avg fps | Primary p99 ms | Trace p99 ms | GPU passes p99 ms | Wall p99 ms | 1% low fps | Over 4 ms |
| --- | --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| Full | In loop | 5,738 | 143.4 | 6.096 | 6.893 | 8.697 | 9.346 | 107.00 | 100.00% |
| Quarter | In loop | 12,104 | 302.6 | 2.229 | 2.652 | 3.942 | 4.756 | 210.26 | 8.89% |
| Quarter | After | 12,645 | 316.1 | 2.074 | 2.325 | 3.803 | 4.621 | 216.41 | 7.25% |
| Full | After | 6,163 | 154.1 | 5.473 | 6.499 | 8.372 | 8.979 | 111.37 | 100.00% |
| Full | After | 6,177 | 154.4 | 5.380 | 6.399 | 8.274 | 8.908 | 112.26 | 100.00% |
| Quarter | After | 12,595 | 314.9 | 2.087 | 2.325 | 3.813 | 4.652 | 214.95 | 7.45% |
| Quarter | In loop | 12,068 | 301.7 | 2.226 | 2.599 | 3.929 | 4.773 | 209.53 | 8.64% |
| Full | In loop | 5,685 | 142.1 | 6.183 | 7.108 | 8.995 | 9.596 | 104.21 | 100.00% |
| Adaptive | After | 20,121 | 503.0 | 0.638 | 1.146 | 2.358 | 3.178 | 314.62 | 0.07% |
| Adaptive | After | 19,579 | 489.4 | 1.468 | 1.693 | 2.769 | 3.420 | 292.43 | 0.31% |

The first new full-rate run includes eight consecutive frames of
12.70–15.48 ms in the GPU passes at 2.33–2.43 seconds. The other new
full-rate flight reached at most 8.25 ms from 1.8 to 3.5 seconds. The
spike's cause is unresolved. Both adaptive runs traced one sixteenth of
the pixels on 94% of frames and one eighth on the remaining 6%. Only
adaptive cleared the 4 ms wall target. A physical display and a separate
presentation GPU still need their own measurements.

### Image checks

With simulation, streaming and effects disabled, full-rate final R32F
depth and albedo (debug 8) matched byte for byte across 7,896,980 pixels
per channel of comparison. Each test used a full start. The signed
posts, Alpine and lake use the [geometry checks](#geometry-checks) above.

| View | Dimensions | Frames | Camera or flags |
| --- | --- | ---: | --- |
| Signed posts | 513×289 | 32 | Translated fixture |
| Alpine | 1279×719 | 320 | `--path bench:40@300` |
| Grass | 1103×717 | 160 | `--view-pos 30128,0,30788 --agl 1.7 --yaw 200 --pitch 4 --path sweep:20` |
| Lake | 769×433 | 96 | `--path strafe:8 --no-ts` |
| Coarse | 1023×577 | 176 | `--no-ts --path fly:150 --lod-bias 2.0` |
| Native | 2560×1440 | 96 | `--path bench:40@300` |
| OBJ | 591×359 | 17 | `--scene yard-mesh` |
| Night | 987×541 | 40 | `--scene night-mine` |
| Grass, temporal starts off | 1117×611 | 41 | Same start as Grass, `--no-ts --path strafe:8` |

Quarter-rate Alpine albedo at 1077×619 also matched after 256 frames
of `--path bench:40@300`. Lit images vary between runs. Here is the mean
absolute difference per RGB channel on a 0–255 scale. Each of the first
two columns compares repeated captures of a single build.

| View | In loop repeats | After repeats | Between builds 1 | Between builds 2 |
| --- | ---: | ---: | ---: | ---: |
| Signed posts | 0.0457 | 0.0445 | 0.0466 | 0.0466 |
| Alpine | 0.2046 | 0.2025 | 0.2045 | 0.1922 |
| Grass | 0.2574 | 0.2592 | 0.2494 | 0.2635 |
| Lake | 0.1435 | 0.1407 | 0.1448 | 0.1433 |
| OBJ | 0.1223 | 0.1220 | 0.1229 | 0.1217 |
| Night | 0.5594 | 0.5821 | 0.5447 | 0.5548 |
| Alpine, quarter | 0.0388 | 0.0412 | 0.0403 | 0.0377 |

## Smaller scheduling groups and the fixed eighth setting

The ray scheduler at `cb178c7` divides each tile among eight independent
128-lane groups. Consecutive lanes write consecutive entries in the same
Morton order as before. Across two pairs of matching 1,600-frame
headless flights the full-rate median scheduling cost fell from 0.328 to
0.209 ms. At quarter rate it fell from 0.099 to 0.075 ms. The camera
followed `bench:40@300` with streaming and effects off for these isolated
timings. The first 320 frames were excluded. Repeating the nine
[geometry views](#image-checks) above matched all 7,896,980 depth values
and albedo pixels. The moving quarter-rate albedo also matched.

The following 40-second flights used native 2560×1440 fullscreen with
scene effects, streaming and simulation on. The renderer and private
500 Hz compositor shared the RTX 2080 SUPER. Each release matched all
29 independently compiled shaders. The control uses the previous
post-traversal decode release. The trial includes the large-frame ray
address fix and the smaller scheduler. This executable predates the
change to the adaptive governor's percentile calculation in `8e3afc2`.
The viewer exited successfully each time. The compositor again exited
139 on shutdown. Results follow run order and retain every measured
interval after the three-second warmup.

| Rate | Groups per tile | Frames | Schedule median ms | Schedule p99 ms | GPU passes p99 ms | Wall p99 ms | 1% low fps | Over 4 ms |
| --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| Quarter | 1 | 12,710 | 0.102 | 0.124 | 3.755 | 4.6065 | 217.08 | 6.92% |
| Full | 1 | 6,239 | 0.343 | 0.444 | 8.347 | 9.0216 | 110.85 | 99.94% |
| Full | 8 | 6,355 | 0.248 | 0.318 | 8.203 | 8.8757 | 112.67 | 99.97% |
| Quarter | 8 | 12,800 | 0.078 | 0.092 | 3.773 | 4.6090 | 216.97 | 6.52% |
| Quarter | 8 | 12,777 | 0.078 | 0.092 | 3.735 | 4.5672 | 218.95 | 6.61% |
| Full | 8 | 6,321 | 0.250 | 0.319 | 8.342 | 8.9791 | 111.37 | 99.94% |
| Full | 1 | 6,258 | 0.274 | 0.424 | 8.332 | 8.9607 | 111.60 | 99.97% |
| Quarter | 1 | 12,667 | 0.103 | 0.125 | 3.763 | 4.6171 | 216.59 | 6.73% |
| Eighth | 8 | 16,232 | 0.057 | 0.063 | 3.313 | 3.9599 | 252.53 | 0.92% |
| Adaptive | 8 | 20,238 | 0.049 | 0.057 | 2.427 | 3.1767 | 314.79 | 0.09% |
| Adaptive | 8 | 20,235 | 0.049 | 0.056 | 2.438 | 3.1549 | 316.97 | 0.07% |
| Eighth | 8 | 16,423 | 0.056 | 0.063 | 3.255 | 3.9301 | 254.45 | 0.79% |

The scheduler reduced its own cost on both paths. The wall percentiles
overlap between builds. Both `--eighth` flights cleared 250 fps at the
1% low by a narrow margin. Adaptive at the 280 fps target used sixteenth
rate on 92% and 94% of frames, with the rest at eighth. Full and quarter
remain over budget. The full-rate p99.9 interval reached 11.47–15.12 ms
in the controls and 13.08–14.97 ms in the trials. The large spikes
seen in the preceding series persist.

### Check the ray distance only when it changes

The primary ray checks its distance limit and the known empty interval
at entry and after advancing to the next cell. Descents change the
tree level while the ray stays at the same distance. The separate wind
shader, lighting and secondary rays keep their previous paths.

The same [isolated timing run](#isolated-gpu-timing) gave the following
results in milliseconds on the 2080 SUPER. Both builds used the smaller
scheduling groups. Baseline and trial order are shown in the table.

| Rate | Distance check | Trace median | Trace p99 | GPU passes median | GPU passes p99 |
| --- | --- | ---: | ---: | ---: | ---: |
| Full | Each iteration | 3.950 | 5.974 | 5.126 | 7.159 |
| Full | On advance | 3.895 | 5.573 | 5.070 | 7.115 |
| Full | On advance | 3.895 | 5.611 | 5.073 | 7.119 |
| Full | Each iteration | 3.957 | 5.982 | 5.131 | 7.189 |
| Quarter | On advance | 1.391 | 2.158 | 2.281 | 3.467 |
| Quarter | Each iteration | 1.414 | 2.170 | 2.304 | 3.469 |
| Quarter | Each iteration | 1.415 | 2.167 | 2.306 | 3.474 |
| Quarter | On advance | 1.391 | 2.147 | 2.281 | 3.469 |

All 19 [geometry and albedo comparisons](#image-checks) matched byte
for byte. Independent compilation of the production primary and wind
shaders reproduced the profiled binaries. This saves around 0.06 ms
median at full rate. The quarter GPU p99 was effectively unchanged.
Windowed presentation and streaming can still put a frame over 4 ms.

### Integrated run with templates and mesh actors

Release `74cae2e` included the primary traversal change, the percentile
fix, mesh actors, cached voxel actor draws and linked templates. All 34
shader modules matched an independent build. The Alpine scene has its
usual vegetation, effects, streaming and simulation. No extra characters
or template instances were added to the benchmark. Each 40-second flight
used 2560×1440 native Wayland fullscreen, the same private 500 Hz
compositor on the RTX 2080 SUPER, the full starting world and six Rayon
workers. Every viewer exited successfully. As in the earlier series the
compositor exited 139 on shutdown. The table follows execution order.
The 1% low uses the complete measured wall-clock trace.

| Rate | Frames | Average fps | Primary p99 ms | Trace p99 ms | GPU passes p99 ms | Wall p99 ms | 1% low fps | Over 4 ms |
| --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| Quarter | 12,953 | 323.8 | 2.032 | 2.267 | 3.685 | 4.523 | 221.11 | 5.97% |
| Eighth | 16,530 | 413.2 | 1.559 | 1.754 | 3.159 | 3.889 | 257.16 | 0.62% |
| Adaptive | 20,603 | 515.0 | 0.633 | 1.023 | 2.325 | 3.112 | 321.33 | 0.03% |
| Full | 6,417 | 160.4 | 5.202 | 6.266 | 8.034 | 8.651 | 115.59 | 100.00% |
| Full | 6,417 | 160.4 | 5.222 | 6.297 | 8.038 | 8.619 | 116.02 | 100.00% |
| Adaptive | 20,517 | 512.9 | 0.630 | 1.031 | 2.331 | 3.122 | 320.28 | 0.04% |
| Eighth | 16,491 | 412.2 | 1.567 | 1.753 | 3.162 | 3.893 | 256.84 | 0.68% |
| Quarter | 12,877 | 321.9 | 2.049 | 2.296 | 3.741 | 4.572 | 218.72 | 6.10% |

Both adaptive runs targeted 280 fps, spent 94% of frames at sixteenth
and the rest at eighth. Fixed eighth cleared the 250 fps goal over each
whole flight. In the first run, restricting the measurement to seconds
12–16 gives a 4.24 ms p99. The heavier forest still needs work. Full
rate's p99.9 wall intervals were 9.40 and 9.37 ms. Its previous clusters
of 15–18 ms spikes did not recur in this pair. This comparison spans
several changes and sessions, so it cannot attribute the difference to
one patch. Physical display performance remains unmeasured here.

### Specializing reconstruction for each sparse rate

At each rate the resolve pass looks up a different set of neighbours.
The viewer now builds separate Vulkan pipelines for quarter, eighth and
sixteenth, both with and without reflections of moving bodies. Full and
half continue to share a pipeline. Changing the adaptive rate selects a
pipeline that is already built.

These flights used the same 1440p Alpine setup as the previous section,
including effects, simulation and streaming. The control used the
renderer at `74cae2e`. The test used the renderer at `995fafc`. Both
executables matched 34 independently compiled shader modules. Each
viewer exited successfully. The private compositor still returned 139
during shutdown. The rows are in run order and cover 40 seconds apiece,
apart from the final two 12-second checks. The wall p99 includes all
measured frames, with the 1% low computed before rounding.

| Rate | Frames | Avg FPS | Resolve median ms | Trace p99 ms | GPU p99 ms | Wall p99 ms | 1% low FPS | Over 4 ms |
| --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| Eighth control | 16,620 | 415.5 | 0.596 | 1.741 | 3.147 | 3.8470 | 259.94 | 0.55% |
| Quarter control | 12,908 | 322.7 | 0.521 | 2.283 | 3.744 | 4.5635 | 219.13 | 6.40% |
| Quarter | 13,018 | 325.4 | 0.491 | 2.299 | 3.704 | 4.5324 | 220.63 | 5.97% |
| Eighth | 17,182 | 429.5 | 0.534 | 1.750 | 3.096 | 3.8103 | 262.45 | 0.39% |
| Eighth | 17,135 | 428.4 | 0.535 | 1.752 | 3.075 | 3.7905 | 263.82 | 0.36% |
| Quarter | 13,012 | 325.3 | 0.494 | 2.289 | 3.699 | 4.5440 | 220.07 | 5.76% |
| Quarter control | 12,879 | 321.9 | 0.524 | 2.291 | 3.720 | 4.5551 | 219.53 | 6.17% |
| Eighth control | 16,495 | 412.4 | 0.601 | 1.751 | 3.160 | 3.8926 | 256.90 | 0.60% |
| Adaptive | 21,250 | 531.2 | 0.485 | 1.032 | 2.265 | 3.0654 | 326.22 | 0.05% |
| Full | 6,417 | 160.4 | 0.487 | 6.230 | 7.991 | 8.5837 | 116.50 | 100.00% |
| Full | 6,407 | 160.2 | 0.486 | 6.273 | 8.107 | 8.6572 | 115.51 | 100.00% |
| Adaptive | 21,240 | 531.0 | 0.486 | 1.030 | 2.266 | 3.0650 | 326.26 | 0.04% |
| Quarter 12 s | 3,868 | 322.3 | 0.474 | 2.316 | 3.737 | 4.5353 | 220.49 | 5.74% |
| Quarter 12 s | 3,859 | 321.5 | 0.475 | 2.343 | 3.786 | 4.5368 | 220.42 | 6.22% |

Fixed eighth passed the whole-flight floor twice. From 12 to 16
seconds its wall p99 was 4.12 and 4.02 ms, down from 4.17 ms in both
controls. The heaviest four seconds still exceed budget. Adaptive
targeted 280 FPS, tracing a sixteenth in 93% and 94% of frames and an
eighth in the rest. Full and quarter remain below target.

On 25 paired debug-albedo captures covering 22,543,462 pixels, the
moving Alpine, ground and lake views differed by at most 1/255 per
channel. The 1440p eighth-rate frames matched exactly. Repeated captures
of the same build showed larger differences at small stationary sizes,
including up to 15/255 in the 513×289 yard at sixteenth. These runs
predate the fix for recovery rays at small sizes. They also predate
persistent pipeline caching.

### After adding mesh reflections and local shadows

Four 40-second Alpine flights with the same private display, full
starting world, effects, simulation and streaming. All 41 shader modules
matched the release binary. Alpine has no skinned actors and serves as
a control for the [crowd measurements](mesh-crowds.md). Each viewer
returned 0 and Gamescope returned 139 on shutdown.

| Rate | Frames | Avg FPS | GPU p99 ms | Wall p99 ms | 1% low FPS | Worst four seconds p99 ms | Over 4 ms |
| --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| Eighth | 17,076 | 426.87 | 3.202 | 3.8310 | 261.03 | 4.137 | 0.49% |
| Quarter | 13,069 | 326.71 | 3.681 | 4.4660 | 223.91 | 4.780 | 5.69% |
| Adaptive | 21,145 | 528.60 | 2.321 | 3.0898 | 323.65 | 3.569 | 0.05% |
| Full | 6,424 | 160.58 | 8.149 | 8.7697 | 114.03 | 9.348 | 99.94% |

Adaptive used sixteenth for 93% of the flight and eighth for 7%.
Fixed eighth again passed overall and missed during the hardest stretch.
Two pairs of 12-second quarter flights rechecked the driver's idle gap.
With `LV_GAP_MS=0` the 1% lows were 204.63 and 207.16 FPS. The normal gap
gave 222.75 and 219.55 FPS. The gap remains enabled for heavy frames.

### After separating the lighting cache keys

Build `27bf053` ran the same four private 40-second Alpine flights at
2560×1440 on the RTX 2080 SUPER. It kept effects, streaming, simulation,
the full starting trees and the ordinary presentation gap. The release
matched all 41 shader modules. Every viewer exited with code 0 before
Gamescope returned 139 on shutdown.

| Rate | Frames | Avg FPS | GPU p99 ms | Wall p99 ms | 1% low FPS | Worst four seconds p99 ms | Over 4 ms |
| --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| Eighth | 17,336 | 433.37 | 3.111 | 3.7608 | 265.90 | 4.008 | 0.288% |
| Quarter | 13,214 | 330.33 | 3.679 | 4.5264 | 220.93 | 4.787 | 5.017% |
| Adaptive | 21,311 | 532.74 | 2.381 | 3.0885 | 323.78 | 3.625 | 0.094% |
| Full | 6,472 | 161.76 | 8.022 | 8.5976 | 116.31 | 9.277 | 99.954% |

Adaptive held a 280 FPS target and chose sixteenth on 93% of frames,
eighth on the rest. Eighth cleared 250 FPS over the flight and its
worst four seconds missed by 0.008 ms. Quarter and full still need
0.526 and 4.598 ms off their wall p99 to reach the target. The
differences from the preceding runs are small enough to warrant
repeats before attributing any improvement to the lookup change.

## Choosing an adaptive target

With build `ea027b2`, the same 40-second native flight and all effects
running, the adaptive target affected how often a frame traced an eighth
instead of a sixteenth. The default of 280 retains the requested performance
headroom. The existing `--floor 250` setting doubled the share of fresh
rays for more frames and held the 250 FPS floor even in the slowest
four-second window of these five trials. Changing the target does not cap
the frame rate. The default remains 280.

| Target | Trials | Frames tracing 1/8 | Wall 1% low FPS | Slowest 4 s p99 ms |
| --- | ---: | ---: | ---: | ---: |
| 280 | 2 | 7–8% | 323.89–326.46 | 3.210–3.399 |
| 260 | 1 | 11% | 318.05 | 3.753 |
| 255 | 1 | 39% | 294.46 | 3.749 |
| 250 | 5 | 39–89% | 265.80–299.60 | 3.674–3.899 |
| Fixed eighth | 1 | 100% | 261.47 | 4.119 |

The five 250 trials returned 269.08, 265.80, 272.03, 299.60 and 286.07 FPS.
The moving scene and the governor's retry delay make the time spent at a
particular rate variable. Use the fixed-rate runs for comparisons of
rendering work at a given quality.

## Independent cell extent in the traversal loop

The side of a traversal cell is an exact power of two. Building the
floating-point side directly from its exponent removes the dependency
on the integer mask. An isolated trial changed the primary trace alone.
A second trial changed all walk callers, including reflected rays, and
used the previous build's camera path, with effects, streaming and
simulation disabled. Full rate covered 1,600 frames and quarter rate
covered 2,000, discarding the first 320 on each path.

| All callers, in run order | Trace median ms | Trace p99 ms | Total GPU median ms | Total GPU p99 ms |
| --- | ---: | ---: | ---: | ---: |
| Quarter control | 1.370 | 2.112 | 2.232 | 3.391 |
| Quarter new | 1.367 | 1.941 | 2.230 | 3.383 |
| Quarter new | 1.367 | 2.070 | 2.229 | 3.383 |
| Quarter control | 1.372 | 2.123 | 2.233 | 3.413 |
| Full new | 3.834 | 5.494 | 5.010 | 7.053 |
| Full control | 3.865 | 5.531 | 5.042 | 7.094 |
| Full control | 3.869 | 5.554 | 5.046 | 7.076 |
| Full new | 3.836 | 5.514 | 5.014 | 7.043 |

Both trials matched all 19 [image checks](#image-checks) byte for byte.
The full-rate median gain of about 0.03 ms is small. The quarter-rate
median gain is only a few microseconds. These are offscreen GPU timings.

## Combining low-face and distance exits

After a primary step, any negative coordinate exits the tree. Combining
the sign-bit test with the distance bound changed no depth words or
albedo pixels in the 19 checks. Three paired 1,600-frame flights with
the same isolated settings reduced full-rate trace median from
3.834–3.836 to 3.783–3.805 ms, and trace p99 from 5.477–5.496 to
5.422–5.448 ms. At quarter rate the median fell from 1.379–1.380 to
1.373–1.375 ms. The quarter-rate p99 ranges overlap. There is no change
to the exit tests on sway and secondary rays.

## Moving the sun

Add `--bench-sun` to the 2560×1440 native Alpine benchmark to rotate the
authored Sun at 12 degrees per second. This exercises the same scene and
renderer revisions as a continuous edit. The two 12-second tests below
kept streaming, effects, simulation and full starting trees enabled.

| Cloud bake | Eighth wall p99 | Eighth 1% low | Adaptive wall p99 | Adaptive 1% low |
| --- | ---: | ---: | ---: | ---: |
| CPU, new image and device wait | 18.8381 ms | 53.08 | 18.0911 ms | 55.28 |
| GPU, relight existing density | 4.2314 ms | 236.33 | 3.6351 ms | 275.10 |

These are diagnostic results. Both builds exhibit a terrain shadow defect.
Each sun change produces new lighting keys. Old slots stay unavailable
for up to 768 frames, so the renderer can run out and use generic light
levels. During one run the light pass dropped from 0.63 ms to 0.009 ms for
hundreds of frames. The numbers above include intervals with missing shadows.

The GPU cloud bake uses a persistent sampled image and about 7.1 MiB of
work space. Each slot can change independently. A shape edit computes
density and three separable minimum-distance passes, then sunlight and a
blurred shadow. An isolated sun edit does only the last two. A cloud
move or tint only changes uniforms. The ordinary frame has no cloud work
to record unless the resulting parameters differ from the last bake.

The ignored `voxel-engine` test `cloud_bakes_and_relights` compares the
packed RGBA8 upload against the CPU calculation. With Vulkan synchronization
validation the Alpine volume matched exactly at all three sampled angles.
One density byte differed by 1/255 in the finer second cloud. All skip
distances and ground shadows matched. Across 48-frame full-rate stills at
the lake, in low sun and above the lake, 0.0466%, 0.0122% and 0.0023% of
pixels respectively differed by more than 8/255 from the CPU build. These
stills include stochastic terrain lighting.

### Moving sun with verified shadows

Build `868216d` advances the lighting cache's eviction clock on a hard
invalidation. In a 384×240 regression the centre of a floor in full
shadow brightened from 1 to 172/255 after 720 changes before the fix.
It then measured 0 throughout the turn and 255 after the sun crossed to
the other side. Recomputing all lighting on every step kept those shadows,
at a 12-second 1% low of 170.04 FPS at eighth and 220.68 adaptive.

Build `fcdc30e` keeps the converged sky and local light for small turns,
refreshing sun visibility in the ordinary refinement queue. Large turns
and disc changes still invalidate the cache immediately. The temporal
resolve also responds to changing illumination when the camera is still.
With only 16,384 refinement samples allowed per frame, the centre of the
floor read 0, 254.82, 255, 2 and 2/255 during an out-and-back shadow sweep.
The previous history weight gave 0, 223.45, 237.80, 8.29 and 5.20. Run
the Vulkan test `continuous_sun_changes_cannot_exhaust_the_shadow_cache`
in `voxel-scene --test local_lights` to repeat both tests.

Six 40-second 2560×1440 Alpine flights used all 42 verified shader modules,
full starting trees, simulation, streaming and effects on the RTX 2080 SUPER.
Every viewer exited successfully. The private Gamescope process reported
139 during teardown each time.

| Sun | Rate | Frames | Avg FPS | GPU p99 ms | Wall p99 ms | 1% low FPS | Worst four seconds p99 ms | Over 4 ms |
| --- | --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| Rotating | Eighth | 12,838 | 320.93 | 3.625 | 4.4833 | 223.05 | 4.6793 | 6.208% |
| Rotating | Adaptive | 16,518 | 412.91 | 3.148 | 3.8774 | 257.90 | 4.0804 | 0.521% |
| Fixed | Eighth | 17,181 | 429.50 | 3.158 | 3.7808 | 264.49 | 4.1299 | 0.442% |
| Fixed | Quarter | 13,171 | 329.26 | 3.672 | 4.4907 | 222.68 | 4.7546 | 5.353% |
| Fixed | Adaptive | 21,178 | 529.41 | 2.292 | 3.0725 | 325.47 | 3.3155 | 0.090% |
| Fixed | Full | 6,502 | 162.52 | 7.986 | 8.6368 | 115.78 | 10.2547 | 99.985% |

The default governor traced an eighth in 6% of frames during rotation
and 9% with the sun still. It traced a sixteenth in the remaining frames.
Only the still-sun adaptive run passed 250 FPS in every four-second slice.

### Carrying a point light

`--bench-lamp` adds a warm light with an 18 m radius six metres ahead
of the camera. Each frame uses a real scene Transform edit. Combine it
with `--bench-sun` for both lighting changes at once. The light is local
to the running benchmark.

In 12-second native Alpine trials, a moving lamp under `6668a18`
invalidated every sky and sun lookup. That gave 157.07 FPS at the 1% low
at eighth and 215.15 adaptive. With just the [moving-light update](../../docs/editor.md#point-lights)
in `3623c4a` the same trials reached 240.69 and 310.55 FPS.
Settled surfaces with zero local irradiance can also forward their
sun and sky values directly to shading. A face now uses a consistent
receiver for direct point lighting. Previously the sampled floor patch
failed to return to its previous colour in one of six trials. Eight
repeats at the origin and in a distant window passed the original
tolerance. At the distant site every repeat matched the initial wall
and floor patch means exactly.

These are the longer 40-second results for `cff51d6`, after both
changes. All 42 shader modules matched the release. The resolution,
flight and display path are the same as for the sun tests. Viewers
exited with code 0, then Gamescope reported 139.

| Changes | Rate | Frames | Avg FPS | GPU p99 ms | Wall p99 ms | 1% low FPS | Worst four seconds p99 ms | Over 4 ms |
| --- | --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| Lamp | Eighth | 16,938 | 423.43 | 3.250 | 3.8401 | 260.41 | 4.1967 | 0.543% |
| Lamp | Adaptive | 20,923 | 523.03 | 2.389 | 3.0891 | 323.72 | 3.2011 | 0.053% |
| Lamp and sun | Adaptive | 15,606 | 390.12 | 3.289 | 4.1019 | 243.79 | 4.1475 | 1.557% |
| Neither | Quarter | 12,242 | 306.01 | 3.905 | 4.5745 | 218.60 | 4.7689 | 11.771% |
| Neither | Adaptive | 20,452 | 511.27 | 2.408 | 3.1688 | 315.58 | 3.6640 | 0.093% |

The three adaptive flights traced an eighth for 9%, 7% and 7% of their
frames respectively, a sixteenth for the rest. The combined moving-light
case and fixed quarter rate missed the target.

## Retest with region editing

Release `0d5ed8c` on the RTX 2080 SUPER. Private 500 Hz Gamescope,
native Wayland, fullscreen 2560×1440 Alpine, 40 m/s, streaming, effects
and simulation. Six Rayon workers, warm world files, `--full-start`.
Use the presentation command above with the rate and duration below.
The adaptive run traced one quarter in 49% of frames and one eighth in
51%. All four viewers exited successfully. The compositor returned 139
during shutdown after each viewer had written its complete measurements.

| Rate | Seconds | Frames | Mean FPS | GPU p99 ms | Wall p99 ms | 1% low FPS | Worst 4s p99 ms | Over 4 ms |
|---|---:|---:|---:|---:|---:|---:|---:|---:|
| Eighth | 40 | 18,806 | 470.12 | 2.183 | 2.4604 | 406.44 | 2.5977 | 0.122% |
| Quarter | 12 | 4,172 | 347.57 | 2.656 | 3.1248 | 320.02 | 3.1410 | 0.431% |
| Adaptive | 40 | 15,931 | 398.26 | 2.663 | 3.1307 | 319.42 | 3.3170 | 0.364% |
| Full | 40 | 7,006 | 175.13 | 6.167 | 6.6636 | 150.07 | 7.8355 | 100.0% |

Short isolated traversal experiments used the frozen 1440p Alpine world,
full tracing, no effects, `--path bench:40@300`, 800 frames, last 640
samples. A nearby lookup built 131,072 entries per frame and supplied
the first four levels of the descent and ancestor stack. Median GPU
time including lookup generation fell from 4.980–4.981 to 4.952 ms,
p99 was within the control range. Five and six levels took 5.022 and
5.045 ms median. Changing the order within a tile to full rows or
columns increased trace median from 3.765–3.791 to 4.094 or 4.211 ms.
The renderer retains its existing walk and Morton order.

## Detail selection from completed GPU passes

The governor in `53541cc` can increase detail all the way to full. For
an uncapped flight, the rolling wall p99 still decides whether a rate
holds. A moving average of schedule, trace and shade time estimates what
the next step would add. A first trial can happen during startup. Repeated
failures increase the wait. Reports count actual submitted rates from the
same warmup boundary as the frame samples. Earlier reports included
warmup in rate shares.

Alpine results below used the same private 500 Hz compositor, native
Wayland 2560×1440, six workers, warm world files, 40 m/s, streaming,
effects and simulation. Each viewer exited successfully. Gamescope
returned 139 on shutdown after each completed viewer.

| Rate | Seconds | Frames | Mean FPS | GPU p99 ms | Wall p99 ms | 1% low FPS | Worst 4s p99 ms | Over 4 ms |
|---|---:|---:|---:|---:|---:|---:|---:|---:|
| Eighth | 40 | 18,587 | 464.64 | 2.210 | 2.4864 | 402.19 | 2.5770 | 0.167% |
| Quarter | 12 | 4,156 | 346.33 | 2.665 | 3.1486 | 317.60 | 3.1761 | 0.505% |
| Auto | 40 | 15,478 | 386.92 | 2.787 | 3.2534 | 307.37 | 3.3793 | 0.381% |
| Full | 40 | 6,971 | 174.23 | 6.205 | 6.6993 | 149.27 | 6.7441 | 100.0% |

The automatic flight ran 63.3% at quarter and 36.7% at eighth. A run
before adding the FIFO fallback ran at quarter throughout and reached
307.48. With both `--bench-lamp --bench-sun` it reached 296.10 at
86.8% eighth and 13.2% sixteenth. A 15 s Waystation `--bench-tripod`
run used full for every measured frame at 490.89. Fixed half on Alpine
(`684d34a`, 40 s) reached 218.19 at the 1% low.

A separate 60 Hz FIFO check in Waystation exposed a missing output
refresh during swapchain creation. The viewer now learns that interval
from stable, GPU-idle frames if needed. Over 26 s after warmup it
reached full and stayed there for the last 81.0% of frames, with
9.4% quarter and 9.6% half. Wall p99 remained 16.7685 ms (59.64 FPS)
under VSync. The pre-fix fallback spent 87.6% of a 22 s run at
sixteenth with the same display limit.
