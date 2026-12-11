# Moving point-light shadows on terrain

Opaque voxels in the current draw list can shadow directly viewed terrain under a scene point light. Physics bodies and animated rig parts use the same posed geometry. A clear voxel transmits light, an empty cell in a model leaves a hole in its shadow, and a body beyond the light cannot cast a shadow back onto the receiver. Water reflections and terrain viewed through clear media continue to use the terrain lighting cache.

The renderer first checks whether any lamp’s sphere reaches the combined bounds of the posed bodies. At a lit terrain sample it skips lamps outside their spatial bounds and checks the segment to each remaining lamp against the posed body hierarchy. It walks model voxels only for intersected leaves. For a shadowed sample under multiple lamps it measures the visible and body-blocked share of each RGB channel, including terrain occlusion. Sunlight, skylight, surface emission and bounced emission keep their own contributions. Scenes combining emissive materials with point lights allocate an additional 64 MiB of GPU irradiance storage on first use.

The static cache never stores a moving body's shadow. Full-rate tracing shows the current shadow on the next frame. With quarter-rate tracing, each of the four pixel positions takes its replacement at the next visit.

The GPU fixture projects a rotating L-shaped model between a red lamp and an authored wall. A blue lamp lights the same wall from the other side. At both signed 204.8 km sites it compares the lit and shadowed wall pixel by pixel against independently intersected boxes, then moves the body between the two lamp segments, moves the lamp, removes the body, swaps in clear voxels and puts the body beyond the lamp. A second fixture encloses the receiver in uniformly green-emitting panels. The emission-only image gives the expected colour when a red lamp is shadowed, and switching the panels off gives the dark control. Set `LV_BODY_SHADOW_IMAGES` to save the comparison images.

```sh
cargo test --release -p voxel-scene --test body_sun_shadows terrain_point_shadows_preserve -- --ignored --nocapture
cargo test --release -p voxel-scene --test body_sun_shadows terrain_point_shadow_gpu_times -- --ignored --nocapture
```

The timing fixture uses the same wall at 2560 × 1440, quarter-rate tracing, zero or one moving voxel caster, and 0, 1, 2 or 8 overlapping lamps. Each row reports 128 timed GPU frames after 48 warmup frames. These timestamps exclude presentation.

On the RTX 2080 SUPER, two headless runs gave these total GPU p99 ranges in milliseconds.

| Overlapping lamps | No body | Moving body |
| ---: | ---: | ---: |
| 0 | 0.819–0.882 | 0.963–0.968 |
| 1 | 0.830–0.831 | 1.021–1.024 |
| 2 | 0.832–0.835 | 1.124–1.129 |
| 8 | 0.876–0.877 | 1.729–2.083 |

An old/new/new/old comparison against `07b808b` used the existing full-rate 1440p flat-world fixture. With two submitted bodies and no lamps, total GPU p99 was 1.674–1.682 ms before and 1.679 ms after. With one lamp and no bodies, the warmed p50 was 1.450 ms before and 1.449–1.450 ms after. The corresponding p99 values were 1.476–1.693 ms and 1.475–1.480 ms.
