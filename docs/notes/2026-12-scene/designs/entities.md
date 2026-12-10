# Design B: everything authored is an entity

**The scene is its entity list (entity model first; voxels behind entities, in stores)**

## Thesis

1. A scene IS a list of entities in text, and nothing else is authored. One grammar, one reader: a scene, a library of materials or effects, and a template are all the same file - a list of `(id, name, parent, at, turn, scale, <kind>: (fields) ...)`.
2. An entity IS a stable u64 id (never an ECS slot, never reused), a name, an optional parent and transform (f64 metres; yaw, pitch, roll in degrees; scale), and components whose kinds are registered under short names. The terrain generator, each placement rule, each model set, each hand-placed model, the sun, air, wind, a cloud, a rain zone, an emitter, a camera, a tour stop, a spring, a body, a joint, a trigger, a light are entities. So are the definitions they name - a material, an effect, a kind of body or gas - kept in library files.
3. The one idea: the list is the truth, and everything that runs is a projection of it, redone only for what a change dirtied. A registry entry per kind says how its fields are read and written (a plain serde struct; each top-level field kept as its RON text), its defaults, its version, where it lives (main thread, simulation, voxel stack) and what a change to it costs (nothing, a re-upload, a box of voxels rebuilt, the world reopened).
4. One authored entity may stand for many things: a scatter rule for a million boulders, a `bridge` for sixty planks and their joints, a `generator` for 65 km of ground. The entity is the source; what it makes is never listed.
5. Voxels are not entities and are not in the text. Bulk lives in stores, each owned by exactly one entity: a model's voxels (`.lvm`, owned by a `model` entity), the scene's hand-made edits (`.lve`, owned by the `edits` entity), and at run time the session's edit layer (kept in a save game). Generated ground is stored nowhere.
6. Two worlds of the engine's own 416-line ECS that never share memory: the document on the main thread and the simulation's on its thread, joined by the id - commands in as data, a snapshot out that carries ids.
7. Editing is a command on the list with an inverse (undo). Play is a session derived from the list (a Sim, and an empty run-time edit layer over the authored one); stop is dropping it. A save game is the session's layer and state, naming the scene.
8. An unchanged scene costs a frame one comparison of a dirty word. The renderer goes on taking the Effects, Environment and body lists it takes today.
9. What I decided against the notes: no entities generated at open (editor-and-app, recommendation 6). The alpine storm, tour and spawn are concrete entities with stored positions; the code that computes them becomes `alpine::author(seed, depth, pos)`, which WRITES the list. `--seed` and `--pos` call it in memory, so every script keeps working.
10. Checked against the code, not only the notes: ron 0.12.2's `Value` cannot hold an enum variant's name (ron-0.12.2/src/value/mod.rs:24-34), so it cannot be the dynamic value; its `RawValue` can hold a field's text (src/value/raw.rs:93-131; captured at src/de/mod.rs:623-639), which is what the registry is built on. No new dependency, no reflection, no parser of our own.

## The alpine scene in this format

// ============================================================================
// FOUR FILES, one grammar (RON as ron 0.12.2 reads it). An entity is a struct:
// the keys id, name, parent, at, turn, scale, off, from, over, tags are the
// entity's own; EVERY OTHER KEY IS A COMPONENT KIND registered by name.
// A field left out has its kind's default. `at` is metres (f64), `turn` is
// (yaw, pitch, roll) in degrees, yaw 0 = +X as types.rs:135 has it.
//
//   assets/scenes/alpine/alpine.scene.ron     the scene. Written by `voxel --author alpine`
//                                             = alpine::author(seed 1337, depth 10, pos None)
//   assets/scenes/alpine/materials.scene.ron  library: 31 materials, look and matter in one entity
//   assets/scenes/alpine/effects.scene.ron    library: 2 kinds of rain, 23 particle effects
//   assets/lib/kinds.scene.ron                library: bodies, soft things, gases (kept by hand)
//
// Numbers marked /*T*/ come out of the terrain function (a height under a
// point, the shore found by a march). alpine::author writes them. I could run
// nothing for this design, so they are stand-ins of the right size. Known for
// certain: spawn x, z and its rounded y ("auto spawn: 30128,1354,30788", 475
// times in earlier run logs); every offset; every other number, read from
// alpine_effects.rs, alpine.rs:52-104, alpine_place.rs:150-177, physics.ron.
// ============================================================================

// ==================== assets/scenes/alpine/alpine.scene.ron ====================
(
    format: 1,
    title: "Alpine forest: the acceptance test scene",
    needs: ["alpine"],                    // registered code this scene names (the alpine content crate)
    uses: ["materials.scene.ron", "effects.scene.ron", "../../lib/kinds.scene.ron"],
    entities: [
        // ---- the voxel world: frame, generator, models, placement layers, edits ----
        (id: 1, name: "World",
            world: (depth: 10, block: 16, lod_seed: 0x51A6, far: Some((voxel_m: 16.0, depth: 9)))),
        (id: 2, name: "Terrain",
            generator: (kind: "alpine", version: 1, seed: 1337,
                        params: (water_level_m: 1152.0, own_forest: false))),
        (id: 3, name: "Boulder models",
            models: (kind: "alpine.boulders", version: 1, prefix: "boulder", params: (count: 5))),
        (id: 4, name: "Tree models",       // 3 species x 15 heights x 4 shapes = tree/0 .. tree/179
            models: (kind: "alpine.trees", version: 1, prefix: "tree", params: ())),
        (id: 5, name: "Boulders",
            scatter: (order: 0,
                      models: [("boulder/0", 1.0), ("boulder/1", 1.0), ("boulder/2", 1.0), ("boulder/3", 1.0), ("boulder/4", 1.0)],
                      plot: 6, seed: 0xB01D, sunk: 6, whole_blocks: false,
                      density: "alpine.open_ground", ground: "ground")),
        (id: 6, name: "Forest",
            rule: (order: 1, kind: "alpine.forest", version: 1, models: "tree/*", params: ())),
        (id: 7, name: "Authored edits", edits: ()),      // no file yet: nothing has been built by hand

        // ---- light and air ----
        (id: 20, name: "Sun",  sun: (azimuth: 125.0, elevation: 34.0, radius: 0.012, intensity: 1.75)),
        (id: 21, name: "Air",  air: (haze: 0.000011, haze_height_m: 1400.0)),
        (id: 22, name: "Wind", wind: (direction: (0.8, 0.6), strength: 1.25, gust_m: 9.0, speed_m_s: 3.2, reach_m: 14.0)),

        // ---- the storm over the lake's near shore: one group; move it and all of it moves ----
        (id: 30, name: "Storm", at: (29568.0, /*T*/ 1152.0, 30458.0)),
        (id: 31, name: "Storm cloud", parent: 30, at: (0.0, 150.0, 0.0),
            cloud: (radius_m: 170.0, height_m: 95.0, color: (0.86, 0.87, 0.9), cell_m: 5.0, sun_through: 0.22, veil_per_m: 0.004, seed: 7)),
        (id: 32, name: "Storm wind", parent: 30, wind_zone: (radius_m: 190.0, extra: 1.6)),
        (id: 33, name: "Rain", parent: 30,
            particle_zone: (kind: "rain", radius_m: 95.0, below_m: 110.0, above_m: 150.0)),
        (id: 34, name: "Rain from afar", parent: 30,
            particle_zone: (kind: "rain, from afar", radius_m: 95.0, below_m: 110.0, above_m: 150.0)),
        (id: 35, name: "Leaves", parent: 30, emitter: (effect: "storm leaves", follow_m: 150.0, ride_m: 38.0)),
        (id: 36, name: "Whitecaps", parent: 30, emitter: (effect: "whitecaps", follow_m: 170.0, ride_m: 6.0)),
        (id: 37, name: "Shore foam", parent: 30, emitter: (effect: "shore foam", follow_m: 900.0, ride_m: 6.0)),
        (id: 38, name: "Motes in the meadow", at: (30108.0, /*T*/ 1329.6, 30780.0),
            emitter: (effect: "motes", follow_m: 70.0, ride_m: 0.5)),

        // ---- cameras: where it starts, bookmarks, the benchmark, the tour ----
        (id: 50, name: "Spawn", at: (30128.0, /*T*/ 1354.0, 30788.0), turn: (180.0, -6.0, 0.0),
            camera: (fov_deg: 60.0, exposure: 1.0, start: true)),
        (id: 51, name: "Vista", at: (30128.0, /*T*/ 5930.0, 30788.0), turn: (225.0, -6.0, 0.0),
            view: (caption: "4,600 m over the spawn: the ranges run to the horizon")),
        (id: 52, name: "Benchmark flight", at: (30128.0, /*T*/ 1354.0, 30788.0), turn: (180.0, -6.0, 0.0),
            flight: (speed_m_s: 40.0, agl_m: 34.0)),          // kind registered by the viewer, not the engine
        (id: 60, name: "Tour", tour: ()),
        (id: 61, name: "Tour 1", parent: 60, at: (30128.0, /*T*/ 1354.0, 30788.0), turn: (188.0, -7.0, 0.0),
            view: (n: 1, caption: "the valley from where it starts: a storm stands over the lake's near shore",
                   stay_s: 6.0, turn_deg_s: 3.0)),
        (id: 62, name: "Tour 2", parent: 60, at: (29700.0, 1156.0, 30250.0), turn: (122.0, 5.0, 0.0),
            view: (n: 2, caption: "the cloud is mist in big voxels: lit through, with its shadow and its image in the lake",
                   stay_s: 8.0, walk_m_s: 1.5)),
        (id: 63, name: "Tour 3", parent: 60, at: (29560.0, /*T*/ 1153.7, 30455.0), turn: (222.0, -9.0, 0.0),
            view: (n: 3, caption: "rain lands: each drop stops where it meets water, leaf or ground, and leaves a ring",
                   stay_s: 10.0, walk_m_s: 0.5, turn_deg_s: -1.5, on_foot: true)),
        (id: 64, name: "Tour 4", parent: 60, at: (29598.0, /*T*/ 1154.2, 30484.0), turn: (205.0, -16.0, 0.0),
            view: (n: 4, caption: "wind in the storm: the grass leans hard with the gusts",
                   stay_s: 9.0, walk_m_s: 0.35, turn_deg_s: 2.0, on_foot: true)),
        (id: 65, name: "Tour 5", parent: 60, at: (29598.0, /*T*/ 1155.1, 30484.0), turn: (300.0, 6.0, 0.0),
            view: (n: 5, caption: "in the storm's wind: leaves torn from the trees in each gust and carried inland; turning to the lake, whitening under the same gusts",
                   stay_s: 13.0, turn_deg_s: -6.0, on_foot: true)),
        (id: 66, name: "Tour 6", parent: 60, at: (30114.0, /*T*/ 1330.7, 30782.0), turn: (200.0, -20.0, 0.0),
            view: (n: 6, caption: "away from the storm, a breeze: the same grass at head height",
                   stay_s: 9.0, walk_m_s: 0.4, turn_deg_s: 2.0, on_foot: true)),
        (id: 67, name: "Tour 7", parent: 60, at: (30108.0, /*T*/ 1331.1, 30780.0), turn: (215.0, -4.0, 0.0),
            view: (n: 7, caption: "motes: they show where the sun reaches them (a ray from each) and are gone where they touch a leaf - B throws sparks",
                   stay_s: 10.0, walk_m_s: 0.3, turn_deg_s: 3.0, on_foot: true)),
        (id: 68, name: "Tour 8", parent: 60, at: (/*T*/ 29781.7, /*T*/ 1153.8, /*T*/ 30121.2), turn: (/*exact from the emitter*/ -177.49, -14.0, 0.0),
            view: (n: 8, caption: "a calm shore: foam where the waves run up it, begun where rays find the water shallow",
                   stay_s: 12.0, turn_deg_s: 1.5, on_foot: true)),

        // ---- the simulation this scene runs, and the names tools ask the scene for ----
        (id: 70, name: "Simulation",
            physics: (tick_hz: 60.0, substeps: 4, gravity: (0.0, -9.81, 0.0)),
            liquids: (steps_hz: 30.0, most_a_step: 4096, most_made: 2097152),
            gases: (steps_hz: 30.0),
            rubble: (after_s: 1.0, most_a_step: 8),
            sheets: ()),                                   // SheetConfig::default()
        (id: 71, name: "Roles", roles: (sheet_liquid: "water", build: "rock", pour: "water")),
    ],
)

