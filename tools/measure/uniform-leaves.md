# Sparse leaves with one material

A 4×4×4 SVO leaf already has an exact 64-bit occupancy mask. When every occupied voxel shares one material and the leaf has no wind mask, the builder stores its material ID in the existing base word. Other leaves retain their packed material bytes. The node count, mask, normal, transparent classification and coarse colour are the same. This applies to both trees, prefab blocks and live stream packets.

## Geometry residency

An offline scan of the full-detail Alpine flight's two existing v8 caches counted occupied materials of every non-swaying leaf. “Eligible bytes” counts exactly the material bytes those leaves can drop. The size of the complete compact world below is calculated from those files. Native GPU captures used the two smaller fixtures in the next section.

| Original tree | Nodes | Original material bytes | Eligible non-swaying leaves | Eligible bytes |
|---|---:|---:|---:|---:|
| Near, 65.536 km window | 63,594,649 | 869,343,044 | 12,217,381 | 256,365,416 |
| Far, 4,194.304 km window | 43,452,725 | 594,875,269 | 4,103,112 | 83,011,907 |

Together this removes 339,377,323 logical material bytes (23.18% of the material pool). Counting 16 bytes per node, packed 16-bit normals and word-aligned material arrays, the combined payload would fall from 3,391,071,052 to 3,051,693,728 bytes (10.01%). Another 453,872,912 original material bytes belong to non-swaying leaves with exactly two different materials. That count measures the size of their current payload, before any hypothetical alternative encoding.

For the renderable 64 m Alpine meadow, independent normal builds had the same 619,921 nodes. Material counts were 13,317,530 and 11,692,510 bytes. Actual uploaded array sizes summed to 24,476,112 and 22,851,092 bytes. The compressed cache files were 13,352,625 and 13,484,679 bytes, respectively. The improvement is in resident geometry. The changed sequence of node bases can increase compressed disk size.

The Vulkan uploader allocates and populates the material buffer from the packed byte length. The ordinary streamer starts from the resulting material count and uses the GPU buffer's capacity. The budget may reserve free space for edits, so reserved capacity and occupied bytes are separate measurements. The debug log under `voxel_engine::gpu_world=debug` prints the numerator and capacity of each pool. The writer emits v9. Explicit loads of packed v8 files still accept their original key. Normal scene opens use the generator/layout fingerprint and regenerate stale derived files. Saved scene and edit formats are independent of this representation.

## Native 2560×1440 controls

RTX 2080 SUPER, no window, device-local world, 1,400 frames at full rate with a 1 m/s strafe, first 320 discarded. The same pinned binaries ran in A/B/B/A order. Debug mode 2 counted all 3,686,400 primary rays per frame and zero hole rays in the meadow. The camera passed real grass and trees authored by the Alpine generator. This cropped window had 11.8 primary iterations per ray and 70% lane use in the diagnostic run. The full Alpine flight measured elsewhere has a substantially more expensive traversal.

Frame columns give the 99th percentile in milliseconds. The last column gives the increase from the first device-memory sample to the highest sample, in MiB. Sampling used `nvidia-smi` every 200 ms under the shared GPU lock. The card started with about 1,190 MiB free. These card-wide readings include driver and renderer allocations. They cannot attribute every MiB to the material buffer.

| Scene and run | Primary GPU p99 | Total GPU p99 | Headless wall p99 | Peak device-memory increase |
|---|---:|---:|---:|---:|
| Alpine meadow A1 | 1.750 | 2.978 | 3.917 | 1,154 |
| Alpine meadow B1 | 1.751 | 2.982 | 4.188 | 1,125 |
| Alpine meadow B2 | 1.750 | 2.980 | 3.901 | 1,125 |
| Alpine meadow A2 | 1.744 | 2.971 | 3.840 | 1,155 |
| Beam posts A1 | 1.658 | 2.847 | 3.352 | 1,155 |
| Beam posts B1 | 1.658 | 2.848 | 3.368 | 1,122 |
| Beam posts B2 | 1.669 | 2.867 | 3.350 | 1,127 |
| Beam posts A2 | 1.673 | 2.859 | 3.298 | 1,151 |

