# Shadows and reflections in a crowd

Use the [courier](../../docs/mesh-actors.md) to exercise skinned actors at
native 2560×1440. Each instance has 1,540 triangles and 15 joints. The
actors have different animation phases. The camera sees a flat floor
or a pool. One lamp shines on the front of the crowd. There is a sun
and the actors also cast directional shadows. This is a rendering stress
test with simulation disabled. The [Alpine flight](native-full-rate.md)
separately measures a large streamed world with simulation enabled.

## Reproduce

Run from the project root. Each invocation takes a fresh directory.

```sh
cargo build --release --locked --bin voxel
python3 tools/measure/mesh_crowd.py /tmp/crowd --counts 1 64 256 1024
LV_NO_MESH_RT=1 python3 tools/measure/mesh_crowd.py /tmp/portable --counts 1 64 256
target/release/voxel --diff /tmp/portable/both-256.png /tmp/crowd/both-256.png 8
```

For wall-clock intervals, run a generated scene on a fullscreen display.

```sh
bin="$PWD/target/release/voxel"
cd /tmp/crowd
LV_PRESENT=mailbox LV_DUMP_LATENCY=both-256.csv "$bin" \
  --view --fullscreen --width 2560 --height 1440 --full-start --eighth \
  --scene "$PWD/both-256.scene.ron" --no-sim --bench-speed 0 --bench-agl 3 --bench 12
```

## GPU measurements

RTX 2080 SUPER, release build, fixed eighth, 384 frames per case, first
32 for warmup. The columns show the median and p99 of GPU pass time in
milliseconds. The original portable path at `09ded00` used late depth
testing. The new portable and inline paths use the same reverse depth,
early tests and scene. The renderer skips early tests when gas needs
the depths.

| Scene | Original portable | Portable | Inline queries |
| --- | ---: | ---: | ---: |
| Dry 256 | 1.345 / 2.079 | 1.237 / 1.952 | 1.231 / 1.929 |
| Lamp 64 | 16.042 / 16.647 | 9.196 / 9.993 | 1.801 / 2.338 |
| Water 64 | 4.377 / 7.246 | 4.223 / 6.979 | 1.593 / 2.323 |
| Lamp and water 64 | 21.570 / 23.712 | 13.634 / 17.471 | 2.219 / 3.327 |
| Lamp and water 256 | 31.577 / 35.209 | 21.995 / 25.661 | 2.586 / 3.739 |

For lamp and water with 1,024 actors, inline queries took 3.258 / 4.817
ms. With 256 actors, rebuilding the triangle acceleration structure
every frame took 5.023 ms at the median. Updating it after confirmed
submission reduced that to 3.338 ms. Switching to early depth tests
and reverse depth brought it to 2.586 ms.

At 64 and 256 actors, comparing the final lamp and water images between
portable and inline found zero and one pixels beyond 8/255 respectively.
The maximum difference at 256 was 136/255. Reverse depth also changes
which overlapping triangles win close depth comparisons. Two flat
surfaces separated by one voxel used to depend on draw order at 4,096 m.
Both orders now agree with the nearer surface alone at 64 m, 4,096 m
and 200 km across all 361 probes per distance.

## Presented frames

These 12-second runs used a private 500 Hz Gamescope display on the same
RTX card as the viewer. The camera stayed at the front of the crowd,
with the lamp and pool. Each viewer exited normally. The compositor
returned 139 during shutdown. The whole measured interval after warmup
counts toward the wall p99.

| Actors | Rate | Frames | GPU p99 ms | Wall p99 ms | 1% low FPS | Over 4 ms |
| ---: | --- | ---: | ---: | ---: | ---: | ---: |
| 64 | Eighth before early and reverse depth | 3,946 | 3.191 | 4.3892 | 227.83 | 5.20% |
| 256 | Eighth before early and reverse depth | 3,317 | 3.809 | 5.0091 | 199.64 | 15.32% |
| 64 | Eighth | 5,152 | 2.771 | 3.8841 | 257.46 | 0.25% |
| 256 | Eighth | 4,067 | 3.156 | 4.3519 | 229.78 | 3.81% |
| 64 | Adaptive | 5,602 | 2.620 | 3.5902 | 278.54 | 0.14% |
| 256 | Adaptive | 4,266 | 2.990 | 4.1881 | 238.77 | 3.45% |
| 1,024 | Adaptive | 3,418 | 3.940 | 4.7988 | 208.39 | 13.22% |

Adaptive targeted 280 FPS and used sixteenth in 78–79% of frames
and eighth for the rest. Only 64 actors cleared the 4 ms wall budget
in this set. GPU time alone would have predicted a pass at 256.
