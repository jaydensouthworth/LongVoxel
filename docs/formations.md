# Moving voxel formations

Run `voxel --view --scene ridgeline64` for 65,536 moving walkers in a
procedural Alpine forest. The same scene opens in the editor with `--edit`.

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

Grounded patrols can share a march. Give each participating formation the
same `march: Some("west")` and set `grounded: true`. The planner accounts
for detours, estimates each walker's circuit time at its authored speed,
and sets the pace from the longest of those times. This keeps adjacent
companies from turning back through one another on steep ground. There
can be small timing differences as corners round to whole ticks. Use
separate names for groups that should move independently. Omitting the
name preserves full patrol speed. Individual gameplay orders always use
the unit's own speed.

## Editing and background previews

Use `scene.plan_crowd(Some(&previous))?` on the editing thread and
`plan.run()` on a worker. Pass the game's mint to `run_with` if sharing
an ID namespace. The plan holds the formation orders, rig inputs and
thread-safe world readers. These readers see live voxel edits. Discard
results superseded by changes to any of those inputs. A new preview
owns a new unit ECS. Use `try_sync_instances` for an in-place transform
when it applies. A patrol edit can keep the old immutable rig atlas.
`shares_models` plus `BodyRenderer::crowd_capacity` determine whether
the previous GPU allocation can serve the replacement.

If the composed world, authored voxel revisions, placement generation
and collision phases are unchanged, the worker may keep the previous
map for an identical grid extent. It still reserves all starts and turns.
It reuses a company's immutable paths only if that exact map, file
schedule, stride and every reserved cell match. Coordinated speeds are
calculated again. Play sessions skip this cache. `walk_stats()` reports
`reused_maps` and `reused_paths`.

The editor keeps rendering the last complete preview during planning.
One worker handles each batch of edits, with a single request pending
for the latest document. Save and Play become available after the
current routes succeed. An invalid route can be corrected or undone.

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

## Ordering units during play

Run `voxel --view --scene ridgeline64 --formation-demo`. To test the same
example in the editor, start with `--edit` in place of `--view` and
press **F5**. In the running game, **F4** shows the formation controls
and a strip of companies along the bottom of the game viewport.
The strip follows the game window size and pages through larger rosters.
Selection lasts for this run.

The example is opt-in. A scene can use formations without installing
an input handler or HUD. **F4** yields to a game binding even with the
example enabled. `--bench-orders` includes the example automatically.

| Control | Effect |
| --- | --- |
| Click a walker | Select its animated envelope up to the first terrain, actor or body hit |
| Ctrl-click | Select the walker's company |
| Drag across Game | Select intersecting envelopes including those behind cover |
| Shift with either gesture or a company on the strip | Add walkers |
| Ctrl+A or **all** | Select every walker |
| Right click | Rally on the voxel surface under the pointer |
| **H** or **hold** | Stop the selection where it stands |
| **P** or **patrol** | Walk back to each spawn and resume its route |
| Click empty ground or **clear** | Clear the selection |
| **Esc** | Leave pointer orders with the pointer free |
| **F4** | Return to the previous pointer mode |

The pointer reaches 4,096 metres. The diamond marks the requested centre.
**Routing** counts requests waiting for a route. **At slots** counts
selected walkers within 12.5 cm of their assigned position after finishing
their route. A walker can yield to a neighbour and leave the count briefly.
In game code, read `Snapshot::arrivals()` after capture for those two slot
counts. Hold, a return to patrol and deselection remove that walker.
Grounded ranks need a connected route within their sampled area. Units
unable to reach the area keep their preceding orders. A rally restores
the spacing and orientation of the selected authored slots, including the
gaps between companies. A blocked slot can shift to nearby walkable
ground. The terrain test considers solids including tree trunks. Selection
and orders are disabled during pause. **F7** steps the existing simulation.
**F5** Stop restores the original authored scene.

### Using the game API

