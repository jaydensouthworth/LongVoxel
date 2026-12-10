# The three judgements

## From the seat of: the editor, two years on

### layers - 6/10

Strongest: One composition rule does the work of five features: a scene is a stack of sparse files with a write target, so a hybrid area, a variant, a mod, a save game and play/stop are all 'one more layer'. Play pushes a session layer over an always-present session Edited and stop drops it, so stop is exact without copying the world. The cached tree is keyed by the procedural part only, so saving never costs the 40 s build.

Fatal or costly:
- Two object models, and the one door serves only one of them. Change covers records, voxels and instances. Materials, models, body/soft/gas kinds, particle kinds, effects, voxel-layer definitions (generator and rule parameters, order), world, sim and roles are typed tables in Layer with no Change, no inverse and no touched(). Case: I change a material's albedo, the forest rule's list_most, or add 'yard:well' to `models`. There is no apply and no undo for any of them, so the editor needs an inspector, undo and save path per table kind.
- An override has no marker, and a label is its own id. 'A record whose id a weaker layer has is an override', and a label's id is the FNV-1a of its text. Case 1: two people each add an entity labelled 'crate' in two area layers; composition silently merges them into one entity. Case 2: the yard save's `(id: "crate", parts: {Transform, Motion})` after the scene's crate is deleted becomes a live entity with no Body. USD separates def from over for this reason. Every layer file ever written will rely on the implicit rule.
- Scene::mint is 'a per-scene salt and a counter', chosen so headless runs repeat. Two branches cut from the same commit mint the same ids for their first new entities. After the merge the load fails with 'two definitions of one id', or the two merge silently if they sit in different layers. Authored ids must be random; only session ids may be deterministic.
- No version on a part and no migration in what I was shown (Part has NAME, KEPT, touched). Parts are RawValue 'unread until a registered kind reads it' and parsed strictly. Case: Emitter.follow_m is renamed. Every layer file and save holding an Emitter now errors, and a file-level `format` migration cannot see inside the raw text. A gained field is fine; a renamed or removed one has no path.
- Whole-part granularity. get(id, part) hands the inspector the part's RON as written with defaults left out, so it cannot list the fields that exist. Changing one field of something defined in a weaker or hand-kept file writes a whole copy into the target layer, which then shadows later edits to the original. 'Where did my change go, and why did my edit not take' becomes a daily question, and every part needs a provenance display.
- Flat. No parent and no template or instance appears in what I was shown. A lantern (post, light, emitter) is three unrelated records and twenty lanterns are sixty. The storm's seven pieces each repeat the same `at`, so moving the storm is seven edits. The 'scene tree' is a list. A parent field can be added later, but instance-with-overrides would be a second composition system beside layers.
- `on: Ground | Surface` is stored and resolved at open through Terrain::height_m. That answer depends on the step asked (crates/voxel-engine/src/alpine.rs:1112-1118; effects ask at 1.0, the tour at 0.5, the spawn at 0.1), the file does not record the step, and it is the generator's ground, not what an authored `ground: true` edit layer raised. Case: an emitter `on: Ground` over the hamlet's terrace sits inside the terrace. A gizmo's Y-drag must convert through a query the format leaves undefined.
- `#![enable(implicit_some)]` heads every file but does not reach the parts. RawValue::into_rust parses with Options::default() (ron-0.12.2 src/value/raw.rs:126-128; capture at src/de/mod.rs:623-639). A part written `b: "post"` for an Option<Id> is captured without complaint and fails when its kind reads it. Small, but it is in every file of the design.
- SimCmd is a closed enum (Spawn, Move, Remove, Spring, SpringOff, Gas, GasOff). Joint and Soft are parts with no command, and a game's own simulated kind means editing the engine's enum. What draws and picks an authored Body while not playing is also unsaid: play() 'builds and starts' the simulation.

To take:
- The stack itself: sparse files weakest to strongest with a write target. Play pushes a session layer, stop drops it, save game writes it; variants, mods and area files use the same mechanism. Take it with an explicit over marker and per-field strength.
- The session Edited always on top, with authored edit layers under it and the simulation's handle pointing at the session's. Authored water then counts as the world's own, and `ground: true` marks authored ground.
- Edits as NAME.edits/ with shapes in text (seq, bit-exact f64) and r.X.Y.Z.lvr packs per 1,024 m. Each pack carries a material-name table, the generator name and version it was made over, a content hash and 16 m sub-blocks. Also dirty_regions, capture/restore patches, and a per-region size report with a budget warning.
- The cache keyed by procedural_hash only. Hand placements and every edit layer are laid in after load by Streamer::rebuild, and the cache is never built through the session layer (today it can be: crates/voxel-app/src/main.rs:2406-2418).
- Removed instances and Exclude volumes through Masked. Hit::Instance { layer, model, corner, entity }, and 'make it mine' as one Group change.
- The Rot enum (None, Yaw, YawPitch, Quat): bit-exact for today's camera and ready for any angle, inside Transform. Also a pivot in the .lvm and a hand-kept .import.ron beside an imported model.
- A generator mismatch opens the scene and says so, rather than refusing. Limits (2 clouds, 2 wind zones, 32 effects, 255 materials) are checked at compose and reported. An unreadable file is renamed aside, and writes are atomic.
- Hand-kept definition files marked by role and never rewritten by a tool; pack:path asset names; CodeInfo { version, fingerprint, materials } per registered piece of code.
- Part::touched for a precise fan-out, Scene::drain once a frame, reload returning Applied or NeedsReopen(why), and the editor's 'bake this box of edits into a .lvm and a placement'.

### entities - 7.5/10

Strongest: Every authored thing, definitions and the voxel stack included, is an entity in one grammar behind one registry. Each Kind entry tells the editor what it needs: name, version with migrate, class, home, what a change costs, references held, bounds. So list, pick, move, edit a field, undo and save are one path: Command over Fields, one level of field names over RON text. It is also the only design with parents, templates with per-field overrides, an on/off flag, and a session kept apart from the document.

Fatal or costly:
- One `edits` entity and one `.lve`, held whole in memory and rewritten whole. Case: two people sculpt 30 km apart in the same scene and conflict on the same binary blob, which git cannot merge. Every sculpt commit re-stores the file (a village is 2-12 MB each time). Authored edits cannot be split by area or owned by an area file. Cutting it into regions later changes every scene on disk.
- No composition of files beyond `uses:`. There is no stronger-file override and no mask across files; variants are command-line flags (--off, --set) and the save game is its own shape. Case: 'alpine without the forest', a mod, a quest state, or my adjustment to an entity in a colleague's area file all mean copying or editing their file. The right primitive exists (`over`, a per-field Fields overlay keyed by EntityRef) but is reachable only through a template's `from:`.
- A generator, rule or model-kind version is pinned in the file, and a scene 'opened by code at version 2 is an error'. Case: someone moves alpine's snow line and bumps the version. The editor then cannot open any scene to re-anchor it. A scene must always open, in a stated 'standing on other ground' condition.
- Hand-written ids are hash(file path, name), and hand-kept libraries never get written ids. Moving or renaming kinds.scene.ron changes every id in it. Renaming 'Props' in a hand-written yard before a tool has saved it orphans its children. Once the editor writes ids, name references become 19-digit numbers with no name hint (`parent: 5183...`), so a reviewer cannot read the diff.
- Definitions are entities with ids but are referenced by name. A rename rewrites referrers through `refs`, which works only for files that are open. Case: rename 'plank' in assets/lib/kinds.scene.ron, which many scenes use; every scene not open at that moment dangles until someone opens it. This needs a project-wide pass or references written as (id, name hint).
- Rotation in files and in SetTransform is yaw/pitch/roll degrees only, while a save writes a quaternion. For 'any angle' a gizmo composes quaternions and converts each drag. Near pitch +-90 the yaw and roll jump in the inspector and the diff, and one body has two representations of its pose.
- Layer membership by parent. A `placed` joins a PlacedList by being a child of a `list` entity, yet the lantern template's root is a `placed` with no list above it, so which list holds it is undefined. A pillar cannot be both in layer 'Props' and grouped under 'Gatehouse' unless membership is by ancestor search, which is unsaid.
- Cost is per kind, not per field, and fields have no type. `material` has one Dirty, though albedo is a re-upload and foliage/transparent are baked into built nodes (world.rs:364, 407, 421-424 by the notes). The editor cannot warn 'this field rebuilds the world' correctly. Hints give unit and range but not 'colour', 'enum of these variants' or 'name of an effect'.
- Singletons as ordinary entities. World, Terrain, Simulation and Roles can be deleted, duplicated, parented or given a transform, and each needs a rule the editor must special-case. `Roles` puts the test viewer's build and pour materials into an engine kind. `pub world: World` also lets any code change a component without a command, so undo and dirty marking hold only by convention.

To take:
- One grammar and one registry for instances and definitions, with Command as the only way in. A material, an effect, the forest rule and the sun are edited, undone and saved the same way.
- The Kind entry: file name (never a Rust path), version with migrate(from, &mut Fields), class (Authored, State, Never), home (Main, Sim, Voxels), dirty cost, singleton, hints, refs and bounds.
- Fields: one level of names over RawValue, SetField, and default() as Fields so the inspector shows unset fields. Unknown kinds are kept as text; unknown fields of known kinds are errors.
- The refs hook. It gives a dangling-reference check with the nearest spelling, rename, and id remapping when entities are duplicated or a template is instanced.
- Parent, templates (`from`, per-field `over`, child id = mix(instance id, child id)) and the `off` flag.
- The session apart from the document, with edit mode as a paused session that publishes without stepping, so authored bodies are seen and picked before play. SimCmd::Upsert by kind with spawners registered per plugin, so a game's simulated kind needs no engine change.
- No entities generated at open: alpine::author writes the list, and --seed and --pos call it in memory. Heights are then written by the same calls that find them today, which is the only way to match them to the bit.
- world_key as the hash of every Home::Voxels component, so nobody writes a key string. Conversions to engine structs by exhaustive literal, so a new engine field is a compile error.
- remap_emitters so emitter state follows its entity (particles.rs:697-700 indexes by position). Scatter's memo keyed by an id rather than its seed (place.rs:1553-1571). Names scoped by kind, so 'stone' the material and 'stone' the body do not collide.

### steps - 4/10