// ==================== assets/scenes/alpine/materials.scene.ron ====================
// `material.id` is the byte in every voxel: pinned. The alpine generator was compiled
// against these names and bytes (alpine::mat) and refuses to open over a table that disagrees.
// No `matter`: solid of middling weight, unless clear (a liquid) or swaying (nothing) - data.rs:182-209.
(
    format: 1,
    title: "Alpine materials: how each looks and what it is to a body",
    entities: [
        (id: 101, name: "grass",   material: (id: 1,  albedo: (0.105, 0.175, 0.045), variation: 0.3,  macro_variation: 0.35, roughness: 0.8, foliage: true), matter: (density: 1400.0, friction: 0.65, restitution: 0.02)),
        (id: 102, name: "dirt",    material: (id: 2,  albedo: (0.16, 0.11, 0.07),    variation: 0.22, macro_variation: 0.2),  matter: (density: 1500.0, friction: 0.7,  restitution: 0.02)),
        (id: 103, name: "stone",   material: (id: 3,  albedo: (0.22, 0.22, 0.23),    variation: 0.16, macro_variation: 0.2),  matter: (density: 2650.0, friction: 0.75, restitution: 0.08)),
        (id: 104, name: "snow",    material: (id: 4,  albedo: (0.86, 0.89, 0.94),    variation: 0.03, macro_variation: 0.05), matter: (density: 400.0,  friction: 0.25, restitution: 0.0)),
        (id: 105, name: "sand",    material: (id: 5,  albedo: (0.45, 0.4, 0.28),     variation: 0.12, macro_variation: 0.15), matter: (density: 1600.0, friction: 0.6,  restitution: 0.01)),
        (id: 106, name: "water",   material: (id: 6,  albedo: (0.026, 0.117, 0.124), roughness: 0.02, transparent: true, absorb: (1.05, 0.21, 0.15), f0: 0.02), matter: (phase: Liquid, density: 1000.0)),
        (id: 107, name: "rock",    material: (id: 7,  albedo: (0.265, 0.25, 0.235),  variation: 0.22, macro_variation: 0.3),  matter: (density: 2700.0, friction: 0.8,  restitution: 0.08)),
        (id: 108, name: "meadow",  material: (id: 8,  albedo: (0.15, 0.2, 0.06),     variation: 0.28, macro_variation: 0.4,  roughness: 0.8, foliage: true), matter: (density: 1400.0, friction: 0.65, restitution: 0.02)),
        (id: 109, name: "scree",   material: (id: 9,  albedo: (0.33, 0.31, 0.29),    variation: 0.28, macro_variation: 0.25), matter: (density: 1900.0, friction: 0.85, restitution: 0.03)),
        (id: 110, name: "bark",    material: (id: 10, albedo: (0.13, 0.09, 0.06),    variation: 0.35, macro_variation: 0.1,  hard_faces: true), matter: (density: 620.0, friction: 0.55, restitution: 0.12)),
        (id: 111, name: "spruce",        material: (id: 11, albedo: (0.034, 0.082, 0.034), variation: 0.4,  macro_variation: 0.25, roughness: 0.8, foliage: true), matter: (phase: Nothing)),
        (id: 112, name: "spruce-inner",  material: (id: 12, albedo: (0.02, 0.05, 0.024),   variation: 0.4,  macro_variation: 0.25, roughness: 0.8, foliage: true), matter: (phase: Nothing)),
        (id: 113, name: "spruce-tip",    material: (id: 13, albedo: (0.066, 0.14, 0.044),  variation: 0.35, macro_variation: 0.25, roughness: 0.8, foliage: true), matter: (phase: Nothing)),
        (id: 114, name: "larch",         material: (id: 14, albedo: (0.095, 0.16, 0.038),  variation: 0.35, macro_variation: 0.25, roughness: 0.8, foliage: true), matter: (phase: Nothing)),
        (id: 115, name: "larch-tip",     material: (id: 15, albedo: (0.17, 0.24, 0.05),    variation: 0.3,  macro_variation: 0.25, roughness: 0.8, foliage: true), matter: (phase: Nothing)),
        (id: 116, name: "needle-litter", material: (id: 16, albedo: (0.185, 0.12, 0.062),  variation: 0.3,  macro_variation: 0.25), matter: (density: 900.0,  friction: 0.6, restitution: 0.01)),
        (id: 117, name: "moss",          material: (id: 17, albedo: (0.085, 0.15, 0.036),  variation: 0.3,  macro_variation: 0.2,  roughness: 0.8, foliage: true), matter: (density: 1200.0, friction: 0.6, restitution: 0.01)),
        (id: 118, name: "flower-yellow", material: (id: 18, albedo: (0.78, 0.56, 0.05),    variation: 0.1,  roughness: 0.8, foliage: true, sways: true)),
        (id: 119, name: "flower-white",  material: (id: 19, albedo: (0.85, 0.85, 0.8),     variation: 0.08, roughness: 0.8, foliage: true, sways: true)),
        (id: 120, name: "flower-violet", material: (id: 20, albedo: (0.34, 0.15, 0.56),    variation: 0.12, roughness: 0.8, foliage: true, sways: true)),
        (id: 121, name: "grass-dry",     material: (id: 21, albedo: (0.29, 0.26, 0.105),   variation: 0.25, macro_variation: 0.2,  roughness: 0.8, foliage: true), matter: (density: 1400.0, friction: 0.65, restitution: 0.02)),
        (id: 122, name: "arolla",        material: (id: 22, albedo: (0.028, 0.076, 0.048), variation: 0.4,  macro_variation: 0.25, roughness: 0.8, foliage: true), matter: (phase: Nothing)),
        (id: 123, name: "arolla-tip",    material: (id: 23, albedo: (0.055, 0.125, 0.07),  variation: 0.35, macro_variation: 0.25, roughness: 0.8, foliage: true), matter: (phase: Nothing)),
        (id: 124, name: "lakebed",       material: (id: 24, albedo: (0.21, 0.2, 0.165),    variation: 0.25, macro_variation: 0.25), matter: (density: 1700.0, friction: 0.55, restitution: 0.01)),
        (id: 125, name: "grass-blade",   material: (id: 25, albedo: (0.105, 0.175, 0.045), variation: 0.3,  macro_variation: 0.35, roughness: 0.8, foliage: true, sways: true)),
        (id: 126, name: "straw-blade",   material: (id: 26, albedo: (0.29, 0.26, 0.105),   variation: 0.25, macro_variation: 0.2,  roughness: 0.8, foliage: true, sways: true)),
        // the sward from afar: turf and blades as one colour, for cells coarser than a voxel (alpine.rs:88-102)
        (id: 127, name: "grass-sward",        material: (id: 27, albedo: (0.1189, 0.1814, 0.0495), variation: 0.3,  macro_variation: 0.35, roughness: 0.8, foliage: true), matter: (density: 1400.0, friction: 0.65, restitution: 0.02)),
        (id: 128, name: "grass-sward-bloom",  material: (id: 28, albedo: (0.1285, 0.1873, 0.0521), variation: 0.3,  macro_variation: 0.35, roughness: 0.8, foliage: true), matter: (density: 1400.0, friction: 0.65, restitution: 0.02)),
        (id: 129, name: "meadow-sward",       material: (id: 29, albedo: (0.1301, 0.1876, 0.0533), variation: 0.28, macro_variation: 0.4,  roughness: 0.8, foliage: true), matter: (density: 1400.0, friction: 0.65, restitution: 0.02)),
        (id: 130, name: "meadow-sward-bloom", material: (id: 30, albedo: (0.1397, 0.1936, 0.0556), variation: 0.28, macro_variation: 0.4,  roughness: 0.8, foliage: true), matter: (density: 1400.0, friction: 0.65, restitution: 0.02)),
        (id: 131, name: "forest-floor-sward", material: (id: 31, albedo: (0.1445, 0.1747, 0.0553), variation: 0.3,  macro_variation: 0.3,  roughness: 0.8, foliage: true), matter: (density: 1300.0, friction: 0.65, restitution: 0.02)),
    ],
)