1. On the simulation thread use `mark_units` or `mark_formation`. Pass
   `true` to add to the current selection. `companies()` returns counts
   by authored ID. `Snapshot::pick` and `Snapshot::select` can query
   a displayed frame off-thread with the frame's interpolation fraction.
2. Call `plan_selected` with `Destination::Rally(point)`,
   `Translate(offset)` or `Rejoin`. Translation shifts current positions
   including deviations around obstacles. The returned plan owns its
   inputs and shares read-only maps. Keep calling `step` during the search.
3. Move the plan to a worker and call `planner()`. Repeatedly call
   `next_batch(128)` until it returns `None`. Send each result back once.
   Smaller batches reduce latency. Stable unit IDs break ties. The
   requested slots are independent of batch size. For bulk plans,
   `next_batch_with(128, &mut searches)` uses the calling Rayon pool.
   Supply one reusable `PathSearch` per partition. The planner reserves
   slots in stable order before distributing independent searches.
   An empty slice runs the serial algorithm.
4. At tick boundaries call `apply_orders` with each batch and a reusable
   `PathSearch`. It connects the route to the walker's new position,
   checks its intent and reports accepted, unreachable and superseded
   counts. Diverted and relocated are subsets of accepted. `halt_selected`
   supersedes all outstanding routes for the selected IDs.

A single grounded plan reserves distinct goals on a half-metre grid.
It prefers a metre of separation, allowing a diagonal step of about
71 cm in crowded ranks. It accounts for stationary goals from earlier
orders. Separate concurrent plans can compete for the same open spots.
Patrol returns target the original spawns. Units without grounding
travel straight in 3D.

Use the Formation inspector’s `roam_m` to allow travel beyond the
patrol. The map includes the spawn and the route plus 14 m of clearance
and this additional margin on **each side** in X and Z. The default is
zero. The 112 m margin on `ridgeline64` leaves room to move entire
companies past the outer patrols. It increases sampling work and memory,
even if the player never issues an order. Each merged map has a limit
of 4,194,304 half-metre cells. This navigation area is independent of
the camera's draw distance.

Bulk routes use weighted A* (1.5 times the octile estimate) with a cost
for squeezing through narrow gaps. Shortcut probes grow exponentially
along the path and check each accepted segment against the same grid.
Individual `navigate_to` calls and patrol creation use regular A*.

The viewer allows four concurrent plans. A coordinator alternates
batches on a background pool of up to four search threads. The simulation
takes up to 32 batches per tick. It checks a
2.5 ms application budget between batches so a complex connector can
defer the rest to the next tick. A replacement or halt
can drop remaining work for a fully covered selection. For partial
overlap each walker's latest order wins. A slow simulation can hold the
last pose and catch up in groups of up to three ticks, preserving every
game step. The viewer logs the first result, completion, pending work
and peak lag. These are separate from wall frame times in the
[forest measurements](../tools/measure/formation-flight.md).

## Drawing

Each rig/clip pair shares a surface meshed from exposed rectangles, sampled
joint poses and a directional atlas baked from those poses at load. The atlas
stores material, normal and depth. Units projected to less than 32 pixels
switch to the atlas. The renderer restores depth per covered pixel, so
terrain, props and closer units can hide the silhouette. The material swap
and selection highlight are per instance. Camera subtraction happens in
double precision. Both paths draw in the same reverse-Z pass as bodies.

For close features, call `Model::refine(error_m, |surface| ...)` after
baking. Stamp one or more finer voxel grids on any joint. The first
stamp replaces that joint's rectangles, while the other joints share
their base vertices. Map grid corners to local positions relative to
the original joint's low corner. List grid planes where the slope
changes so a greedy face stays within one section. A tilted block, for
example, can use a rotation and an empty list on all three axes.

Choose `error_m` in metres from the difference between the surfaces.
A model whose nearest bounding point projects that distance to more
than one pixel uses the refined surface in the geometry pass. Both
resolutions use the same instance, pose, lighting and shadow data.
`Model::triangle_count` reports the fine count, `base_triangles` the
original count. `Frame::geometry_triangles` counts the actual draws.