Strongest: The route, not the destination. Because any part may be the name of registered code, step 1 describes alpine entirely as names of today's code. Each later step moves one part to data and is checked against a hash, a count or a picture that must not move. It is also the design that checked hardest: the forest and boulder layers are private in a file the cache key hashes, a terrain height depends on the step it is asked at, and RON extensions do not mix with RawValue.

Fatal or costly:
- Alpine's seventeen entities are spawner output: 'listed, selected and inspected like a stored one', but save leaves 'generated entities to their spawner'. Case: I drag the storm cloud 200 m, save and reopen, and it is back where the code put it. The cloud's radius also lives twice, in alpine.weather's own `with:` block and in the Cloud kind. The user asked for alpine to be a scene 'in the way every scene will be'; at the entity level it is not until --bake, which the design leaves as an open question.
- Three per-kind special cases are written into the format. Sun, air and wind are a `sky` block changed whole by Change::Sky, so the sun cannot be picked or given a gizmo. Camera and View carry yaw and pitch in the component, so a rotate gizmo edits a Transform.rot nothing reads. A Placed's Transform is its corner, so when rotation lands the pivot is a corner, and changing that later moves every placed thing in every file.
- No path to edit definitions or the stack. Change is Spawn, Despawn, Set, Rename, Sky, Voxels. A material is split across two human-owned files (look in materials.ron, matter in physics.ron, joined by name). Effects, body kinds, layers, spawner parameters and the world frame have no change, no inverse and no override layer. For them the inspector is read-only.
- Play/stop is not exact for main-thread entities. There is no session copy and no write target. Game code that calls Scene::apply(Spawn) during play changes the authoring world, and stop only drops the simulation, clears the run-time Edited and restores the camera. 'The authoring world is not touched by play' is asserted without a mechanism.
- The cache is built from `scene.authored`, the stack including the authored .lve and entity-placed models, and the step-6 key includes the 'hash of each authored .lve and model file'. Case: I sculpt one voxel, save and reopen: new key, 40 s build, about 0.9 GB rewritten. Entity placements are in the tree but not in the key ('canonical text of world + materials + layers'). Move the plinth and reopen, and the stale tree loads as current.
- A model's identity is a generated name or 'a file's stem'. Rename models/boulder.lvm and every `Placed: (model: "boulder")` dangles. Path as identity is what the prior-art note ranks second among mistakes that are expensive to undo.
- Moving a Placed returns Err(NeedsReopen). Masks and exclusion volumes are 'deliberately not in this plan', and only the voxel pick is built. That is fair as sequencing but costly if the format sets around it: the scene has no removed-instance list, so picking a forest tree yields a key nothing can act on.
- One scene.ron holds every entity, layer and the sky, with one whole `.lve` per edit layer, so two people always touch the same two files. There is no per-kind version and no migration, with deny_unknown_fields on every struct, so the first renamed field breaks every file.

To take:
- The route: alpine first described with every part as a name of today's code, then one part at a time moved to data. Cache keys stay byte-identical until the file moves, and the moves come last.
- tools/measure/scene_golden.sh: A against A to set the tolerance and noise band, twelve world hashes with the default variant written last (the cache keeps two files, cache.rs:20), stills by --diff 0, the simulation counts and the flight.
- The yard from step 1 as the loader's second customer and a fixture that opens in under a second.
- The code facts, each with its consequence. Forest and boulders are private in alpine_place.rs (69, 150), a file cache.rs:32-40 fingerprints, so listing the three layers separately costs one rebuild and must be scheduled. height_m answers by step (alpine.rs:1112-1118), so heights are stored absolute, written by the calls that find them today. No RON extensions in any file that holds RawValue.
- One Stage::frame for window and headless, and one changed(lo, hi, who) as the only caller of Streamer::rebuild and note_changed_box, built before the entity world, since every editor act ends in it.
- The Overrides struct, so every flag in tools/measure keeps working, and Scene::content::<T>() as the typed door for alpine-only checks.
- Hot reload as a diff of two descriptions sorted by cost: nothing, a re-upload, boxes rebuilt, the world reopened.
- A debug assertion of zero Effects rebuilds during the benchmark flight, the allocator and log-prefix notes, and an `extras` bag written back untouched.

Missing from all three:
- A field schema for the inspector. All three stop at 'serde already has the names' plus an optional hints table. None tells the editor a field's type (number, bool, colour, enum with which variants, entity reference, name of an asset of which kind) or its cost. Without it the inspector is a column of RON text boxes and cannot offer a list of effects for Emitter.effect. A probe Deserializer that records what T::deserialize asks for would give this with no derive macro.
- Adding a model to an open world, which is what 'drag an asset in' means. The prefab table is a fixed range built with the world (crates/voxel-engine/src/world.rs:66-68) and Composed::with takes each layer's models by value and appends them (place.rs:935-948, 1215-1219). So a new model is a reopen and a new cache key in all three, and a model set named by two layers is built twice. Nobody proposes list-layer models sampled unshared (no table entry) or a growable shared range.
- 'Pick a tree of the forest and move just that one' does not work past the promotion. TreeModel::sample_block assumes block-aligned 4-voxel steps (alpine.rs:713-729; place.rs:38-39 says a model placed off the blocks must answer for any cube), so a promoted tree nudged 10 cm is mis-sampled. Promotion must bake the tree to a VoxelModel or snap, and none says so. Beyond list_most the rule's Stand does not know one tree was removed.
- Reopening the world under a living window. Every world-class edit (generator parameter, material flag, model set, layer order) ends in 'NeedsReopen', and all three defer the reopen itself. The process-wide state in the way is not addressed: BUILD_STOP (world.rs:953), process::exit in cached_world (main.rs:382), the tree-model OnceLock, cwd-relative paths.
- A project, as opposed to a scene: a root, an index of assets across scenes, find-all-references and rename across files that are not open, and import settings. Assets are named strings everywhere, so a rename in a shared library is a project-wide refactor that only 'entities' has the hook for, and then only for open files.
- A stated merge story, with tests. Two branches each append shape seq N+1 to the same edit layer. Binary packs cannot be merged, so region grain and 'mine or theirs per region' need deciding. Two people each pin the next material byte. No design promises 'open then save with no change is a zero-byte diff' for every file except the step plan's open-save-open check.
- Sculpted voxels as things. In all three, hand edits are a pool of absolute voxels in a layer: they cannot be listed as items, selected, moved or deleted as 'the terrace I made'. The prior-art note asks for sculpting in separate movable containers. They also stop being drawn past metre cells (edit.rs:1007-1010) and never reach the far tree. Only 'layers' offers a bake to a model, and none has a model voxel that carves.
- Picking that is safe every frame. The only pick is a CPU march in half-voxel steps, 'done on a click'. Hover highlight, drag-to-surface placement and gizmo occlusion at 250 fps need a one-pixel depth or id readback or a pick on another thread, and none provides it.
- Play mode seen through the same list and get as edit mode, and a test that stop is exact. Live poses and session-made things come from the snapshot by another route in all three. No design specifies 'document bytes and tree hash equal before play and after stop', and the tree half cannot be trusted until the open round-trip fault (TODO.md:49-51) is understood.
- Errors that point at the file. A component kept as RawValue is re-parsed alone, so its error line is relative to the fragment, not the scene file. There is also no alias table for a renamed kind, and no undo transaction boundary (a gizmo drag as one step).

Verdict: Build the entity model of 'entities' inside the storage skeleton of 'layers', and get there by the route of 'steps'. No single design is enough from the editor's seat.

Caveat: each design reached me cut at 75,000 characters ('layers' mid hot-reload, 'entities' mid move, 'steps' mid step 3). Faults I call 'not shown' may be answered in the cut text. Nothing was run; code claims were checked by reading.

- **From 'entities' (the model):** one grammar, one registry, one Command path, with definitions and the voxel stack as entities. That is the only design where list, pick, move, edit, undo and save are a single path. Take the Kind entry (version and migrate, class, home, cost, refs, bounds), Fields, parent, templates with per-field `over`, the `off` flag, the session apart from the document, and alpine::author writing real records.
- **From 'layers' (the storage):** files as a stack with a write target, so save game, play/stop, variants and area files are one mechanism. Take the session Edited always on top, region packs with several named edit layers, the cache keyed on the procedural part only, removed instances and Exclude, the Rot enum, the model pivot, and 'a scene always opens and says what is wrong'.
- **From 'steps' (the route):** every part first as the name of today's code, the golden script, the yard from day one, and one frame and one change bus before the entity world, with file moves last.

Four fixes none of them has, to make before the first file is written:
1. An explicit over marker, so a colliding id is an error and a dangling override is reported.
2. Random ids for anything authored; deterministic ids only for a session.
3. Field-level strength for overrides and field-level cost.
4. A field schema.

Three things to refuse outright: entities that look editable but are regenerated at open; any identity derived from a file path or stem; a single binary edit file per scene.

Two gaps decide whether 'drag an asset in at any position' is real: a model cannot be added to a built world, and a forest tree cannot leave the block grid. Both are engine work the format must leave room for now. All three designs treat them as someone else's step.

## From the seat of: the engine as it runs

### layers - 7/10

Strongest: The cache is keyed by the procedural part of the scene only and is never built through an edit layer, with authored edits under a session edit layer of the same type. Saving a scene or a game then never costs the 40 s build or rewrites 579 MB, and the background build can no longer bake a dig into the cache (today it is handed the Edited: main.rs:2412-2418, cache.rs:386-447). It is also the only design that gives a concrete fix for the Edited coarse-cell fault, which I confirmed: sample_block does nothing for cells wider than 16 voxels (edit.rs:998-1010) while classify says Mixed (edit.rs:881-895) and kept_empty passes to the inner source (edit.rs:905-909).