// ==================== assets/scenes/alpine/effects.scene.ron ====================
// Effects are handed to the renderer in the order of their ids (today's order: 32 at most).
// `on_hit` names an effect; the index is found at load. Defaults are ParticleEffect::default().
(
    format: 1,
    title: "Alpine effects: rain, the storm's particles, what a dig and a blast throw",
    entities: [
        (id: 201, name: "rain", particle_kind: (color: (0.86, 0.92, 1.0, 0.75), width_m: 0.02, streak_s: 0.05, velocity: (2.6, -9.5, 1.5),
            density: 0.55, range_m: 44.0, near_m: 2.5, glow: 0.7, lands: true,
            splash: Some((color: (0.9, 0.95, 1.0, 0.85), size_m: 0.22, time_s: 0.2, water_size_m: 0.55, water_time_s: 0.7)))),
        (id: 202, name: "rain, from afar", particle_kind: (color: (0.8, 0.86, 0.96, 0.5), width_m: 0.075, streak_s: 0.22, velocity: (2.6, -9.5, 1.5),
            density: 0.0065, range_m: 1800.0, near_m: 110.0, min_width_px: 1.0, glow: 0.6, lands: true)),

        (id: 211, name: "storm leaves", effect: (shape: Box((30.0, 3.0, 30.0)), snap: Foliage, snap_reach_m: 70.0, rate: 11000.0,
            life_s: (6.0, 10.0), spread: 0.5, speed: (0.6, 2.4), gravity: 1.7, drag: 1.2, wind: 0.9, turbulence: 9.0,
            collide: Stick, through_foliage: true, floats: true, size_m: (0.1, 0.1),
            color: ((0.7, 0.8, 0.46, 1.0), (0.72, 0.72, 0.4, 1.0), (0.68, 0.6, 0.34, 0.0)), color_mid_at: 0.8, streak_s: 0.03,
            range_m: 260.0, collide_m: 120.0, clear_s: 0.4, rest_s: 3.0, gusts: 0.4, flutter_hz: 2.5, on_hit: Some(("ring on water", 1)))),
        (id: 212, name: "ring on water", effect: (snap: Water, life_s: (0.7, 1.0), size_m: (0.25, 0.7),
            color: ((0.9, 0.95, 1.0, 0.8), (0.9, 0.95, 1.0, 0.8), (0.9, 0.95, 1.0, 0.8)), flat: true, ring: true, glow: 0.4)),
        (id: 213, name: "whitecaps", effect: (shape: Box((48.0, 1.0, 48.0)), snap: Water, snap_reach_m: 70.0, rate: 110000.0,
            life_s: (0.8, 1.8), wind: 0.6, floats: true, size_m: (0.25, 0.25),
            color: ((0.95, 0.97, 1.0, 0.0), (0.95, 0.97, 1.0, 0.85), (0.95, 0.97, 1.0, 0.0)), color_mid_at: 0.2,
            flat: true, glow: 0.2, range_m: 320.0, lace: 0.4, gusts: 0.6)),
        (id: 214, name: "shore foam", effect: (shape: Box((45.0, 1.0, 45.0)), snap: Shallows(0.6), snap_reach_m: 70.0, rate: 60000.0,
            life_s: (5.0, 9.0), size_m: (0.1875, 0.1875),
            color: ((0.96, 0.98, 1.0, 0.0), (0.96, 0.98, 1.0, 0.85), (0.96, 0.98, 1.0, 0.0)), color_mid_at: 0.15,
            flat: true, glow: 0.15, range_m: 500.0, lace: 0.55, swash: (0.5, 0.28))),
        (id: 215, name: "motes", effect: (shape: Sphere(10.0), rate: 260.0, burst: 1800, life_s: (6.0, 12.0), spread: 1.0, speed: (0.05, 0.3),
            gravity: -0.03, drag: 0.8, wind: 0.25, turbulence: 1.3, collide: Die, size_m: (0.03, 0.03),
            color: ((1.0, 0.96, 0.7, 0.0), (1.0, 0.96, 0.7, 0.95), (1.0, 0.92, 0.6, 0.0)), color_mid_at: 0.3,
            glow: 0.9, lit: 0.0, range_m: 110.0, collide_m: 45.0, near_m: 1.2, needs_sun: 0.92, backdrop_m: 300.0)),
        (id: 216, name: "sparks", effect: (shape: Sphere(0.15), burst: 400, life_s: (0.9, 2.6), spread: 0.8, speed: (3.0, 9.0),
            gravity: 9.8, drag: 0.4, wind: 0.1, collide: Bounce(0.5), size_m: (0.04, 0.025),
            color: ((1.0, 0.95, 0.7, 1.0), (1.0, 0.6, 0.15, 1.0), (0.8, 0.15, 0.03, 0.0)), color_mid_at: 0.4, streak_s: 0.03,
            glow: 1.0, lit: 0.0, range_m: 200.0, collide_m: 150.0, on_hit: Some(("spark bits", 2)))),
        (id: 217, name: "spark bits", effect: (life_s: (0.25, 0.6), spread: 0.7, speed: (0.8, 2.5), gravity: 9.8, drag: 0.5, collide: Die,
            size_m: (0.022, 0.012), color: ((1.0, 0.8, 0.4, 1.0), (1.0, 0.5, 0.1, 1.0), (0.7, 0.1, 0.02, 0.0)), streak_s: 0.03, glow: 1.0, lit: 0.0)),
        (id: 218, name: "dust", effect: (shape: Sphere(0.45), burst: 260, life_s: (0.7, 2.2), spread: 0.75, speed: (0.4, 2.6),
            gravity: 1.6, drag: 2.2, wind: 0.7, turbulence: 1.5, collide: Die, through_foliage: true, size_m: (0.06, 0.13),
            color: ((0.52, 0.45, 0.33, 0.85), (0.56, 0.5, 0.4, 0.5), (0.6, 0.55, 0.47, 0.0)), color_mid_at: 0.35,
            range_m: 250.0, near_m: 0.6, clear_s: 0.25)),
        (id: 219, name: "smoke", effect: (shape: Sphere(0.9), burst: 700, life_s: (1.8, 5.5), spread: 0.9, speed: (0.6, 4.5),
            gravity: -1.1, drag: 1.3, wind: 1.0, turbulence: 2.2, size_m: (0.12, 0.42),
            color: ((0.1, 0.1, 0.1, 0.9), (0.28, 0.27, 0.26, 0.6), (0.5, 0.5, 0.5, 0.0)), color_mid_at: 0.3, lit: 0.85, range_m: 400.0, near_m: 1.0)),

        // rubble: voxel-sized bits in the colour of what was broken
        (id: 220, name: "rubble earth", effect: (shape: Sphere(0.6), burst: 420, life_s: (1.6, 4.5), spread: 0.8, speed: (1.5, 8.0), gravity: 9.8, drag: 0.2, collide: Bounce(0.3), size_m: (0.07, 0.07),
            color: ((0.36, 0.27, 0.18, 1.0), (0.36, 0.27, 0.18, 1.0), (0.36, 0.27, 0.18, 0.0)), color_mid_at: 0.85, range_m: 300.0, collide_m: 100.0, clear_s: 0.12, rest_s: 1.5)),
        (id: 221, name: "rubble rock", effect: (shape: Sphere(0.6), burst: 420, life_s: (1.6, 4.5), spread: 0.8, speed: (1.5, 8.0), gravity: 9.8, drag: 0.2, collide: Bounce(0.3), size_m: (0.07, 0.07),
            color: ((0.5, 0.5, 0.5, 1.0), (0.5, 0.5, 0.5, 1.0), (0.5, 0.5, 0.5, 0.0)), color_mid_at: 0.85, range_m: 300.0, collide_m: 100.0, clear_s: 0.12, rest_s: 1.5)),
        (id: 222, name: "rubble sand", effect: (shape: Sphere(0.6), burst: 420, life_s: (1.6, 4.5), spread: 0.8, speed: (1.5, 8.0), gravity: 9.8, drag: 0.2, collide: Bounce(0.3), size_m: (0.07, 0.07),
            color: ((0.76, 0.7, 0.55, 1.0), (0.76, 0.7, 0.55, 1.0), (0.76, 0.7, 0.55, 0.0)), color_mid_at: 0.85, range_m: 300.0, collide_m: 100.0, clear_s: 0.12, rest_s: 1.5)),
        (id: 223, name: "rubble wood", effect: (shape: Sphere(0.6), burst: 420, life_s: (1.6, 4.5), spread: 0.8, speed: (1.5, 8.0), gravity: 9.8, drag: 0.2, collide: Bounce(0.3), size_m: (0.07, 0.07),
            color: ((0.32, 0.22, 0.14, 1.0), (0.32, 0.22, 0.14, 1.0), (0.32, 0.22, 0.14, 0.0)), color_mid_at: 0.85, range_m: 300.0, collide_m: 100.0, clear_s: 0.12, rest_s: 1.5)),
        (id: 224, name: "rubble turf", effect: (shape: Sphere(0.6), burst: 420, life_s: (1.6, 4.5), spread: 0.8, speed: (1.5, 8.0), gravity: 9.8, drag: 0.2, collide: Bounce(0.3), size_m: (0.07, 0.07),
            color: ((0.36, 0.44, 0.2, 1.0), (0.36, 0.44, 0.2, 1.0), (0.36, 0.44, 0.2, 0.0)), color_mid_at: 0.85, range_m: 300.0, collide_m: 100.0, clear_s: 0.12, rest_s: 1.5)),
        (id: 225, name: "rubble snow", effect: (shape: Sphere(0.6), burst: 420, life_s: (1.6, 4.5), spread: 0.8, speed: (1.5, 8.0), gravity: 9.8, drag: 0.2, collide: Bounce(0.3), size_m: (0.07, 0.07),
            color: ((0.93, 0.95, 0.97, 1.0), (0.93, 0.95, 0.97, 1.0), (0.93, 0.95, 0.97, 0.0)), color_mid_at: 0.85, range_m: 300.0, collide_m: 100.0, clear_s: 0.12, rest_s: 1.5)),

        // debris: lumps of four voxels, for a great blast; each knocks up dust where it comes down
        (id: 226, name: "debris earth", effect: (shape: Sphere(4.0), burst: 170, life_s: (2.5, 7.0), spread: 0.7, speed: (5.0, 21.0), gravity: 9.8, drag: 0.05, collide: Bounce(0.25), size_m: (0.25, 0.25),
            color: ((0.36, 0.27, 0.18, 1.0), (0.36, 0.27, 0.18, 1.0), (0.36, 0.27, 0.18, 0.0)), color_mid_at: 0.9, range_m: 3000.0, collide_m: 500.0, clear_s: 0.35, rest_s: 2.5, on_hit: Some(("dust", 1)))),
        (id: 227, name: "debris rock", effect: (shape: Sphere(4.0), burst: 170, life_s: (2.5, 7.0), spread: 0.7, speed: (5.0, 21.0), gravity: 9.8, drag: 0.05, collide: Bounce(0.25), size_m: (0.25, 0.25),
            color: ((0.5, 0.5, 0.5, 1.0), (0.5, 0.5, 0.5, 1.0), (0.5, 0.5, 0.5, 0.0)), color_mid_at: 0.9, range_m: 3000.0, collide_m: 500.0, clear_s: 0.35, rest_s: 2.5, on_hit: Some(("dust", 1)))),
        (id: 228, name: "debris sand", effect: (shape: Sphere(4.0), burst: 170, life_s: (2.5, 7.0), spread: 0.7, speed: (5.0, 21.0), gravity: 9.8, drag: 0.05, collide: Bounce(0.25), size_m: (0.25, 0.25),
            color: ((0.76, 0.7, 0.55, 1.0), (0.76, 0.7, 0.55, 1.0), (0.76, 0.7, 0.55, 0.0)), color_mid_at: 0.9, range_m: 3000.0, collide_m: 500.0, clear_s: 0.35, rest_s: 2.5, on_hit: Some(("dust", 1)))),
        (id: 229, name: "debris snow", effect: (shape: Sphere(4.0), burst: 170, life_s: (2.5, 7.0), spread: 0.7, speed: (5.0, 21.0), gravity: 9.8, drag: 0.05, collide: Bounce(0.25), size_m: (0.25, 0.25),
            color: ((0.93, 0.95, 0.97, 1.0), (0.93, 0.95, 0.97, 1.0), (0.93, 0.95, 0.97, 0.0)), color_mid_at: 0.9, range_m: 3000.0, collide_m: 500.0, clear_s: 0.35, rest_s: 2.5, on_hit: Some(("dust", 1)))),

        (id: 230, name: "blast flash", effect: (shape: Sphere(1.2), burst: 70, life_s: (0.12, 0.3), spread: 1.0, speed: (10.0, 30.0), drag: 5.0, size_m: (1.6, 0.6),
            color: ((1.0, 0.97, 0.8, 1.0), (1.0, 0.8, 0.35, 0.9), (1.0, 0.45, 0.1, 0.0)), color_mid_at: 0.4, glow: 1.0, lit: 0.0, range_m: 4000.0, near_m: 2.0)),
        (id: 231, name: "blast fire", effect: (shape: Sphere(2.2), burst: 300, life_s: (0.5, 1.5), spread: 0.8, speed: (4.0, 17.0), gravity: -3.5, drag: 2.2, turbulence: 3.0, size_m: (0.7, 1.9),
            color: ((1.0, 0.78, 0.3, 1.0), (0.95, 0.33, 0.06, 0.9), (0.12, 0.11, 0.1, 0.0)), color_mid_at: 0.45, glow: 0.7, lit: 0.0, range_m: 4000.0, near_m: 2.5)),
        // (the two below have no caller since smoke and dust became gases: kept, as the code keeps them)
        (id: 232, name: "blast smoke", effect: (shape: Sphere(2.6), burst: 420, life_s: (4.0, 11.0), spread: 0.5, speed: (3.0, 15.0), gravity: -2.0, drag: 0.8, wind: 1.0, turbulence: 3.0, size_m: (0.8, 3.0),
            color: ((0.09, 0.085, 0.08, 0.95), (0.26, 0.25, 0.24, 0.7), (0.5, 0.5, 0.5, 0.0)), color_mid_at: 0.25, lit: 0.85, range_m: 4000.0, near_m: 3.0)),
        (id: 233, name: "blast dust", effect: (shape: Disc(5.0), burst: 380, life_s: (2.0, 6.0), spread: 0.75, speed: (1.0, 7.0), gravity: 0.8, drag: 1.6, wind: 0.7, turbulence: 2.0, size_m: (0.5, 1.4),
            color: ((0.5, 0.44, 0.33, 0.6), (0.56, 0.5, 0.4, 0.35), (0.6, 0.55, 0.47, 0.0)), color_mid_at: 0.35, range_m: 4000.0, near_m: 3.0)),
    ],
)

// ==================== assets/lib/kinds.scene.ron ====================
// Kept by hand: no ids (each is derived from this file's path and the name), and no tool
// rewrites it, so these comments stay. It is assets/physics.ron's bodies, soft things and
// gases, entity by entity. Shapes are in voxels (6.25 cm): Box(x, y, z), Ball(radius).
(
    format: 1,
    title: "Bodies, soft things and gases",
    entities: [
        (name: "crate",   body_kind: (shape: Box(12, 12, 12), material: "bark")),
        (name: "plank",   body_kind: (shape: Box(40, 3, 8),   material: "bark")),
        (name: "log",     body_kind: (shape: Box(8, 8, 36),   material: "bark")),
        (name: "boulder", body_kind: (shape: Ball(7.5),       material: "rock")),
        (name: "stone",   body_kind: (shape: Ball(3.5),       material: "stone")),
        (name: "slab",    body_kind: (shape: Box(24, 5, 16),  material: "stone")),
        // what soft things are made of
        (name: "tile",    body_kind: (shape: Box(4, 1, 4),    material: "snow")),
        (name: "block",   body_kind: (shape: Box(4, 4, 4),    material: "moss")),
        // mass: kg a point; stretch, shear, bend: metres to a newton
        (name: "cloth", soft_kind: (piece: "tile",  mass: 0.4, stretch: 0.000001, shear: 0.00002, bend: 0.002, damping: 0.4, friction: 0.6)),
        (name: "jelly", soft_kind: (piece: "block", mass: 2.0, stretch: 0.00002,  shear: 0.00004, bend: 0.0,   damping: 0.6, friction: 0.7)),
        // rise, settle: m/s; spread: m2/s; fade, cool: share lost a second
        (name: "smoke", gas_kind: (rise: 4.5, settle: -0.4, spread: 0.35, press: 1.6, swirl: 0.9, drift: 1.0, fade: 0.07, cool: 0.35, colour: (0.17, 0.16, 0.15), thick: 1.2)),
        (name: "dust",  gas_kind: (rise: 2.2, settle: 0.5,  spread: 0.5,  press: 1.2, swirl: 0.6, drift: 1.0, fade: 0.16, cool: 1.4,  colour: (0.46, 0.39, 0.3),   thick: 0.8)),
        (name: "steam", gas_kind: (rise: 2.5, settle: -0.8, spread: 0.9,  press: 0.8, swirl: 0.7, drift: 1.0, fade: 0.45, cool: 0.2,  colour: (0.86, 0.87, 0.9),   thick: 0.5)),
    ],
)

// ---- WHERE EACH PIECE OF THE INVENTORY WENT ----
// Entities above: world frame and far tree (World); seed, terrain, lake level, surface materials, grass,
// flowers, forest floor, shell and buried ground (Terrain: kind `alpine`, code, with its numbers as params
// where the code already takes them - alpine.rs:1047, :1056); forest rule (Forest); tree models (Tree models:
// code, 180 of them, rebuilt in seconds, never stored); boulder models and scatter (Boulder models, Boulders:
// the Scatter of alpine_place.rs:154-177 field for field, its two closures named as fields the generator
// offers); the stack's order (`order`); the edit layer (Authored edits); the 31 materials with their matter;
// sun, haze; wind; storm cloud, wind zone, two rain zones, four emitters; two rain kinds and 23 effects;
// spawn and start camera; vista; benchmark flight; the 8 tour stops; physics step, liquids, gases, the
// rubble and sheet settings; bodies, soft kinds, gases; the three material roles the app used constants for.
// Generated by registered code, named above with parameters: the terrain function, its far-tree instance
// and far canopy stand-ins (inside kind `alpine`, chosen by the frame it is made for); the tree and boulder
// model builders; the forest rule.
// Derived at load, stored nowhere: the gases' wind (the formula of main.rs:2607-2614, now in the scene crate);
// exposure in Environment (from the start camera); prefab, effect, body-model and material indices.
// Not scene content, stays where it is: the five LV_ switches of alpine_effects.rs (read by alpine::author,
// or `--off Rain`, `--set Wind.wind.strength=0`); viewer keys and their numbers; dig rules and caps
// (scene_sim.rs:23-37, 99-135); trace share, governor, resolution, cache policy, tests.
// Still in the engine, not yet data (no second scene needs them): the sky's ground-bounce albedo
// (atmosphere.rs:119-121), the still-water ripple table (shaders/water.glsl:20-38).

## A second, hand-built scene