Installing a refined model adds a 1536² D32 depth image (9 MiB).
In sunlight a depth-only pass draws visible refined instances into a
9 m square about a point 2.25 m ahead of the camera. The close surface
tests the same live poses against this image, with a filter corrected
for the receiver's slope. Shadows fade near the edges. This covers a
cast shadow on the character or another nearby refined character.
Off-camera casters can be missing. Ground silhouettes still use the
directional atlas. Without a fine model the image and these two
pipelines are never created.

The viewer logs detailed, distant and culled counts. Submitted counts
include units occluded by geometry. Frustum rejection never suspends a
unit's simulation. Sun visibility is sampled from the voxel tree and
interpolated over the character. Ground shadows are projected silhouettes.
These units do not populate the world tree, reflection queries, rigid-body
simulation, or per-character audio marker stream.

### Posing a nearby actor

A game that owns its crowd models can call `model.reserve_poses(48, 0.35)?`
before installing the table. This adds room for 48 instances of that
skeleton per frame to a pool shared by the whole table. The second number
allows 35 centimetres of extra reach when culling that model. Each live
part uses 48 bytes in each of two frames. A baked instance still uses
32 bytes per frame, including in a mixed crowd.

```rust
let applied = collector.push_posed(rig, actor, gradient, palette, |parts| {
    for (part, pose) in parts.iter_mut().zip(solve_pose()) {
        *part = PartTransform::from(pose);
    }
});
```

Supply a `voxel_engine::crowd::Pose` for each visible part in bake order.
The translation locates its low corner in character space, in metres.
`PartTransform::scaled` can stretch the local axes before rotation.
Untouched parts are hidden. Use the callback for visual work only.
It is skipped outside the frustum, at atlas distances and if the pool
fills. The returned boolean says whether it ran. Keep the actor's phase
close to its motion for fallback poses and projected ground shadows.
Inspect `Frame::posed_parts()` to size the pool. For additional cosmetic
detail use `Collector::eye()` and `pixels_per_metre(at)`. The collector
uses the rendering camera, including during a free flight.

### Interchangeable parts

Build a second `Model` containing each component once. Give it the same paint
mode and palette indices as the silhouette. Finish any close detail with
`refine`, then call `into_components()?`. Install both models in the table.
Only the silhouette needs a pose reservation.

```rust
let applied = collector.assemble(rig, library, actor, gradient, palette, 3, |parts| {
    parts.place(body, chest_transform);
    parts.place(hat, head_transform);
    if let Some((item, grip)) = carried {
        parts.place(item, grip);
    }
});
```

The part number is its original index in the library. Each placement can
have its own low corner and scale, including two uses of the same part.
A single actor owns the shadow, lighting and instance slot. Draws group
the placements by part and level of detail. In a table with a library,
allow 64 bytes per live part per frame for transforms and instance
addresses. The library discards its atlas images.

Supply an upper bound on placements (three above). If the pool cannot
fit that many, the whole figure uses the baked silhouette. The silhouette
also supplies the view at a distance, so choose one with similar shape and
allow enough extra reach in `reserve_poses` to cover the largest outfit.

Use `parts.shape(part, transform, sections)` to bend an attached piece.
Each shaped piece consumes two slots in the placement limit and pose
reservation. Supply three `crowd::Section` values in ascending local Y,
measured in metres from the low corner of the source grid. The vertex
shader interpolates XZ scale and offset between sections and holds the
ends constant. It applies the part transform last. Split long surfaces
at the bend in the detailed mesh. The caster uses the same deformation
as the visible surface. Use `Section::around` to pin the centre and
`Section::apply` to evaluate individual attachment points on the CPU.
Allow for the maximum displacement when reserving poses.

