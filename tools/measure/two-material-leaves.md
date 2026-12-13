# Two-material leaves at full ray rate

Set `LV_MATERIAL_PAIRS=1` to use compact leaves on a memory-constrained world. This saved **288,604,604 additional bytes** in the complete Alpine geometry. The RTX 2080 SUPER measured a small decoding cost. Ordinary worlds use the raw/single-material path. The 250 FPS full-rate Alpine floor remains unqualified.

## Current compact layout

The measurements below cover the original v10 pair format. The compact
writer now uses v11. Each group of up to sixteen occupied cells can have
its own pair of material IDs. If a group needs more, the writer tries one
shared four-material palette with two bits per occupied cell. It keeps
raw bytes whenever the packed representation, including alignment, would
be as large or larger. Both encodings can carry a wind mask. Occupancy,
ray cut distances and the finest voxel size stay the same.

The ordinary writer still produces v9. Readers accept v8 through v11,
including existing pair caches. A compact world enables compact decoding
even when the process is building new geometry in the ordinary layout.

## Full Alpine

The ordinary CPU scene builder generated both full trees in 60.5 and 36.3 seconds using four Rayon workers, including flattening and excluding cache writes. The 65.536 km near window has 6.25 cm finest voxels. The 4,194.304 km far window has 16 m finest voxels. These dimensions describe the constructed camera windows. The editor and procedural world can move beyond them.

| Tree | Nodes | Material bytes after single-material inlining | Two-material leaves compressed | Material bytes in compact build | Reduction |
|---|---:|---:|---:|---:|---:|
| Near | 63,594,649 | 612,977,628 | 5,825,307 | 455,025,875 | 157,951,753 |
| Far | 43,452,725 | 511,863,362 | 4,972,352 | 381,210,511 | 130,652,851 |

The actual v10 arrays contain 836,236,386 logical material bytes. Adding the 16-byte nodes, packed normals, word-aligned materials and the two node-alignment records inserted by `append_world` gives **3,051,693,760 → 2,763,089,156 bytes** of combined geometry (−9.46%). The application needs additional space for rendering, streaming and driver allocations. The card had approximately 1,190 MiB free at idle. Full Alpine was built and checked on the CPU. All GPU controls below kept their entire geometry device-local.

An independent reader streamed the compressed node chunks of the original full v8 caches and freshly built v10 caches. It compared every mask, all non-layout metadata, child links, homogeneous material IDs, normal words and wind masks. It decoded all **1,416,810,641 occupied material ranks**, including shared prefab entries, and checked all 25,356 present prefab records. Every comparison matched.

Each 16 occupied ranks use one word with two 8-bit material IDs and 16 selection bits. A leaf owns three bytes of alignment slack in its byte allocation. The builder uses this representation only for non-swaying leaves with exactly two materials when the whole allocation is smaller. Occupancy, averaged colours and normals retain their existing representation. Near/far rebasing, static prefabs and live stream packets use the same encoding. Loading v8 and v9 with their original keys remains supported. The writer and cache fingerprint use the selected format.

## RTX 2080 SUPER, 2560×1440 headless

Independent pinned release builds of `4606e76` (A) and `472277b` (B) matched 29/29 shader modules against their own checkouts. All timed runs use the same 1 m/s strafe, full internal resolution and full ray rate. GPU timers cover the ordinary scheduling, tracing, lighting, shading and resolve stages. Wall times cover the headless loop and include host scheduling. They do not measure desktop presentation. Timing runs have simulation, optional effects and streaming disabled. The completed non-diagnostic frames have no instrumentation in the shader.

The forest includes the authored Alpine ground, coarse grass and the original tree models. The 64 m near window contained 619,921 records. The ridge uses the same near tree and adds a 1.024 km far window at 1 m per voxel. A diagnostic confirmed 98.3% of its rays continued into the far tree. The gratings look through 16 painted steel screens. Their ordinary temporally started walk averaged 13.7 iterations with 41% of lanes active. Disabling temporal starts on that same path yielded 60.5 iterations and 80% active lanes. The earlier full Alpine flight measured 22.8 and 48% respectively at its reference frame. Every diagnostic counted 3,686,400 primary rays, with zero hole rays.

The renderer reported the following Vulkan uploads.

| Scene | Node records | Material bytes, A → B | Actual occupied geometry, A → B |
|---|---:|---:|---:|
| Forest | 619,921 | 11,692,512 → 10,002,912 | 22,851,092 → 21,161,492 |
| Ridge | 935,714 | 14,028,596 → 11,467,608 | 30,871,448 → 28,310,460 |
| Gratings | 129,881 | 896,088 → 748,356 | 3,233,948 → 3,086,216 |

In the forest the upload reserved 47,585,444 material bytes on A and 45,557,924 on B, including edit/streaming headroom. Card-wide memory peaked 1,120 and 1,127 MiB above idle for A, 1,123 and 1,122 MiB for B, sampled every 200 ms. Allocation granularity and the other rendering resources dominate this coarse device measurement.

Each row below is one complete A/B/B/A sequence. Values are milliseconds per run. Discard frames 0–319, then take the nearest-rank 99th percentile of the remaining 1,080 samples per run (680 for the eye-origin stress control).