// ==================== assets/scenes/yard/yard.scene.ron ====================
// Written by hand. No ids: each entity's id is derived from this file's path and its name,
// and a reference is written as a name. The editor, the first time it saves this file,
// writes the same ids out, after which renaming is free.
// Nothing in it is alpine's: the generator is the engine's own `flat`, the models are plain
// boxes of a material (an imported .vox would be the same `model` entity with `file:`).
(
    format: 1,
    title: "A yard: four pillars, a well, two lanterns",
    entities: [
        // ---- this scene's whole material table: four of the 255 ----
        (name: "stone", material: (id: 1, albedo: (0.22, 0.22, 0.23), variation: 0.16, macro_variation: 0.2, hard_faces: true),
                        matter: (density: 2650.0, friction: 0.75, restitution: 0.08)),
        (name: "turf",  material: (id: 2, albedo: (0.105, 0.175, 0.045), variation: 0.3, macro_variation: 0.35, roughness: 0.8, foliage: true),
                        matter: (density: 1400.0, friction: 0.65, restitution: 0.02)),
        (name: "wood",  material: (id: 3, albedo: (0.13, 0.09, 0.06), variation: 0.35, macro_variation: 0.1, hard_faces: true),
                        matter: (density: 620.0, friction: 0.55, restitution: 0.12)),
        (name: "water", material: (id: 4, albedo: (0.026, 0.117, 0.124), roughness: 0.02, transparent: true, absorb: (1.05, 0.21, 0.15), f0: 0.02),
                        matter: (phase: Liquid, density: 1000.0)),

        // ---- what there is to spawn and to emit ----
        (name: "crate",  body_kind: (shape: Box(12, 12, 12), material: "wood")),
        (name: "smoke",  gas_kind: (rise: 4.5, settle: -0.4, spread: 0.35, press: 1.6, swirl: 0.9, drift: 1.0, fade: 0.07, cool: 0.35, colour: (0.17, 0.16, 0.15), thick: 1.2)),
        (name: "embers", effect: (shape: Sphere(0.12), rate: 40.0, life_s: (0.8, 2.0), spread: 0.4, speed: (0.3, 1.2), gravity: -0.6, drag: 0.8,
                                  wind: 0.3, turbulence: 1.0, collide: Die, size_m: (0.03, 0.015),
                                  color: ((1.0, 0.9, 0.6, 1.0), (1.0, 0.55, 0.15, 1.0), (0.7, 0.12, 0.03, 0.0)), color_mid_at: 0.4,
                                  glow: 1.0, lit: 0.0, range_m: 60.0, collide_m: 30.0)),

        // ---- the voxel world: a 256 m cube, flat ground, no far tree, nothing procedural placed ----
        (name: "World",  world: (depth: 6, block: 16, lod_seed: 1)),
        (name: "Ground", generator: (kind: "flat", version: 1, seed: 0,
                                     params: (height_m: 32.0, top: "turf", top_m: 0.25, under: "stone"))),
        (name: "pillar", model: (shape: Box(16, 48, 16), material: "stone")),      // 1 x 3 x 1 m
        (name: "post",   model: (shape: Box(4, 36, 4),   material: "wood")),
        (name: "kerb",   model: (shape: Box(48, 10, 48), material: "stone")),
        // (name: "cart", model: (file: "cart.lvm", source: Some("art/cart.vox"), palette: [(1, "wood"), (2, "stone")])),
        (name: "Props",  list: (order: 0)),                                         // a layer of hand-placed models
        (name: "Pillar NW", parent: "Props", at: (120.0, 32.0, 120.0), placed: (model: "pillar")),
        (name: "Pillar NE", parent: "Props", at: (135.0, 32.0, 120.0), placed: (model: "pillar")),
        (name: "Pillar SW", parent: "Props", at: (120.0, 32.0, 135.0), placed: (model: "pillar")),
        (name: "Pillar SE", parent: "Props", at: (135.0, 32.0, 135.0), placed: (model: "pillar")),
        (name: "Well kerb", parent: "Props", at: (126.5, 32.0, 126.5), placed: (model: "kerb")),   // off the 1 m blocks: its voxels are its own
        (name: "Yard edits", edits: ()),                 // `file: Some("yard.lve")` once the well's shaft has been dug with a brush

        // ---- light and air ----
        (name: "Sun",  sun: (azimuth: 140.0, elevation: 28.0)),
        (name: "Air",  air: ()),
        (name: "Wind", wind: (direction: (1.0, 0.2), strength: 0.6)),

        // ---- things with a place ----
        (name: "Lantern by the gate", at: (118.0, 32.0, 112.0), from: "lantern.scene.ron"),
        (name: "Lantern by the well", at: (129.0, 32.0, 124.0), from: "lantern.scene.ron",
            over: { "flame": (light: (radius_m: 5.0), emitter: (scale: 0.5)) }),          // two fields of the template's child, no more
        (name: "Crate",       at: (124.0, 32.9, 118.0), turn: (30.0, 0.0, 0.0), body: (kind: "crate")),
        (name: "Well spring", at: (128.0, 32.4, 128.0), spring: (m3_s: 0.25)),
        (name: "Smoke over the wall", at: (134.0, 33.0, 121.0), gas_source: (gas: "smoke", m3_s: 0.5, radius_m: 0.5, heat: 1.0)),
        (name: "Gate", at: (112.0, 33.0, 104.0), trigger: (half_m: (2.0, 2.0, 0.5), tag: "entered")),
        (name: "Start", at: (108.0, 33.7, 100.0), turn: (52.0, -4.0, 0.0), camera: (start: true)),

        // ---- its simulation; the names tools ask a scene for ----
        (name: "Simulation", physics: (), liquids: (), gases: (), rubble: (), sheets: ()),
        (name: "Roles", roles: (sheet_liquid: "water", build: "stone", pour: "water")),
    ],
)

// ==================== assets/scenes/yard/lantern.scene.ron ====================
// A template: the same file, with one root. An instance (`from:`) is the root: it gives the
// root its name, place, angle and scale; the children come along under ids made of the
// instance's id and their own, so two lanterns are four different entities, the same every load.
// Names of models and effects are looked up in the scene that instances it.
(
    format: 1,
    title: "A lantern on a post",
    entities: [
        (name: "post", placed: (model: "post")),
        (name: "flame", parent: "post", at: (0.125, 2.3, 0.125),
            light: (color: (1.0, 0.72, 0.38), intensity: 6.0, radius_m: 9.0),
            emitter: (effect: "embers")),
    ],
)

// What this scene proves: no generator of the game's, no rule, no far tree, no tour, its own
// materials and kinds; a placed model on and off the block grid; a light (the kind is saved,
// listed and has a gizmo from the first day, and feeds the renderer when local lights land);
// an emitter, a body, a spring, a gas source, a trigger, a camera; a template with an override.
// `grep alpine` in the scene and runtime crates must find nothing.

## Types and calls

Paths: E = /home/jayden/Documents/LongVoxel/crates/voxel-engine/src, S = .../voxel-sim/src, A = .../voxel-app/src.