The encoding produced comparable primary and total GPU times on these paths. The compact meadow's two headless wall-clock 1% lows were 239 and 256 FPS. Neither this run nor the measured cache saving establishes a 250 FPS full-Alpine presentation floor. A larger 256 m Alpine cut still exhausted device memory in both builds. Full Alpine was not submitted while the desktop held the remaining memory.

Each ordinary release matched all 29 shader modules compiled from its own source. At frame 320 the meadow and beam-posts albedo images each matched in all 3,686,400 pixels. The raw R32F primary depth images, including sky pixels, were byte-identical across each pair. The meadow had 3,653,453 surface hits. Beam posts had 3,223,674 hits and includes transparent glass, one-voxel swaying rods, wall, floor and a far tree. In the normal lit meadow picture A1/B1 differed by 0.3522/255 in mean RGB. Same-binary repeats differed by 0.3353–0.3354/255. This picture is sensitive to the update order of the shared lighting cache.

## Reproduction

Use a separate executable and matching shader source checkout for each revision. The performance controls were `69f1b37` and `f2cd1d8`. Both raw-depth diagnostics applied the same readback change `7b904ef` (control `0b7d30f`, compact `c4d2ead`). `d24d8d3` adds explicit v8 decoding, upload logging and a sparse repaint test to the compact build.

From the source checkout, prepare the small project in scratch storage to keep unrelated scene caches untouched:

```sh
fixture=$(mktemp -d)
mkdir -p "$fixture/assets/scenes/alpine64" "$fixture/assets/scenes/beam-posts"
cp project.ron "$fixture/"
ln -s "$PWD/assets/lib" "$fixture/assets/lib"
cp assets/scenes/alpine/*.defs.ron assets/scenes/alpine/*.layer.ron "$fixture/assets/scenes/alpine64/"
sed -e 's/name: "alpine"/name: "alpine64"/' \
    -e 's/depth: 10/depth: 5/' \
    -e 's/far: Some((voxel_m: 16.0, depth: 9))/far: None/' \
    assets/scenes/alpine/alpine.scene.ron > "$fixture/assets/scenes/alpine64/alpine64.scene.ron"
cp crates/voxel-scene/tests/data/beam-posts.scene.ron "$fixture/assets/scenes/beam-posts/"
```

Under the GPU lock, substitute each release and output prefix. For beam posts, pass its scene path and omit the meadow view position, yaw and pitch. To compare albedo, add `--debug 8` and use 320 frames. A diagnostic executable writes the raw depth to `LV_SLAB_DEPTH_FILE` when it reads the final image.

```sh
python3 tools/measure/verify_shaders.py "$binary" --checkout "$source"
LV_FRAME_TIMES="$prefix.csv" "$binary" \
    --scene "$fixture/assets/scenes/alpine64/alpine64.scene.ron" \
    --width 2560 --height 1440 --no-cb --full-start --no-stream --no-sim --no-effects \
    --view-pos 30105,1326.5,30777 --yaw 18 --pitch -12 --path strafe:1 \
    --frames 1400 --out "$prefix.png"
```

The sparse-leaf CPU test covers occupied mask bits in both words, a high material ID, wind-mask bytes and near/far rebasing. The live repaint test compares the actual stream packet buffer after carving one face of a leaf, painting one surviving voxel and restoring it. It checks occupancy and material on the resulting uniform, mixed and uniform leaf. Existing distant-landmark tests also compare coarse and fine trees after editing, saving and reopening.

```sh
cargo test -p voxel-engine --lib
cargo test -p voxel-app --bin voxel a_painted_face
cargo test -p voxel-scene --test distant_landmarks
```