Fatal or costly:
- I was shown this design only up to the middle of 'editor_operations'; its steps, costs and verification plan were cut off. So I cannot say whether its first step is byte-identical or how that is proved. What is visible already changes three things at once: two AlpineSource instances in place of three, a new cache key, and boulders rebuilt from parameters. Each needs the twelve LV_WORLD_HASH numbers before it is believed.
- procedural() and voxels() are two different sources and the design does not say how. The text folds rule layers and list layers into ONE Composed, but the cache must be built from a stack with no list placements, no masks and no edits. Composed's layers are fixed at construction (place.rs:896-948) and its memos are keyed by its id (place.rs:1002-1035), so that means a second Composed with the same prefab numbering (the cache stores the prefab table by index) and shared LOD tables. Concrete case: the background build after a quick start runs while the live stack is armed (cache.rs:402-447). If it is handed the live Composed, a hut is baked into a file whose key does not mention it: the stale world cache.rs:25-30 warns of.
- The 'laid in after load by Streamer::rebuild' path has no proof and no budget. rebuild pushes one queue entry per box and runs ahead of all other work (stream.rs:1059-1070); each entry walks the tree from the root (touched_by, stream.rs:1204-1249). A list of 100,000 placements is 100,000 entries at every open, and the binary instance table is 'reserved, not built'. No coalescing, no measurement, and no test that 'cached procedural tree + rebuilds' equals a fresh build of the full stack.
- --no-stream is not addressed. Seven of the tools/measure scripts pass it (exact_tests, ground_tests, ab_time, ridge_tests, motion_tests, one_motion, ray_stats). If hand-placed content arrives only through the streamer's rebuild queue, a --no-stream still of the yard may show bare turf. The design must say whether open() drains that queue to idle first.
- The Edited fix as written leaves phantom cells. It keeps 'the blocks that hold something put in' beside an index that is insert-only: set() inserts on every call, for material 0 too, and never removes (edit.rs:268-291). Concrete case: water that runs down a slope voxel by voxel, or rubble that settles and is dug again. Every 4 m cell it crossed stays filled beyond about 5 km, and a save and load (index rebuilt from chunks) changes the picture. It needs exact counts. Exact counts are hash updates per set() under the layer's write lock on the simulation thread (liquid moves up to 4,096 voxels a step), so 'costs the streamer nothing' is unmeasured on both sides.
- Masked has no memo invalidation. Composed keeps per-thread lists of what stands over a square (place.rs:1002-1035) and per-thread stands (place.rs:978-986), keyed by ids minted at construction. Change::Instances at run time, or an Exclude moved in the editor, leaves streamer, simulation and dig threads answering from old lists: streamed and fresh trees disagree. 'Wrapped in Masked only if something is removed' also cannot be decided at open if a dig may remove an instance later. Thinning a far stand 'by the covered share' is not shown to survive --stream-test.
- Too much composition before one scene loads: whole-record overrides, 'without', masks, variants, mods, saves as layers, records 'made' by code, label-hash ids. Each is another way for two opens to derive different stacks. procedural_hash is taken over 'canonical parameter text': change a default inside core:flat or core:box (they live in voxel-scene, which engine_fingerprint's four files do not cover) and the text and key stay the same while the world differs.
- 'on: Ground' resolved at open is not today's arithmetic. The spawn is height_m(x, z, 0.1).0 as f32 + 24.0, added in f32 (main.rs:2289), and that f32 is the build anchor (main.rs:2379-2386) and the origin of every effect (main.rs:2297-2300). Resolving in f64 and rounding once can move the anchor by one f32 step, which can flip a level-of-detail cut and the world hash. For content with no Terrain, ground() is a march through Edited, which takes its read lock (edit.rs:951). The viewer asks for ground every frame in the tour and the benchmark flight (viewer.rs:720-735, 858-861), so a frame can wait behind a writer.
- Threading claims that are not true as typed. 'mint(&self) - any thread': Scene owns a World whose storages are RefCells (ecs.rs:175-177), so &Scene cannot cross threads. SimHandle::ask returns a Receiver, but a job runs only at the top of a loop turn and the thread sleeps to the next due time (runner.rs:109-127), so a recv on the frame path waits up to a step, or a whole slow step. Nothing in the design forbids it.
- 'Render slots from a free list, not id % 4096': if the list lives on the main thread it is a map lookup per body per frame (up to 2,400) where today there is a modulo (scene_sim.rs:1296). It also changes which per-slot light cache a body uses, so dig stills will not compare at --diff 0. The slot must be assigned on the simulation thread and carried in BodyPose, as its own step with its own picture check.
- --pos changes meaning without saying so. Today --pos moves the storm, the emitters and the tour with it (main.rs:2297-2300, 2315-2318). Five measure scripts pass --pos (one_motion, ground_tests, motion_tests, ridge_tests, long_flight). With the storm a stored record, their pictures with effects change.
- 'lay_shape - kept as a shape whatever its size' drops the 81-cubed rule (edit.rs:157-160) that keeps shapes larger than the cells they are drawn in. fill() and raise() walk every shape, and what a coarse cell does with a shape smaller than itself is not examined.

To take:
- The cache key from the procedural stage only (resolved values, not text); the cache never built through any edit layer; list placements, masks and edits laid in after load. But only with the proof and the budget named above.
- Authored edit layers under one session edit layer, the simulation's handle being the session's; play and stop as clearing that layer; a save as that layer written out.
- The Edited fix, done with exact counts and shown by the test content-boundary.md names: voxels 40 m above the ground, camera 6 km off and back, under --stream-test --edit-test.
- Rule-placed instances addressed as (layer, corner voxel), with a Masked wrapper that filters within(). It asks nothing of the rule's code, unlike a key()/at() trait.
- Terrain::height_m(x, z, step_m) with the step in the signature, and Build::ground::<T>() so a pack's rules reach their own concrete source.
- CodeInfo: an author-raised version recorded in every edit store and save, a source fingerprint for the cache key only, and the material names and bytes a generator is compiled against, checked at open.
- Region packs of 1,024 m with 16 m sub-blocks, a material-name table and the generator version in every header; dirty_regions, capture, restore and clear written inside edit.rs.
- Limits checked and said at compose (2 clouds, 2 wind zones, 32 effects, 255 materials); roles ('sheet-liquid'); hand-kept definition files never rewritten by a tool.
- Tree { stand_ins } handed to the generator for the far tree, extended to carry the keep-out boxes so a cleared village is not forest again past the hand-over.

### entities - 5.5/10

Strongest: It is the only design that treats what a mutable scene does to the engine's per-thread state. Composed's memos get a generation (they are keyed by ids minted at construction: place.rs:880-883, 1002-1035). Scatter's plot memo is keyed by instance, not by seed (place.rs:1553-1571, confirmed). Emitter state is remapped when the list changes. Ids are minted through an Arc<AtomicU64> any thread can hold. A per-kind Dirty class says what a change costs. Its reading of ron 0.12.2 is right: RawValue exists (value/raw.rs:21, 126, 131, 206) and Value has no enum variant (value/mod.rs:24-34).

Fatal or costly:
- I was shown this design only up to the middle of 'editor_operations'; steps and costs were cut off. The order of moves it does state (voxel-ecs first, alpine files last because moving them changes the fingerprint) is sound.
- world_key is 'the hash of the canonical field text of every component whose home is the voxel stack'. First, the kinds listed under Voxels include list, placed, mask, removed and edits, which the same section says are NOT in the key. As written, one reading gives a stale cache and the other a 40 s rebuild and 579 MB rewrite for every hut moved. Second, text with defaults left out: change a default of ScatterC or WorldFrame (in voxel-scene, outside the engine fingerprint) and the text and key are unchanged while the world differs. Third, any change to the canonical writer (number form, field order, a new defaulted field) re-keys every scene for no change of content.
- Two Edited layers always, alpine included ('Authored edits', id 7, with no file). The claim 'one atomic load a sample' holds for sample_block (edit.rs:947-950). classify pays touch and near per layer (edit.rs:840-853, 881-895) plus one more virtual call, and classify is asked hundreds of millions of times in a build. Probably small, but it lands on the acceptance scene, it is unmeasured, and the other two designs leave alpine's stack exactly as it is.
- Generator::ground_m(x, z) has no step, and height_m's answer depends on it (alpine.rs:1109-1118: at or under the lattice spacing it is the spline, above it the analytic form). Today's callers use 2.0 for the spawn score, 0.1 for the spawn height (main.rs:2281, 2289) and 1.0 for the viewer's closure (main.rs:2723-2726). Scene::ground 'replaces ViewerConfig.ground': unless pinned to 1.0 the benchmark flight flies another path and its times and last frame move. The fallback 'the engine walks the voxels down', asked every frame by tour and flight, takes Edited's read lock (edit.rs:951).
- Everything is an entity, including the tables whose order is baked. Effects reach the GPU 'in ascending entity id'; editor-minted ids are random 63-bit numbers, so a new effect lands in the middle of the 32-entry table and live particles change effect. Materials, the generator, the world frame and the simulation settings get ids, parents and off-switches they have no use for. Ids of hand-written entities are a hash of (file path, name), so moving a library file renumbers them.
- Templates, parent transforms, 'over' overrides and derived child ids are in the first version. Nothing in alpine needs them. Each adds a way for a move to dirty more than was meant: a Storm parent moved means seven children, two cloud bakes and effect remaps. Each is more to keep deterministic for headless runs.
- Two alpines: the checked-in file, and alpine::author() run in memory for --seed, --depth and --pos. Five measure scripts pass --pos, so those goldens exercise author() and never the file. The file path can rot unseen unless a test holds author(1337, 10, None) equal to the file byte for byte. The scene file as shown still has stand-in heights.
- One .lve, whole in memory, owned by one 'edits' entity: no regions, no dirty tracking, no budget. By persistence.md's model a village is 200-450 MB in memory. The coarse-cell fault is 'fixed first' with no word on how.
- Masking needs every rule to implement KeyedPlacements (key and at), where a corner-keyed mask needs nothing of the rule. 'removed' keyed by plot means that after a rule's plot size or seed changes it takes away a different tree instead of none.
- SimCmd::Upsert carries Box<dyn Any + Send> and SimCmd::Run a closure. Commands to the simulation are therefore still not data, which the design's own thesis (an editor in another process, undo, replay) needs.
- The overlay path (hand placements and edits laid in by Streamer::rebuild after a procedural cache loads) has the same gaps as in 'layers': no equality test, no rebuild budget, nothing said about --no-stream.

To take:
- A generation in the key of Composed's per-thread memos and of the stand memo, bumped when a list or mask changes, and A/B-timed on the 40 s build.
- Scatter's plot memo keyed by an instance id, not its seed. Needed the first time a rule's parameters are reloaded or two scenes live in one process.
- particles.rs remap_emitters(old_to_new), so an emitter's state follows it when the list changes.
- IdMint(Arc<AtomicU64>) with bit 63 for what a session makes, so authored and session ids cannot collide and the simulation thread can mint.
- The per-kind Dirty class (nothing, re-upload, boxes rebuilt, world reopened) as the one table that hot reload, undo and the runtime's fan-out read.
- The refs hook: every reference a kind holds is listed, so dangling ones are an error at load. Two definitions of one name are an error, never last-wins.
- Scene::read (parse, resolve, check; no voxels) apart from build_voxels, so a scene can be validated and listed without building a world.
- alpine::author as the bake tool that WRITES records from the terrain, kept honest by a test that its output equals the checked-in file.
- Sim::extract without a step, and publishing after jobs while paused (runner.rs:113-118 publishes only when stepping).

### steps - 7.5/10

Strongest: The first step cannot move the world, and says how that is known. Every part of alpine is the NAME of today's code; 'alpine.world' returns the whole stack that compose_all builds; the two key strings of main.rs:2364-2378 and 2468-2473 move verbatim. No file under voxel-engine or voxel-sim is touched, so the compile-time fingerprint (cache.rs:31-48) cannot change, and the proof is a cache HIT ('loaded cached near world') plus twelve LV_WORLD_HASH numbers, stills at --diff 0, --stream-test --edit-test, lod_truth.sh, the four simulation counts and an interleaved flight. Step 0's A-against-A run gives every later check its tolerance and noise band. Its code reading holds where I checked: height_m depends on step (alpine.rs:1109-1118); Forest and boulders are private in a fingerprinted file (alpine_place.rs:69, 150); LV_WORLD_HASH forces a build and still saves (main.rs:346-349, 386-404), hence 'default last'.

Fatal or costly:
- I was shown the steps only as far as the start of step 3; the checks of steps 3 to 7 were cut off.
- The yard's cache tag is wrong from step 1. A scene with no pack service gets '{name}|{kind}|{hash of its world section}|gen|pos', but the yard's materials, box models and three Placed entities lie outside the world section. Concrete case: move entity 2 from x 128 to 140 and reopen. The log says 'loaded cached near world', the tree draws the plinth at 128, and Composed says 140. That is the stale world cache.rs:25-30 describes. The design's own rule ('no world-deciding number lives in a file unless it was already in the tag') is broken by its second scene on day one.
- The step 6 key repeats the hole and adds a cost. It is built from scene.authored (authored edits and entity-placed models baked in) and hashes 'world + materials + layers' text plus each .lve and model file. The entities section, where Placed records live, is not in it: a moved prop loads stale. And because authored edits ARE in it, every save of a hybrid scene re-keys the world: one cellar dug in the alpine valley is 40 s and a 579 MB rewrite at the next open, against the user's wish for a small footprint and fast generation.
- PlacementList is shipped as it is (yard, steps 1 and 7). Composed always asks with the full y range (place.rs:1032-1033), so the fallback that scans every cell of a RandomState HashMap is taken on every uncached query (place.rs:107-110). Order decides the material where two models reach one coarse cell: the later overwrites (place.rs:1508-1509) and the first wins the 'likeliest' tie (1510-1511). 'Open warns when two boxes overlap' does not cover two props that merely share a 25 cm or 1 m cell, so the yard's golden hash can differ between runs once that happens.
- A hand-placed model cannot be moved: Set on a Placed entity returns Err(NeedsReopen) until 'the free-placement work'. The editor's most common act reopens the world.
- The Edited coarse-cell fault is not mentioned in what I was shown. Step 5's round trip writes 'a low wall along one side', which stands on ground and passes, because its cube has ground in it. The case that fails is a span or tower seen from past 5 km (edit.rs:998-1010 against classify at 881-895). As planned, .lve save and load ships on top of the fault.
- Masks, keep-out volumes and authored-ground are 'deliberately not in this plan'. Then the hybrid the user named cannot be built: a hamlet in the forest has trees through its roofs unless each tree is erased voxel by voxel, and a sculpted bank falls when undermined, because Edited says nothing put in is ground (edit.rs:923-934).
- All seventeen alpine entities stay spawner code, with --bake optional. From my seat that is the safe choice for bit-identical heights, but the acceptance scene never exercises the path from stored records to Effects; only the yard does. The two paths can drift.
- Scene::ground returns f64 from 'the content's service, else a walk down the voxels'. For any scene without the service, the tour and benchmark flight take Edited's read lock every frame (edit.rs:951).

To take:
- tools/measure/scene_golden.sh run A against A first, its block committed as the golden text, diffed at every step. Headless, nvidia-smi checked, the user's viewer never killed.
- 'Any part may be a name', used so that step 1 registers today's stack whole and changes neither hash, picture nor cache key. The split into three layers waits for the one step that moves the fingerprinted files.
- 'git diff --stat shows nothing under voxel-engine or voxel-sim' as a check, and 'the first run logs loaded cached' as proof the key did not move.
- Field-by-field conversion to engine structs with no '..Default', so a field added to ParticleEffect or Material is a compile error in the scene crate.
- Yaw and pitch kept in degrees for the camera kind, because the same f32 to_radians gives the same bits where a quaternion round trip does not.
- One Stage::changed(lo, hi, who) as the only caller of Streamer::rebuild and note_changed_box, replacing about ten hand-wired sites, and the removal of the env lookup per body per frame (scene_sim.rs:1283).
- A second, tiny scene from the first step, with its own golden lines, and one parse of the physics file where there are two.
- The unit test that opens the file and compares gpu_bytes of the material table, the Debug text of Effects, the tour and the start point bit for bit against direct calls.
- Measuring what two non-empty Edited layers cost a build before any scene relies on it.

Missing from all three:
- A test for the overlay path. If the cache holds the procedural world and authored content is laid in by rebuild, the proof is: load the cached tree, apply layers, drain to idle, compare node for node with a fresh build of the full stack. I confirmed rebuild does revisit empty slots inside its box (stream.rs:1203, 1246-1248), so this can pass, but nobody wrote it down. TODO.md:49 records a streamer round-trip difference (LV_TEST_ROUND_TRIP) of unknown cause; until that is understood, a load test that moves the camera cannot be told from that fault.
- What --no-stream means for a scene with hand-placed content, and what the quick start's background build is handed. Seven measure scripts pass --no-stream.
- A cache key over RESOLVED values, with an audit test: change each world-deciding input (a default in the scene crate included) and assert the key moves; change each input that is not (an emitter, a name) and assert it does not. All three hash canonical text somewhere, and all three keep defaults in a crate no fingerprint covers.
- A budget for rebuild storms: at open (N placements, N edit regions), on stop (clear() returns every box a session touched) and on load. Boxes must be merged per tree region before queueing, nearest first, with a measured cost for 1,000 and 100,000 boxes. rebuild goes ahead of all other streaming work, and upload peaks are what make slow frames (stream.rs:1046-1057).
- The far tree, beyond 'engine work, later'. Three concrete consequences are unaddressed. A cleared village is forest again past the hand-over, because the generator's stand-ins know no keep-out. Anything hand-built vanishes there. And the hand-over is about 18 km only at 1440p; by content-boundary.md's formula it scales with picture height, so about 13.5 km at 1080p. At the least the far generator must be handed the keep-out boxes, and the design must say when placed models get a far view.
- Process-global state with two scenes in one process (edit and play, or alpine and the yard in one cargo test run): BUILD_STOP is one static for every build (world.rs:953, 1038, 1061), cached_world calls process::exit(2) (main.rs:379-383), tree models are one OnceLock, and alpine's thread-local memos are keyed by seed. Only 'entities' fixes one of these (Scatter).
- A memory budget enforced at open: edit layers read whole, about 150 MB of height tiles per AlpineSource, model voxels. An earlier run on this machine exhausted RAM and crashed it. Open must refuse with an error, not report afterwards.
- What 'authored water counts as the world's own' means. The liquid code treats a voxel the session layer has not changed as the world's own and floods a new hollow up to its surface (fluid.rs:187-199). A lake is meant to behave so. A 6 m authored pond or a well as written becomes an unbounded source beside any dig. All three present this as a feature and none gives small authored water a finite form.
- Proof of the windowed 1% lows for the step that makes one frame for window and headless. Headless runs cannot see the present and pacing path (viewer.rs:1285-1444). That step needs an interleaved windowed A/B of two or more runs, announced to the user, since windowed runs appear on their desktop.
- Bit-equality across machines. The tree models are grown with sin, cos, powf and exp (alpine.rs:480-551). A 'removed' corner, an edit pack or a model hash made on one machine may not match the generator on another. Either bake models to .lvm or say that scenes with stored overlays are per machine.
- The f32 rule for positions that feed the build anchor and the camera. Today the anchor is the f32 spawn times 16 (main.rs:2289, 2379-2386). A file holding f64 must be shown to pass through the same f32, or the world hash moves.
- Where the body render slot is assigned. If Ids replace entity indices in what is published, the slot must be given on the simulation thread at spawn and carried in BodyPose. A map from Id to slot looked up per body per frame is a cost that does not exist today.
- A rule that no code on the frame path may block on the simulation: no recv on a reply channel, no march through Edited. Stated as an interface rule and asserted in debug builds, not left to care.

Verdict: Build the route of "steps" toward the voxel and cache architecture of "layers", with a short list of mechanisms from "entities". None of the three is mergeable as written. All three were cut off at 75,000 characters: I saw no steps or costs for "layers" and "entities", and only steps 0 to 2 of "steps".

From my seat the order is steps (7.5), layers (7), entities (5.5).

**Per frame and per step.** None of the three adds a walk of the scene per frame; all keep handing the renderer the same Effects, Environment, Camera and body lists, rebuilt only on change. The per-step additions (a u64 per BodyPose, a Control system over a handful of springs) are negligible. The risks are at the edges:
- a ground query that falls back to marching Edited under its read lock, asked every frame by the tour and the flight (all three);
- a reply channel from the simulation that nothing forbids waiting on (layers);
- a render slot taken from a free list, if that list is kept on the main thread (layers).

**Byte-identity.** Only "steps" shows a first step that cannot move the world and proves it with a cache hit and twelve hashes. Adopt its step 0 and step 1 unchanged except for the yard's cache tag.

**Cache.** "layers" has the right end state: key from the procedural stage, never built through an edit layer. "steps" has the wrong one: authored content in the key, and placed entities missing from it. "entities" derives the key from text in a way that is ambiguous as written. Whichever is built, the key must be computed from resolved values and audited by test.

**What I would refuse to merge:**
1. Any step that touches a fingerprinted file or the stack without the golden block: hashes with the default written last, the cache-hit line, stills, --stream-test --edit-test, lod_truth.sh, the four simulation counts, an interleaved flight.
2. Any cache key that omits an input of the source the tree was built from. The yard in step 1 of "steps" is the first case.
3. Any save or load of edits before the Edited coarse-cell fault is fixed with exact counts (not an insert-only index) and shown by the 6 km round trip.
4. A list or mask that can change without a generation in Composed's memos.
5. PlacementList in any scene that ships: its order across cells is random per process.
6. A second Edited under alpine, or the overlay path, without an A/B of build and stream times.
7. Changes to runner.rs or scene_sim.rs before the four branches land.

**Leave out until a scene needs them:** variants, mods, 'without', templates, parent transforms, and materials or generators as entities. A flat record (id, name, parts as RawValue) over a named generator, rule layers, one mutable list layer, authored edits and a session layer is enough for alpine, the yard and a hamlet.

## From the seat of: a game that is not the alpine scene

### layers - 7/10

Strongest: One rule for everything that is laid over something else: a layer writes only what differs (add, override a whole record or part, mask, `without`), so an authored area, a variant, a mod, play/stop and a save game are the same mechanism at different strengths. It is the only design in which my hundred-hour save has a shape from day one: a session layer of the same types, edits in 1,024 m region packs with dirty regions, rule instances removed by (layer, corner voxel), registered binary state per save, and a cache keyed by the procedural part alone so that saving never rebuilds the world.

Fatal or costly:
- No instancing and no grouping, by thesis ('nothing else composes'). Town: 212 houses, each with a hinged door, its joint and three torches, are about 1,700 loose records, or one Rust `maker` per house type; moving a house moves one record of eight. Adding templates later touches id minting and how a stronger layer overrides a template's child.
- `on: Ground | Water | Surface` inside Transform, found at open. The position is then not in the file (a tool without my generator cannot place the entity); a torch indoors lands on the roof ('a march down the voxels'); a changed generator silently moves every such entity while saves hold absolute overrides; and it means nothing where there is no single down. The alpine generator answers a different height for each step asked (voxel-engine/src/alpine.rs:1112-1118), so 'the ground' is not one number even there. Transform is in every record and every save.
- The bridge to the simulation is a closed enum (SimCmd: Spawn, Move, Remove, Spring, SpringOff, Gas, GasOff) and `Touched` is a closed struct. A part I register ('harrow:npc', 'hearth:furnace') can be stored and listed but cannot be mirrored into the simulation world where a fixed-step system would run it; I am left with closures through `ask`. Every game kind crosses this seam.
- Definitions are closed typed tables in the Layer struct (materials, models, bodies, soft, gases, particles, effects). My items, recipes, NPC archetypes and per-material game data (hardness, what it drops) have only `extra`: one opaque value per key, replaced whole, so a mod cannot override one recipe and a material cannot carry a game field.
- `sim.plugins` is an ordered list of engine plugin names in every scene file. Order is load-bearing in the engine (voxel-sim/src/physics.rs:218 inserts what the other plugins' extracts assume) and a plugin added twice once ran twice (sheet.rs:3156 guards it now). An author breaks a scene by sorting a list, and every engine change to plugins is a migration of every scene.
- Material bytes pinned in layer files, and generators registering the (name, byte) pairs they were compiled against. Two packs or two mod layers that each add a material must agree on free bytes by hand: 'copper' = 40 in one and 'tin' = 40 in the other is an error that names cannot settle. Pin a byte only where compiled code demands it; assign the rest at load.
- One frame, as two singular top-level fields (`world`, `voxels`) and `Tree.origin_m: [f64; 2]`. A second voxel stack with its own transform (a planet, a ship's interior) needs a new document shape and a frame on every Transform, Hit and Change.
- Limits are composition errors and lists are rebuilt only on change. A third cloud refuses the scene; 600 torch emitters meet a cap of 64 emitter entries a frame (voxel-engine/src/particles.rs:71) with nobody choosing the nearest, and no place to choose in a design where 'the frame never sees any of it'.
- `apply(Change)` with RON text is the only door for writes. A sun that moves for a day-night cycle is a Set per tick, each asking a cloud bake that waits for the device (voxel-engine/src/renderer.rs:983); 300 townsfolk moved by game code are 300 parses a step.
- The cache holds only the procedural world. For alpine that is nearly everything; for the town it is a flat plane, and every open lays in every house by Streamer::rebuild ahead of other streaming work. There is no baked form for a shipped hand-built scene.
- Save mechanics: the session layer is wholly resident (EditLayer is one map behind one lock, voxel-engine/src/edit.rs:762); the dirty unit is 1,024 m, which is all of a player's base; saving pauses and waits for 'nothing afoot'; several files are renamed with no commit record; the generator's version is recorded in saves but not pinned in the scene, so a mismatch can only be warned about and two versions cannot be kept side by side.

To take:
- The layer stack as the one composition rule: scene < area file < variant or mod < save, with `mask` and `without`; a save is the session layer written out; play and stop are push and drop.
- Rule-placed instances addressed by (layer name, corner voxel) in three dimensions, with `removed` per layer: it is what the dig already recovers (voxel-app/src/scene_sim.rs:1069-1085) and it works where there is no ground plane.
- `procedural_hash` apart from `authored_rev`: the cache keyed and built from the procedural part only, hand placements and edits laid in after; a save names `over_rev`.
- Edits as text shapes with sequence numbers plus binary region packs with 16 m sub-blocks, a material-name table, the generator's name and version, a content hash, and dirty regions.
- `made` records from registered code with id = hash(maker, key), so a stronger layer can override or mask one: the answer to 'are generated entities editable'.
- `Kept` (Authored / Saved / Never) on a part, registered binary `state` per save, `roles`, and `extra` written back untouched.
- `ground: true` on an authored edit layer, Exclude volumes, and authored edits under the session layer so authored water is the world's own.
- Labels and minted ids in one u64 space; asset names declared in a table as pack:path, not derived from a file path.
- Body { kind | model | grid }: a body from a stored model and a broken piece that carries its own grid.
- Human-kept definition files are never rewritten; the editor writes an override into a stronger machine-written layer.
- A report per layer and region of bytes on disk and in memory with a budget warning.

### entities - 6.5/10

Strongest: The entity model itself: a registry entry per kind that gives its file name, version and migration, its class (authored / state / never), its home (main, sim, voxels), what a change dirties, its references and its bounds; a generic mirror into the simulation (`Upsert {id, kind, value}` and spawners that plugins register per kind); and templates with overrides. It is the only design where my own kind is a full citizen on both threads, where a house with its door and torches is data, and where a material can carry my game's own component.

Fatal or costly:
- Rule-placed instances are keyed by a 2D plot: `KeyedPlacements::key -> [i64; 2]`, `RemovedC.plots`, `Picked::Instance.plot`. One thing per square of ground is true of a forest on a heightfield. An asteroid rule in a volume, stalactites in a cave, a rule that furnishes storeys cannot be keyed, and these keys are written into every save.
- The file grammar: every key of an entity that is not one of ten reserved words is a component kind, read through `deserialize_struct("", &[])` on what ron 0.12.2 happens to do with struct keys. Kind names are bare identifiers with no namespace ('flight', 'door': two packs collide), each reserved word added later (a `frame`, a `layer`) may take a name a game already uses, and every scene file rests on one crate version's internals.
- Voxel edits: one `edits` entity, one `.lve`, whole in memory; a save's `run.lve` is rewritten whole. Sub-blocks allow reading by region later, not writing. One authored edit layer also means a hamlet's edits and a castle's cannot be separate files or switched as units.
- Nothing overrides anything except a save and a template instance: 'two entities with one id in any files is an error', libraries merge flat. No variant, mod or area file can change or remove a record of the scene under it; command-line flags (`--off Forest`, `--set`) stand in for it.
- `parent` does three jobs and is static: transform group, membership of a `list` layer (a `placed` is a child of its list), and template tree; world transforms are 'redone by the command that moved it' and Parent is same-world. A house cannot be both in the 'Town' list and in a 'Mill Lane' group; the design's own yard instances a lantern whose `placed` post names no list; a lamp parented to a ship (a simulation body) does not ride it.
- Ids are bare numbers in text. A reference across files must be the number (`home: 4411`); names work only inside one file. Hand-written files get hash(path from the project root, name): there is no project root today (voxel-engine/src/cache.rs:63) and moving the file re-ids everything until a tool rewrites it and drops its comments.
- Rotation is `turn: (yaw, pitch, roll)` on the entity and a quaternion in saves: two forms of one fact, and Euler angles for bodies.
- `world` and `generator` are singletons with a 2D frame offset; first-version saves are taken 'at rest' and drop what moves; `roles: (build, pour)` puts the test viewer's T and Y keys into an engine kind; BodyKindC is a box or a ball, so a ship cannot be a body from its model.

To take:
- The Kind entry: name chosen by its author, version, `migrate(from, fields)`, class, home, dirty mask, `refs`, `bounds`, hints. Per-kind migration is what lets my `inventory` kind change between patches without breaking saves.
- The generic mirror: `SimCmd::Upsert { id, kind, value, at }` plus `spawners.on::<T>(kind, ..)` registered by plugins, so a game's kind reaches the simulation world the same way a body does.
- Templates: `from:` a file, the instance is the root, children get mix(instance id, child id), `over:` replaces whole top-level fields of a named child.
- A game's own component on a definition (a material with `matter` and my `block`): take the capability even if definitions stay tables.
- Generator, rule and model-maker versions pinned in the scene file, looked up as (kind, version), a mismatch refused: the only way an old save keeps its ground after a patch.
- Session as an object apart from the document (start, spawn, frame, save, load, stop), with Stepping::Thread or ByHand.
- No entity made at open as the default: an authoring function writes records with stored positions (`alpine::author`), so a tool without the game's code still sees where things are.
- The `refs` hook: dangling references named at load, remapping on instancing, rename.
- Simulation subsystems switched by presence (`physics: (), sheets: ()`), the engine keeping the order.
- Engine structs built from kinds by exhaustive literals so a new engine field fails to compile; emitter state remapped by id when the set changes; unknown kinds kept as text.

### steps - 4.5/10

Strongest: The discipline: any part may be data or the name of registered code, so the alpine scene opens from a file on day one with no engine file touched, and each later step is proved against a committed golden block (world hashes, cache-hit lines, stills, simulation counts, flight times). It checked in the code what the others assumed, and it alone gives a stored model a per-scene palette map that fails loudly on a missing material. As a format for a game that is not alpine it is the weakest of the three.

Fatal or costly:
- Sun, air, exposure and wind are a `sky` block with its own Change::Sky, 'one of each to a scene'. A space scene must still write one; a moon, a planet's own air, a sun moved by a clock entity have nowhere to go, and the sky stays a special case in every tool.
- A placed model's Transform is its corner, rounded to the voxel at open, rotation carried and ignored. When turning lands, either a house swings about its corner or every placed record in every town file is migrated to a pivot.
- A stored model's name is its file's stem. Two `door.lvm` in two folders collide and a rename rewrites every reference: path as identity, which the prior-art note ranks the second costliest mistake.
- By its own step-6 key the cache hashes each authored `.lve` and model file, and the cache is built from the stack that includes authored edits. Every save of a hand-edited layer invalidates the built world: for a hamlet in the alpine valley, about 40 s of rebuild per editing session.
- Entities made by spawners at open are 'left to their spawner' on save. Two classes of entity, and an editor's change to a generated one is lost unless the scene is baked first.
- Hybrid worlds are put outside the plan: no mask over a rule's instances, no keep-out volume, no authored ground that counts as ground. That is the third of the user's three kinds of world.
- A hand-placed model cannot be moved or added without reopening the world (`Err(NeedsReopen)`) until later work. An editor for my town stops here, and so does a sandbox where the player sets down a chest.
- The first save is the edit layer, the camera and sleeping bodies of named kinds. Sheets, liquid books, soft things, broken pieces and removed instances are 'later': a drained lake reloads full over its dug breach and every felled tree stays as voxels.
- A material's look is in materials.ron and its matter in physics.ron, joined by name: two files for one fact, kept on purpose.
- A registry shaped for one pack: `world.seed` handed to every piece, `services(pack)` for ground and water, a legacy cache tag, `table()`; and 'a generator may return a whole stack of its own', which lets content hide its layers from a file whose picks, masks and saves address layers by id. The Camera kind is yaw and pitch: no roll can be written.

To take:
- The order of work and its proof: a golden block committed before anything changes and diffed at every step; step 1 touches no file of voxel-engine or voxel-sim, so cache keys cannot move.
- A second scene (the yard) in the same binary from the first step.
- `palette` on a model reference: a stored model carries material names, the scene maps the ones it lacks, and a missing name fails the load saying which.
- Its three code checks: alpine heights depend on the step asked (alpine.rs:1112-1118), alpine's layer functions are private inside a fingerprinted file (alpine_place.rs:69, 150; cache.rs:32-40), and ron 0.12.2 has RawValue.
- `Said<T>` (Code | File | Here) as the migration device that lets one part at a time move from code to data.
- The typed `Build` bag so a rule or maker reaches the generator's concrete type.
- One `changed(lo, hi, who)` as the only caller of Streamer::rebuild, and one frame for window and headless.
- Measure what two non-empty Edited layers cost before any scene relies on them; return `NeedsReopen` as an honest error instead of pretending.

Missing from all three:
- A second voxel frame. No design can say 'this stack of voxels has its own transform': a planet, a ship's interior, a dungeon instance. All three inherit one cube with its corner at the origin, +Y up, and a far tree offset in x and z only (voxel-app/src/main.rs:2522 `offset: [far_offset, 0.0, far_offset]`; alpine.rs:1035 takes dx, dz), and each frame type carries a two-number offset. None reserves even a `frame` key on Transform, which is in every record and every save.
- The sentence that makes an endless world possible later: positions in files are in the generator's space (i64 voxels, f64 metres) and the near cube is a window into it. Today the two coincide because the tree refuses anything below zero (voxel-engine/src/stream.rs:1261). Unsaid, every stored position quietly means 'from the cube's corner'.
- A way for game code to change entities every step or frame: typed, no RON text, no undo record, no whole-list rebuild. Townsfolk walking, a sun on a clock, a door swinging, a lamp flickering. All three give an editor's door (apply a command with an inverse) and a renderer fed lists 'rebuilt when a change is applied'.
- Attachment and smoothing for things that are not bodies: a lamp carried by a character or bolted to a ship, published as previous and current pose the way BodyPose is. The one hierarchy on offer is recomputed on a command and cannot cross to the simulation world.
- Who chooses what is live when a scene holds more than the fixed tables: 64 emitter entries a frame (particles.rs:71), 2 clouds, 2 wind zones, 4,096 bodies, and whatever local lights get. A town has 600 torches. This needs a spatial index over entities and a nearest-N pick as the camera moves, which is per-move work none of the designs budgets.
- Down, and gravity, as anything but one vector: physics adds `cfg.gravity` to every body (voxel-sim/src/physics.rs:1080), sheets hold a scalar 9.81 over columns in y (sheet.rs:168), and each design writes `gravity: (0, -9.81, 0)` into the scene as if that settled it.
- Game data on materials and what breaks into what. A dig still picks the effect named 'rubble ...' nearest in colour (voxel-app/src/scene_sim.rs:207-235), and all three leave dig rules with the test viewer. A sandbox's first table is hardness, drop and tool per material; only 'entities' could hold it, by accident of making materials entities.
- A save protocol fit for a hundred hours: saving without stopping the world (a copy of the entity records taken on the main thread, written elsewhere), one commit record over several files with the previous generation kept, autosave, and a budget and unloading for the session layer, which is wholly resident behind one lock (edit.rs:762) and whose large fills walk every chunk key under the write lock (edit.rs:595, 813-818).
- A save that spans scenes. Each save names exactly one scene (`over_rev`, `scene: (name, id)`). If a space game is 'several scenes', or a town has interiors as scenes, the player's state, clock and inventory have nowhere to live between them, and no design opens two scenes at once or moves between them.
- A shipped form: a cache baked with authored placements and edits for a hand-built scene, keyed by the authored revision, so a town does not lay in every house at every launch.
- Assets that are not voxels. 'Models' are voxel grids in all three; meshes, skeletons, clips and sounds have no table, no name rule and no import record, though mesh characters and audio are on the user's list. And the simulation has no kinematic or character body to carry one (no such thing in physics.rs; inverse mass is zero only for a sleeping body, physics.rs:892).
- An authored clock: time of day, a starting hour, a rate. Saves store two clocks; nothing in a scene can say what time it is or that the sun moves, and the cloud bake waits for the device on every change of sun (renderer.rs:983).
- A rule for the 255-material budget under import: what the importer does when a town's twelve .vox palettes do not fit one table (nearest existing material, fail, or ask). One design says the importer 'says so'; none says what then.

Verdict: BOTTOM LINE
Build the world, composition, identity and saves on "layers". Take the entity machinery from "entities": the kind registry (class, home, dirty, migrate, refs), the generic mirror into the simulation, templates, versions pinned in the file, a Session apart from the document. Do the work in the order and with the proofs of "steps". Two holes are in all three and need a decision before the first file is written, because Transform and ids are in every record and every save: there is one voxel frame and no word for a second, and an entity is something an editor changes now and then, never something a game changes sixty times a second.

WHAT I COULD NOT READ
Each design reached me cut at 75,000 characters. "layers" stops inside hot reload and "entities" inside move/rotate, so I saw no later-features, cost or steps for either; "steps" stops inside step 3. "Lacks" below means in the text I was given. I ran nothing; code facts are from reading main at 8055e7b. The scene files are mine, written in each design's grammar.

=====================================================
GAME 1 - A HAND-BUILT TOWN
212 houses from .vox, each with a hinged door and torches; 300 low-poly mesh townsfolk; night.

--- layers: harrowgate.scene.ron ---
```ron
#![enable(implicit_some)]
(
    format: 1, name: "harrowgate", role: Scene,
    needs: ["harrow"],          // my crate: parts "harrow:npc", "harrow:door", "harrow:hours"; maker "harrow:house"
    layers: ["materials.defs.ron", "kinds.defs.ron", "effects.defs.ron", "mill-lane.layer.ron", "folk.layer.ron"],
    world: (voxel_m: 0.0625, block: 16, place_seed: 7, near: (depth: 8)),        // 4,096 m, no far tree
    models: {
        "harrow:house/a": File("models/house-a.lvm"),     // from house-a.vox; palette in house-a.import.ron
        "harrow:house/b": File("models/house-b.lvm"),
        "harrow:sconce":  File("models/sconce.lvm"),
    },
    voxels: [
        (name: "ground", is: Generator(kind: "core:flat", with: (top_m: 64.0, surface: "turf", depth_m: 0.5, under: "earth"))),
        (name: "town",   is: Placed(models: ["harrow:house/a", "harrow:house/b", "harrow:sconce"], by: List)),
        (name: "lanes",  is: Edits(store: "lanes.edits", ground: true)),
    ],
    sim: (tick_hz: 60.0, substeps: 4, gravity: (0.0, -9.81, 0.0), plugins: ["physics", "rubble", "harrow:folk"]),
    made: [(by: "harrow:house", with: (id: "mill-lane.3", model: "harrow:house/a", at: (2011.5, 64.0, 1987.25), yaw: 37.0))],   // door, hinge, 3 torches: Rust
)
// mill-lane.layer.ron: (id: "mill-lane.3.torch-1", name: "torch", parts: { "Transform": (at: (2013.1, 66.2, 1986.0)), "Light": (color: (1.0, 0.72, 0.38), intensity: 60.0, radius_m: 8.0), "Emitter": (effect: "torch flame") }),
```
- Could not say: a house as one thing. There are no templates and no groups, so the door, hinge and torches are loose records or the output of my Rust `maker`.
- Rust that should be data: the house template; townsfolk reaching the simulation (SimCmd is closed, so `harrow:npc` goes in by closure).
- Data that should be the engine's: the order of `sim.plugins`.
- Works now: Light and my mesh kind are "kept as written and reported once"; a stronger layer can restyle a house; `ground: true` makes my lanes ground.
- Leaks: `on: Ground` would put an indoor torch on the roof, so I wrote absolute heights. Every yaw "stands unturned" until free placement lands; that is true of all three.
- Night: `Sun` is an entity, but each change asks a cloud bake that waits for the device (renderer.rs:983).
- Open cost: the cache is a flat plane; all 212 houses are laid in at every open.

--- entities: harrowgate.scene.ron ---
```ron
(
    format: 1,
    title: "Harrowgate",
    needs: ["harrow"],                                   // kinds npc, door, mesh, hours
    uses: ["materials.scene.ron", "effects.scene.ron", "kinds.scene.ron", "mill-lane.scene.ron", "folk.scene.ron"],
    entities: [
        (id: 1, name: "World",  world: (depth: 8, block: 16, lod_seed: 7)),
        (id: 2, name: "Ground", generator: (kind: "flat", version: 1, seed: 0, params: (height_m: 64.0, top: "turf", top_m: 0.5, under: "earth"))),
        (id: 3, name: "house-a", model: (file: "models/house-a.lvm", source: Some("art/house-a.vox"), palette: [(1, "oak"), (2, "daub"), (3, "thatch")])),
        (id: 4, name: "sconce",  model: (file: "models/sconce.lvm")),
        (id: 5, name: "Town",   list: (order: 0)),
        (id: 6, name: "Lanes",  edits: (file: Some("lanes.lve"))),
        (id: 10, name: "Sun",   sun: (azimuth: 250.0, elevation: -12.0)),
        (id: 11, name: "Air",   air: ()),
        // one house of 212: a template, so door, hinge and torches come with it
        (id: 4411, name: "Weaver's house", parent: 5, at: (2011.5, 64.0, 1987.25), turn: (37.0, 0.0, 0.0), from: "house-a.scene.ron",
            over: { "torch-door": (light: (radius_m: 6.0)) }),
        (id: 9001, name: "Weaver", at: (2013.0, 64.0, 1990.0), mesh: (asset: "folk/weaver.glb"), npc: (home: 4411)),
        (id: 70, name: "Simulation", physics: (), rubble: ()),
    ],
)
```
- The best town file of the three: the house is data, an override touches one field of one child, and `npc` reaches the simulation through `Upsert` and my spawner.
- Could not say: "Weaver's house is in the Town list and in the Mill Lane group". `parent` is both, and I get one.
- Could not say: "the Weaver lives in that house" from another file by name. Across files it is `4411`.
- Could not say: a winter or siege variant of the town. Nothing overrides a record except a save.
- Leaks: my kinds are bare words beside ten reserved ones. All authored edits are one `.lve`.

--- steps: harrowgate/scene.ron ---
```ron
(
    format: 1, name: "harrowgate", id: 0x686172726f773031,
    requires: ["harrow"],
    world: (seed: 1, depth: 8, far: None, block: 16, place_seed: 7),
    materials: File("materials.ron"),                    // look only; matter is in physics.ron, joined by name
    layers: [
        Generator(code: "flat", with: (top_m: 64.0, skin: "turf", skin_m: 0.5, under: "earth")),
        Placed(id: "town", models: [
            File(path: "models/house-a.lvm", palette: {"wood": "oak", "wall": "daub", "roof": "thatch"}),
            File(path: "models/sconce.lvm", palette: {}),
        ], by: Entities),
        Edits(id: "lanes", file: "lanes.lve"),
    ],
    sky: (sun: (azimuth_deg: 250.0, elevation_deg: -12.0), exposure: 1.0, wind: None),     // one sun, a block; the hour is my Rust
    definitions: File("effects.ron"),
    simulation: (physics: "physics.ron", sheet_liquid: None, plugins: [(code: "harrow.folk"), (code: "harrow.hours")]),
    entities: [
        (id: 4411, name: "weaver's house", has: { "Transform": (pos: (2010.0, 64.0, 1985.0), rot: (0.0, 0.3173, 0.0, 0.9483)), "Placed": (layer: "town", model: "house-a") }),
        (id: 4412, name: "torch by the weaver's door", has: { "Transform": (pos: (2013.1, 66.2, 1986.0)), "Light": (color: (1.0, 0.72, 0.38), intensity: 60.0, radius_m: 8.0), "Emitter": (effect: "torch flame") }),
        (id: 9001, name: "weaver", has: { "Transform": (pos: (2013.0, 64.0, 1990.0)), "Mesh": (asset: "folk/weaver.glb"), "harrow.Npc": (home: 4411) }),
    ],
)
```
- The palette map on the model reference is right, and the only such thing in the three.
- `pos` is the house's corner. A turn about a corner is not what I mean, so the pivot will have to change later.
- `house-a` is the file's stem.
- Moving a house returns `NeedsReopen`.
- Each save of `lanes.lve` changes the step-6 cache key.
- No template. A spawner could make the houses, but its entities are not saved.

=====================================================
GAME 2 - SPACE
Small procedural planets and asteroids, each its own generator and frame; ships as moving voxel bodies with interiors.

--- layers: kessler.scene.ron ---
```ron
#![enable(implicit_some)]
(
    format: 1, name: "kessler-belt", role: Scene,
    needs: ["drift"],
    layers: ["materials.defs.ron", "ships.defs.ron", "start.layer.ron"],
    // the only frame there is: one cube, corner at the origin, +Y up. I put the system's middle at (32768, 32768, 32768)
    world: (voxel_m: 0.0625, block: 16, place_seed: 1, near: (depth: 10), far: (voxel_m: 16.0, depth: 9)),
    models: { "drift:ship/kestrel": File("models/kestrel.lvm"), "drift:ship/mule": File("models/mule.lvm") },
    voxels: [
        // every planet and rock is a row in ONE generator's parameters: not an entity, not a frame, cannot move or turn
        (name: "system", is: Generator(kind: "drift:system", with: (seed: 99, bodies: [
            (kind: "rocky", at_m: (32768.0, 30000.0, 32768.0), radius_m: 2400.0, seed: 1, sea_m: 12.0),
            (kind: "ice",   at_m: (41000.0, 36000.0, 29000.0), radius_m: 900.0,  seed: 2),
            (kind: "belt",  at_m: (22000.0, 33000.0, 40000.0), radius_m: 5000.0, count: 4000, seed: 3),
        ]))),
        (name: "hulls", is: Placed(models: ["drift:ship/kestrel", "drift:ship/mule"], by: List)),    // only so a Body may be drawn from them
    ],
    sim: (tick_hz: 60.0, substeps: 4, gravity: (0.0, 0.0, 0.0), plugins: ["physics", "drift:wells", "drift:flight"]),
    entities: [ (id: "player.ship", name: "Kestrel", parts: { "Transform": (at: (32768.0, 32500.0, 32768.0), rot: Quat(0.0, 0.0, 0.0, 1.0)), "Body": (model: "drift:ship/kestrel") }) ],
)
```
--- entities: kessler.scene.ron ---
```ron
(
    format: 1,
    title: "Kessler belt",
    needs: ["drift"],
    uses: ["materials.scene.ron", "ships.scene.ron"],
    entities: [
        (id: 1, name: "World", world: (depth: 10, block: 16, lod_seed: 1, far: Some((voxel_m: 16.0, depth: 9)))),
        (id: 2, name: "System", generator: (kind: "drift.system", version: 1, seed: 99, params: (bodies: [
            (kind: "rocky", at_m: (32768.0, 30000.0, 32768.0), radius_m: 2400.0, seed: 1),
            (kind: "ice",   at_m: (41000.0, 36000.0, 29000.0), radius_m: 900.0,  seed: 2),
            (kind: "belt",  at_m: (22000.0, 33000.0, 40000.0), radius_m: 5000.0, count: 4000, seed: 3),
        ]))),
        // what I want and cannot write. The grammar has room (a place, a turn and a parent on anything); the kinds are singletons:
        // (id: 20, name: "Tethys", at: (41000.0, 36000.0, 29000.0), turn: (0.0, 0.0, 23.0), world: (depth: 7), generator: (kind: "drift.ice", version: 1, seed: 2, params: ())),
        (id: 30, name: "Sun", sun: (azimuth: 0.0, elevation: 20.0)),
        (id: 40, name: "kestrel", model: (file: "models/kestrel.lvm")),
        (id: 41, name: "kestrel", body_kind: (shape: Box(12, 12, 12), material: "hull")),       // a box or a ball: not the model
        (id: 50, name: "Player ship", at: (32768.0, 32500.0, 32768.0), turn: (90.0, 0.0, 15.0), body: (kind: "kestrel")),
        (id: 51, name: "Cockpit lamp", parent: 50, at: (0.0, 1.2, 3.0), light: (radius_m: 4.0)),    // will not ride the ship
        (id: 70, name: "Simulation", physics: (gravity: (0.0, 0.0, 0.0))),
    ],
)
```
--- steps: kessler/scene.ron ---
```ron
(
    format: 1, name: "kessler-belt", id: 0x6b6573736c657231,
    requires: ["drift"],
    world: (seed: 99, depth: 10, far: Some((voxel_m: 16.0, depth: 9)), block: 16, place_seed: 1),   // one seed, one frame, "no frame id"
    materials: File("materials.ron"),
    layers: [
        Generator(code: "drift.system", with: (bodies: [
            (kind: "rocky", at_m: (32768.0, 30000.0, 32768.0), radius_m: 2400.0, seed: 1),
            (kind: "ice",   at_m: (41000.0, 36000.0, 29000.0), radius_m: 900.0,  seed: 2),
            (kind: "belt",  at_m: (22000.0, 33000.0, 40000.0), radius_m: 5000.0, count: 4000, seed: 3),
        ])),
        Placed(id: "hulls", models: [File(path: "models/kestrel.lvm", palette: {})], by: Entities),
    ],
    sky: (sun: (azimuth_deg: 0.0, elevation_deg: 20.0), haze: (per_m_at_800m: 0.0, height_m: 1.0), exposure: 1.0, wind: None),   // a sky is required; space has none
    definitions: Here((effects: [])),
    simulation: (physics: "physics.ron", flow: false, sheets: false, sheet_liquid: None, plugins: [(code: "drift.wells"), (code: "drift.flight")]),
    entities: [
        (id: 1, name: "start", has: { "Transform": (pos: (32768.0, 32500.0, 32768.0)), "Camera": (yaw_deg: 90.0, pitch_deg: 0.0, fov_y_deg: 70.0, start: true) }),   // no roll
        (id: 2, name: "Kestrel", has: { "Transform": (pos: (32768.0, 32500.0, 32768.0), rot: (0.0, 0.0, 0.0, 1.0)), "Body": (kind: "kestrel") }),             // a box or ball from physics.ron
    ],
)
```
No design holds this game. The same three lines of planet parameters appear in all three files because the answer is the same: one registered generator, the whole system in Rust, planets that are not entities and cannot orbit or turn.
- The frame. `world` is singular in each design. The far cube runs from y = 0 upward with the near cube on its floor (main.rs:2522), so nothing under my system's floor is in any tree.
- Gravity. One vector, added to every body (physics.rs:1080). Wells are engine work, not a plugin.
- Ships. A 20 x 6 x 5 m hull is 2.46 million voxels, more than the body renderer's whole pool of 2,097,152 (voxel-engine/src/bodies.rs:30). It can only be drawn as a world prefab (bodies.rs:69-72), which is why "hulls" is a placement layer. Only "layers" names `Body (model:)`.
- Interiors. A crew standing in a moving ship, or digging into one, has no frame to stand in. Edits are world-frame layers.
- Nearest to right: "entities", where a place, a turn and a parent already sit on every entity, so a `world` with a transform is a kind to un-singleton and not a new document shape.
- Furthest: "steps", which says "no frame id" and requires a sky.
- Rule instances: "layers" keys them by a 3D corner. The other two use a 2D plot, which fails for an asteroid field.

=====================================================
GAME 3 - SURVIVAL SANDBOX
An endless procedural world, dug and built in for a hundred hours, saved and loaded.

--- layers: hearth.scene.ron ---
```ron
#![enable(implicit_some)]
(
    format: 1, name: "hearth", role: Scene,
    needs: ["hearth"],
    layers: ["materials.defs.ron", "blocks.defs.ron", "effects.defs.ron"],
    world: (voxel_m: 0.0625, block: 16, place_seed: 11, near: (depth: 10), far: (voxel_m: 16.0, depth: 9)),   // "endless" = the 65.5 km I can touch
    models: { "hearth:tree": Made(by: "hearth:trees", with: (kinds: 6, heights: 10)), "hearth:chest": File("models/chest.lvm") },
    voxels: [
        (name: "land",   is: Generator(kind: "hearth:overworld", with: (seed: 424242, sea_m: 96.0))),
        (name: "woods",  is: Placed(models: ["hearth:tree"], by: Rule(kind: "hearth:woods", with: (plot: 5)))),
        (name: "placed", is: Placed(models: ["hearth:chest"], by: List)),          // what the player sets down
    ],
    sim: (tick_hz: 60.0, substeps: 4, gravity: (0.0, -9.81, 0.0), plugins: ["physics", "rubble", "flow", "sheets", "hearth:rules"]),
    roles: { "sheet-liquid": "water" },
    extra: { "hearth": (drops: { "oak": "hearth:log", "granite": "hearth:cobble" }) },     // per-material game data has no home but here
    entities: [ (id: "spawn", name: "spawn", parts: { "Transform": (at: (32768.0, 131.7, 32768.0)), "View": (fov_deg: 75.0), "Spawn": () }) ],
)
// saves/slot1/save.layer.ron after 100 h:
// (format: 1, name: "slot1", role: Save, layers: ["../../scenes/hearth/hearth.scene.ron"], over_rev: "..", clock: (scene_s: 361202.0, step: 21672120),
//  voxels: [(name: "session", is: Edits(store: "session.edits"))], removed: { "woods": [(523104, 1552, 524000), ..] },
//  entities: [ .. ], state: { "sheets": "water.lvt", "liquid": "liquid.lvf", "hearth:inventory": "inv.bin" })
```
--- entities: hearth.scene.ron ---
```ron
(
    format: 1,
    title: "Hearth",
    needs: ["hearth"],
    uses: ["materials.scene.ron", "blocks.scene.ron", "effects.scene.ron"],
    entities: [
        (id: 1, name: "World", world: (depth: 10, block: 16, lod_seed: 11, far: Some((voxel_m: 16.0, depth: 9)))),
        (id: 2, name: "Land",  generator: (kind: "hearth.overworld", version: 3, seed: 424242, params: (sea_m: 96.0))),
        (id: 3, name: "Tree models", models: (kind: "hearth.trees", version: 1, prefix: "tree", params: (kinds: 6, heights: 10))),
        (id: 4, name: "Woods", rule: (order: 0, kind: "hearth.woods", version: 1, models: "tree/*", params: (plot: 5))),
        (id: 5, name: "chest", model: (file: "models/chest.lvm")),
        (id: 6, name: "Placed by the player", list: (order: 1)),
        (id: 7, name: "Authored edits", edits: ()),
        (id: 20, name: "Sun", sun: (azimuth: 140.0, elevation: 40.0)),
        (id: 50, name: "Spawn", at: (32768.0, 131.7, 32768.0), camera: (fov_deg: 75.0, start: true)),
        (id: 70, name: "Simulation", physics: (), liquids: (), rubble: (), sheets: ()),
        (id: 71, name: "Roles", roles: (sheet_liquid: "water", build: "cobble", pour: "water")),
    ],
)
// materials.scene.ron, where a game's own data rides on a definition:
//   (name: "oak", material: (id: 9, albedo: (0.13, 0.09, 0.06), hard_faces: true), matter: (density: 620.0), block: (hardness: 3, drops: "log")),
// saves/slot1/: save.ron (clocks, camera, every State entity, `removed` plots), run.lve (ONE file, all 100 h of edits), water.lvs
```
--- steps: hearth/scene.ron ---
```ron
(
    format: 1, name: "hearth", id: 0x6865617274683031,
    requires: ["hearth"],
    world: (seed: 424242, depth: 10, far: Some((voxel_m: 16.0, depth: 9)), block: 16, place_seed: 11),
    materials: File("materials.ron"),
    layers: [
        Generator(code: "hearth.overworld", with: (sea_m: 96.0)),
        Placed(id: "woods", models: [Generated(code: "hearth.trees", with: (kinds: 6, heights: 10))], by: Rule(code: "hearth.woods", with: (plot: 5))),
        Placed(id: "placed", models: [File(path: "models/chest.lvm", palette: {})], by: Entities),   // setting one down: NeedsReopen
    ],
    sky: (sun: (azimuth_deg: 140.0, elevation_deg: 40.0), exposure: 1.0, wind: None),
    definitions: File("effects.ron"),
    simulation: (physics: "physics.ron", settle: (after_s: 1.0, most: 8), flow: true, sheets: true, sheet_liquid: Some("water"), plugins: [(code: "hearth.rules")]),
    spawners: [(code: "hearth.spawn", with: (near_m: (32768.0, 32768.0)))],
    entities: [],
    extras: { "hearth": (drops: {"oak": "log", "granite": "cobble"}) },
)
// saves/slot1/save.ron as the design has it at step 5:
// (format: 1, scene: (name: "hearth", id: 0x.., world: 0x..), camera: (..), time_s: 361202.0, step: 21672120,
//  edits: "run.lve", removed: [], entities: [ /* sleeping bodies of named kinds */ ], despawned: [])
```
IS THE HUNDRED-HOUR SAVE WORKABLE? These are my sums on the persistence note's model, which is itself unmeasured.
- A spadeful is about 5 kB resident and 0.4 kB on disk.
- A felled 16 m tree is 0.11 MB to take out and 0.70 MB once written back, 81 kB on disk as voxels, about 80 B as "that instance is gone" plus a pose.
- A hundred hours of 60,000 spadefuls, 3,000 trees and 50 built houses is then about 0.3 + 2.4 + 0.2-0.5 GB resident and 24 + 243 + 1-15 MB on disk.
- With trees as records, the tree terms fall under 1 MB. That one record decides it.

By design:
- layers: workable, the only one. `removed` is in the format and `Masked` in the engine list, though its own text says digs keep writing voxels "until then". Region packs with dirty regions, registered state, inline grids for broken pieces. Still open: the whole session layer is resident, the dirty unit of 1,024 m is the player's whole base, the save pauses, there is no commit record across files, and a changed generator only earns a warning.
- entities: workable for tens of megabytes, then it degrades. `removed` is part of the stack, and the generator's version is pinned with mismatch refused, so I can keep v1 to v3 registered and old saves keep their ground. But `run.lve` is one file rewritten whole, the save is taken at rest, and anything moving is dropped.
- steps: not workable as planned at step 5. The edit layer, the camera and sleeping named bodies are saved; water, liquid books, broken pieces and removed trees are "later". Setting down a chest reopens the world.

"Endless" is not sayable in any of them: the tree refuses negative coordinates (stream.rs:1261) and none states that positions are in generator space.

=====================================================
HOW MY KINDS AND MY GENERATOR GET REGISTERED
- layers: `Registry::core()`, then my `register(&mut reg)`. `reg.pack("harrow")` answers `needs`. Then `generator(kind, CodeInfo, fn)`, `rule`, `models`, `maker`, `part::<T>()` (serde + Clone + Send, with NAME, KEPT and a `touched` hook), `plugin(name, fn)`, `state(name, save, load)`. These are plain fn pointers. I hash my own source for the fingerprint and raise `version` by hand. Parts have no version or migration in what I saw, and no road to the simulation.
- entities: `Packs::engine()`, `p.add(&MyPack)`. Trait objects GeneratorKind, RuleKind and ModelKind carry name, version, fingerprint, materials and make. `p.kinds.kind::<T>("name", version)` hands back the Kind to set class, home, dirty, migrate, refs, bounds. My plugin registers `spawners.on::<T>(..)` on the simulation side. T must also be Default. This is the fullest answer.
- steps: `Registry::with_builtin()`, then `generator`, `models`, `rule`, `field`, `table`, `spawner`, `services`, `plugin`, `component::<T>(name, class)`, `version(pack, fingerprint)`. A typed `Build` bag passes my generator's concrete type along. No per-kind version, and no stated way for my kind to reach the simulation.

WHAT EACH ASSUMES THAT IS ONLY TRUE OF AN ALPINE VALLEY
- layers:
  - There is a ground under every (x, z) and one way down (`on: Ground`, `Terrain::height_m(x, z)`).
  - The procedural world is nearly all of the world, so a cache of it alone is the cache.
  - Entities are a few dozen, all loaded, all live, so limits can be errors and lists rebuilt on change.
  - The sun stands still.
  - One content pack owns the material bytes.
  - Nothing but simulation bodies moves.
- entities:
  - One placed thing per plot of ground, hence the 2D key, and fields that are functions of (x, z).
  - Entities are "hundreds to thousands, all resident".
  - One file of hand edits is enough.
  - A content pack has an authoring function that can write every position.
  - The viewer's build and pour keys are roles of a scene.
- steps:
  - The scene already exists as code, so "every part is first a name" pays; for a new game it pays nothing.
  - There is exactly one sky, one seed, and one pack that answers for ground and water.
  - Entities are placed from the terrain at open.
  - Hand-made places can wait.