In a timed viewer run `LV_DUMP_LATENCY=frames.csv` records the mesh,
atlas and culled counts, submitted mesh triangles and posed parts for
the **draw** column. Join to the **gpu_frame** column to correlate the
submitted work with the corresponding GPU times. Mesh counts include
geometry behind opaque surfaces.

### Soft surfaces, palette colours and cover

`Model::bake_sculpted(parts, poses, phases, rounding)` takes one
strength per piece. Zero keeps the face normals. One uses a gradient
of the occupied voxels at each mesh vertex. The two tangent components
fit in the spare byte of the existing vertex. The atlas records the
resulting normals at bake time. The outline, surface position, material
boundaries and depth still come from the exposed voxel faces.

For grouped stamps on a single joint, call
`surface.bake_contact(reach_m, strength)?` after the last stamp in the
`refine` closure. The bake uses neighbouring faces of the same joint
to shade sheltered corners. Strength runs from zero to one. Contact
uses existing vertex bits. Separate moving joints still cast against
one another during the live shadow pass.

Use `model.set_carved_paint(index, paint)?` to add fine grain and a
narrow highlight along the cut edges of a detailed model. Grain follows
the original cell coordinates through motion and fades with distance.
The fine finish works in daylight and under local lamps.

Use `model.set_paint(index, Paint { albedo, roughness, f0, wrap })?` for
a material local to this model. Use linear RGB. All channels and finish
coefficients range from zero to one. `wrap` softens the diffuse light at
the terminator. Index zero is reserved for air. Palette and uniform swaps
run before the lookup, so multiple variants can share a finish or a
single variant can change the finish along with the colour. Unspecified
indices use the scene's materials. The first paint entry adds 4 KiB to
a model. Additional entries share that allocation.

Painted instances sample sky visibility through the world at two heights.
This lets a roof shade the character even with the sun behind the building.
Detailed meshes use 16 directions per height. Atlas instances use four,
sharing a workgroup between four neighbours in the draw list. Both detail
levels estimate diffuse shelter over 18 m. They do not account
for the actor's own parts or a neighbour blocking the sky. Installing
any painted model reserves four extra bytes per instance per frame.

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

Planning a large company interleaves ranks and files in batches. Each
batch plans in parallel. The next batch sees how heavily the earlier
routes use each half-metre cell. Units prefer alternate passages around
trunks and steep slopes. If there is only one usable passage, the whole
formation can still take it. These reservations apply during planning.
The live solver looks at the actual feet of nearby units every tick.

Grounded groups sharing a map also share a neighbourhood grid. Each tick
resolves nearby pairs, checks the corrected steps against obstacles and
tries to return each walker to its route. `Unit::position()` gives its feet.
`Unit::guide()` gives the planned route position. This is soft separation.
Ranks compress at a choke point. Walkers falling behind can briefly jog
to catch up, and some bodies can still overlap. Local corrections reuse
the first clear corner between pairs of cells. The engine checks every
corrected step against the ground snapshot.

For a group move, the route guide slows down when a queue develops.
When two walkers arrive from opposite sides, they can step around each
other and temporarily give up some personal space. Early arrivals can
step out of the way and return to their reserved goals. **Hold** keeps
the walker pinned where the order took effect. Use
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
45 seconds on each of two generated slopes with 32,768 walkers, then a
135-second circuit on the ridge with 65,536 walkers. For the circuit, each
unit must travel over 30 m from its start and later return within 8 m.
The test checks every swept step,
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
| `ridgeline64` | A wider approach to the same ridge | Test company pacing, forest traffic and all 65,536 submissions |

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
Pass `--double` to check the 65,536-walker view instead. Use a new output
directory for each run. `--check-only` repeats the analysis.

`voxel --depth-out ground.f32` writes a headless capture of the resolved
voxel world depth in metres along each unit ray. The output is row-major
from the top left, one little-endian float per pixel, with infinity for
sky. Characters draw in a later pass and leave these values unchanged.
Use `--no-cb` for individual ray measurements. Interleaved modes include
reconstructed distances.
