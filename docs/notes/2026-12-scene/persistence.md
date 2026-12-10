# persistence

## Summary

All paths are under /home/jayden/Documents/LongVoxel. Read-only: nothing in the repository was built, run or changed. Sizes marked "model" come from two scratch scripts that copy the rule of EditLayer::set and deflate a candidate encoding (/tmp/claude-1000/s/403788284916/scratchpad/compact.py and /tmp/claude-1000/s/403788284916/scratchpad/tree.py); struct sizes are worked out from the layouts, not measured in the engine.

Nothing of a run is saved today. The only persistent data are the world cache (a derived tree: .cache/near_*.lvw 579 MB and far_*.lvw 353 MB for the default scene) and assets/physics.ron, which is read but can never be written (only Deserialize is derived). The alpine scene is code: source, 31 materials, 185 models, two placement rules, effects, tour and spawn are built in crates/voxel-app/src/main.rs and in alpine*.rs inside the engine crate.

A design needs three kinds of file with three lifetimes, never mixed:
- Scene (authored): a text manifest that names the world's layers (source kind, version, parameters, seed; placement rules; hand placements; stored voxels), the material table, models, environment, wind, weather, emitters, springs, cameras, initial bodies, joints and soft things; beside it binary region packs and model assets.
- Save (run-time): the run-time edit layer (digs, settled rubble, felled trees, voxel liquid), bodies, joints and soft things that have moved, sheets of water that are wet or taken, liquid bookkeeping, the camera, the clocks. It names the scene and the revision it was made over.
- Cache (derived, deletable): the .lvw trees, prefab subtrees, model LODs, coarse levels of stored voxels.
Never saved: gas grids, live particles, contact impulses, the physics chunk cache, lighting and picture history, snapshots, statistics.

The edit layer is the heavy part and is already a final-state store (not a journal), which is what a save wants. Its cost in memory: about 650 B for a 1 m block whose changed voxels are all one thing, about 4.76 kB once they differ, about 120 B (up to 1.1 kB with its index entries) for a shape of any size. Model results, memory today against deflated compact form: a 2.2 m blast 66 kB against 4 kB for the hole, and 0.93 MB against 10 kB for its 96 settled pieces (the rubble costs fourteen times the crater); a 12 m crater 120 B as a shape (5.6 MB if it were voxels); a felled tree 0.8 MB against 80 kB as voxels, or about 80 B if said as "that placement is gone" plus a posed instance; a 20 x 10 x 8 m house 3.3 MB (5-10 MB furnished) against 16-300 kB; a village 200-450 MB against 2-12 MB; a hand-sculpted square kilometre 6.8 GB against about 190 MB, or 5-80 MB as a height layer. A square kilometre edited by hand does not fit in memory in today's form.

Four facts of the code decide how stored edits can work:
1. Voxels changed one by one are ignored by cells larger than 1 m (edit.rs:1007-1010). By the tree's own rule that is beyond about 5 km at 1440p, not the 1.3 km of the pasted note (1.3 km is where cells become 1 m); the hand-built thing vanishes there and the untouched procedural ground shows instead. The far tree (beyond about 18 km) has no edits at all.
2. The whole layer is one in-memory map behind one RwLock, with private fields, no way to list it, no note of what changed since a point in time, and fill and raise walk every chunk key.
3. The streamer needs nothing new to take stored edits: Streamer::rebuild is the hook, and anything built in between is put right by it. It builds only tree 0 and puts rebuilds ahead of all other work.
4. The cache is keyed by a hash of the test scene's Rust files and a parameter string, and is built from the edited source: a world built with edits loaded would be cached under a key that does not mention them.

Stable identity is missing everywhere it will be needed: materials are bytes, models are positions in a Vec (and shift with --no-forest), entities are reused slots, effects are Vec indices, components are TypeIds. Materials and physics data are already matched by name, which is the pattern to extend.

## Items

### World frame, units and the two trees
- kind: authored (world block) + derived
- where: /home/jayden/Documents/LongVoxel/crates/voxel-engine/src/lib.rs:59; /home/jayden/Documents/LongVoxel/crates/voxel-engine/src/source.rs:9; /home/jayden/Documents/LongVoxel/crates/voxel-app/src/main.rs:29-30, 168, 2251-2252, 2443-2531; /home/jayden/Documents/LongVoxel/crates/voxel-engine/src/world.rs:1013, 1054; /home/jayden/Documents/LongVoxel/crates/voxel-engine/src/stream.rs:47-59, 1261
- detail: A voxel is 6.25 cm (VOXEL_SIZE_M). The near tree has depth 10: 4^10 voxels, a 65.536 km cube whose corner is the origin (the builder starts at [0,0,0]; locate_slot refuses negative origins). The far tree is a second source instance at 16 m voxels and depth 9, which is 4,194 km, with the near world centred in it by far_offset (the task text says 1,048 km; the code says 4,194). World positions are i64 voxels for content, f64 metres for bodies (physics.rs:141-144) and f32 metres for the camera (types.rs:133-138). The generation angle comes from the output height (main.rs:2272, 2313), so it belongs to the cache, not the scene.
- for a scene: A world block in the manifest: voxel size, near depth, far voxel size and depth, origin convention. Every binary file repeats voxel size and chunk edge in its header. Files hold i64 voxels or f64 metres, never f32. Leave room for more than one frame later (a space game): do not bake 'one cube at the origin' into ids.

### Procedural source: kind, parameters, seed
- kind: authored
- where: /home/jayden/Documents/LongVoxel/crates/voxel-engine/src/alpine.rs:962-988, 996, 1002-1032, 1035, 1056; /home/jayden/Documents/LongVoxel/crates/voxel-app/src/main.rs:169, 251, 2249, 2464-2467; /home/jayden/Documents/LongVoxel/crates/voxel-engine/src/alpine_place.rs:131
- detail: AlpineSource holds seed (u64, from --seed, default 1337), voxel_m, an origin offset, an optional carve rectangle, a trees flag, four octave sets built from constants in the constructor (base 45,000 m / 520 m / 4 octaves, mountains 12,000 / 2,250 / 11, detail 60 / 5 / 5, warp 4,000 / 450 / 3), mask_wavelength 30,000 and water_level 1152 m. It is constructed three times: for spawn and effects queries, as ground_only inside compose_all, and at 16 m for the far tree. Everything else in it is memo tables.
- for a scene: The scene names a source kind registered by the game ('alpine.ground'), its version, its seed and its parameters as data; it cannot hold the terrain. The engine makes the far instance itself. The source must give a fingerprint for the cache and promise the same voxels for the same (kind, version, parameters, seed), because every stored edit is a difference over it.

### Material table
- kind: authored; stable identity
- where: /home/jayden/Documents/LongVoxel/crates/voxel-engine/src/material.rs:33-63, 141-192; /home/jayden/Documents/LongVoxel/crates/voxel-engine/src/alpine.rs:10-49, 52-104; /home/jayden/Documents/LongVoxel/crates/voxel-sim/src/data.rs:182-209, 211-217; /home/jayden/Documents/LongVoxel/assets/physics.ron
- detail: One byte a voxel, id 0 is nothing, at most 255 materials. The alpine scene sets 31 by constant id and name; each is albedo, two variations, roughness, emission, four flags, absorb and f0 (48 bytes on the GPU). The physical side (phase, density, friction, restitution) is in physics.ron and is matched by name. Every stored voxel anywhere (edits, models, body shapes, the cache) is a raw id.
- for a scene: The manifest holds the table: stable name, id, properties. Every binary file that holds voxels carries its own small table of id to name, and a load remaps if the scene's table has changed. A material is never renumbered silently; one that is removed needs a stated replacement.

