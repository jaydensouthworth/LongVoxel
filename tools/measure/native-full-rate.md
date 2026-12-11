# Native full-rate Alpine presentation and traversal

The 2026-12-11 Alpine flight ran at 2560×1440 on the RTX 2080 SUPER with 3,686,400
primary pixels per frame. The desktop had approximately 6 GiB of available
video memory before the run. The full near and far trees held 63,594,649
and 43,452,725 nodes on startup, using 3.05 GB of GPU space with 3.73 GB
reserved for the world. The viewer kept its ordinary streaming, 60 Hz
simulation, lighting, weather and effects. The benchmark reports wall-clock
frame intervals and GPU timestamps independently.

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