| Scene | Primary GPU median, A/B/B/A | Primary GPU p99 | Total GPU p99 | Headless wall p99 |
|---|---|---|---|---|
| Forest | 1.897 / 1.929 / 1.926 / 1.903 | 1.921 / 1.963 / 1.951 / 1.929 | 3.341 / 3.481 / 3.187 / 3.481 | 4.296 / 4.414 / 4.265 / 4.156 |
| Ridge | 0.885 / 0.893 / 0.894 / 0.885 | 0.896 / 0.905 / 0.905 / 0.897 | 2.089 / 2.093 / 2.095 / 2.089 | 2.938 / 2.589 / 2.956 / 2.814 |
| Gratings | 2.729 / 2.744 / 2.743 / 2.730 | 2.983 / 3.024 / 3.171 / 3.031 | 4.203 / 4.218 / 4.471 / 4.270 | 5.103 / 5.089 / 6.993 / 4.991 |
| Gratings, eye-origin rays | 4.973 / 4.981 / 4.982 / 4.974 | 5.405 / 5.392 / 5.464 / 5.435 | 6.481 / 6.457 / 6.675 / 6.498 | 7.335 / 7.370 / 7.273 / 7.354 |

On the forest the compact decoder added about 0.028 ms to median primary time, or 1.4%. The grating and ridge added about 0.014 and 0.009 ms. On the 60.5-turn grating the median penalty was 0.008 ms with overlapping p99s. Several total GPU and wall tails varied much more than the decoder cost, including the 6.993 ms wall p99 of the second compact grating run. In separate forest ABBA trials, branching first on the storage layout or testing the ordinary packed layout first cost about 0.046 and 0.038 ms of median primary time. The common word-load decoder had the lowest measured cost of the three.

At strafe frame 320, every albedo channel and every raw R32F primary-depth word matched across both binaries in four scenes. The forest had 3,557,535 surface-hit pixels, beam posts 3,223,674, gratings 3,076,548 and the far ridge 1,515,364. The ridge's near and far trees were built from scratch with one Rayon thread in each revision. Independent multi-thread generation on the original control produced different far trees between runs. The separate generator fix `4e34b78` addresses this.

## Selecting storage and reproducing

The opt-in revision is `0dce1c3`. Ordinary scene generation stores inline and raw leaf materials (v9). Set `LV_MATERIAL_PAIRS=1` before launching the process to generate v10 compact leaves, including live refinements. The two settings have distinct derived-cache keys. The reader accepts v8, v9 and v10 and carries the stored format through near/far merges. The viewer and headless renderer specialize the terrain pipelines for the actual upload and any future stream packets. An explicitly opened v10 world can therefore be rendered with the compact decoder even when new leaves use the ordinary layout. Vulkan specialization removes the pair address and palette selection from primary rays in ordinary worlds. A validation fixture generated distinct v9 and v10 files, then explicitly presented v10 data under the ordinary cache key. The release logged raw, compact and compact pipeline selection on the three respective opens, and each final albedo image matched the original. Freezing and optimizing the raw primary specialization with SPIRV-Tools yielded the same count for every opcode (5,544 total) as the optimized baseline. The generic renderer constructor and secondary body/particle pipelines remain capable of reading both formats.

A second ABBA compared the pristine control with the final opt-in release in its ordinary mode. The forest primary medians were 1.885 / 1.887 / 1.890 / 1.893 ms, GPU p99 was 3.457 / 3.343 / 3.150 / 3.156 ms, and wall p99 was 6.983 / 4.310 / 4.377 / 4.329 ms. On the eye-origin grating the primary medians were 4.967 / 4.916 / 4.916 / 4.976 ms, GPU p99 was 6.625 / 6.455 / 6.657 / 6.627 ms, and wall p99 was 7.557 / 7.350 / 7.899 / 8.279 ms. These controls show no repeatable default traversal penalty.

Prepare the Alpine scratch project as described in [the single-material measurements](uniform-leaves.md). For the ridge retain the 64 m near settings and set the far definition to `Some((voxel_m: 1.0, depth: 5))`. Use `RAYON_NUM_THREADS=1` when building that fixture on the historical controls. Generate the screens with `python3 tools/measure/material_gratings.py "$fixture"`. The primary measurements used this invocation inside the development shell under the shared GPU lock.

```sh
python3 tools/measure/verify_shaders.py "$binary" --checkout "$source"
LV_FRAME_TIMES="$prefix.csv" RUST_LOG=info,voxel_engine::gpu_world=debug "$binary" \
    --scene "$fixture/assets/scenes/alpine64/alpine64.scene.ron" \
    --width 2560 --height 1440 --no-cb --full-start --no-stream --no-sim --no-effects \
    --view-pos 30105,1326.5,30777 --yaw 0 --pitch 0 --path strafe:1 \
    --frames 1400 --out "$prefix.png"
```

For the ridge use `--view-pos 30128,1354.223,30788 --yaw 180 --pitch -6`. For the gratings use `--view-pos 14,16,32 --yaw 0 --pitch 0`. The eye-origin stress adds `--no-ts --frames 1000`. For the albedo reference use `--debug 8 --frames 320`. R32F capture builds applied the existing image readback `7b904ef`, yielding control `7325f3a` and compact `c1f3430`. Set `LV_SLAB_DEPTH_FILE="$prefix.f32"` when reproducing these diagnostic captures. Those builds each matched all 29 source modules. Full CPU generation used the normal `assets/scenes/alpine/alpine.scene.ron` with the same 1440p settings, the environment variable `LV_REGION=0,0,0,0,4` and the argument `--frames 1`.

On the opt-in revision the engine library passed 95 tests, with 8 ignored. Distant landmarks passed 5, with 5 ignored. The live streamed carving/repainting test passed both with and without `LV_MATERIAL_PAIRS=1`. Coverage includes every occupancy count and byte alignment, high palette IDs, raw leaves with a third material and explicit cache save/load.