### Models (prefabs): 180 trees and 5 boulders
- kind: authored assets (generated by code today); derived tables
- where: /home/jayden/Documents/LongVoxel/crates/voxel-engine/src/alpine.rs:304-310, 340-345, 440-451, 760-786; /home/jayden/Documents/LongVoxel/crates/voxel-engine/src/alpine_place.rs:16-59, 136-139, 151; /home/jayden/Documents/LongVoxel/crates/voxel-engine/src/place.rs:127-133, 253, 962-964, 1239; /home/jayden/Documents/LongVoxel/crates/voxel-engine/src/world.rs:57-96, 1019; /home/jayden/Documents/LongVoxel/crates/voxel-engine/src/cache.rs:165-190
- detail: Tree models are 3 species x 15 height classes x 4 variants, grown at start from a fixed hash (not the world seed) with sin, cos, powf and exp (alpine.rs:480-551); a 16 m tree is a box of 8 x 17 x 8 one-metre blocks. Boulders are five VoxelModels from a closure. VoxelModel is a dense grid, one byte a voxel: a 20 x 10 x 8 m house as one would be 6.5 MB. A model is known only by its position: index in VoxelSource::prefabs is base_prefabs + layer.first + model, so boulders are 0-4 and trees 5-184, and with --no-forest the list is shorter. The shared subtrees (PrefabTable) are built with the world, live in a fixed range of the node array that streaming never edits, and are written into the cache file. ModelLod is built on first use.
- for a scene: Each model is an asset with a stable id and a content hash, referred to by id from placements, bodies and saves. Generated models should be baked to asset files (or at least hashed) since libm results are not promised bit-equal across machines. PrefabTable and ModelLod are derived and belong to the cache. Adding a model while the engine runs is not possible today.

### Placement rules: forest and boulders
- kind: authored (the rule); derived (each placement)
- where: /home/jayden/Documents/LongVoxel/crates/voxel-engine/src/place.rs:44-81, 1527-1551, 1574-1600, 1617-1648; /home/jayden/Documents/LongVoxel/crates/voxel-engine/src/alpine_place.rs:69-126, 150-179; /home/jayden/Documents/LongVoxel/crates/voxel-engine/src/alpine.rs:1064-1066
- detail: Scatter is plot size, model weights, seed, two boxed closures (density and ground height), sunk depth, whole_blocks and block. The boulder rule is plot 6, seed 0xB01D, sunk 6, with a density closure that reads the source's height, water level and forest density. The forest is a custom Placements that asks AlpineSource::tree_placement for each 6 m plot and gives a Stand for wide stretches; it lists trees up to 256-voxel cubes. A placement is a pure function of (rule, seed, plot), 32 bytes when listed, and exists nowhere.
- for a scene: The manifest names a rule kind, its version, seed, model set and numbers; closures become named fields the source offers ('height', 'forest_density', 'water_level'). One procedural instance is identified by (rule id, plot x, plot z), which is what a save needs to say 'this tree is gone'. A change to a rule's code moves every instance, so the rule's version is pinned like the source's.

### Hand-placed models
- kind: authored
- where: /home/jayden/Documents/LongVoxel/crates/voxel-engine/src/place.rs:29-42, 83-125, 856-883, 933-948
- detail: PlacementList exists: placements in a HashMap by 64-voxel cell. Placement is a model index and an i64 voxel corner: any voxel position is allowed, but only corners on whole instance blocks share the model's subtree; there is no rotation or scale. The list is fixed when Composed is built (with() consumes self, cells is private), and thread-local memos keyed by layer id are never invalidated, so nothing can be placed or removed while the engine runs. About 100-130 B in memory for a lone placement.
- for a scene: A list of (stable entity id, model id, position, later rotation and scale), 10-30 B each on disk; text while small, binary by region when there are many. Each is an entity an editor can select. Needs a placement layer that can change at run time and tell the streamer.

### The layer stack
- kind: authored
- where: /home/jayden/Documents/LongVoxel/crates/voxel-app/src/main.rs:2389-2407, 2443-2450; /home/jayden/Documents/LongVoxel/crates/voxel-engine/src/place.rs:896-910; /home/jayden/Documents/LongVoxel/crates/voxel-engine/src/edit.rs:759-778
- detail: Today: AlpineSource (ground only) under Composed (boulder rule, forest rule) under Edited, chosen by three flags (--no-placed, --scene-forest, --no-forest) that also go into the cache key (main.rs:2364-2377). Every reader of the world (the tree, physics, digs, liquids) reads through the top of the stack. Edited wraps any source, so two can be nested.
- for a scene: The manifest is this stack as data, the same for a procedural world (source plus rules), a hand-built one (empty base plus stored voxels and placements) and a hybrid (all of them). Recommended: two edit layers, the scene's authored one under the save's run-time one.

### Edit layer: voxels changed one by one
- kind: authored (scene layer) and save-game (run-time layer)
- where: /home/jayden/Documents/LongVoxel/crates/voxel-engine/src/edit.rs:54-58, 162-185, 226-238, 267-293, 356-378, 947-1013
- detail: 1 m blocks (16^3 voxels). EditChunk is a 512-byte bitmap of which voxels are changed, one material while they are all alike, and a boxed 4,096-byte array once they differ: 528 B, or 4,624 B. With the map entry, the level-0 index entry and the allocator it is about 650 B a uniform block and 4.76 kB a mixed one. So one lone voxel costs 650 B, two voxels of different materials in one block 4.76 kB, and a full block 0.16 to 1.16 B a voxel. An index of 11 levels notes every block of 16 x 4^level voxels that holds a change. A changed voxel is 'made this' or 'made nothing'; both are kept. Cells up to 1 m honour them (a cell is filled if any voxel was put in it, emptied only if all its voxels were taken); larger cells ignore them.
- for a scene: Stored by region, with the bitmap and one material byte per changed voxel, deflated: 16-260 B a block in the model against 650-4,760 B in memory. Needs coarse levels stored beside it for cells of 4 m and up, a material name table per file, a way to list and load the layer (fields are private), and a note of which regions changed since the last save.

### Edit layer: shapes
- kind: authored and save-game
- where: /home/jayden/Documents/LongVoxel/crates/voxel-engine/src/edit.rs:60-70, 157-160, 187-219, 393-423, 574-674
- detail: A ball (centre and radius as f64 voxels) or a box (i64 corners) made one material or nothing, kept as itself when its box is over 81^3 voxels (a ball of 2.5 m radius and up; a wall 20 x 8 x 0.25 m is below it and is written voxel by voxel). Op is about 120 B plus up to eight index entries, whatever its size. Shapes apply oldest first and single voxels lie over all of them; a new shape forgets the single voxels and older shapes it wholly covers, so the layer is a final state, not a history. Membership is a float comparison (holds, edit.rs:91-96).
- for a scene: An ordered list: kind, material, geometry bit-exact (never rounded: a centre off by one unit in the last place moves rim voxels), optional top. 30-60 B each. Dead ones are dropped on save and indices remapped. Each needs a sequence number once regions can be unloaded, so a region loaded later can have newer shapes applied to its single voxels.

### Edit layer: rising fills and changes afoot
- kind: save-game (fills); transient (afoot)
- where: /home/jayden/Documents/LongVoxel/crates/voxel-engine/src/edit.rs:193-196, 676-738, 765-803; /home/jayden/Documents/LongVoxel/crates/voxel-sim/src/fluid.rs:68-90, 153-200
- detail: A shape may be made only up to a height (Op.top) that rises: a crater filling with a lake's water. Flow keeps for each such flood the op's index, centre, radius, level, top and head. Separately Edited keeps a list of boxes where a dig running on its own thread has not yet been told to the simulation; nothing settles into the world there meanwhile.
- for a scene: Op.top is saved with the shape; the flood records go in the save and refer to the op by its saved sequence number, not its Vec index. The afoot list is never saved: a save waits until it is empty.

