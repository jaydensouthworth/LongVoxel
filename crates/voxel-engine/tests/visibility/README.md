# Visibility experiments

These are opt-in Vulkan compute benchmarks for the three face projections, affine row intervals and temporal XOR in *Voxel Ray Intersection IV — Visibility Fields* (13 December 2026, pp. 3–5, 10–11 and 14–17). The implementations here are independent. Nothing in this directory is linked into a renderer build.

## Running

From the workspace root, use a release build and a quiet GPU. The GPU test needs Vulkan timestamps and `glslc` on the path. The first command runs the CPU checks. The second requests validation for a short smoke test. The third collects timing samples.

```sh
nix develop -c cargo test --release -p voxel-engine --test visibility
LONGVOXEL_VALIDATE=1 LV_VIS_ROUNDS=4 nix develop -c cargo test --release -p voxel-engine --test visibility -- --ignored --nocapture
LV_VIS_ROUNDS=120 nix develop -c cargo test --release -p voxel-engine --test visibility -- --ignored --nocapture
```

- `LV_VIS_ONLY=sun` runs directional projections and the lighting queue replay. `LV_VIS_ONLY=primary` runs the column comparison. `LV_VIS_ONLY=jitter` runs the stationary sample comparison. The default runs all three.
- `LV_VIS_SCENES=hills,streets,forest,canopy` selects procedural fixtures. The low canopy is a perforated slab close to the ground.
- To substitute real geometry, set `LV_VIS_PAGE=/path/to/near_<hex-key>.lvw` and `LV_VIS_LOW=x,y,z` in root-relative voxel units. Use a **copy** of a trusted cache with its original file name. The engine cache reader updates its modification time. The low corner must be brick aligned (multiples of four) and the 256³ page must fit. Pick a page where the camera at (128,192,32) sees the surface. The test expands stored coarse cells, keeps occupied voxels and rebuilds the 64-tree with one hard opaque material. It discards material tags, transparency, sway, dynamic objects and the rest of the world.

## Interpreting the counters

GPU times use Vulkan timestamp pairs, a warm-up batch, then batches of four with alternating variant order. The microbenchmarks round the repetition count up to a multiple of four. Median and nearest-rank p99 describe the timed dispatches. Shader compilation, host transfers, readback, verification and queue waits are outside the timers. Multi-pass timings include barriers between dispatches. Inputs, outputs and the tree reside on the GPU.

**Directional shadows.** Each sample has a Q10 origin and a fixed positive direction. `D112` means (1,1,2), `D234` means (2,3,4). For each axis pair, divide their two direction components by their gcd to obtain (a,b). The integer determinant a·y − b·x stays fixed along a ray. Its ceiling and the ceiling of its negative select the two face orientations, including their different ownership at exact boundaries. Three tables store the furthest exit depth for each pair of these coordinates. A ray with a positive-length chord through any solid must have a later exit on at least one axis. Simultaneous exits matter, so the build omits a solid voxel only when all seven forward neighbours are also solid.

- `walk` uses the engine's `traceOcc` with no cone widening and a cap beyond the page. `map32` and `map16` use one lookup per axis with 32-bit or packed 16-bit depths. All three read the same eight-byte positions and write a word per receiver.
- `build+one` and `build+four` each time a table clear, extraction of brick masks from engine nodes, projection writes with integer atomics, packing, and one or four full queries. `walk4` and `build+four` use four different receiver sets on static geometry. The positions sample displaced ground and roof patches, with independent subvoxel jitter. A 3,686,400-ray batch models a dense per-pixel workload. The two smaller sizes model the renderer's refinement budget and queue cap.
- The test compares every answer against traversal and an integer GPU grid walk over the original masks uploaded from the CPU. Packing must preserve every result. A CPU grid walk also checks every disagreement, every 251st receiver and 8,192 additional boundary samples per direction. Only simultaneous x/y crossings on D112 may disagree with traversal, and the projection must agree with the integer walk. `engine_tie_differences` counts those rays. A corner touched for zero time is excluded.

**Lighting replay.** A moving 2560×1440 camera runs the original renderer at fixed quarter tracing. After 24 warm-up frames the test reports GPU pass timings. `minus_lighting` subtracts the entire lighting pass from each frame before calculating percentiles. This is an optimistic thought experiment. These times exclude presentation, game simulation and streaming.

The final request queue is held fixed. The test uses the sampling and ray code from `light.comp` with a single near tree and the current cache state. It writes the raw binary decisions to scratch space, skipping cache writes and averaging. The sun is centred on (1,1,2) with radius 0.021 radians. `disc+sky` includes sampled sun and sky, `sky` omits sun, `centre+sky` removes sun jitter, `hard+sky` also removes sun cone LOD, and `map+sky` uses the packed table at the true floating-point origin. These comparisons isolate the cost and error introduced at each step. Counts are sample decisions, not final pixel errors.

`hybrid+sky` retains the sampled direction. It checks a candidate point on that ray against a dense occupancy mask. For a clear ray it requires the full in-page segment to stay inside the same determinant bins at unit resolution. All uncertain requests fall back to the existing walk. The test requires identical sun and sky decisions. `fallback_groups` counts 32-request groups with at least one fallback. The hybrid keeps the extra 2 MiB of brick masks and uses a prebuilt projection.

