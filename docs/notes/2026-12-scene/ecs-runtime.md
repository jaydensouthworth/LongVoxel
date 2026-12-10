# ecs-runtime

## Summary

All paths below are under /home/jayden/Documents/LongVoxel. Read-only audit of main at 46a5c85; nothing was built or run, so every cost statement is from reading the code, not from measurement.

THE ECS (crates/voxel-sim/src/ecs.rs, 416 lines, std only). An entity is {index: u32, generation: u32}. Each component kind is a sparse set (dense Vec<T>, a parallel Vec<Entity> of owners, a sparse Vec<u32> by entity index). The World is two HashMap<TypeId, RefCell<Box<..>>> (storages, resources) plus a deferred-closure queue. Any `Send + 'static` type is a component or resource with nothing to derive. Borrowing is checked at run time: read/write/resource return RefCell guards and a conflicting borrow panics.

What it can do: spawn/despawn with generation-checked handles, tuple bundles up to 8, one resource per type, deferred despawn, several kinds held at once. What it cannot do: there is no query or join API (systems walk one storage and `get(e)` the others), no parallel systems (World is Send but not Sync; parallelism is rayon inside a system over a borrowed storage), no change detection, no events, no hierarchy, no stable ids, no way to enumerate all entities or ask what components an entity has, no registry of component types by name, no reflection and no serialisation (serde is used only to Deserialize the physics data file). Ids that leave the world are the raw slot index, which is reused.

THE SCHEDULE (app.rs, 106 lines). Sim = World + startup systems + three ordered step sets (Control, Physics, After) + extract systems; systems are boxed FnMut(&mut World) closures run one after another, deferred work applied after each. Control and on_startup are used by nothing. Plugins have no identity (adding one twice doubles its systems).

THE THREADS (runner.rs, 156 lines). SimHandle::spawn moves the whole Sim into a thread named `simulation`; from then on only that thread touches the World. In: boxed FnOnce(&mut World) jobs over an unbounded mpsc, run before the next step, with no reply path. Out: after each step the SnapshotOut resource is cloned and swapped into an Arc<Mutex<Arc<Snapshot>>>; a frame locks only for the pointer clone and interpolates body poses between prev and cur by wall-clock alpha. The Snapshot is a fixed struct (bodies, gases, sheets, stats) that names physics, gas and sheet types, so the runner is not generic. Headless runs and all tests instead own the Sim on the calling thread, call sim.step() and read SnapshotOut directly.

WHAT IS AN ENTITY TODAY: rigid bodies (RigidBody, Pose, PrevPose, Velocity, Sleep, plus Rubble or Fallen), joints (Joint, holding two Entity handles), soft bodies (one fat SoftBody component each), gas puffs (GasVolume, a 48x40x48 grid each, at most 128). WHAT IS A RESOURCE HOLDING A GRID OR CACHE: WorldVoxels, Flow (voxel liquid), Sheeted (sheet water, its tiles, and its springs as a plain Vec), Settling, Census, Scratch, gas tables. Six plugins: Physics, Rubble, Flow, Sheet, Gas, Soft.

