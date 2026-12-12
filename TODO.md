# TODO

The [editor readiness ledger](#editor-readiness-ledger) tracks the current
scene, placement, import, lighting, UI, character and audio work. The
[performance ledger](#standing-goals-of-the-engine-not-yet-met) records the
1440p frame-time target and the latest fullscreen measurements.

What has been put aside, and where to pick each thing up. Kept true as work
lands: an entry goes when it is done, not when it is started.

**Physics, water, smoke and debris are paused as of 2026-12-10** (by the
user: the scene format and the entity model come first, to prepare for an
editor). Four pieces of work were still in flight when that was said and
are let land; nothing further is started in these areas until they are
picked up again. The bar when they are: finished, not stopgaps.

Reviews and designs referred to below are in `docs/notes/2026-12-physics/`.

## Now: scene format and entity model

In the user's order. The design for the first item is
`docs/design/scene-and-entities.md` (proposed 2026-12-10; sixteen steps, each
with its check). **A scene has no size** (the user, the same
day: no 65 km limit; a massive generated map with hand-made places in it is
the ordinary case): the design's section "The world has no edge" and its
step 4b, which makes the detailed and far trees windows that follow the
camera. The readings of the code it stands on, the
three designs it was joined from and their judgements are under
`docs/notes/2026-12-scene/`.

Steps 0 to 3 are done (each has an "As done" under it in the design): the
block that must not move (`tools/measure/scene_golden.sh`); an edit seen
at every cell size; the alpine scene opened from
`assets/scenes/alpine/alpine.scene.ron` through a registry
(`crates/voxel-scene`), every part of it still made by its own code
(`voxel-app/src/alpine_content.rs`), with a second scene of nothing but
the engine's own beside it (`--scene yard`); and the simulation made by
the scene - a `sim` table names its parts, `Scene::simulation()` makes
them of the scene's own voxels and materials, and everything that
simulates begins at `scene_sim::simulation(&scene)`. The yard's is all its
file's (a crate of its own oak, its materials' weights).

Step 4 is done. The viewer and headless renderer share `Live::frame` and
announce voxel changes through `Live::changed`. In the alternating tiled
benchmark the old build's 1% lows were 305 and 297 fps, and the merged
build's were 310 and 297 (commit `9e8e565`). The fullscreen performance
target is tracked below.

Put aside by step 4:
- `--sheet-truth` still makes its frames itself, on `Live::streamer()`.
- The four tests of the simulation (`--blast-test`, `--hang-test`,
  `--lake-test`, `--spring-test`) hold it themselves and apply what digs
  did by hand: they have no streamer and no picture.
- Each frame's caller still builds its own `FrameSetup` and uploads the
  frame's lists to its own body, gas and sheet renderers (the viewer's
  beside its swapchain, a picture's inside `HeadlessRenderer`).

Step 5 is done: the entity store and the frame of a simulation are a
crate of their own (`crates/voxel-ecs`, on the standard library alone;
`voxel_sim::ecs` and `voxel_sim::app` are still their names from
outside), a thing has an id that is not its entity
(`voxel_ecs::id`: `World::spawn_id`, `World::by_id`), and what the
simulation publishes of a body has room for one (`BodyPose::scene`).

Put aside by step 5:
- `IdMint` begins at one every time: a save read in has to begin the
  count past the session ids it holds (step 13).

Step 6 is done: a scene is listed, changed, undone and written back
(`voxel-scene`: `Scene::list`, `get`, `apply(Change)` and the `Restore`
it hands back, the typed `set`, `save`), its rows are a world of
entities found by id with their parents reckoned in (`Scene::world`),
its effects and environment are made from its rows and counted when
they change, and layers that say where they are come and go
(`place.rs`, `places.index.ron`). The yard's file is in the writer's
one spelling and has an effect, a lantern on a post and a second view.
Step 7 moved Alpine’s authored content to files.

Put aside by step 6:
- The viewer follows live environment and effects revisions, preserving emitter
  state by scene ID. Cloud density, skip distances and shadows now bake on
  the GPU with no wait for earlier frames. Moving a cloud, tinting it or
  dragging an emitter reuses all three. A new sun direction recomputes
  lighting only. The [moving sun flight](tools/measure/native-full-rate.md#moving-the-sun)
  also exercises the terrain lighting cache under continuous edits.
- Structural changes can copy and recompose their authored layer. Updates
  to a Transform and its descendants now use the indexed pose path for both
  previews and committed drags. Other high-frequency changes still need
  measurements on large scenes.
- More clouds, places of harder wind or effects than the engine's
  tables hold: the first so many in the order of the rows, with a note.
  The nearest to the eye is the runtime's.
- A file's comments are not kept when it is written, but for those it
  begins with. A file kept by hand says so by its role (`Defs`).
- A typed error in a row (a number where a name is wanted) names the
  file and the line of the row as its own layer has it, also when the
  value at fault was laid over it from another.

Seen while step 4 was measured, and not explained (2026-12-10; the
numbers are under the step's check 3):
- One streaming benchmark flight of the new binary took 2.77 ms where
  every other, old or new, took 2.83-2.86 (fourteen more of the new,
  fourteen of the old). It kept no log and did not come again.
- With either binary, about one such flight in ten has the streamer make
  half its usual passes (125-135 of some 240), with the coarsest waiting
  block at 3-8 px where it is 1.8. Those flights take what the others
  take. Whether it is the machine's other work or the streamer's own is
  not known: nothing was run to tell.

Step 7 is integrated. Alpine loads its palette, simulation definitions,
effects, cameras, emitters and tour from RON layers. The yard and Alpine
choose viewer build and pour materials in their scene files. The terrain
generator remains registered code. Regenerate the Alpine setting with
`voxel --author alpine`. See the checks under step 7 in the design.

One count the blast test prints is not a value: its pieces left hanging
are 0 or 1 from run to run with one binary (2026-12-10: three and three,
old and new turn about, twice over; with one hanging the test says
FAILED). The golden script keeps it out of the block, with the counts
that go with how threads fall.

## Editor readiness ledger

The goal is a general-purpose voxel engine. The [cross-game checks and
editor direction](docs/design/engine-readiness.md) separate shared engine
work from editor tools and game-specific systems. Start with
[the docked editor](docs/editor.md) using `voxel --edit --scene waystation`.

| Area | Working in the engine | Still open |
|---|---|---|
| Scene format | Authored scenes, edited terrain, places, simulation definitions, undo and walking checkpoints survive reopening | Runtime-spawned bodies and fluids in saved games |
| Engine-wide entities | Cameras, lights, emitters, actors and placed assets have stable IDs, parents and selectable rows. Model and light hierarchies support incremental duplication, deletion, reparenting in world or local coordinates, and undo. | Large branches during live streaming and structural changes to simulation components |
| World queries | [Spatial selection](docs/spatial-queries.md) for authored entities and moving actors includes screen rectangles, rays, boxes, proximity and nearest objects at ±2,000 km. [Group commands](docs/spatial-queries.md#editing-a-selection) move, rotate, scale, copy and delete branches with undo. Moving 256 of 100,000 posts took 1.49–1.85 ms p99 on the CPU. | Schedule large index builds during loading. The editor now selects posed actors, placed models and linked instances by rectangle |
| Reusable entities | [Linked prefabs](docs/entity-templates.md) with capture, nesting, runtime spawning, [field comparison, selective revert, variants and sharing](docs/editor.md#comparing-prefab-overrides), unpack and undo. See Waystation | Automatic source refresh, direct editing of prefab structure and incremental update of many instances |
| Project assets | [Editor reference searches](docs/editor.md#following-asset-references), [source watching](docs/editor.md#watching-import-sources) and [verified player builds](docs/editor.md#building-a-player) follow game files, layers, templates, imports, inactive entities, saved places and current terrain revisions. Packaged players start in a selected scene. | Scene and layer file watching, incremental rebuilds and distribution across platforms |
| Free placement | Arbitrary position, rotation, pivot and uniform scale. Saved models and edited landmarks affect the skyline at 409.6 km. | Reduce latency when transforming large or nested models |
| Import and storage | Managed VOX, OBJ/MTL, GLB and WAV import, [source tracking and replacement](docs/editor.md#replacing-a-model), palettes, [voxel region copy, cut, rotate, paste and model extraction](docs/editor.md#voxel-regions-and-reusable-models), coarse levels, paged storage and [repeated models in both trees](docs/editor.md#rows-of-models) | Reduce rebuild memory. Mixed blocks exceeding 16 materials still use 4,608 bytes for masks and materials |
| Local lights | Point lights with local refresh during movement, emissive voxels, sun shadows in single-tree scenes, separate cache keys for parallel rows, night and interior tests. [Scene updates and renderer uploads](docs/editor.md#point-lights) are incremental. Among 99,998 lights an intensity edit plus undo took 0.067 ms p99 on the CPU. | Moving-body shadows on terrain in reflections and through transparent materials |
| Editor UI | [Live graphical editor](docs/editor.md) with keyboard and pointer navigation, Vim motions, group selection, snapped gizmos, [shared property editing](docs/editor.md#inspector-controls), animation and marker editing, patrol routes, source browser, camera controls isolated Play, [console and CPU/GPU profiler](docs/editor.md#console-and-profiler) | Reusable layouts, source navigation from errors and continued responsiveness under load |
| Scene creation | Workshop, Empty, Alpine range and Asteroid belt use game-provided scene recipes. Save As makes a copy. [Linked variants and layers](docs/editor.md#editing-layered-scenes) combine inherited terrain, private sculpting and sparse entity overrides | Project creation, reusable generator tools and editable streaming regions |
| Characters | Animated voxel rigs, [skinned GLB actors](docs/mesh-actors.md), [interruptible clip blending](docs/voxel-animation.md#changing-an-actors-motion), [fixed-tick animation events](docs/voxel-animation.md#animation-events), [controller-driven root motion](docs/voxel-animation.md#root-motion), posed picking, grounded controller, collision queries, water reflections, sun and local shadows, optional inline ray queries, shared reverse depth | [Crowds under lamps and over water](tools/measure/mesh-crowds.md) beyond 64 actors |
| Large battles | [65,536 moving units](docs/formations.md) with stable IDs, interpolated animation, terrain routes, shared patrols, collision and separation checks, editable paths and depth-tested level of detail. [Fullscreen forest runs](tools/measure/formation-flight.md#adaptive-detail-and-fixed-half-tracing) reached 342 FPS at the 1% low for 135 s, 331 on the slope and 306 with moving sun and lamp. [The optional formation demo](docs/formations.md#ordering-units-during-play) with an in-game roster, drag selection, rally, hold and return and a [full forest rally](tools/measure/formation-flight.md#rally-through-the-forest) reached 336, 323 and 296 FPS on adaptive tracing. All 65,536 walkers reached their assigned slots | Navigation between maps, stronger crowd separation and full tracing below 4 ms |
| Audio | Sound auditioning, event binding on the timeline, spatial one-shots and loops, [overlapping impact sounds and animation markers](docs/audio.md#overlapping-effects-and-footsteps), Linux output and offline WAV mixing | Native playback on other platforms, mixer buses and occlusion |
| Game runtime | Fixed ticks outside the viewer, [slow motion and fast-forward](docs/game-loop.md#slow-motion-and-fast-forward), [versioned game state and pending orders](docs/game-loop.md#save-game-owned-state), voxel navigation, live graphics settings, rebindable keyboard, mouse and one Linux gamepad | Physical controller checks and support on other platforms |
| Full-quality performance | [Private 1440p Alpine](tools/measure/native-full-rate.md#detail-selection-from-completed-gpu-passes) on the RTX 2080 SUPER reached 307 FPS at the 1% low on adaptive, 402 at fixed eighth, 318 at fixed quarter and 149 at full rate | 250 FPS at the 1% low with every pixel traced. Track full-rate, fixed fractions and adaptive quality separately across game workloads |

1. **Scene format and engine-wide entities.** Scene files already load,
   save and undo entity-row changes. Cameras, lights and emitters can be
   listed by stable id in the scene's ECS world. Alpine's authored content
   now loads from files. Authored bodies, joints and sources participate in
   simulation, and a picked body resolves to its scene id. Play, pause,
   step and stop share a scene API. Stopping after dig, pour and throw
   restores the yard's authored bytes and packed voxel tree. Placed entities
   persist in scene RON. Authored voxel layers save shape records and sparse
   256 m region packs with independently compressed 16 m sub-blocks. Loading
   resolves materials by name and loads decoded clean pages within a configurable
   byte budget. In a 64-site test with 16,384 mixed chunks, peak RSS fell
   from 93,664 to 20,008 KiB. A trip from −204.8 km to +204.8 km and back
   restored the near-tree geometry and materials. Opening an indexed region
   now reads its chunk summaries. Exact voxel queries fetch compressed pages
   on demand. On a 19.5 MB fixture, indexed startup read 152,355 bytes.
   A private hard-link snapshot opened in 4.22 ms with zero payload reads.
   A verified copy across filesystems took 23.56 ms. Both used zero idle
   region descriptors. A 2,048-region test spanning 524 km opened and
   recovered all sites under a 12-descriptor process limit. Legacy files
   rebuild the index one page at a time. The walking game can save a running
   session with its exact terrain edits. Runtime-spawned bodies and fluids
   still need persistence. Simple structural edits now update individual
   rows. In a 100,000-entity layer, deleting and restoring a middle leaf
   took 0.405 and 0.517 ms p99 on the CPU, including inspector drawing.
   The previous path took 80.54 and 76.92 ms. With 50,000 parent-child
   pairs, the new timings were 0.767 and 0.772 ms. With 99,999 point lights
   in 3,125 families, deleting and undoing a leaf near the front each took
   1.12 ms p99. Removing and restoring a placed model in the middle of a
   100,000-row scene fell from 73.01 and 75.12 ms p99 to 0.74 and 0.91 ms.
   The source grid and coarse levels are released with the last user of
   a slot. A group of 32 rows in the same scene now takes 0.48–0.49 ms
   to delete and 0.58 ms to restore at p99. Reading each component once
   reduced a 1,024-model restore to 2.67–2.77 ms p99. With distinct
   positions and eight rotations, restoring took 3.40 ms and duplicating
   took 3.74 ms. [Structural edit timings](docs/editor.md#changing-a-branch).
   [Reparenting](docs/editor.md#attaching-and-detaching-a-branch) kept
   the same 1,024 models in place in 0.61 ms p99 or moved them to their
   new parent in 1.38 ms, including inspector drawing on the CPU.
   [File-backed scene data](docs/design/scene-and-entities.md).
   In a 100,000-row yard, moving a placed asset or a lantern on its parent now
   updates the affected bounds, picker and emitters. Across 1,000 drag steps,
   authored changes took 17.00 µs p99 and transient previews took 15.12 µs p99.
   These times cover the scene change on the CPU. Moving copy preparation to
   the worker reduced the 100,000-post upload p99 from 19.82 to 2.40 ms in
   the quieter run. With concurrent builds, the repeat went from 9.21 to
   7.51 ms. Both runs rebuilt the same 3,930 regions.
   Edited 1 m blocks now use 512 bytes of mask and material payload for one
   material with a single exception, 1,024 for two materials and 2,577 for
   a palette of up to 16. In a 16,384-block test with two edits each, process
   RSS dropped from 79 to 15 MiB. Capturing a 5 m cube, filling it, undoing
   and redoing it took 0.95–1.02 ms p99 on the CPU, down from 38.5–38.6 ms.
   [Edit storage and brush measurements](tools/measure/edit-storage.md).
   A grouped brush stroke, undo and redo restore the packed near/far trees
   and saved bytes. The editor can stamp directly on visible surfaces. A
   private window at +2,000 km X and −2,000 km Z saved and reopened a
   seven-voxel-wide stamp. Foreground bodies and animated limbs blocked
   the stroke. The brush now casts moving previews on a worker. All 160
   Alpine targets matched synchronous casts. At spawn the UI submitted
   a query in 0.071 ms p99 and received the exact result in 5.46 ms p99
   end to end. [Voxel brush controls](docs/editor.md#sculpt-authored-voxels).
2. **Free placement.** Place assets at any position and angle and keep them
   recognizable at coarse LOD. Hand-placed models now accept position, pivot,
   quaternion rotation and uniform scale. Sampling uses the world’s 6.25 cm
   voxel grid up close. The packed tree keeps painted materials on a vertical
   wall even when the whole block is solid. The live repaint test compares
   streamed material, colour and normal data with a fresh build.
   The yard uses this path for walls, a post and a cairn.
   Alpine's procedural forest retains its block-aligned instance path.
   Check sight distance independently of travel distance. In clear air, a
   kilometre-wide authored landmark with an unobstructed view should change
   the rendered skyline from at least 200 km away, in both positive and
   negative world coordinates. Compare against the same view without it.
   Approach it, check fine detail, edit it, leave, reopen the scene and
   verify the edited skyline again. Cover voxel edits and placed models.
   Voxel edits pass the signed 204.8 km Vulkan check. Each 512 m wide,
   1,024 m tall test tower changes 22 pixels in a 4 by 6 pixel rectangle
   on the 1440p skyline. At 409.6 km the same tower changes eight
   pixels in a 2 by 4 rectangle in both directions. After saving, changing
   the stone material ID and reopening, each full image matches its original
   byte for byte at both distances.
   On arrival, the detailed tree distinguishes a single 6.25 cm air cell
   inside each tower from the adjacent stone, including after the ID change.
   A live edit and Stop update the far buffers while the camera stays
   still. A separate CPU test traces the packed far cells
   of reopened, pivoted file models at ±204.8 km and picks their stable
   entity IDs on arrival. A second Vulkan comparison opens two RON-authored
   facades assembled from a shared file model. Each facade is a single
   voxel thick. At 409.6 km the original east view changed one pixel.
   The far builder now combines the opaque projected faces of adjoining
   and overlapping panels. At 204.8 km the facades change 21 pixels in
   either direction. At 409.6 km they change six east and four west.
   Saving and reopening after a material ID change reproduces all four
   views byte for byte. [Skyline pixel comparison](docs/notes/2026-12-scene/landmark-pixels.png).
   Sampling a block of 64 coarse cells in the
   128-panel fixture took 12.58–13.30 µs p99 with no warm allocations,
   up from 7.84–7.93 µs before joining the faces. Live placement
   replay matches a fresh build’s packed material, colour and normal data
   on the yard, including the 100,000-placement case.
   The six-kilometre test checks that the detailed tree retains a wall of
   nine 6.25 cm voxels when the camera is 6 km away. The 204.8 km test
   measures a rendered landmark against the empty skyline. Visibility
   depends on projected size, occlusion and atmosphere. The
   [earlier LOD analysis](docs/notes/2026-12-scene/content-boundary.md)
   traced the original 1.3 km estimate to the switch to 1 m cells at 1440p.
   Alpine's moving detailed window is 65.536 km wide and its far window is 4,194.304 km
   wide. Both figures give the full width of the window.
   Viewer and headless dig, fill and effect tools now keep world positions
   in double precision. A gameplay regression places, targets and removes
   one 6.25 cm voxel at X coordinates of ±204.8 km and ±2,000 km and
   checks the adjacent ray misses it. A scene saved with individual edits
   at ±2,000 km recovers both exact voxels and their empty neighbours
   in the detailed tree after reopening and remapping the material ID.
   A 321×181 Vulkan close-up of each reopened voxel also matches the
   origin's silhouette pixel for pixel. All five Vulkan distance checks
   passed with the default material layout and again with optional
   two-material leaves. From 0.5 m away, the centred view changes 364 pixels. Stepping one voxel sideways changes 399
   pixels and clears the centre ray at all three sites.
   Guided tours retain fractional
   positions while walking and interpolating between distant stops.
3. **Import.** The CLI imports a selected MagicaVoxel grid into a named
   material model. The original yard arch contains 4,608 cells and occupies
   124 bytes as an LVM. The test checks the material of every input and
   near cell, the packed far silhouette, and the selectable placed entity.
   Reproduce it with [the yard import recipe](assets/scenes/yard-import/README.md).
   The same import command now accepts OBJ/MTL meshes. An asymmetric buttress
   with a concave opening and sloped timber occupies 170 bytes as an LVM.
   The yard test checks its material mapping, far representation and entity
   picking after rotation. See [the OBJ recipe](assets/scenes/yard-mesh/README.md).
   In the editor, drop a VOX, OBJ or import recipe on the window, or enter a
   source path in the asset palette. The editor builds and registers a project
   model that survives removal of the original source. A window test imported
   both the arch and the buttress, placed them, saved, removed the sources and
   reopened the scene. [Import controls](docs/editor.md#importing-a-source-model).
   Press A in the inspector to choose an imported model. The preview follows
   the surface under the pointer and uses the model’s pivot. Both the arch
   and the buttress passed placement, cancellation, save, undo and redo in
   the Vulkan viewer. The saved scene retains the entity ID. A procedural
   scene can create its first manual placement layer and place a model
   in the same session.
   Its near and far streamers and existing collision readers see the edit.
   Painted voxels keep precedence across placement, undo, redo and reopen.
   Browsing a file-backed model validates its palette and runs without
   expanding the grid. Placement and voxel animation use the decoded grid
   directly. On an 8 MiB gallery fixture, browsing took 0.22 ms and loading
   the first placement took 0.48–0.49 ms median. On a smaller fixture with
   a material change every voxel, first placement took 3.38–3.39 ms median
   and up to 4.77 ms. The combined CPU benchmark peaked at 16,752 KiB RSS,
   down from 24,772–24,776 KiB. Broader LOD measurements remain open.
   [File-model measurements](docs/design/scene-and-entities.md#file-model-loading).
   The [courier](docs/mesh-actors.md) uses a separate GLB path for direct
   rendering with vertex colours, articulated animation and shared scene
   depth. The Vulkan test counts the mesh, its shadow and the illuminated
   part above a wall separately at signed sites 2,000 km along each axis.
4. **Local lights.** The yard lantern now contributes coloured, shadowed light.
   Adding or removing one light among 99,999 now takes 0.181 ms p99 for
   the renderer's spatial update and first upload encoding, down from
   11.10 ms. Two 600-frame quarter-rate 1440p headless mine runs with
   100,000 lights and one edit per frame took 3.32 and 3.56 ms p99 through
   GPU completion. Concurrent compilation raised that to 7.88 ms.
   [Mine measurements](assets/scenes/night-mine/README.md).
   The Vulkan room test checks two receivers with independent blockers, a third
   receiver in the clear, cutoff radius and switching the lamp off. Results
   repeat with the room translated to world X = −2,000 km and
   Z = +3,000 km. Scene materials now accept emission. A closed-room Vulkan
   comparison shows an emitting ceramic panel directly and in water, and
   its light on adjacent plaster. Closing a shutter removes the contribution.
   Diffuse bounce rays reach 16 m. A single-voxel opening showed the emitter
   directly but produced no measurable bounce on the tested plaster patch.
   In the editor the Light component accepts intensity, radius and colour,
   including overrides of inherited values. A fixed patch of floor changed
   from black to red, back to black on undo, and to blue after a colour
   edit. Two floor patches reproduced their saved lighting on reopen.
   At 100,000 entities a field change, undo and inspector refresh took
   0.145 ms p99 on the CPU. [Light controls](docs/editor.md).
   Moving bodies now cast point-light shadows on other moving bodies.
   An L-shaped caster shadowed all 780 predicted receiver voxels. Moving
   the lamp and adding a second caster shadowed all 1,351 predicted voxels.
   Both results repeated at signed 204.8 km sites. The night mine now
   provides a 22 m walk through eight overlapping lamps and emissive ore.
   Its moving 1440p headless camera measured 1.523–1.531 ms GPU p99 with
   the eight lamps and 2.761–2.787 ms with 128. Moving a pump lamp behind
   a shale divider darkened the limestone wall while lighting the floor.
   [Mine scene and lighting measurements](assets/scenes/night-mine/README.md).
   Moving bodies also cast point-light shadows on directly viewed opaque terrain.
   At signed 204.8 km sites the shadow matched all 3,315 classified wall
   pixels, including 2,643 in shadow. Moving the caster between a red lamp
   and a blue one changed the correct channel. A separate green-emitting
   cavity retained its indirect light with the red lamp blocked. With eight
   overlapping lamps and one moving caster, this 1440p quarter-rate fixture
   took 1.729–2.083 ms GPU p99. Terrain seen in reflections or through clear
   media still uses the static lighting cache. [Terrain point-light shadows](docs/terrain-point-shadows.md).
5. **UI and picking.** Tab opens a viewer inspector with scene ID, name and
   world transform, plus visible corner marks around the selected entity.
   Pointer picking observes the letterboxed viewport and occlusion and can
   select a paused simulation body. Clicking a visible limb of a paused
   voxel character selects its actor. In the signed 204.8 km window test,
   clicks selected the worker’s shin, a foreground post, a simulated cube
   and the wall beside the worker. Clicking the ground cleared the selection.
   The hierarchy can frame a distant selection with F. A 1,100 by 620
   viewer jumped from spawn to a model at +2,000 km, then to another at
   −2,000 km and back, streaming each model into the space beside the inspector.
   **Ctrl+D** duplicates the selected hierarchy with fresh IDs and remaps
   its internal entity references. **Delete** removes a locally authored
   branch or disables an inherited one in the active layer. Each operation
   has one undo step. A window test at signed 2,000 km verified the saved
   copy and its ID, the hidden original and the weaker layer's original
   bytes. A separate check duplicated, deleted and restored an animated
   Walker. [Viewer controls](docs/editor.md).
   **N** creates a named camera, light, emitter or empty entity at the root
   or under a parent. A private window copied a previewed camera below a
   rotated, scaled parent. Both views showed the same marker width and
   brightness. It also created a point light and a scene’s first particle
   effect, then verified their saved parent IDs, undo, redo and reopen.
   Click a transform's position, rotation or scale to enter a world-space
   value. A test moved an imported arch with an off-centre pivot across
   signed 2,000 km under a rotated, 2× parent. It also applied a −72.5°
   rotation and 1.125 world scale, then verified undo and the reopened pose.
   Arrow keys and Page Up/Down move the selection along world axes by a
   voxel, or by a metre with Shift. The window test moved the yard post to
   (515.0625, 33, 507), saved it, then exercised undo and both redo shortcuts.
   The mouse can drag an axis handle. The private-window test moved the post
   by 0.2673 m along Y, then verified single-step undo, redo and cancellation.
   Handle tests cover projection at 500 km, letterboxing, display scaling and
   occlusion by a voxel, a placed model and a simulated body. Two fixed-quarter
   native 1440p Alpine flights with the inspector open measured 232 and 201 fps
   at the 1% low. The model, its children and attached lights now follow the
   pointer before release. Escape restores the original pose and release
   writes one undo entry. In the 1440p window the imported arch rose 87 pixels
   while held. Two full-rate runs pooled 3.227 ms wall p99 when stationary
   and 6.109 ms while dragging (310 and 164 fps). Drag GPU p99 was 3.146 ms.
   Two of the four drag intervals met the 4 ms wall budget. A further
   two-interval run after the release optimization reached 3.607 ms while
   dragging (277 fps) and 4.803 ms stationary (208 fps).
   Scaling the 8 MiB gallery on the CPU now takes 0.68 ms median, down from
   23.53 ms. Rasterizing a new 0.25 radian rotation takes 10.45 ms,
   down from 72.85 ms. The full file-backed scene update took 16.47 ms
   median. Releasing the displayed rotation committed it in 0.023 ms
   median and generated zero further geometry updates. The editor now
   prepares expensive grids for both a dragged model and its children on
   a worker and records the exact released pose. In a native 1440p test of
   a 7.96 MB arch, two drags with coarse preparation on the worker
   measured 3.88 and 3.38 ms p99. A separate 8 MiB model and child took
   47–48 ms median to publish their exact rotated geometry, down from
   158–161 ms with the general coarse builder.
   [Selected-object drag timings and viewport captures](tools/measure/selected-drag.md).
   W, E and R select move, world-axis rotation and uniform scale for a
   placed model. In the Vulkan viewer a drag around its authored pivot
   changed the silhouette and the model could be picked again. The
   parented arch also passed at X = −500 km and Z = +600 km with two
   display scales. The hierarchy lists scene entities by parent, including
   cameras, lights and emitters. Its inspector shows the composed values
   from the active scene layers. The private viewer selected a lantern
   through its parent and found a camera by stable ID. At 100,000 entities
   paging and rasterizing the list took 0.277 ms p99 on the CPU at 1×
   display scale. The camera inspector edits vertical field of view and
   exposure in the target layer. In the camera preview, changing 55° to
   28° widened the test marker from 66 to 136 pixels. Changing exposure
   from 0.5 to 3 raised its median red channel from 168 to 241. The same
   measurements returned after undo, redo and reopening. After a camera cut
   the renderer seeds one full frame before resuming sparse tracing. Across
   14 camera, exposure and reopen checks, the flat-sky 4 by 4 tile spread
   stayed at one 8-bit level at the 90th percentile.
   On a 100,000-entity scene the editor now updates the selected camera
   directly. Applying a field change and undoing it on the CPU took
   23.33–24.96 µs median and 25.19–26.30 µs p99, down from
   139.96–159.07 ms median for a full scene recomposition. The test ran
   128 pairs per field for FOV and exposure on the spawn and a second camera.
   A game can draw text, translucent panels, screen lines
   and world-space wire bounds over the finished scene. F3 shows frame
   performance and point-light ranges in both Play and Edit. The private
   window check toggled the HUD and resized from UNORM to sRGB. At
   1440p, the eight-light night mine HUD took 0.147–0.149 ms GPU p99.
   The Vulkan
   pixel test covers blending, multiline text and removing overlays on
   the next frame. [HUD and debug drawing](docs/overlay.md).

**Characters and gameplay queries.** F6 switches the viewer to a walking
character with gravity, jumping and sliding along walls. Its swept box
stops on a one-voxel wall at speed at both signed 204.8 km sites. In a
private viewer, the character walked 2.99 m and jumped 1.27 m before
landing. A grounded character can climb or descend up to 0.25 m per step.
The seven-tread viewer check stayed on each tread and stopped at the
thin wall. With stepping disabled it stopped against the first riser.
A natural 6.25 cm riser also passed in Alpine. The stair route measured
0.86 µs p99 per controller tick on the CPU. Gameplay can also raycast the physics voxel cache by phase and
material. The result includes the exact voxel, distance and entry faces.
Tests check a shot through water, a patched solid in that water and
restoration after collision-cache invalidation. Water now reflects moving
opaque voxel bodies. Translation and rotation moved an asymmetric
silhouette in the reflected image. An occluder blocked it and despawning
the body cleared its 69,312 reflected pixels within four quarter-rate
frames. In the crowded 1440p water room the highest GPU p99 was 4.867 ms.
Opaque voxel bodies cast sun shadows on one another. At both signed
204.8 km sites a rotating L-shaped caster shadowed 342 receiver voxels
in its final pose and released them on the first frame after removal.
The walker scene animates a 16-part voxel worker from an authored rig and
clip. Its 5,591 helmet and jacket pixels matched after translating the
actor and camera to either signed 204.8 km site. The worker renders
alongside physics bodies. Posing its parts took 1.69 µs p99 on the CPU.
See the [voxel animation guide](docs/voxel-animation.md) and [skinned mesh actors](docs/mesh-actors.md).

**Audio.** A scene can play spatial one-shots and loops using 16-bit PCM WAV
clips. The Linux viewer outputs stereo through PulseAudio or PipeWire, and
the CLI renders the same scene to WAV. In a private output device, 47,834
aligned frames matched the offline mix within one signed 16-bit unit.
Scene usage and measured mixer costs are in [the audio guide](docs/audio.md).

**Input.** Projects can map keyboard keys and mouse buttons to gameplay
actions. In F2 → Controls, players can replace or remove one binding,
add an alternate, restore the project default or save their choices for
the next launch. The private viewer walked at 4.50 m/s on either the
remapped right mouse button or the remaining W binding, including after
relaunch. Releasing both, losing focus or entering settings stopped
movement. The prior keyboard runs reached 7.00 m/s and jumped 1.274 m.
A Linux kernel virtual gamepad drove the native viewer at 1.756 m/s
with half stick and 4.500 m/s with full stick. Rebinding, unplugging,
reconnecting and regaining focus preserved the expected input state.
Physical hardware and other platforms remain open. [Gameplay controls](docs/editor.md#gameplay-controls).

**Voxel navigation.** A game can search the live collision voxels for a
grounded character route, with a bound on work per tick. The headless
scene command walked around an obstacle and up the authored steps to
(4.75, 0.25, 0.1375) m in 417 ticks. Tests cover blocked headroom,
unsupported crossings, signed ±204.8 km endpoints and replanning after
an edit or undo. Searches and routes survive distant edits. The 29-node
release search took 0.231–0.236 ms p99 warm. Four-node slices took
0.050 ms p99. [Navigation guide](docs/navigation.md).

**Game loop.** A game host can advance the authored scene at its fixed
simulation tick, queue inputs for particular ticks and present interpolated
poses between updates. The headless walking game ran the same eight inputs
and 120 simulation ticks at host rates of 30, 60, 144, 250 and 1,000 Hz.
Both the falling crate and player ended in the same poses. At 250 Hz the
CPU p99 for a fixed update with a moving crate was 0.059 ms across 16
fresh sessions. The walking game also restores the fixed clock, queued
inputs, character and authored rigid bodies. Fresh processes resumed once
in mid-jump at tick 25 and once in floor contact at tick 56. At tick 120,
each produced the same save bytes as the uninterrupted run, including at
signed 2,000 km sites. Replacing a slot keeps its previous distinct
generation. With the writing process interrupted immediately before the
final rename, a new process restored tick 56. After the primary was
damaged, restoring the previous generation reproduced the same bytes.
The upgraded host read walking checkpoints from before and after the voxel
material layout change, reproduced both airborne and grounded continuations,
and rejected changes to gravity or model contents. A ticked digging and
building run now survives a fresh-process round trip from the origin to
−100 km. Its 3,636-byte checkpoint reads zero terrain payload bytes on
open and 50 bytes on first inspection of the distant platform. Collision
restored the 2.125 m eye height on the platform and the 1.125 m eye
height in the excavated floor. After 144 ticks the resumed and
uninterrupted games wrote identical checkpoints. Core-only walking saves
retain their original bytes across changes to Alpine's terrain generator.
Scenes that use the changed generator reject their older checkpoints.
The interactive editor
can use the same session layer and still needs checkpoint controls.
[Game loop and sample command](docs/game-loop.md).

**Graphics settings.** F2 opens project and player display settings in
play and edit mode. Trace rate, adaptive fps target, presentation mode
and fullscreen can be changed while the scene runs. The interactive and
headless renderers start with the same authored camera. At 640×400 the
walker’s helmet and jacket covered the same 5,591 pixels in both at 36°,
and the same 1,771 pixels at 60°. Benchmarks use the
project defaults and command-line overrides. [Graphics controls](docs/editor.md#graphics-settings).

**GPU memory at startup.** At 2560×1440 the Alpine editor opened with
1.24 GB free on the RTX 2080 SUPER. Its full cached geometry needed
3.39 GB. The editor reserved 1.13 GB for rendering and loaded a coarser
0.09 GB starting world. Both windows kept their full reach. The first
streaming report counted 40,221 refinements and 33,135 still pending in
the 0.11 GB geometry budget. With sufficient memory, ordinary and
explicit full-detail Yard starts loaded identical trees. Full-quality
Alpine still exceeded the available memory on the loaded card. A failed
allocation now releases the partially created world, and a subsequent
upload on the same device succeeded. [Startup behavior](docs/editor.md#starting-with-limited-graphics-memory).

## Standing goals of the engine not yet met

- **250 fps 1% low at 1440p at the best picture.** On `0d5ed8c`,
  [Alpine](tools/measure/native-full-rate.md#retest-with-region-editing)
  took 3.13 ms wall p99 on adaptive and 6.66 ms tracing every pixel.
  The [65,536-unit forest](tools/measure/formation-flight.md#retest-with-region-editing-and-shared-patrol-paths)
  took 2.92 ms on the adaptive round trip and 4.99 ms at full rate in the
  shorter wide flight. A 1% low above 250 on adaptive can involve a
  substantial reduction in traced samples, especially with moving lights.

  Earlier baseline measurements follow. In 40-second private
  fullscreen trials on one GPU, adaptive met the target while tracing
  one sixteenth of the pixels on 94% of frames. Fixed quarter took
  4.62–4.65 ms wall p99 and full tracing took 8.91–8.98 ms after
  [moving hit decoding out of the walk](tools/measure/native-full-rate.md#decoding-after-traversal).
  [Same-adapter and cross-adapter flights](tools/measure/native-full-rate.md#same-adapter-and-cross-adapter-flights).
  Two earlier 40-second native
  fullscreen Alpine flights with streaming, simulation and effects
  measured 11.73 and 9.19 ms wall p99. Reusing the voxel address to
  select the octant reduced GPU pass p99 from 8.15–8.30 to 7.11–7.33 ms.
  Primary tracing alone took 4.47–4.58 ms median. All 1,400,835 checked
  depth samples agreed. [Native benchmark](tools/measure/native-full-rate.md).
  With every pixel traced, earlier headless Alpine flights on the RTX 2080 SUPER reached 123.96
  and 124.37 fps at the 1% low. The opt-in empty-space query preserved thin
  foreground geometry and measured 123.32 and 124.09 fps. These flights
  included streaming, simulation and effects. On the previous two builds
  primary tracing alone took more than the 4.00 ms whole-frame budget
  throughout all four measured full-rate flights. Two empty-space
  traversal variants lowered iteration counts but added 0.067 and 0.050 ms
  to matched median trace times, so both stayed out of the renderer.
  [Full-rate and quarter-rate comparison](tools/measure/README.md#full-rate-tracing-at-25601440).
  Storing one shared material ID per eligible leaf removes 339.38 MB
  of repeated IDs in the full Alpine cache scan. A 64 m meadow's actual
  uploaded geometry fell from 24.48 to 22.85 MB. It kept the same depth
  and albedo at every 1440p pixel. Full-rate GPU p99 stayed near 2.98 ms
  there. The full flight exceeded the available device memory during this
  comparison. [Geometry and frame timings](tools/measure/uniform-leaves.md).
  On one 1440p frame, a hardware query using 4 m boxes cost 0.635 ms
  above its device-local control. Replaying those bounds with the voxel
  tree in host memory saved 0.048 ms and reduced traversal from 22.8 to
  22.5 iterations per ray. An offline reference starting 1 m before the
  known hit took 11.4 iterations. [Matched ray replay](tools/measure/README.md#replaying-subtree-bounds-in-the-actual-primary-walk).
  Opt-in storage for leaves with exactly two materials removes 288,604,604
  bytes (9.46%) from the measured full Alpine geometry. On the 1440p forest
  it added 0.028 ms to median primary trace time. The default keeps the
  faster raw/single-material decoder. Full Alpine was compared on the CPU.
  Native albedo and depth matched in four smaller scenes.
  [Two-material residency and frame times](tools/measure/two-material-leaves.md).
  Alpine's near and far forests now use separate generator cache identities.
  Four fresh builds of the same 1.024 km far window using one, four and
  seven worker threads produced byte-identical cache files.
  Aligned 16-byte node
  reads brought the fixed-quarter native Alpine Play 1% lows to 237.69
  and 246.50 fps. The controls measured 225.74 and 237.22 fps. GPU-pass
  p99 fell to 3.401 and 3.392 ms. All four flights still had 17 recurring
  long driver calls. [Native timings and matched-frame analysis](tools/measure/README.md#primary-ray-node-loads).
  Prior native fixed-quarter Alpine Play flights on `4a1991c` measured 237.85 and
  230.44 fps at the 1% low. The matched controls measured 236.22 and
  226.87 fps. Reusing the completed render fence increased the interval
  between recurring driver stalls from 170–171 to 204–205 draws.
  [Native comparison](tools/measure/README.md#native-desktop-frame-times-after-the-presentation-change).
  The earlier fixed-quarter
  Alpine flights on `9e8e0af` measured 234/235 fps in play and 232/201 fps
  with the inspector open. Across the four runs, 84 of the 137 slowest
  paired wall intervals spent at least 0.5 ms inside the presentation call
  after the GPU fence signalled. All four missed the 4.00 ms wall p99.
  [Frame and GPU timings](tools/measure/README.md#fullscreen-editor-and-play-frame-times).
  On the RTX 2080 Super
  and Ryzen 7 9800X3D, four alternating fullscreen flights of the file-backed
  Alpine build (`e6b9ad9`, streaming and simulation enabled, 12 s) gave
  **304 / 304 fps** 1% lows with the default governor and **223 / 213 fps**
  at fixed quarter trace rate. The governor used a sixteenth for 75% and
  83% of measured frames, and an eighth for the rest. Fixed-quarter p99
  frame times were **4.48 / 4.70 ms**, above the 4.00 ms budget. The earlier
  ten-blast governor test measured 253–262 fps at the 1% low.
  Four fullscreen Alpine flights on revision `783fcc6` started their
  warmup on first present after surface configuration. Fixed quarter
  measured 222 and 216 fps at the 1% low (4.508 and 4.627 ms p99).
  Fixed eighth measured 274 and 272 fps (3.652 and 3.671 ms).
  The 12 s flight, frame counts and GPU timings are in
  [the measurement protocol](tools/measure/README.md#alpine-fullscreen-frame-time-profile).
  The later eight-second quarter-rate control runs measured 225 and 224 fps
  with effects, streaming and simulation enabled. Disabling all three gave
  251 fps. [Fullscreen timings](tools/measure/README.md#fullscreen-present-stage-control).
  On the integrated painted-material, emissive-light and inspector build
  (`6a6c072`), the full 12 s quarter-rate repeats measured 226 and 218 fps
  at the 1% low (4.43 and 4.58 ms wall clock). The inspector was closed.
  The traversal and resolve changes (`cecb665`) lowered GPU p99 to 3.42
  and 3.46 ms from 3.68 and 3.70 ms. Wall-clock 1% lows were 165 and
  234 fps versus 225 and 225 in the interleaved controls. Post-fence
  presentation reached 2.24 ms p99 in the 165 fps run. [Four-flight comparison](tools/measure/README.md#fullscreen-traversal-and-resolve-comparison).
- **Sub-pixel LOD at speed.** 0.1% of pixels lag at 125 m/s, 4.9% at 214 m/s.
  The streamer generates about half of what 250-300 m/s near the ground
  needs. The forest LOD-ring fix is written and off (`place.rs`): it made
  detail arrive later at speed.
- (Fixed 2026-12-10, for the record: "the streamer's round trip" was the
  test saying the camera once - the streamer now takes a camera it has not
  heard from for a quarter of a second to be standing still; and a block
  made coarse to nothing, which was not brought back when the camera
  returned, is remembered and looked into again; and uniform parts are made
  one block only where the whole is then fine enough for where it is - a
  slab of lake was asked for again at every plan from scratch, five to
  seven of them each time the camera rested, and a plan from scratch now
  finds nothing ("0 missed by incremental planning", which had never been
  0 by a lake); and an empty slot looked into more coarsely than the
  neighbour that led to it - a look is cut by the LOD rule at the slot's
  own distance - is remembered with the cells it was looked into with and
  looked into again when it is near enough for finer ones (after 200 km the
  far tree lacked a block of 16 that a fresh build had, with the trees'
  windows moving or without: `--shift-test`). `--stream-test` with
  `--edit-test` settles before it moves, goes off and comes back, and
  passes 60 m, 300 m and 6 km from the spawn; `--shift-test` ends its
  200 km with both trees a fresh build's and nothing missed by the planner.)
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

Also on `main` since (merged 2026-12-10): bodies floating on and carried by
sheets, shouldering water aside as they go in; the voxel-at-a-time liquid
standing down in the open, where sheets are (`water/meets-physics`).

**Not merged**: a taken lake drawn where the simulation has it
(`water/lake-in-motion`). See the end of this file.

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
  whenever the camera moves (`resolve.comp`, `fetchMirror`) - flying at 40
  m/s over the lake the water is 5.5-10/255 from the settled picture, and
  tracing again every pixel whose image is a guess halves that for 0.3 ms of
  the benchmark flight (tried and dropped, 780e41b); every raise of a flood a
  new plane of lighting texels. (After a turn the image is right at once
  since 780e41b: what is kept of a mirrored ray is read where it is fresh.)
- **A crater under the lake, seen through the water**: straight seams across
  it (a line through its middle, a square notch), and a pale lump that
  stands in it for the first seconds (`--view-pos 29781.7,1156.5,30121.2
  --yaw 183 --pitch -22 --dig-at 29762,1151,30119 --dig 8`). Not looked
  into.
- **What floats stays a body for good** (the review of `water/meets-physics`):
  wood from blasts by a lake fills the 416 slots. Also from that review: a
  floating piece that touches a bank is still written into the world there;
  water dug into from the side gives nothing a voxel at a time; a passage
  narrower than a cell ends in a wall of water; a body asleep on the bed is
  woken by every change of level; the pick ray goes through a sheet.
- **No way to show it off.** Viewer keys for a large spring or a wave; a
  tour stop.

## Smoke and dust

Done and on `main` (merged 2026-12-10; report and review:
`c1-smoke-final.txt`, `c1-smoke.txt`): smoke and dust are a picture of their
own, made every frame from the gas as it is (`shaders/gas.comp`, `gas.frag`,
`OverFrame` in `voxel-engine/src/gas.rs`) and laid over the finished frame.
Nothing of the gas is in the traced samples or their history: no smear when
the camera moves, no ghost after the gas has gone, no tracing pattern. Thick
smoke is world-anchored cubes shaded by where they sit in their billow, over
a soft veil; a blast's gas is let out by the dig's own change, thickest at
its middle. The simulation faults behind "freezes" and "flashes" are fixed,
with tests.

Open:
- **Nobody has seen it move.** Judged from stills at 100-400%. The viewer's
  path (`viewer.rs`) is compiled and has never been run.
- **What it costs.** One blast filling two fifths of the frame: 0.77 ms at a
  sixteenth (0.16 before the rewrite); 0.25 ms for a row of ten from above
  the trees; 0.62 ms with the eye inside a plume. Nothing with no gas. Most
  of it is the search for cubes in thin gas beside thick. The ten-blast
  flight was at 253-262 fps 1% low before this.
- **The simulation's thread.** Making the grids that are shown costs about as
  much as stepping the gas (about 3 ms a step with 26-28 puffs). After the
  merge, `--blast-test 12` on a loaded machine: 80 steps of 2,040 over a
  sixtieth of a second, the dearest gas step 22 ms and grids 26 ms (3-4 late
  steps before, on a quiet machine). To be measured on a quiet machine.
- **The look, where it is weakest.** From 150 m: a small pile of pale 1 m
  blocks in haze. From 24 m looking down on the sunlit side: could be taken
  for pale stone. Cubes go from 1 m to 0.5 m at 78 m: a visible change of
  grain. For about a second as a cluster thins, its cubes are translucent
  blocks.
- **A dotted rim on trees in front of smoke while strafing** (a reviewer's
  finding; 14-28 pixels a frame when re-measured; not fixed).
- **Not looked at**: the small blast (R) and the smoke pot (M); thirty blasts
  or hundreds of plumes in view; the lake's reflection of a plume (a veil in
  the mirror's samples still); bodies and particles against opaque cubes
  (a particle behind a cube may show through); the moment the camera stops
  (a carried depth can be wrong for about 0.3 s); the eighth and the
  checkerboard rates.

## Debris, trees and bodies

Done and on `main`: nothing is written into the world while moving or with
nothing under it; felled trees are cheap bodies and all come to rest; what a
dig leaves hanging comes down (`rubble.rs`, `fracture.rs`).

Also on `main` since (merged 2026-12-10), the second round
(`fix/midair-freeze`): each thing a dig cuts loose falls by itself; a tree
on its cut end goes over; a stump keeps its needles; a crater's roof comes
down; rubble slides off ground too steep to lie on; a pole does not hang; a
piece keeps the slot of its model until it is ground again (416 slots).

Open:
- **`--blast-test 12 --pitch -33` fails its last check** in most runs (four
  of six on one binary, 2026-12-10): of about 1,300 pieces written into the
  world one hangs at the end, over a crater a later blast made under it. (Nothing is written moving or
  unsupported, and 34 s of blasts take 11.6 s.)
- **From the second review** (`midair-round2.txt`): a later blast strips the
  needles off trees already written; a tree written with nothing under it
  can break up as late as 42 s on; a written tree stays on the bottom when
  its crater floods; bodies that tremble are timed out, not cured; a lump
  blinks as it is written; one search for what hangs at a time; walls a
  voxel thin are left standing; what was written is remembered without
  limit; the blast test passes when the simulation falls behind.
- **Bodies as drawn.** Water reflects opaque moving voxel bodies. They also
  cast direct sun and point-light shadows on other bodies using their
  current poses. Point-light shadows now reach directly viewed opaque terrain.
  Shadows on terrain viewed in reflections or through clear media, and
  anti-aliased body edges, remain open. Moving
  bodies use 2×2-pixel fragment shading on supported hardware.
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

The session that ran them crashed on the night of 2026-12-09 with three
still at work. Each branch's commits were intact; what its agents had not
yet committed is still in its worktree, uncommitted and unjudged.

- **Smoke as its own layer** (`smoke/own-layer`): merged before the crash,
  6741543. See "Smoke and dust".
- **Debris, round two** (`fix/midair-freeze`, to b4706e8): merged, 003cbc7.
  Reviewed twice; its last fix round was cut short. Uncommitted in
  `.claude/worktrees/wf_ac4268e9-e6b-1`: about 1,700 lines in `main.rs`,
  `scene_sim.rs`, `fracture.rs`, `rubble.rs`, `tests.rs`.
- **Bodies and sheets** (`water/meets-physics`, to 6a5f9bf): merged, 4cd6deb.
  Reviewed once; its fix round was cut short. Uncommitted in
  `.claude/worktrees/wf_8089cea9-352-1`: `fluid.rs` (about 990 lines),
  `main.rs`, `sheet.rs`, `tests.rs`. Where it met debris round two - a thing
  written where it floats - its answer stands (not written until it lies on
  the bed) and the other's test was rewritten to it
  (`what_floats_is_not_written_until_the_water_has_gone`).
- **The lake drawn in motion** (`water/lake-in-motion`, to 4390e4b): **not
  merged.** Its build was not finished and nobody reviewed it. Tried on
  2026-12-10 over 4cd6deb:
  - it merges with four conflicts (`scene_sim.rs`: main's `pour` and
    `puffs(snap, on)`; `frame.glsl`: main's gas lines, its `sheetN`;
    `renderer.rs`: its new timestamp has to be 19 and `TIMESTAMPS` 20, since
    16-18 are the effects' parts now);
  - 149 + 34 unit tests pass; the benchmark flight costs what it did (2.75
    ms at a quarter, 1.64 at a sixteenth, three pairs); the turn test of
    780e41b is unchanged;
  - a dig in the lake (the command under "Water") does show the lake moving,
    but from 9 s on a pale ragged patch spreads over the far lake where its
    tiles have been taken - the mirror's image is lost there - and the lump
    in the crater is drawn larger, as pale steps. Main has neither.
  - Uncommitted in `.claude/worktrees/wf_94dc7fe3-f6c-1`: about 120 lines in
    `sheet.comp`, `sheet.rs`, `headless.rs`, `main.rs`.
