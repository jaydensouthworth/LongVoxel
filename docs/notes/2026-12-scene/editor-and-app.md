# editor-and-app

## Summary

All paths are under /home/jayden/Documents/LongVoxel; line numbers are of main at 46a5c85 (four in-flight branches will shift them).

1. Today the application is one binary (`voxel`, crates/voxel-app, no library target) of 7,378 lines. main.rs is the flag list, the scene's set-up in a fixed order, eight headless tests and a headless frame loop. viewer.rs is the window, swapchain, frame loop, input, tour, benchmark and its report. scene_sim.rs is the test scene's simulation wiring, the dig/fracture logic, and the hand-over of bodies, gas and sheets to the renderer.

2. The alpine scene is not data anywhere. It is main.rs:2249-2537 and 2600-2614 calling three modules that live inside voxel-engine (alpine.rs, alpine_place.rs, alpine_effects.rs), plus assets/physics.ron. The engine's cache fingerprint hashes the alpine source files themselves.

3. The seams asked for from the start already exist and are generic: VoxelSource, Prefab, Placements / Scatter / Composed, Edited (edits as a source laid over any source), MaterialRegistry with names, Effects as plain data, PhysicsDefs read from RON with kinds by name, Plugin / Sim / StepSet, SimHandle with jobs and snapshots, Streamer::rebuild. What is missing is what names them and puts them together: a scene description, a registry of content by name, and a runtime that owns the pieces.

4. The frame glue exists twice (viewer.rs draw; main.rs frame closure plus HeadlessRenderer). The 'voxels changed' fan-out (edit layer, then streamer.rebuild, renderer.note_changed_box and five simulation notifications) is repeated by hand at about ten sites. Both have to become one thing before an editor can edit anything.

5. The entity store (voxel-sim/src/ecs.rs, 416 lines, no dependencies) is sound but anonymous: no names, no field descriptions, no way to list entities or an entity's components, no stable ids. Its only World lives on the simulation thread, reached by closures and snapshots. Camera, sun, wind, clouds, emitters, zones, tour stops, springs and placed models are not entities. Effects, models, prefabs, materials and gas kinds are referred to by index across crates.

