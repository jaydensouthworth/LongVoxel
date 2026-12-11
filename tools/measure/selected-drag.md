# Selected arch drag at 2560×1440

Before live model transforms landed, the full-rate editor delivered a pooled wall-clock p99 of **3.502 ms (286 FPS)** with the imported arch selected and stationary, and **4.631 ms (216 FPS)** during continuous Y-handle drags. Five of six drag intervals met the 4 ms budget. One missed it at 7.616 ms. This is a compact scene in a private fullscreen swapchain on the RTX 2080 SUPER. These runs measured the handle and inspector preview. In that build, model geometry moved on release.

| Run order | Stationary wall / GPU p99, ms | Drag wall / GPU p99, ms |
|---|---|---|
| Stationary, drag, drag, stationary | 3.389 / 2.978 and 3.466 / 2.992 | 3.870 / 3.022 and 3.312 / 3.016 |
| Drag, stationary, stationary, drag | 3.420 / 2.995 and 3.298 / 2.979 | 3.443 / 3.009 and 7.616 / 7.284 |
| Stationary, drag, stationary, drag | 3.285 / 2.981 and 3.893 / 2.994 | 3.340 / 3.015 and 3.208 / 3.010 |
| Pooled | 3.502 / 2.989 (6,820 frames) | 4.631 / 3.634 (6,687 frames) |

GPU times include setup, render passes and output copy. In the slow drag interval, 63 frames spent a median 5.091 ms in the primary trace, compared with 0.753 ms in the fast frames of that same interval. Five more primary traces exceeded 4 ms after the edited transform had been saved and the button was up. These captures do not establish the cause of the intermittent trace stalls. The lowest 1% frame rate across the six drag intervals was **131 FPS**.

## Reproduce the comparison

Use release `64b80f3` (29/29 embedded shaders matched) and a scratch project. Copy the shipped `assets/scenes/yard-import/models/arch.vox`. Import it with recipe `(format:1,source:"arch.vox",palette:{1:"stone",2:"stone"})`, keeping the default pivot. The resulting LVM SHA-256 is `1c850c60d4700dcb4f92ad7580dfc3e66cbfce0384f6e3d58165c727404b2ba9`. The fixture scene is:

```ron
(format:1,name:"selected arch",role:Scene,
 defs:{
  "world":{"main":(voxel_m:0.0625,depth:5,block:16)},
  "material":{"stone":(id:2,look:Hard(albedo:(0.82,0.54,0.22))),"grass":(id:1,look:Hard(albedo:(0.10,0.32,0.12)))},
  "model":{"arch":(from:File("arch.lvm"))},
  "layer":{"floor":(is:Generator(kind:"core:flat",with:(top_m:0.25,surface:"grass"))),"props":(is:Placed(by:List))}},
 entities:[
  (id:"start",parts:{"Spawn":(),"View":(fov_deg:60),"Transform":(at:(6.0,1.15,8.0),rot:Yaw(0.0))}),
  (id:"arch",name:"Imported arch",parts:{"Placed":(model:"arch",layer:"props"),"Transform":(at:(10.0,0.25,8.0))})])
```

Use headless Gamescope with XWayland input and `--prefer-vk-device 1002:13c0 --backend headless --expose-wayland -w 2560 -h 1440 -W 2560 -H 1440 -r 500`. The AMD integrated GPU composed the private output and the engine selected the RTX for rendering. Give Gamescope a private runtime directory and unset its inherited display variables. In its child, unset the Wayland display and socket so the viewer uses the compositor's private X display. Run:

```sh
LV_PRESENT=mailbox LV_SWAP_IMAGES=3 LV_DUMP_LATENCY=latency.csv LV_DUMP_TIMES=gpu.csv \
  "$voxel" --scene "$scene" --edit --fullscreen --width 2560 --height 1440 \
  --no-cb --no-effects --no-sim --full-start --exit-after 47
```

All three launches reported `Full`, fullscreen, and an actual `2560x1440 B8G8R8A8_UNORM FIFO x3` swapchain. The private display rate and presentation policy affect wall-clock results.

Select `arch` using **H**, **Ctrl+F**, type `arch`, then **Enter**. The green Y grip was at (1280, 506). In both conditions, send 469 XTest absolute pointer positions at 120 Hz over 3.9 s. For input index `i = 0…468`, keep X fixed and set Y to `506 + round(-72*t + 56*sin(4*pi*t))` with `t = i/468`. Hold the left button only in the drag condition. Capture the preview after the final input, release, save, undo and save again before the next interval. Both captures in the reverse-order run showed the grip at (1280, 434) before release. All six saves placed the arch at (10, 0.4809401154467636, 8) and every undo restored (10, 0.25, 8).

Record wall-clock epoch times at the first and last input. Discard 0.20 s at each end, excluding screenshots, release, save and undo. For each remaining draw `k`, pair the interval ending at draw `k+1` with the GPU query row whose `gpu_frame` equals `k`. Require both frame boundaries to fall inside the interval. The table uses sorted index `floor(0.99 × n)` with no outlier removal.