HOW FIELDS ARE READ, WRITTEN, DEFAULTED AND VERSIONED (no reflection, no new dependency)
- A component kind is a plain struct: `#[derive(Serialize, Deserialize, Clone, Default)] #[serde(default, deny_unknown_fields)]`, the house style of S/data.rs:19-21.
- The dynamic value between a file and a struct is ONE LEVEL of names over RON text: `Fields = Vec<(field name, Box<ron::value::RawValue>)>`. Each top-level field keeps its own text; ron parses it typed, so `Sphere(10.0)` and `Some(("dust", 1))` stay exact. ron's own `Value` cannot do this: it has no variant for a named variant (ron-0.12.2/src/value/mod.rs:24-34).
- Read: `Fields::parse` calls `deserialize_struct("", &[], visitor)`; ron hands struct keys as identifiers (src/de/mod.rs:1139-1141, src/de/id.rs:31-43) and captures each value's source text for a RawValue (src/de/mod.rs:623-639). Then `"(" + fields + ")"` goes through `ron::from_str::<T>`: a missing field takes the default, an unknown one is an error with its line.
- Write: a 90-line serde Serializer that accepts only `serialize_struct` and turns each field into `ron::to_string(field)`; fields whose text equals the default's (or the template's) are left out.
- One field: read the fields, replace one text, write. An inspector gets names and texts; units and ranges come from an optional `hints` table per kind.
- Defaults: `T::default()`, written to mirror the engine's (EffectC::default() = ParticleEffect::default(), E/effects.rs:289-334).
- Versions: `format` in the header; a kind's version is in the header's `kinds` map when it is not 1; `migrate(from, &mut Fields)` renames or drops fields one version at a time. Only the newest is written.
- Unknown kinds are kept as text on the entity and written back untouched (a tool without the game's code cannot destroy its data). Unknown fields of known kinds are errors.
- Limit, by choice: an override or a default is a whole top-level field. `splash.size_m` alone cannot be overridden; `splash` can.

```rust
// ---------------- voxel-ecs: ecs.rs + app.rs moved, plus ----------------
impl World {
    pub fn entities(&self) -> impl Iterator<Item = Entity> + '_;   // every living entity
    pub fn remove_resource<T: 'static>(&mut self) -> Option<T>;
}
// Storage::insert becomes pub(crate): only World::insert, which checks is_alive (ecs.rs:246-253), may add.
#[derive(Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Debug)]
pub struct Id(pub u64);                 // component: stable identity. Bit 63 clear: authored. Set: made by a session.
pub struct Name(pub String);            // component
pub struct Parent(pub Entity);          // component (same world only)
#[derive(Default)] pub struct Ids { by_id: HashMap<Id, Entity> }   // resource
#[derive(Clone)] pub struct IdMint(Arc<AtomicU64>);                // held by any thread: ids for what a session makes

// ---------------- voxel-scene: the file ----------------
pub struct SceneFile { pub format: u32, pub title: String, pub needs: Vec<String>, pub uses: Vec<PathBuf>,
                       pub kinds: BTreeMap<String, u32>, pub entities: Vec<EntityRec> }
pub struct EntityRec {
    pub id: Option<Id>, pub name: String, pub parent: Option<EntityRef>,
    pub at: Option<[f64; 3]>, pub turn: [f32; 3], pub scale: f32, pub off: bool,
    pub from: Option<PathBuf>, pub over: Vec<(EntityRef, Vec<(String, Fields)>)>, pub tags: Vec<String>,
    pub with: Vec<(String, Fields)>,    // every key that is not the entity's own: a component kind
}
pub enum EntityRef { Id(Id), Name(String) }     // a number, or a name in the same file
pub struct Fields(pub Vec<(String, Box<ron::value::RawValue>)>);
impl Fields {
    pub fn parse(body: &ron::value::RawValue) -> Result<Fields>;
    pub fn of<T: Serialize>(value: &T) -> Result<Fields>;
    pub fn to<T: DeserializeOwned>(&self) -> Result<T>;
    pub fn overlay(&mut self, stronger: &Fields);
    pub fn without(&self, weaker: &Fields) -> Fields;
}

// ---------------- voxel-scene: the registry ----------------
pub trait Component: Serialize + DeserializeOwned + Default + Clone + Send + 'static {}
pub enum Class { Authored, State, Never }        // in scene files / in save games only / in neither
pub enum Home  { Main, Sim, Voxels }
bitflags! { pub struct Dirty: u32 {             // what a change to one invalidates
    const EFFECTS; const CLOUDS; const ENVIRONMENT; const VIEWS; const LIGHTS;
    const MATERIAL_LOOK; const MATERIAL_BAKED; const BOXES; const WORLD; const SIM; } }
pub struct Kind {
    pub name: &'static str,             // "emitter": the name in files. Never a Rust path.
    pub version: u32, pub class: Class, pub home: Home, pub dirty: Dirty, pub singleton: bool,
    pub hints: &'static [Hint],         // field, unit, range, doc: optional
    pub migrate: Option<fn(from: u32, &mut Fields) -> Result<()>>,
    pub refs: Option<fn(&mut World, Entity, &mut dyn FnMut(Ref<'_>))>,   // every reference it holds
    pub bounds: Option<fn(&World, Entity) -> Option<Bounds>>,            // gizmo, pick, boxes to rebuild
    read: fn(&World, Entity) -> Option<Fields>,                          // these five made by kind::<T>()
    write: fn(&mut World, Entity, &Fields) -> Result<()>,
    remove: fn(&mut World, Entity) -> bool,
    has: fn(&World, Entity) -> bool,
    default: fn() -> Fields,
}
pub enum Ref<'a> { Entity(&'a mut EntityRef), Asset(&'static str, &'a mut String) }   // ("effect", name)
impl Registry {
    pub fn kind<T: Component>(&mut self, name: &'static str, version: u32) -> &mut Kind;
    pub fn get(&self, name: &str) -> Option<&Kind>;
    pub fn names(&self) -> impl Iterator<Item = &'static str> + '_;
}

// ---------------- voxel-scene: the kinds of the first version ----------------
pub struct Transform { pub at: DVec3, pub turn: [f32; 3], pub scale: f32 }
impl Transform { pub fn rot(&self) -> Quat }    // Ry(-yaw) Rz(pitch) Rx(roll): +X forward, as Camera::basis (E/types.rs:140-148)
pub struct WorldTransform { pub at: DVec3, pub rot: Quat, pub scale: f32 }  // redone by the command that moved it or an ancestor
// Voxels:  WorldFrame{depth, block, lod_seed, far: Option<FarFrame{voxel_m, depth}>}   "world"
//          GeneratorC{kind, version, seed, params: Box<RawValue>}                      "generator"
//          ModelsC{kind, version, prefix, params}  "models"    ModelC{file, shape, material, source, palette}  "model"
//          ScatterC{order, models: Vec<(String, f32)>, plot, seed, sunk, whole_blocks, density, ground}  "scatter"
//          RuleC{order, kind, version, models, params}  "rule"   ListC{order}  "list"   PlacedC{model}  "placed"
//          MaskC{rules, half_m}  "mask"    RemovedC{rule, plots: Vec<[i64; 2]>}  "removed"    EditsC{file}  "edits"
// Main:    SunC{azimuth, elevation, radius, intensity}  AirC{haze, haze_height_m}  WindC  WindZoneC  CloudC
//          ParticleZoneC{kind, radius_m, below_m, above_m}  EmitterC{effect, scale, follow_m, ride_m}
//          CameraC{fov_deg, exposure, start}  ViewC{n, caption, stay_s, walk_m_s, turn_deg_s, on_foot}  TourC  LightC  RolesC
// Defs:    MaterialC{id: u8, ..the fields of Material (E/material.rs:49-63)}  MatterC (= MatterDef, S/data.rs:109-116)
//          ParticleKindC  EffectC{..the fields of ParticleEffect (E/effects.rs:184-287).., on_hit: Option<(String, u32)>, on_end}
//          BodyKindC (= BodyDef)  SoftKindC (= SoftDef)  GasKindC (= GasKind)  PhysicsC  LiquidsC  GasesC  RubbleC  SheetsC
// Sim:     BodyC{kind, velocity, asleep}  JointC{kind: JointKind, a, b: Option<EntityRef>, on_a, on_b, axis, breaks_at, collide, limits, motor}
//          ClothC{kind, across, along, size, held}  LumpC{kind, size}  BridgeC{to, kind, breaks_at}
//          SpringC{m3_s}  GasSourceC{gas, m3_s, radius_m, heat}  TriggerC{half_m, tag}
// Each engine type is built from its kind by an exhaustive struct literal (no `..Default::default()`),
// so a field added to ParticleEffect or Material fails to compile until its kind has it too.

// ---------------- voxel-scene: what code registers ----------------
pub trait GeneratorKind: Send + Sync {
    fn name(&self) -> &'static str;   fn version(&self) -> u32;      // version: bumped when its voxels change
    fn fingerprint(&self) -> u64;                                    // of its code: for the cache key only
    fn materials(&self) -> &'static [(&'static str, u8)];            // names and bytes it was compiled against
    fn make(&self, seed: u64, params: &RawValue, frame: Frame, cx: &BuildCx) -> Result<Arc<dyn Generator>>;
}
pub struct Frame { pub voxel_m: f64, pub offset_m: [f64; 2], pub far: bool }   // one description, two trees
pub trait Generator: VoxelSource + Send + Sync {
    fn ground_m(&self, x: f64, z: f64) -> Option<f64> { None }       // None: the engine walks the voxels down
    fn water_m(&self, x: f64, z: f64) -> Option<f64> { None }
    fn field(&self, name: &str) -> Option<Arc<dyn Fn(f64, f64) -> f64 + Send + Sync>> { None }   // "ground", "alpine.open_ground"
    fn as_any(&self) -> &(dyn Any + Send + Sync);                     // a rule of the same pack takes its own type back
}
pub trait RuleKind:  Send + Sync { fn name(&self) -> &'static str; fn version(&self) -> u32;
    fn make(&self, params: &RawValue, models: &[u32], cx: &BuildCx) -> Result<Arc<dyn KeyedPlacements>>; }
pub trait ModelKind: Send + Sync { fn name(&self) -> &'static str; fn version(&self) -> u32;
    fn make(&self, params: &RawValue, cx: &BuildCx) -> Result<Vec<(String, Arc<dyn Prefab>)>>; }
pub trait KeyedPlacements: Placements {          // a rule whose instances can be named one by one
    fn key(&self, p: &Placement) -> [i64; 2];    fn at(&self, key: [i64; 2]) -> Option<Placement>; }
pub struct Packs { pub kinds: Registry, /* generators, rules, model kinds, sim spawners, sim plugins by name */ }
impl Packs { pub fn engine() -> Packs;           // flat, empty, scatter, shape models, every kind above
             pub fn add(&mut self, pack: &dyn Pack) -> &mut Self; }
// a program:  let mut p = Packs::engine(); p.add(&lv_alpine::Alpine); p.kinds.kind::<Flight>("flight", 1);

// ---------------- voxel-scene: the document ----------------
pub struct Scene { pub world: World, /* registry, files, voxels, dirty, history */ }
impl Scene {
    pub fn read(path: &Path, packs: &Arc<Packs>) -> Result<Scene>;       // parse, expand templates, resolve and check references. No voxels, no GPU.
    pub fn from_records(files: Vec<SceneFile>, packs: &Arc<Packs>) -> Result<Scene>;   // what alpine::author returns
    pub fn save(&mut self) -> Result<()>;                                 // canonical text per file, .lve if changed; tmp + rename
    pub fn build_voxels(&mut self) -> Result<&VoxelWorld>;                // generator, models, layers, edits: the stack. No GPU.
    // list
    pub fn entities(&self) -> impl Iterator<Item = (Id, &str, Option<Id>)> + '_;
    pub fn find(&self, name: &str) -> Option<Id>;
    pub fn with_kind(&self, kind: &str) -> Vec<Id>;
    pub fn kinds_of(&self, id: Id) -> Vec<&'static str>;
    // read
    pub fn get(&self, id: Id, kind: &str) -> Option<Fields>;
    pub fn field(&self, id: Id, kind: &str, field: &str) -> Option<String>;
    pub fn typed<T: Component>(&self, id: Id) -> Option<Ref<'_, T>>;
    // change: the only way in
    pub fn apply(&mut self, cmd: Command) -> Result<()>;                  // does it, pushes its inverse, marks what it dirtied
    pub fn undo(&mut self) -> bool;        pub fn redo(&mut self) -> bool;
    pub fn take_changes(&mut self) -> Changes;                            // { dirty: Dirty, boxes: Vec<Box3>, sim: Vec<SimCmd> }
    // ask
    pub fn pick(&self, ray: Ray, filter: PickFilter) -> Option<Hit>;
    pub fn ground(&self, x: f64, z: f64) -> Option<f64>;                  // replaces ViewerConfig.ground (A/viewer.rs:64)
    pub fn water(&self, x: f64, z: f64) -> Option<f64>;
    // projections: pure functions of the list, called when dirty
    pub fn effects(&self) -> Effects;              pub fn environment(&self) -> Environment;
    pub fn materials(&self) -> MaterialRegistry;   pub fn physics_defs(&self) -> PhysicsDefs;
    pub fn start_camera(&self) -> Camera;          pub fn tour(&self) -> Vec<View>;
    pub fn world_key(&self) -> u64;                // hash of the canonical text of every Home::Voxels component
}
pub struct VoxelWorld {
    pub generator: Arc<dyn Generator>, pub far: Option<Arc<dyn Generator>>,
    pub composed: Arc<Composed>, pub lists: Vec<Arc<PlacedList>>,
    pub authored: Arc<Edited>,                     // the scene's edits, over the composed stack
    pub top: Arc<Edited>,                          // the run-time layer, over the authored one: what TreeDesc.source, WorldVoxels and digs read
    pub materials: MaterialRegistry,
}
pub enum Command {
    Spawn(EntityRec),  Despawn(Id),                                       // the caller mints the id first
    SetField { id: Id, kind: String, field: String, value: String },      // value: RON text
    SetComponent { id: Id, kind: String, fields: Fields },   RemoveComponent { id: Id, kind: String },
    SetTransform { id: Id, at: [f64; 3], turn: [f32; 3], scale: f32 },
    Rename { id: Id, name: String },  Reparent { id: Id, parent: Option<Id> },  SetOff { id: Id, off: bool },
    Voxels(VoxelCommand),             // Fill { shape, material } | Restore(Patch), on the authored layer
    Group(Vec<Command>),
}
pub enum Picked { Entity(Id), Instance { rule: Id, plot: [i64; 2] }, Voxel { at: [i64; 3], material: u8, layer: Layer }, Water }
pub struct Hit { pub at: DVec3, pub what: Picked }

// ---------------- voxel-scene: a session (edit mode paused, play, a shipped game, a test) ----------------
pub enum Stepping { Thread, ByHand }                 // SimHandle, or the caller steps: headless runs stay the same every time
pub struct Session { /* Sim or SimHandle, IdMint, the dig service, its own copy of the list while playing */ }
impl Session {
    pub fn start(scene: &Scene, stepping: Stepping) -> Result<Session>;
    pub fn spawn(&mut self, rec: EntityRec) -> Id;   pub fn despawn(&mut self, id: Id);   // run-time things: not the document
    pub fn send(&self, cmd: SimCmd);
    pub fn frame(&mut self, cam: DVec3, now: Instant, out: &mut DrawLists) -> PhysStats;   // what SceneSim::frame does (A/scene_sim.rs:1368-1386)
    pub fn changed_boxes(&mut self) -> Vec<Box3>;    // what rubble and liquid wrote: for Streamer::rebuild
    pub fn set_paused(&self, on: bool);  pub fn step_once(&mut self);
    pub fn save(&self, dir: &Path) -> Result<()>;    pub fn load(scene: &Scene, dir: &Path, stepping: Stepping) -> Result<Session>;
    pub fn stop(self, scene: &Scene) -> Vec<Box3>;   // empties the run-time layer; the boxes it had touched
}
pub enum SimCmd { Upsert { id: Id, kind: &'static str, value: Box<dyn Any + Send>, at: Option<WorldTransform> },
                  Remove { id: Id }, VoxelsChanged(Box3), Run(Box<dyn FnOnce(&mut World) + Send>) }
// sim side, registered by each plugin:  spawners.on::<BodyC>("body", |world, id, c, at| { ..lib.body(&c.kind, at.at, at.rot).. });
// S/runner.rs: BodyPose gains `pub entity: Id` beside its slot; Snapshot gains `events: Vec<SimEvent>` when triggers land.

// ---------------- voxel-engine: what it must grow (each small, each inside its own file) ----------------
// edit.rs:     EditLayer::write(&self, w, names: &dyn Fn(u8) -> &str) / EditLayer::read(r, ids: &dyn Fn(&str) -> Option<u8>)
//              EditLayer::capture(lo, hi) -> Patch;  EditLayer::apply(&Patch) -> Box3;  EditLayer::clear() -> Vec<Box3>
//              and the coarse-cell rule fixed first (the hazard in content-boundary.md)
// place.rs:    PlacedList (replaces PlacementList): indexed by x, z, ordered by id, insert / remove / move -> boxes,
//              a generation that Composed's per-thread memos are keyed by (place.rs:840-883); Scatter's memo keyed
//              by an id, not its seed (place.rs:1553-1571); Masked<P: Placements>; Composed::placed_at(voxel)
//              VoxelModel::from_bytes(size, block, vox)
// material.rs: MaterialRegistry::id_of(name) -> Option<u8>, and names checked unique
// cache.rs:    content_key(params, content: u64): the caller gives the content's hash; the engine's own
//              fingerprint keeps place.rs, world.rs, material.rs, source.rs
// particles.rs: remap_emitters(old_to_new: &[Option<usize>]) so an emitter's state follows it (particles.rs:697-700)
// S/app.rs:    Sim::extract() without a step;  S/runner.rs: publish after jobs while paused
```

## Crates

TODAY: voxel-engine <- voxel-sim <- voxel-app (one bin). The ECS is inside voxel-sim; the test scene is inside voxel-engine; serde and ron are in voxel-sim only.

AIM (seven crates; each arrow is 'depends on'):

voxel-ecs  (new, leaf, std only)
  ecs.rs and app.rs moved as they are, with their three tests. Added: World::entities(), Id, Name, Parent, Ids, IdMint, remove_resource. voxel-sim keeps `pub use voxel_ecs::{ecs, app};` so every `crate::ecs::..` and `voxel_sim::ecs::..` still resolves. None of the four in-flight branches touches these two files.

voxel-engine  (as it is, minus the scene)
  Leaves: alpine.rs (3,274 lines), alpine_place.rs, alpine_effects.rs, noise.rs. Grows: the edit layer's write / read / capture / apply / clear; PlacedList, Masked, generation-keyed memos; material lookup by name; a cache key that takes the content's hash from its caller. Still no serde: the renderer-facing types (Effects, Environment, Material, Camera) stay exactly as measured. Its three place.rs tests that call alpine::tree_prefabs (place.rs:1958, 1992, 2053) use a small built-in test model instead.

voxel-sim  (-> voxel-ecs, voxel-engine)
  Gains from the app: Breaker, DigJob, Change (A/scene_sim.rs:242-1173) as the engine's 'break the world' service; a table of spawners by kind; the id in BodyPose; springs and gas sources reconciled in StepSet::Control (its first user). PhysicsDefs and its RON parse stay for the 93 unit tests.

voxel-scene  (new -> voxel-ecs, voxel-engine, voxel-sim, serde, ron)
  The hub. Registry and Fields; the file reader and canonical writer; every component kind; Scene (read, save, apply, undo, pick, projections); the stack builder; templates; Session (the SimHandle, the run-time layer, play and stop, save games); the Pack traits (GeneratorKind, RuleKind, ModelKind); the built-in `flat` and `empty` generators and shape models. It is above both engine and sim because only there can one type name effects and bodies. No GPU: everything in it is testable headless, on the CPU.

voxel-runtime  (new, a later step -> voxel-scene, ash, winit)
  The one frame, for a window and for an offscreen image: Gpu, GpuWorld, Streamer, TraceRenderer, the four overlay renderers, the pacing code moved untouched (A/viewer.rs:1285-1444), the governor, `sync()` that applies a scene's Changes. viewer.rs becomes the test viewer on it; an editor and a game are other programs on it.

content/alpine  (crate lv-alpine -> voxel-scene)
  alpine.rs, alpine_place.rs, noise.rs; alpine_effects.rs becomes author.rs: `pub fn author(seed, depth, pos) -> Vec<SceneFile>` (the spawn search of A/main.rs:2273-2292, the storm, the tour: all of the 'spawn + offset, stand on the ground' code, now WRITING entities). `impl Pack for Alpine`: generator `alpine`, rule `alpine.forest`, models `alpine.trees` and `alpine.boulders`, fields `ground` and `alpine.open_ground`, its own code fingerprint. Its checks (--probe, the lake test's shore finder) go with it.

voxel-app  (bin `voxel` -> voxel-runtime, lv-alpine)
  Flags, the headless tests, the viewer's keys, the benchmark, and its own kind `flight`. Sets mimalloc (main.rs:7-11), as every bin must. Flags that were scene description become overrides on the opened scene (`--sun-az`, `--no-far`, `--no-forest` = `--off Forest`, and a general `--set Entity.kind.field=value`); `--seed`, `--depth`, `--pos` choose `lv_alpine::author(..)` in memory over the checked-in file, so every script in /home/jayden/Documents/LongVoxel/tools/measure keeps its command line.

WHAT I WOULD NOT SPLIT: voxel-engine into core and render crates (voxel-sim already uses only its CPU side); a separate crate for file formats (they are 600 lines inside voxel-scene).

ORDER OF THE MOVES: voxel-ecs first (verbatim, no behaviour change, no conflict). voxel-scene is new files only. The alpine files and the runtime move LAST, when the seams exist, because moving them changes the cache fingerprint (cache.rs:31-41 includes them by path) and conflicts with the branches still landing in main.rs, viewer.rs, scene_sim.rs and runner.rs.

## Identity

IN FILES

Entities: a u64 `id`, never reused, never an ECS slot.
- The editor mints random 63-bit numbers. alpine::author uses a fixed table (1..233 above), so authoring twice gives the same bytes.
- A hand-written entity may leave `id` out: its id is then a 63-bit hash of (the file's path from the project root, its name), and names must be unique in that file. The first tool that saves the file writes the same number out; from then on a rename is free.
- Two entities with one id, in any files of a scene, is an error at load that names both.
- Bit 63 is for what a session makes while running (rubble, a thrown crate): `1 << 63 | counter` from an IdMint any thread can hold. Such ids appear only in save games.
- A template's child: `mix64(instance id, child's own id)`, bit 63 cleared. Two lanterns are four entities; the same four every load; a save can point at one.

References between entities (parent, a joint's bodies, a mask's rules, `over` keys): by id, or by name within the same file when the target has no written id. A reference is written the way its target is identified. A kind's `refs` hook lists every reference it holds, which gives: a check for dangling ones at load (with the entity's name and the nearest spelling), remapping when a template is instanced, and rename.

Definitions (material, effect, particle kind, body / soft / gas kind, model): entities too, referred to by NAME within their kind - `effect: "storm leaves"`, `material: "bark"`. So `stone` the material and `stone` the body, `smoke` the effect and `smoke` the gas, do not collide (they do share names today). Two definitions of one kind with one name in a scene and its libraries is an error; there is no silent last-wins. Renaming one in the editor rewrites its referrers through `refs`.

Code registered by name, with a version pinned in the file: generator kinds (`alpine`, `flat`), rule kinds (`alpine.forest`), model kinds (`alpine.trees`), fields (`ground`, `alpine.open_ground`), component kinds (`emitter`), sim plugins. A scene written against `alpine` version 1 and opened by code at version 2 is an error that says so, because every edit and placement in it sits on that generator's ground. A kind name is chosen by its author and is never a Rust path (Bevy's scene files broke when types moved crates).

Models: `<prefix>/<n>` for a generated set, in the order the code makes them (`tree/0` .. `tree/179`, where n = (species * 15 + height class) * 4 + shape, alpine.rs:755-757), or the name of a `model` entity. `tree/*` is the whole set in order.

Rule-placed instances: (the rule entity's id, the rule's own key for a plot). For Scatter the plot (px, pz) of place.rs:1561; for the forest its grid cell (alpine.rs:1064). This is what a pick returns, what `removed` lists, what a save uses to say 'this tree is down'.

Materials: a name for good, and a byte pinned in the file (`material: (id: 6, ..)`), since the byte is in every cached tree, model, edit chunk and body shape. A generator compiled against constants declares the names and bytes it needs and the scene's table must agree. Every binary file that holds voxels (.lvm, .lve) carries its own table of byte -> name and is remapped at load if the scene's table has changed since.

Shapes in an edit layer: a sequence number, kept across saves (the liquid simulation holds on to them: S/fluid.rs:79-81). The scene itself: its path and a revision (the hash of its canonical text and its .lve), which a save game names.

IN MEMORY

`Entity {index, generation}` (ecs.rs:29-33) never leaves the world it belongs to: not into a file, not across a thread, not from the document world to the simulation's. What crosses is `Id`. Each world has an `Ids` map.

Indices exist only after load, in tables built in a fixed order:
- material byte: as pinned;
- prefab index: placement layers in `order`, each layer's models in the order it lists them. For alpine: boulders 0-4, trees 5-184, as today (place.rs:943-946), so `PREFAB_BASE + p` (bodies.rs:72) and Fallen keep meaning the same trees;
- effect and particle-kind index: ascending entity id (today's order for alpine);
- body model: alphabetical by kind name, as BodyLibrary has it (data.rs:213-224), then run-time slots;
- emitters, zones, clouds, wind zones: ascending id. When the set changes the particle renderer's per-emitter state is remapped old -> new, so one emitter removed does not hand its state to the next (particles.rs:697-700).

The document world holds a few hundred entities; the simulation world's indices stay small, which three pieces of code lean on (the draw slot id % 4096 at scene_sim.rs:1297, the 12-bit contact key, the soft-piece packing).

## The voxel world: layers, edits, regions, saves

THE STACK, bottom to top. Each layer is one entity's; the stack is built from the list by `Scene::build_voxels` and is what E/source.rs:55-185 asks for: one VoxelSource, answering on many threads.

0. `generator` entity -> the base. Code registered by name, made twice from the one description: the near instance (6.25 cm) and, if `world.far` is set, the far instance (16 m, offset so the near world sits in its middle: main.rs:2455-2467). For alpine: one near AlpineSource (ground only, since its trees are placed) and one far one - two instances where a run makes three today (main.rs:2249, alpine_place.rs:131, main.rs:2464).
1. `models` and `model` entities -> named Prefabs. Generated ones are rebuilt at load and never stored; a stored one is a `.lvm`.
2. `scatter` and `rule` entities, in `order` -> Composed layers (place.rs:935-948). A `scatter` is the engine's Scatter as data, its two closures named as fields the generator offers. `mask` entities (a box no instance of the named rules may stand in) and `removed` entities (rule, plots) wrap a rule's Placements: this is 'deactivate, never erase' - a felled or cleared tree is 16 bytes, where today it is every voxel of the tree written as nothing (0.11 MB, persistence.md).
3. `list` entities with their `placed` children -> one PlacedList each: hand-placed models, each carrying its entity's id, changeable while the streamer reads.
   Layers 0-3 are ONE `Composed`, which makes every coarser view of every model itself (place.rs:1-22).
4. `edits` entity -> `Edited` over that: the scene's hand-made voxels. Shapes and 16-cubed chunks as today (edit.rs:221-238), from `<scene>.lve`.
5. the session's `Edited` over that, always there and empty in edit mode: what play does to the world (digs, settled rubble, run liquid). An empty layer costs one atomic load a sample (edit.rs:948-950). This top is the object the Streamer, WorldVoxels and digs hold for the life of the opened world, which is what lets play begin and end under a live streamer whose sources are fixed at construction (stream.rs:47-59).

WHERE VOXEL BULK LIVES - the whole list. Voxels are never entities and never in the text.
- Generated ground: nowhere. The .lvw cache is derived and deletable.
- A model's voxels: `.lvm` = magic, version, size, block, a table byte -> material name, the bytes deflated. Owned by one `model` entity. 4,096 B per cubic metre of box before deflate.
- The scene's edits: `.lve` = magic, version, voxel size and chunk edge, material table, shapes in order (f64 bit for bit: membership is a float comparison, edit.rs:91-96; sequence numbers; `top`), then chunks grouped in 16 m sub-blocks, each deflated on its own behind a location table, so reading by region can come later with no new format. Owned by the one `edits` entity. Whole file in memory in the first version: right for houses and a village (3-10 MB a house in memory, 200-450 MB a village), wrong for a sculpted square kilometre (6.8 GB) - that needs a height layer, which is a new layer kind, not a change of format.
- Play's changes: the session layer; in a save, `run.lve`, the same format.
- Rule for authors: structures are MODELS placed (coarse views made by the engine, seen to the near tree's edge); the edit layer is for sculpting and destruction (single voxels are honoured in cells up to 1 m, edit.rs:998-1010, which is about 5 km at 1440p).

THE HYBRID CASE (procedural world, hand-made places): a village is an area file in `uses:` - a `list` with `placed` children, a `mask` that keeps Forest and Boulders out of it, shapes in the authored edit layer for a cellar or a levelled square, springs, lights, triggers - over the same generator entity. Authored water lies in layer 4, under the session's layer, so the simulation takes it for the world's own standing water and not for something poured (S/voxels.rs:50-54). Two things the engine lacks, stated: authored ground is not 'ground' for what comes loose (edit.rs:923-934) - a flag per shape; a placed model can only add voxels (place.rs:131) - carving is a shape in the edit layer.

HUGE WORLDS AND REGIONS: entities are few (hundreds to thousands) and all resident; the forest is one entity. What is big is voxels, and they are already paged by the streamer from the source. The format leaves room and builds none of it now: ids are random and unique across area files; references across files are by id and may stay unresolved; an area file may carry bounds so a later loader can leave it out until near; `.lve` is cut in 16 m sub-blocks. One 65.5 km near cube (plus the 4,194 km far tree around it) is the unit of a scene; a space game is several scenes. Positions are f64 metres or i64 voxels in files, never f32.

THE FAR TREE: the generator's far instance only, as today. Nothing authored reaches it: placed models and edits are not seen past the hand-over at about 18 km (shaders/trace.comp:209-213). The format does not change when that is fixed; the fix is engine work (Composed and Edited sampled in far units).

THE CACHE AND ITS KEY: key = engine fingerprint (place.rs, world.rs, material.rs, source.rs) | the generator kind's own fingerprint | `Scene::world_key()` | build parameters (anchor, generation angle). `world_key` is the hash of the canonical field text of every component whose home is the voxel stack - world, generator, models, scatter, rule, and each material's byte, colour and flags. It falls out of the entity model: nobody writes a key string. Hand placements, masks and edits are NOT in the key: the cache holds the base world and they are laid in after load by `Streamer::rebuild` over their boxes, so placing a hut does not cost a 40 s rebuild. Adding a new MODEL does (the prefab table is a fixed range built with the world: world.rs:66-68) - once per model set, said aloud. The cache is never built from a source that has session edits in it (today it can be: main.rs:2412-2434). Slots are kept per scene, not two per kind for the whole process (cache.rs:20).

A SAVE GAME is a folder that names a scene and its revision:
- `save.ron`: format; the scene's path and revision; generator kinds and versions; the two clocks (simulation step, scene seconds); the camera; and ENTITY RECORDS in the same grammar for kinds of class State - bodies (kind or model by name, pose as a quaternion, velocity unless asleep, asleep, cut), joints (their bodies by id), soft things (points), springs' remainders, `removed` plots, and anything the game spawned.
- `run.lve`: the session's edit layer.
- `water.lvs`: wet or taken sheet tiles and the liquid's fed map.
Never saved: gas grids, live particles, contact impulses, the physics chunk cache, lighting history.
Load = `Session::start(scene)`, then the layer put in and its boxes rebuilt, then the state entities.
First version saves at rest: it waits until no change is afoot (edit.rs:787-803) and no tree is being written back; rubble pieces still moving are dropped or settled first. Pieces with a shape no kind names carry their own grid when in-flight saves are wanted.

BEFORE ANY EDIT IS STORED: the fault in content-boundary.md (Edited answers empty for cells wider than 1 m that hold only single-voxel additions, which breaks 'an empty block stays empty', source.rs:168-175) must be fixed and shown fixed - a loaded tower or bridge span far from the camera would never appear.

## What an editor does

Everything an editor does is one of: read the list, apply a command, ask a question. All three are text-capable (ids, kind names, field names, RON values), so the same calls serve an editor in the engine's window and one in another process.

LIST. `scene.entities()` gives (id, name, parent); `kinds_of(id)`; `with_kind("emitter")` walks one storage. The outliner is the parent tree: World, Terrain, Forest, Storm with its seven children, Tour with its eight stops, the materials and effects of each library. The forest's trees are not there and cannot be: the Forest entity is. While playing, session-made things (rubble, thrown bodies) are listed from the snapshot by id under a 'session' root.

SELECT / PICK. `scene.pick(ray, filter)` returns the nearest of:
1. an entity's gizmo or bounds (a `bounds` hook per kind: a cloud's radius, a zone's cylinder, a camera's icon) - analytic, over the entities that have a place: a few hundred tests, on a click only;
2. a body, by a ray against each body's box from the snapshot, which carries ids;
3. a voxel, by the half-voxel march that Breaker::look does today (scene_sim.rs:480-501), then asked what it is: changed in the session layer or the authored layer -> a voxel of that layer; else `Composed::placed_at(voxel)` -> a hand-placed model (its PlacedList entry carries the entity id) or a rule's instance, returned as (rule id, plot); else ground.
The filter says what a ray passes through (foliage and grass for a dig tool, nothing for an editor).
Picking a forest tree and choosing 'make it mine' is two commands in one group: add its plot to a `removed` entity, spawn a `placed` entity with the same model and voxel corner.

MOVE, ROTATE, SCALE. `Command::SetTransform`. What happens next is decided by the kinds on the entity and its children: an emitter or zone -> the Effects value is rebuilt (free; it is read each frame); a cloud or the sun -> clouds re-baked; a `placed` -> the PlacedList entry moves and the old and new boxes go to `Streamer::rebuild(0, ..)`, the renderer's `note_changed_box` and the simulation; a body -> an Upsert to the simulation with the new pose. Moving the Storm moves seven things with one command. A gizmo drag is many SetTransforms merged into one history entry. `turn` and `scale` are in every entity from the first file; a `placed` snaps to a voxel and warns that its angle is not honoured until free placement lands.

EDIT A FIELD. `SetField { id, kind, field, value }` with the value as RON text. It is parsed into the typed struct before anything changes, so a wrong value is an error at the field, with ron's message. The kind's `dirty` says what to redo. The same call edits a material, an effect, a body kind or the generator's seed: definitions are entities, so there is one inspector.

UNDO / REDO. Every `apply` pushes the command's inverse: SetField holds the old text; Spawn's inverse is Despawn; Despawn's is the records of the whole subtree; a voxel brush's is `Restore(patch)` where the patch is what `EditLayer::capture(box)` held before. Removing a rule's instance is a field of a `removed` entity, so it undoes like any field. Not undoable, by design: what the simulation did during play - it is thrown away at stop.

SAVE / LOAD. Save writes each file that changed in canonical form (entities by id, fields in declaration order, defaults left out, one number format), to a temporary file and renamed, as cache.rs already does; the `.lve` if the authored layer changed. A file that cannot be read is never written over. A hand-kept library (no ids, comments) is not rewritten by tools; the editor shows it read-only unless the user takes it over. Load = read, expand templates, check every reference, build.

PLAY / STOP. Edit mode already has a session, paused: bodies stand at their authored poses because the simulation spawned them and published once (needs `Sim::extract()` without a step and publishing while paused - set_paused exists and nothing calls it, runner.rs:144-146). Play: the session takes its own copy of the list (so what a game spawns or changes never touches the document) and unpauses. Stop: the session is dropped - its thread joined (runner.rs:149-155), its digs awaited, its edit layer emptied - and the boxes it had touched are rebuilt; a new paused session is derived from the list. Nothing is copied back, so nothing can be forgotten. Step-once and pause are the same switches.

HOT RELOAD. A changed scene or library file is read again and compared with the list by id, kind by kind, on canonical field text; the differences become the same commands (not put on the undo stack). What each costs is the kind's `dirty`, which is the whole classification: nothing (an effect's numbers, an emitter: read every frame); a re-upload (a material's colour, the sun's strength); a cloud re-bake (sun direction, a cloud); boxes rebuilt (a placed model, a mask, a brush stroke); the world reopened (the generator's parameters, the frame, a rule's parameters, a model's voxels, a material's flags or byte - these are baked into built nodes, world.rs:364-427). A reopen keeps the window, Gpu and renderer and replaces GpuWorld and Streamer.

GIZMOS AND THE UI LAYER. The draw goes inside the existing overlay pass (viewer.rs:1224-1268), which returns at once when there is nothing to draw.

## Later features

None of these needs a new format: each is a new component kind (a struct and one `kinds.kind::<T>(name, 1)` line), a new asset file beside the text, or engine work behind a kind that already exists.

FREE PLACEMENT, ANY POSITION AND ANGLE. Already in every entity: `at` (f64), `turn`, `scale`. Today a `placed` snaps to the voxel and ignores its angle. The engine work is in place.rs, behind the same record: the 24 axis-aligned turns as further shared copies of a model; any other angle re-voxelised once per distinct (model, angle) into a derived model, cached by hash and placed off the block grid (a VoxelModel already answers for any cube, place.rs:34-39), with ModelLod making its far views. Small props that must tumble freely can be static bodies (`body` with `asleep`), which the body renderer already draws at any angle. Per-model prefab caching, so that adding a model does not rebuild the world's cache, belongs here too.

.VOX AND A MESH VOXELISER. Import is a tool that writes a `.lvm` and a `model` entity: `model: (file: "cart.lvm", source: Some("art/cart.vox"), palette: [(1, "wood"), (2, "stone")])`. The palette maps the source's indices or colours onto the scene's material NAMES (255 for a whole scene, so an import maps onto existing materials; it never adds one per colour). A voxeliser is the same entity with `source: "rock.glb"` and its settings. The entity keeps the source, so re-import is hot reload. One named voxel asset serves as a placed model and, by name from a `body_kind`, as a body.

MESH CHARACTERS THAT ARE NOT VOXELS. `placed` never meant 'whatever is drawn here': it is a voxel model in the tree. A character is an entity with `mesh: (file: "knight.glb")` (home: main thread; a mesh pass recorded in the overlay closure at window resolution) and `character: (..)` (home: simulation; a fixed-step controller in StepSet::Control). Its pose comes back in the snapshot by id as a previous/current pair, like BodyPose, so it is smooth at 250 fps. Attachments are children. The scene format is ready; a mesh renderer does not exist.

LOCAL LIGHTS. `light: (color, intensity, radius_m)` is registered, saved, listed and has a gizmo from the first version (the yard has two), and feeds nothing yet. When the renderer takes lights the projection is a flat array rebuilt on change, camera-relative, with the nearest N chosen when a scene has more than the table holds. Emissive voxels are already a field (`material.emission`, in the GPU record and read by no shader). The cost is in the lighting cache, not here.

UI LAYER. Not scene entities. A UI document is the same grammar and the same registry in its own world (a tree of widgets with fields), which gives it files, hot reload, overrides and undo for nothing. 'Very cheap' is the same mechanism as the scene's: a retained tree whose draw list is rebuilt only when a command dirtied it; an unchanged HUD costs one compare and one recorded draw. Editor gizmos read entities' `bounds`.

AUDIO. `sound: (clip, gain, radius_m, looped)` on an entity with a place; `listener` on the camera's. The mixer has its own thread and is handed a flat list when it changes and the listener's pose once a frame. One-shots are events, like particle bursts.

CHARACTERS, TRIGGERS, GAMEPLAY QUERIES. `trigger` is registered (the yard has one); its events cross with the snapshot as (trigger id, entered id). A game's own data is its own kinds, registered from its main; a tool that lacks the game's code keeps such components as text and writes them back. `tags` on every entity are the cheap way to find things without a kind (Teardown's lesson).

TEMPLATES, FURTHER. First version: an instance is the root; overrides are whole top-level fields of the template's entities, one level deep; a child may be switched `off`. Nested templates expand (ids mixed at each level); overrides into a nested template's children, and variants, wait for a need.

TIME OF DAY. `sun` gains a rate, or a game's system sets its fields; the cost is the cloud re-bake, which then has to move off the frame.

LARGE TERRAFORMING. A `height` layer kind between the rules and the edits (5-80 MB a square kilometre against 6.8 GB as voxels): one more entity that owns one more store.

## Cost

PER FRAME, on the draw thread, with nothing changed: one comparison - `if scene.dirty.is_empty() && session.dirty.is_empty() { return }`. Nothing walks the entity list, nothing is allocated per entity, and no lock is taken that a simulation step can hold.
- The camera stays a value the app owns (viewer.rs:184-189); the scene's camera entity is where it starts.
- Effects, Environment and materials are the values the renderers take today, rebuilt from entities only when a command dirtied them. Emitters that follow the camera are still worked out inside the particle renderer from the same struct (Emitter::place, effects.rs:367-374).
- Bodies, gas and sheets: `Session::frame` is `SceneSim::frame` (scene_sim.rs:1368-1386): one mutex lock around an Arc clone, then the existing loop. It gets cheaper by one thing: the environment-variable lookup per body per frame (scene_sim.rs:1283) is hoisted out.
- The present and pacing sequence is not touched.

PER STEP, on the simulation thread:
- commands are drained where jobs are drained now (runner.rs:110-112);
- springs and gas sources are reconciled in StepSet::Control: a flag test when none changed, a handful of `emit` calls otherwise;
- BodyPose grows by 8 bytes (the id): at most 32 KB more in the snapshot clone, for 4,096 bodies.

ON A CHANGE (an editor's action, a hot reload - never in a benchmark):
- a field: one struct to text and back, microseconds;
- effects: Vecs of tens of items rebuilt;
- sun or cloud: the cloud bake, which already exists and waits for the device (renderer.rs:967-986) - a hitch in edit mode, to be moved off the frame before a game moves its sun;
- a placed model, a mask, a brush stroke: `Streamer::rebuild` over the old and new boxes, the mechanism digs use, ahead of other streaming work;
- generator or frame: the world reopened, as a start is.

AT LOAD:
- about 20 KB of RON for alpine: under a few milliseconds; references checked; indices assigned;
- models and the world exactly as now: tree models a few seconds, the world from its cache, or 3 s quick, or 40 s full;
- one AlpineSource fewer (two, not three), each of which can hold up to 150 MB of height tiles;
- the world key: a hash of a few hundred bytes of text.

IN MEMORY: the document world is a few hundred entities, well under a megabyte.

THE ONE COST I CANNOT SIGN FOR WITHOUT A RUN: two `Edited` layers stacked where there is one. Empty, the second adds one atomic load to every classify and sample (edit.rs:841, 948), and classify is asked hundreds of millions of times in a build (alpine.rs:984-986): my estimate is a few tenths of a second on a 40 s build, spread over all cores, and nothing a frame can see. With authored edits present, a block near them pays a second read lock. Step 4 measures the build both ways, two runs each, before this is kept; the fallback is one layer whose chunks and shapes carry a bit for 'authored'.

WHY IT IS NOTHING: the design adds no reader to the frame. The renderer is told what to draw, as bodies.rs:8-10 says it should be; the entity model only decides, when something changes, what it is told.

## Steps

### 1. 0. Let the four in-flight branches land

No restructuring of main.rs, viewer.rs, scene_sim.rs or runner.rs before smoke/own-layer, water/lake-in-motion, water/meets-physics and fix/midair-freeze are merged. Steps 1 to 3 are new crates and new files only and can be written meanwhile.

**Check:** git branch shows the four merged; TODO.md's last section is filled in. cargo test and the headless tests pass on main as they did before.

### 2. 1. voxel-ecs: the ECS in a crate of its own, with identity

Move ecs.rs and app.rs as they are into crates/voxel-ecs; voxel-sim re-exports them. Add World::entities(), remove_resource, the Id, Name and Parent components, the Ids map and IdMint. Make Storage::insert crate-private (it accepts dead entities today, ecs.rs:82-94). Name the kind in the get and get_mut panics.

**Check:** The 93 tests of voxel-sim and the 3 of ecs.rs pass unchanged, with no edit to tests.rs. New unit tests: entities() lists exactly the living; an Id survives a despawn and respawn of its slot naming nothing; a stale Entity cannot corrupt a storage. No binary changes behaviour: a headless still before and after, compared with voxel --diff at tolerance 0.

### 3. 2. voxel-scene core: Fields, registry, file, commands - no engine wiring

Fields over ron's RawValue (reader and the 90-line writer), Registry, SceneFile and EntityRec, the canonical writer, parent transforms, Command with inverses and History, reference checking. A handful of toy kinds for the tests. Templates are left for step 8.

**Check:** CPU-only unit tests. (a) THE FIRST TEST, since it rests on ron internals I read and did not run: a struct body with an enum (Sphere(10.0)), an Option of a tuple, a hex integer and a nested struct goes text to Fields to struct to Fields to text unchanged. If it fails, fall back to erased-serde 0.4 before going further. (b) save(load(text)) is byte-identical for a canonical file. (c) a default field is left out and comes back. (d) an unknown kind is written back untouched; an unknown field is an error with its line. (e) for every Command, undo after apply gives a byte-identical save. (f) an f64 position survives text bit for bit. (g) a migration renames a field of a version-1 file.

### 4. 3. The real kinds, the projections, and alpine::author writing the scene

Every kind of the alpine files with its conversion to the engine's or the simulation's type by exhaustive struct literal. The projections: effects(), environment(), materials(), physics_defs(), tour(), start_camera(). alpine::author(seed, depth, pos), still inside voxel-engine for now, built from today's alpine_effects, alpine_tour, materials() and the spawn search; voxel --author alpine writes the four files, which are checked in.

**Check:** CPU only, no GPU. The Debug text of scene.effects() equals that of alpine_effects(&src, spawn) byte for byte (Effects derives Debug, effects.rs:392); the same for Environment, for each tour stop, and for physics_defs() against PhysicsDefs::parse(BUILTIN); materials() equal by gpu_bytes() and names. A test asserts author(1337, 10, None) equals the checked-in files byte for byte. The /*T*/ numbers in this design are replaced by what the program wrote.

### 5. 4. Scene::build_voxels and Scene::read replace the hand set-up in main.rs

The generator, rule and model registries; the stack built from entities (one near generator, one far, Composed in the same construction order, the authored and session Edited layers). main.rs lines 2249-2537 and 2600-2614 become Scene::read or alpine::author plus build_voxels; --scene <path>; description flags become overrides; --off and --set. Cache key strings are kept as they are for now through a compatibility function in the alpine code, so no world is rebuilt.

**Check:** LV_WORLD_HASH (main.rs:386-403): near and far node, material and normal hashes equal before and after. The first run after logs 'loaded cached near world'. --stream-test with --edit-test, and tools/measure/lod_truth.sh, as the standing rule asks. A still with --no-effects --no-stream and one with effects (headless time is frame/250), each compared by voxel --diff at tolerance 0. --blast-test, --hang-test, --spring-test, --lake-test give the same counts. World build time with one Edited against two, two runs each, interleaved. The headless flight --path bench:40@300 --frames 3600 within noise. GPU runs only after nvidia-smi shows the card free, headless.

### 6. 5. The second scene, and placed models that can change

The built-in flat and empty generators and shape models; PlacedList in place.rs (indexed by x and z, ordered by id, insert, remove, move, a generation in Composed's memo keys; Scatter's memo keyed by an id). The list and placed kinds; a moved placement rebuilds its two boxes. The yard scene is checked in and opened by the same binary.

**Check:** The yard's world hash is the same on three runs (PlacementList as it stands walks a randomly seeded HashMap). --stream-test on the yard. A placement moved by a command, then --stream-test style comparison against a fresh build of the moved scene: equal. One headless picture of the yard from a chosen camera, looked at. grep -ri alpine in crates/voxel-scene finds nothing. place.rs changed, so: one world rebuild expected and announced, then --stream-test with --edit-test and lod_truth.sh on alpine.

### 7. 6. The simulation from the scene; things that persist as entities

Session::start builds the Sim from the scene's projections (one parse, plugin order fixed in one place) at the seven sites that repeat build + settling + Breaker::new. Breaker, DigJob and Change move to voxel-sim. Spawners for body, joint, cloth, lump, bridge, spring, gas_source; springs and gas sources reconciled in StepSet::Control and removable; the id in BodyPose; draw slots from a free list, not id % 4096. The headless flags --bodies, --bridge, --cloth, --lump, --spring-at become commands that spawn entities.

**Check:** voxel-sim's tests pass. --blast-test, --hang-test, --spring-test, --lake-test and --sheet-truth give the same numbers as before the step. The yard's crate, spring and smoke appear in a headless picture after --sim-steps. A spring entity removed stops its water (a new unit test). A stepped-by-hand run gives the same snapshot twice.

### 8. 7. Edits on disk; the authored layer; a first save game

First the fault: Edited must not answer empty for a coarse cell that holds single-voxel additions. Then EditLayer write, read, capture, apply and clear inside edit.rs; the .lve format with its material name table; brush commands on the authored layer with patches for undo; Session::save and Session::load for a session at rest.

**Check:** The fault: voxels set 40 m above the ground, the camera moved 6 km off and back, --stream-test with --edit-test equal to a fresh build (it should fail before the fix; if it does not, the reading was wrong and that is recorded). Round trip: a layer written and read answers get(p) alike for every touched chunk, and its shapes are equal bit for bit. A scene with stored edits loaded: --stream-test equals a fresh build. A crater saved and loaded: headless stills before and after compared with voxel --diff at tolerance 0, simulation off.

### 9. 8. Play and stop; templates; one runtime frame

voxel-runtime: the frame of viewer.rs and of main.rs's headless closure as one, with the pacing code moved untouched; sync() applying a scene's Changes (rebuild boxes, re-upload, re-bake). Session play, pause, step-once and stop. Templates: from, over, off, id mixing. File watching for hot reload.

**Check:** Play, ten blasts, stop: the world hash of a fresh build of the scene equals the streamed tree after stop (--stream-test style), and the saved scene is byte-identical to before play. The windowed benchmark, old binary and new, interleaved, two or more runs each side: 1% lows within noise, BENCH lines unchanged; and the headless flight. Because the window opens on the user's desktop, these runs are few and announced. The yard's two lanterns give four entities with the same ids on two loads; the override shows in get(). Editing a number in effects.scene.ron while the viewer runs changes the particles with no restart.

### 10. 9. The mechanical moves, and the cache keyed by the scene

alpine.rs, alpine_place.rs, author.rs and noise.rs to content/alpine as a Pack with its own fingerprint; the cache key becomes engine fingerprint, generator fingerprint, Scene::world_key and build parameters, with slots kept per scene; the four unit tests that used alpine content get a small built-in test content; the app's reads of alpine::mat become roles.

**Check:** LV_WORLD_HASH equal before and after the move. One cache rebuild, expected and said beforehand (about 40 s, the old files dropped). Every script in tools/measure runs and cuts its log lines (their sed patterns expect prefixes ending in voxel] or stream]: log targets are kept). grep alpine in voxel-engine, voxel-sim, voxel-scene and voxel-runtime finds nothing. cargo test across the workspace.

