# Moving voxel formations

Run `voxel --view --scene muster` for 32,768 walkers, or `muster64` for
65,536. These are controlled flat-field cases for visibility, animation and
renderer throughput. They don't measure the combined cost of a forest and
its inhabitants.

A scene saves the formation, its rig and its local patrol. The scene hierarchy
stays compact. Clicking a walker in Edit selects the formation. Duplicating,
moving and undoing an authored group affects all its members.

```ron
(id: "column", parts: {
    "Transform": (at: (396, 8, 374), rot: Yaw(0.0)),
    "Formation": (rig: "worker", clip: "march", size: (32, 64),
        spacing_m: (1.65, 1.29), team: 1, uniform: Some(("shell", "lake")),
        speed_mps: 1.4, stride_m: 3.0, patrol: [(14.0, 0, 0)]),
})
```

A formation faces local +X. Ranks and files spread along X and Z around
the transform. A patrol returns to its start. Omit the patrol for units
awaiting orders. An animation cycle covers `stride_m` metres. Animation
advances with accepted travel, so a blocked unit stops stepping.

## Gameplay

* Call `scene.crowd_with(&mint)` with the game's ID mint. `scene.crowd()`
  uses a separate namespace suitable for a preview. The runtime ECS has one
  `Unit` per character. Use `world_mut` to add game components. Despawn via
  the ECS. Orders and selections use stable IDs.
* Use `step` at a fixed tick rate, or `step_with` to resolve each requested
  move with game collision. The viewer runs all units at 60 Hz, including
  those outside the camera. `move_by` preserves the selection's spacing.
  `unit_mut(id)` lets a game order, halt or highlight a single unit.
  `seek_patrol` discards live orders and evaluates authored motion at a
  tick without replaying the intervening frames. Seeking exactly reproduces
  the route guide. Local spacing and animation phases depend on neighbours
  during the intervening ticks and may differ after a seek.
* Pass the same interpolation fraction to `frame`, `pick`, `select` and
  `formation_bounds`. Picking and box selection test animation envelopes.
  Limit ray reach to the nearest hit in the game world. Marquee selection
  can include units behind cover.
* An authored formation is a spawn description. Games that need persistent
  orders or individual progress should save those in their game state.

## Drawing

Each rig/clip pair shares a surface meshed from exposed rectangles, sampled
joint poses and a directional atlas baked from those poses at load. The atlas
stores material, normal and depth. Units projected to less than 32 pixels
switch to the atlas. The renderer restores depth per covered pixel, so
terrain, props and closer units can hide the silhouette. The material swap
and selection highlight are per instance. Camera subtraction happens in
double precision. Both paths draw in the same reverse-Z pass as bodies.

The viewer logs detailed, distant and culled counts. Submitted counts
include units occluded by geometry. Frustum rejection never suspends a
unit's simulation. Sun visibility is sampled from the voxel tree and
interpolated over the character. Ground shadows are projected silhouettes.
These units do not populate the world tree, reflection queries, rigid-body
simulation, or per-character audio marker stream.

## Ground and cover

`voxel --view --scene switchback` uses the same rigs in the Alpine
scene with its near and far trees, clouds, water, boulders and forest.
`grounded: true` places each unit on the ground. Supply patrol offsets
in horizontal metres. Ground height replaces local Y. The loader reserves
clear spawns and connects each route through the walkable component
containing the unit. A unit will search up to 12 metres along each axis
for a legal slot. Unreachable orders fail explicitly.

`WalkMap::from_scene` samples the generator's ground height and the live
composed voxel source, including edits, for support and clearance. A
half-metre grid covers the local patrol area. Overlapping areas share a
map. Each map is limited to 4,194,304 cells. This mode assumes upright
roughly human-sized agents on outdoor ground. Use the existing voxel
navigator for stacked floors. Games with custom ground can construct
a `WalkMap::from_sampler` from a height and clearance query.

`Crowd::navigate_to` takes an ID, an absolute goal and a reusable
`PathSearch`. It preserves the current orders when no route exists.
`Unit::move_to` requests direct movement and can stop at an obstruction.
`WalkMap::straight` tests the entire segment. Ground maps are snapshots.
Rebuild after changing terrain or obstacles.

The ground test uses conservative occupancy masks to skip empty space, then
reads 6.25 cm voxels and their physics phases. Averaging into a 25 cm cell
can conceal a solid branch among permeable leaves. Walkers favour paths
with space on both sides when there are several routes around a tree.

Grounded groups sharing a map also share a neighbourhood grid. Each tick
resolves nearby pairs, checks the corrected steps against obstacles and
tries to return each walker to its route. `Unit::position()` gives its feet.
`Unit::guide()` gives the planned route position. This is soft separation.
In dense traffic some bodies can still overlap. Use
`crowd.enable_spacing(false)` before the first step for games that own local
avoidance. A custom `step_with` resolver sees the proposed move after
separation and can stop a step or return an alternative position.

At 4,096 or more units, the viewer evaluates input-free patrols one fixed
tick ahead on a worker. It waits for the requested tick if necessary.
A reusable `Snapshot` holds the previous and current pose for interpolation.
The worker shares immutable routes, maps and rig geometry. The game remains
responsible for its own ECS and order timing. The viewer logs waits longer
than 100 microseconds and any large time jumps.

`cargo test -p voxel-app --test forest -- --ignored --nocapture` checks
45 seconds on each of two generated slopes. It checks every swept step,
counts neighbours within 35 cm once a second, probes collision and support
voxels independently for every walker at staggered times, and checks route
replay and submission counts. It also prints CPU timings. The native viewer benchmark
measures the actual frame including the world and unit renderer.

## Forest cameras and terrain detail

| Scene | View | Suggested use |
| --- | --- | --- |
| `switchback` | Overhead in the Alpine valley | Inspect all sixteen moving formations and patrols |
| `trailhead` | In the same valley at ground level | Check feet, wildflowers, trunks and near shadows |
| `ridgeline` | Looking over a wooded ridge towards distant mountains | Check crowd occlusion and both world trees in one view |

The rigs stand about 1.77 m high. Nearby ground cells are 6.25 cm
wide. The generator draws small blades and flowers separately at this
scale. At coarser levels their colour and coverage are combined with
the ground.

Use `--pos X,Y,Z` to move both the build point and the camera.
`--view-pos X,Y,Z` keeps the original build point. Pair this with
`--settle-first` for a still image after a long jump. Freezing a tree
with `--no-stream` preserves the detail distribution at its build point.
In particular, an overhead build frozen at the trailhead can show
25 cm steps where a streamed camera sees individual grass blades.

Run `python3 tools/measure/crowd_terrain.py /tmp/forest-check` from the
project root after a release build. This captures the same view with
three different build and streaming conditions, reconstructs heights
from the depth buffer, then checks distant terrain in `ridgeline`.
Use a new output directory. `--check-only` repeats the analysis.

`voxel --depth-out ground.f32` writes a headless capture of the resolved
voxel world depth in metres along each unit ray. The output is row-major
from the top left, one little-endian float per pixel, with infinity for
sky. Characters draw in a later pass and leave these values unchanged.
Use `--no-cb` for individual ray measurements. Interleaved modes include
reconstructed distances.