## Moving the rendered model while the button is held

The editor now applies each new pointer pose to the live scene, at most once per draw. The near and far geometry, children, lighting and picker consume that pose. Release writes one undoable change. Cancel restores the original live transform. In the same 1440p fixture, the arch moved 0.23094 m along Y. Its visible stone rose about **87 pixels before release**. In an older control build the handle rose while the stone stayed at its starting height.

![Three identical crops from the native viewer showing the imported arch before the drag, during it and after undo](../../docs/notes/2026-12-scene/live-handle-model.png)

The crops retain their screen positions. A stone-colour mask over the central 900 × 1180 pixels measured a mean Y of 721.53 before the drag, 634.29 while held, 633.10 after release and 721.53 after undo. A separate 960 × 540 window exercised a parented model with a rotated and scaled parent. For each of move, rotate and scale it compared the surface pixels while held, after Escape, after release, after undo and after redo.

The two orders below repeat the same 469 pointer positions and full-rate setup described above, with three swapchain images. Each timing interval excludes release and save. All four saves contained the moved arch and all four undo saves contained its original transform.

| Run order | Stationary wall / GPU p99, ms | Live drag wall / GPU p99, ms |
|---|---|---|
| Drag, stationary, stationary, drag | 3.227 / 2.991 and 3.178 / 2.997 | 3.484 / 3.150 and 4.135 / 3.391 |
| Stationary, drag, drag, stationary | 3.320 / 2.997 and 3.201 / 2.993 | 3.411 / 3.142 and 7.310 / 3.129 |
| Pooled | **3.227 / 2.995** (4,833 frames, **310 FPS** wall) | **6.109 / 3.146** (4,403 frames, **164 FPS** wall) |

In the slowest interval 240 wall frames exceeded 4 ms. The GPU p99 was 3.129 ms in that interval. Frame delays started before the gesture. In the 0.8 s ending 0.2 s before it began, 67 of 226 frames exceeded 4 ms. In the final 0.5 s of continuous motion all 174 frames met the budget. For the 11 slowest intervals the average wait on the previous frame’s fence was 5.65 ms, and that frame’s GPU work averaged 2.89 ms. The captures do not resolve the remaining host time. CPU builds and other desktop processes were running. Two of four individual drag intervals met the 4 ms wall budget.

A subsequent release (`23c4e5b`, 29/29 embedded modules verified) commits the already displayed transform directly. In a B/A/B/A run the two moving intervals recorded 3.587 and 3.610 ms wall p99. Pooled, they measured **3.607 ms wall / 3.187 ms GPU** across 2,166 frames (277 FPS). The stationary intervals measured 4.822 and 3.165 ms wall p99, pooling to 4.803 ms wall / 4.516 ms GPU across 2,247 frames (208 FPS). Both drag releases and undo saves retained the expected authored positions. Release occurs outside the timing windows.

## CPU time to rasterize a new model pose

On the Ryzen 7 9800X3D, the release profile ran each new pose 12 times after warmup. It scales by 1.125, uses a 90° Y turn for the scaled turn and a 0.25 radian Y turn at unit scale for the free turn. Timings cover allocating and sampling a new dense material grid. Stream updates, GPU work and presentation have separate costs.

| Model | Pose | Prior median, ms | Updated median, ms | Updated worst, ms |
|---|---|---:|---:|---:|
| 256 × 128 × 256 gallery | Scale | 23.53 | 0.68 | 1.66 |
| Gallery | Quarter turn and scale | 42.84 | 2.89 | 3.03 |
| Gallery | Free turn | 72.85 | 10.45 | 11.89 |
| 96 × 96 × 96 striped solid | Scale | 2.47 | 0.11 | 0.12 |
| Striped solid | Quarter turn and scale | 2.65 | 0.16 | 0.18 |
| Striped solid | Free turn | 14.10 | 2.41 | 2.72 |

All six before/after output hashes matched. The test suite also compares the parallel path with a single-thread reference when several materials compete for a transformed cell. Reproduce the profile with `cargo test --release -p voxel-engine --lib large_model_transform_profile -- --ignored --nocapture`.

Through a real file-backed scene, scaling the gallery took 1.070 ms median and applying its free turn took 16.465 ms median (19.451 ms worst). Releasing the displayed turn wrote the layer change in 0.023 ms median, without publishing geometry a second time. For the striped model the scene turn took 3.459 ms median and 9.263 ms worst, and release took 0.013 ms median. Each undo restored the original pose. These CPU measurements cover the scene, ECS and placement updates before streaming or drawing. The release test is `cargo test --release -p voxel-scene --test vox_import file_model_browse_and_first_placement_profile -- --ignored --nocapture`.

## Large models in the native viewport

Large handle gestures now have one raster job in flight. If the pointer moves again, the next job uses the newest pose. A return to the original or already displayed pose supersedes the pending result. The editor checks the scene revision and source grids before publishing. A release waits for the exact final pose and orders later input behind it. The viewport can keep presenting frames during that wait.