## Not doing

- Entities generated at open by registered spawners. The list is always concrete; code that computes entities (alpine::author) writes them, once, as a tool or behind --seed and --pos. Game code that spawns while running does so in the session, through the same call.
- Reflection, a derive macro of our own, or a scene language. serde derive, ron 0.12.2 and two small adaptors are the whole mechanism. Overrides and defaults stop at whole top-level fields.
- ron::Value as the dynamic value: it cannot hold an enum variant's name (ron-0.12.2/src/value/mod.rs:24-34).
- Making a rule's instances, water columns, gas cells, voxels or particles entities. The entity is their source.
- One world shared between the draw thread and the simulation, or the camera in the simulation's world: either makes a frame wait on a step.
- Writing an ECS Entity, a Vec index, a bare material byte, a Rust type path or an f32 position into any file.
- Storing generated terrain, or the 180 tree models, in a scene. The world cache is not a scene and is not extended toward one.
- Authored structures as edits. Structures are models placed; the edit layer is for sculpting and destruction.
- serde in voxel-engine, or mirrors by flatten. The engine's renderer-facing types stay as they are; the scene crate converts with exhaustive struct literals.
- Last-file-wins layering of definitions (data packs), variants, and overrides into nested templates. Two definitions with one name is an error.
- A scripting or expression language for placement density, anchors or snap-to-ground. A rule's fields are named functions the generator offers; snapping is something the editor does once and stores.
- Region streaming of entities, one file per entity, or a grid of entity cells. The format leaves room (random ids, soft references, bounds on area files, sub-blocked .lve); none of it is built now.
- Authored content in the far tree, free rotation in the tree, a mesh renderer, local lights in the renderer, the UI layer: the format carries them from the first file, the engine work is theirs.
- Viewer tools, dig rules and their numbers, trace share, governor floor, resolution, light budget or cache policy in a scene.
- In-flight save games in the first version: a save is taken at rest.
- General change detection or events in the ECS. Commands carry what they dirtied.
- Rewriting the present and pacing code, the streamer's interface or the renderers' inputs. The runtime wraps them.
- Changing cache key strings or moving the alpine files before the last step.