6. Underneath, an editor needs:
   - an authoring world on the app thread with stable ids and names;
   - a component registry that reads and writes fields by name;
   - picking: voxels exist (a CPU march), placed instances partly, bodies and gizmos not at all;
   - a transform on everything placeable (only bodies have one; placements are integer voxel corners with no rotation);
   - commands with inverses, which for voxels needs the edit layer to hand out and take back patches (it cannot);
   - save and load (nothing is serialisable: the engine has no serde, the sim derives Deserialize only);
   - play and stop (a Sim cannot be copied; a streamer's sources are fixed when it is made);
   - hot reload (material flags, colours and models are baked into the built tree; no file is watched).

7. In the way:
   - alpine inside the engine crate, and Arc<AlpineSource> as a concrete type through the app for ground height, forest density and water level;
   - material ids as Rust constants;
   - build + settling + Breaker::new repeated at seven sites, with a cwd-relative definitions file read twice;
   - viewer::run consuming Gpu, GpuWorld and Streamer;
   - a per-thread placement memo keyed by seed alone (stale after a reload);
   - a world cache that keeps two files per kind for the whole process;
   - four in-flight branches that all edit main.rs, viewer.rs and scene_sim.rs.

8. Layout to aim for: voxel-engine (minus alpine), voxel-ecs (ecs.rs + app.rs, re-exported by voxel-sim), voxel-sim (plus the dig glue), voxel-scene (description, registries, save/load, change bus), voxel-runtime (the one frame, window loop, governor, input), a content crate for alpine, and thin bins. I would not split the engine into core and render crates, adopt a foreign ECS, or load plugins dynamically.

9. Smallest first step, after the in-flight branches land: add a scene description (RON) and a registry, write assets/scenes/alpine.ron naming generator, layers, materials, effects, tour, anchor and physics by registered names, and replace main.rs's hand set-up with Scene::open. Flags become overrides. No ECS change, no file moves, cache keys and world hashes byte-identical. Add one tiny second scene to the same binary: a scene is only 'like any other' once there is another.

10. Then, in order: the simulation built from the scene; one runtime frame for window and headless with a change bus; the entity world, component registry and save/load; last the mechanical crate moves.

Nothing was built or run for this report; every claim is from reading the code, and the two costs I could not measure are marked as such.

## Items

### voxel-app: one binary, no library target
- kind: app-today
- where: /home/jayden/Documents/LongVoxel/crates/voxel-app/Cargo.toml:7-9, 21-24; /home/jayden/Documents/LongVoxel/crates/voxel-app/src/main.rs:3-11
- detail: The crate has only a [[bin]] named voxel; governor, scene_sim and viewer are private modules of it (main.rs:3-5). 7,378 lines: main.rs 3,602, viewer.rs 2,035, scene_sim.rs 1,500, governor.rs 241. winit, ash-window, raw-window-handle and mimalloc are dependencies of this crate only. The global allocator is set here (main.rs:10-11) because the streamer's allocation pattern is slow on the system allocator (comment main.rs:7-9).
- for a scene: Nothing here can be used by a second program. The scene loader, the frame glue and the window loop have to live in library crates. Every new bin (editor, game) must also declare the mimalloc allocator or the streamer's measurements no longer hold.

### Args and parse_args: four kinds of thing in one flag list
- kind: app-today
- where: /home/jayden/Documents/LongVoxel/crates/voxel-app/src/main.rs:32-155 (struct), 157-341 (parser; an unknown flag panics at 337)
- detail: About 80 flags of four kinds. (a) Scene description: --seed, --depth, --sun-az, --sun-el, --haze, --exposure, --no-far, --no-placed, --no-forest, --scene-forest, --no-effects, --no-sim. (b) Render settings: --width, --height, --lod-bias, --gen-bias, --quick-bias, --quick-start, --full-start, --half/--quarter/--eighth/--sixteenth, --floor, --no-cb, --no-ts, --beam, --light-budget, --debug, --fullscreen. (c) Session and camera: --pos, --view-pos, --agl, --yaw, --pitch, --vista, --tour, --tour-stop, --path, --frames, --settle, --bench, --bench-speed, --bench-agl, --exit-after, --out, --view. (d) Test actions: --bodies, --dig, --dig-row, --dig-at, --pour, --bridge, --cloth, --lump, --spring-at, --spring, --sim-steps, --blast-test, --hang-test, --spring-test, --lake-test, --sheet-bench, --sheet-truth, --stream-test, --edit-test, --probe, --flicker, --yaw-sweep, --exact-stream, --no-stream. Beside them, 74 distinct LV_* environment switches are read in 14 source files.
- for a scene: (a) become fields of the scene file, with the flags kept as overrides applied after loading (tools/measure passes --no-effects 20 times, --no-stream 15, --gen-bias 5, --no-far, --no-sim). (b) is a render-settings value of the runtime, not of the scene. (c) is the session. (d) are scripts run against an opened scene.

### main(): the fixed set-up order (a scene opened by hand)
- kind: app-today
- where: /home/jayden/Documents/LongVoxel/crates/voxel-app/src/main.rs:2234-2737
- detail: In order: logger and --diff (2235-2243); flags (2244); --sheet-bench exits (2245); AlpineSource::new(seed) and alpine::materials() (2249-2250); --probe (2254-2269); spawn point chosen by scanning terrain height and forest density on a 29x29 grid about the world's centre (2273-2292); effects from alpine_effects(&src, spawn) (2294-2301); gen_angle from pixel angle and --gen-bias (2313); tour from alpine_tour (2315-2328); camera start, --agl and --vista from height_m (2331-2340); quick-start decision (2351-2363); cache key strings 'alpine|near|seed=..|depth=..|gen=..|pos=..|placed' (2364-2378); source composition compose_all / compose / bare (2396-2402); Edited::new over it (2406-2407); near world loaded or built (2409-2434); near TreeDesc (2443-2450); far source AlpineSource::with_voxel_size(seed, 16.0).with_origin_offset, loaded or built, append_world, far TreeDesc (2455-2531); WorldInfo (2532-2537); CPU-only tests return here (2580-2598); Environment and the wind for the simulation (2600-2614); Gpu::new (2616); GPU capacities from world size and free memory (2621-2646); deferred full build (2655-2658); GpuWorld::new (2659); Streamer::new (2666-2678); then viewer::run (2682-2737) or the headless path (2739-3602).
- for a scene: Lines 2249-2537 and 2600-2614 are 'open a scene' written out for one scene: the block a Scene::open(description, registry, options) replaces. What they produce is what an opened scene must hold: near source, edit layer, far source, material registry, effects, environment, tour, spawn and anchor, cache descriptors, tree descriptions, WorldInfo. The render-dependent inputs (height and fov giving gen_angle, --gen-bias, quick start) are options of opening, not part of the scene.

### Headless tests dispatched before a GPU exists
- kind: app-today
- where: /home/jayden/Documents/LongVoxel/crates/voxel-app/src/main.rs:549-624 (spring_test), 634-796 (sheet_bench), 806-982 (lake_test), 992-1259 (hang_test), 1261-1382 (blast_test), 1384-1653 (stream_test), 1661 (tops_check), 1768 (sheet_truth); dispatch at 2245 and 2580-2598
- detail: Each simulation test is handed (world_src, edits, registry, cam_pos, yaw, pitch) and begins with the same three calls: scene_sim::build, scene_sim::settling, scene_sim::Breaker::new (560-566, 852-854, 1001-1003, 1270-1272). lake_test, tops_check and sheet_truth take &AlpineSource for heights and the lake's level. hang_test and stream_test use alpine::mat constants (1000, 1489). sheet_bench needs no world at all. sheet_truth needs the GPU and runs from the headless path (2813-2819).
- for a scene: Opening a scene must work with no GPU and no window and hand back sources, edit layer, registry and a ready Sim; the tests are then functions of (&Scene, camera). The alpine-specific ones (shore finder, level-ground finder, --probe) belong with the alpine content; the rest are generic.

### Headless render path with its own frame loop
- kind: app-today
- where: /home/jayden/Documents/LongVoxel/crates/voxel-app/src/main.rs:2739-3602 (frame closure 3069-3119)
- detail: HeadlessRenderer::new, bind_world, set_materials, set_environment, set_effects (2739-2755). An optional simulation is built inline and stepped on this thread for --bodies, --dig, --pour, --bridge, --cloth, --lump, --spring-at (2829-2985). The frame closure (3069-3119): bursts; sim.step every LV_SIM_EVERY frames; settled boxes to streamer.rebuild and note_changed_box; snapshot to instances / puffs / sheet_tiles to the renderer; streamer.set_camera / set_view / set_seen; drain_some; render_streamed. Then LV_REPLAY (3121-3134), --yaw-sweep (3135-3150), the --path loop including bench: (3187-3275), --settle (3320-3351), --flicker (3506-3562), the PNG (3575). time_s is frame/250 so that runs repeat (3034-3038).
- for a scene: This is the deterministic mode of a runtime: simulation stepped by hand, digs waited for (fallen(true), 2877), a fixed time step. A runtime needs this mode as well as the threaded one, with the same scene hand-over.

### viewer.rs: window, swapchain, frame, input, tour, benchmark and report in one struct
- kind: app-today
- where: /home/jayden/Documents/LongVoxel/crates/voxel-app/src/viewer.rs:28-75 (ViewerConfig), 85-104 (SwapCtx), 165-239 (run), 241-322 (App), 833-1515 (draw), 1563-2012 (ApplicationHandler)
- detail: ViewerConfig carries the scene piecemeal: prefab table, tour, effects, SceneSim, WorldInfo, a ground closure, materials, env, spawn, together with render and benchmark settings. run() takes Gpu, GpuWorld and Streamer by value. App holds window, surface, swapchain (SwapCtx with the particle, body, gas and sheet renderers), TraceRenderer, camera, keys, governor and about 25 fields of benchmark bookkeeping. resumed() creates window, surface, frames, renderer and swapchain (1564-1636). draw() is the frame. Keys at 1646-1768, mouse look at 1800-1808, the report at exit at 1810-2011.
- for a scene: The viewer should become a generic windowed runtime (window, swapchain, pacing, frame) with a small test-viewer program on top (fly-cam, the F/R/X/T/Y/G/H/J/K/L/O/M/U/B/V/E keys, tour, benchmark). An editor is another such program on the same runtime.

### The present and pacing sequence (measured; to be moved, not rewritten)
- kind: app-today
- where: /home/jayden/Documents/LongVoxel/crates/voxel-app/src/viewer.rs:77-83, 493-517, 1285-1444
- detail: Five swapchain images (493-517). The previous frame is presented after this one is recorded, with an awake wait on its fence (1285-1335). A 0.2 ms idle gap follows a present while a frame's GPU work is over 2.6 ms (77-83, 1336-1396). Submit at 1399-1414; per-frame phase timings at 1430-1444. Each choice carries its measurements in the comment, for example 1% low 193-197 fps without the gap and 226-229 with.
- for a scene: Not scene data, but any App or runtime abstraction must carry this sequence over unchanged and keep the BENCH log lines. A UI or gizmo pass has to be recorded inside the existing overlay closure (1224-1268), not as another submit.

### Two copies of the scene-to-renderer hand-over
- kind: app-today
- where: /home/jayden/Documents/LongVoxel/crates/voxel-app/src/viewer.rs:950-1061, 1126-1140, 1245-1262; /home/jayden/Documents/LongVoxel/crates/voxel-app/src/main.rs:3069-3119; /home/jayden/Documents/LongVoxel/crates/voxel-engine/src/headless.rs:15-35, 65-128
- detail: Windowed: streamer camera, view, seen and drain_some (viewer.rs:950-966); particles.prepare (974-983); snapshot to body, gas and sheet lists, settled boxes, fallen changes (985-1039); bodies.upload, gas.prepare, sheet.prepare, set_gases, set_sheets (1041-1061); record_packets, record_sends, record_beside (1126-1140); bodies.record and particles.record onto the swapchain image (1245-1262). Headless: main.rs:3069-3119 plus HeadlessRenderer, which owns the same four overlay renderers (headless.rs:15-35) and draws them in overlay() (65-128). bodies.record and particles.record take a view and an area in both.
- for a scene: One runtime object should own TraceRenderer, the particle / body / gas / sheet renderers, GpuWorld, Streamer and the scene hand-over, with two presentation targets (a swapchain image and rect; an offscreen image and readback). The scene then has exactly one place where its entities become draw lists.

### 'Voxels changed' fan-out, wired by hand at every site
- kind: app-today
- where: /home/jayden/Documents/LongVoxel/crates/voxel-app/src/scene_sim.rs:254-283, 353-378, 1416-1418; /home/jayden/Documents/LongVoxel/crates/voxel-app/src/viewer.rs:432-438, 991-1000, 1015-1019; /home/jayden/Documents/LongVoxel/crates/voxel-app/src/main.rs:1517-1526, 2117-2118, 2847-2850, 2890-2891, 2936-2939, 3091-3094; /home/jayden/Documents/LongVoxel/crates/voxel-engine/src/stream.rs:1059-1069; /home/jayden/Documents/LongVoxel/crates/voxel-engine/src/renderer.rs:1063; /home/jayden/Documents/LongVoxel/crates/voxel-engine/src/edit.rs:780-803
- detail: A change to voxels needs Streamer::rebuild(0, lo, hi), TraceRenderer::note_changed_box, and in the simulation physics::world_changed, soft::wake_near, gas::world_changed, sheet::disturbed and fluid::disturbed (scene_sim.rs:265-279). Each caller does this itself. The reverse path (the simulation writing the edit layer: rubble settling, flow) leaves boxes in an Arc<Mutex<Vec>> that the app drains every frame (scene_sim.rs:353-378, 1416-1418). Changes made off-thread follow Edited::begin / told / afoot (edit.rs:780-803).
- for a scene: The scene must own the voxel world and offer one changed(lo, hi) that reaches every reader (streamer, renderer history, simulation). An editor's brush, undo, a moved placement, a reloaded asset and play/stop all go through it. Without it each new kind of edit is another ten-site patch.

### scene_sim.rs: the simulation set up in three calls, at seven sites
- kind: app-today
- where: /home/jayden/Documents/LongVoxel/crates/voxel-app/src/scene_sim.rs:39-49, 353-378, 460-475, 1349-1365; /home/jayden/Documents/LongVoxel/crates/voxel-sim/src/data.rs:246-263; /home/jayden/Documents/LongVoxel/crates/voxel-sim/src/sheet.rs:3155-3158
- detail: build() loads assets/physics.ron by a cwd-relative constant (scene_sim.rs:41) and calls PhysicsDefs::into_sim: Sim::new(tick_hz), BodyLibrary and LiquidDefs as resources, PhysicsPlugin, SoftPlugin, GasPlugin. settling() adds RubblePlugin, FlowPlugin (unless LV_NO_FLOW), SheetPlugin and sets WorldVoxels.edits. Breaker::new reads the definitions file a second time for its own Matters table (461). The three are called together at main.rs:560-566, 852-854, 1001-1003, 1270-1272, 2830-2842 and in SceneSim::start; tops_check calls build alone (main.rs:1669). Order matters: the sheets added twice ran water at twice its speed (main.rs:561-564; guarded since in sheet.rs:3155-3158).
- for a scene: The scene file names the physics definitions and the simulation plugins; a single Scene::simulation() returns the Sim and what digs need, from one parse. The plugin list by name is where a game adds its own systems.

### Breaker / DigJob / Change: engine-level behaviour living in the app
- kind: app-today
- where: /home/jayden/Documents/LongVoxel/crates/voxel-app/src/scene_sim.rs:23-37, 51-77, 242-347, 380-603, 605-1062, 1064-1173
- detail: Breaker::look is a CPU ray through the edit layer at half-voxel steps that passes through Phase::Nothing materials (480-501). dig() starts a thread per dig (514-535). fallen() turns results into Change values and assigns run-time model slots (542-582). fill() at 585-602. DigJob::run reads the ball, takes it out, finds what came loose (voxel_sim::fracture) and makes pieces (619-1062). Change::apply caps bodies (BODIES_MOST 2400, WHOLES_MOST 96) and tags pieces Rubble or Fallen (254-346). stood_as and whole_of map loose voxels back to a prefab through VoxelSource::instance_at (1068-1173).
- for a scene: None of this is the alpine scene's. It is the engine's 'break the world' service and belongs in voxel-sim or the runtime, behind the scene's change bus. It is also the only picking code there is.

### SceneSim: the simulation's handle plus test-scene actions
- kind: app-today
- where: /home/jayden/Documents/LongVoxel/crates/voxel-app/src/scene_sim.rs:1257-1311, 1333-1500, 143-204
- detail: SceneSim is SimHandle, BodyLibrary, the list of all body models (the library's, then run-time slots), Breaker and the settled boxes. frame() takes the newest snapshot, fills the body, gas and sheet lists, and tells the simulation where the eye is once it has moved a metre (a job inserting GasEye; 1368-1386). The test-scene actions are jobs: throw, heap, cloth, lump, bridge, puff, spring, clear (1388-1499). instances() maps BodyPose to BodyInstance, culls by distance, and calls std::env::var_os once per body per frame (1283). I did not measure that cost.
- for a scene: The snapshot-to-draw-list mapping is runtime glue. The actions are test-viewer commands that should become 'spawn an entity of a named kind' calls on the scene. The per-body environment lookup should not be carried into a general extraction.

### Input and actions hard-coded to key codes
- kind: app-today
- where: /home/jayden/Documents/LongVoxel/crates/voxel-app/src/viewer.rs:665-697, 780-831, 1646-1768, 1800-1808
- detail: Movement is read from a HashSet<KeyCode> (665-697). Every action is a KeyCode match arm (1657-1759). Mouse look constants are inline (1800-1808). LV_VIEW_ACTS replays a subset of the keys by time, for tests (780-831).
- for a scene: Not part of a scene, but a game needs named actions bound to inputs and the runtime must hand the game an input state. The LV_VIEW_ACTS script shows the useful form (actions by name, time-stamped), which play mode and tests can reuse.

### Camera and its controllers: fly-cam, tour, benchmark flight, scripted paths
- kind: app-today
- where: /home/jayden/Documents/LongVoxel/crates/voxel-engine/src/types.rs:132-149; /home/jayden/Documents/LongVoxel/crates/voxel-app/src/viewer.rs:184-189, 665-697, 703-778, 845-868, 1712-1728; /home/jayden/Documents/LongVoxel/crates/voxel-app/src/main.rs:488-528, 2271, 3189-3213
- detail: Camera is pos (f32 Vec3, metres), yaw, pitch and fov_y, with no roll. The fov is 60 degrees in two places (viewer.rs:188; main.rs:2271). The benchmark flight exists twice (viewer.rs:845-868; main.rs:3189-3213), both asking the terrain's height ahead. The tour interpolates between stops and never goes below the ground (viewer.rs:703-761).
- for a scene: A camera is an entity with a transform and a lens; controllers are systems. A scene transform (f64 position, quaternion) converts to this Camera. The benchmark flight and the tour need a 'ground height at x, z' service from the scene.

### Governor: trace share by frame-rate floor
- kind: app-today
- where: /home/jayden/Documents/LongVoxel/crates/voxel-app/src/governor.rs:1-60; /home/jayden/Documents/LongVoxel/crates/voxel-app/src/viewer.rs:166, 877-882, 1729-1758; /home/jayden/Documents/LongVoxel/crates/voxel-engine/src/types.rs:164-176
- detail: Chooses a quarter, an eighth or a sixteenth of the image per frame so that no more than one frame in a hundred is slower than the floor. Created in viewer::run, fed every frame, cycled by the E key. The share itself is four booleans in FrameSetup.
- for a scene: A runtime render setting, not scene data. It belongs in the runtime crate so that a game gets it without copying the viewer.

### What the app asks of AlpineSource directly (services a scene must offer)
- kind: app-today
- where: /home/jayden/Documents/LongVoxel/crates/voxel-app/src/main.rs:816-818, 2262-2263, 2281-2289, 2334-2337, 2723-2726, 2740, 2766-2782, 2846, 3206-3209; /home/jayden/Documents/LongVoxel/crates/voxel-app/src/viewer.rs:64, 428-430, 720-721, 735, 858-861, 1059
- detail: height_m(x, z, step) serves the auto-spawn, --agl and --vista, the benchmark flight (through ViewerConfig.ground in the viewer), the tour, --probe, lake_test, sheet_truth and LV_SHEET_PLANE. forest_density serves the auto-spawn and --probe. water_level() serves lake_test and LV_SHEET_PLANE. Material ids as constants: alpine::mat::WATER is what sheets are drawn as (main.rs:2740; viewer.rs:1059) and what Y and --pour pour (viewer.rs:428; main.rs:2846); ROCK is what T builds (viewer.rs:430).
- for a scene: A scene must offer optional services by name: ground height (a generic fallback is to walk the voxels down, as stream_test does at main.rs:1484-1488, or WorldVoxels::tops in voxel-sim/src/voxels.rs:270); a spawn or anchor chooser; and materials by name in place of constants. Which material liquid sheets are drawn as is scene data.

### Terrain generator by name: AlpineSource
- kind: registry
- where: /home/jayden/Documents/LongVoxel/crates/voxel-engine/src/alpine.rs:962-1062, 1064-1112, 1778, 2427; /home/jayden/Documents/LongVoxel/crates/voxel-engine/src/alpine_place.rs:131; /home/jayden/Documents/LongVoxel/crates/voxel-app/src/main.rs:2249, 2464-2467
- detail: Implements VoxelSource (2427). Parameters it already takes: seed, voxel size (6.25 cm near, 16 m far), origin offset, carve rectangle, water level, ground_only (1001-1060). Its octaves are constants in the constructor (1020-1024). It also has methods outside the trait that other parts of the scene need: height_m, forest_density, tree_placement, forest_stand, metres, voxel_m, water_level. Three instances exist per run (the full one, the ground-only one inside compose_all, the far one), each with its own store of height tiles.
- for a scene: 'generator: alpine, seed 1337' maps onto a registered factory: name to fn(params) returning Arc<dyn VoxelSource + Send + Sync>. Two things the registry must allow beyond that: the same generator made again for the far tree with another voxel size and offset, and other registered parts (placement rules, entity spawners, services) reaching the generator's concrete type, not only the trait object.

### Placement rules by name: boulders (Scatter), Forest; Composed as the layer stack
- kind: registry
- where: /home/jayden/Documents/LongVoxel/crates/voxel-engine/src/alpine_place.rs:64-179; /home/jayden/Documents/LongVoxel/crates/voxel-engine/src/place.rs:29-122, 885-959, 1527-1551
- detail: Engine side: Placement is a model index and an integer voxel origin (place.rs:31-41). The Placements trait has within, stand and list_most (55-81). PlacementList is for hand lists (85-122). Scatter is a rule with density and ground closures (1531-1551). Composed::over_base(base, block, seed).with(models, placements) stacks layers over a base source (912-959). Alpine side: boulders() builds 5 VoxelModels and a Scatter whose closures capture Arc<AlpineSource> (alpine_place.rs:150-179); Forest implements Placements by asking the source's own tree grid (69-126); compose_all puts them together (130-140).
- for a scene: A scene's world is a base generator plus an ordered list of placement layers, each either a registered rule (name and params) or a hand list saved with the scene. Order is identity: prefab indices are assigned in layer order (place.rs:943-946). Rules need the generator instance (Forest holds Arc<AlpineSource>).

### Voxel models (prefabs) as assets
- kind: registry
- where: /home/jayden/Documents/LongVoxel/crates/voxel-engine/src/source.rs:22-53; /home/jayden/Documents/LongVoxel/crates/voxel-engine/src/place.rs:124-176; /home/jayden/Documents/LongVoxel/crates/voxel-engine/src/alpine.rs:756-790; /home/jayden/Documents/LongVoxel/crates/voxel-engine/src/world.rs:57-96, 864-872, 1019
- detail: Prefab is dims in instance blocks plus sample_block (source.rs:40-53). VoxelModel::from_fn makes one from a closure over voxels, described as what an importer or a voxelizer makes of an asset (place.rs:124-149). The scene's trees are TreeModels built once per process in a OnceLock (alpine.rs:765-790). At world build every prefab is built at full detail into a fixed range of the node and material arrays that streaming never edits or frees (world.rs:66-78, 864-872, 1019).
- for a scene: Models are assets with names; a layer refers to them by name and the loader fixes the index order. The set of models is fixed for a built world and its cache file, so adding a model while running is a new engine capability, not a format matter. A model has no name, source path or pivot today.

### Materials as an asset table
- kind: registry
- where: /home/jayden/Documents/LongVoxel/crates/voxel-engine/src/material.rs:30-63, 141-241; /home/jayden/Documents/LongVoxel/crates/voxel-engine/src/alpine.rs:10-104; /home/jayden/Documents/LongVoxel/crates/voxel-sim/src/data.rs:192, 214
- detail: Up to 256 entries, id 0 is air; set(id, name, Material) or add(name, Material) (material.rs:163-192). name(id) exists (202); there is no id-by-name, and voxel-sim searches linearly (data.rs:214). Fields: albedo, variation, macro_variation, roughness, emission, foliage, hard_faces, transparent, sways, absorb, f0. The alpine table is a list of r.set(mat::X, name, ..) calls (alpine.rs:52-104) with ids as public constants (10-49) that the generator's code uses.
- for a scene: A material table is a named asset with explicit, stable ids, because ids are baked into trees, edits and body shapes. A generator written against constants needs its table as given: a scene can reference a registered table and add to it but must not renumber it. Lookup by name is needed.

### Physics kinds: bodies, soft kinds, gases, matter (assets/physics.ron)
- kind: registry
- where: /home/jayden/Documents/LongVoxel/assets/physics.ron:1-93; /home/jayden/Documents/LongVoxel/crates/voxel-sim/src/data.rs:16-33, 125-157, 159-263
- detail: PhysicsDefs (serde Deserialize, deny_unknown_fields): tick_hz, substeps, gravity, materials by name, bodies by name (shape Box or Ball, material), liquids, soft kinds by name, gases by name, gas_steps_hz. BodyLibrary maps a name to a model index and holds the models (142-149). The file is compiled in as a fallback (17, 166-171). Materials are matched to the scene's registry by name, with a warning for unknown ones (203-207).
- for a scene: This is the house style for data-driven kinds and the precedent for the scene file (RON, serde, names). The scene should name its physics file. Body kinds will need to refer to imported voxel models, not only boxes and balls.

### Effects: particle kinds and effects, zones, clouds, wind, emitters
- kind: registry
- where: /home/jayden/Documents/LongVoxel/crates/voxel-engine/src/effects.rs:9-134, 178-408; /home/jayden/Documents/LongVoxel/crates/voxel-engine/src/alpine_effects.rs:12-31; /home/jayden/Documents/LongVoxel/crates/voxel-app/src/main.rs:2294-2301
- detail: Effects holds particle_kinds, particle_zones, clouds, wind, wind_zones, particle_effects and emitters (effects.rs:392-401). Links are indices: ParticleZone.kind (69), Emitter.effect (341), ParticleEffect.on_hit and on_end (285-286). Kinds and effects have names (12, 185) and there is effect_named (405). alpine_effects() computes all of it from the terrain and the spawn point: the storm stands 560 m and 330 m from the spawn at the ground's height there (alpine_effects.rs:15-31). Emitters can follow the camera (effects.rs:346-351).
- for a scene: Kinds and effects are assets by name; zones, clouds, wind zones and emitters are entities with positions. The alpine scene's are generated from its terrain, so the format needs 'entities made by a registered function' beside 'entities written in the file'.

### Environment (sun and air) and the simulation's copy of it
- kind: registry
- where: /home/jayden/Documents/LongVoxel/crates/voxel-engine/src/atmosphere.rs:14-48; /home/jayden/Documents/LongVoxel/crates/voxel-app/src/main.rs:2600-2614, 2695, 2831; /home/jayden/Documents/LongVoxel/crates/voxel-app/src/scene_sim.rs:137-141; /home/jayden/Documents/LongVoxel/crates/voxel-engine/src/renderer.rs:962-999
- detail: Environment is sun_dir, sun_radius, sun_intensity, haze, haze_height and exposure, set from --sun-az, --sun-el, --haze and --exposure. The simulation is given a copy by hand: the wind for gases is derived from effects.wind (main.rs:2607-2614) and sent with the sun as GasSun and GasWind resources. Clouds are worked out once for the sun as it stands; set_effects is to be called after set_environment and when nothing is being drawn, and waits for the device to idle (renderer.rs:965-983).
- for a scene: One environment in the scene, read by both renderer and simulation. Changing the sun while running (an editor slider, a time of day) means set_environment and set_effects again, and the second stalls a frame.

### Tour stops (named camera placements)
- kind: registry
- where: /home/jayden/Documents/LongVoxel/crates/voxel-engine/src/alpine_effects.rs:545-590; /home/jayden/Documents/LongVoxel/crates/voxel-app/src/viewer.rs:54, 703-778; /home/jayden/Documents/LongVoxel/crates/voxel-app/src/main.rs:2315-2328
- detail: TourStop has a caption of type &'static str, pos, yaw_deg, pitch_deg, stay_s, walk_m_s, turn_deg_s and on_foot. It is defined in the alpine module and is a field type of ViewerConfig. alpine_tour() computes the stops from the terrain; one finds a shore by walking up to 700 m. --tour-stop n reuses a stop as a camera.
- for a scene: Named views are the first authored entities any scene has. The type must be the engine's, with an owned String caption, to be read from a file.

### Simulation plugins and step sets (custom systems by name)
- kind: registry
- where: /home/jayden/Documents/LongVoxel/crates/voxel-sim/src/app.rs:7-106; /home/jayden/Documents/LongVoxel/crates/voxel-sim/src/physics.rs:206-229; /home/jayden/Documents/LongVoxel/crates/voxel-sim/src/soft.rs:395-403; /home/jayden/Documents/LongVoxel/crates/voxel-sim/src/gas.rs:704-727; /home/jayden/Documents/LongVoxel/crates/voxel-sim/src/rubble.rs:392-402; /home/jayden/Documents/LongVoxel/crates/voxel-sim/src/fluid.rs:489-496; /home/jayden/Documents/LongVoxel/crates/voxel-sim/src/sheet.rs:3151-3177
- detail: Plugin has one method, build(self, sim: &mut Sim) (app.rs:35-37). Systems are boxed FnMut(&mut World) + Send closures pushed to startup, to one of three step sets (Control, Physics, After) or to extract (41-82). They run in the order added, with deferred work applied after each (89-105). A game's own systems are meant for Control or After (7-9). Plugins carry their configuration as values: PhysicsPlugin (config, matters, voxels), GasPlugin (kinds, steps_hz), RubblePlugin(Settling), FlowPlugin(Flow), SheetPlugin(SheetConfig).
- for a scene: A custom system is registered by name as a factory fn(params, &mut Sim); the scene lists plugin names in order. Once added, systems have no names and cannot be removed or reordered, so stopping play means dropping the Sim.

### Names used as contracts between glue and scene data
- kind: registry
- where: /home/jayden/Documents/LongVoxel/crates/voxel-app/src/scene_sim.rs:99-125, 206-240, 1180, 1187, 1200; /home/jayden/Documents/LongVoxel/crates/voxel-app/src/viewer.rs:365, 1674
- detail: dig_throws returns the effect names 'blast flash' and 'blast fire'. throw_rubble picks the effect whose name begins with 'rubble' or 'debris' and is nearest in colour. dig_gases names 'smoke' and 'dust'. The viewer asks for 'sparks' and 'smoke'. Bridges, cloths and lumps ask the library for 'plank', 'cloth' and 'jelly'.
- for a scene: These are scene data in disguise ('what a dig throws up') and should be stated in the scene or the physics file, so that a scene without them is valid and one with other names works.

### What an editor would list today, and what identifies each
- kind: entity-candidate
- where: /home/jayden/Documents/LongVoxel/crates/voxel-sim/src/physics.rs:112-181; /home/jayden/Documents/LongVoxel/crates/voxel-sim/src/rubble.rs:46-86; /home/jayden/Documents/LongVoxel/crates/voxel-sim/src/joints.rs:43; /home/jayden/Documents/LongVoxel/crates/voxel-sim/src/soft.rs:85; /home/jayden/Documents/LongVoxel/crates/voxel-sim/src/gas.rs:167; /home/jayden/Documents/LongVoxel/crates/voxel-sim/src/sheet.rs:2327; /home/jayden/Documents/LongVoxel/crates/voxel-engine/src/effects.rs:392-401; /home/jayden/Documents/LongVoxel/crates/voxel-engine/src/place.rs:58, 87; /home/jayden/Documents/LongVoxel/crates/voxel-app/src/viewer.rs:261
- detail: Entities in the simulation thread's World: rigid bodies (RigidBody, Pose, PrevPose, Velocity, Sleep, optionally Rubble or Fallen), joints (Joint), soft bodies (SoftBody), gas volumes (GasVolume). Springs are a Vec in the Sheeted resource. Not entities at all: the camera (a field of the viewer's App), Environment, wind, wind zones, clouds, particle zones and emitters (Vec entries in Effects), tour stops, the terrain generator, each placement layer, the edit layer. Placed models have no record: a rule answers within(box), and a hand list is a HashMap by 64-voxel cell.
- for a scene: Three tiers to keep apart. (1) Rule-placed instances: millions, implicit, never entities (identity is layer and plot). (2) Hand-placed instances and authored things: entities with stable id, name and transform. (3) Things the simulation makes while running (rubble, puffs): entities of the play session only, not saved unless asked.

### Editor: list and search entities
- kind: editor-need
- where: /home/jayden/Documents/LongVoxel/crates/voxel-sim/src/ecs.rs:26-33, 121-125, 169-178, 189-201, 222-234; /home/jayden/Documents/LongVoxel/crates/voxel-sim/src/runner.rs:49-61, 134-142
- detail: World keeps generations, alive and free privately and offers len() and is_alive() but no iteration over entities. Storages are keyed by TypeId with no name. An entity's components can only be found by asking every storage (despawn does, 226-228), and the type-erased storage trait has no 'contains'. Entity is a slot and a generation. The only World is on the simulation thread; the app sees a Snapshot of bodies, gases, sheets and stats and can send closures.
- for a scene: Needs World::entities(), a per-entity component listing, a Name component, a persistent id (an Entity is not stable across runs), and an authoring world the editor's thread can read directly. For entities of a running simulation, an inspection snapshot keyed by the persistent id.

### Editor: select by a picking ray
- kind: editor-need
- where: /home/jayden/Documents/LongVoxel/crates/voxel-app/src/scene_sim.rs:477-501, 1064-1085; /home/jayden/Documents/LongVoxel/crates/voxel-engine/src/source.rs:68-75; /home/jayden/Documents/LongVoxel/crates/voxel-app/src/main.rs:1096-1116; /home/jayden/Documents/LongVoxel/crates/voxel-sim/src/sheet.rs:1576; /home/jayden/Documents/LongVoxel/assets/physics.ron:38-44
- detail: What exists: Breaker::look(from, dir, reach) marches the edit layer in half-voxel steps (one sample_block per 4-voxel block entered), returns the hit point and the last empty point, and passes through Phase::Nothing materials, which are blades and all tree foliage. It is used with reaches of 40 to 800 m per key press. A voxel can be traced to a placed model only where its instance block is purely one prefab's (VoxelSource::instance_at; used by hang_test and by stood_as). Sheets answer surface_at(x, z). Nothing picks bodies, emitters, zones or cameras, and the renderer exposes no depth or id readback.
- for a scene: A pick must return one of: a voxel (position, voxel coordinate, material, whether edited); a placed instance (layer and placement); a body (entity); a water surface; the gizmo of a non-visual entity. Needed underneath: a filter for what counts as hit; a Composed query 'which placements reach voxel p' for blocks mixed with ground; a ray against body boxes and grids from the snapshot's poses and shapes; analytic shapes for gizmos; persistent ids to return.

### Editor: move, rotate, scale
- kind: editor-need
- where: /home/jayden/Documents/LongVoxel/crates/voxel-sim/src/physics.rs:139-145; /home/jayden/Documents/LongVoxel/crates/voxel-engine/src/effects.rs:65-98, 337-352; /home/jayden/Documents/LongVoxel/crates/voxel-engine/src/place.rs:29-41
- detail: Bodies have Pose (f64 position, quaternion), no scale. Emitters have an f64 position and a scale that multiplies rate and shape. Clouds have a base, radius and height. Zones are upright cylinders. Placed models have an integer voxel corner, shared blocks only when on the instance-block grid, no rotation and no scale. The camera has yaw and pitch.
- for a scene: One Transform (f64 position, quaternion, scale) on every placeable entity in the format from the start, each consumer applying what it can; a placement snaps to voxels and ignores rotation until free placement lands. Moving a placed model is a change of its record, then the change bus for the old box and the new.

### Editor: edit a component's fields by name and type
- kind: editor-need
- where: /home/jayden/Documents/LongVoxel/crates/voxel-sim/src/ecs.rs:19-20, 239-253; /home/jayden/Documents/LongVoxel/crates/voxel-sim/src/data.rs:19-21, 37-38, 65-66, 109-110, 125, 133-134; /home/jayden/Documents/LongVoxel/crates/voxel-engine/Cargo.toml:7-17; /home/jayden/Documents/LongVoxel/crates/voxel-sim/Cargo.toml:13-14
- detail: Any Send + 'static type is a component or a resource, with nothing to derive (ecs.rs:19-20). There is no registry, no names and no field access. The data types in voxel-sim derive serde::Deserialize with defaults and deny_unknown_fields; none derive Serialize. voxel-engine has no serde dependency, so Effects, Emitter, Cloud, Wind, Environment, Material and Camera cannot be written or read.
- for a scene: A registry of component types by name with, per type: insert from a value, read to a value, remove, default. Going through a dynamic value gives field names and kinds from the serde derives the project already uses, with no macro of its own; hints (range, unit, doc) can be an optional table. Components holding Arc<VoxelShape> or closures need a data form (a kind's name) to be saved. Whether ron::Value round-trips enums faithfully in ron 0.12 I did not check.

### Editor: undo and redo
- kind: editor-need
- where: /home/jayden/Documents/LongVoxel/crates/voxel-engine/src/edit.rs:187-238, 262-270, 343, 578, 681-743; /home/jayden/Documents/LongVoxel/crates/voxel-sim/src/runner.rs:85, 134-137
- detail: Nothing records what was. EditLayer::set overwrites a voxel; fill pushes a shape and marks older ones dead (Op.dead, 198); fill_from_below and raise change a shape's top; get(p) returns one voxel's override. The layer has no copy, no diff and no 'what did this box hold'. Changes to simulation entities are closures sent to its thread.
- for a scene: Commands with inverses over the authoring world (spawn, despawn, set component: generic once components go through values) and, for voxels, a capture(box) giving a patch and an apply(patch) returning the changed box for the bus. A dig's side effects (bodies thrown, rubble written back by the simulation) are play-session state and not undoable; editor brushes must not go through Breaker::dig.

### Editor: save and load
- kind: editor-need
- where: /home/jayden/Documents/LongVoxel/crates/voxel-engine/src/edit.rs:162-199, 225-238; /home/jayden/Documents/LongVoxel/crates/voxel-app/src/main.rs:2364-2388; /home/jayden/Documents/LongVoxel/crates/voxel-sim/Cargo.toml:13-14; /home/jayden/Documents/LongVoxel/crates/voxel-engine/Cargo.toml:17
- detail: No scene is written anywhere. What would have to be saved: the world description (generator name and params, layers, materials); the edit layer (per chunk 512 B of set bits plus 1 B or 4,096 B of materials; shapes with material and top, which are order-dependent); hand placements; entities and components; environment; the physics file reference. The world cache (.cache/*.lvw) is derived, view-dependent data keyed by anchor and detail and is not the scene. RON and serde are already dependencies of voxel-sim; flate2 of voxel-engine.
- for a scene: Text (RON) for the description and entities so that it diffs and merges; a binary side file for the edit layer; assets by path relative to the scene file. Saved ids must be stable. Load order follows dependencies: materials, models, generator, layers, edit layer, entities, simulation.

### Editor: play-in-editor and stop
- kind: editor-need
- where: /home/jayden/Documents/LongVoxel/crates/voxel-sim/src/app.rs:39-49; /home/jayden/Documents/LongVoxel/crates/voxel-sim/src/runner.rs:95-156; /home/jayden/Documents/LongVoxel/crates/voxel-engine/src/edit.rs:760-778; /home/jayden/Documents/LongVoxel/crates/voxel-engine/src/stream.rs:852-869, 911; /home/jayden/Documents/LongVoxel/crates/voxel-sim/src/voxels.rs:48-53; /home/jayden/Documents/LongVoxel/crates/voxel-app/src/scene_sim.rs:353-378, 534
- detail: Sim holds boxed closures and a World of type-erased storages; neither can be cloned. SimHandle::spawn moves the Sim to its thread and Drop joins it; set_paused exists (runner.rs:144-146). The simulation writes the same edit layer the scene owns (rubble settling, flow). Edited::new accepts any source, so one edit layer can be laid over another, but a streamer's sources are fixed when it is made, and WorldVoxels takes a single edits handle to tell liquid that was put there from the world's own. Dig threads are detached.
- for a scene: Play is a session built from the saved form of the authoring scene (so save and load must be exact and quick), with its own Sim and its own top edit layer that everything writes to. Stop drops the session and sends the boxes it touched through the change bus. Needs: a session edit layer that can be emptied or swapped under a live streamer, threads owned by the session, and the camera restored.

### Editor: hot reload of assets and of the scene file
- kind: editor-need
- where: /home/jayden/Documents/LongVoxel/crates/voxel-sim/src/data.rs:164-171; /home/jayden/Documents/LongVoxel/crates/voxel-app/src/scene_sim.rs:41-49, 461; /home/jayden/Documents/LongVoxel/crates/voxel-engine/src/renderer.rs:898-928, 962-999; /home/jayden/Documents/LongVoxel/crates/voxel-engine/src/world.rs:364, 407, 421-424; /home/jayden/Documents/LongVoxel/crates/voxel-engine/src/stream.rs:3004, 3026; /home/jayden/Documents/LongVoxel/crates/voxel-engine/src/particles.rs:590-607; /home/jayden/Documents/LongVoxel/crates/voxel-engine/src/place.rs:876-883, 1553-1572
- detail: No file is watched; physics.ron is read at start, twice. set_materials may be called again whenever content re-registers materials (renderer.rs:898-899), but a material's transparency, sway, foliage class and albedo are baked into tree nodes when they are built (world.rs:364, 407, 421-424; stream.rs:3004, 3026), so a changed colour is right near the eye and stale in coarse nodes until they are rebuilt. set_effects rebuilds the cloud volume and waits for the device. Particle effects are read every frame, so their parameters can change live. Scatter's per-thread memo of plots is keyed by the scatter's seed alone (place.rs:1553-1572): a reloaded rule with the same seed and another density gets the old answers on threads that asked before.
- for a scene: Sort each asset by what a change costs: nothing (particle effect parameters, emitters), a re-upload (a material's look, the environment), a box rebuilt (a placement, a hand edit), the world rebuilt (generator params, a model's voxels, a material's flags). A scene-file reload is a diff of two descriptions into those classes. Memos must be keyed by instance, as Composed's are (place.rs:876-883).

### Editor: edit voxels (the edit layer)
- kind: editor-need
- where: /home/jayden/Documents/LongVoxel/crates/voxel-engine/src/edit.rs:1-16, 54-70, 157-160, 262-343, 578-743, 813-818, 855-879, 993-1008; /home/jayden/Documents/LongVoxel/crates/voxel-engine/src/place.rs:1-22
- detail: EditLayer offers set(p, mat), fill(Ball or Box, mat), fill_sphere, fill_from_below and raise. Shapes larger than 81 voxels cubed are kept as shapes and show at every cell size; smaller ones are written voxel by voxel (157-160). Single voxels count only in cells up to a chunk (16 voxels, 1 m) wide: they are 'nothing to a cell larger than a chunk' (997-1008). Edited::edit followed by Edited::reach gives the box to rebuild. An edited block of a prefab stops being a shared instance (872-879).
- for a scene: The edit layer is the right home for sculpting and destruction, and is already what the simulation writes. It is the wrong home for authored structures: voxel-by-voxel edits are not drawn beyond where cells are a metre. Authored geometry should be voxel models placed through the placement layer, which makes the far views itself, with the edit layer on top.

### Editor: gizmos and overlays (where the UI layer hooks in)
- kind: editor-need
- where: /home/jayden/Documents/LongVoxel/crates/voxel-app/src/viewer.rs:763-777, 1217-1268; /home/jayden/Documents/LongVoxel/crates/voxel-engine/src/headless.rs:65-128; /home/jayden/Documents/LongVoxel/crates/voxel-engine/src/bodies.rs:85, 154; /home/jayden/Documents/LongVoxel/crates/voxel-engine/src/renderer.rs:1000-1020
- detail: After the traced frame is blitted to the swapchain image, bodies and particles are drawn onto that image at the window's resolution inside one pass, timed as the frame's 'effects' (viewer.rs:1224-1268); the closure returns at once when there is nothing to draw (1225-1227). Headless does the same onto a copy. The body renderer has a depth image of its own. There is no text, line or icon drawing; the window's title is the only text output.
- for a scene: Noted only: the UI layer's draw belongs in this pass (one more record call, nothing when empty), at window resolution, and needs the traced depth to hide gizmos behind terrain. The scene must give every non-visual entity enough (a position, a radius or shape) for a gizmo to be drawn and picked.

### Alpine content inside voxel-engine, and in the cache fingerprint
- kind: in-the-way
- where: /home/jayden/Documents/LongVoxel/crates/voxel-engine/src/lib.rs:1-3; /home/jayden/Documents/LongVoxel/crates/voxel-engine/src/cache.rs:25-48; /home/jayden/Documents/LongVoxel/crates/voxel-engine/src/place.rs:1958, 1992, 2053; /home/jayden/Documents/LongVoxel/crates/voxel-sim/src/tests.rs:361
- detail: alpine.rs (3,274 lines), alpine_place.rs (179) and alpine_effects.rs (679) are modules of voxel-engine. cache.rs builds the cache's content fingerprint from include_str! of alpine.rs and alpine_place.rs together with place.rs, noise.rs, world.rs, material.rs and source.rs (32-40). noise.rs is used by alpine.rs alone. Three unit tests in place.rs call crate::alpine::tree_prefabs() and one test in voxel-sim calls voxel_engine::alpine::materials().
- for a scene: Each registered generator must supply its own version fingerprint and cache descriptor; the engine's fingerprint keeps engine files only. Moving the files changes the key once (one rebuild and the old files dropped by the keep-two rule) unless the hash chain is continued in the same order. The four tests move with the content or become integration tests; a unit test inside the engine cannot use a crate that depends on the engine.

### Arc<AlpineSource> as a concrete type through the app and the content
- kind: in-the-way
- where: /home/jayden/Documents/LongVoxel/crates/voxel-app/src/main.rs:806-813, 1661-1667, 1768-1780, 2249, 2297-2317, 2581, 2597, 2723-2726, 2814; /home/jayden/Documents/LongVoxel/crates/voxel-engine/src/alpine_effects.rs:19, 565; /home/jayden/Documents/LongVoxel/crates/voxel-engine/src/alpine_place.rs:69-73, 144-153
- detail: near_src is passed as its concrete type to alpine_effects, alpine_tour, lake_test, tops_check and sheet_truth, and is captured by the viewer's ground closure. Forest and the boulders' Scatter hold Arc<AlpineSource> as well.
- for a scene: A registry of trait objects alone cannot express this. Either a scene's build context lets later factories fetch earlier results by name and concrete type, or a content plugin registers one bundle factory that builds its generator, layers, services and spawners together.

### Indices handed across crates
- kind: in-the-way
- where: /home/jayden/Documents/LongVoxel/crates/voxel-engine/src/source.rs:22-29; /home/jayden/Documents/LongVoxel/crates/voxel-engine/src/bodies.rs:22-28, 48-72; /home/jayden/Documents/LongVoxel/crates/voxel-engine/src/effects.rs:285-286, 341; /home/jayden/Documents/LongVoxel/crates/voxel-engine/src/particles.rs:583; /home/jayden/Documents/LongVoxel/crates/voxel-sim/src/data.rs:140-157, 223; /home/jayden/Documents/LongVoxel/crates/voxel-sim/src/physics.rs:112-120, 1359; /home/jayden/Documents/LongVoxel/crates/voxel-sim/src/soft.rs:427; /home/jayden/Documents/LongVoxel/crates/voxel-sim/src/gas.rs:120; /home/jayden/Documents/LongVoxel/crates/voxel-app/src/scene_sim.rs:289-343, 460-462, 566-577, 1297; /home/jayden/Documents/LongVoxel/crates/voxel-app/src/viewer.rs:1022; /home/jayden/Documents/LongVoxel/crates/voxel-app/src/main.rs:2751-2752, 2884
- detail: Material id (u8; constants from alpine::mat used in the app). Prefab index (u32): InstanceRef.prefab; a body's model as PREFAB_BASE + prefab; Fallen::of(model - PREFAB_BASE). Body model index (u32): BodyLibrary name to index; RigidBody.model; BodyInstance.model as f32. Run-time model slot: Breaker.first + slot, with the count of library models passed in as a number; set_dynamic(slot); set_body_model. Body draw slot: BodyPose.id is Entity.index without its generation; soft pieces use 0x2000_0000 | index << 11 | k; slot = id % 4096. Particle effect index (usize) for emitters, bursts and on_hit. Gas kind (u32). Tree index: rebuild(0, ..) at every call.
- for a scene: Files refer to things by name; indices are assigned by the loader in one place and never written to a file. Where an index is baked into derived data (material id, prefab index) its assignment must be deterministic from the scene.

### The simulation's snapshot and commands are physics-specific and opaque
- kind: in-the-way
- where: /home/jayden/Documents/LongVoxel/crates/voxel-sim/src/runner.rs:17-61, 81-142; /home/jayden/Documents/LongVoxel/crates/voxel-sim/src/physics.rs:1342-1370; /home/jayden/Documents/LongVoxel/crates/voxel-sim/src/soft.rs:418-440; /home/jayden/Documents/LongVoxel/crates/voxel-sim/src/sheet.rs:3170-3175
- detail: Snapshot is a struct of fixed lists (bodies, gases, sheets, PhysStats) filled by each plugin's extract system and cloned every step (runner.rs:115). A new kind of thing to show needs a new field there (two in-flight branches each add one to runner.rs). Jobs are FnOnce(&mut World) closures: flexible, but they cannot be recorded or replayed.
- for a scene: Either the snapshot becomes extensible (a typed map that plugins write to) or the runtime keeps today's struct and adds a general list of entity poses by persistent id. Commands to the simulation should be data wherever an editor needs to undo or replay them.

### Sources, placements, prefab table and GPU capacity are fixed when a world is opened
- kind: in-the-way
- where: /home/jayden/Documents/LongVoxel/crates/voxel-engine/src/stream.rs:46-59, 852-869, 911; /home/jayden/Documents/LongVoxel/crates/voxel-engine/src/edit.rs:760-778, 805-808; /home/jayden/Documents/LongVoxel/crates/voxel-engine/src/place.rs:83-100, 897-910, 935-948; /home/jayden/Documents/LongVoxel/crates/voxel-engine/src/world.rs:64-78; /home/jayden/Documents/LongVoxel/crates/voxel-engine/src/gpu_world.rs:14-27; /home/jayden/Documents/LongVoxel/crates/voxel-engine/src/renderer.rs:862-896; /home/jayden/Documents/LongVoxel/crates/voxel-app/src/main.rs:2621-2646; /home/jayden/Documents/LongVoxel/crates/voxel-app/src/viewer.rs:648-663
- detail: Streamer takes its TreeDescs (root, depth, source, units per metre, offset, prefab table) into an Arc at construction. Edited.inner is set once. PlacementList is a HashMap built in new() with no insert or remove. Composed's layers and models are fixed by its builder. The prefab table is a fixed range. GpuWorld's node and material capacity is chosen at creation from the world's size and the card's free memory. bind_world rewrites the descriptor sets and can be called again; the viewer's recreate() already rebuilds renderer state in place on a resize.
- for a scene: Today 'the scene changed' can only mean 'voxels inside a box changed' (Streamer::rebuild). Adding a placement needs a list layer that can be changed under readers, plus the change bus. Adding a model or a layer, or swapping the generator, needs a re-open (new world, GpuWorld and Streamer) under a living window and renderer.

### EditLayer: no save, no copy, no patch, no clear
- kind: in-the-way
- where: /home/jayden/Documents/LongVoxel/crates/voxel-engine/src/edit.rs:162-171, 225-238, 747-756, 760-768, 813-818
- detail: The layer derives Default only and its fields are private; size() reports counts of chunks, mixed chunks and shapes. A chunk with mixed materials is 512 B of set bits and a 4,096 B material box; one whose changed voxels are all the same is 512 B and a byte.
- for a scene: Needs: binary write and read, capture and apply of a patch, and a clear that returns the touched boxes. Sizes to design around: about 4.6 KB raw per mixed 1 m chunk, 0.5 KB for a one-material chunk.

### Effects linked by index; emitter state kept by index
- kind: in-the-way
- where: /home/jayden/Documents/LongVoxel/crates/voxel-engine/src/effects.rs:392-401; /home/jayden/Documents/LongVoxel/crates/voxel-engine/src/particles.rs:61-71, 150-171, 590-607; /home/jayden/Documents/LongVoxel/crates/voxel-engine/src/headless.rs:174; /home/jayden/Documents/LongVoxel/crates/voxel-app/src/viewer.rs:974-976
- detail: ParticleRenderer keeps per-emitter state in Vecs indexed like Effects.emitters (owed, begun, next_burst, out_since), so removing or reordering an emitter hands its state to another. The viewer passes &cfg.effects each frame; HeadlessRenderer takes Effects by value once. Limits: MAX_DRAWS 16, MAX_EFFECTS 32.
- for a scene: Emitters as entities need a stable key for their GPU-side state. The Effects value the renderers take should be rebuilt from entities when they change (not every frame), with a version.

### Process-global state: memos, statics, cwd paths, environment switches, exit()
- kind: in-the-way
- where: /home/jayden/Documents/LongVoxel/crates/voxel-engine/src/place.rs:840-883, 1553-1572; /home/jayden/Documents/LongVoxel/crates/voxel-engine/src/world.rs:948-953; /home/jayden/Documents/LongVoxel/crates/voxel-engine/src/alpine.rs:765-767, 872-882, 942-949; /home/jayden/Documents/LongVoxel/crates/voxel-engine/src/cache.rs:62-64; /home/jayden/Documents/LongVoxel/crates/voxel-app/src/scene_sim.rs:41, 1283; /home/jayden/Documents/LongVoxel/crates/voxel-app/src/main.rs:346-349, 379-383; /home/jayden/Documents/LongVoxel/crates/voxel-app/src/viewer.rs:997, 1049
- detail: Per-thread memos: Composed's are keyed by a fresh id per world (correct); Scatter's PLOTS by seed only; alpine has five of its own. Statics: CLASSIFY_CALLS, SAMPLE_CALLS and BUILD_STOP are shared by every world build in the process, so two builds at once (a background cache build and a re-open) share the stop flag. tree_models() is a OnceLock. '.cache/' and 'assets/physics.ron' are relative to the working directory. Some of the LV_* switches are read every frame. cached_world calls std::process::exit(2) when a build is too large.
- for a scene: An editor opens, closes and re-opens scenes in one process and may hold two at once (edit and play). That needs memos keyed by instance, build state per build, paths resolved from the scene file or a project root, and errors returned, not exited on.

### viewer::run consumes Gpu, GpuWorld and Streamer
- kind: in-the-way
- where: /home/jayden/Documents/LongVoxel/crates/voxel-app/src/viewer.rs:165-174, 236-238, 1532-1560
- detail: run(gpu, world, streamer, cfg) moves all three into App and returns only when the event loop ends; cleanup() destroys them. ViewerConfig is consumed too, and cfg.sim, cfg.effects and cfg.tour are read through self.cfg for the whole run.
- for a scene: Loading another scene, or entering and leaving play, must not need a new process or window. The runtime owns Gpu and window for its life and replaces the scene's GPU world, streamer and renderer bindings under them.

### World cache policy assumes one scene
- kind: in-the-way
- where: /home/jayden/Documents/LongVoxel/crates/voxel-engine/src/cache.rs:4-9, 17-20, 58-70, 213-239; /home/jayden/Documents/LongVoxel/crates/voxel-app/src/main.rs:2364-2378, 2468-2473
- detail: One file per kind ('near', 'far') and parameter string, named by a hash of the string. After each save all but the two most recently written or read of that kind are deleted. The parameter strings are built in main.rs and begin with the literal 'alpine'; they include seed, depth, gen angle, the build anchor to 0.1 m and the placement variant.
- for a scene: With more than one scene, or one scene opened at several anchors, each open evicts another's cache and pays a rebuild. The key must be derived from the scene (generator name and params, layers, material table, model set, content fingerprint). How many files to keep per scene is the user's call, who wants a small disk footprint.

### Crate layout to aim for
- kind: crate-layout
- where: /home/jayden/Documents/LongVoxel/Cargo.toml:1-3; /home/jayden/Documents/LongVoxel/crates/voxel-sim/Cargo.toml:7-14; /home/jayden/Documents/LongVoxel/crates/voxel-sim/src/lib.rs:36-54; /home/jayden/Documents/LongVoxel/crates/voxel-sim/src/ecs.rs:22-24; /home/jayden/Documents/LongVoxel/crates/voxel-sim/src/app.rs:5
- detail: Today: voxel-engine, then voxel-sim on it, then voxel-app on both. voxel-sim uses only CPU-side engine modules (source, edit, material, VOXEL_SIZE_M). ecs.rs depends on std alone and app.rs on ecs alone. Target: voxel-engine (as is, minus alpine); voxel-ecs (ecs.rs and app.rs, re-exported from voxel-sim so voxel_sim::ecs::World still resolves); voxel-sim (plus Breaker, DigJob and Change from scene_sim.rs); voxel-scene (description, content registry, component registry, save and load, the opened Scene with its change bus; depends on engine, ecs, sim); voxel-runtime (the one frame, offscreen and windowed presentation, the winit loop, governor, input; depends on scene); a content crate for alpine (its three files, noise.rs, its tests, its alpine-only checks, one register function); bins: voxel (the CLI and headless tests) now, editor and games later.
- for a scene: The scene crate is the hub: content crates depend on it to register, the runtime depends on it to run. The engine never learns of scenes or entities (it keeps taking Effects, Environment and lists of BodyInstance), which protects the renderer's measured paths.

### Step 0: let the four in-flight branches land
- kind: step
- where: /home/jayden/Documents/LongVoxel/TODO.md:6-10, 117-119; git branches smoke/own-layer, water/lake-in-motion, water/meets-physics, fix/midair-freeze (worktrees under /home/jayden/Documents/LongVoxel/.claude/worktrees)
- detail: Against their merge bases: smoke/own-layer changes viewer.rs (77 lines), scene_sim.rs (44), headless.rs, renderer.rs, runner.rs. water/lake-in-motion changes main.rs (56, in lake_test). water/meets-physics changes main.rs (73), scene_sim.rs, viewer.rs, runner.rs (a new BodyPose field). fix/midair-freeze changes main.rs (273, including new flags and blast_test) and scene_sim.rs (629).
- for a scene: No restructuring of main.rs, viewer.rs or scene_sim.rs before these merge. New files and new crates can be written meanwhile.

### Step 1 (the smallest first step): a scene description, a registry, a loader; alpine reached by name
- kind: step
- where: /home/jayden/Documents/LongVoxel/crates/voxel-app/src/main.rs:2249-2250, 2273-2301, 2315-2340, 2364-2537, 2600-2614, 386-403, 466-484; /home/jayden/Documents/LongVoxel/crates/voxel-sim/src/data.rs:16-17, 164-171
- detail: Add a voxel-scene crate (new files only) with SceneDesc (serde, RON), a Registry of named factories (generator, placement rule, material table, entity spawner, service, simulation plugin) and Scene::open(desc, registry, options). Add assets/scenes/alpine.ron, compiled in as a fallback the way physics.ron is. Add one file in the app that registers the three alpine modules under names. Replace the listed blocks of main.rs with one Scene::open call and pass &scene where near_src, registry, edits, world_src, effects, tour and env are passed today. Flags become overrides on the description; add --scene <file>. Each generator supplies its cache descriptor so the key strings stay byte for byte what main.rs:2364-2378 and 2468-2473 build. Add a second, tiny scene (flat-ground generator, three hand-placed VoxelModels through PlacementList, one emitter, no far tree, no tour) run by the same binary.
- for a scene: After it, the alpine scene is a file read through the same code as any other; grep for 'alpine' in the app finds the registration file and the default scene's name. No ECS change, no moved files. Checks: LV_WORLD_HASH hashes of the near and far worlds equal before and after; the first run afterwards logs 'loaded cached near world' (keys unchanged); --stream-test with --edit-test; --blast-test; --hang-test; lod_truth.sh; a still rendered with --no-effects --no-stream compared by --diff at tolerance 0; the headless flight --path bench:40@300 --frames 3600 within noise.

### Step 2: the simulation built from the scene
- kind: step
- where: /home/jayden/Documents/LongVoxel/crates/voxel-app/src/scene_sim.rs:39-49, 353-378, 460-475; /home/jayden/Documents/LongVoxel/crates/voxel-app/src/main.rs:560-566, 852-854, 1001-1003, 1270-1272, 1669, 2830-2842
- detail: Scene::simulation() replaces build + settling + Breaker::new at the seven sites: one parse of the physics file, whose path comes from the scene; plugins listed by name in the scene, in order; the sky (sun, wind) set from the scene's environment. Breaker, DigJob and Change move to voxel-sim with the body-model layout (library count, PREFAB_BASE, slot count) passed as parameters. 'What a dig throws' becomes data.
- for a scene: The simulation's world is then made by the scene, in one place, and a game's own plugin is one registered name. Checks: --blast-test, --hang-test, --spring-test, --lake-test give the same counts; cargo test for voxel-sim.

### Step 3: one runtime frame, two presentations; a change bus
- kind: step
- where: /home/jayden/Documents/LongVoxel/crates/voxel-app/src/viewer.rs:950-1061, 1126-1140, 1217-1268; /home/jayden/Documents/LongVoxel/crates/voxel-app/src/main.rs:3069-3119; /home/jayden/Documents/LongVoxel/crates/voxel-engine/src/headless.rs:15-35, 65-128, 277
- detail: A Runtime that owns Gpu, GpuWorld, Streamer, TraceRenderer, the four overlay renderers, the scene and its simulation (threaded or stepped by hand). frame(input) does what viewer.rs:950-1061 and main.rs:3069-3119 both do; presentation is a swapchain image or an offscreen image. The pacing code moves as it is. The scene gets changed(lo, hi), which the runtime fans out to streamer, renderer and simulation. viewer.rs becomes the test-viewer program on the windowed runtime; the headless CLI is a loop over frame().
- for a scene: Gives the editor its two foundations: one place to add a draw (gizmos, UI) and one place to announce an edit. Checks: the windowed benchmark and the headless flight, interleaved A/B, two or more runs each, before and after; pixel diffs of stills; flag names and log lines unchanged.

### Step 4: the entity world, the component registry, save and load
- kind: step
- where: /home/jayden/Documents/LongVoxel/crates/voxel-sim/src/ecs.rs:169-343; /home/jayden/Documents/LongVoxel/crates/voxel-engine/src/effects.rs:392-408; /home/jayden/Documents/LongVoxel/crates/voxel-engine/src/edit.rs:225-238
- detail: A scene World on the app thread (the same ECS, with entities(), a component listing, Name and a persistent id). Camera, environment, wind, wind zones, clouds, particle zones, emitters, views (tour stops), springs, spawned bodies and hand-placed models become entities; alpine's are spawned by its registered function and marked generated. Effects and the environment are derived from entities when they change. A component registry by name through serde. Save and load of entities (RON) and of the edit layer (binary). Simulation entities carry the persistent id of the scene entity they came from, and the snapshot reports it.
- for a scene: This is the entity model proper. With steps 1 to 3 in place it changes no measured path: the renderers are still handed the same Effects, Environment and body lists.

### Step 5: the mechanical crate moves
- kind: step
- where: /home/jayden/Documents/LongVoxel/crates/voxel-engine/src/lib.rs:1-22; /home/jayden/Documents/LongVoxel/crates/voxel-engine/src/cache.rs:25-48; /home/jayden/Documents/LongVoxel/crates/voxel-sim/src/lib.rs:41-54; /home/jayden/Documents/LongVoxel/tools/measure/long_flight.sh:10-15; /home/jayden/Documents/LongVoxel/tools/measure/ray_stats.sh:5
- detail: alpine*.rs and noise.rs to a content crate, with the fingerprint handed over by the generator; ecs.rs and app.rs to voxel-ecs with re-exports; the runtime and viewer out of voxel-app into voxel-runtime; the bin stays named voxel. The alpine-dependent tests go with the content.
- for a scene: Pure moves once the seams exist. Costs to expect: one cache rebuild if the fingerprint changes, and the measurement scripts' sed patterns, which assume log lines come from modules named voxel or stream.

### Tests and measurements that must stay green at every step
- kind: must-keep-working
- where: /home/jayden/Documents/LongVoxel/crates/voxel-app/src/main.rs:386-403, 466-484, 549-1653, 3187-3275; /home/jayden/Documents/LongVoxel/crates/voxel-app/src/viewer.rs:1810-2011; /home/jayden/Documents/LongVoxel/tools/measure/README.md:1-60; /home/jayden/Documents/LongVoxel/tools/measure/long_flight.sh:10-15; /home/jayden/Documents/LongVoxel/tools/measure/lod_lag.sh:10; /home/jayden/Documents/LongVoxel/tools/measure/ray_stats.sh:5; /home/jayden/Documents/LongVoxel/tools/measure/ab_time.sh:6; /home/jayden/Documents/LongVoxel/tools/measure/desktop_load.sh:17
- detail: CPU-only: --stream-test dx,dy,dz with --edit-test (compares the streamed tree node for node with a fresh build), --blast-test n, --hang-test, --spring-test s, --lake-test s, --sheet-bench. GPU headless: the default render to out.png, --path <name or bench:speed@fps> --frames n, --settle, --flicker, --sheet-truth, LV_REPLAY. Windowed: --view --bench secs, whose report lines begin 'BENCH'. Equivalence tools: LV_WORLD_HASH and voxel --diff a.png b.png tol. The scripts pass --frames, --out, --no-effects, --path, --debug, --no-stream, --view-pos, --yaw, --pitch, --pos, --settle, --agl, --no-ts, --gen-bias, --no-cb, --lod-bias, --no-far, --no-sim, --bench, --diff. They cut log lines by text ('frame(s)' and 'steady', 'path ends at', 'at rest where', 'lod stream', 'flight:', 'BENCH internal', 'rays:') with sed patterns that expect the log prefix to end in 'voxel]' or 'stream]'. cargo tests: voxel-sim tests.rs (4,100 lines), the ecs, place.rs, governor and viewer tests.
- for a scene: Flag names, log texts and the logging module names are an interface the measurement scripts depend on. The alpine scene opened from a file must give the same world hashes and cache keys as today's hand set-up.

## Constraints

- Threads. The app thread runs the winit loop and every Vulkan call (/home/jayden/Documents/LongVoxel/crates/voxel-app/src/viewer.rs:833-1515). The 'lod-stream' thread and its workers call VoxelSource methods concurrently at any time: the trait is Sync (/home/jayden/Documents/LongVoxel/crates/voxel-engine/src/source.rs:55; /home/jayden/Documents/LongVoxel/crates/voxel-engine/src/stream.rs:52, 936). The 'simulation' thread owns the Sim and its World; the app reaches it only by jobs run before the next step and by reading a published snapshot (/home/jayden/Documents/LongVoxel/crates/voxel-sim/src/runner.rs:85-142). Each dig is a detached thread (/home/jayden/Documents/LongVoxel/crates/voxel-app/src/scene_sim.rs:534); a fallen tree is worked out on another (/home/jayden/Documents/LongVoxel/crates/voxel-sim/src/rubble.rs:10-16, 281-285); a background pool builds the full world for the cache (/home/jayden/Documents/LongVoxel/crates/voxel-engine/src/cache.rs:402-412). An entity model must say which thread owns which world.
- The renderer never waits for a simulation step (/home/jayden/Documents/LongVoxel/crates/voxel-sim/src/runner.rs:1-8). Nothing an editor or scene adds may make the draw thread block on the simulation or the streamer; the existing queries are written not to (clearance_vox and submerged use try_read and fall back: /home/jayden/Documents/LongVoxel/crates/voxel-engine/src/stream.rs:1088-1110).
- Voxel-change protocol. After a source's content changes, Streamer::rebuild(tree, lo, hi) must be called after the change, with the box widened by Edited::reach (/home/jayden/Documents/LongVoxel/crates/voxel-engine/src/stream.rs:1059-1069; /home/jayden/Documents/LongVoxel/crates/voxel-engine/src/edit.rs:855-860); the renderer's history must be told (/home/jayden/Documents/LongVoxel/crates/voxel-engine/src/renderer.rs:1063-1078); the simulation needs five notifications (/home/jayden/Documents/LongVoxel/crates/voxel-app/src/scene_sim.rs:265-279). A change made off the simulation's thread is bracketed by Edited::begin and told so that nothing settles into a box whose change the simulation has not heard of (/home/jayden/Documents/LongVoxel/crates/voxel-engine/src/edit.rs:780-803).
- A VoxelSource's obligations bind every generator, layer and imported model: classify must be conservative, a block that samples empty must hold nothing at any finer size, and what instance_at returns must be voxel for voxel what sample_block gives (/home/jayden/Documents/LongVoxel/crates/voxel-engine/src/source.rs:68-80, 164-184). Content registered by name is trusted to keep them; a breach shows as holes or as streamed and fresh trees disagreeing.
- Frame cost. The target is 250 fps (4 ms). The engine's own frame at a quarter of the image has a median of 2.72 ms and a slowest hundredth of 2.90 by /home/jayden/Documents/LongVoxel/tools/measure/README.md:68-78. Work on the draw thread is counted in tenths of a millisecond: handing 'seen' cells to the streamer was moved off it at 0.4 ms (/home/jayden/Documents/LongVoxel/crates/voxel-engine/src/stream.rs:1002-1004), and uploads are metered per frame (/home/jayden/Documents/LongVoxel/crates/voxel-engine/src/stream.rs:1045-1057). Turning scene entities into draw lists each frame must stay proportional to what is in view and must not allocate per entity.
- The present and pacing sequence is tuned by measurement and must be carried over unchanged: five swapchain images, present of the previous frame after recording this one with an awake wait, the 0.2 ms gap after a present while frames are heavy (/home/jayden/Documents/LongVoxel/crates/voxel-app/src/viewer.rs:77-83, 493-517, 1285-1396).
- Simulation cost. A step stands for 1/60 s (/home/jayden/Documents/LongVoxel/assets/physics.ron:7) and the tests count steps that take longer (/home/jayden/Documents/LongVoxel/crates/voxel-app/src/main.rs:1309-1310). The body caps are BODIES_MOST 2400 and WHOLES_MOST 96 (/home/jayden/Documents/LongVoxel/crates/voxel-app/src/scene_sim.rs:23-37). The snapshot is cloned every step (/home/jayden/Documents/LongVoxel/crates/voxel-sim/src/runner.rs:115).
- Material ids are one byte, 0 is 'none', 255 at most (/home/jayden/Documents/LongVoxel/crates/voxel-engine/src/material.rs:141, 163-192), and are baked into built trees, cache files, edit chunks, body shapes and the physics table of 256 entries (/home/jayden/Documents/LongVoxel/crates/voxel-sim/src/physics.rs:65-67). A material's transparency, sway, foliage class and albedo are baked into tree nodes when built (/home/jayden/Documents/LongVoxel/crates/voxel-engine/src/world.rs:364, 407, 421-424; /home/jayden/Documents/LongVoxel/crates/voxel-engine/src/stream.rs:3004, 3026). The cache is invalidated on a material change today only because the table is Rust source inside the fingerprint (/home/jayden/Documents/LongVoxel/crates/voxel-engine/src/cache.rs:31-48).
- Prefab indices follow the order of VoxelSource::prefabs(): the base's own first, then each layer's in the order added (/home/jayden/Documents/LongVoxel/crates/voxel-engine/src/place.rs:906-907, 943-946). They appear in InstanceRef, in body model numbers as PREFAB_BASE + prefab (/home/jayden/Documents/LongVoxel/crates/voxel-engine/src/bodies.rs:69-72) and in Fallen (/home/jayden/Documents/LongVoxel/crates/voxel-sim/src/rubble.rs:70-73). Prefab subtrees occupy a fixed range built with the world (/home/jayden/Documents/LongVoxel/crates/voxel-engine/src/world.rs:64-78, 864-872).
- Placement grid. The instance block is a power of four of at least 16 voxels, one size for a whole world (/home/jayden/Documents/LongVoxel/crates/voxel-engine/src/source.rs:56-58; /home/jayden/Documents/LongVoxel/crates/voxel-engine/src/place.rs:916-919); the alpine scene uses 16 voxels, 1 m (/home/jayden/Documents/LongVoxel/crates/voxel-engine/src/alpine.rs:304). A placement is an integer voxel corner with no rotation; only placements on block multiples share one copy (/home/jayden/Documents/LongVoxel/crates/voxel-engine/src/place.rs:29-41).
- Fixed-size tables a scene file can overrun: MAX_BODIES 4096, MAX_MODELS 1024, DYN_VOXELS 512 (/home/jayden/Documents/LongVoxel/crates/voxel-engine/src/bodies.rs:22-28); GAS_SLOTS 8 (/home/jayden/Documents/LongVoxel/crates/voxel-engine/src/gas.rs:21); MAX_CLOUDS 2 and MAX_WIND_ZONES 2 (/home/jayden/Documents/LongVoxel/crates/voxel-engine/src/effects.rs:101, 389); particle MAX_DRAWS 16 and MAX_EFFECTS 32 (/home/jayden/Documents/LongVoxel/crates/voxel-engine/src/particles.rs:61, 69); four 'just changed' boxes, a fifth merged into the first (/home/jayden/Documents/LongVoxel/crates/voxel-engine/src/renderer.rs:1063-1078); 32 x 32 sheet tiles (/home/jayden/Documents/LongVoxel/crates/voxel-engine/src/sheet.rs:24-28). Loading must check and say, not truncate silently.
- Extent and precision. The near tree is depth 10 at 6.25 cm, a 65,536 m cube with its corner at the world's origin (/home/jayden/Documents/LongVoxel/crates/voxel-app/src/main.rs:2251-2252; /home/jayden/Documents/LongVoxel/crates/voxel-engine/src/lib.rs:59). The far tree is depth 9 at 16 m, 4,194 km, with the near world centred in it (/home/jayden/Documents/LongVoxel/crates/voxel-app/src/main.rs:29-30, 2455). The camera's position is f32 metres (/home/jayden/Documents/LongVoxel/crates/voxel-engine/src/types.rs:132-138). Simulation poses and emitters are f64 (/home/jayden/Documents/LongVoxel/crates/voxel-sim/src/physics.rs:141-145; /home/jayden/Documents/LongVoxel/crates/voxel-engine/src/effects.rs:343); voxel coordinates are i64 (/home/jayden/Documents/LongVoxel/crates/voxel-engine/src/source.rs:9). A scene file should hold f64 positions.
- Tree 0 is the near tree by convention: edits, physics, clearance and submerged all assume it (/home/jayden/Documents/LongVoxel/crates/voxel-engine/src/stream.rs:1088-1110) and every rebuild call passes 0. The far tree has its own source, no placement layers and no edits (/home/jayden/Documents/LongVoxel/crates/voxel-app/src/main.rs:2389-2395, 2464-2524).
- A built world is view-dependent and derived. It is built around an anchor with a generation angle that comes from render height, fov and --gen-bias (/home/jayden/Documents/LongVoxel/crates/voxel-engine/src/world.rs:98-108; /home/jayden/Documents/LongVoxel/crates/voxel-app/src/main.rs:2271-2272, 2313, 2379-2388). It is cached per parameter string, two files per kind, in a cwd-relative .cache (/home/jayden/Documents/LongVoxel/crates/voxel-engine/src/cache.rs:20, 62-64, 213-239). The cache is not the scene and the scene must not depend on it.
- The cached world is built from the edit-layer source, which is empty at that moment (/home/jayden/Documents/LongVoxel/crates/voxel-app/src/main.rs:2406-2434). A scene loaded with saved edits must either key the cache on them or build without them and rebuild their boxes after loading.
- Single edited voxels are not drawn in cells wider than a chunk of 16 voxels; only shapes show at every size (/home/jayden/Documents/LongVoxel/crates/voxel-engine/src/edit.rs:54-55, 157-160, 993-1008).
- Headless runs repeat exactly because time is frame/250, the simulation is stepped by hand, digs are waited for and sheets wait for their ground when there is no clock (/home/jayden/Documents/LongVoxel/crates/voxel-app/src/main.rs:2877, 3034-3038; /home/jayden/Documents/LongVoxel/crates/voxel-sim/src/runner.rs:73-79; /home/jayden/Documents/LongVoxel/crates/voxel-sim/src/sheet.rs:2291-2300). A runtime must keep that mode.
- Simulation plugins are order-sensitive and one of them was once added twice (/home/jayden/Documents/LongVoxel/crates/voxel-app/src/main.rs:561-564; /home/jayden/Documents/LongVoxel/crates/voxel-sim/src/sheet.rs:3155-3158). Systems run in the order added within three sets (/home/jayden/Documents/LongVoxel/crates/voxel-sim/src/app.rs:7-15, 89-105). A scene's plugin list is an ordered list.
- The measurement scripts are an interface: flag names, log line texts, and log prefixes ending in 'voxel]' or 'stream]' (/home/jayden/Documents/LongVoxel/tools/measure/long_flight.sh:10-15; /home/jayden/Documents/LongVoxel/tools/measure/lod_lag.sh:10; /home/jayden/Documents/LongVoxel/tools/measure/ray_stats.sh:5; /home/jayden/Documents/LongVoxel/tools/measure/ab_time.sh:6; /home/jayden/Documents/LongVoxel/tools/measure/desktop_load.sh:17).
- Four branches in flight edit main.rs, viewer.rs and scene_sim.rs, and two of them runner.rs (/home/jayden/Documents/LongVoxel/TODO.md:6-10). Restructuring those files before they land multiplies conflicts.
- The global allocator is the bin's choice and the streamer's speed depends on it (/home/jayden/Documents/LongVoxel/crates/voxel-app/src/main.rs:7-11). Every program built on the runtime must set it.
- Working-directory paths: .cache (/home/jayden/Documents/LongVoxel/crates/voxel-engine/src/cache.rs:63) and assets/physics.ron (/home/jayden/Documents/LongVoxel/crates/voxel-app/src/scene_sim.rs:41), with a compiled-in copy used only when the file is absent; a file that is there and wrong is an error (/home/jayden/Documents/LongVoxel/crates/voxel-sim/src/data.rs:16-17, 164-171).

## Gaps

- A library the application can be built from: voxel-app is a bin only (/home/jayden/Documents/LongVoxel/crates/voxel-app/Cargo.toml:7-9).
- A scene description type, a file format for it, a loader and a saver. Nothing reads or writes a scene.
- A registry of content by name: generators, placement rules, material tables, entity spawners, services (ground height, spawn chooser), simulation plugins and systems, component types.
- A build context for opening a scene in which a later factory can reach an earlier result by name and concrete type (the Forest rule and the effects need the AlpineSource itself).
- A runtime object that owns Gpu, GpuWorld, Streamer, the renderers, the scene and the simulation, with windowed and offscreen presentation and a stepped-by-hand mode.
- One 'voxels changed' bus on the scene that reaches the streamer, the renderer's history and the simulation.
- An entity world on the app thread: persistent ids, names, a transform (f64 position, quaternion, scale), and the link between a scene entity and the simulation entity made from it.
- In the ECS: iteration over entities, listing an entity's components, component names. Hierarchy and change detection are absent too; whether they are wanted is a design question.
- A component registry with field access by name and (de)serialisation. Serialize on existing data types; serde in voxel-engine for Effects, Emitter, Cloud, Wind, Environment, Material and Camera; an owned String in TourStop.
- Lookup of a material id by name; a rule for how ids are fixed in a scene.
- Picking beyond voxels: bodies, placed instances in blocks mixed with ground, water sheets as a pick result, gizmos of non-visual entities; a filter for what a pick may pass through; optionally depth readback from the renderer.
- A placement list that can be added to, moved in and removed from while the streamer reads it, reporting the boxes to rebuild.
- A placement with rotation and scale (free placement); the format should carry the full transform before the engine can honour it.
- Adding a voxel model to a world that is already built (the prefab table is a fixed range).
- Edit layer: binary save and load, a copy or patch of a box for undo, a clear that returns the touched boxes, and a session layer that can be swapped under a live streamer.
- A command stack (undo and redo) and commands to the simulation as data.
- Re-opening or swapping a scene under a living window, Gpu and renderer; nothing does this except the renderer's recreate() on resize.
- File watching and reload hooks; a classification of assets by what a change costs.
- Cache keys derived from the scene (generator and params, layers, material table, model set, per-generator fingerprint) and a cache policy for more than one scene.
- Asset and data paths resolved relative to the scene file or a project root.
- Stable keys for emitters' GPU-side state; scene data for 'what a dig throws up' in place of name conventions.
- A generic ground-height query and spawn chooser for scenes with no heightfield of their own.
- Input mapping (named actions), camera controllers as systems, and a small trait a game or editor implements to be called each frame.
- A UI and debug-draw layer: text, lines, icons. Only the hook exists (the overlay pass).
- A second scene. Until one exists nothing proves the loader is not alpine-shaped.
- Outside this part but touching the format: no mesh renderer exists (bodies are voxel grids: /home/jayden/Documents/LongVoxel/crates/voxel-engine/src/bodies.rs:1-10) and lighting is sun and sky only (/home/jayden/Documents/LongVoxel/crates/voxel-engine/src/atmosphere.rs:14-28), so a mesh-model component and a light component would have nothing to drive yet.

## Recommendations

WHAT I WOULD DO

1. Treat 'scene' as three separable things, because the code already separates them.
   - The world: a base generator, an ordered list of placement layers, an optional far generator, a material table, and an edit layer on top. All of it is a VoxelSource stack that exists today (AlpineSource, Composed, Edited).
   - The entities: everything with a place or a state of its own.
   - The session: camera, render settings, what is playing.
   Only the first two are saved. The built tree and its cache are derived and never part of a scene.

2. Keep three tiers of 'placed thing' apart in the model.
   - Rule-placed instances (the forest: millions) stay implicit. The layer is the entity; a tree is not.
   - Hand-placed instances are entities with a transform and a model name, mirrored into a list layer.
   - Run-time things (rubble, puffs) are entities of the play session only.
   An editor that picks a forest tree gets (layer, plot) and may promote it to a hand-placed override. It never enumerates the forest.

3. Authored structures go through the placement layer as voxel models, not into the edit layer. The placement layer makes every coarser view (place.rs:1-22); the edit layer does not draw single voxels beyond metre cells (edit.rs:997-1008). The edit layer stays what it is: sculpting and destruction, written by tools and by the simulation.

4. The engine's public surface, as the smallest set that makes a game or editor a short program:

   voxel-scene
     Registry: generator(name, fn(params, &mut Build) -> source), placement(name, fn(params, &Build) -> (models, placements)), materials(name, fn() -> MaterialRegistry), spawner(name, fn(params, &Build, &mut World)), service(name, ..), plugin(name, fn(params, &mut Sim)), component::<T>(name).
     SceneDesc: the RON form.
     Scene::open(desc, &Registry, &OpenOptions) -> Scene. No GPU needed.
     Scene: voxels (the Edited), far source, materials, world (entities), simulation() -> Sim, ground(x, z), pick(ray, filter), changed(lo, hi), save(path).

   voxel-runtime
     Runtime::offscreen(scene, settings) and Runtime::windowed(..).
     frame(&FrameInput { camera, time, step_sim }) -> PassTimes; read_pixels().
     run(scene, settings, impl Game), where Game has one per-frame method that is given the runtime and the input state.

   A game's main is then: make a Registry with the engine's defaults, call the content crate's register, open a scene file, run. The headless CLI is a loop over frame().

5. Register content explicitly from main (alpine::register(&mut registry)). The Forest rule, the effects and the tour need the generator's concrete type (alpine_place.rs:69-73; alpine_effects.rs:19). So the build context must let a factory fetch an earlier result by name and type, or a content crate registers one bundle factory. I would allow both and use the bundle for alpine.

6. Keep alpine's effects and tour generated in the first step: a registered spawner run at open, entities marked generated and not saved. They are computed from the terrain and the spawn point; baking them to absolute coordinates would break --seed and risk the benchmark's picture. An editor can offer 'bake to file' later. This is also the hybrid the user described: generated things beside saved ones.

7. For the entity model, extend the existing ECS; it is 416 lines, dependency-free and proven under the physics. Add entities(), a component listing, a Name and a persistent id. Lift ecs.rs and app.rs into voxel-ecs with re-exports so no path breaks. Put an authoring World on the app thread and leave the simulation's World on its thread: authoring entities with physics components are spawned into the simulation carrying their persistent id, and the snapshot reports it back.

8. For field editing and saving, use the serde derives the project already uses and a dynamic value in between: one registry entry per component name with insert-from-value, read-to-value, remove and default. Check first whether ron::Value round-trips enums in ron 0.12; if not, keep RON for files and use another dynamic value in memory.

9. Make the change bus the one way anything alters voxels: Scene::changed(lo, hi) fanned out by the runtime. Undo, a moved placement, play/stop and hot reload all reduce to 'change the stack, then announce boxes'.

10. Play mode as a session on top of the authoring scene: its own Sim built from the saved form, its own top edit layer. Stop drops both and announces the boxes the session touched. This needs save and load to be exact and quick for entities, and an edit layer that can be emptied under a live streamer. It needs no copy of the voxel world.

11. Order of work:
   Step 0. Let the four in-flight branches land.
   Step 1. Scene description + registry + loader; assets/scenes/alpine.ron; main.rs's hand set-up replaced by Scene::open; flags as overrides; --scene; a second tiny scene. No ECS change, no moved files, cache keys and world hashes byte-identical.
   Step 2. The simulation built by the scene: one parse of the physics file, plugins by name, Breaker and DigJob into voxel-sim.
   Step 3. One runtime frame with two presentations, and the change bus; the viewer becomes a program on it.
   Step 4. The entity world, component registry, save and load of entities and of the edit layer.
   Step 5. The mechanical crate moves (alpine out of the engine, voxel-ecs, voxel-runtime).
   Free placement, import, local lights and the UI layer then land on a format that already has names, transforms and a place to draw.

12. At every step run what the project already leans on: LV_WORLD_HASH before and after; --stream-test with --edit-test; --blast-test and --hang-test; lod_truth.sh; a still compared with --diff at tolerance 0; the headless flight; and for step 3 the windowed benchmark, interleaved, two or more runs each side. Prefer headless and check the GPU is free first, since the viewer is often open.

WHAT I WOULD NOT DO

- Not split voxel-engine into core and render crates now. voxel-sim already uses only its CPU-side modules, and a split buys nothing for the scene work.
- Not adopt a foreign ECS or a reflection framework with its own derive macro.
- Not load plugins dynamically. Registration by name from main gives the scene file everything it needs.
- Not make rule-placed instances entities, and not store authored structures as edits.
- Not rewrite the present and pacing code, the streamer's interface or the renderer's inputs. The runtime wraps them; Effects, Environment and body lists stay what the renderers take.
- Not turn the headless tests into separate binaries or cargo tests yet. The flags and log lines are what the scripts and the working habits use.
- Not change cache key strings or move alpine's files in step 1. A changed key costs a rebuild of tens of seconds and leaves a multi-gigabyte file for the keep-two rule to drop.
- Not add new LV_* switches or cwd-relative paths in new code. Settings go in values that are passed, paths come from the scene file.
- Not design for more than one near world or for origin rebasing now, but not write f32 positions or indices into the file either.

## Open questions

- One world or two? I recommend an authoring World on the app thread and the simulation's own World on its thread, linked by persistent ids. The alternative (one World on the simulation thread, the editor working through jobs and snapshots) makes listing and editing asynchronous. Who owns a body's transform while playing, and is it copied back on stop?
- Are generated entities (alpine's emitters, clouds, tour stops) saved? I propose not: marked generated and re-made at open. If the user wants the alpine scene's entities to be editable in a file, they must be baked for one seed.
- Seed and flag precedence: does --seed override the scene file's seed, and what does that mean for hand-placed entities whose heights were chosen for another seed?
- How are material ids fixed: explicit in the table (as alpine's constants are today), or assigned by first use and stored? Is a table per scene or per project?
- Saved edits and the world cache: key the cache on the edit file (large rebuilds on every save) or build without edits and rebuild their boxes after load (a cost at open that grows with the edits)? I did not measure what Streamer::rebuild costs for thousands of boxes.
- Cache policy with several scenes: two files per kind for the whole process today. Per scene? A size budget? The user has asked for a small disk footprint.
- World extent: is one 65.5 km near box (with the 4,194 km far tree around it) the unit of a scene, with larger games made of several scenes? Or must the format anticipate origin rebasing, given the f32 camera?
- The scene file's format: RON is the precedent (physics.ron) and already a dependency. One file or a directory (description, entities, binary edits, assets)? Do rule layers and hand lists live in the same file?
- Is the simulation paused or absent in edit mode? If present, its rubble and liquids write the authoring edit layer; if absent, physics-dependent previews (a body resting on the ground) are not available.
- Should a pick pass through foliage and grass as Breaker::look does, or hit whatever is drawn? Probably a filter chosen by the tool; the default for an editor is the second.
- Does the editor's UI live in the engine's window, drawn by the future UI layer, or in a separate process talking to the runtime? The first needs the UI layer to carry text input, lists and docking; the second needs the scene's commands to be data from the start.
- Do the headless tests stay as flags of the voxel binary for good, or move to a test program over the runtime once it exists? The measurement scripts name ./target/release/voxel.
- Hierarchy (parent and child transforms) in the entity model now or later? Nothing today needs it, but characters with attachments and an editor's grouping will.
- Should the alpine-only checks (--probe, --lake-test's shore finder, --sheet-truth's level-ground finder) move to the content crate as its own tests, or stay as flags that fail on scenes without those services?
- Two things I could not measure under the read-only rules: what the per-body environment lookups in instances() cost per frame at a few hundred bodies, and whether a split content fingerprint can keep today's cache key byte for byte. Both should be checked before they are relied on.