In a private Vulkan viewer at 960×540, a 5,308,416-voxel model changed silhouette while held with Move, Rotate and Scale. Escape, undo and redo each restored the expected silhouette. A separate test queued the last rotation motion, release, Ctrl+S and window close before the worker could finish. The earlier build exited with the original file. With queued input replay, normal and minimized closes produced the same 1,556 bytes as saving after the rotation finished. Both files reopened in new windows showing the rotated model.

The 1440p rotation fixture expands each voxel of the imported yard arch to a 12³ cube, giving a 192×288×144 grid. A depth-six flat scene places the pivot at (52, 0.25, 28) m and the camera at (4, 11.05, 28) m facing +X. Use the fullscreen command above with four Rayon threads and a 58 s exit timer. Select the arch and press E. At 120 Hz over 3.9 seconds, move horizontally from the green Y grip by `round(-72*t + 56*sin(4*pi*t))` pixels, with `t` running from zero to one. Compare the same motion with the button up and down. Release, save, undo and save again. Use the same 0.20 s trims and frame alignment as above.

| Build | First rotation p99 | Second rotation p99 | Frames during both rotations | Stationary p99, pooled |
|---|---:|---:|---:|---:|
| Synchronous | 25.31 ms | 838.02 ms | 321 | 5.77 ms |
| Worker, coarse levels still built on demand | 7.14 ms | 6.89 ms | 2,236 | 6.74 ms |
| Worker with coarse preparation, `9f50a61` | 3.88 ms | 3.38 ms | 2,811 | 4.11 ms |

The second synchronous interval contains only 20 frames and its p99 is the maximum. The first worker interval also had four frames longer than 25 ms, with a 370 ms maximum. The later run includes the primary shader change and a quieter host. Its pooled rotation p99 was 3.71 ms, or 270 FPS. All three builds produced identical committed and undone scene files. This compact editor test runs full-rate with effects and simulation disabled.

Two more runs with the yaw column path and compact edit storage used the same scene, a three-image swapchain and a private 500 Hz compositor. A means moving the pointer with the button up. B rotates the model. Each entry uses the whole measured interval after the same 0.20 s endpoint trims.

| Order | First stationary p99 | First rotation p99 | Second rotation p99 | Second stationary p99 | Both rotations pooled |
| --- | ---: | ---: | ---: | ---: | ---: |
| B A B A | 4.01 ms | 7.07 ms | 3.88 ms | 3.51 ms | 4.91 ms, 204 FPS |
| A B B A | 7.17 ms | 4.64 ms | 3.49 ms | 3.18 ms | 4.44 ms, 225 FPS |

The earliest measured interval in each run had a cluster of GPU trace spikes, including when the model stayed still. In the second run the first rotation also had a cluster in shading. All four saves matched the previous committed file byte for byte, and all four undo saves matched the original. Escape discarded the pending change in each run. The faster CPU transform below does not by itself ensure a 4 ms frame.

### Latency of a large model and its child

Run `RAYON_NUM_THREADS=4 cargo test --release -p voxel-app --bin voxel rotate_large_model_without_blocking_the_editor -- --ignored --nocapture --test-threads=1`. The profile applies 40 different free rotations to an 8 MiB asset with a separately scaled child. It measures time to publication in the scene, which precedes streaming and display. Each poll includes any work needed to apply a ready result.

After moving coarse preparation into the worker, four runs on four pinned CPU cores alternated the original coarse builder, two runs of the dense builder, then the original again. The dense builder reduces 16-voxel blocks from occupied row masks. Every measured material share, occupancy, directional coverage, gain and band matched the reference on solid, clipped sparse and clipped multicolour grids.

| Builder | Input to scene, median | Input to scene, p95 |
|---|---:|---:|
| General | 157.67 ms | 164.31 ms |
| Dense | 47.33 ms | 53.13 ms |
| Dense | 47.94 ms | 53.56 ms |
| General | 160.63 ms | 173.90 ms |

The p95 of each pose’s slowest foreground poll was 0.086–0.105 ms with the dense builder. The time before the new shape appears is still perceptible. Coarse preparation alone took 0.42–0.43 ms median for the solid grid, 3.03 ms for the sparse grid and 4.86–5.06 ms for the multicolour grid.

For rotations around Y the editor can compute the horizontal mapping once per vertical column. A second comparison in the same order, again using four pinned cores, measured 50.22, 8.37, 8.04 and 46.70 ms median from pointer to exact scene. The column path took 11.13 and 9.22 ms p95. Its slowest foreground poll per pose took 0.083 and 0.063 ms p95. World generation overlapped the first control and its worst pose took 1.06 s. All six output hashes from `large_model_transform_profile` matched, including the gallery and striped model under a free turn. The scalar comparison covers partial cells, fractional pivots and order-dependent material collisions on shrinking a rotated model.