## Risks

- The Fields reader rests on how ron 0.12.2 treats struct bodies and RawValue (src/de/mod.rs:623-639, 1139-1141; src/de/id.rs:31-43). I read that code and could not run it. It is the first unit test of step 2; the fallback is erased-serde 0.4 (already in the local cargo registry) or a 300-line reader of our own, behind the same Fields type.
- Bit-identity of the projections. The storm's cloud base is parent + child in f64; a zone's bottom is at - below. These reproduce today's arithmetic only if the transform code adds without rotating when a parent has no angle. Guarded by the Debug-text equality tests of step 3 and the picture diffs of step 4.
- Two stacked Edited layers: cost not measured (one more atomic load per sample when empty, a second read lock near authored edits). Measured in step 4; the fallback is one layer with an authored bit.
- The Edited fault at cells wider than 1 m (content-boundary.md) was found by reading and never run. If real, loaded edits far from the camera vanish; it must be fixed before step 7 stores anything.
- The streamer's round trip differs from a fresh build for a reason not yet known (TODO.md:49-51). Any load test that moves the camera can fail for that reason and not for the loader's.
- Adding a model to a scene rebuilds the world's cache (the prefab table is a fixed range built with the world, world.rs:66-68): 40 s on alpine each time a model set changes, until prefabs are cached per model.
- ModelLod's far views were tuned on trees. A wall or a house placed as a model may be see-through at 1 to 5 km; this needs a picture, not a reading, before hand-built scenes are promised to look right from afar.
- Nothing authored is in the far tree: placed models and edits end at about 18 km, single-voxel edits at about 5 km. A user who builds a tower will see it vanish from the next range.
- A removed or masked rule instance is exact only where instances are listed (to 4 m cells for the forest); beyond that the rule's Stand still counts it, so a clearing fills in with far forest until the mask scales the stand.
- The alpine generator is compiled against material bytes (alpine::mat). The scene's table must agree and the check at open is all that enforces it; a second scene that reuses the generator with its own table gets an error, not a remap.
- Definitions as entities and ids derived from names are unusual. A hand-kept library renamed by hand changes its ids; harmless while definitions are referred to by name, wrong if something ever refers to one by id.
- Emitter state in the particle renderer is by list position (particles.rs:697-700). Until the remap exists, adding or removing an emitter in the editor resets or swaps their bursts.
- Editing the sun or a cloud re-bakes clouds with the device idle (renderer.rs:967-986): a visible hitch in the editor, and a wall if a game wants a moving sun.
- Sheet-water, liquid and rubble write the session layer from the simulation thread. Stop must wait for digs and write-backs in flight (edit.rs:787-803) before it empties the layer, or a late write lands in a layer that is being cleared.
- After a load the storages are in another order, so physics does not replay identically. Accepted; no check may assume load-then-run equals run-straight-through.
- The measurement scripts cut log lines by text and by prefixes ending in voxel] or stream]. Moving code into voxel-runtime changes module names unless log targets are set by hand.
- The four in-flight branches rewrite parts of scene_sim.rs (629 lines) and touch runner.rs. Step 6 is written against what lands, not against today's line numbers.
- In the alpine listing here, thirteen numbers marked /*T*/ are stand-ins: I could run nothing. Spawn x and z and its rounded height are from earlier run logs; the storm's ground is 1152.0 only if its centre is over the lake, which a comment in alpine_effects.rs:20-21 suggests and no run confirmed.
- Scope. Hierarchy, templates, sessions and a registry are a lot before the first visible result. The order answers it: steps 1 to 4 alone make the alpine scene a file read like any other, with identical hashes and pictures; templates and play come after.

