# LongVoxel roadmap

Three goals guide the work ahead. Keep the editor responsive while it
streams terrain. Let a saved game resume with every moving piece in place.
Trace every pixel at 2560×1440 within **4.00 ms for 99% of frames**.

See the [README](README.md) for what works today. The tasks below link
to sample scenes, regression tests and measurements.

[Editor](#editor-and-scene-authoring) · [Runtime](#game-runtime-and-saves) ·
[Rendering](#rendering-and-frame-time) · [Simulation](#simulation) ·
[Platforms](#platforms-and-packaging)

<a name="editor-readiness-ledger"></a>

## Editor and scene authoring

Open [Waystation](assets/scenes/waystation/waystation.scene.ron) in
[the editor](docs/editor.md) with `voxel --edit --scene waystation`.
Its three gates share a lantern template. One lantern is blue and another
burns brighter. Both customizations should survive a change to the template.

- [ ] Extend [source watching](docs/editor.md#watching-import-sources) to
  scenes, layers and [linked prefabs](docs/entity-templates.md). Show
  conflicts with unsaved edits and keep the last good scene on a failed reload.
- [ ] Let authors add, remove and reparent members of a prefab directly.
  Refresh affected instances incrementally. Check undo and redo, then
  save and reopen to verify inherited values, stable IDs and references.
- [ ] Keep picking, dragging and undo responsive while the world streams.
  Build large [spatial indexes](docs/spatial-queries.md) during loading
  and avoid recomposing unrelated entities when a simulation component or
  a reference in another place changes.
- [ ] Shorten the delay between moving a parent and seeing the exact
  geometry of its children. Measure [arbitrary rotations as well as turns
  around the vertical axis](tools/measure/selected-drag.md#latency-of-a-large-model-and-its-child).
- [ ] Reduce peak memory during model imports and world rebuilds. Measure
  [mixed-material edits](tools/measure/edit-storage.md) and large file-backed
  models at several levels of detail.
- [ ] Let authors create projects, edit streaming boundaries and reuse
  [world generator settings](docs/editor.md#worlds-and-brushes) across scenes.
- [ ] Save and switch dock layouts. Let a console error open the file and
  line that supplied the invalid value, including overrides in another layer.

### World size and visibility checks

The near and far windows follow the camera. Their widths set how much
terrain each tree covers. A landmark’s size, the atmosphere and intervening
terrain determine how far away it can be seen.
Keep these [regression checks](crates/voxel-scene/tests/distant_landmarks.rs)
when changing placement, storage or streaming.

| Check | Recorded result |
| --- | --- |
| Distant skyline | In clear air at 1440p, a 512 m wide, 1,024 m tall tower changed 22 pixels at 204.8 km and eight at 409.6 km in both directions. [Pixel comparison](docs/notes/2026-12-scene/landmark-pixels.png) |
| Precision on arrival | At ±2,000 km, a single 6.25 cm voxel matched the close-up at the origin, including after moving the camera sideways by one voxel. |
| Save and reopen | The tower views matched byte for byte after remapping material IDs and reopening. The near tree still distinguished a single empty voxel from adjacent stone. |

## Game runtime and saves

The [game loop](docs/game-loop.md) supports fixed ticks, queued commands,
versioned game state and terrain edits. The walking example can resume
mid-jump with an authored crate still falling.

- [ ] Extend [rigid-body checkpoints](crates/voxel-sim/src/physics/checkpoint.rs)
  to spawned and fractured bodies, joints and springs. Restore simulation
  IDs without collisions. Compare the resumed run with uninterrupted play
  at the same tick.
- [ ] Preserve active fluids across saves. Compare water levels and flow
  before and after restoring a draining lake.
- [ ] Add checkpoint controls to editor Play mode and keep runtime
  changes separate from authored layers.
- [ ] Move terrain compression and disk writes off the gameplay thread.
  Keep the existing recovery checks for interrupted saves and for pages
  that turn out to be corrupt on first access.
- [ ] Measure [scene changes](docs/game-loop.md#switching-scenes-in-a-windowed-game)
  from the travel request to the first controllable frame. Separate cold
  generation, cached loads, GPU uploads and startup. Reduce stalls on
  arrival and work that continues after cancellation.

### Actors, navigation and sound

- [ ] Connect [ground routes](docs/navigation.md) across maps and improve
  spacing when independently ordered [formations](docs/formations.md)
  converge on the same crossing. Check for stranded units after a terrain edit.
- [ ] Add animation state machines on top of [clip blending, root motion
  and markers](docs/voxel-animation.md).
- [ ] Extend [GLB support](docs/mesh-actors.md) to textured materials.
- [ ] Add mixer buses and obstruction tests for [spatial sound](docs/audio.md).
  Measure playback latency on physical devices.

<a name="standing-goals-of-the-engine-not-yet-met"></a>

## Rendering and frame time

**The full-quality target is still open.** Aim for a 1% low of **250 FPS**
in fullscreen Alpine at 2560×1440 with every pixel traced, streaming,
simulation and effects enabled. The engine reports the 1% low as the
reciprocal of the 99th percentile wall-clock frame time. That gives the
whole frame a **4.00 ms** budget.

### Measured baselines

These reference runs used an RTX 2080 SUPER and the renderer from
`53541cc`. The two Ridgeline flights follow different camera routes.

| Scene and route | Tracing | Duration | GPU p99 | Wall p99 | 1% low |
| --- | --- | ---: | ---: | ---: | ---: |
| [Alpine](tools/measure/native-full-rate.md#detail-selection-from-completed-gpu-passes) | Full | 40 s | 6.205 ms | 6.6993 ms | 149 FPS |
| Alpine | Fixed quarter | 12 s | 2.665 ms | 3.1486 ms | 318 FPS |
| Alpine | Fixed eighth | 40 s | 2.210 ms | 2.4864 ms | 402 FPS |
| Alpine | Adaptive | 40 s | 2.787 ms | 3.2534 ms | 307 FPS |
| [Ridgeline, 65,536 walkers](tools/measure/formation-flight.md#adaptive-detail-and-fixed-half-tracing), wide view | Full | 40 s | 4.572 ms | 4.9955 ms | 200 FPS |
| Ridgeline, round trip | Adaptive | 135 s | 2.525 ms | 2.9260 ms | 342 FPS |

GPU time alone exceeded the frame budget on both full-tracing flights.
Adaptive Alpine traced one quarter of the pixels on 63% of frames and
one eighth on the rest. Record that split alongside the frame times.
Use the [measurement kit](tools/measure/README.md) to reproduce a flight.

- [ ] Repeat these flights on the current renderer. Separate time spent
  rendering from CPU work, uploads and presentation. Include the worst
  four-second interval so short stalls stay visible.
- [ ] Keep detail stable during fast, low flights. Compare the [moving
  view](tools/measure/lod_lag_moving.sh) at 125–300 m/s with a settled
  reference. Check for missing fine geometry, darker distant forests and
  delayed detail after a turn.
- [ ] Extend [moving point-light shadows](docs/terrain-point-shadows.md)
  to terrain seen through clear materials and in water reflections.
  Check moving silhouettes, thin walls and newly exposed surfaces.
- [ ] Bring [skinned crowds under lights and over water](tools/measure/mesh-crowds.md)
  within budget at 256 and 1,024 actors. Test these separately from the
  large voxel formation scenes.
- [ ] Check [low-memory startup](docs/editor.md#starting-with-limited-graphics-memory)
  through scene changes and window resizes. Track peak GPU memory, time
  to first frame and time to restore full local detail.

### GPU performance experiments for later

When revisiting the **4.00 ms target at 1440p**, profile the slowest 1% of
frames on the Alpine and crowded forest flights. Start with the costliest
pass on each route.

- [ ] **Lighting.** Measure repeated shadow and bounce rays. Test sharing
  results across nearby samples and invalidating only the regions affected
  by moving lights, blockers and edits.
- [ ] **Crowds.** Test compacting visible parts on the GPU before indirect
  draws. Count vertices skipped and include the cost of culling. Check
  narrow openings and shadows cast by figures outside the view.
- [ ] **Voxel traversal.** Measure cache misses, divergent rays and register
  spills. Try grouping nearby rays that visit the same upper tree nodes.
- [ ] **Memory and resolve.** Correlate long frames with VRAM pressure,
  streaming uploads and reconstruction traffic. Test smaller transfers
  and fewer full-screen reads.

Repeat matched camera runs at unchanged quality. Report GPU pass times,
wall p99 and mean time of the slowest 1% separately. Compare moving images
and depth, keeping full tracing, fixed fractions and adaptive runs distinct.

## Simulation

Further work on water, smoke and debris is deferred. The
[simulation design notes](docs/notes/2026-12-physics/README.md) document
earlier experiments. Reproduce the reported issues on the current build
before using the old timings as a baseline.

### Water

- [ ] Make picking, particles, rain rings and body rendering agree on the
  surface of simulated water sheets. Check partially submerged objects and
  narrow channels where sheets meet individual liquid voxels.
- [ ] Keep reflections and refraction coherent as a lake drains or the
  camera moves. Use `--sheet-truth` to compare the visible bed with the
  reference and aim for a colour error below 2 levels out of 255.
- [ ] Return settled water to the terrain when its level changes. Investigate
  tiles that remain allocated after `--lake-test 400 --dig 12` and floating
  debris that occupies simulation slots indefinitely.
- [ ] Scale active water beyond the 4 km tile map. Test coarser cells
  for distant rivers and carry foam and spray with the current.

To check the seams reported on an excavated lake bed, run Alpine with
`--view-pos 29781.7,1156.5,30121.2 --yaw 183 --pitch -22 --dig-at 29762,1151,30119 --dig 8`.
Compare the first few seconds with the settled view.

### Smoke and dust

- [ ] Review smoke in motion at full and fractional trace rates. Check
  dotted edges behind trees, changes in voxel size with distance, and
  how plumes overlap particles, moving bodies and reflections.
- [ ] Profile gas simulation, grid preparation and drawing separately.
  Compare a single plume, several overlapping plumes and a camera inside
  dense smoke. Keep the simulation within its fixed tick.

### Debris, trees and bodies

- [ ] Reproduce the intermittent unsupported fragment in
  `--blast-test 12 --pitch -33`. Check support again after a later edit
  removes the ground underneath settled debris. Track missed simulation
  ticks separately from the final count of hanging pieces.
- [ ] Investigate the first fracture stall, limit memory used to track
  settled pieces, and check for visible jumps when they become terrain.
  Recheck trees after another cut or a flood.
- [ ] Add collision layers, contact events, triggers and kinematic bodies.
  Exercise the existing [hinge limits and motors](crates/voxel-sim/src/joints.rs)
  with connected assemblies under load.
- [ ] Extend [soft bodies](crates/voxel-sim/src/soft.rs) with rigid-body
  contact, self-collision, wind and tearing. Explore impact damage and
  structural failure beyond fully detached pieces.

## Platforms and packaging

- [ ] Verify [player packages](docs/project-packages.md) on more operating
  systems and CPU targets. Document the build requirements for each and
  rebuild only changed dependencies.
- [ ] Test [controls](docs/editor.md#gameplay-controls) on physical gamepads
  and support multiple controllers. Extend gamepad support and native audio
  playback beyond Linux.
- [ ] Verify [save recovery](docs/game-loop.md#save-and-resume-the-walking-game)
  on Windows after an interrupted write or a corrupt primary save.

Longer-term work includes game UI layout, localization, accessibility,
scripting, replay and network replication. The
[cross-game scenarios](docs/design/engine-readiness.md#cross-game-checks)
describe where to test shared engine features.
