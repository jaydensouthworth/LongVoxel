# Finding entities in a world

Use `scene.spatial()?` for authored entities. The first call builds the
index and may load the placed models. Call it during scene loading for
large populations. The scene updates the affected leaves after a component
edit, reparent, copy, removal, activation or undo. A full recomposition
invalidates the index. It will rebuild on the next request.

All positions and query distances use double precision in absolute metres.
A resident entity 2,000 km from the origin stays queryable even if the
renderer is drawing another part of the world. Unloaded place files are
outside the current scene. Results use stable entity IDs. Keep those IDs
across edits and check for removal with `index.bounds(id)`.

## Selecting a group on screen

The following uses a 2560×1440 perspective viewport. Subtract the
viewport's top-left corner from mouse coordinates first, including any
letterboxing. The selection extends from 20 cm to 250 m along the camera's
forward axis. Either drag direction works.

```rust
use voxel_scene::spatial::{Selection, SelectionFrustum};

let size = [2560, 1440];
let drag = SelectionFrustum::new(
    &camera, size, [1120., 600.], [1440., 840.], 0.2, 250.,
)?;
let mut selected = Vec::new();
let index = scene.spatial()?;
index.in_frustum(&drag, Selection::Intersects, &mut selected);
```

`Intersects` includes boxes touching the boundary. `Contained` requires
the entire box inside. Both include hidden surfaces and objects behind
other objects. The intersection test includes edge pairs, so a box just
outside a rotated corner can be rejected even if it passes all six
frustum planes. The select methods clear and reuse the output vector and
sort results by ID.

Use `camera.viewport_ray(size, pixel)` for a normalized click direction.
`index.ray` accepts any finite nonzero direction and a maximum distance in
metres. Hits are ordered by box entry distance, then ID. `index.nearest`
measures to the closest point on the box. Both report zero inside it.
For exact visible hits, follow up with a voxel, actor or triangle pick.
The same index supports `in_sphere` and `in_box` for gameplay queries.

## Choosing the boxes

- A placed asset contributes its occupied voxel grid after the pivot and
  rotation have been applied. Other components can register a bounds
  function. A light, for example, contributes its influence volume.
- Active transforms, cameras, spawn points, emitters, actors and simulated
  objects without a size use their authored origin. Disabled branches
  and configuration rows without a spatial component are absent.
- For moving characters, keep a separate `MovingIndex`. Call
  `moving.update_actors(&pieces, &poses)?` after sampling voxel rigs
  and skinned meshes. It combines parts per actor, removes missing actors
  and returns the index for this frame. Use these results for animated
  actors in place of the authored origins.
- For a game-owned population, `moving.update(objects)?` accepts the
  current frame of `(Id, Bounds)` pairs. A bad submission leaves the
  previous frame available through `moving.spatial()`. For incremental
  changes, own a `SpatialIndex` and use `set` and `remove` directly.

## Reproducing the CPU measurement

```sh
cargo test --release -p voxel-scene --test spatial measure_sector_queries -- --ignored --nocapture
```

The fixture distributes 100,000 one-metre boxes over a 512 m cube centred
on (−2,000,000, 0, 2,000,000) m. It times 2,000 samples after 100 warm-up
iterations. Each iteration changes the camera direction and moves 257
boxes. The marquee covers 320×240 pixels and averages 594 results. The
test includes volume construction and sorting. Terrain, occlusion,
drawing and scene composition are outside these CPU timings.

Two release runs on the Ryzen 7 9800X3D took 24.24 and 24.32 ms for the
initial bulk build. The second ran while compiling the workspace.

| Operation | Median µs | p99 µs |
| --- | ---: | ---: |
| Sphere, 15 m | 1.24–1.33 | 1.95–2.21 |
| Nearest | 0.36–0.38 | 1.00–1.08 |
| Ray, 1 km | 2.98–3.16 | 4.79–5.30 |
| Marquee | 51.26–59.06 | 79.84–80.99 |
| One move | 0.19–0.27 | 0.53–0.88 |
| 256 moves | 42.80–61.49 | 56.16–103.74 |