WHAT IS NOT AN ENTITY: the camera (an f32 struct in the viewer's App and in main.rs), the Environment (sun and air, from command-line flags), all Effects (particle kinds, zones, clouds, wind, emitters: built in code by alpine_effects), placed assets (Placement lists and Scatter rules inside the Composed source), the edit layer, the renderer's per-frame lists (body_list, gas_list, sheet_list in the viewer), springs, and the scene's verbs (viewer keys). Lights, triggers, mesh characters and audio do not exist. The simulation-to-renderer hand-over is written twice (SceneSim::frame for the viewer, inline in main.rs for headless) and the scene wiring six more times in main.rs test harnesses.

The shape that fits what is there: keep the engine's own ECS, move it to a leaf crate, and use it for two worlds that never share memory: a scene world on the main thread (camera, sun, emitters, placed assets, springs, triggers: what a scene file holds) and the simulation world on its thread (bodies, joints, puffs: derived, short-lived), linked by stable ids, commands in and snapshots out. Millions of trees, water columns, gas cells and particles stay data behind one entity that is their source.

## Items

### Entity
- kind: ecs-core
- where: /home/jayden/Documents/LongVoxel/crates/voxel-sim/src/ecs.rs:29-33
- detail: {index: u32, generation: u32}, Copy/Eq/Hash. A slot is reused after despawn (free list is LIFO: ecs.rs:205, 231) and the generation is bumped (ecs.rs:230), so a stale handle names nothing (Storage::slot compares the whole Entity: ecs.rs:61-64). There is no world id in it: a handle from one World addresses a different entity in another World without any error.
- for a scene: Never write an Entity to a file or pass it between worlds. A scene needs its own stable id (u64) as a component plus an id->Entity map; Entity stays a process-local handle.

### Storage<T> (sparse set)
- kind: ecs-core
- where: /home/jayden/Documents/LongVoxel/crates/voxel-sim/src/ecs.rs:38-119
- detail: dense Vec<T>, owners Vec<Entity> (8 bytes each), sparse Vec<u32> grown to the highest entity index that ever held one (ecs.rs:86-89). Walking one kind is two parallel array walks (iter/iter_mut: ecs.rs:112-118). Looking up another kind for the same entity is one sparse read, one owners compare, one data read. remove is swap_remove (ecs.rs:96-105), so order within a storage depends on history. No slice accessor, no par_iter.
- for a scene: Fine for thousands to low hundreds of thousands of entities. Order is not stable across save/load, so anything order-sensitive (physics contact order) will differ after a load. Each storage's sparse array is 4 bytes times the highest index it has seen: keep short-lived simulation entities out of a world that holds very many scene entities.

### World
- kind: ecs-core
- where: /home/jayden/Documents/LongVoxel/crates/voxel-sim/src/ecs.rs:169-343
- detail: generations/alive/free vectors, storages: HashMap<TypeId, RefCell<Box<dyn AnyStorage>>>, resources: HashMap<TypeId, RefCell<Box<dyn Any + Send>>>, deferred: RefCell<Vec<boxed FnOnce>> (ecs.rs:170-178). Both maps use the std hasher. Because of the RefCells the World is Send and not Sync. No globals: any number of Worlds can exist. No clear/reset, no remove_resource.
- for a scene: A second World on the main thread costs nothing to create. Loading a scene means building a new World (and a new Sim and thread), not resetting one.

### Component and resource bound: Send + 'static, nothing derived
- kind: ecs-core
- where: /home/jayden/Documents/LongVoxel/crates/voxel-sim/src/ecs.rs:19-20, 127, 246, 291
- detail: Allows: zero ceremony; large owned things as one component (GasVolume holds several 92,160-cell Vecs: gas.rs:167-193; SoftBody holds points, links, pieces: soft.rs:85-97); Arc-shared data (RigidBody.shape: physics.rs:115); non-Sync resources (Sheeted.rx is an mpsc::Receiver: sheet.rs:2303). Costs: nothing generic can be done with a component: it cannot be cloned, compared, named, listed, serialised or shared across threads by the ECS, so everything that leaves the simulation thread is hand-copied by a per-plugin extract system (physics.rs:1342-1370, soft.rs:418-440, gas.rs:996-1084, sheet.rs:3170-3175). A kind must be registered before its first read or `read` panics (ecs.rs:236-243, 260-264), which is why plugins call register (physics.rs:220-225).
- for a scene: Keep the bound; add an opt-in registration for the kinds a scene saves (name, serialise, deserialise, has, remove). Unregistered kinds stay run-time only (Scratch, PrevPose, caches).

### Bundle
- kind: ecs-core
- where: /home/jayden/Documents/LongVoxel/crates/voxel-sim/src/ecs.rs:141-165; /home/jayden/Documents/LongVoxel/crates/voxel-sim/src/physics.rs:169-181
- detail: Tuples of 1..8 components, or a type implementing give(). spawn inserts component by component; each World::insert is an is_alive check, a HashMap entry (register) and a HashMap get_mut with a downcast (ecs.rs:246-253). BodyBundle is the one named bundle.
- for a scene: A scene loader spawns by a list of (component name, value) pairs through the registry, not by bundle types.

### spawn / despawn / deferred
- kind: ecs-core
- where: /home/jayden/Documents/LongVoxel/crates/voxel-sim/src/ecs.rs:204-234, 318-342; /home/jayden/Documents/LongVoxel/crates/voxel-sim/src/app.rs:90-95
- detail: spawn and despawn need &mut World; despawn walks every storage and calls drop_entity on each (ecs.rs:226-228), so it costs one sparse lookup per component kind in the world. Inside a system (guards held) changes are put off with later()/despawn_later() and applied by Sim after each system (app.rs:93). Jobs from the app get &mut World directly; anything a job defers is applied only after the first system of the next step, and never while paused (runner.rs:110-114). spawn cannot be reserved from another thread: whoever sends a job cannot learn the Entity it creates.
- for a scene: An editor that asks the simulation to create something must name it first (a stable id minted on the calling thread) or have a reply path; today it has neither (SceneSim::throw returns only the kind's name: scene_sim.rs:1448-1462).

### Resources
- kind: ecs-core
- where: /home/jayden/Documents/LongVoxel/crates/voxel-sim/src/ecs.rs:291-316
- detail: One value per type; insert_resource replaces (used as a setter: GasEye on every metre the eye moves, scene_sim.rs:1380-1384; GasSun/GasWind, scene_sim.rs:138-141). resource() panics if absent, so optional subsystems are probed with has_resource (fluid.rs:539, sheet.rs:3183, gas.rs:1098, rubble.rs:702, physics.rs:1350).
- for a scene: Scene-level singletons (sun, wind, physics settings) are resources today and are set by hand; a scene needs them either as singleton entities or as named, serialisable resources.

### Queries
- kind: ecs-limit
- where: /home/jayden/Documents/LongVoxel/crates/voxel-sim/src/physics.rs:881-914, 1169-1197; /home/jayden/Documents/LongVoxel/crates/voxel-sim/src/rubble.rs:497-529
- detail: There is no query or join. A system takes guards for each kind (world.read::<A>(), world.write::<B>()), iterates one and calls get(e)/get_mut(e) on the others, skipping entities that lack one (`let (Some(..), Some(..)) = .. else continue`). Per-entity World::get/get_mut (ecs.rs:281-289) is a TypeId hash lookup plus a RefCell borrow of the whole storage each call; it is used in loops over a handful of entities (rubble.rs:430-473), not over all.
- for a scene: Enough as it is for the simulation. An editor listing needs enumeration (missing, see `No enumeration`), not a query language.

### Parallelism
- kind: ecs-limit
- where: /home/jayden/Documents/LongVoxel/crates/voxel-sim/src/gas.rs:747-759; /home/jayden/Documents/LongVoxel/crates/voxel-sim/src/physics.rs:1026-1069; /home/jayden/Documents/LongVoxel/crates/voxel-sim/src/app.rs:41, 90-95
- detail: Systems run strictly one after another on one thread. Parallel work happens inside a system with rayon: gas collects Vec<(Entity, &mut GasVolume)> from iter_mut and par_iter_mut's it with a shared &WorldVoxels; physics copies bodies into Scratch.bodies: Vec<Solid> and finds contacts with par_iter, taken back in a fixed order so results do not depend on threads; sheets step tiles with rayon. Worker threads beside that: one std::thread per fallen tree being written back (rubble.rs:583-586), a small rayon pool for tile ground (sheet.rs:2301, 2484, 2524), one std::thread per dig (scene_sim.rs:534).
- for a scene: No scheduler work is needed for a scene. Do not design on the assumption that systems can run concurrently or that a World can be read from two threads.

### Change detection
- kind: ecs-limit
- where: /home/jayden/Documents/LongVoxel/crates/voxel-sim/src/gas.rs:673-700, 1020-1034; /home/jayden/Documents/LongVoxel/crates/voxel-sim/src/sheet.rs:2374-2411, 2925
- detail: None in the ECS. Each subsystem rolls its own: GasVolume.version and a hash key over all puffs' versions and the eye's grid corner decide whether the shown grids are rebuilt (gas.rs:1020-1034); SheetShot.version rises only when what is drawn changes, and Sheeted::show returns false when nothing did so the list is not re-cloned (sheet.rs:3170-3175); the renderer keys uploads by version (GasPuff.version, SheetTile.version).
- for a scene: Scene entities change only when an editor or game code changes them: route those changes through commands that also do the notifying, and keep the version-per-item pattern for what the renderer uploads. General tick-based change detection is not needed for the first deliverable.

### Events
- kind: ecs-limit
- where: /home/jayden/Documents/LongVoxel/crates/voxel-sim/src/rubble.rs:61-63, 491, 707; /home/jayden/Documents/LongVoxel/crates/voxel-sim/src/fluid.rs:44-46, 524-525; /home/jayden/Documents/LongVoxel/crates/voxel-sim/src/sheet.rs:3182-3186
- detail: None. Cross-system signalling is direct calls (physics::world_changed, sheet::disturbed, fluid::disturbed, gas::world_changed, soft::wake_near: all listed in Change::apply, scene_sim.rs:265-279) and a shared Arc<Mutex<Vec<(lo, hi)>>> of changed boxes that the render thread drains (scene_sim.rs:1416-1418; viewer.rs:991-1000).
- for a scene: Triggers and collision events (wanted: TODO.md, `The rest of a physics system`) need an event list that crosses the thread with the snapshot. Not needed to save and load a scene.

### Hierarchy and entity references
- kind: ecs-limit
- where: /home/jayden/Documents/LongVoxel/crates/voxel-sim/src/joints.rs:43-48; /home/jayden/Documents/LongVoxel/crates/voxel-sim/src/physics.rs:918-938; /home/jayden/Documents/LongVoxel/crates/voxel-sim/src/soft.rs:52-58, 418-440
- detail: No Parent/Children. The only entity-to-entity references are Joint.a: Entity and Joint.b: Option<Entity>; a joint whose body is gone is despawned at the next step. A soft body's pieces are not entities: they are rows inside the SoftBody component and are published as bodies with a packed id.
- for a scene: A saved Joint must name its bodies by stable id and be re-linked on load. Whether scene entities need parenting (a lantern = model + light + emitter; a prefab instance as a group) is a design decision; nothing in the ECS supports it yet.

### Ids that leave the world are the slot index
- kind: hazard
- where: /home/jayden/Documents/LongVoxel/crates/voxel-sim/src/physics.rs:899, 1359, 504, 553, 946, 1330; /home/jayden/Documents/LongVoxel/crates/voxel-sim/src/soft.rs:427; /home/jayden/Documents/LongVoxel/crates/voxel-app/src/scene_sim.rs:1297
- detail: BodyPose.id = e.index with the comment `The same from step to step for the same body` (runner.rs:19-20), but an index is reused by the next spawn. The renderer's per-body light cache slot is id % MAX_BODIES (4096: bodies.rs:23, 59-61). Contact warm-start keys keep only 12 bits of the other body's id and use 0xFFF to mean the world. Soft pieces are 0x2000_0000 | (e.index << 11) | piece, which assumes fewer than 2^18 entity indices and 2048 pieces. All of this holds only while the simulation world's indices stay small.
- for a scene: Do not put many thousands of other entities into the same World as bodies without first replacing these: a render slot allocated from a free list, a full Entity (index and generation) plus the stable id in what is published.

### No enumeration, no erased access
- kind: ecs-limit
- where: /home/jayden/Documents/LongVoxel/crates/voxel-sim/src/ecs.rs:121-139, 175, 189-201
- detail: World has len() and is_alive() but no iterator over living entities; an entity with no components cannot be found at all. AnyStorage is private and has only drop_entity, as_any, as_any_mut: there is no way to ask which kinds exist, which an entity has, or to touch a component without knowing its Rust type. type_name is used only in panic messages (ecs.rs:180-182).
- for a scene: An editor's outliner and inspector need: World::entities(), a list of registered kinds by name, has/get-as-value/set-from-value/remove per kind per entity. All additive.

### No names, registry, reflection or serialisation
- kind: ecs-limit
- where: /home/jayden/Documents/LongVoxel/crates/voxel-sim/Cargo.toml:13-14; /home/jayden/Documents/LongVoxel/crates/voxel-sim/src/data.rs:10, 19-21; /home/jayden/Documents/LongVoxel/crates/voxel-sim/src/gas.rs:69-70; /home/jayden/Documents/LongVoxel/crates/voxel-sim/src/voxels.rs:18
- detail: serde (derive) and ron 0.12 are dependencies of voxel-sim only, and only Deserialize is derived, on the data-file types (PhysicsDefs, MatterDef, BodyDef, ShapeDef, SoftDef, LiquidDefs, GasKind, Phase). No component derives Serialize; no type anywhere is written to disk except the world cache (cache.rs:143). Components derive Clone/Copy/Debug at most.
- for a scene: The scene format needs Serialize + Deserialize on the scene's own component types and a name->functions table. serde derive plus registration closures is enough; no reflection system or proc-macro crate is required.

### Storage::insert with a dead entity corrupts a storage
- kind: hazard
- where: /home/jayden/Documents/LongVoxel/crates/voxel-sim/src/ecs.rs:82-94
- detail: Storage::insert is public and does not check liveness. Given a stale Entity whose index is now another entity's, it overwrites sparse[index]; the living entity's component stays in dense/owners (still iterated) but get(living) returns None and despawn(living) no longer removes it. World::insert guards with is_alive (ecs.rs:247) and no current code calls Storage::insert through a write guard, so this is latent.
- for a scene: Close it before more code (an editor, a loader) holds handles for long: make the storage-level insert crate-private or generation-checked.

### Run-time borrow rules
- kind: hazard
- where: /home/jayden/Documents/LongVoxel/crates/voxel-sim/src/ecs.rs:266-289, 408-415; /home/jayden/Documents/LongVoxel/crates/voxel-sim/src/rubble.rs:552-559
- detail: read/write panic with the kind's name on conflict (`X is being written`, `X is already held`). get/get_mut borrow the whole storage and use plain borrow()/borrow_mut(), so their conflict panics do not name the kind. Code has to order its guards by hand (rubble drops its Fallen guard before calling wake: rubble.rs:558).
- for a scene: Editor and loader code written against this API will find its mistakes only when the path runs. Keep such code in small systems with tests; name the kind in the get/get_mut panics.

### Sim (the schedule)
- kind: schedule
- where: /home/jayden/Documents/LongVoxel/crates/voxel-sim/src/app.rs:43-105
- detail: World plus startup systems, three step sets run in order (Control, Physics, After), then Time.step += 1, then extract systems (app.rs:96-104). A system is Box<dyn FnMut(&mut World) + Send> (app.rs:41): no name, no declared access, no run condition, cannot be removed or disabled, not timed by the schedule (each subsystem times itself: PhysStats.step_ms, GasStats.step_ms, SheetStats.step_ms). Within a set, order is the order added. Extract is only reachable through step(): there is no way to re-publish without stepping.
- for a scene: This is a fixed-step schedule only. There is no frame-rate schedule: everything per frame (camera, tour, input, emitters following the camera) is imperative code in viewer.rs. A scene world on the main thread needs at least a `once per frame` place to run.

### StepSet
- kind: schedule
- where: /home/jayden/Documents/LongVoxel/crates/voxel-sim/src/app.rs:7-15
- detail: Control = `decide what is wanted: input, AI, spawning`, Physics, After. Physics holds only physics::step (physics.rs:226). After holds rubble settle, flow, sheets, soft, gas (rubble.rs:400, fluid.rs:494, sheet.rs:3160, soft.rs:400, gas.rs:724). Nothing uses Control or on_startup anywhere in the workspace.
- for a scene: Control is the intended home for systems that turn scene entities (a spring, a gas emitter, a spawner, a trigger) into calls on the resources below.

### Time
- kind: resource
- where: /home/jayden/Documents/LongVoxel/crates/voxel-sim/src/app.rs:17-31, 53-57
- detail: {dt, step}; dt is fixed at Sim::new(hz) and read once by the thread (runner.rs:107). tick_hz comes from the data file, clamped 10..480 (data.rs:252). No wall clock, no time scale, no frame time.
- for a scene: Editor play/pause/step and slow motion need controls that do not exist (see `Pause`).

### Plugin
- kind: schedule
- where: /home/jayden/Documents/LongVoxel/crates/voxel-sim/src/app.rs:33-37, 59-62; /home/jayden/Documents/LongVoxel/crates/voxel-sim/src/sheet.rs:3153-3159
- detail: trait Plugin { fn build(self, sim: &mut Sim) }: inserts resources, registers kinds, adds systems. No identity or dedup: SheetPlugin was once added twice and stepped twice a step (docs/notes/2026-12-physics/sim-review.txt:176), now guarded by has_resource. Order matters silently: PhysicsPlugin must come first because it inserts SnapshotOut and its extract clears snap.bodies before SoftPlugin's extract appends (physics.rs:218, 1355; soft.rs:423-438; order set in data.rs:255-261).
- for a scene: A scene that says which subsystems it uses (physics, water, gas) maps onto plugins; the ordering dependency must be kept or made explicit.

### SimHandle and the simulation thread
- kind: threading
- where: /home/jayden/Documents/LongVoxel/crates/voxel-sim/src/runner.rs:87-156
- detail: spawn(sim) moves the Sim into a thread named `simulation`, inserts the RealTime marker (runner.rs:103) and loops: run all queued jobs, step unless paused, clone SnapshotOut and publish, sleep until the next due time; more than 4 steps late and simulated time slips rather than catching up (runner.rs:119-127). Drop sets a stop flag and joins. The thread panics on its first step if no SnapshotOut resource exists, i.e. without PhysicsPlugin (runner.rs:115; physics.rs:218).
- for a scene: The one owner of the simulation world. Everything an editor does to simulated things goes in as a job and comes back in a snapshot one step later.

### Jobs (commands in)
- kind: threading
- where: /home/jayden/Documents/LongVoxel/crates/voxel-sim/src/runner.rs:85, 110-112, 134-137; /home/jayden/Documents/LongVoxel/crates/voxel-app/src/scene_sim.rs:1383-1497
- detail: type Job = Box<dyn FnOnce(&mut World) + Send>, unbounded std mpsc, drained with try_iter at the top of each loop turn (also while paused). No return value, no ordering against a particular step, no back-pressure. Every SceneSim verb is one: set eye, let_out, spring, puff, set_sky, change (a dig's result), throw, heap, cloth, lump, bridge, clear.
- for a scene: These closures are the de facto command set of the scene. For an editor (undo, save, list) they need to become data: commands that name entities by stable id, plus a reply or acknowledgement path.

### Snapshot and SnapshotOut (state out)
- kind: threading
- where: /home/jayden/Documents/LongVoxel/crates/voxel-sim/src/runner.rs:17-34, 49-61, 81-83, 115-117, 139-142
- detail: Snapshot {step, dt, at: Option<Instant>, bodies: Vec<BodyPose>, gases: Vec<GasShot>, sheets: Vec<SheetShot>, stats: PhysStats}. Extract systems fill the SnapshotOut resource; the thread clones it whole every step (bodies by value, gas and sheet payloads behind Arc), stamps `at` with when the step was due and swaps an Arc under a Mutex. A frame calls snapshot(): lock, clone the Arc, unlock. runner.rs imports physics::{PhysStats, Pose}, gas::GasShot, sheet::SheetShot: the published shape is hard-wired to today's three renderer lists.
- for a scene: Lights, emitters, mesh characters, triggers and events would each need a field here. Either make the runner generic over what it publishes or give the snapshot per-kind lists that plugins add; keep the Arc swap. Add the stable id and full Entity to what is published so a body can be selected.

### Interpolation
- kind: threading
- where: /home/jayden/Documents/LongVoxel/crates/voxel-sim/src/runner.rs:36-47, 63-70; /home/jayden/Documents/LongVoxel/crates/voxel-app/src/scene_sim.rs:1375-1376, 1286
- detail: alpha = (now - at) / dt clamped to 0..1; BodyPose::at lerps position (f64) and slerps rotation between prev and cur, or returns cur when asleep. So the picture is one step behind what is computed and smooth at any frame rate. Only body poses are interpolated; gas grids and sheet tiles are shown as of the last step. Headless passes alpha = 1.0 (main.rs:3096).
- for a scene: Any simulated transform that must look smooth at 250 fps (a character, a moving platform, a carried light) has to be published as a prev/cur pair like BodyPose.

### RealTime marker
- kind: resource
- where: /home/jayden/Documents/LongVoxel/crates/voxel-sim/src/runner.rs:73-79, 103; /home/jayden/Documents/LongVoxel/crates/voxel-sim/src/sheet.rs:2292-2300, 3162-3164; /home/jayden/Documents/LongVoxel/crates/voxel-app/src/main.rs:860
- detail: Present when stepped by the clock on the thread: then nothing may keep a step waiting (tile ground is taken when it has come). Absent when stepped by hand: then sheets wait for ground exactly arm_after steps after asking so a run is the same every time.
- for a scene: The existing switch between `deterministic, stepped by hand` and `real time`. Tests rely on the first; a loader must not break it.

### Pause
- kind: threading
- where: /home/jayden/Documents/LongVoxel/crates/voxel-sim/src/runner.rs:91, 113-118, 144-146
- detail: set_paused exists and nothing calls it. While paused jobs still run but nothing is stepped or published, so a change made by a job is not visible until unpaused.
- for a scene: An editor's edit mode is a paused simulation whose entities are being moved: it needs publish-without-step, and single-step.

### PhysicsDefs and assets/physics.ron
- kind: data
- where: /home/jayden/Documents/LongVoxel/crates/voxel-sim/src/data.rs:16-33, 159-171; /home/jayden/Documents/LongVoxel/assets/physics.ron:1-93; /home/jayden/Documents/LongVoxel/crates/voxel-app/src/scene_sim.rs:39-49
- detail: One RON file: tick_hz, substeps, gravity, materials by name (phase, density, friction, restitution), bodies by name (Box or Ball of a material), liquids, soft kinds, gases and gas_steps_hz. deny_unknown_fields; a missing file falls back to the copy compiled in, a wrong one is an error. Read from the working directory (`assets/physics.ron`), and read twice (scene_sim::build and Breaker::new: scene_sim.rs:45, 461).
- for a scene: This is the only data-driven definition file and the model for the rest: kinds by name in a file, instances elsewhere. A scene file would reference it (or embed it) and refer to kinds by these names.

### BodyLibrary
- kind: resource
- where: /home/jayden/Documents/LongVoxel/crates/voxel-sim/src/data.rs:140-157, 211-243
- detail: by_name: HashMap<String, u32>, models: Vec<Arc<VoxelShape>>, soft kinds. Built from a BTreeMap, so model numbers are alphabetical positions and shift when a kind is added. It is a resource in the sim world and also cloned to the app (scene_sim.rs:47, 1363) because the renderer draws from the same model numbers.
- for a scene: Save a body's kind by name, never by RigidBody.model. The same holds for every index-typed reference: GasVolume.kind (gas.rs:168), Fallen.prefab (rubble.rs:73), Emitter.effect (effects.rs:341), Placement.model (place.rs:33), material ids.

### PhysicsDefs::into_sim
- kind: data
- where: /home/jayden/Documents/LongVoxel/crates/voxel-sim/src/data.rs:245-263; /home/jayden/Documents/LongVoxel/crates/voxel-app/src/scene_sim.rs:353-378
- detail: Builds a Sim: Time, BodyLibrary, LiquidDefs, PhysicsPlugin (with WorldVoxels over the scene's source), SoftPlugin, GasPlugin. scene_sim::settling then adds what needs the edit layer: RubblePlugin, FlowPlugin (unless LV_NO_FLOW), SheetPlugin with a default SheetConfig, and points WorldVoxels.edits at the layer.
- for a scene: The two-step construction (defs -> sim, then edit-layer plugins) is the simulation half of `load a scene`. SheetConfig and the rubble settings (after_s 1.0, most 8: scene_sim.rs:363-364) are in code, not in the file.

### Rigid bodies
- kind: components-on-entities
- where: /home/jayden/Documents/LongVoxel/crates/voxel-sim/src/physics.rs:111-166, 206-229, 824-839, 841-1207, 1342-1370
- detail: Components: RigidBody {shape: Arc<VoxelShape>, model: u32, cut: Cut}, Pose {pos: DVec3, rot: Quat}, PrevPose, Velocity, Sleep {still_s, asleep, wet}. Each step copies every body into Scratch.bodies (a resource) with four lookups per body, solves there, and writes back (physics.rs:881-914, 1169-1197). Resources: PhysicsConfig, Matters, WorldVoxels, PhysStats, SnapshotOut, Scratch. Bodies below floor_y or non-finite are despawned (physics.rs:1174-1176). Capped at 2,400 only for what a blast adds (scene_sim.rs:25, 313-317); throw and heap are not capped.
- for a scene: A placed body is: kind name (or, for broken-off pieces, the voxel grid itself, at most 8x8x8: bodies.rs:28; or prefab + Cut for a felled tree), Pose, optionally Velocity and asleep. PrevPose, Sleep.still_s and Scratch are run-time only. Pose is the natural Transform for simulated things and is already f64.

### Joints
- kind: components-on-entities
- where: /home/jayden/Documents/LongVoxel/crates/voxel-sim/src/joints.rs:24-76; /home/jayden/Documents/LongVoxel/crates/voxel-sim/src/physics.rs:225, 918-938, 1116-1135; /home/jayden/Documents/LongVoxel/crates/voxel-app/src/scene_sim.rs:1197-1255
- detail: A joint is its own entity carrying Joint {kind (Ball, Hinge, Fixed, Rope, Rod, Spring), a, b, anchors, axes, rest, breaks_at, collide, limits, motor, and solver memory lim/mot/lin/ang}. No plugin of its own: registered and solved by physics. Broken or orphaned joints are despawned.
- for a scene: Serialise without the solver memory and with a/b as stable ids. lay_bridge shows a composite (60 planks, about 122 joints) that an editor would want as one selectable thing: there is no grouping.

### Rubble and felled trees
- kind: components-on-entities
- where: /home/jayden/Documents/LongVoxel/crates/voxel-sim/src/rubble.rs:45-92, 139-161, 392-402, 408-709; /home/jayden/Documents/LongVoxel/crates/voxel-app/src/scene_sim.rs:334-345
- detail: Marker components on bodies: Rubble {asleep_s} (a piece that becomes world again) and Fallen {prefab, still_s, age_s, stage, ..} (a prefab come down whole, written back on a thread of its own). Resources: Settling {edits: Arc<Edited>, after_s, most, changed, writing} and Census (counters for tests). settle writes voxels into the shared edit layer under its write lock (rubble.rs:480-486, 685-691) and despawns the entity.
- for a scene: These are transient: a save taken mid-collapse either stores them as bodies with the marker or waits for them to settle. What they leave behind is edit-layer content, which has no save path at all.

### Soft bodies
- kind: components-on-entities
- where: /home/jayden/Documents/LongVoxel/crates/voxel-sim/src/soft.rs:30-97, 395-452
- detail: One entity with one SoftBody component holding all points, links and pieces, its model and kind; stepped in After with twice the bodies' sub-steps; each piece is published as a BodyPose with a packed id and wet = true. Built by SoftBody::cloth / lump from a kind in the data file (soft.rs:138-242, 370-391).
- for a scene: Save as: kind name + construction parameters (corner, directions, counts, which edge is held), or the point positions for a mid-simulation save. Private fields (links, pieces) are rebuilt from the constructor.

### Gas puffs
- kind: components-on-entities
- where: /home/jayden/Documents/LongVoxel/crates/voxel-sim/src/gas.rs:37-50, 112-163, 166-193, 672-727, 729-783, 996-1084, 1097-1150
- detail: A puff is an entity with one GasVolume (kind index, origin, cell size, and grids of 48x40x48 cells: rho, heat, open, moved, about 1.6 MB by the field list). At most 128; a new one past that replaces the thinnest; one thinner than 0.05 is despawned. Resources: GasKinds (from data), GasWind, GasSun, GasEye (set by the app), Shown, GasStats, Every. What is published is not the puffs but up to 8 grids about the eye that puffs of a kind are gathered into (GasShot). Gas is let out by a function call, gas::emit(world, kind, at, cubic_m, radius_m, heat); there is no emitter that persists.
- for a scene: A puff is simulation state, not a scene object. The scene object is a gas emitter (kind name, place, rate, radius, heat) that a Control system turns into emit calls: it does not exist. GasSun/GasWind/GasEye should follow from the scene's sun, wind and active camera rather than be pushed by hand.

### Voxel liquid (Flow)
- kind: resource-holding-a-grid
- where: /home/jayden/Documents/LongVoxel/crates/voxel-sim/src/fluid.rs:40-76, 489-530
- detail: One resource: the shared edit layer, a HashSet of awake cells, what has run out of the world's own bodies (fed), heads per column, floods filling craters. Liquid itself is voxels in the edit layer. No entities. Optional (LV_NO_FLOW: scene_sim.rs:371-374).
- for a scene: Not entities and must not be. Its state is partly the edit layer (saved with it, when that exists) and partly these maps (awake cells can be recomputed by disturbing a box).

### Sheet water (Sheeted) and springs
- kind: resource-holding-a-grid
- where: /home/jayden/Documents/LongVoxel/crates/voxel-sim/src/sheet.rs:2282-2343, 2374-2411, 2625-2634, 3151-3186; /home/jayden/Documents/LongVoxel/crates/voxel-app/src/scene_sim.rs:179-184
- detail: One resource: Sheets (tiles of 64x64 columns, millions of columns), the queue of ground requests answered by a private thread pool over an mpsc Receiver, disturbed boxes, and `pub springs: Vec<([f64; 3], f32, f32)>` (place, m3/s, backlog) and pours. A spring is added by Sheeted::spring and can only be removed by clearing the whole Vec (main.rs:1913). Published as SheetShot tiles (Arc payloads, versioned).
- for a scene: Water columns are not entities. A spring is the clearest missing entity: Transform + Spring {m3_s}, mirrored into Sheeted.springs by a system that can also remove one. A lake that has been taken or moved is state with no save path.

### WorldVoxels
- kind: resource-holding-a-cache
- where: /home/jayden/Documents/LongVoxel/crates/voxel-sim/src/voxels.rs:46-62, 183, 478, 509
- detail: The scene's VoxelSource as physics sees it: 16-cubed chunks asked on demand and kept up to 131,072 (capacity 1 << 17), forgotten per box when the world changes. Holds Arc<dyn VoxelSource + Send + Sync>, optionally the edit layer, and the phase of each of 256 materials.
- for a scene: A pure cache: never saved. It is how the simulation is tied to the scene's source, so a loaded scene must hand the same source (through the same edit layer) to both the streamer and the Sim.

### Fracture
- kind: not-in-the-ecs
- where: /home/jayden/Documents/LongVoxel/crates/voxel-sim/src/fracture.rs; /home/jayden/Documents/LongVoxel/crates/voxel-app/src/scene_sim.rs:606-620, 806, 1068
- detail: Pure functions over a VoxelSource (what came loose, which prefab a loose thing stood as). Called from the app's DigJob on its own thread, not from any system.
- for a scene: The dig path (Breaker, DigJob, Change) lives in the app crate and is test-scene wiring, yet any scene with destructible ground needs it: it has to move below the app.

### Camera
- kind: held-by-the-app-not-an-entity
- where: /home/jayden/Documents/LongVoxel/crates/voxel-engine/src/types.rs:132-149; /home/jayden/Documents/LongVoxel/crates/voxel-app/src/viewer.rs:184-189, 233-235, 261, 665-697, 893-918
- detail: Camera {pos: Vec3 (f32 metres), yaw, pitch, fov_y}: Copy. The viewer's App owns one, moved by keys, the tour or the benchmark flight, and copies it into FrameSetup every frame; headless code builds them from flags. The near world is 65,536 m across at the default depth of 10 (main.rs:168, 2251-2252), where an f32 metre has steps of about 4 mm. The simulation is told the eye only as GasEye, when it has moved a metre (scene_sim.rs:1380-1384).
- for a scene: A camera entity = Transform + Camera {fov_y} + `active`. It must live on the main thread and be read every frame without any wait. Entity transforms should be f64 like Pose; the renderer's f32 camera is a limit to note, not to copy.

### Environment (sun and air)
- kind: held-by-the-app-not-an-entity
- where: /home/jayden/Documents/LongVoxel/crates/voxel-engine/src/atmosphere.rs:14-48; /home/jayden/Documents/LongVoxel/crates/voxel-app/src/main.rs:2600-2604; /home/jayden/Documents/LongVoxel/crates/voxel-engine/src/renderer.rs:930-932
- detail: Environment {sun_dir, sun_radius, sun_intensity, haze, haze_height, exposure}: Copy, built from --sun-az/--sun-el/--haze/--exposure, set with a plain field write (set_environment). The sun direction is separately pushed to the simulation once (set_sky: main.rs:2695, 2831). Clouds are baked for the sun as it stood when set_effects ran (renderer.rs:962-970).
- for a scene: A singleton entity or named resource in the scene file. Changing it is cheap for the sky, but clouds need set_effects again, which waits for the GPU to go idle (renderer.rs:981-984).

### Effects (particle kinds, zones, clouds, wind, emitters)
- kind: held-by-the-app-not-an-entity
- where: /home/jayden/Documents/LongVoxel/crates/voxel-engine/src/effects.rs:11, 67, 83, 101, 106, 184, 339-352, 380, 389, 393-408; /home/jayden/Documents/LongVoxel/crates/voxel-engine/src/alpine_effects.rs:19; /home/jayden/Documents/LongVoxel/crates/voxel-app/src/viewer.rs:56, 642, 974-983
- detail: One Effects struct built in code relative to the spawn point: particle_kinds and particle_zones (formula particles in cylinders), clouds (at most 2), wind (one) and wind_zones (at most 2), particle_effects (definitions, with names) and emitters {effect index, pos: [f64; 3], scale, follow_m, ride_m}. The viewer keeps it in ViewerConfig and hands &Effects to ParticleRenderer::prepare every frame, so emitter and zone positions are read live; clouds and wind are copied by set_effects. One-shot bursts go through particles.burst(effect, pos, scale). Limits in particles.rs:61, 69, 71 (16 draws, 32 effects, 64 entries).
- for a scene: Definitions (ParticleKind, ParticleEffect) are assets by name; instances (Emitter, ParticleZone, Cloud, WindZone) are entities with a Transform. The renderer's input can stay this struct: rebuild its instance Vecs from entities when they change.

### Body draw list, models and slots
- kind: held-by-the-app-not-an-entity
- where: /home/jayden/Documents/LongVoxel/crates/voxel-app/src/viewer.rs:94, 279, 985-987, 1041-1045; /home/jayden/Documents/LongVoxel/crates/voxel-app/src/scene_sim.rs:1258-1311, 1334-1346, 1420-1445; /home/jayden/Documents/LongVoxel/crates/voxel-engine/src/bodies.rs:22-28, 46-72
- detail: Each frame SceneSim::frame turns the snapshot into Vec<BodyInstance> (camera-relative f32 position, model number, rotation, slot, cut). Model numbers are a shared convention between threads: library models first, then up to 512 run-time slots handed out round-robin by the Breaker (scene_sim.rs:462, 572-573) and uploaded with set_dynamic on the render thread (viewer.rs:1020-1026), then PREFAB_BASE + prefab for world prefabs. The loop does an environment-variable lookup per body per frame (scene_sim.rs:1283) and skips bodies smaller than a pixel (scene_sim.rs:1289).
- for a scene: Stays a derived list. A scene format names models by asset, and something must own the mapping asset -> renderer model slot (today split between Breaker, SceneSim.models and BodyRenderer).

### Gas and sheet draw lists
- kind: held-by-the-app-not-an-entity
- where: /home/jayden/Documents/LongVoxel/crates/voxel-app/src/viewer.rs:284-285, 1046-1061; /home/jayden/Documents/LongVoxel/crates/voxel-app/src/scene_sim.rs:153-175, 186-204
- detail: Rebuilt every frame from the snapshot into new Vecs (GasPuff, SheetTile; payloads are Arc clones), then prepared by GasRenderer and SheetRenderer which upload only changed versions. The sheet material is hard-coded to the alpine scene's water (viewer.rs:1059; main.rs:2740).
- for a scene: Derived; never saved. The liquid's material must come from the scene, not from alpine::mat.

### SceneSim (the bridge)
- kind: held-by-the-app-not-an-entity
- where: /home/jayden/Documents/LongVoxel/crates/voxel-app/src/scene_sim.rs:1333-1500
- detail: Owns the SimHandle, a clone of the BodyLibrary, the list of all body models (RefCell), the Breaker, the shared changed-boxes list and the last eye sent. Its methods are the scene's verbs (see `Jobs`). Uses Cell/RefCell: main thread only.
- for a scene: This is the seed of the engine-side object that joins a scene to a simulation and a renderer; it is in the app crate and specific to the test scene's verbs.

### Breaker, DigJob, Change
- kind: held-by-the-app-not-an-entity
- where: /home/jayden/Documents/LongVoxel/crates/voxel-app/src/scene_sim.rs:51-77, 242-347, 380-396, 477-603, 605-620
- detail: A dig runs on its own thread (reads and writes the edit layer, finds what came loose), sends a result over mpsc to the main thread, which polls it each frame (viewer.rs:1003-1031), turns it into a Change, tells the streamer and renderer, and sends Change::apply to the simulation as a job. Edited::begin/told brackets the time during which the simulation must not settle anything there (edit.rs:787-803). look() is the only picking: a ray marched through the edit layer in half-voxel steps, returning a point (scene_sim.rs:480-501).
- for a scene: Three threads and two channels per edit. An editor's voxel brush is this path. Picking returns a place, not an identity: there is no way from a hit to `which placed asset` or `which body`.

### Edit layer (Edited)
- kind: shared-across-threads
- where: /home/jayden/Documents/LongVoxel/crates/voxel-engine/src/edit.rs:226-238, 759-829; /home/jayden/Documents/LongVoxel/crates/voxel-app/src/main.rs:2403-2407
- detail: Arc<Edited> = the scene's source + RwLock<EditLayer> (shapes kept as shapes, plus 16-cubed chunks of single voxels) + an `afoot` list under a Mutex. Read by the streamer's threads, the simulation, dig threads and the main thread's look(); written by dig threads, the simulation (rubble, flow) and the main thread (Breaker::fill: scene_sim.rs:585-588). Whoever writes must tell the streamer and the simulation which box changed. It has no save or load.
- for a scene: The hand-built and the destroyed parts of a world live here and only in memory. Not entities; a scene file (or a file beside it) must hold it. That is outside the ECS but inside `save a scene`.

### Placed assets (Composed, Placements)
- kind: held-by-content-not-an-entity
- where: /home/jayden/Documents/LongVoxel/crates/voxel-engine/src/place.rs:29-41, 54-83, 85-124, 896-947; /home/jayden/Documents/LongVoxel/crates/voxel-engine/src/alpine_place.rs:130-150; /home/jayden/Documents/LongVoxel/crates/voxel-app/src/main.rs:2396-2402
- detail: Placement {model: u32, origin: [i64; 3]}: whole voxels, no rotation. Placements is a trait: a list (PlacementList, hashed by 64-voxel cell) or a rule (Scatter: the forest). Composed takes Arc<dyn Placements> layers at construction and keeps thread-local caches keyed by layer id (place.rs:978-1033): nothing can change a placement afterwards. Prefabs have no names (trait Prefab: dims and sample_block only, source.rs:40-53).
- for a scene: A hand-placed asset is an entity (Transform + asset name) mirrored into a mutable list layer, with cache invalidation and a streamer rebuild of its old and new boxes. A Scatter rule is one entity (the rule and its parameters); its millions of placements are never entities.

### Viewer verbs, tour and benchmark flight
- kind: held-by-the-app-not-an-entity
- where: /home/jayden/Documents/LongVoxel/crates/voxel-app/src/viewer.rs:326-444, 699-761, 780-831, 843-876, 1638-1800; /home/jayden/Documents/LongVoxel/crates/voxel-engine/src/alpine_effects.rs:549, 565
- detail: Keys F/R/X dig, T/Y fill, G throw, H heap, J clear, K bridge, L cloth, O lump, M smoke, U spring, B sparks, V vista; LV_VIEW_ACTS replays keys by the clock. The tour is a Vec<TourStop> built in code; the benchmark flight needs a ground-height closure from the alpine source (ViewerConfig.ground: viewer.rs:64).
- for a scene: These are the test scene's gameplay, hard-wired to keys. In a scene they are commands; tour stops are entities or a track asset; `ground height` must come from the scene's source through an engine query, not a closure over AlpineSource.

### Scene wiring in main.rs
- kind: held-by-the-app-not-an-entity
- where: /home/jayden/Documents/LongVoxel/crates/voxel-app/src/main.rs:2249-2250, 2294-2301, 2396-2407, 2600-2614, 2682-2736, 2827-2836, 3069-3104; and the harnesses at 560-566, 852-854, 1001-1003, 1270-1272, 1901-1902
- detail: main() builds the alpine source, materials, effects, tour, composed source, edit layer, environment and wind, then either the viewer (SceneSim::start) or a headless loop that owns the Sim, steps it once a frame and repeats the snapshot-to-renderer hand-over inline. Five test harnesses (spring_test, lake_test, hang_test, blast_test, sheet_truth) each repeat build + settling + Breaker::new.
- for a scene: `The alpine scene as an engine scene` means one function that turns a scene description into (source, edit layer, materials, Sim, effects, environment, camera) and is called from the viewer, the headless path and every harness.

## Constraints

- The render thread never waits for a step, and must stay that way: its only contact with the simulation is one Mutex lock around an Arc clone per frame and an mpsc send per command (/home/jayden/Documents/LongVoxel/crates/voxel-sim/src/runner.rs:115-117, 134-142). A frame is 1.8 to 3.3 ms of GPU work and a 0.2 ms idle gap is already something the viewer tunes (/home/jayden/Documents/LongVoxel/crates/voxel-app/src/viewer.rs:78-83, 1336-1392): per-frame CPU work for entities must be tens of microseconds, proportional to what changed or is in view, with no lock that a step can hold.
- Only the simulation thread touches the simulation World once SimHandle::spawn has run; the World is Send and not Sync because every storage and resource sits in a RefCell (/home/jayden/Documents/LongVoxel/crates/voxel-sim/src/ecs.rs:175-177; /home/jayden/Documents/LongVoxel/crates/voxel-sim/src/runner.rs:97-131). Components need not be Sync and at least one resource is not (Sheeted.rx: /home/jayden/Documents/LongVoxel/crates/voxel-sim/src/sheet.rs:2303). A design that shares one World between threads would have to change the bound and that resource.
- Tests and headless runs own the Sim on the calling thread, step it by hand and read SnapshotOut directly; such runs must stay the same every time (/home/jayden/Documents/LongVoxel/crates/voxel-sim/src/sheet.rs:2292-2300; /home/jayden/Documents/LongVoxel/crates/voxel-app/src/main.rs:3076-3103; /home/jayden/Documents/LongVoxel/crates/voxel-sim/src/tests.rs:94-106). Any entity model has to work with no thread at all.
- Dependency direction: voxel-sim depends on voxel-engine, the engine does not know voxel-sim, the app joins them (/home/jayden/Documents/LongVoxel/crates/voxel-sim/src/lib.rs:36-39; /home/jayden/Documents/LongVoxel/crates/voxel-sim/Cargo.toml:9). ecs.rs depends on std only (/home/jayden/Documents/LongVoxel/crates/voxel-sim/src/ecs.rs:22-24) and app.rs on ecs only (/home/jayden/Documents/LongVoxel/crates/voxel-sim/src/app.rs:5); runner.rs depends on physics, gas and sheet types (/home/jayden/Documents/LongVoxel/crates/voxel-sim/src/runner.rs:10-12, 57-60).
- The renderer is deliberately told what to draw and knows nothing of what things are (/home/jayden/Documents/LongVoxel/crates/voxel-engine/src/bodies.rs:8-10): it takes plain lists and structs (BodyInstance, GasPuff, SheetTile, Effects, Environment, Camera). An entity model should feed those, not reach into the renderer.
- Entity indices of bodies must stay small until three things are replaced: the render slot id % 4096 (/home/jayden/Documents/LongVoxel/crates/voxel-app/src/scene_sim.rs:1297; /home/jayden/Documents/LongVoxel/crates/voxel-engine/src/bodies.rs:23, 59-61), the 12-bit body id in contact keys (/home/jayden/Documents/LongVoxel/crates/voxel-sim/src/physics.rs:504, 553), and the soft-piece id packing (/home/jayden/Documents/LongVoxel/crates/voxel-sim/src/soft.rs:427).
- Counts the code is built round: 2,400 bodies and 96 whole trees at once (/home/jayden/Documents/LongVoxel/crates/voxel-app/src/scene_sim.rs:25, 37), 4,096 bodies drawn and 1,024 models of which at most 512 run-time (/home/jayden/Documents/LongVoxel/crates/voxel-engine/src/bodies.rs:23-28; /home/jayden/Documents/LongVoxel/crates/voxel-app/src/scene_sim.rs:462), 128 gas puffs shown as at most 8 grids (/home/jayden/Documents/LongVoxel/crates/voxel-sim/src/gas.rs:41, 45), 2 clouds and 2 wind zones (/home/jayden/Documents/LongVoxel/crates/voxel-engine/src/effects.rs:101, 389), 16 particle draws, 32 effects, 64 emitter entries a frame (/home/jayden/Documents/LongVoxel/crates/voxel-engine/src/particles.rs:61, 69, 71). A scene can hold more instances than these; something must choose which are live.
- Water columns, gas cells, voxels and particles are grids in resources or on the GPU and cost by area or by what moves (/home/jayden/Documents/LongVoxel/crates/voxel-sim/src/sheet.rs:2282-2343; /home/jayden/Documents/LongVoxel/crates/voxel-sim/src/fluid.rs:40-76; /home/jayden/Documents/LongVoxel/crates/voxel-sim/src/gas.rs:167-193; /home/jayden/Documents/LongVoxel/crates/voxel-engine/src/effects.rs:1-7). The forest is a rule, not a list (/home/jayden/Documents/LongVoxel/crates/voxel-engine/src/place.rs:54-83). None of these may become one entity per element.
- Every reference between things is an index into a table built in code order at start-up: RigidBody.model (/home/jayden/Documents/LongVoxel/crates/voxel-sim/src/physics.rs:116), GasVolume.kind (/home/jayden/Documents/LongVoxel/crates/voxel-sim/src/gas.rs:168), Fallen.prefab (/home/jayden/Documents/LongVoxel/crates/voxel-sim/src/rubble.rs:73), Emitter.effect (/home/jayden/Documents/LongVoxel/crates/voxel-engine/src/effects.rs:341), Placement.model (/home/jayden/Documents/LongVoxel/crates/voxel-engine/src/place.rs:33), material ids. Names exist for body kinds, gas kinds, particle effects and materials (/home/jayden/Documents/LongVoxel/crates/voxel-sim/src/data.rs:144; /home/jayden/Documents/LongVoxel/crates/voxel-sim/src/gas.rs:114-123; /home/jayden/Documents/LongVoxel/crates/voxel-engine/src/effects.rs:405; /home/jayden/Documents/LongVoxel/crates/voxel-engine/src/material.rs:202) but not for prefabs (/home/jayden/Documents/LongVoxel/crates/voxel-engine/src/source.rs:40-53, 64).
- Plugin order is load-bearing: PhysicsPlugin inserts SnapshotOut and its extract clears the body list that SoftPlugin's extract appends to; gas and sheet extracts assume SnapshotOut exists (/home/jayden/Documents/LongVoxel/crates/voxel-sim/src/physics.rs:218, 1355; /home/jayden/Documents/LongVoxel/crates/voxel-sim/src/soft.rs:423; /home/jayden/Documents/LongVoxel/crates/voxel-sim/src/gas.rs:997; /home/jayden/Documents/LongVoxel/crates/voxel-sim/src/sheet.rs:3173). A plugin added twice runs twice (/home/jayden/Documents/LongVoxel/crates/voxel-sim/src/sheet.rs:3155-3158).
- A change to the world's voxels must be announced to four parties by hand: the streamer (rebuild), the renderer (note_changed_box), the simulation (physics, soft, gas, sheet, fluid: /home/jayden/Documents/LongVoxel/crates/voxel-app/src/scene_sim.rs:265-279), and, for a dig, the edit layer's afoot list (/home/jayden/Documents/LongVoxel/crates/voxel-engine/src/edit.rs:787-803). A moved or deleted placed asset is such a change.
- Existing checks that must keep passing: 93 unit tests in /home/jayden/Documents/LongVoxel/crates/voxel-sim/src/tests.rs and 3 in ecs.rs, which use crate::ecs::{Entity, World}, Sim::new, add_plugin, world.spawn/get/read and SimHandle (tests.rs:1-11, 76-106, 380-401); one of them reads voxel_engine::alpine::materials() (tests.rs:361); 31 tests in voxel-engine and 7 in voxel-app; the headless harnesses in main.rs (--stream-test, --blast-test, --hang-test, --lake-test, --spring-test, --sheet-truth, --sheet-bench); and the scripts in /home/jayden/Documents/LongVoxel/tools/measure (lod_truth.sh and others).
- Four branches are still landing. None touches ecs.rs or app.rs; smoke/own-layer and water/meets-physics each add a few lines to runner.rs, and fix/midair-freeze rewrites about 630 lines of scene_sim.rs (git diff --stat main...<branch>). Moving or reshaping runner.rs and scene_sim.rs before they merge will conflict; moving ecs.rs and app.rs will not.
- The world cache key hashes the text of alpine.rs, alpine_place.rs, place.rs, noise.rs, world.rs, material.rs and source.rs by path (/home/jayden/Documents/LongVoxel/crates/voxel-engine/src/cache.rs:31-48): moving the alpine content out of voxel-engine changes how that fingerprint must be made, and any edit to those files invalidates cached worlds.

## Gaps

- A stable identity: no id survives a despawn, a restart or a thread boundary; BodyPose.id is a reused slot index (/home/jayden/Documents/LongVoxel/crates/voxel-sim/src/physics.rs:1359). Needed: an id component, an id->Entity map per world, and a way to mint ids on any thread.
- Enumeration and type-erased access: no World::entities(), no list of component kinds, no `what does this entity have`, no get/set of a component as a value (/home/jayden/Documents/LongVoxel/crates/voxel-sim/src/ecs.rs:121-125, 189-201).
- A registry of component kinds by name with serialise/deserialise, and Serialize on anything at all (only Deserialize of the data file exists: /home/jayden/Documents/LongVoxel/crates/voxel-sim/src/data.rs:19-21).
- Common components: there is no Name, no Transform shared by all placed things (Pose exists for bodies only: /home/jayden/Documents/LongVoxel/crates/voxel-sim/src/physics.rs:139-144), no parent/child or group.
- A scene-side world: nothing holds cameras, sun, wind, clouds, particle zones, emitters, placed assets or tour stops as entities; they are struct fields and Vecs built in code (/home/jayden/Documents/LongVoxel/crates/voxel-app/src/viewer.rs:28-75, 241-322; /home/jayden/Documents/LongVoxel/crates/voxel-engine/src/alpine_effects.rs:19).
- Persistent sources for simulated stuff: no gas emitter (only gas::emit calls: /home/jayden/Documents/LongVoxel/crates/voxel-sim/src/gas.rs:1097), springs are an unkeyed Vec that can only be cleared whole (/home/jayden/Documents/LongVoxel/crates/voxel-sim/src/sheet.rs:2327, 2625-2628), no body spawner, no trigger volume, no local light, no mesh character, no audio source.
- Commands as data with replies: jobs are opaque closures with no result (/home/jayden/Documents/LongVoxel/crates/voxel-sim/src/runner.rs:85, 134-137); the caller of throw, bridge, cloth or spring never learns what was created. No undo.
- An extensible, generic snapshot: Snapshot has three fixed lists and lives beside physics types (/home/jayden/Documents/LongVoxel/crates/voxel-sim/src/runner.rs:49-61); no events, no non-body transforms, no per-entity ids for selection.
- Editor run control: publish while paused, single step, time scale; Sim has no public extract-only call (/home/jayden/Documents/LongVoxel/crates/voxel-sim/src/app.rs:88-105) and set_paused publishes nothing (/home/jayden/Documents/LongVoxel/crates/voxel-sim/src/runner.rs:113-118).
- A frame-rate schedule: the only schedule is the fixed step; per-frame logic is hand-written in viewer.rs draw() (/home/jayden/Documents/LongVoxel/crates/voxel-app/src/viewer.rs:833-1061).
- Picking that returns an identity: look() returns a point in the voxels (/home/jayden/Documents/LongVoxel/crates/voxel-app/src/scene_sim.rs:480-501); bodies, emitters and placed assets cannot be picked.
- Mutable placements: Composed takes its placement layers at construction and caches them per thread (/home/jayden/Documents/LongVoxel/crates/voxel-engine/src/place.rs:935-947, 978-1033); nothing can add, move or remove a placed model afterwards, and prefabs have no names.
- Save and load of the edit layer, of sheet water that has moved, of voxel liquid state, and of bodies in motion: none exists (/home/jayden/Documents/LongVoxel/crates/voxel-engine/src/edit.rs:226-238, 759-829 has no serialisation).
- One scene-construction path: the viewer, the headless loop and five harnesses each wire the scene themselves (/home/jayden/Documents/LongVoxel/crates/voxel-app/src/main.rs:560-566, 852-854, 1001-1003, 1270-1272, 2682-2736, 2827-2836).
- Small ECS safety and convenience holes: Storage::insert accepts dead entities (/home/jayden/Documents/LongVoxel/crates/voxel-sim/src/ecs.rs:82-94); get/get_mut panics do not name the kind (ecs.rs:281-289); no remove_resource; no World reset; plugins have no identity.

## Recommendations

WHAT I WOULD DO

1. Keep the engine's own ECS. It is 416 lines with no dependencies, it is what 96 tests and six plugins are written against, and what is missing for a scene is additive: identity, enumeration, a name registry, serialisation. Archetypes, a parallel scheduler and tick-based change detection would be paid for and not used: the simulation has a few thousand entities and does its parallel work inside systems.

2. Put it in a leaf crate of its own, crates/voxel-ecs, with no dependencies. ecs.rs moves verbatim with its three tests; app.rs (Sim, Plugin, StepSet, Time) can go with it since it depends on nothing else. In voxel-sim/src/lib.rs replace `pub mod ecs;` with `pub use voxel_ecs as ecs;` (and likewise for app) so every `crate::ecs::...` in voxel-sim and every `voxel_sim::ecs::...` in the app keeps compiling untouched. voxel-engine does not need to depend on it: the renderer keeps taking lists. This step changes no behaviour and conflicts with none of the four branches still landing.

3. Use two worlds that never share memory, joined by stable ids.
 - A scene world on the main thread: what a scene file holds and an editor lists: cameras, the sun and air, wind, clouds, particle zones and emitters, placed assets, scatter rules, springs, gas emitters, body spawn points, triggers, tour stops. Read every frame with no lock.
 - The simulation world on its thread, as now: bodies, joints, soft things, puffs: derived and short-lived. Scene entities that have a simulated side are mirrored into it by commands (create, move, remove, by id) and come back in the snapshot with their id, so a body can be selected and its pose shown.
 This is the split the code already has (the viewer holds camera, environment and effects; the thread holds bodies); it only gives the main-thread half a World instead of struct fields. It also keeps body entity indices small, which three pieces of code rely on.

4. Add to the ECS, each with a unit test, in this order:
 a. World::entities(); on the erased storage trait: contains(e), len, the kind's name. Make Storage::insert crate-private or generation-checked. Name the kind in get/get_mut panics. remove_resource.
 b. An Id(u64) component and an Ids resource (id -> Entity), ids minted by something any thread can hold.
 c. An opt-in Registry: kind name -> {TypeId, has, remove, to value, from value}, filled by plugins for the kinds a scene saves. serde derive on those types plus registration closures; no reflection framework, no proc-macro crate.
 d. Sim::extract() callable without a step; SimHandle publishes after jobs while paused; a single-step call.

5. A scene crate (crates/voxel-scene: voxel-ecs, serde, ron, glam, and voxel-engine for its content types) holding Name, Transform (f64 position, quaternion), the scene components, the registry entries, the file format and the command type. A RON scene file is a header (which generator by name with its parameters, the physics data file, materials) and a list of entities, each an id, a name and components by name; entity references (Joint.a/b) written as ids; kinds referenced by name, never by index. First test: build a world, save, load into a fresh world, compare, with no GPU.

6. Make the runner generic over what it publishes, or give Snapshot per-kind lists that plugins add to, once the two branches that touch runner.rs have merged. Publish the full Entity and the Id with each body; allocate the render slot from a free list on the app side instead of id % 4096.

7. First real uses, smallest first: springs as entities in the simulation world (a Control-set system reconciles them into Sheeted.springs and can remove one: the first user of StepSet::Control); then gas emitters; then on the main thread the camera, sun, wind and emitters as scene entities that rebuild the Camera, Environment and Effects values the renderer already takes. No renderer change is needed for any of it.

8. One function from a scene description to (source, edit layer, materials, Sim, effects, environment, camera), used by the viewer, the headless loop and all five harnesses; the alpine scene becomes a scene file plus a generator registered under a name. SceneSim, Breaker and Change move out of the app crate into the engine side as that joining object. Do this after fix/midair-freeze has merged, since it rewrites much of scene_sim.rs.

WHAT I WOULD NOT DO

- Not share one World between the render thread and the simulation behind a lock, and not put the camera in the simulation world: either makes a frame wait on a step.
- Not make trees of a scatter rule, water columns, gas cells, voxels or particles entities. The entity is their source.
- Not write Entity values to a file or hand them between worlds.
- Not add general change detection or events before something needs them; route scene edits through commands, which also gives undo and the notification the streamer, renderer and simulation each need.
- Not replace the ECS with an external one as part of this work; it would touch every plugin and test for features the first deliverable does not use.
- Not add a per-frame walk over all scene entities: rebuild the renderer's instance lists when a command changes them.
- Not let more diagnostics into per-body per-frame code: the environment-variable lookup inside the body loop (scene_sim.rs:1283) is already one, and is worth moving out when that file is next opened (its cost was not measured here).

## Open questions

- Is a saved scene only what was authored (initial state, as an editor's edit mode has it), or also the state of a running world (bodies in flight, water that has moved, gas, settled rubble)? The second needs serialisation of Sheeted, Flow, the edit layer and body shapes; the first needs only the edit layer beside the entities. Two formats (scene and save game) or one?
- Hybrid worlds with handcrafted areas inside hundreds of miles of procedural terrain: are all scene entities resident at once, or loaded and unloaded by region? If by region, ids must be unique across separately saved area files and the scene world needs a spatial index from the start.
- Does the first version need parent/child (prefab instances as groups, a light and an emitter carried by a model), or is a flat list with a group id enough?
- What is the Transform: f64 metres (as Pose), or whole voxels plus a fraction? The renderer's Camera is f32 metres (/home/jayden/Documents/LongVoxel/crates/voxel-engine/src/types.rs:132-138) and placements are whole voxels with no rotation (/home/jayden/Documents/LongVoxel/crates/voxel-engine/src/place.rs:31-41).
- Where does game logic run: on the simulation thread in StepSet::Control (fixed step, one step of latency to the picture), on the main thread once a frame, or both? Characters need a fixed-step controller and frame-rate animation, so non-body transforms would need the same prev/cur interpolation bodies have.
- Should the alpine content (alpine.rs, alpine_place.rs, alpine_effects.rs) leave voxel-engine as part of this? It is referenced from the cache fingerprint (/home/jayden/Documents/LongVoxel/crates/voxel-engine/src/cache.rs:31-41), place.rs tests (/home/jayden/Documents/LongVoxel/crates/voxel-engine/src/place.rs:1958, 1992, 2053), a voxel-sim test (/home/jayden/Documents/LongVoxel/crates/voxel-sim/src/tests.rs:361) and hard-coded materials in the viewer and main (/home/jayden/Documents/LongVoxel/crates/voxel-app/src/viewer.rs:428-430, 1059; /home/jayden/Documents/LongVoxel/crates/voxel-app/src/main.rs:2740).
- Should the scene crate depend on voxel-engine (which pulls in the Vulkan crates) for Environment, Effects and Placement, or should the engine's CPU-side content types be split into a lighter crate first?
- When a scene holds more instances than the renderer's fixed limits (2 clouds, 2 wind zones, 64 emitter entries, 4,096 bodies), who chooses which are live: nearest to the active camera, or an explicit priority?
- How are procedural generators named and parameterised in a scene file (a registry of VoxelSource factories by name, with seed and parameters), given that the cache key today is a hand-built string in main.rs (/home/jayden/Documents/LongVoxel/crates/voxel-app/src/main.rs:2364-2378)?
- After a load, storage order differs from the saved run, so physics will not replay identically. Is that acceptable, or do any checks need load-then-run to match run-straight-through?