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

## Editing a selection

Keep a list of IDs in the order you want the roots selected.
`scene.selection_roots(&ids)?` removes repeats and entities already
covered by a selected ancestor. A stale ID rejects the command. Apply
the prepared change before making another edit to the scene.

```rust
use glam::{DQuat, DVec3};
use voxel_scene::SelectionTransform;

let delta = SelectionTransform {
    pivot: DVec3::new(200_000., 30., -200_000.),
    translation: DVec3::new(0., 1., 0.),
    rotation: DQuat::from_rotation_y(0.25),
    scale: 1.25,
};
let undo = scene.apply(scene.transform_selection(&selected, delta)?)?;
let redo = scene.apply(undo)?;
```

Scale is positive and uniform. Rotation uses a double-precision quaternion
and positions stay in absolute metres through the conversion back to each
parent's coordinates. Stored orientations and scales have the precision of
the scene format. Translation alone leaves inherited angle and scale fields
untouched. The entire group, including a failed last member, is one edit.

`scene.duplicate_selection(&selected)?` returns a change and the future IDs
of the copied roots. Apply the change to publish them. References between
copies follow the copies. References outside the group still point to the
original targets. Use `scene.delete_selection(&selected)?` to remove local
branches or disable inherited ones. A nested template remains linked when
copied. The same commands handle a single ID.

Transforms on independent branches of placed assets and lights prepare
all positions, replacement models and light values before publishing the
group. Unrelated scene rows keep their ECS handles. Complex dependencies,
including a manually written group with explicit local changes at both
parent and child, go through full scene composition.

### Authored group cost

The following test moves a selection among 100,000 one-metre posts
with the spatial index active. The two release runs on a Ryzen 7 9800X3D
measured 512 edits and undos per size after one initial edit. The first
run overlapped a build. Each selection spans the population and shifts by
12.5 cm along X and between 1 and 1.4375 m along Y. The measurement
includes planning the change, file rows in memory, inverse, placements,
ECS and spatial bounds. GPU uploads and disk writes are separate.

```sh
LV_STAGE_GROUP=1,32,128,256,512 LV_DRAG_STEPS=512 \
  cargo test --release -p voxel-scene --test large_stage -- --ignored --nocapture
```

| Posts | Edit median ms | Edit p99 ms | Undo p99 ms |
| ---: | ---: | ---: | ---: |
| 1 | 0.013 | 0.019–0.022 | 0.016–0.022 |
| 32 | 0.128–0.129 | 0.162–0.225 | 0.109–0.145 |
| 128 | 0.560–0.573 | 0.752–0.776 | 0.554–0.572 |
| 256 | 1.276–1.293 | 1.493–1.846 | 1.011–1.510 |
| 512 | 2.483–2.499 | 2.760–2.878 | 1.920–1.929 |

The initial build of the spatial index from the actual scene took 39–56
ms, including extraction of the registered and placement bounds.