### Rubble and felled trees written back into the world
- kind: save-game (they are edits by then)
- where: /home/jayden/Documents/LongVoxel/crates/voxel-sim/src/rubble.rs:1-33, 294-390, 476-491, 680-707; /home/jayden/Documents/LongVoxel/crates/voxel-app/src/scene_sim.rs:25-37, 734, 822-839
- detail: A dig takes a ball out (fill_sphere), then removes whatever it cut loose voxel by voxel (layer.set(p, 0) for every solid and slight voxel of a tree), and each piece or tree that comes to rest is written back with layer.set voxel by voxel. Pieces are 8^3 voxels, up to 24, 96 or 240 a dig. Model: 96 pieces at rest are 218 blocks, 193 of them mixed, 0.93 MB; a 16 m tree taken out is 168 uniform blocks, 0.11 MB; written back lying it is 179 blocks, 143 mixed, 0.70 MB. Thirty blasts across the forest fell 68-71 trees.
- for a scene: They need nothing of their own at first: they are in the run-time edit layer. They are also the best case for records in place of voxels: 'placement (rule, plot) is gone' (about 16 B against 34 kB deflated) and 'model M lies at this pose with this cut' (about 64 B against 47 kB), once placement can turn a model.

### World cache (.lvw)
- kind: derived (never part of a scene or a save)
- where: /home/jayden/Documents/LongVoxel/crates/voxel-engine/src/cache.rs:17-23, 31-70, 103-119, 143-212, 216-260, 282-359, 386-447; /home/jayden/Documents/LongVoxel/crates/voxel-app/src/main.rs:346-423, 2364-2378, 2409-2434, 2468-2472
- detail: One file per tree kind and parameter string, the last two kept. Layout: seven u64 (magic, key, root size, counts), the prefab table (20 B a block), the lengths of all pieces, then the pieces: nodes split into masks, child addresses as differences, and the rest, each deflated at level 1 in pieces of 2^19 nodes; materials and normals likewise. The whole file is read into memory, then inflated on all cores. The key is FNV of a fingerprint (the text of alpine.rs, alpine_place.rs, place.rs, noise.rs, world.rs, material.rs, source.rs) and a string such as 'alpine|near|seed=..|depth=..|gen=..|pos=..|placed'. It is a tree cut for one camera position; it cannot be read by region. On disk now: 579 MB near, 353 MB far, and 10.8 and 28.7 MB for the quick-start ones. The comment beside MAGIC says v7 and the constant ends in 0008.
- for a scene: The key must come from the scene: source fingerprint, parameters, rules, model hashes, material table, authored-layer revision, tree format version. It must be built from the authored world only and never hold run-time edits. A save that resumes elsewhere than the spawn uses the spawn's cache and lets the streamer make up the difference (as --view-pos does).

### Streamed tree, GPU buffers and the far tree
- kind: derived
- where: /home/jayden/Documents/LongVoxel/crates/voxel-engine/src/stream.rs:1-24, 814-869, 1059-1070, 1204-1251, 2088-2109; /home/jayden/Documents/LongVoxel/crates/voxel-engine/src/world.rs:110-115, 261-306; /home/jayden/Documents/LongVoxel/crates/voxel-app/src/main.rs:2464-2467, 2517-2523, 2621-2678; /home/jayden/Documents/LongVoxel/crates/voxel-engine/shaders/trace.comp:209-213
- detail: The streamer holds the whole node array (16 B a node plus 2 B normal) in memory and on the GPU and keeps it cut for the camera by the builder's own rule, generating from the source on worker threads; nothing is read from disk after the start. rebuild(tree, lo, hi) queues what the tree holds of a box to be built again ahead of all other work. Every call in the app passes tree 0. The far tree's source is a bare AlpineSource, not wrapped by Edited, and rays hand over to it at about 18 km.
- for a scene: Nothing is saved. A load of stored edits is: put them in the layer, then rebuild the boxes. The far tree needs an overlay of its own in far units for anything stored to be seen beyond the hand-over.

### Physics definitions and the body library
- kind: authored
- where: /home/jayden/Documents/LongVoxel/assets/physics.ron; /home/jayden/Documents/LongVoxel/crates/voxel-sim/src/data.rs:16-33, 37-47, 65-74, 109-157, 160-171, 211-263; /home/jayden/Documents/LongVoxel/crates/voxel-app/src/scene_sim.rs:41-49
- detail: Already text (RON): tick rate, sub-steps, gravity, materials by name, bodies by name (a box or a ball of one material), liquid limits, soft kinds, gas kinds. Parsed with deny_unknown_fields and defaults; a copy is compiled in and used when the file is absent. The path 'assets/physics.ron' is relative to the working directory. The library gives each kind an index in BTreeMap order of its name, so adding a kind renumbers the rest.
- for a scene: Becomes part of the scene (or a file it names). Bodies are referred to by kind name, never by index. Needs a format version and Serialize so an editor can write it.

### Rigid bodies
- kind: authored (those a scene starts with) + save-game
- where: /home/jayden/Documents/LongVoxel/crates/voxel-sim/src/physics.rs:111-175, 206-229, 1342-1370; /home/jayden/Documents/LongVoxel/crates/voxel-sim/src/shape.rs:8-55; /home/jayden/Documents/LongVoxel/crates/voxel-app/src/scene_sim.rs:25, 1315-1331; /home/jayden/Documents/LongVoxel/crates/voxel-engine/src/bodies.rs:23-28, 48-72
- detail: Five components: RigidBody (Arc of the shape, model index, Cut: 32 B), Pose (f64 position of the centre of mass and a quaternion: 48 B), PrevPose (48 B), Velocity (24 B), Sleep (8 B): 160 B, about 220 B with the sparse sets. The shape is shared per kind: the grid, mass, centre of mass, inertia, surface points, volume samples (about 10-14 kB). At most 2,400 are stepped and 4,096 drawn. Today they come only from flags and keys (--bodies, G, H).
- for a scene: Scene: stable id, kind name, pose, optional velocity. Save: id, pose, velocity unless asleep, asleep flag and still time, cut: 60-100 B, at most about 0.25 MB. PrevPose is the pose at load. Asleep must be saved, or every stack wakes at once on load. The shape is rebuilt from the kind.

### Rubble and Fallen markers; shapes made at run time
- kind: save-game
- where: /home/jayden/Documents/LongVoxel/crates/voxel-sim/src/rubble.rs:45-50, 69-92, 280-292; /home/jayden/Documents/LongVoxel/crates/voxel-app/src/scene_sim.rs:287-345, 382-396, 422-441, 462, 571-577, 1422-1445
- detail: A piece broken off carries Rubble (seconds asleep) and a shape of up to 8^3 voxels held in one of up to 512 run-time model slots that are reused in turn; its model number is library length plus slot. A tree come down carries Fallen (prefab index, timers, stage 0-2, the pose it last stirred at) and model PREFAB_BASE + prefab. Stage 1 means a thread is working out its voxels.
- for a scene: A saved piece carries its own grid (3 B of size and up to 512 B, far less run-length coded), not a slot number; at most about 0.26 MB. A saved fallen tree carries the model's stable id, pose, velocity, cut, and stage 0 (stage 1 work is begun again). The simplest first save lets them settle or drops them, but a save in the middle of a blast then loses them.