**Primary visibility.** Two 1280×720 cameras compare a single `traceSVO` per pixel with up to 32 rows per invocation. The tilted camera uses a rational 3:4:5 rotation. For positive reflected speeds d(j) = A + jB along a column, each ordered pair of box axes must satisfy hi[k]·d[i] − lo[i]·d[k] > 0. Each inequality clips a contiguous range of rows. Both variants visit the occupied children of a 64-tree directly. `columnCrop` first bounds candidate cells by a conservative beam. This is a GPU adaptation using full child-box predicates. The paper's binary split traversal and its specialised aligned CPU solver are separate algorithms.

The primary comparisons use opaque geometry, no distance LOD, no shading and no temporal reuse. They compare the first cell address and size, including misses. The integer grid walk checks every 251st pixel and each disagreement. The two column variants must agree everywhere.

**Stationary subpixel offsets.** Ten evenly spaced 8-row bands from the tilted image give 102,400 pixels. The same pixel is evaluated at 32 prescribed vertical offsets from −31/64 through +31/64 pixel, yielding 3,276,800 IDs. `trace32` dispatches all the rays independently in one grid. `joint` emits every ID directly from the affine interval search. For each winning cell with 32-bit sample mask W, `xor+scan` toggles the cell's ID relative to the miss sentinel at bits of `W ^ (W << 1)`. A prefix XOR reconstructs the 32 images. This variant pays for clearing a dense change buffer, constructing it and replaying it. Each thread owns all offsets of its pixel. `scan` alone assumes the change buffer is already available. Both reconstructions must agree bit for bit. The baseline uses a separate ray per offset, with an integer cross-check on every disagreement and every 251st sample.

The positions, pose, direction basis and scene are fixed for this batch. A moving camera consuming one jittered sample per frame cannot assume the same saving.

## Reference run

Engine revision `357925e`, NVIDIA GeForce RTX 2080 SUPER, driver 595.71.05, release build with validation off, 120 samples per variant. These are GPU medians in milliseconds on the procedural fixtures. Ratios divide baseline time by candidate time, so **above 1× is faster**. A short separate run with Vulkan validation enabled passed as well.

The first three columns time a single 3,686,400-ray batch at D112. The ratios include a fresh packed projection for one small batch (131,072 rays), one large batch, or four large batches with different receivers. One build serves all four batches in the last two columns.

| Fixture | Walk ms | Warm map ms | Build + query ms | Small D112 | Large D112 | Four D112 | Four D234 |
|---|---:|---:|---:|---:|---:|---:|---:|
| hills | 1.482 | 0.103 | 0.191 | 1.01× | 7.76× | 11.80× | 7.38× |
| streets | 1.282 | 0.104 | 0.230 | 0.62× | 5.58× | 9.39× | 4.69× |
| forest | 1.658 | 0.104 | 0.329 | 0.49× | 5.04× | 10.72× | 4.34× |
| canopy | 1.254 | 0.103 | 0.202 | 0.62× | 6.21× | 9.72× | 5.41× |

The renderer's moving-camera queues were far smaller. The map here is already built. Switching to direct lookup changed some shadow decisions, while the hybrid reproduced every decision. Every 32-request group contained at least one ray that still needed traversal. On the forest fixture, even the D112 build alone took over 0.2 ms compared with roughly 0.06 ms for the entire visibility replay.

| Fixture | Requests | Direct lookup changes | Groups with fallback | Disc + sky ms | Map + sky ms | Hybrid + sky ms |
|---|---:|---:|---:|---:|---:|---:|
| hills | 1060 | 22 | 34/34 | 0.041 | 0.022 | 0.041 |
| streets | 4574 | 43 | 143/143 | 0.049 | 0.023 | 0.047 |
| forest | 5408 | 36 | 169/169 | 0.058 | 0.026 | 0.057 |
| canopy | 830 | 1 | 26/26 | 0.027 | 0.015 | 0.021 |

The cropped column method lost to a single `traceSVO` per pixel on both views. Sharing work across 32 offsets of the same stationary pixel was more effective. The last four columns cover that separate stationary test.

| Fixture | Aligned crop | Tilted crop | 32 independent ms | Joint ms | XOR + scan ms | XOR ratio |
|---|---:|---:|---:|---:|---:|---:|
| hills | 0.26× | 0.14× | 0.541 | 0.294 | 0.248 | 2.18× |
| streets | 0.42× | 0.22× | 1.025 | 0.297 | 0.278 | 3.69× |
| forest | 0.72× | 0.53× | 1.203 | 0.375 | 0.339 | 3.55× |
| canopy | 0.28× | 0.23× | 0.321 | 0.139 | 0.172 | 1.86× |

For these four procedural fixtures, the integer walk and both table formats agreed on 138,936,320 sampled positions, with 65,536 additional boundary checks on the packed table. The engine walk differed on 592 simultaneous crossings. All 7,372,800 ordinary primary IDs agreed. There were 35 differences against the floating-point walk among 13,107,200 jittered IDs. In each case the integer walk agreed with the joint solve and its XOR reconstruction. These differences, changing sunlight directions, world updates and the lack of any measured end-to-end gain preclude a drop-in replacement.
