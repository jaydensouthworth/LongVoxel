# scene-inventory

## Summary

The alpine test scene is not a thing the engine loads: it is assembled by hand in crates/voxel-app/src/main.rs:2249-2735 from three content files that live inside the engine crate (voxel-engine/src/alpine.rs, alpine_place.rs, alpine_effects.rs), one data file (assets/physics.ron), and a set of command-line defaults. Nothing is saved or loaded except the built world cache and physics.ron.

What the scene is, in order of assembly:
1. A world frame: 6.25 cm voxels, a near tree of depth 10 (65.5 km cube) and a far tree of 16 m voxels, depth 9 (4,194 km) centred on it. Depth and seed are Args defaults; the far tree's numbers are two consts in main.rs.
2. A voxel content stack: AlpineSource (terrain function, lake at 1,152 m, surface materials, grass blades and flowers, forest floor) -> Composed (the engine's placement layer: 5 boulder models by a Scatter rule, 180 tree models by the scene's own Forest rule) -> Edited (an in-memory edit layer). The far tree uses a second AlpineSource directly, with the scene's own canopy stand-ins, no placement layer and no edits.
3. A material table of 31 materials built in code (alpine::materials), ids fixed as u8 constants; their physical side is keyed by NAME in physics.ron.
4. An environment: sun azimuth 125, elevation 34, haze, exposure - Args defaults over Environment's own defaults.
5. Effects: two rain kinds in two zones under one cloud, a wind and one wind zone, 23 particle effects, four camera-following emitters - all built by one function from the spawn point and the terrain's heights.
6. A spawn point found by a search (densest forest near the world's centre), a camera yaw/pitch/fov, an 8-stop guided tour, a vista height, a benchmark flight.
7. A simulation: physics.ron (step rate, gravity, matter by material name, 8 bodies, 2 soft kinds, 3 gases, liquid limits) plus plugins added in scene_sim.rs (rubble settling, voxel liquid, sheets). No simulated thing exists at start: every body, cloth, bridge, spring, smoke pot, dig and blast is made by a viewer key or a headless flag.

By kind: the terrain, forest rule and boulder density are CODE with numbers buried in them; tree and boulder models are generated ASSETS; materials, environment, effect definitions and physics.ron are DATA (only the last is in a file); the storm, its cloud, zones, emitters, tour stops and spawn are INSTANCES - but every one of them is positioned relative to the computed spawn and snapped to ground or lake level by calling AlpineSource, so none has a stored position. Everything about resolution, trace share, governor, cache, benchmarks and tests is a RUN SETTING.

The hard-wiring that a scene format has to dissolve: main.rs names AlpineSource and alpine_place/alpine_effects directly; viewer.rs and main.rs name alpine::mat::WATER/ROCK/DIRT/BARK; viewer.rs holds a TourStop type defined in the content file and a ground(x,z) closure over the terrain function; scene_sim.rs looks effects, gases and bodies up by string name and holds the rules for what a dig throws; the world cache's key hashes alpine.rs's source text; engine and simulation unit tests use the alpine models and materials.

Identity is positional almost everywhere (prefab = index in the composed list, effect = index in a Vec, emitter state = index, body model = index, material = u8), and nothing has a stable name except materials, effects, bodies and gases by string. The edit layer, the simulation's entities, springs and gas volumes have no serialisation at all.

## Items

### World frame: voxel size, near tree extent
- kind: DATA (engine constant + scene number passed as a run flag)
- where: voxel-engine/src/lib.rs:59 (VOXEL_SIZE_M 0.0625); voxel-app/src/main.rs:168 (depth: 10), :2251-2252 (size_vox = 4^depth, world_m), :2443-2450 (TreeDesc for the near tree)
- detail: Near tree root covers 4^10 voxels = 65,536 m a side, origin at world (0,0,0), so the scene's centre is (32768, y, 32768) and all coordinates are positive metres. TreeDesc{root:0, depth, source: Edited, units_per_m:16, offset:[0;3], prefabs: world.prefabs}. Created by main(); read by build_world, Streamer, renderer (WorldInfo.root_size_vox main.rs:2532-2537). --depth changes it and is part of the cache key (main.rs:2366).
- for a scene: State the world's extent (near depth) as scene data. It decides where the centre is, hence every absolute position in the file; changing it moves the auto-spawn.

### Far tree (far field)
- kind: DATA in the app (two consts) + CODE in the app that builds it
- where: voxel-app/src/main.rs:29-30 (FAR_VOXEL_M 16.0, FAR_DEPTH 9), :2452-2531 (far_offset, far_src, far world build, append_world, TreeDesc, WorldInfo.far), :2458/:2514 (near_top_vox, far_top margins)
- detail: Same terrain at 16 m voxels over 4,194,304 m, the near world centred in it: far_offset = (4194304 - world_m)/2/16 far units. Source is a SECOND AlpineSource::with_voxel_size(seed,16).with_origin_offset(..) - not Composed, not Edited: no boulders, no engine-made forest views, no edits. Its forest is alpine.rs's own canopy stand-in. TreeDesc{root: appended index, depth 9, units_per_m 1/16, offset [far_offset,0,far_offset], prefabs None}. --no-far leaves it out. Read by Streamer and by trace shaders through WorldInfo.far = [root bits, far_offset, 256, 1].
- for a scene: Either the scene says 'far field: scale 16 m, depth 9, from the same content stack' or the engine derives it for every scene. Today a scene must hand over a second source instance at another voxel size and offset; a scene format needs one description that both trees are built from.

### Seed
- kind: DATA (a property of the scene given as a run flag)
- where: voxel-app/src/main.rs:169 (seed: 1337), :2249 (AlpineSource::new), :2399 (compose_all(seed,..)), :2465 (far source)
- detail: One u64 feeds the terrain noise, forest fields, tree placement hashes, grass and flower hashes (alpine.rs uses seed ^ salt throughout, e.g. :1647-1674, :1797-1799, :1840, :2633, :2696). Boulder scatter and the Composed layer have their own fixed seeds (alpine_place.rs:137 0x51A6, :157 0xB01D), the cloud another (alpine_effects.rs:513 seed 7), tree models another (alpine.rs:440 0x7EE05EED, independent of the scene seed).
- for a scene: A parameter of the generator entry in the scene's content stack, not of the app. Sub-seeds (scatter, cloud, models) are separate fields.

### Terrain height function
- kind: CODE (a generator) with DATA inside it
- where: voxel-engine/src/alpine.rs:1632-1684 (height_with), :1519 (height_x8, the AVX path, bit-identical), :1020-1024 (octave tables + mask wavelength), :1112-1144 (height_m/height_fine), :913-960 (0.25 m Catmull-Rom lattice, 4 lattice levels), :1383-1444 (compute_tile)
- detail: h = 620 + fbm(base: 45 km, 520 m, 4 oct) + ridged(mountain: 12 km, 2250 m, 11 oct) sharpened and masked by a 30 km field + fbm(detail: 60 m, 5 m, 5 oct), domain-warped (4 km, 450 m, 3 oct); glacial valleys cut by a 10 km field toward floor 820 + 0.25*base; basins under 450 m softened. Below 0.25 m the terrain IS the spline through a lattice. Created per AlpineSource; read by sample_block/classify/child_mask/buried, and directly by the app (see 'AlpineSource queries used by the app').
- for a scene: A named generator ('alpine') with a parameter block (seed, octave tables, constants). It stays code; the scene names it and gives its numbers. The format needs a registry: name -> factory(params) -> VoxelSource.

### Terrain surface materials, snow line, shell, buried ground
- kind: CODE + DATA
- where: voxel-engine/src/alpine.rs:2076-2104 (material_for), :1773-1775 (snow_line 2550 +/- 280 m), :159-161 (SHELL_CELLS 3), :2494-2514 (buried: dirt to 9.5 m, stone below), :2620 (shell thickness), :2626-2634 (ragged rock/turf line)
- detail: Surface by height and 16 m slope ('lie'): lakebed/sand at the water, snow above the snow line, rock on steep ground, scree/meadow above treeline (snow - 650), grass below. Under the shell: dirt, then stone. The world is drawn as a watertight shell 3 cells thick; buried() answers what is really under it for physics and digging.
- for a scene: Part of the same generator. Its material outputs are the fixed u8 ids of the scene's table - a generator must be bound to materials by name at load, not by compiled constants.

### The lake (water table)
- kind: DATA (one number) + CODE
- where: voxel-engine/src/alpine.rs:996 (LAKE_LEVEL_M 1152.0), :1026/:1047-1050/:1105 (water_level field, with_water_level, getter), :2444-2457 (classify Solid(WATER)), :2805-2809 (sample), :2087-2090 (lakebed/sand)
- detail: Every hollow below 1,152 m holds water (material WATER). Chosen on a multiple of 64 m so tree blocks do not straddle the surface. Read by: forest rule (no trees under level + 0.6), boulder density (alpine_place.rs:163), rain ground (alpine_effects.rs:31), tour (alpine_effects.rs:566-583, 610), lake_test (main.rs:816), sheet_truth (main.rs:1794), LV_SHEET_PLANE (main.rs:2766). The simulation finds it only by reading liquid voxels (voxel-sim/src/voxels.rs:505-535).
- for a scene: A parameter of the generator. Other scene parts need to ask 'where does water stand at (x,z)' - today only AlpineSource::water_level() answers; TODO.md (Water, 'giving it back needs the source to say where its water stands') already wants this on the content interface.

### Grass blades, flowers, sward and forest-floor materials
- kind: CODE + DATA
- where: voxel-engine/src/alpine.rs:2692-2723 (blade heights 0.06-0.23 m, tufts), :179-189 (tuft_noise), :2810-2832 (blade/straw/flower pick: 2.2% flower tops below snow-150, 10% straw), :2776-2798 (coarse cells become *_SWARD[_BLOOM]), :2740-2775 (litter/moss/FLOOR_SWARD under forest), :2646-2650 (coarse fill +0.23 m)
- detail: Per-voxel hashes decide blades on GRASS/MEADOW ground above water; coarse cells take a pre-mixed 'sward' material whose albedo was worked out by hand from the blade/turf/flower shares (alpine.rs:88-102). The ground source also paints needle litter where forest density > 0.34 + 0.24*hash - so the GROUND depends on the FOREST rule even when trees are placed by the engine (alpine.rs:2740 '!far_forest || !self.trees').
- for a scene: Generator-internal. Note the hidden coupling: ground cover and forest placement share forest_at(); a scene that swaps the forest layer keeps the litter. Sward colours are derived data (they should follow from the blade and turf materials, not be typed in).

### Forest rule: density, treeline, vigour, species, tree-per-plot
- kind: CODE (a placement rule) + DATA
- where: voxel-engine/src/alpine.rs:1783-1822 (forest_at/forest_noise/forest_from/vigor), :1827-1876 (grid_roll), :1879-1884 (tree_xz jitter), :1997-2051 (tree_uncached: steep-ground reject, species by altitude, model pick, corner on 1 m blocks, base 0.4-1.4 m under ground), :109 (TREE_GRID_M 6), :164 (FOREST_MAX_ALT_M 2320), :1064-1093 (public tree_placement, forest_stand)
- detail: One tree at most per 6 m plot, present when hash <= 1.35*density; height (7 + 17u^0.8)*vigour; larch/arolla share rises toward the treeline (snow - 520), spruce in valleys; model = (kind*15 + height class)*4 + variant. Read two ways: by AlpineSource itself (trees: true - --scene-forest and the far tree) and by alpine_place::Forest for the engine's placement layer.
- for a scene: A placement rule: code registered by name ('alpine-forest') with parameters, producing Placement{model, origin}. It needs the terrain's height and treeline - a rule must be able to query the base layer.

### Far-forest canopy stand-ins (the scene's own LOD of its forest)
- kind: CODE
- where: voxel-engine/src/alpine.rs:112-158 (TREE_GEOM_MAX_CELL_M, CANOPY_* constants, canopy_cover/plan), :813-854 (Canopy), :1893-1962 (canopy_for_block), :2299-2360 (Column::with_canopy), :2654-2688 (canopy material mix)
- detail: When AlpineSource draws its own trees, cells over 2 m show forest as canopy columns/slabs coloured by a tip/leaf/shade/litter mix. Used by --scene-forest and by the FAR TREE always (main.rs:2392-2395 'The far tree ... is still the scene's own'). The near tree's default path does not use it: place.rs ModelLod makes coarse views from the models themselves.
- for a scene: This is the piece that should disappear from content once the engine's placement layer serves the far tree too. Until then a scene with a placed forest needs hand-written far stand-ins - a gap, not something to put in a file.

### Tree models (180 prefabs: 3 species x 15 heights x 4 shapes)
- kind: ASSET (generated by code at start-up)
- where: voxel-engine/src/alpine.rs:195-197 (species), :303-310 (INST_VOX 16, height classes 2.5 m + 1.5 m*k, VARIANTS 4), :429-682 (TreeModel::build), :747-753 (crown_shape), :700-735 (impl Prefab), :760-787 (tree_prefabs, tree_models static OnceLock), :1008-1013 (built when a fine source is constructed)
- detail: Spruce, larch, arolla pine; trunk, whorls of boughs, dark core, leader, dead stubs; materials BARK + three foliage tones per species. Built once per process in parallel ('a few seconds'), independent of the scene seed, held in a process-wide static. Each keeps per-block 25 cm and 1 m summaries for the scene's own coarse sampling. Read by: AlpineSource (own trees), Composed via tree_prefabs() (alpine_place.rs:132), the world builder (PrefabTable), BodyRenderer.set_prefabs (viewer.rs:585-587) for felled trees, and engine tests (place.rs:1958, 1992, 2053).
- for a scene: A named asset set: either 'generated: alpine-tree{species, class, variant}' (generator code + parameters) or baked voxel models. Needs stable asset ids - today a tree is 'index 5 + (kind*15+class)*4+variant in the composed list'.

### Forest handed to the engine's placement
- kind: CODE (adapter) yielding INSTANCES by rule
- where: voxel-engine/src/alpine_place.rs:64-126 (struct Forest, impl Placements: within, stand, list_most 256), :130-140 (compose_all)
- detail: within(): walks 6 m plots and returns Placement{model, origin} from AlpineSource::tree_placement. stand(): five probes of forest_stand for stretches too wide to list (per-area chance, three species' shares at mid height, ground range). list_most 256 voxels: trees are listed individually while cells are 4 m or finer. Created in compose_all; read by Composed on streamer/build threads.
- for a scene: The scene's content stack gets a layer {models: [asset ids], placements: rule 'alpine-forest'}. Placements is the right trait for a hand-placed list too (PlacementList, place.rs:83-122, exists and is unused by any scene).

### Boulder models (5)
- kind: ASSET (generated)
- where: voxel-engine/src/alpine_place.rs:14-59 (fn boulder), :151
- detail: VoxelModel::from_fn: four ellipsoid lumps, 22-46 voxels across (1.4-2.8 m), 18-34 tall; ROCK veined with STONE, MOSS on a third of upward faces in the upper half. chance_of() hashes make each of the five its own.
- for a scene: Plain voxel grids: the exact shape an imported .vox would take (place.rs:124-133 says so). In a scene: asset entries, generated or stored.

### Boulder scatter
- kind: DATA (Scatter fields) + CODE (density and ground closures)
- where: voxel-engine/src/alpine_place.rs:149-179; voxel-engine/src/place.rs:1527-1551 (struct Scatter)
- detail: plot 6 blocks (6 m), equal weights for 5 models, seed 0xB01D, sunk 6 voxels, whole_blocks false (set at the ground's own height to the voxel, so their voxels are not shared), block 16. density(x,z) = (0.03 + 0.22*high^2)*open^2 with high = clamp((h-1250)/700), open = 1 - forest density, zero under water+0.5; ground(x,z) = terrain height. Both closures capture an Arc<AlpineSource>.
- for a scene: Scatter is nearly data already; what is not is the two closures. A scene needs a way to name a density field and a ground query (terrain layer + expression, or a registered function).

### Composition of the content stack
- kind: CODE in the app and in the content files; should be scene DATA
- where: voxel-app/src/main.rs:2389-2407 (scene_src by flags; Edited::new; world_src); voxel-engine/src/alpine_place.rs:130-147 (compose_all, compose); voxel-engine/src/place.rs:896-959 (Composed, over_base, with)
- detail: Default: Composed::over_base(AlpineSource::new(seed).ground_only(), 16, 0x51A6).with(boulders, scatter).with(trees, Forest), wrapped in Edited. --no-forest: boulders only. --scene-forest: AlpineSource with its own trees + boulders. --no-placed: AlpineSource alone. Layer ORDER fixes prefab indices (boulders 0-4, trees 5-184). Note three AlpineSource instances per run: near_src for queries (main.rs:2249), the ground inside compose_all (alpine_place.rs:131), the far one (main.rs:2464).
- for a scene: The central thing a scene file says: base generator, then an ordered list of placement layers, then edits. The three flag variants are debugging views of one scene, and enter the cache key (main.rs:2368-2376).

### Edit layer
- kind: Engine mechanism holding INSTANCE data (in memory only)
- where: voxel-engine/src/edit.rs:1-16, :60-70 (Shape), :162-238 (EditChunk, Op, EditLayer), :759-861 (Edited, begin/told/afoot), :863-940 (impl VoxelSource); created at voxel-app/src/main.rs:2406
- detail: Voxels changed since generation: shapes (balls, boxes, with a rising 'top' for filling water) kept as shapes when large, plus 16^3 chunks of single voxels. Empty at every start. Written by Breaker (dig, fill), rubble settling, voxel liquid flow, tests. Read by the near tree's builder/streamer, the simulation, fracture search. Only tree 0 is told (streamer.rebuild(0,..): viewer.rs:434, 993, 1017; main.rs:2847, 2890, 2937).
- for a scene: The natural home of hand-made voxel content and of a saved session's digs. It needs a file form (ops list + chunk map; fields are private and there is no serde in voxel-engine) and a rule for what happens to it when the generator under it changes.

### Material table (31 materials)
- kind: DATA written as code
- where: voxel-engine/src/alpine.rs:10-49 (mod mat: u8 ids 1-31), :52-104 (materials()); voxel-engine/src/material.rs:49-139 (Material and constructors), :141-192 (registry: 256 max, id 0 reserved); built at voxel-app/src/main.rs:2250
- detail: Per material: linear albedo, per-voxel and metre-scale variation, roughness, emission, flags foliage / hard_faces / transparent / sways, absorb per metre, f0. Water is the one transparent ('clear') material; blades and flowers sway. grass-dry (id 21) is registered and listed in physics.ron but nothing emits it. Read by: world builder, Streamer (registry clone main.rs:2673), renderer.set_materials, PhysicsDefs::matters (by name), Breaker (albedo for rubble colour, scene_sim.rs:473).
- for a scene: A materials table in the scene (or a project file it names): name, id, fields. Ids are baked into cached worlds, prefab voxels and edits, so the file must pin name<->id. Physics matter (physics.ron) joins on name and wants to be one record with it.

### Material ids named by the app
- kind: DATA coupling (hard-wired)
- where: voxel-app/src/main.rs:2740 (renderer.sheet_material = mat::WATER), :2846 (--pour fills WATER), :2113 (sheet_truth), :1000/:1203 (hang_test DIRT, BARK), :1489 (edit-test ROCK); voxel-app/src/viewer.rs:428-430 (Y key WATER, T key ROCK), :1059 (sheet.prepare(.., mat::WATER)); voxel-engine/src/headless.rs:27, :243
- detail: The app reaches into the scene's id constants for 'the liquid sheets are drawn as', 'what T builds with', 'what Y pours'. The sheet renderer takes exactly one material id for all sheets.
- for a scene: Roles the scene must name: 'liquid for sheets = water', and tool palettes by material name. Otherwise any second scene breaks the viewer.

### Environment: sun, haze, exposure
- kind: DATA (scene values given as run flags over engine defaults)
- where: voxel-app/src/main.rs:192-195 (sun_az 125, sun_el 34, haze None, exposure 1.0), :2600-2604 (Environment built); voxel-engine/src/atmosphere.rs:14-48 (struct, with_sun_angles: sun_radius 0.012, sun_intensity 1.75, haze 1.1e-5 at 800 m, haze_height 1400)
- detail: Created in main(); read by renderer.set_environment (viewer.rs:641, main.rs:2749), sky_terms each frame, cloud baking (renderer.rs:965-970), and the simulation's gases (sim.set_sky(env.sun_dir, wind) main.rs:2695, :2831). Fixed for the whole run: no time of day.
- for a scene: A sun entity (direction, radius, intensity) and an atmosphere record (haze, height); exposure belongs to the camera/view. Moving the sun in an editor means re-baking clouds (see constraints).

### Sky's ground-bounce albedo
- kind: DATA hard-wired in the engine, tuned to this scene
- where: voxel-engine/src/atmosphere.rs:119-121 (ground_albedo 0.105, 0.125, 0.070 'vegetation-ish')
- detail: What the ground sends back up into down-facing ambient light. A green alpine value compiled into the engine.
- for a scene: An atmosphere field (or derived from the scene's materials). A desert or space scene needs another.

### Still-water ripples
- kind: DATA hard-wired in a shader
- where: voxel-engine/shaders/water.glsl:20-38 (rippleSlope: lengths 1.7/0.52/0.19 m, amplitudes 0.022/0.017/0.012)
- detail: The lake's surface look for the mirror and shade passes: three fixed ripple scales. Applies to any transparent material.
- for a scene: If scenes differ in water (sea, pond, lava) this becomes per-material data; today it is engine-wide.

### Rain: two particle kinds
- kind: ASSET (effect definitions)
- where: voxel-engine/src/alpine_effects.rs:33-82 (rain, 'rain, from afar'); type at voxel-engine/src/effects.rs:9-50, Splash :52-63
- detail: Formula particles (not simulated): near drops (0.02 m, 0.05 s streak, 0.55 per m3, 2.5-44 m, lands, splash rings larger on water) and far strokes (0.075 m, 0.0065 per m3, 110-1800 m, min 1 px). Both fall at [2.6,-9.5,1.5]. Read by particles::particle_draws every frame.
- for a scene: Named effect assets ('rain', 'rain-far'); zones refer to them. Today a zone refers to a kind by index in a Vec (effects.rs:68-69).

### Rain zones (2)
- kind: INSTANCE
- where: voxel-engine/src/alpine_effects.rs:15-16 (RAIN_FROM_SPAWN_M [-560,-330], RAIN_RADIUS_M 95), :22-31 (position: spawn + offset; ground = max(terrain, lake)), :491-503 (zone: bottom ground-110, top ground+150)
- detail: One upright cylinder per rain kind at the same place, 95 m radius. Position is the build anchor plus a constant, height from AlpineSource::height_m. LV_RAIN_AT moves it, LV_NO_RAIN removes it.
- for a scene: A 'particle zone' entity with a transform and a radius/height, referring to an effect by name. Its position is derived (relative to spawn, snapped to ground/water): the file must store the result or an anchor rule.

### Storm cloud
- kind: INSTANCE (with its look as data)
- where: voxel-engine/src/alpine_effects.rs:505-514; type voxel-engine/src/effects.rs:78-101 (Cloud, MAX_CLOUDS 2), :410-419 (CLOUD_GRID 96x40x96), cloud_volume :514
- detail: Base at (rain x, ground+150, rain z), radius 170 m, height 95 m, 5 m cells, colour, sun_through 0.22, veil 0.004/m, seed 7. Baked to a volume texture once for the sun's direction (renderer.rs:965-986). Shades and veils what is under it; mirrored in the lake.
- for a scene: A cloud entity (transform + parameters). At most two; re-baked when it or the sun changes.

### Wind
- kind: DATA (scene-global)
- where: voxel-engine/src/alpine_effects.rs:515-527; type voxel-engine/src/effects.rs:103-134
- detail: direction [0.8,0.6], strength 1.25, gust 9 m at 3.2 m/s, sway reach 14 m. Drives sway of MAT_SWAY voxels, particle wind, gusts for leaves/whitecaps, and (converted) the gases' drift. LV_NO_WIND removes it.
- for a scene: One wind record per scene (or an entity). reach_m is a cost/quality knob that arguably belongs to graphics settings.

### Wind zone under the storm
- kind: INSTANCE
- where: voxel-engine/src/alpine_effects.rs:528-533; type effects.rs:377-389 (MAX_WIND_ZONES 2)
- detail: Centre at the rain's (x,z), radius 190 m, extra 1.6 times the scene's wind.
- for a scene: A wind-zone entity with a position and radius. Max two today (renderer.rs:988-992).

### Simulated particle effects: storm set (leaves, ring on water, whitecaps, shore foam)
- kind: ASSET (effect definitions)
- where: voxel-engine/src/alpine_effects.rs:84-92 (index constants), :93-182; type voxel-engine/src/effects.rs:178-335
- detail: 'storm leaves' (snap to foliage, 11,000/s, gusts 0.4, stick, floats, on_hit -> ring), 'ring on water', 'whitecaps' (snap to water, 110,000/s, gusts 0.6, lace), 'shore foam' (Snap::Shallows(0.6), 60,000/s, swash [0.5,0.28]). GPU-simulated; nothing runs unless an emitter is within range_m of the camera.
- for a scene: Named effect assets. They reference each other by Vec index (on_hit: Some((LEAF_RING,1))); a file needs names resolved to indices at load.

### Simulated particle effects: motes, sparks, spark bits
- kind: ASSET
- where: voxel-engine/src/alpine_effects.rs:183-254
- detail: 'motes' (sphere 10 m, 260/s + burst 1800, needs_sun 0.92, backdrop 300 m, die on touch), 'sparks' (burst 400, bounce 0.5, on_hit -> 2 spark bits; burst_every_s 2.0 only under LV_SPARKS), 'spark bits'. The viewer's B key bursts 'sparks' by name (viewer.rs:1669-1682).
- for a scene: Named effect assets; 'sparks' is a tool/game verb's effect, found by name.

### Simulated particle effects: dust, smoke, rubble x6, debris x4, blast flash/fire/smoke/dust
- kind: ASSET (a library for digging and blasting, not placed anywhere)
- where: voxel-engine/src/alpine_effects.rs:255-455, list assembled :535-540 (23 effects in all; MAX_EFFECTS 32 at particles.rs:69)
- detail: 'rubble earth/rock/sand/wood/turf/snow' and 'debris earth/rock/sand/snow' are picked by nearest colour to what was broken (scene_sim.rs:210-240); 'blast flash' and 'blast fire' are named by dig_throws (scene_sim.rs:102-110); 'dust' is reached only as debris' on_hit (index 7). 'smoke', 'blast smoke' and 'blast dust' have no caller left: smoke and dust of a dig are now simulation gases of the same names (physics.ron:88-89).
- for a scene: An effect library referred to by name from gameplay rules. Better: materials say what they break into, rather than a colour match on effect names. Two namespaces currently share the names 'smoke' and 'dust' (particle effect vs gas kind).

### Emitters (4, plus one diagnostic)
- kind: INSTANCE
- where: voxel-engine/src/alpine_effects.rs:456-490; type voxel-engine/src/effects.rs:337-375
- detail: Leaves (follow 150 m, ride 38 m), whitecaps (follow 170, ride 6), shore foam (follow 900, ride 6) - all anchored at the rain's (x, ground, z) and following the camera; motes at spawn + (-20,-8) on the ground (follow 70, ride 0.5). LV_SPARKS adds a sparks emitter; LV_ONLY keeps one effect's. Per-emitter state in the particle renderer is keyed by index in the Vec (particles.rs:697-700).
- for a scene: Emitter entities: transform, effect name, scale, follow radius, ride height. Need stable ids so that adding or removing one does not shift the others' state.

### Diagnostic switches inside the content file
- kind: RUN SETTING (living in scene code)
- where: voxel-engine/src/alpine_effects.rs:20-28 (LV_RAIN_AT), :219-221 and :488-490 (LV_SPARKS), :484-487 (LV_ONLY), :503 (LV_NO_RAIN), :517 (LV_NO_WIND)
- detail: Environment variables read while the scene's effects are built.
- for a scene: Not scene content. With a scene file these become edits to the file or editor toggles (enable/disable an entity).

### Scene wind handed to the simulation's gases
- kind: CODE in the app (a derivation)
- where: voxel-app/src/main.rs:2605-2614 (scene_wind: direction normalised, speed = clamp(0.6*strength, 0.2, 3.0), or [0.4,0,0.1] if none), :2695/:2831 (set_sky); voxel-app/src/scene_sim.rs:137-141, :1409-1412
- detail: The renderer's Wind (a sway strength) is turned into a metres-per-second vector for gas drift by a formula in main(); the sun direction is sent with it.
- for a scene: One wind in the scene with a real speed, read by both sides; the conversion should not live in an app.

### Spawn point
- kind: CODE (a search rule) yielding an INSTANCE; doubles as a RUN SETTING
- where: voxel-app/src/main.rs:2273-2292 (auto spawn), :163/:245 (--pos overrides), :2379-2388 (the same point is the world's build anchor), :2330-2340 (cam_pos: --view-pos, --agl, --vista)
- detail: A 29x29 grid of points 220 m apart about the world's centre; score = 3*forest density - |h - 1350|/1500; spawn 24 m over the best. 'pos' is three things at once: where the camera starts, where the world is built around (cache key main.rs:2366), and the origin every effect and tour stop is placed from (main.rs:2297-2300, 2315-2318). Passing --pos therefore moves the storm.
- for a scene: A spawn/start-camera entity with a stored transform. The build anchor is a run matter (where the viewer is), not the scene's; the scene's instances must not move with it.

### Start camera: yaw, pitch, field of view
- kind: DATA / INSTANCE
- where: voxel-app/src/main.rs:166-167 (yaw 180, pitch -6), :2271 (fov_y 60 deg, also the LOD pixel angle :2272), :2988-2993; voxel-app/src/viewer.rs:184-189, :233-235; type voxel-engine/src/types.rs:132-149
- detail: Camera{pos: Vec3 f32 metres, yaw, pitch, fov_y}: no roll, no quaternion. Fov is a literal in two files.
- for a scene: A camera entity (transform + fov). The viewer's fly speed 40 m/s (viewer.rs:192) and mouse rate (viewer.rs:1803-1805) are app settings.

### Guided tour (8 stops) and the TourStop type
- kind: INSTANCE list + CODE (how each stop is found); the type sits in the content file
- where: voxel-engine/src/alpine_effects.rs:545-562 (struct TourStop), :564-679 (alpine_tour); voxel-app/src/main.rs:2314-2328 (--tour-stop), :2689; voxel-app/src/viewer.rs:54, :699-778 (tour_step, tour_title)
- detail: Each stop: caption, pos, yaw, pitch, stay_s, walk_m_s, turn_deg_s, on_foot. Positions are spawn- or storm-relative and stood on the ground or the lake; the 'calm shore' stop is found by marching up to 700 m from the lake's middle until the ground rises above water. The viewer flies between stops, keeps height over ground with the ground closure, and shows captions in the window title.
- for a scene: Camera bookmarks / a camera sequence in the scene: entities with a transform, a caption and motion. TourStop should be an engine or app type. The shore search is scene-authoring code whose result is what gets stored.

### Vista height
- kind: DATA (a viewer bookmark tied to this scene's relief)
- where: voxel-app/src/main.rs:457-462 (VISTA_AGL_M 4600), :326-332 (--vista: yaw 225, pitch -6); voxel-app/src/viewer.rs:1712-1728 (V key, 4600 typed again)
- detail: From a valley floor only 15 miles are visible; 4,600 m up the ranges run to the horizon. The number appears twice.
- for a scene: A bookmark in the scene, or dropped in favour of tour stops.

### Benchmark flight
- kind: RUN SETTING that depends on the scene
- where: voxel-app/src/main.rs:226-227 (bench_speed 40, bench_agl 34), :3189-3213 (headless 'bench:' path); voxel-app/src/viewer.rs:845-868 (--bench flight)
- detail: Forward at 40 m/s with a 0.45 rad weave, holding 34 m over the highest ground 40/90/160 m ahead - 'over the forest at treetop height'. Starts at the spawn, flies along the start yaw. Needs ground(x,z).
- for a scene: The acceptance benchmark is defined on this scene: keep it as a named camera path belonging to the alpine scene (or a test asset beside it), with the ground query answered by the engine.

### ground(x,z) closure given to the viewer
- kind: CODE coupling
- where: voxel-app/src/main.rs:2723-2726; type voxel-app/src/viewer.rs:63-64; used viewer.rs:720-721, :735, :858-861, :1723
- detail: Arc<dyn Fn(f64,f64)->f64> over near_src.height_m(x,z,1.0): tour on-foot height, tour travel floor, benchmark terrain following, V key.
- for a scene: An engine query 'ground under (x,z)' that works for any content (a ray down through the source or the streamed tree), since a hand-built or space scene has no height function.

### AlpineSource queries used directly by the app
- kind: CODE coupling
- where: voxel-app/src/main.rs:16 (import), :2254-2268 (--probe), :2262-2263/:2281-2289 (height_m, forest_density), :2334/:2337, :2766-2782 (LV_SHEET_PLANE: water_level, height_m), :3206-3209; lake_test :816-818; tops_check :1666-1674; sheet_truth :1776-1830, :1876-1879, :2022
- detail: main() keeps a concrete Arc<AlpineSource> (near_src) beside the dyn VoxelSource stack, only to ask it heights, forest density and the lake's level.
- for a scene: These are the queries the content interface lacks: height/ground, water level, and a scene-defined scalar field (forest density). Either add them to an optional trait or answer from voxels.

### physics.ron: step rate, substeps, gravity
- kind: DATA (in a file)
- where: assets/physics.ron:6-9; voxel-sim/src/data.rs:19-33, :93-107, :159-179; loaded at voxel-app/src/scene_sim.rs:41-49 and again :461
- detail: tick_hz 60, substeps 4, gravity (0,-9.81,0). Path is 'assets/physics.ron' relative to the working directory; if absent the copy compiled in runs (data.rs:17, :166-171). A file that is there and wrong is an error.
- for a scene: Simulation settings of the scene (or project). The scene should name its physics data rather than the app holding the path.

### physics.ron: matter by material name (26 entries)
- kind: DATA (in a file)
- where: assets/physics.ron:11-44; voxel-sim/src/data.rs:109-123, :181-209 (matters: defaults from the registry - transparent -> Liquid 1000 kg/m3, sways -> Nothing - then overrides by name; warns on unknown names)
- detail: phase Solid/Liquid/Nothing, density, friction, restitution. Tree foliage is Nothing (a body passes through needles); water Liquid. Read into Matters[256] by PhysicsDefs::into_sim and by Breaker::new.
- for a scene: One material record should carry look and matter. The join key today is the name string.

### physics.ron: bodies (8)
- kind: ASSET (body kinds)
- where: assets/physics.ron:54-65; voxel-sim/src/data.rs:125-157, :211-225
- detail: crate, plank, log (bark boxes), boulder and stone (balls of rock/stone), slab (stone), tile (snow 4x1x4) and block (moss 4x4x4) as pieces of soft things. Shapes in voxels, one material each. BodyLibrary{by_name, models}: a body carries its model INDEX; BTreeMap order (alphabetical) decides the index.
- for a scene: Body prefabs by name. A scene instance says {kind: 'crate', transform}. No instance of any is in the scene at start.

### physics.ron: soft kinds (cloth, jelly)
- kind: ASSET
- where: assets/physics.ron:67-77; voxel-sim/src/data.rs:35-62, :226-241; voxel-sim/src/soft.rs:63, :373-390
- detail: piece (a body kind), point mass, stretch/shear/bend compliance, damping, friction.
- for a scene: Soft-body prefabs by name; an instance needs a grid size, a corner and directions, and which points are pinned (scene_sim.rs:1180 pins row j == 0 in code).

### physics.ron: gases (smoke, dust, steam) and liquid limits
- kind: ASSET (gas kinds) + DATA
- where: assets/physics.ron:46-52 (liquids: 30 Hz, 4096 a step, 2,097,152 ever), :79-91 (gases at 30 Hz); voxel-sim/src/gas.rs:71-126, :704-725; voxel-sim/src/data.rs:64-91
- detail: Per gas: rise, settle, spread, press, swirl, drift, fade, cool, colour, thick. 'steam' has no user in the app.
- for a scene: Gas kinds by name; a smoke source in a scene is an entity {gas: 'smoke', rate, heat, transform} - today only a one-off emit() call exists.

### scene_sim::build and PhysicsDefs::into_sim (which systems the scene's simulation has)
- kind: CODE
- where: voxel-app/src/scene_sim.rs:43-49; voxel-sim/src/data.rs:245-263 (PhysicsPlugin, SoftPlugin, GasPlugin; BodyLibrary and LiquidDefs as resources); voxel-sim/src/app.rs:7-15, :33-105
- detail: A Sim at tick_hz over the scene's source (the Edited stack), with physics, soft bodies and gases. Called by the viewer path (SceneSim::start), the headless path (main.rs:2830) and every test.
- for a scene: The list of simulation plugins is part of what a scene (or the engine default) declares; today it is fixed in two functions.

### settling(): rubble back into the world, voxel liquid, sheets
- kind: CODE + DATA (three numbers and a default config)
- where: voxel-app/src/scene_sim.rs:349-378; voxel-sim/src/rubble.rs:52-67, :392-400; voxel-sim/src/fluid.rs:489-494; voxel-sim/src/sheet.rs:74-188 (SheetConfig::default), :3151-3170
- detail: Gives WorldVoxels the edit layer; adds RubblePlugin{after_s 1.0, most 8 a step}, FlowPlugin (unless LV_NO_FLOW), SheetPlugin(SheetConfig::default(): 1 m cells, rough 0.06, body_tiles 512 ...). Returns the shared list of changed boxes the app must drain into streamer.rebuild and renderer.note_changed_box every frame.
- for a scene: Simulation configuration of the scene. The changed-box hand-over is engine plumbing that an app should not have to write.

### Breaker: dig, fill, look, what comes loose
- kind: CODE (a game/tool verb set) + DATA (caps)
- where: voxel-app/src/scene_sim.rs:380-603 (Breaker: new, look, dig, fallen, fill), :605-1062 (DigJob::run, loose), :1064-1173 (stood_as, whole_of), :431-455 (WHOLE_CELL 4, WHOLE_MOST 48, WHOLE_LEAST 96, PIECE 8, SAMPLED_FROM 40, LOOSE_MOST 60,000, LOOSE_SLIGHT 400,000, LOOSE_PIECES 240, ISLAND_CELLS 4096)
- detail: look(): a CPU ray stepping half a voxel through Edited::sample_block - the only picking there is. dig(): on its own thread, removes a ball via the edit layer, makes 8^3-voxel rubble bodies, finds what was cut loose (voxel-sim fracture), brings prefabs down whole as one body drawn from the world's own model (PREFAB_BASE + index). fill(): a ball of a material. Guarded by Edited::begin/told.
- for a scene: Not scene content: editor/game verbs. But it relies on scene facts - which voxels are 'ground' (VoxelSource::grounded), which blocks are a prefab instance (instance_at) - so placed things must stay identifiable after loading.

### What a dig throws and lets out
- kind: CODE + DATA (game rules, by name)
- where: voxel-app/src/scene_sim.rs:99-110 (dig_throws), :112-135 (dig_gases, let_out), :206-240 (throw_rubble); callers voxel-app/src/viewer.rs:412-423, :1010-1014 and main.rs:2864-2873, :2892
- detail: Radius >= 5 m: 'blast flash' and 'blast fire' at scale min(r/4,10). Gases: <1.5 m dust 2.5r^3; <5 m smoke 1.5r^3 (heat 1) + dust 2r^3; else smoke r^3 + dust 1.2r^3. Rubble: the 'rubble ...' effect nearest in colour, plus 'debris ...' when r >= 3. Blast impulse when throw speed >= 6 m/s, reach 3r (scene_sim.rs:754).
- for a scene: Game data that joins tools to the scene's effect and gas names. If kept data-driven it belongs with materials ('breaks into').

### Change::apply caps
- kind: DATA (limits compiled into the app)
- where: voxel-app/src/scene_sim.rs:23-37 (BODIES_MOST 2400, WHOLES_MOST 96), :254-346
- detail: Tells physics, soft bodies, gases, sheets and voxel liquid that the world changed; despawns bodies whose model slots are reused; spawns pieces with Rubble and whole trees with Fallen, within the caps (a share of pieces by how many bodies are already about).
- for a scene: Engine/simulation budget settings, not per scene.

### SceneSim and the hand-over to the renderer
- kind: CODE (glue between voxel-sim and voxel-engine)
- where: voxel-app/src/scene_sim.rs:1333-1500 (SceneSim: start, frame, change, throw, heap, cloth, lump, bridge, spring, puff, set_sky, clear), :1258-1311 (models, instances), :186-204 (puffs), :143-175 (sheet_tiles); voxel-sim/src/runner.rs:49-61 (Snapshot), :85-147 (SimHandle)
- detail: Runs the Sim on its own thread; each frame converts the Snapshot to BodyInstance (camera-relative f32, culled beyond 4000 radii), GasPuff and SheetTile. Keeps the list of body models (library, then run-time slots) in step with the BodyRenderer.
- for a scene: This is the seam an engine-wide entity model has to formalise: authoring-side entities -> jobs to the simulation thread -> snapshot -> draw lists. It is generic and does not belong to the test scene.

### Things the viewer's keys create
- kind: INSTANCE-making tools (app), every number a literal
- where: voxel-app/src/viewer.rs:1657-1758 (key map), :326-444 (soft_thing, spring, smoke_pot, build_bridge, change_world), :780-831 (LV_VIEW_ACTS script); voxel-app/src/scene_sim.rs:1175-1255 (hang_cloth 8x12 tiles, drop_lump 4x4x4, lay_bridge), :1313-1331 (drop_heap), :1447-1462 (throw)
- detail: F dig 0.6 m (speed 3, 24 pieces), R blast 2.2 m (9, 96), X blast 12 m (22, 240; reach 500 m), T ball of rock 0.6 m, Y ball of water 0.5 m, G throw next body kind at 9 m/s, H heap of 40 bodies, J clear bodies, K plank bridge (ball joints breaking at 150,000 N, sag span/12, up to 60 planks), L cloth, O jelly, M smoke pot (40 m3, heat 1), U spring 3 m3/s, B sparks, V vista, E trace share. Plus flycam WASD/Space/C/Shift/Ctrl/scroll, Esc, F11, Q.
- for a scene: These are exactly the entity kinds an editor would place: rigid body, jointed assembly (bridge = bodies + Joint entities), soft body, spring (a Vec entry in the Sheeted resource, voxel-sim/src/sheet.rs:2327, not an entity), gas source (one-off emit), voxel edit. The scene format needs a record for each; the key bindings themselves are app input mapping.

### Headless flags that set a scene up before rendering
- kind: RUN SETTING creating INSTANCES
- where: voxel-app/src/main.rs:100-143 (fields), :2821-2985 (--bodies, --dig/--dig-row/--dig-at, --pour, --bridge, --cloth, --lump, --spring-at, --sim-steps), :3054-3068 (LV_SIM_AFTER/UNTIL/EVERY)
- detail: The same instances as the viewer's keys, placed relative to the camera, then stepped --sim-steps (360) times before the first frame.
- for a scene: With a scene file these become small test scenes (alpine + a few entities) instead of flags.

### Tests and probes wired to the scene
- kind: RUN SETTING (test harness) leaning on scene code
- where: voxel-app/src/main.rs:549-624 (spring_test), :634-796 (sheet_bench: no scene), :806-982 (lake_test: finds a shore by AlpineSource heights), :992-1259 (hang_test: finds standing trees by instance_at, uses mat::DIRT/BARK), :1261-1383 (blast_test), :1384-1660 (stream_test + --edit-test with mat::ROCK), :1661-1767 (tops_check), :1768-2233 (sheet_truth), :2254-2269 (--probe), :2539-2578 (LV_REGION)
- detail: All build the alpine stack through main() and then act on it. tools/measure/*.sh drive them with --pos/--view-pos/--yaw flags.
- for a scene: They need 'load scene X' plus the same flags; the scripts in tools/measure must keep working (the project's rule is --stream-test with --edit-test and lod_truth.sh before committing source, placement or streamer changes).

### Render and run flags
- kind: RUN SETTING
- where: voxel-app/src/main.rs:32-155, :157-341
- detail: width/height 2560x1440, out, frames 48, view_pos, agl, lod_bias, debug, beam, gen_bias, quick_bias 4, quick_start, exit_after, view, no_cb/half/quarter/eighth/sixteenth, floor 280, fullscreen, bench secs, yaw_sweep, light_budget 1<<17, no_ts, path, flicker, no_stream, tour/tour_stop, no_effects, no_sim, settle, exact_stream, --diff. None is the scene's.
- for a scene: Stay in the app (or a graphics-settings file). A scene must not carry trace share, governor floor, resolution or light budget.

### Frame-rate governor
- kind: RUN SETTING
- where: voxel-app/src/governor.rs:1-60; voxel-app/src/viewer.rs:166, :877-882, :1729-1758; main.rs:182-185, :2712-2715
- detail: Chooses a quarter, an eighth or a sixteenth of the image per frame to hold the floor (280 fps default).
- for a scene: App/graphics setting.

### World build, cache and quick start
- kind: RUN SETTING + engine mechanism, with the scene's identity typed into strings
- where: voxel-app/src/main.rs:343-423 (load_cached, cached_world), :2342-2388 (may_quick, near_asked, near_params), :2409-2434, :2468-2511 (far), :2647-2658 (after_settle); voxel-engine/src/cache.rs:25-70 (content_fingerprint, slot_path, content_key), :386-402 (Deferred, build_in_background)
- detail: Cache slot = hash of 'alpine|near|seed=..|depth=..|gen=..|pos=..|placed' (and '|far|..|off=..'); content key adds a fingerprint of the SOURCE TEXT of alpine.rs, alpine_place.rs, place.rs, noise.rs, world.rs, material.rs, source.rs. Full build about 40 s, quick (4x coarser) about 3 s, then refined by the streamer and rebuilt in the background.
- for a scene: The cache key must come from the scene: a hash of its content description (generator name + params + code version, assets, placement layers, materials), supplied by content - not include_str! of engine files.

### GPU sizing, streamer and renderer start-up
- kind: Engine/app plumbing (RUN)
- where: voxel-app/src/main.rs:2616-2679 (Gpu, node/material capacity from world size and free GPU memory, GpuWorld, Streamer::new(StreamInit)), :2739-2755 (headless renderer: bind_world, set_materials, set_environment, set_effects); voxel-app/src/viewer.rs:630-663 (the same, redone on every resize)
- detail: The order matters: environment before effects (clouds are baked for the sun). The viewer recreates the renderer and swapchain on resize and re-applies materials, environment, effects, prefabs and body models (viewer.rs:585-593).
- for a scene: A loaded scene must be re-appliable to a fresh renderer at any time: keep the scene's description alive, not consumed.

### LIST: what in voxel-engine is the test scene's, not the engine's
- kind: CONTENT INSIDE THE ENGINE CRATE
- where: voxel-engine/src/lib.rs:1-3; voxel-engine/src/alpine.rs (all 3,274 lines); alpine_place.rs (all); alpine_effects.rs (all, including TourStop :545-562); noise.rs (only alpine.rs uses it: alpine.rs:6); cache.rs:31-40; place.rs:1958, 1992, 2053; atmosphere.rs:120; effects.rs:124-132 (comment); shaders/water.glsl:26-28; shaders/svo_walk.glsl:246 (comment naming GRASS_SWARD); voxel-sim/src/data.rs:16-17 and voxel-sim/src/tests.rs:361
- detail: (1) alpine.rs: materials table and mat ids, terrain, lake level, grass/flowers, forest rule, canopy stand-ins, 180 tree models, AlpineSource. (2) alpine_place.rs: boulder models, boulder scatter, Forest adapter, compose/compose_all. (3) alpine_effects.rs: all effect definitions and instances, the tour, RAIN_* constants, five LV_ switches, and the TourStop type the viewer depends on. (4) noise.rs: the generator's noise (its SIMD path is engine-grade but only content calls it). (5) cache.rs content_fingerprint: names alpine.rs and alpine_place.rs by file. (6) place.rs unit tests use alpine::tree_prefabs. (7) atmosphere.rs ground albedo: an alpine green. (8) water.glsl ripple table: the lake's look. (9) voxel-sim: the compiled-in BUILTIN physics.ron is 'the test scene's' by its own comment; tests use alpine::materials(). Outside the engine but the same kind: main.rs FAR_VOXEL_M/FAR_DEPTH, auto-spawn, VISTA_AGL_M; scene_sim.rs dig rules; viewer.rs mat::WATER/ROCK.
- for a scene: Move (1)-(4) to a content crate that registers a generator, asset generators, a placement rule and a scene description; make (5) a method content supplies; give (6) and the sim tests a small built-in test content; turn (7)-(8) into scene or material data when a second scene needs them.

## Constraints

- Content interface is synchronous, Sync and called from many threads at once (world build via rayon; the streamer 'on a dozen threads', voxel-app/src/main.rs:7-9): VoxelSource in voxel-engine/src/source.rs:55-185. classify must be conservative (:77-80); a block sampled empty must be empty at every finer size (:164-176); buried/grounded/instance_at carry physics and fracture (:126-151, :68-75). Any scene-built source stack must keep these guarantees.
- Coordinates: content is asked in global voxel i64 (source.rs:9); the near tree starts at world origin with all-positive metres (main.rs:2443-2450); Camera.pos is f32 Vec3 with yaw/pitch only, no roll (voxel-engine/src/types.rs:132-138); bodies are DVec3 (voxel-sim/src/physics.rs BodyBundle::new :187); emitters, zones and clouds are f64 metres (effects.rs:71, :84, :343). At 30 km from origin an f32 metre has about 2-4 mm of precision.
- Placement is grid-bound: instance block a power of four, at least 16 voxels, and a base's own block must match (voxel-engine/src/place.rs:916-919; source.rs:56-58); a Placement is {model index, corner voxel} with no rotation (place.rs:29-41); models share subtrees only when the corner is on the block grid.
- Identity is positional: prefab = index in Composed's model list in the order layers were added (place.rs:933-948; alpine_place.rs:137-139); a felled tree is body model PREFAB_BASE(0x8000) + that index (voxel-engine/src/bodies.rs:69-72; scene_sim.rs:566; rubble::Fallen{prefab} voxel-sim/src/rubble.rs:72-73); body kinds are indices into BodyLibrary.models (voxel-sim/src/data.rs:142-157); particle zones, emitters and sub-effects refer to effects by Vec index (effects.rs:68-69, :285-286, :340-341); per-emitter GPU-side state is keyed by the emitter's index (voxel-engine/src/particles.rs:697-700).
- Materials: one byte per voxel, at most 256, id 0 reserved (voxel-engine/src/material.rs:141-165, :187-190). Ids are stored in cached worlds, prefab voxels and edit chunks, so a scene must pin name<->id. Physics matter joins on the registered NAME (voxel-sim/src/data.rs:181-209).
- Fixed capacities a scene can overflow: MAX_CLOUDS 2 (effects.rs:101), MAX_WIND_ZONES 2 (effects.rs:389; renderer.rs:988-992), MAX_EFFECTS 32 / MAX_DRAWS 16 / MAX_ENTRIES 64 emitters a frame / MAX_SPAWN 8192 (particles.rs:61, :69-71), GAS_SLOTS 8 puffs drawn (voxel-engine/src/gas.rs:21), MAX_BODIES 4096 / MAX_MODELS 1024 / DYN_VOXELS 512 (bodies.rs:23-28), sheet tiles 32x32 slots of 64 cells (voxel-engine/src/sheet.rs:24-31). The test scene already uses 23 of 32 effects and 1 of 2 clouds and wind zones.
- Clouds are baked once for the sun as it stands, with device_wait_idle, and set_effects must follow set_environment (voxel-engine/src/renderer.rs:962-994). Moving the sun or a cloud live means a re-bake outside a frame.
- Only the near tree hears of edits: Streamer::rebuild(tree, lo, hi) is always called with tree 0 (voxel-engine/src/stream.rs:1065; viewer.rs:434, 993, 1017; main.rs:2847, 2890, 2937), and the far tree's source is a bare AlpineSource, not the Edited/Composed stack (main.rs:2464-2467, :2517-2524).
- The world cache key is built from strings typed in the app (main.rs:2364-2378, :2468-2473) plus a compile-time hash of seven engine source files including alpine.rs and alpine_place.rs (voxel-engine/src/cache.rs:31-48); the build anchor position is in the key, and KEEP is 2 files per kind (cache.rs:20). Moving or editing content files invalidates every cached world.
- Threads: the simulation owns its ECS World on its own thread; the app reaches it only by sending closures and reading a published Snapshot (voxel-sim/src/runner.rs:1-8, :85-147). Digs run on spawned threads and are fenced by Edited::begin/told/afoot (scene_sim.rs:514-535; voxel-engine/src/edit.rs:780-803). An entity model shared with an editor cannot assume one world on one thread.
- Crate direction: voxel-sim depends on voxel-engine and 'the engine does not know this crate exists' (voxel-sim/src/lib.rs:36-39; crates/voxel-sim/Cargo.toml). The ECS lives in voxel-sim (voxel-sim/src/ecs.rs). voxel-engine has no serde; only voxel-sim has serde + ron (crates/voxel-engine/Cargo.toml, crates/voxel-sim/Cargo.toml).
- The ECS has no names, no reflection and no serialisation by design: 'any Send + 'static type is a component or a resource, with nothing to derive' (voxel-sim/src/ecs.rs:19-20); Entity is slot + generation (ecs.rs:29-33), not stable across runs.
- Process-wide and per-thread state in the content: tree models are one static OnceLock per process regardless of seed (alpine.rs:764-787) and are built when a fine AlpineSource is constructed (alpine.rs:1008-1013); height/tree/roll memo tables are thread-local and keyed by seed or lattice id (alpine.rs:873-883, :1148-1177, :1236-1242); placement memos are thread-local keyed by a fresh id per layer (place.rs:870-883, :1553-1557). Each AlpineSource holds its own height-tile store of up to about 150 MB (alpine.rs:919-921) and a run makes three of them (main.rs:2249, :2464; alpine_place.rs:131).
- Costs recorded in the code: full world about 40 s, quick start about 3 s (main.rs:2342-2350); tree models 'a few seconds' (alpine.rs:764); listing placements wider than 4 m cost 5 s of build (place.rs:70-77) and 25-point stands 4 s (place.rs:1624-1629); renderer buffers 0.87 GB at 1440p, the world gets what GPU memory is left (main.rs:2621-2646); --gen-bias below 1 multiplies world size by 1/bias^2 (main.rs:2302-2312).
- Time: effects are a function of FrameSetup.time_s (types.rs:188-190); the viewer uses seconds since start (viewer.rs:917), headless a fixed 1/250 s per frame so runs repeat (main.rs:3034-3038). The simulation has its own fixed-step Time (voxel-sim/src/app.rs:17-31).
- The terrain is a hollow shell 3 cells thick (alpine.rs:159-161, :2483-2488); what is really underground comes only from VoxelSource::buried (source.rs:126-138), asked where the world has been changed.
- physics.ron is found by a path relative to the working directory with a compiled-in fallback (scene_sim.rs:39-41; voxel-sim/src/data.rs:16-17, :164-171), parsed with deny_unknown_fields (data.rs:20, :38, :66, :110, :134) and loaded twice per simulation (scene_sim.rs:45 and :461).
- A renderer is created anew on every window resize and everything scene-side is applied again: materials, environment, effects, prefab table, body models and run-time body slots (viewer.rs:630-663, :585-593).

## Gaps

- No scene description at all: no type, no file, no loader. The scene is the body of main() (main.rs:2249-2735) plus function calls into alpine*.rs.
- No generator registry: nothing maps a name and a parameter block to a VoxelSource; AlpineSource's numbers (octave tables alpine.rs:1020-1024, lake level :996, forest constants) are literals with a few builder methods.
- No asset registry or stable asset ids for prefabs, body kinds, effects or gases; no asset file format for voxel models (VoxelModel exists only as from_fn, place.rs:124-158).
- No file form for the edit layer (EditLayer's fields are private, no serialisation; edit.rs:221-238) and no save of anything the simulation holds: bodies, joints, soft bodies, gas volumes, sheets and their springs (springs are a Vec inside the Sheeted resource, voxel-sim/src/sheet.rs:2327).
- No entities for camera, spawn, sun, cloud, wind zone, particle zone, emitter or tour stop: they are fields and Vec entries of Environment/Effects built once (effects.rs:391-401).
- No hand-placed layer in use and no free placement: PlacementList (place.rs:83-122) is the only non-procedural Placements and no scene uses it; placements cannot rotate.
- No content-neutral queries for 'ground height at (x,z)', 'water level at (x,z)' or a scene scalar field; the app calls AlpineSource::height_m, water_level and forest_density directly (main.rs:2262-2289, :2723-2726; alpine_effects.rs:31, :457, :566).
- No anchors in data: every effect instance and tour stop is 'spawn + offset, snapped to ground or lake' computed in code (alpine_effects.rs:29-31, :456-457, :491, :566-586), and the spawn itself is a search (main.rs:2273-2292).
- The far tree has no placement layer and no edits, so nothing placed or built by hand has an engine-made far view beyond the near tree; the alpine far forest is hand-written stand-in code (alpine.rs:1893-1962).
- No material data file and no single record joining a material's look with its matter; sward colours are hand-derived constants (alpine.rs:88-102).
- No role names for materials the engine or tools need ('liquid for sheets', build/pour materials): the app passes alpine::mat::WATER/ROCK (main.rs:2740; viewer.rs:428-430, :1059).
- No persistent sources for things that go on: a gas is a one-off emit (scene_sim.rs:1398-1407), a spring has no id and cannot be removed, particle bursts are fire-and-forget (particles.rs:579-585).
- No cache key derived from scene data; no way for content outside the engine crate to contribute to content_fingerprint (cache.rs:31-48).
- No input mapping or game loop outside viewer.rs; tool verbs and their numbers are literals in the key handler (viewer.rs:1657-1758).
- No time of day or any scene state that changes on a schedule; Environment is set once (main.rs:2600-2604).
- Engine and simulation unit tests have no test content of their own (place.rs:1958, 1992, 2053; voxel-sim/src/tests.rs:361).

## Recommendations

As input to a design, from what the code is today.

What I would do:
1. Draw the line as: SCENE = world frame (near depth, far-field rule) + materials (look and matter in one record, name and id pinned) + an ordered content stack (base generator by name with parameters; placement layers = asset list + rule or list; edits) + assets (voxel models generated or stored, body kinds, soft kinds, gas kinds, effect definitions) + environment (sun, atmosphere, wind) + entities with transforms (start camera, cloud, particle zones, wind zones, emitters, bookmarks, and later bodies, joints, soft bodies, springs, gas sources, lights) + simulation settings. RUN = everything in Args that is not seed, depth, sun, haze, exposure, start yaw/pitch.
2. Keep generators and placement rules as code, registered by name, parameterised by data. The terrain function, the forest rule and the tree builder are several thousand lines whose comments record measured reasons; turning them into data would be the over-engineering the user warned against. The scene file names them and carries their numbers.
3. Move alpine.rs, alpine_place.rs, alpine_effects.rs and noise.rs out of voxel-engine into a content crate, and have content supply its own cache fingerprint. Expect one full rebuild of the cached worlds; LV_WORLD_HASH (main.rs:386-403) gives a hash to prove the move changed nothing, and the standing rule applies: --stream-test with --edit-test and lod_truth.sh before committing.
4. First deliverable as a mechanical step: have the existing code EMIT the alpine scene description (materials, stack, effects, entities with resolved positions), then load it back and build from it, comparing world hash and a headless picture. That gets the test scene to 'a scene like any other' without rewriting any generator.
5. Give names to everything now referred to by index (prefabs, effects, body kinds, emitters), resolving to indices at load. Most of the hard-wiring in main.rs, viewer.rs and scene_sim.rs is already by-name lookups waiting for this.
6. Store resolved absolute transforms for instances in the scene file, and keep the 'spawn + offset, stand on ground' logic as authoring code in the alpine content crate that produces them. A small snap-to-ground attribute could come later with the editor; an expression language should not.
7. Add the two or three queries the app needs from any content (ground under a point, water level at a point) to the engine side, so viewer.rs loses its ground closure and mat::WATER.
8. Treat the far tree as engine policy derived from the same stack, and note that until the placement layer and edits reach it, hand-placed content stops at the near tree's edge.

What I would not do:
- Put viewer tools (dig, blast, pour, throw, bridge) or their numbers in the scene: they are editor/game verbs. Only the things they create are scene entities.
- Put trace share, governor floor, resolution, light budget, quick start or cache policy in the scene.
- Merge the simulation's ECS world with an authoring world by sharing it across threads: the simulation thread's ownership and the snapshot hand-over are what keep the frame rate independent of the step.
- Store the 180 tree models as voxel data in the scene file: name their generator; they are rebuilt in seconds.
- Change material ids or layer order casually: both are baked into cached worlds and into body model numbers.
- Try to express the scene's own far-forest stand-ins in data; they should go away when the engine's placement LOD serves the far tree.

## Open questions

- Is the spawn a stored position or a rule? Today it depends on seed and depth, and --pos silently moves the storm, the emitters and the tour with it (main.rs:2297-2300, :2315-2318). Was that intended, or should scene instances be fixed in the world?
- Is the far tree a property of a scene (scale 16 m, depth 9) or something the engine always derives? And should placed and hand-built content appear in it - which is new engine work, not format work?
- Does a scene file also hold run-time state (bodies at rest, dug craters, sheets of water, smoke) - a saved session - or only the authored scene, with sessions saved separately on top?
- One liquid or several? The sheet renderer takes a single material id and the simulation treats any Phase::Liquid alike.
- Who owns physics.ron: the scene, or the project across scenes? Its header calls it 'the physical side of the test scene' (assets/physics.ron:1-4) but body, soft and gas kinds read like a shared library.
- Are the particle effects 'smoke', 'blast smoke' and 'blast dust' (alpine_effects.rs:283-303, :414-455) dead since smoke and dust became simulation gases? Nothing bursts them now; the smoke/own-layer branch in flight may answer this.
- What happens to saved edits when the generator under them changes (the cache fingerprint changes on any edit to the content source)? Edits are stored in absolute voxels over whatever the source generates.
- Should sub-seeds and constants now literal in code (scatter 0xB01D, compose 0x51A6, cloud seed 7, octave tables) be exposed as scene parameters, or left as the generator's own?
- Units in the file: metres f64 for entities and voxels i64 for placements and edits, as the code has them, or one unit throughout?
- Where does scene time start and can the sun move? Effects are a function of time_s and clouds are baked for one sun direction.
- I could not run anything, so the actual auto-spawn coordinates for seed 1337 at depth 10 are not in this report; they are logged as 'auto spawn: x,y,z' at start-up (main.rs:2290) and would be needed to write resolved positions into a first scene file.
- The four in-flight branches (water/lake-in-motion, water/meets-physics, smoke/own-layer, fix/midair-freeze) touch scene_sim.rs, viewer.rs and the Snapshot; line numbers and some hand-over shapes cited here will move when they land.