### Joints
- kind: authored + save-game
- where: /home/jayden/Documents/LongVoxel/crates/voxel-sim/src/joints.rs:24-77, 79-112; /home/jayden/Documents/LongVoxel/crates/voxel-app/src/scene_sim.rs:1197-1255
- detail: An entity of its own with one component: kind (ball, hinge, fixed, rope, rod, spring with its numbers), the two bodies as Entity values (the second may be the world), anchors in each body's own axes (the world anchor in f64 metres), hinge axes, rest rotation, breaking force, collide flag, limits, motor, and four private accumulators from the last sub-step. About 176 B. The bridge key makes up to 60 planks and two joints an end of each.
- for a scene: The two bodies by stable id. About 120 B. The accumulators are not saved (a slight jolt on load). A joint that broke is simply absent from the save.

### Soft bodies
- kind: authored + save-game
- where: /home/jayden/Documents/LongVoxel/crates/voxel-sim/src/soft.rs:30-97, 99-131, 138-200; /home/jayden/Documents/LongVoxel/crates/voxel-app/src/scene_sim.rs:1176-1190
- detail: One component, SoftBody: points (position, previous position, velocity, inverse mass: 64 B), links (two indices, rest length, give: 16 B), pieces (the model riding on four or eight points, with two poses: about 170 B), kind, model. Links and pieces are private and made only by two constructors, cloth and lump; rest lengths are taken from the starting positions; which points are held is a closure. A cloth of 8 x 12 tiles is 117 points, 594 links, 96 pieces, about 33 kB.
- for a scene: Scene: kind name, constructor and its numbers (corner, directions, counts, a mask of held points). Save: position and velocity of each point (36 B a point: 4.2 kB for that cloth) and asleep. The body does not keep what it was built from, so it needs a way to give and take its state.

### Gases
- kind: transient (the grids); authored (kinds, and anything that keeps emitting)
- where: /home/jayden/Documents/LongVoxel/crates/voxel-sim/src/gas.rs:37-50, 68-93, 125-151, 166-195, 219-246, 673-726; /home/jayden/Documents/LongVoxel/crates/voxel-app/src/scene_sim.rs:116-141; /home/jayden/Documents/LongVoxel/crates/voxel-app/src/main.rs:2605-2614
- detail: A puff is an entity with a grid of 48 x 40 x 48 cells: density, heat, an open or filled byte and a scratch pair, 17 B a cell, 1.57 MB a puff, at most 128 puffs (200 MB). Smoke loses 7% a second, dust 16%, steam 45% (physics.ron). The wind they drift on, the sun and the eye are resources set by the app from the scene's wind and environment.
- for a scene: Not saved: a load a minute later would show none of it anyway. What must persist is the cause: a smoke pot or a fire is an emitter entity in the scene that lets gas out again. GasWind and GasSun are derived from the scene's wind and sun.

