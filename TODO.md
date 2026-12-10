# TODO

What has been put aside, and where to pick each thing up. Kept true as work
lands: an entry goes when it is done, not when it is started.

**Physics, water, smoke and debris are paused as of 2026-12-10** (by the
user: the scene format and the entity model come first, to prepare for an
editor). Four pieces of work were still in flight when that was said and
are let land; nothing further is started in these areas until they are
picked up again. The bar when they are: finished, not stopgaps.

Reviews and designs referred to below are in `docs/notes/2026-12-physics/`.

## Now: scene format and entity model

In the user's order. Nothing here is designed yet.

1. **Scene format and entity model.** A scene saved and loaded: edits, placed
   things, simulation entities. One entity model for the engine (the ECS is
   inside `voxel-sim` today): cameras, lights, emitters, placed assets as
   entities, so that an editor has something to list and select. First
   deliverable: the alpine test scene as an engine scene like any other, not
   a scene wired into `main.rs`, `viewer.rs` and `scene_sim.rs`.
2. **Free placement.** Prefabs sit on a 1 m grid, axis-aligned. Any position
   and angle, still right from far off.
3. **Import.** `.vox`, a voxeliser for meshes with a palette mapped to
   materials; and a mesh path beside voxels - low-poly models in the voxel
   style for characters, drawn as meshes. Coarse levels by averaging for
   stored voxels; what stored voxels cost; single edited voxels not drawn far
   off.
4. **Local lights.** Sun and sky only today (torches, emissive voxels,
   interiors, caves, night): touches the lighting cache.
5. **UI layer.** Text, HUD, gizmos, debug drawing, picking. To be robust (a
   real UI system) and very cheap a frame.
6. Alongside: moving characters (animation, a controller, gameplay queries),
   audio, input mapping and a game loop outside the test viewer, navigation,
   graphics settings.

## Standing goals of the engine not yet met

- **250 fps 1% low at 1440p at the best picture.** Fullscreen, a quarter of
  the image traced each frame: 215 fps 1% low. The governor holds 280 by
  tracing an eighth or a sixteenth while the camera moves (the default).
  Ten blasts in view: 253-262.
- **Sub-pixel LOD at speed.** 0.1% of pixels lag at 125 m/s, 4.9% at 214 m/s.
  The streamer generates about half of what 250-300 m/s near the ground
  needs. The forest LOD-ring fix is written and off (`place.rs`): it made
  detail arrive later at speed.
- **Streamer round trip.** `LV_TEST_ROUND_TRIP=1` (away 300 m and back):
  the streamed tree differs from a fresh build. Not known whether the
  streamer or the comparison is wrong.
- **Far forest** about 8/255 darker than its voxels at 1-4 m cells.
- **The user has not signed off** on: smoke, moving bodies shaded at half
  resolution, simulated water, felled trees and debris in motion.

## Water

Done and on `main`: sheets that carry waves and millions of columns
(`voxel-sim/src/sheet.rs`); a lake's cells held or taken and given back;
ground under a tile found off the simulation's thread; the pass that lays
sheets in by what the ray met (`shaders/sheet.comp`, `sheet.glsl`); a sheet's
sample made to read as the lake's; thin films as wet ground; `--sheet-truth`,
`--sheet-bench`, `--lake-test`, `--spring-test`.

In flight when paused (see the end of this file for how each landed):
- a taken lake drawn where the simulation has it; banks and films as the
  renderer expects; water above the eye mirroring (`water/lake-in-motion`);
- bodies floating on and carried by sheets; the voxel-at-a-time liquid
  standing down where sheets are (`water/meets-physics`).

Open:
- **Bodies, particles, rain rings and foam on sheets.** They ask the tree for
  water and find none: a body under a sheet's surface is cut off at the
  waterline; no foam or rings on a stream (`body.frag`, `psim.comp`,
  `landing.comp`; render review, proposal 8).
- **Flow that reads as flow.** White water by Froude number and drop, foam and
  spray carried by the current (research, proposal 5).
- **The same water, to the number.** `--sheet-truth`: 2.6-5.6/255 near the
  eye, 12 at 300 m and 8 degrees; the aim was under 2. What is left is the
  bed seen along the unbent ray (render review, proposal 9: a re-walk list).
- **What the pass costs.** A third dearer after its fix round than before it
  (cause not found); level tiles over the whole view 0.19 ms at a sixteenth,
  0.48 at a quarter.
- **Beyond the 4 km tile map**, the far tree, and coarser cells (4 m, 16 m)
  for more than about 4 km2 awake (research, proposal 6).
- **Water in the tree for what has come to rest elsewhere.** A lake that
  settles at another level stays the simulation's to draw for good; giving
  it back needs the source to say where its water stands (source-release
  design and its cross-check).
- **Eight tiles stay taken** after `--lake-test 400 --dig 12` since the
  ground of a cell is asked of its voxels; asleep, not stepped. Cause not
  known. Ground under a tile: 37 ms of a thread.
- **The lake's own water** (water-smear diagnosis and cross-check): shadows on
  a pool follow the bed's slope, not the tree (`shade.comp`, `sunOnWater`);
  near the eye the mirror is a smooth warp, the one thing in the frame that
  is not blocky (`water.glsl`: a facet a voxel); the reflection goes soft
  whenever the camera moves (`resolve.comp`, `fetchMirror`); a weave on any
  water that mirrors a busy scene while turning at a sixteenth; every raise
  of a flood a new plane of lighting texels.
- **No way to show it off.** Viewer keys for a large spring or a wave; a
  tour stop.

## Smoke and dust

In flight when paused: smoke as a picture of its own, made every frame
(`smoke/own-layer`). Its first build removed the smear, the ghost and the
tracing pattern, and thick smoke read as a wall of grey rock.

Open (to be made true when that branch lands): see the end of this file.

## Debris, trees and bodies

Done and on `main`: nothing is written into the world while moving or with
nothing under it; felled trees are cheap bodies and all come to rest; what a
dig leaves hanging comes down (`rubble.rs`, `fracture.rs`).

In flight when paused: the second round (`fix/midair-freeze`): the first
review's nine findings, pieces that vanish when their slots are reused, a
felled tree at rest leaning on its own boughs.

Open:
- **Bodies as drawn**: no shadow on one another, not in the water's mirror,
  edges not anti-aliased, shaded at half resolution while moving (unseen by
  the user).
- **Shimmer where rubble settles** (suspected, not confirmed): every settled
  piece marks a box of the picture as just changed for 96 frames, and a
  fifth box is merged into the first (`renderer.rs`, `note_changed_box`).
- **The first blast of a session** stalls a step for 190-270 ms.
- **The rest of a physics system**: a character controller, triggers,
  collision events and layers, kinematic bodies, queries for gameplay;
  joints with limits and motors enough for vehicles and ragdolls; soft
  bodies against rigid ones and themselves, tearing, wind; bodies that dent
  or break on impact; ground that gives way beyond the islands a dig cuts.

## How the four in-flight pieces landed

(Filled in as each is merged.)