## Questions for the user

- Is the test scene's storm fixed in the world? Today --pos moves the storm, the emitters and the tour with it, and --seed moves everything. I recommend the checked-in alpine scene be one concrete scene (seed 1337: the storm stands where it stands, you can drag it in an editor), with --seed and --pos still working by re-authoring the scene in memory, so no script changes. The other choice keeps the storm 'wherever the spawn is' and makes it something an editor cannot move.
- Must a save game keep things in mid-air? I recommend the first version saves at rest: it waits a moment for digs and falling trees to land, and pieces still flying are settled or dropped. Saving a blast in flight means storing each piece's voxels and is perhaps a week more; say if you want it from the start.
- How far must hand-built things be seen in the first editor milestone? As the engine is, a placed building is drawn to the near tree's edge (about 18 km) and single edited voxels to about 5 km; nothing hand-made reaches the far tree. I recommend accepting that for the first milestone and taking 'authored content in the far tree' as its own piece of engine work after free placement.
- Where should materials, effects and kinds of body live: with each scene, or shared by a project? The format does either (they are library files a scene names). I recommend a shared assets/lib for kinds that read like a library (bodies, gases, common effects) and a material table per scene, since the byte in every voxel belongs to one scene's world.
- Disk: with more than one scene, how many built worlds may the cache keep? Today it keeps two per kind for the whole program, so opening the yard would evict alpine's 579 MB world and cost a 40 s rebuild next time. I recommend one full and one quick world per scene under a total budget you choose (I would start at 4 GB), oldest dropped first.
- Will the editor live in the engine's window (on the UI layer you asked for), or be a separate program? I recommend in the window, later, on the UI layer. Nothing in this design depends on the answer: every editor call is ids, names and text either way.