### Sheets of water, and springs
- kind: save-game (tiles); authored (springs, configuration)
- where: /home/jayden/Documents/LongVoxel/crates/voxel-sim/src/sheet.rs:57-59, 74-188, 190-291, 447-493, 2282-2341, 2374-2410, 2481, 3151-3176; /home/jayden/Documents/LongVoxel/crates/voxel-app/src/scene_sim.rs:177-184, 376
- detail: Not entities: one resource, Sheeted. A tile is 64 x 64 cells of a metre with five f32 arrays (ground, depth, carry, surface, the world's own level), two flux arrays, and bitmaps for held and cut: about 116 kB. The test lake lies in 231 tiles (27 MB); at most 1,024 are kept. A tile is keyed by its position in tiles. Springs are a list of (place, cubic metres a second, amount still to pour), made only by the U key. Books of cubic metres given, taken, soaked, poured, lost are kept. The ground under a tile is found from the world on other threads.
- for a scene: Scene: springs as entities (place, rate), SheetConfig. Save: for each tile that is wet or taken, its key, depths (16 kB raw; as millimetres in u16 and deflated about 0.5-3 kB), the held and cut bitmaps and what it has lent; the books; each spring's remainder. Ground, surface and the world's level are found again. Flux is optional: without it a wave in flight is still water after a load. A drained lake that is not saved comes back full while its breach stays dug.

### Voxel liquid
- kind: save-game (the voxels are edits) + bookkeeping
- where: /home/jayden/Documents/LongVoxel/crates/voxel-sim/src/fluid.rs:1-23, 40-76, 136-142, 405-412; /home/jayden/Documents/LongVoxel/crates/voxel-sim/src/data.rs:65-91; /home/jayden/Documents/LongVoxel/crates/voxel-sim/src/voxels.rs:48-54
- detail: Liquid that moves a voxel at a time is written in the edit layer, so it is saved with the edits. Flow also keeps the set of voxels that may still move, a map of every voxel that ran out of a body the world gives with the height of that body's surface (up to most_made, 2,097,152 entries: tens of megabytes at the cap), a count of what was made, and the floods. Whether liquid is the world's own or was put there is decided by whether the edit layer has changed the voxel (fluid.rs:190).
- for a scene: Save the fed map (delta-coded by region, a few bytes a voxel), the made count and the floods. The awake set can be found again by calling disturbed over each loaded region that holds liquid. With two edit layers, water in the authored layer counts as the world's own, which is what an authored pond needs.

### Simulation caches and bookkeeping
- kind: derived / transient
- where: /home/jayden/Documents/LongVoxel/crates/voxel-sim/src/voxels.rs:29-66, 82-102, 509; /home/jayden/Documents/LongVoxel/crates/voxel-sim/src/physics.rs:97-109, 825; /home/jayden/Documents/LongVoxel/crates/voxel-sim/src/runner.rs:17-61, 81-83; /home/jayden/Documents/LongVoxel/crates/voxel-sim/src/rubble.rs:136-161
- detail: WorldVoxels is a cache of up to 131,072 blocks asked of the source (a mixed one is 5,120 B). Scratch holds contact impulses remembered between steps. PhysStats, GasStats, SheetStats, Census are counters. Snapshot is what the renderer is shown: two poses a body, the gas grids about the eye, the sheet tiles. Grounds, Shown and the armers' queues are working state.
- for a scene: None of it is saved. After a load WorldVoxels starts empty, and physics, soft bodies, gases, sheets and flow are told of every loaded region as Change::apply tells them of a dig (scene_sim.rs:254-283).

### Time
- kind: save-game
- where: /home/jayden/Documents/LongVoxel/crates/voxel-sim/src/app.rs:17-31; /home/jayden/Documents/LongVoxel/crates/voxel-sim/src/runner.rs:107-127; /home/jayden/Documents/LongVoxel/crates/voxel-app/src/viewer.rs:917; /home/jayden/Documents/LongVoxel/crates/voxel-engine/src/types.rs:188-190; /home/jayden/Documents/LongVoxel/crates/voxel-engine/src/renderer.rs:1254
- detail: Two clocks. The simulation's is a step count times a fixed dt, and it slips when a step runs late. The picture's is seconds of wall time since the viewer started; rain, gust phase and every emitter are functions of it. The sun does not move: there is no time of day.
- for a scene: A save holds the step count and the scene clock as f64. A scene may give a starting time. If a time of day comes, it is an authored value plus this clock.

### Entity identity in the ECS
- kind: identity
- where: /home/jayden/Documents/LongVoxel/crates/voxel-sim/src/ecs.rs:19-33, 37-43, 169-178, 203-234; /home/jayden/Documents/LongVoxel/crates/voxel-sim/src/runner.rs:19-20, 85-137; /home/jayden/Documents/LongVoxel/crates/voxel-sim/src/physics.rs:1358-1359
- detail: An entity is a slot index and a generation; a slot is reused when its entity goes. Components are kept by TypeId with nothing to derive, so a component has no name, no version and no way to be written. Resources likewise. The world lives on the simulation's thread and is reached only by sending a job; the renderer sees the snapshot, where a body's id is its slot index. No entity has a name, a general transform, a parent or a tag. Cameras, the sun, wind, clouds, emitters and springs are not entities.
- for a scene: Every authored and saved entity needs a u64 id that is never reused, kept as a component and mapped to the run-time Entity at load. Every component kind that is saved needs a registered name, a version, a reader and a writer, and a class (authored, run-time, never saved). The authored scene is a document that is spawned into the world, so that play does not alter it.

### Environment: sun, air, exposure
- kind: authored
- where: /home/jayden/Documents/LongVoxel/crates/voxel-engine/src/atmosphere.rs:14-48; /home/jayden/Documents/LongVoxel/crates/voxel-app/src/main.rs:189-192, 2600-2604
- detail: Six numbers: direction to the sun (from --sun-az 125 and --sun-el 34), angular radius 0.012, intensity 1.75, haze 1.1e-5 at 800 m, haze height 1,400 m, exposure.
- for a scene: One entity or one block in the manifest. Local lights, when they come, are entities of the same sort.

### Wind, wind zones, clouds and the weather's particles
- kind: authored
- where: /home/jayden/Documents/LongVoxel/crates/voxel-engine/src/effects.rs:9-134, 377-401; /home/jayden/Documents/LongVoxel/crates/voxel-engine/src/alpine_effects.rs:11-60
- detail: Wind is direction, strength, gust length, gust speed and reach. Up to two wind zones (centre, radius, how much harder) and two clouds (base, radius, height, colour, cell size, light let through, veil, seed). Particle kinds are a formula of place and time (rain); a particle zone is a cylinder that names a kind by its index. The alpine scene places its storm at a fixed offset from the spawn point and at the height of the ground found there.
- for a scene: All plain data, each an entity with a position. Kinds are referred to by name. Offsets from the spawn become world positions when the scene is written; the lookup of the ground is the editor's work.

### Particle effects and emitters; live particles
- kind: authored (effects, emitters); transient (particles)
- where: /home/jayden/Documents/LongVoxel/crates/voxel-engine/src/effects.rs:136-375, 403-408; /home/jayden/Documents/LongVoxel/crates/voxel-engine/src/particles.rs:56-85
- detail: A ParticleEffect is about forty plain fields and may name two other effects by index (on_hit, on_end). An Emitter is an effect index, a position in f64 metres, a scale, and how far it follows the camera. At most 32 effects. Live particles are 64 B each in a pool of 131,072 on the GPU; bursts are events.
- for a scene: Effects are named assets; emitters are entities that name an effect. The pool and bursts in flight are never saved.

### Camera, spawn and the tour
- kind: authored (spawn points, shots) + save-game (where the player is)
- where: /home/jayden/Documents/LongVoxel/crates/voxel-engine/src/types.rs:132-149; /home/jayden/Documents/LongVoxel/crates/voxel-app/src/main.rs:2271-2292, 2330-2340, 2732-2734; /home/jayden/Documents/LongVoxel/crates/voxel-engine/src/alpine_effects.rs:545-679
- detail: The camera is an f32 position, yaw, pitch and a field of view fixed at 60 degrees. With no --pos the spawn is found by scoring 29 x 29 places about the world's middle for forest and height, and set 24 m over the ground. The same point is the cache's build anchor. The tour is eight stops (caption, place, direction, stay, walk, turn, on foot) computed from the spawn and the ground.
- for a scene: Spawn points and cameras are entities with f64 positions; the tour is a list of shots. A save holds the player's camera. The search for a good spawn is a tool that writes a position, not something done at every start.

### Game rules that live in the app
- kind: authored by the game (code today)
- where: /home/jayden/Documents/LongVoxel/crates/voxel-app/src/scene_sim.rs:23-37, 99-125, 431-455; /home/jayden/Documents/LongVoxel/crates/voxel-app/src/viewer.rs:326-444; /home/jayden/Documents/LongVoxel/crates/voxel-app/src/main.rs:32-158
- detail: What a dig throws up and which gases it lets out by radius, how many pieces and whole trees may be bodies, piece size, the search limits for what comes loose, and the keys (F 0.6 m, R 2.2 m, X 12 m, T rock, Y water, K bridge, L cloth, O jelly, M smoke, U spring). Over a hundred command-line flags set up tests.
- for a scene: Not scene state. They are the test game's systems and tuning; a scene may carry tuning data for them, but a save holds only their results.

### Settings, switches and the renderer's memory
- kind: not scene (user settings; transient)
- where: /home/jayden/Documents/LongVoxel/crates/voxel-app/src/viewer.rs:28-77; /home/jayden/Documents/LongVoxel/crates/voxel-app/src/governor.rs; /home/jayden/Documents/LongVoxel/crates/voxel-engine/src/renderer.rs:27-65; /home/jayden/Documents/LongVoxel/crates/voxel-engine/src/place.rs:870-874, 1553-1557
- detail: Resolution, the share of the picture traced, the frame-rate floor, light budget, fullscreen; 141 distinct LV_ environment switches across the three crates. The lighting cache (2^24 slots), picture history, depth pyramid and the per-thread memo tables of the source and the placement layer are working memory.
- for a scene: A user settings file apart from scenes and saves. Nothing of the renderer's memory is saved.

### Sizes in memory today, per unit
- kind: measure (worked out from layouts)
- where: /home/jayden/Documents/LongVoxel/crates/voxel-engine/src/edit.rs:162-171, 188-199, 226-238, 650-667; /home/jayden/Documents/LongVoxel/crates/voxel-app/Cargo.toml (mimalloc); /home/jayden/Documents/LongVoxel/crates/voxel-sim/src/sheet.rs:199-291; /home/jayden/Documents/LongVoxel/crates/voxel-sim/src/gas.rs:167-195
- detail: Edit block, changed voxels all alike: 528 B struct, about 650 B with map entry, index entry and allocator. Edit block, mixed: about 4.76 kB. Shape: about 120 B, 0.25-1.1 kB with index entries. Listed placement: 32 B, about 100-130 B alone in its cell. Body: about 220 B plus a shared shape of 10-14 kB. Joint: about 176 B. Cloth of 96 tiles: about 33 kB. Gas puff: 1.57 MB. Sheet tile: about 116 kB. Physics chunk cache: up to 131,072 blocks, 5.1 kB each when mixed. Node of the tree: 18 B.
- for a scene: The edit layer is the only one of these that grows without bound with authored content; the rest are capped by constants.

### Sizes by case: memory today against compact disk form
- kind: measure (model, see summary)
- where: /tmp/claude-1000/s/403788284916/scratchpad/compact.py; /tmp/claude-1000/s/403788284916/scratchpad/tree.py; /home/jayden/Documents/LongVoxel/crates/voxel-app/src/viewer.rs:400-411; /home/jayden/Documents/LongVoxel/crates/voxel-engine/src/edit.rs:157-160, 578-591
- detail: Spadeful (F, 0.6 m): 8 blocks, 5 kB; 0.4 kB on disk. Blast (R, 2.2 m, below the shape limit so voxel by voxel): 101 blocks, 66 kB; 3.9 kB. Its 96 pieces at rest: 218 blocks (193 mixed), 0.93 MB; 9.7 kB. Great blast (X, 12 m): one shape, 120 B (as voxels it would be 8,669 blocks, 5.6 MB); about 40 B; its up to 240 pieces about 2.3 MB; about 25 kB. A felled 16 m tree: 0.11 MB to take out and 0.70 MB written back; 34 + 47 kB as voxels (needles barely compress: 4-6 bits a voxel), about 80 B as two records. So a great blast in forest with three trees is about 4.7 MB in memory and about 270 kB on disk as voxels or about 25 kB with records. House 20 x 10 x 8 m (walls, two floors, roof, partitions, beams, windows; 1.09 million voxels): 1,005 blocks (636 mixed), 3.3 MB; 16 kB for that regular model; a furnished, irregular one I estimate at 1,500-2,500 blocks, 5-10 MB and 50-300 kB. Village of 40 such houses with lanes, walls and props (60-100 thousand blocks): 200-450 MB; 2-12 MB as unique voxels, 1-3 MB if the houses are eight models placed. One square kilometre sculpted by hand (model: a 32 x 32 m patch moved up to 1.5 m, grass over earth, times 977): 1.9 million blocks, 6.8 GB; about 190 MB at deflate level 6 and about 300 MB at level 1; rougher ground perhaps twice that; as a height-difference layer 5-80 MB.
- for a scene: A hand-built house or village fits in memory as it is. A hand-edited square kilometre does not. Settled rubble and felled trees dominate a play session's edits, not the craters.

### Compact form on disk for stored voxels
- kind: proposal (the form the model measured)
- where: /home/jayden/Documents/LongVoxel/crates/voxel-engine/src/edit.rs:162-171, 226-238; /home/jayden/Documents/LongVoxel/crates/voxel-engine/Cargo.toml (flate2); /home/jayden/Documents/LongVoxel/crates/voxel-engine/src/cache.rs:88-101
- detail: Per 16 m sub-block (256 voxels a side, level 2 of the layer's own index), blocks sorted by key; each block is a 3-byte local key, a flag byte (all 4,096 changed; all one material), the 512-byte bitmap unless all changed, then one material byte if uniform or one byte per changed voxel in x, y, z order; the sub-block deflated on its own so it can be read alone. Header: magic, version, voxel size, block edge, the material name table, the sequence number of the newest shape applied, a content hash. Shapes in an ordered list beside it. flate2 is already a dependency; zstd would be a new one.
- for a scene: This is a fallback that can hold anything. Shapes kept as shapes, removed placements, posed instances and height layers each say the same thing in tens of bytes and should take over case by case.

### What of a huge world must be cut into regions on disk
- kind: proposal
- where: /home/jayden/Documents/LongVoxel/crates/voxel-engine/src/edit.rs:54-58, 230, 240-249, 650-667; /home/jayden/Documents/LongVoxel/crates/voxel-engine/src/world.rs:110-115; /home/jayden/Documents/LongVoxel/crates/voxel-engine/src/place.rs:83-90; /home/jayden/Documents/LongVoxel/crates/voxel-sim/src/sheet.rs:57-58, 199-201
- detail: By the tree's rule at 1440p and 60 degrees (pixel angle 0.000802): true voxels are sampled within 312 m of the camera, 25 cm cells to 1.25 km, 1 m cells to 5.0 km, 4 m cells to 20 km. So full stored voxels are wanted only within about 300 m, and each coarser level is at most 1/64 of the one below. Cut by region: stored voxel blocks with their coarse levels; shapes once there are very many (bucketed at the level whose block is at least the shape's width, as keep() already does); hand placements; positioned authored entities; sheet tiles (already tiles of 64 m); the liquid's fed map. Kept whole and always in memory: the manifest, the material and model tables, global entities, the region directory, and the coarse levels.
- for a scene: Region keys should be a level of the edit layer's own index (blocks of 16 x 4^level voxels), for instance packs of 256 m or 1,024 m holding 16 m sub-blocks, so that the existing index answers 'is anything stored here' and a pack's coarse levels can be read without its voxels. Grid constants go in every header. A fully edited 65 km world is out of reach in any form (about 190 MB a square kilometre).

### How stored edits meet the streamer and the cache
- kind: proposal
- where: /home/jayden/Documents/LongVoxel/crates/voxel-engine/src/stream.rs:633-635, 1059-1070, 1217-1225, 2088-2109; /home/jayden/Documents/LongVoxel/crates/voxel-engine/src/edit.rs:762, 813-818, 855-860, 951; /home/jayden/Documents/LongVoxel/crates/voxel-app/src/main.rs:2412-2434; /home/jayden/Documents/LongVoxel/crates/voxel-app/src/scene_sim.rs:254-283; /home/jayden/Documents/LongVoxel/docs/notes/2026-12-physics/source-release.txt:49, 407, 439
- detail: The streamer asks the source and never the disk, so a store that pages has three duties. First, answer coarse cells from levels that are always in memory, so far blocks need no reading. Second, read sub-blocks ahead of the camera and, when one arrives after the tree was built there, put it into the layer and call rebuild over Edited::reach of its box; the streamer already promises that what was built in between is put right. The simulation must be told of the same box as a dig tells it. Third, never hold the layer's write lock while decoding: a region is prepared off the lock and put in whole. A rebuild goes ahead of all other streaming work and builds whole subtrees for a large box, so a mass load must be spread out, nearest first. The cache is built today from the Edited source, both at start and in the background build after a quick start, under a key that knows nothing of edits; the December notes record that a dig during the background build is cached as the pristine world.
- for a scene: Cache key from the scene and its authored-layer revision; cache built from the authored world; the save's run-time layer applied after loading by rebuild. The existing --stream-test with --edit-test (main.rs:1478-1530) already checks that a streamed tree with edits equals a fresh build and is the test a loader should pass.

### The hybrid case: hand-built areas over a procedural world
- kind: proposal / requirements
- where: /home/jayden/Documents/LongVoxel/crates/voxel-engine/src/source.rs:1-7, 126-151; /home/jayden/Documents/LongVoxel/crates/voxel-engine/src/edit.rs:872-879, 923-945, 1007-1010; /home/jayden/Documents/LongVoxel/crates/voxel-engine/src/place.rs:1371-1374; /home/jayden/Documents/LongVoxel/crates/voxel-app/src/scene_sim.rs:859-871; /home/jayden/Documents/LongVoxel/crates/voxel-sim/src/voxels.rs:50-54
- detail: Seven needs. 1: a base that gives the same voxels every time for a pinned (kind, version, parameters, seed). 2: authored layers stored by region over it. 3: a way to keep a rule's trees and boulders out of an authored area; today the only way is to take every voxel of each tree away (0.11 MB a tree). 4: a mark that authored ground is ground: grounded() says nothing put by an edit is ground, so a sculpted hill is a thing that can come loose when undermined. 5: what is inside: stored voxels are literal, so a raised hill must be stored solid or be a height layer that answers buried(). 6: coarse views, or the area vanishes beyond about 5 km and the old terrain shows; and an overlay for the far tree. 7: authored standing water must count as the world's own, not as liquid that was poured and runs off.
- for a scene: The manifest's layer stack plus: exclusion volumes as entities, a ground flag on a layer or a shape, a height-layer kind for sculpting, coarse levels in the region packs, and the two-layer split so authored water is under the run-time layer.

### What must keep a stable identity
- kind: identity
- where: /home/jayden/Documents/LongVoxel/crates/voxel-engine/src/material.rs:141-165; /home/jayden/Documents/LongVoxel/crates/voxel-engine/src/source.rs:22-29; /home/jayden/Documents/LongVoxel/crates/voxel-engine/src/place.rs:31-34; /home/jayden/Documents/LongVoxel/crates/voxel-sim/src/physics.rs:114-116; /home/jayden/Documents/LongVoxel/crates/voxel-sim/src/rubble.rs:72-73; /home/jayden/Documents/LongVoxel/crates/voxel-sim/src/ecs.rs:29-33; /home/jayden/Documents/LongVoxel/crates/voxel-engine/src/effects.rs:67-69, 285-286, 339-341; /home/jayden/Documents/LongVoxel/crates/voxel-sim/src/gas.rs:119-122
- detail: Materials: a name for good, with the byte id fixed per scene and a name table in every voxel file. Models: an id and a content hash, in place of a Vec position. Body kinds, soft kinds, gas kinds, particle kinds and effects: names (the first three already are). Entities: a u64 never reused. Components: a registered name and version in place of TypeId. Source and rule kinds: name and version. Procedural instances: (rule id, plot). Tiles: integer keys that mean something only with the grid constants (voxel 6.25 cm, block 16 voxels, region level, sheet cell 1 m and 64 cells a tile). Shapes: a sequence number. The scene itself: an id and a revision that a save names.
- for a scene: Give ids before writing the first file; every later format depends on them.

### Versioning and migration from day one
- kind: format
- where: /home/jayden/Documents/LongVoxel/crates/voxel-sim/src/data.rs:19-21, 160-171; /home/jayden/Documents/LongVoxel/crates/voxel-engine/src/cache.rs:17, 25-48, 280-286
- detail: What exists: the cache refuses a file whose magic or key differs and rebuilds; physics.ron rejects unknown fields and fills missing ones with defaults, with no version number, so a renamed field breaks every old file. A cache can be thrown away; a scene and a save cannot.
- for a scene: Every file: a magic and a format version. Manifest: 'format: N' and a chain of migrations N to N+1 run at load; the editor writes the newest. Each component kind: its own version. Each source and rule: a version that changes when its output does, with the old one kept callable or the scene marked as needing a rebuild of its overlays. Each voxel file: its material name table and grid constants. A save: the scene id and revision, and the engine version that wrote it. Unknown fields are an error, as now. Region packs carry a content hash so a scene revision is a hash of hashes.

### Text against binary
- kind: format
- where: /home/jayden/Documents/LongVoxel/crates/voxel-sim/Cargo.toml (serde, ron); /home/jayden/Documents/LongVoxel/crates/voxel-sim/src/data.rs:10, 25-31; /home/jayden/Documents/LongVoxel/crates/voxel-engine/Cargo.toml
- detail: RON is in use, and the data module already keeps its maps in BTreeMaps, which gives a stable order. serde and ron are dependencies of voxel-sim only; voxel-engine has neither, and glam's serde feature is not on.
- for a scene: Text, one record per entity sorted by stable id so that diffs are small: the manifest (world, layers, source and rule parameters, material table, model and asset references, environment, wind, weather, effects, emitters, springs, cameras, tour, initial bodies, joints, soft things, exclusion volumes, small placement lists, physics definitions). Binary: stored-voxel region packs, model assets, large placement lists, sheet tiles, the liquid map, a save's bulk. A save's small parts (camera, clocks, up to 2,400 bodies) can be text for debugging. Floats that decide voxels (shape geometry) must round-trip exactly.

## Constraints

- Every reader of the world asks the VoxelSource synchronously, from many threads: streamer workers (/home/jayden/Documents/LongVoxel/crates/voxel-engine/src/stream.rs:11), the simulation thread through WorldVoxels (/home/jayden/Documents/LongVoxel/crates/voxel-sim/src/voxels.rs:1-7), a thread per dig (/home/jayden/Documents/LongVoxel/crates/voxel-app/src/scene_sim.rs:534), a thread per fallen tree (/home/jayden/Documents/LongVoxel/crates/voxel-sim/src/rubble.rs:583) and the sheet armers' pool. The simulation thread must not wait on the world: ground for a tile took 15-25 ms and is found on other threads for that reason (/home/jayden/Documents/LongVoxel/crates/voxel-sim/src/sheet.rs:2273-2281). A store that reads from disk must not block it.
- The whole edit layer is one RwLock (/home/jayden/Documents/LongVoxel/crates/voxel-engine/src/edit.rs:762) and every sample_block of an edited world takes the read lock (edit.rs:951). A world with no edits pays one atomic load (edit.rs:764, 841, 948); keep that.
- A source must be conservative: a block sampled empty must be empty at every finer size (/home/jayden/Documents/LongVoxel/crates/voxel-engine/src/source.rs:164-176); the edit layer's rule is that a coarse cell is filled if anything in it may be (edit.rs:13-16). Stored coarse levels must keep it.
- Voxels changed one by one are honoured by cells up to 16 voxels and ignored above (edit.rs:998-1010); shapes are laid over cells of every size (edit.rs:393-423). The cell size at a distance follows lod_cut (/home/jayden/Documents/LongVoxel/crates/voxel-engine/src/world.rs:113-115) with the pixel angle of /home/jayden/Documents/LongVoxel/crates/voxel-app/src/main.rs:2272.
- fill() and raise() walk every chunk key and every shape of the layer (edit.rs:595, 640-644, 705), and ops_in walks all shapes of a level when a box spans more than eight blocks (edit.rs:314-326): cost grows with the size of the layer.
- EditLayer's fields are private and only size() looks in (edit.rs:226-238, 750-756); Edited::edit hands out the layer in a closure and learns nothing of what changed (edit.rs:813-818). Serialising it must be done inside edit.rs.
- Shape membership is a float comparison on f64 centre and radius (edit.rs:91-96): geometry must be stored bit-exact.
- The tree is cut for one anchor and the streamer converges to what a fresh build would give (stream.rs:17-18); rebuild is the only way to tell it content changed, it goes ahead of all other work (stream.rs:1059-1070, 2100-2103) and takes whole subtrees for a large box (stream.rs:1217-1225).
- Only the near tree is edited: the far tree's source is a bare AlpineSource (/home/jayden/Documents/LongVoxel/crates/voxel-app/src/main.rs:2464-2467, 2517-2523) and every rebuild call passes tree 0 (for example /home/jayden/Documents/LongVoxel/crates/voxel-app/src/viewer.rs:434, 993, 1017).
- The cache key is a hash of seven Rust files of the engine crate, three of them the test scene's (/home/jayden/Documents/LongVoxel/crates/voxel-engine/src/cache.rs:31-48), plus a parameter string that includes the build position and the generation angle (main.rs:2364-2378); the file is read whole (cache.rs:283) and two parameter sets a kind are kept (cache.rs:20).
- The cache is built from the Edited source at start (main.rs:2419-2433) and in the background after a quick start (main.rs:2412-2418; cache.rs:402-447): edits present at either time are baked in under a key that does not mention them.
- The tree's root is at the origin and negative coordinates are refused (/home/jayden/Documents/LongVoxel/crates/voxel-engine/src/world.rs:1054; stream.rs:1261) although the edit layer accepts them (edit.rs:269-270).
- Materials are one byte, at most 255, id 0 reserved (/home/jayden/Documents/LongVoxel/crates/voxel-engine/src/material.rs:141-165).
- Shared prefab subtrees occupy a fixed range of the node array that streaming never edits (/home/jayden/Documents/LongVoxel/crates/voxel-engine/src/world.rs:66-68) and are written into the cache (cache.rs:165-190); Composed's models and layers are fixed when it is built (/home/jayden/Documents/LongVoxel/crates/voxel-engine/src/place.rs:935-948) and its per-thread memos are keyed by layer id and never invalidated (place.rs:856-883, 1553-1557).
- The ECS world lives on the simulation's thread and is changed only by jobs sent to it (/home/jayden/Documents/LongVoxel/crates/voxel-sim/src/runner.rs:85-137); entity slots are reused (/home/jayden/Documents/LongVoxel/crates/voxel-sim/src/ecs.rs:205-218); components and resources are keyed by TypeId (ecs.rs:175-176).
- Nothing is written into the world while it moves, and writing back is asynchronous: digs on threads with a list of boxes afoot (edit.rs:780-803), fallen trees worked out on threads (rubble.rs:280-292), ground for sheets on a pool. A save needs a moment when all of that has landed.
- Liquid is 'the world's own' where the edit layer has not changed the voxel (/home/jayden/Documents/LongVoxel/crates/voxel-sim/src/fluid.rs:186-193; /home/jayden/Documents/LongVoxel/crates/voxel-sim/src/voxels.rs:50-54): whatever holds authored water decides how the simulation treats it.
- Fixed limits a format should not exceed silently: 4,096 bodies drawn, 1,024 body models, 512 voxels a run-time model (/home/jayden/Documents/LongVoxel/crates/voxel-engine/src/bodies.rs:23-28); 2,400 bodies stepped (/home/jayden/Documents/LongVoxel/crates/voxel-app/src/scene_sim.rs:25); 128 puffs (/home/jayden/Documents/LongVoxel/crates/voxel-sim/src/gas.rs:41); 1,024 sheet tiles (/home/jayden/Documents/LongVoxel/crates/voxel-sim/src/sheet.rs:2481); 2 clouds and 2 wind zones (/home/jayden/Documents/LongVoxel/crates/voxel-engine/src/effects.rs:101, 389); 32 effects (/home/jayden/Documents/LongVoxel/crates/voxel-engine/src/particles.rs:69).
- File paths are relative to the working directory: '.cache/' (cache.rs:63) and 'assets/physics.ron' (scene_sim.rs:41). There is no project or scene root.
- serde and ron are in voxel-sim only and only Deserialize is derived (/home/jayden/Documents/LongVoxel/crates/voxel-sim/Cargo.toml; /home/jayden/Documents/LongVoxel/crates/voxel-sim/src/data.rs:10); voxel-engine has flate2 and no serde (/home/jayden/Documents/LongVoxel/crates/voxel-engine/Cargo.toml).
- The scene's content is inside the engine crate (/home/jayden/Documents/LongVoxel/crates/voxel-engine/src/lib.rs:1-3) and the app reaches into it by name in many places (main.rs:16, 2249-2250, 2297, 2315, 2399, 2740).
- Standing wishes recorded in the user's memory notes: a small disk footprint and fast generation (/home/jayden/.claude/projects/-home-jayden-Documents-LongVoxel/memory/world-cache-and-generation.md), and --stream-test with --edit-test and lod_truth.sh before any change to sources, placement or the streamer is committed (verify-before-committing-world-changes.md in the same folder).

## Gaps

- No scene file and no save of any kind; a run's edits, bodies, water and camera are lost at exit.
- The edit layer cannot be listed, written, read back or asked what changed since a point in time.
- No split between what a scene's author built and what happened in play: one Edited layer holds both.
- No paging of edits by region: everything is in memory, at about 6.8 GB for a hand-sculpted square kilometre.
- No coarse levels for stored voxels: beyond cells of 1 m (about 5 km at 1440p) they are not drawn and the untouched terrain shows; the far tree has no edits at all.
- No stable ids: entities, models, effects and components are slots, Vec positions and TypeIds.
- No registry of component kinds with names, versions, readers and writers; nothing derives Serialize.
- No way to add or remove a placement or a model while the engine runs; no rotation; no way to keep a rule's instances out of an area other than taking their voxels away.
- No way to say that authored ground is ground, or that authored water is a standing body.
- No height or sculpt layer: large terraforming can only be voxels.
- A soft body does not keep what it was built from and has no way to give or take its state.
- A run-time piece is known by a reused slot number; a saved one has to carry its grid.
- The cache key cannot see a scene defined by data, and the cache can bake in edits.
- The source and rule kinds are not registered by name and carry no version or fingerprint of their own; the fingerprint is a list of the test scene's files inside the engine.
- Generated models and terrain are not known to be bit-equal across machines (libm calls in /home/jayden/Documents/LongVoxel/crates/voxel-engine/src/alpine.rs:480-551).
- Cameras, the sun, wind, clouds, emitters, particle zones and springs are not entities; spawn, storm and tour are computed in code from the spawn point.
- Two unrelated clocks: wall time since start for the picture, steps for the simulation.
- No protocol to bring digs, write-backs and ground requests to rest before a save.
- No project root or asset path resolution.
- An edit overlay for the far tree in far units does not exist.

## Recommendations

What I would do, in this order.
1. Ids and registries first: material names with a table per file, model ids with content hashes, u64 entity ids never reused, named and versioned component kinds with readers and writers, named and versioned source and rule kinds supplied by the game. Every format below depends on them.
2. The manifest in RON with a format number and migrations, and the alpine scene expressed in it: world block, layer stack, source parameters and seed, the two rules, material table, model references, environment, wind, weather, effects, emitters, tour, spawn, physics definitions. Entities sorted by id. Move the alpine files out of the engine crate as the game's registered content.
3. Two edit layers: the scene's authored one under the save's run-time one. Edited already nests. The simulation's handle is the run-time layer. This makes saves small, gives "start the level again" for nothing, and makes authored water the world's own.
4. A reader and writer for the edit layer inside edit.rs, whole layer first (enough for houses and villages), in the compact block form with ordered bit-exact shapes; then a save of bodies, joints, soft points, wet or taken sheet tiles, the liquid map, camera and clocks, taken at a point where digs and write-backs have landed.
5. Cache: key from the scene, built from the authored world only, run-time layer applied by rebuild after load. Fix the background build that takes the edited source.
6. Regions and coarse levels: per-region maps so a load is one insert under the lock, shapes with sequence numbers, coarse levels for cells of 4 m and up including the far tree's, reading ahead of the camera, rebuild on late arrival.
7. Records in place of voxels as the features land: small digs kept as shapes on disk, a removed procedural instance as (rule, plot), a tree at rest as a posed instance once placement can turn models, sculpting as height layers, repeated buildings as models.

What I would not do.
- Save a history of edits; the layer is already a final state and a history has no bound.
- Treat the streamed tree or the .lvw as the saved world: it is cut for one camera position and one resolution.
- Store terraforming at kilometre scale as changed voxels.
- Key anything in a file by a Vec position, a slot or a TypeId, or store positions as f32.
- Save gas grids, live particles, contact impulses or any renderer memory.
- Put a 65 km world's authored content in one file, or bake offsets from the spawn into data.
- Let the scene format assume one cube at the origin as the only frame.

## Open questions

- Where do single-voxel edits stop being drawn? By lod_cut and the pixel angle I get about 5 km at 1440p (1.25 km only while a quick start's four-times-coarser world is being refined, or at lower resolutions); the pasted note says about 1.3 km. I did not run the engine; a hand-built post viewed from 2 km and 6 km would settle it.
- Is the procedural base bit-equal across machines and compilers? Stored overlays and model hashes depend on it. If not, models must be baked to assets and the source must avoid libm in what decides a voxel.
- Does a save keep bodies and trees in flight, or wait for them to settle? The first needs the piece grids and Fallen state saved; the second cannot be instant.
- Is the momentum of sheets (the two flux arrays, 32 kB a tile raw) worth saving, or may water be still after a load?
- Region grain: 64 m (a sheet tile, the December notes' release square), 256 m or 1,024 m packs; cubes or columns.
- How does the far tree get stored content: a second overlay in far units fed from the coarse levels, or the near tree widened?
- Does authored ground count as ground for what comes loose, per layer or per shape?
- Should the editor keep box and ball fills as shapes below today's 81^3 limit, so a house built from boxes is a few kilobytes of shapes?
- The cache depends on output height through the generation angle and on the build position: one cache per scene per resolution, and what of a save far from the spawn with only two slots kept?
- TODO.md records that the streamer's round trip (LV_TEST_ROUND_TRIP) differs from a fresh build for a reason not yet known; until it is understood a load test that moves the camera cannot be told from that fault.
- The far tree is 4,194 km in the code (16 m voxels, depth 9) and 1,048 km in the task text: which is meant?
- Should the picture's clock and the simulation's clock become one scene clock before either is written to a file?
- Multiple frames (planets, interiors) for the space-game case: does the first format need a frame id on every position, or only room for one later?