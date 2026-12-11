# Night mine

Open `voxel --view --scene night-mine`. Press **F6** to walk and follow the rails for 22 m from the entrance to the limestone pump bulkhead. The timber sets mark the main passage. The larger excavation on the left exposes a blue ore seam. The brass pipes and yellow gauge marks identify the pump station. Stone encloses the gallery and the authored sun intensity is zero.

Eight scene point lights illuminate the gallery. The three ore lights overlap along the seam, and the inspection lamp lights the pale bulkhead from its right. The blue ore and amber lamp glass have independent material emission. Both remain visible when their point lights are switched off. The walls, tracks, timbers, fixtures and rocks are authored voxels and take part in character collision.

The headless game replay walks the same track and stops against the bulkhead at X = 43.6875 m. At host rates of 30 and 250 Hz, it completes 360 fixed ticks and finishes at the same position.

```sh
voxel --scene night-mine --game assets/scenes/night-mine/inspection.run.ron --game-fps 250
```

The **Pump inspection** view looks along the divider at the bulkhead. In the editor, move **Pump inspection lamp** from `(41, 9.625, 34)` to `(41, 9.625, 30)`. The divider now lies between the lamp and the centre of the bulkhead. Switching off that lamp also darkens the bulkhead. Returning it to its authored position restores the light.

The release tests exercise the walking controller, read the rendered receiver and material colours, and measure a 16 m camera traversal at 2560×1440 with a fixed quarter trace rate. The stress cases distribute the original lights' energy among 32 and 128 nearby emitters. They preserve the gallery geometry, camera route and material emission. Each timed pass uses 160 warm-up frames and 400 moving frames. Set `LV_MINE_IMAGES` to a directory to export the lighting comparisons.

```sh
cargo test --release -p voxel-scene --test night_mine
cargo test --release -p voxel-scene --test night_mine -- --ignored --test-threads=1 --nocapture
```

On a GeForce RTX 2080 Super, the forward and reverse light-count sweeps gave these GPU timings for the complete headless render. Lighting is included in the total. Window acquisition, presentation and CPU frame time are measured separately by the viewer benchmarks.

| Point lights | GPU frame p99 (ms) | Lighting pass p99 (ms) |
| ---: | ---: | ---: |
| 0 | 1.455–1.490 | 0.089–0.091 |
| 8 authored lights | 1.523–1.531 | 0.164 |
| 32 | 1.739–1.740 | 0.415–0.416 |
| 128 | 2.761–2.787 | 1.481–1.502 |

Moving the pump lamp behind the divider reduced the limestone patch's mean red channel from 235 to 2.5/255 and raised the exposed shale floor from 140 to 252/255. Switching the lamp off reduced the floor patch to zero. With all point lights disabled, removing ore emission darkened 9,532 blue pixels by more than 50/255 in the entrance view.

The `gallery_frame_with_one_edit_among_100k_lights` Vulkan test combines the eight mine lights with a grid of 99,992 finite-radius lights across 2.4 km × 2.4 km × 240 m. Each edited frame duplicates or removes the first mine lamp. At 2560×1440 with quarter tracing on the RTX 2080 SUPER, each pass warms up for 120 frames and measures a 600-frame flight from the update through GPU completion. The quiet-host run sampled the process list throughout and found no compiler activity.

| Light updates during the flight | GPU frame p99 | Synchronized headless p99 |
| --- | ---: | ---: |
| Steady lights, controls before and after editing | 1.76–2.08 ms | 2.38–2.66 ms |
| One edit every frame, uploading changed node ranges | 2.50–2.59 ms | 3.32–3.56 ms |
| One edit every frame, earlier full-slot uploads | 2.56–2.94 ms | 4.03–4.34 ms |

A second pair of changed-range passes measured 3.29–3.83 ms synchronized p99. During parallel compilation and tests, edited p99 reached 7.88 ms and a steady-light control reached 5.53 ms. These timings include the mapped writes and device execution after buffer allocation. Editor UI and window presentation have separate measurements.
