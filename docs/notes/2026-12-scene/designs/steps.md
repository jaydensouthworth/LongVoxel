# Design C: the smallest steps that get there

**Said Two Ways - a scene file the engine already obeys, reached in seven checked steps**

## Thesis

1. A scene IS a folder holding one text file (RON) that describes a world frame, a material table, a stack of voxel layers (weakest first), a sky, definitions by name, and entities - with binary side files for bulk voxels. It holds no built tree, no index and no run-time state.
2. Every part can be said one of two ways: as DATA in the file, or as the NAME of registered code with parameters. A procedural world is mostly names, a hand-built scene mostly data, a hybrid both, in one file shape.
3. An entity IS a 64-bit id that is never reused, a name, and components keyed by registered kind names. It lives in an authoring world (the engine's own ECS) on the main thread. What is simulated is mirrored into the simulation's world by that id. What a rule places by the million is never an entity: its layer is.
4. `Scene::open(file, registry)` is the only way a scene comes to be, and it returns the very values main() assembles by hand today: the source stack under one `Edited`, the far source, the material registry, `Effects`, `Environment`, the start camera.
5. The one idea everything follows from: because any part may be a name, step 1 describes the alpine scene with EVERY part as the name of today's code, untouched. That step is tiny, and it keeps the world hash, the picture and even the cache key.
6. Each later step moves ONE part from a name to data, or one hand-wired job into the scene, and is proved by a hash, a count or a picture that must not move.
7. Authored and run-time are two layers of the same types: authored edits under run-time edits, authored entities under a save's. Save games, play/stop and undo are then layering, not new formats.
8. Nothing of it is walked per frame. The renderer keeps taking the flat values it takes today, rebuilt only when a change is applied.
9. Three things I found by checking the code change what the six notes assume; they are in the steps: the alpine layers cannot be listed separately without a cache rebuild, a terrain height depends on the `step` it is asked at, and `ron` 0.12.2 has `RawValue`.
10. I ran nothing. Every line number is of main at 8055e7b and will shift when the four unmerged branches land.

## The alpine scene in this format

Three files in `assets/scenes/alpine/`, as they stand after step 6. "[1]" marks what the nine-line file of step 1 already says this way (that file is quoted in step 1). No RON extensions are used, so every `Option` is written `Some(..)`.

Two limits of what is written here:
- The storm, emitters, tour and start camera are named as spawners, not stored records. Their heights come only from a run: `AlpineSource::height_m` answers differently for each `step` it is asked at (alpine.rs:1112-1118; the effects ask at 1.0, the tour at 0.5, the spawn at 0.1), so no generic ground query reproduces them to the bit.
- The start's x and z (30128, 30788) are my inference from the search grid (32768 - 12 x 220, 32768 - 9 x 220) and from the measurement scripts' `--view-pos 30128,0,30788`. Its y is not known to me.

```ron
// ===== assets/scenes/alpine/scene.ron =====
// Machine-owned: an editor rewrites this file whole (ids sorted, defaults left out, comments lost).
// The definition files it names are human-owned and never rewritten by a tool.
(
    format: 1,                                   // [1]
    name: "alpine",                              // [1]
    id: 0x6c76616c70696e65,                      // what a save game names (step 5)
    requires: ["alpine"],                        // the content pack whose registered code is named below

    // World frame [1]. Near tree: 4^10 voxels of 6.25 cm = 65,536 m a side, corner at the origin,
    // so the middle is (32768, y, 32768). Far tree: the same generator asked again in 16 m voxels,
    // 4^9 of them = 4,194 km, the near world centred in it (the engine works out the offset).
    world: (
        seed: 1337,                              // handed to every registered piece
        depth: 10,
        far: Some((voxel_m: 16.0, depth: 9)),
        block: 16,                               // instance block: 1 m
        place_seed: 0x51A6,                      // the placement layer's own (coarse-cell dither)
    ),

    materials: File("materials.ron"),            // step 6; Code("alpine.materials") before

    // The voxel stack, weakest first. Over it the engine lays the run-time edit layer
    // (digs, settled rubble, poured water): a save game's, never this file's.
    layers: [
        // Terrain: height function, lake, surface materials, snow line, grass blades and flowers,
        // forest floor, the 3-cell shell and the buried ground under it. Code for good.
        // Asked at the far frame it draws its own forest as canopy stand-ins.
        Generator(code: "alpine.terrain", with: (water_level_m: 1152.0, own_forest: false)),
        Placed(
            id: "boulders",
            // five lumps of rock veined with stone, mossed on top: "boulder/0" .. "boulder/4"
            models: [Generated(code: "alpine.boulders", with: (count: 5))],
            by: Rule(code: "scatter", with: (
                plot: 6, seed: 0xB01D, sunk: 6, whole_blocks: false,
                weights: [1.0, 1.0, 1.0, 1.0, 1.0],
                density: "alpine.boulder_density",   // (0.03 + 0.22 high^2) open^2; none under water
                ground: "alpine.ground",
            )),
        ),
        Placed(
            id: "forest",
            // 180 models: spruce, larch, arolla x 15 heights (2.5 m + 1.5 m k) x 4 shapes,
            // "spruce/h00/v0" .. "arolla/h14/v3"; grown from a fixed hash, not from the seed
            models: [Generated(code: "alpine.trees")],
            // at most a tree to a 6 m plot, by forest density, treeline and vigour; trees are
            // listed one by one while cells are 4 m or finer, a stand's statistics beyond
            by: Rule(code: "alpine.forest"),
        ),
    ],

    // Sun, air and wind: one of each to a scene, so a block and not entities. Sun and exposure: [1].
    sky: (
        sun: (azimuth_deg: 125.0, elevation_deg: 34.0, radius_rad: 0.012, intensity: 1.75),
        haze: (per_m_at_800m: 0.000011, height_m: 1400.0),
        exposure: 1.0,
        wind: Some((direction: (0.8, 0.6), strength: 1.25, gust_m: 9.0, speed_m_s: 3.2, reach_m: 14.0)),
        // Engine constants until a second scene needs other values: the sky's ground-bounce
        // colour (atmosphere.rs:119-121) and the still-water ripples (shaders/water.glsl:20-38).
    ),

    definitions: File("effects.ron"),            // step 4; inside the code of "alpine.effects" before

    simulation: (
        physics: "../../physics.ron",            // step rate, gravity, matter by material name,
                                                 // 8 bodies, 2 soft kinds, 3 gases, liquid limits
        settle: (after_s: 1.0, most: 8),         // rubble is world again a second after it rests
        flow: true,                              // voxel liquid runs
        sheets: true,                            // liquid in sheets, default configuration
        sheet_liquid: "water",                   // the material sheets are drawn as
        plugins: [],                             // a game's own registered systems, after the engine's
    ),

    // Entities made by registered code from the built world: what a procedural scene has in
    // place of stored records. Each gets the id fnv64("<code>/<key>"), the same every run, and
    // is listed, selected and inspected like a stored one. Through step 4 the numbers below
    // are still the literals of alpine_effects.rs:456-533; they become these parameters in
    // step 6. Only the anchoring stays code.
    spawners: [
        // 1 entity "start": Transform + Camera(start). The most forested of 29 x 29 points
        // 220 m apart about the middle, scored 3 x forest density - |h - want| / 1500.
        (code: "alpine.spawn", with: (half_cells: 14, cell_m: 220.0, want_height_m: 1350.0,
            above_ground_m: 24.0, yaw_deg: 180.0, pitch_deg: -6.0, fov_y_deg: 60.0)),
        // 8 entities: a cloud, two rain zones, a wind zone, four emitters. The storm stands at
        // start + offset on the higher of ground and lake; the motes on the ground of a meadow.
        (code: "alpine.weather", with: (
            storm_from_start_m: (-560.0, -330.0),
            rain: (kinds: ["rain", "rain, from afar"], radius_m: 95.0, below_m: 110.0, above_m: 150.0),
            cloud: (radius_m: 170.0, height_m: 95.0, color: (0.86, 0.87, 0.90), cell_m: 5.0,
                    sun_through: 0.22, veil_per_m: 0.004, seed: 7),
            wind_zone: (radius_m: 190.0, extra: 1.6),
            follow: [
                (effect: "storm leaves", follow_m: 150.0, ride_m: 38.0),
                (effect: "whitecaps",    follow_m: 170.0, ride_m: 6.0),
                (effect: "shore foam",   follow_m: 900.0, ride_m: 6.0),
            ],
            motes_from_start_m: (-20.0, -8.0),
            motes: (effect: "motes", follow_m: 70.0, ride_m: 0.5),
        )),
        // 8 entities: Transform + View, the guided tour (captions and motion are in the code;
        // the calm shore is found by marching up to 700 m from the lake's middle)
        (code: "alpine.tour"),
    ],

    // No stored entity yet. `voxel --scene alpine --bake` (step 5) writes seventeen records here
    // in place of the three lines above, if that is wanted (the first question). One of them:
    //   (id: <fnv64 of "alpine.weather/cloud">, name: "storm cloud", has: {
    //       "Transform": (pos: (29568.0, <rain ground + 150, as the run gives it>, 30458.0)),
    //       "Cloud": (radius_m: 170.0, height_m: 95.0, color: (0.86, 0.87, 0.90), cell_m: 5.0,
    //                 sun_through: 0.22, veil_per_m: 0.004, seed: 7),
    //   }),
    entities: [],

    // Not the engine's to read: carried for the program that runs the scene, written back untouched.
    extras: {
        "viewer": (vista_agl_m: 4600.0),
        "bench": (speed_m_s: 40.0, agl_m: 34.0, weave_rad: 0.45),
    },
)
```

```ron
// ===== assets/scenes/alpine/materials.ron =====
// One byte a voxel. Ids are pinned here for good: cached trees, models and edit files hold
// them, and the terrain code is compiled against them and checks name and id at open.
// kind: Solid (roughness 0.9) | Foliage (0.8, lit through) | Hard (crisp cube faces) | Clear.
// Linear albedo. f0 is 0.04 unless said. Physical matter is joined by name in physics.ron.
[
    (id: 1,  name: "grass",              kind: Foliage, albedo: (0.105, 0.175, 0.045), variation: 0.30, macro_variation: 0.35),
    (id: 2,  name: "dirt",               kind: Solid,   albedo: (0.160, 0.110, 0.070), variation: 0.22, macro_variation: 0.20),
    (id: 3,  name: "stone",              kind: Solid,   albedo: (0.220, 0.220, 0.230), variation: 0.16, macro_variation: 0.20),
    (id: 4,  name: "snow",               kind: Solid,   albedo: (0.860, 0.890, 0.940), variation: 0.03, macro_variation: 0.05),
    (id: 5,  name: "sand",               kind: Solid,   albedo: (0.450, 0.400, 0.280), variation: 0.12, macro_variation: 0.15),
    (id: 6,  name: "water",              kind: Clear,   albedo: (0.026, 0.117, 0.124), absorb: (1.05, 0.21, 0.15), f0: Some(0.02)),
    (id: 7,  name: "rock",               kind: Solid,   albedo: (0.265, 0.250, 0.235), variation: 0.22, macro_variation: 0.30),
    (id: 8,  name: "meadow",             kind: Foliage, albedo: (0.150, 0.200, 0.060), variation: 0.28, macro_variation: 0.40),
    (id: 9,  name: "scree",              kind: Solid,   albedo: (0.330, 0.310, 0.290), variation: 0.28, macro_variation: 0.25),
    (id: 10, name: "bark",               kind: Hard,    albedo: (0.130, 0.090, 0.060), variation: 0.35, macro_variation: 0.10),
    (id: 11, name: "spruce",             kind: Foliage, albedo: (0.034, 0.082, 0.034), variation: 0.40, macro_variation: 0.25),
    (id: 12, name: "spruce-inner",       kind: Foliage, albedo: (0.020, 0.050, 0.024), variation: 0.40, macro_variation: 0.25),
    (id: 13, name: "spruce-tip",         kind: Foliage, albedo: (0.066, 0.140, 0.044), variation: 0.35, macro_variation: 0.25),
    (id: 14, name: "larch",              kind: Foliage, albedo: (0.095, 0.160, 0.038), variation: 0.35, macro_variation: 0.25),
    (id: 15, name: "larch-tip",          kind: Foliage, albedo: (0.170, 0.240, 0.050), variation: 0.30, macro_variation: 0.25),
    (id: 16, name: "needle-litter",      kind: Solid,   albedo: (0.185, 0.120, 0.062), variation: 0.30, macro_variation: 0.25),
    (id: 17, name: "moss",               kind: Foliage, albedo: (0.085, 0.150, 0.036), variation: 0.30, macro_variation: 0.20),
    (id: 18, name: "flower-yellow",      kind: Foliage, albedo: (0.780, 0.560, 0.050), variation: 0.10, sways: true),
    (id: 19, name: "flower-white",       kind: Foliage, albedo: (0.850, 0.850, 0.800), variation: 0.08, sways: true),
    (id: 20, name: "flower-violet",      kind: Foliage, albedo: (0.340, 0.150, 0.560), variation: 0.12, sways: true),
    (id: 21, name: "grass-dry",          kind: Foliage, albedo: (0.290, 0.260, 0.105), variation: 0.25, macro_variation: 0.20),
    (id: 22, name: "arolla",             kind: Foliage, albedo: (0.028, 0.076, 0.048), variation: 0.40, macro_variation: 0.25),
    (id: 23, name: "arolla-tip",         kind: Foliage, albedo: (0.055, 0.125, 0.070), variation: 0.35, macro_variation: 0.25),
    (id: 24, name: "lakebed",            kind: Solid,   albedo: (0.210, 0.200, 0.165), variation: 0.25, macro_variation: 0.25),
    (id: 25, name: "grass-blade",        kind: Foliage, albedo: (0.105, 0.175, 0.045), variation: 0.30, macro_variation: 0.35, sways: true),
    (id: 26, name: "straw-blade",        kind: Foliage, albedo: (0.290, 0.260, 0.105), variation: 0.25, macro_variation: 0.20, sways: true),
    // what a cell coarser than a voxel is given where grass grows: turf and blades as one colour
    (id: 27, name: "grass-sward",        kind: Foliage, albedo: (0.1189, 0.1814, 0.0495), variation: 0.30, macro_variation: 0.35),
    (id: 28, name: "grass-sward-bloom",  kind: Foliage, albedo: (0.1285, 0.1873, 0.0521), variation: 0.30, macro_variation: 0.35),
    (id: 29, name: "meadow-sward",       kind: Foliage, albedo: (0.1301, 0.1876, 0.0533), variation: 0.28, macro_variation: 0.40),
    (id: 30, name: "meadow-sward-bloom", kind: Foliage, albedo: (0.1397, 0.1936, 0.0556), variation: 0.28, macro_variation: 0.40),
    (id: 31, name: "forest-floor-sward", kind: Foliage, albedo: (0.1445, 0.1747, 0.0553), variation: 0.30, macro_variation: 0.30),
]
```

```ron
// ===== assets/scenes/alpine/effects.ron =====
// Kinds of particle and particle effects, by name. Human-owned.
// Order is kept: an effect's place in this list is its place in the GPU's table (32 at most).
// Only what differs from the engine's defaults is written (effects.rs:289-335: a white square
// the size of a voxel that lives a second and does nothing). on_hit names an effect.
(
    particle_kinds: [
        (name: "rain", color: (0.86, 0.92, 1.0, 0.75), width_m: 0.02, streak_s: 0.05,
         velocity: (2.6, -9.5, 1.5), density: 0.55, range_m: 44.0, near_m: 2.5, glow: 0.7, lands: true,
         splash: Some((color: (0.9, 0.95, 1.0, 0.85), size_m: 0.22, time_s: 0.2, water_size_m: 0.55, water_time_s: 0.7))),
        (name: "rain, from afar", color: (0.80, 0.86, 0.96, 0.5), width_m: 0.075, streak_s: 0.22,
         velocity: (2.6, -9.5, 1.5), density: 0.0065, range_m: 1800.0, near_m: 110.0, min_width_px: 1.0,
         glow: 0.6, lands: true),
    ],
    effects: [
        (name: "storm leaves", shape: Box((30.0, 3.0, 30.0)), snap: Foliage, snap_reach_m: 70.0,
         rate: 11000.0, gusts: 0.4, clear_s: 0.4, rest_s: 3.0, through_foliage: true, streak_s: 0.03,
         life_s: (6.0, 10.0), spread: 0.5, speed: (0.6, 2.4), gravity: 1.7, drag: 1.2, wind: 0.9,
         turbulence: 9.0, collide: Stick, floats: true, size_m: (0.1, 0.1),
         color: ((0.70, 0.80, 0.46, 1.0), (0.72, 0.72, 0.40, 1.0), (0.68, 0.60, 0.34, 0.0)),
         color_mid_at: 0.8, flutter_hz: 2.5, range_m: 260.0, collide_m: 120.0,
         on_hit: Some(("ring on water", 1))),
        (name: "ring on water", snap: Water, life_s: (0.7, 1.0), size_m: (0.25, 0.7),
         color: ((0.9, 0.95, 1.0, 0.8), (0.9, 0.95, 1.0, 0.8), (0.9, 0.95, 1.0, 0.8)),
         flat: true, ring: true, glow: 0.4),
        (name: "whitecaps", shape: Box((48.0, 1.0, 48.0)), snap: Water, snap_reach_m: 70.0,
         rate: 110000.0, gusts: 0.6, life_s: (0.8, 1.8), wind: 0.6, floats: true, size_m: (0.25, 0.25),
         lace: 0.4, color: ((0.95, 0.97, 1.0, 0.0), (0.95, 0.97, 1.0, 0.85), (0.95, 0.97, 1.0, 0.0)),
         color_mid_at: 0.2, flat: true, glow: 0.2, range_m: 320.0),
        (name: "shore foam", shape: Box((45.0, 1.0, 45.0)), snap: Shallows(0.6), snap_reach_m: 70.0,
         rate: 60000.0, life_s: (5.0, 9.0), size_m: (0.1875, 0.1875), lace: 0.55,
         color: ((0.96, 0.98, 1.0, 0.0), (0.96, 0.98, 1.0, 0.85), (0.96, 0.98, 1.0, 0.0)),
         color_mid_at: 0.15, swash: (0.5, 0.28), flat: true, glow: 0.15, range_m: 500.0),
        (name: "motes", shape: Sphere(10.0), rate: 260.0, burst: 1800, life_s: (6.0, 12.0), spread: 1.0,
         speed: (0.05, 0.3), gravity: -0.03, drag: 0.8, wind: 0.25, turbulence: 1.3, size_m: (0.03, 0.03),
         color: ((1.0, 0.96, 0.7, 0.0), (1.0, 0.96, 0.7, 0.95), (1.0, 0.92, 0.6, 0.0)), color_mid_at: 0.3,
         glow: 0.9, lit: 0.0, needs_sun: 0.92, backdrop_m: 300.0, collide: Die, range_m: 110.0,
         collide_m: 45.0, near_m: 1.2),
        (name: "sparks", shape: Sphere(0.15), burst: 400, life_s: (0.9, 2.6), spread: 0.8,
         speed: (3.0, 9.0), gravity: 9.8, drag: 0.4, wind: 0.1, collide: Bounce(0.5), size_m: (0.04, 0.025),
         color: ((1.0, 0.95, 0.7, 1.0), (1.0, 0.6, 0.15, 1.0), (0.8, 0.15, 0.03, 0.0)), color_mid_at: 0.4,
         streak_s: 0.03, glow: 1.0, lit: 0.0, range_m: 200.0, collide_m: 150.0,
         on_hit: Some(("spark bits", 2))),
        (name: "spark bits", life_s: (0.25, 0.6), spread: 0.7, speed: (0.8, 2.5), gravity: 9.8, drag: 0.5,
         collide: Die, size_m: (0.022, 0.012),
         color: ((1.0, 0.8, 0.4, 1.0), (1.0, 0.5, 0.1, 1.0), (0.7, 0.1, 0.02, 0.0)),
         streak_s: 0.03, glow: 1.0, lit: 0.0),
        (name: "dust", shape: Sphere(0.45), burst: 260, life_s: (0.7, 2.2), spread: 0.75,
         speed: (0.4, 2.6), gravity: 1.6, drag: 2.2, wind: 0.7, turbulence: 1.5, collide: Die,
         through_foliage: true, size_m: (0.06, 0.13),
         color: ((0.52, 0.45, 0.33, 0.85), (0.56, 0.50, 0.40, 0.5), (0.6, 0.55, 0.47, 0.0)),
         color_mid_at: 0.35, range_m: 250.0, clear_s: 0.25, near_m: 0.6),
        (name: "smoke", shape: Sphere(0.9), burst: 700, life_s: (1.8, 5.5), spread: 0.9,
         speed: (0.6, 4.5), gravity: -1.1, drag: 1.3, wind: 1.0, turbulence: 2.2, size_m: (0.12, 0.42),
         color: ((0.10, 0.10, 0.10, 0.9), (0.28, 0.27, 0.26, 0.6), (0.5, 0.5, 0.5, 0.0)),
         color_mid_at: 0.3, lit: 0.85, range_m: 400.0, near_m: 1.0),
        // Rubble: voxel-sized bits in the colour of what was broken. Whoever breaks something
        // takes the "rubble ..." nearest in colour (scene_sim.rs:206-240).
        (name: "rubble earth", shape: Sphere(0.6), burst: 420, life_s: (1.6, 4.5), spread: 0.8, speed: (1.5, 8.0), gravity: 9.8, drag: 0.2, collide: Bounce(0.3), rest_s: 1.5, size_m: (0.07, 0.07), color: ((0.36, 0.27, 0.18, 1.0), (0.36, 0.27, 0.18, 1.0), (0.36, 0.27, 0.18, 0.0)), color_mid_at: 0.85, range_m: 300.0, collide_m: 100.0, clear_s: 0.12),
        (name: "rubble rock",  shape: Sphere(0.6), burst: 420, life_s: (1.6, 4.5), spread: 0.8, speed: (1.5, 8.0), gravity: 9.8, drag: 0.2, collide: Bounce(0.3), rest_s: 1.5, size_m: (0.07, 0.07), color: ((0.50, 0.50, 0.50, 1.0), (0.50, 0.50, 0.50, 1.0), (0.50, 0.50, 0.50, 0.0)), color_mid_at: 0.85, range_m: 300.0, collide_m: 100.0, clear_s: 0.12),
        (name: "rubble sand",  shape: Sphere(0.6), burst: 420, life_s: (1.6, 4.5), spread: 0.8, speed: (1.5, 8.0), gravity: 9.8, drag: 0.2, collide: Bounce(0.3), rest_s: 1.5, size_m: (0.07, 0.07), color: ((0.76, 0.70, 0.55, 1.0), (0.76, 0.70, 0.55, 1.0), (0.76, 0.70, 0.55, 0.0)), color_mid_at: 0.85, range_m: 300.0, collide_m: 100.0, clear_s: 0.12),
        (name: "rubble wood",  shape: Sphere(0.6), burst: 420, life_s: (1.6, 4.5), spread: 0.8, speed: (1.5, 8.0), gravity: 9.8, drag: 0.2, collide: Bounce(0.3), rest_s: 1.5, size_m: (0.07, 0.07), color: ((0.32, 0.22, 0.14, 1.0), (0.32, 0.22, 0.14, 1.0), (0.32, 0.22, 0.14, 0.0)), color_mid_at: 0.85, range_m: 300.0, collide_m: 100.0, clear_s: 0.12),
        (name: "rubble turf",  shape: Sphere(0.6), burst: 420, life_s: (1.6, 4.5), spread: 0.8, speed: (1.5, 8.0), gravity: 9.8, drag: 0.2, collide: Bounce(0.3), rest_s: 1.5, size_m: (0.07, 0.07), color: ((0.36, 0.44, 0.20, 1.0), (0.36, 0.44, 0.20, 1.0), (0.36, 0.44, 0.20, 0.0)), color_mid_at: 0.85, range_m: 300.0, collide_m: 100.0, clear_s: 0.12),
        (name: "rubble snow",  shape: Sphere(0.6), burst: 420, life_s: (1.6, 4.5), spread: 0.8, speed: (1.5, 8.0), gravity: 9.8, drag: 0.2, collide: Bounce(0.3), rest_s: 1.5, size_m: (0.07, 0.07), color: ((0.93, 0.95, 0.97, 1.0), (0.93, 0.95, 0.97, 1.0), (0.93, 0.95, 0.97, 0.0)), color_mid_at: 0.85, range_m: 300.0, collide_m: 100.0, clear_s: 0.12),
        // Debris: what a great blast throws, lumps of four voxels that knock up dust where they land.
        (name: "debris earth", shape: Sphere(4.0), burst: 170, life_s: (2.5, 7.0), spread: 0.7, speed: (5.0, 21.0), gravity: 9.8, drag: 0.05, collide: Bounce(0.25), rest_s: 2.5, size_m: (0.25, 0.25), color: ((0.36, 0.27, 0.18, 1.0), (0.36, 0.27, 0.18, 1.0), (0.36, 0.27, 0.18, 0.0)), color_mid_at: 0.9, range_m: 3000.0, collide_m: 500.0, clear_s: 0.35, on_hit: Some(("dust", 1))),
        (name: "debris rock",  shape: Sphere(4.0), burst: 170, life_s: (2.5, 7.0), spread: 0.7, speed: (5.0, 21.0), gravity: 9.8, drag: 0.05, collide: Bounce(0.25), rest_s: 2.5, size_m: (0.25, 0.25), color: ((0.50, 0.50, 0.50, 1.0), (0.50, 0.50, 0.50, 1.0), (0.50, 0.50, 0.50, 0.0)), color_mid_at: 0.9, range_m: 3000.0, collide_m: 500.0, clear_s: 0.35, on_hit: Some(("dust", 1))),
        (name: "debris sand",  shape: Sphere(4.0), burst: 170, life_s: (2.5, 7.0), spread: 0.7, speed: (5.0, 21.0), gravity: 9.8, drag: 0.05, collide: Bounce(0.25), rest_s: 2.5, size_m: (0.25, 0.25), color: ((0.76, 0.70, 0.55, 1.0), (0.76, 0.70, 0.55, 1.0), (0.76, 0.70, 0.55, 0.0)), color_mid_at: 0.9, range_m: 3000.0, collide_m: 500.0, clear_s: 0.35, on_hit: Some(("dust", 1))),
        (name: "debris snow",  shape: Sphere(4.0), burst: 170, life_s: (2.5, 7.0), spread: 0.7, speed: (5.0, 21.0), gravity: 9.8, drag: 0.05, collide: Bounce(0.25), rest_s: 2.5, size_m: (0.25, 0.25), color: ((0.93, 0.95, 0.97, 1.0), (0.93, 0.95, 0.97, 1.0), (0.93, 0.95, 0.97, 0.0)), color_mid_at: 0.9, range_m: 3000.0, collide_m: 500.0, clear_s: 0.35, on_hit: Some(("dust", 1))),
        (name: "blast flash", shape: Sphere(1.2), burst: 70, life_s: (0.12, 0.3), spread: 1.0,
         speed: (10.0, 30.0), drag: 5.0, size_m: (1.6, 0.6),
         color: ((1.0, 0.97, 0.8, 1.0), (1.0, 0.8, 0.35, 0.9), (1.0, 0.45, 0.1, 0.0)), color_mid_at: 0.4,
         glow: 1.0, lit: 0.0, range_m: 4000.0, near_m: 2.0),
        (name: "blast fire", shape: Sphere(2.2), burst: 300, life_s: (0.5, 1.5), spread: 0.8,
         speed: (4.0, 17.0), gravity: -3.5, drag: 2.2, turbulence: 3.0, size_m: (0.7, 1.9),
         color: ((1.0, 0.78, 0.3, 1.0), (0.95, 0.33, 0.06, 0.9), (0.12, 0.11, 0.1, 0.0)), color_mid_at: 0.45,
         glow: 0.7, lit: 0.0, range_m: 4000.0, near_m: 2.5),
        // The three below have no caller left (a dig's smoke and dust are simulation gases of
        // the same names, physics.ron:88-89); "smoke" above likewise. Kept until that is settled.
        (name: "blast smoke", shape: Sphere(2.6), burst: 420, life_s: (4.0, 11.0), spread: 0.5,
         speed: (3.0, 15.0), gravity: -2.0, drag: 0.8, wind: 1.0, turbulence: 3.0, size_m: (0.8, 3.0),
         color: ((0.09, 0.085, 0.08, 0.95), (0.26, 0.25, 0.24, 0.7), (0.5, 0.5, 0.5, 0.0)),
         color_mid_at: 0.25, lit: 0.85, range_m: 4000.0, near_m: 3.0),
        (name: "blast dust", shape: Disc(5.0), burst: 380, life_s: (2.0, 6.0), spread: 0.75,
         speed: (1.0, 7.0), gravity: 0.8, drag: 1.6, wind: 0.7, turbulence: 2.0, size_m: (0.5, 1.4),
         color: ((0.50, 0.44, 0.33, 0.6), (0.56, 0.50, 0.40, 0.35), (0.6, 0.55, 0.47, 0.0)),
         color_mid_at: 0.35, range_m: 4000.0, near_m: 3.0),
    ],
)
```

Where the rest of the inventory is, since it is in none of these three files:
- `assets/physics.ron` stays where it is and is named by `simulation.physics`.
- What a dig throws and lets out, the viewer's keys, the body caps, the benchmark flight's code, the trace share, governor, resolution, quick start and every `--flag` are the running program's and stay there. The scene carries only the three numbers in `extras`.
- The five `LV_` switches inside alpine_effects.rs stay diagnostics of the content code. `LV_RAIN_AT` is the same thing as editing `storm_from_start_m`.

## A second, hand-built scene

`assets/scenes/yard/`: a scene built by hand, with nothing of alpine's code in it, in its last form (step 7). Its first form is step 1's 25-line file: flat ground, two `box` models, a start camera.

```ron
// ===== assets/scenes/yard/scene.ron =====
(
    format: 1,
    name: "yard",
    id: 0x6c76797264303031,
    // a 256 m cube (4^6 voxels), no far tree: nothing here is to be seen from 18 km
    world: (seed: 1, depth: 6, far: None, block: 16, place_seed: 7),

    materials: Here([
        (id: 1, name: "turf",  kind: Foliage, albedo: (0.12, 0.19, 0.05), variation: 0.30, macro_variation: 0.30),
        (id: 2, name: "earth", kind: Solid,   albedo: (0.16, 0.11, 0.07), variation: 0.22, macro_variation: 0.20),
        (id: 3, name: "stone", kind: Solid,   albedo: (0.22, 0.22, 0.23), variation: 0.16, macro_variation: 0.20),
        (id: 4, name: "wood",  kind: Hard,    albedo: (0.13, 0.09, 0.06), variation: 0.35, macro_variation: 0.10),
        (id: 5, name: "water", kind: Clear,   albedo: (0.026, 0.117, 0.124), absorb: (1.05, 0.21, 0.15), f0: Some(0.02)),
    ]),

    layers: [
        // the engine's built-in generator: level ground with its top at 64 m
        Generator(code: "flat", with: (top_m: 64.0, skin: "turf", skin_m: 0.25, under: "earth")),
        // models placed one by one: where each stands is an entity below
        Placed(id: "props", models: [
            Generated(code: "box", with: (name: "plinth", size_vox: (32, 16, 32), material: "stone")),
            // stored voxel models (step 7 bakes these two from the alpine generators). A model
            // file carries material NAMES; names this scene lacks are mapped here.
            File(path: "models/boulder.lvm", palette: {"rock": "stone", "moss": "turf"}),
            File(path: "models/spruce.lvm",  palette: {"bark": "wood", "spruce": "turf", "spruce-inner": "turf", "spruce-tip": "turf"}),
        ], by: Entities),
        // voxels changed by hand: a low wall along one side (written by step 5's round-trip test)
        Edits(id: "built", file: "built.lve"),
    ],

    sky: (
        sun: (azimuth_deg: 215.0, elevation_deg: 40.0),
        exposure: 1.0,
        wind: Some((direction: (1.0, 0.2), strength: 0.6, gust_m: 9.0, speed_m_s: 2.0, reach_m: 14.0)),
    ),

    definitions: Here((effects: [
        (name: "embers", shape: Sphere(0.2), rate: 40.0, life_s: (0.8, 1.8), spread: 0.4, speed: (0.3, 1.2),
         gravity: -0.6, drag: 0.6, wind: 0.5, turbulence: 1.0, size_m: (0.04, 0.02),
         color: ((1.0, 0.8, 0.4, 1.0), (1.0, 0.5, 0.1, 1.0), (0.6, 0.1, 0.02, 0.0)),
         glow: 1.0, lit: 0.0, range_m: 120.0),
    ])),

    simulation: (physics: "physics.ron", sheet_liquid: "water"),

    entities: [
        (id: 1, name: "start", has: {
            "Transform": (pos: (116.0, 66.2, 116.0)),
            "Camera": (yaw_deg: 45.0, pitch_deg: -8.0, fov_y_deg: 60.0, start: true),
        }),
        (id: 2, name: "plinth", has: {
            "Transform": (pos: (128.0, 64.0, 128.0)),
            "Placed": (layer: "props", model: "plinth"),
        }),
        (id: 3, name: "boulder by the plinth", has: {
            "Transform": (pos: (131.0, 63.625, 126.0)),
            "Placed": (layer: "props", model: "boulder"),
        }),
        (id: 4, name: "spruce", has: {
            "Transform": (pos: (122.0, 63.0, 133.0)),
            "Placed": (layer: "props", model: "spruce"),
        }),
        // "Light" is not a registered kind until local lights exist: it is kept as text,
        // listed, and written back untouched. Until then the scene's light is the sun in `sky`.
        (id: 5, name: "lantern", has: {
            "Transform": (pos: (129.0, 65.4, 129.0)),
            "Light": (color: (1.0, 0.72, 0.38), intensity: 60.0, radius_m: 12.0),
            "Emitter": (effect: "embers"),
        }),
        (id: 6, name: "crate above the plinth", has: {
            "Transform": (pos: (129.0, 66.5, 129.2), rot: (0.0, 0.3826834, 0.0, 0.9238795)),
            "Body": (kind: "crate"),
        }),
        (id: 7, name: "spring", has: {
            "Transform": (pos: (136.0, 64.5, 124.0)),
            "Spring": (m3_s: 0.05),
        }),
        (id: 8, name: "from the gate", has: {
            "Transform": (pos: (110.0, 65.7, 128.0)),
            "View": (caption: "the yard from its gate", yaw_deg: 0.0, pitch_deg: -4.0, stay_s: 6.0, order: 1),
        }),
    ],
)
```

```ron
// ===== assets/scenes/yard/physics.ron =====
// The same file type as assets/physics.ron; what is not said is the default
// (60 steps a second, 4 sub-steps, gravity 9.81).
(
    materials: {
        "turf":  (density: 1400.0, friction: 0.65, restitution: 0.02),
        "earth": (density: 1500.0, friction: 0.70, restitution: 0.02),
        "stone": (density: 2650.0, friction: 0.75, restitution: 0.08),
        "wood":  (density: 620.0,  friction: 0.55, restitution: 0.12),
        "water": (phase: Liquid, density: 1000.0),
    },
    bodies: {
        "crate": (shape: Box(12, 12, 12), material: "wood"),
    },
)
```

What it proves, which the alpine scene cannot:
- **Another generator, another table.** A generator that is not alpine's and a material table with other names and ids, so nothing in the app may name `mat::WATER`.
- **All three ways to have a model.** Generated by engine code, stored, and stored with a palette mapping.
- **Placement by entity.** It goes through `PlacementList` (place.rs:85-122), which no scene uses today.
- **An authored edit layer.** It lies under the run-time one.
- **A scene with no far tree, no tour and no spawner.**
- **Every entity kind the first deliverable has.** Camera, placed model, emitter, body, spring and view are stored records. One kind the engine does not know yet survives a load and a save.

The Transform of a placed model is its corner, rounded to the voxel at open. All three here lie on whole voxels, and the plinth on whole blocks, so the plinth's blocks are shared. Rotation is carried and ignored until free placement lands.

## Types and calls

All of this is in the new crate `voxel-scene`. It depends on voxel-engine, voxel-sim, serde and ron, and both of the last two are already in the workspace through voxel-sim. voxel-engine gets no serde: the file types below mirror the engine's plain structs and convert to them. They must differ anyway, because a file names an effect where the engine holds an index (effects.rs:68-69, 285-286, 340-341). The conversion builds each engine struct field by field with no `..Default`, so a field added in the engine is a compile error here.

**What a file says** (`desc.rs`; `deny_unknown_fields` on every struct, `default` where a default is given)

```rust
pub struct SceneDesc {
    pub format: u32, pub name: String, pub id: u64, pub requires: Vec<String>,
    pub world: WorldDesc,
    pub materials: Said<Vec<MaterialDef>>,
    pub layers: Vec<LayerDesc>,                       // weakest first
    pub sky: SkyDesc,
    pub definitions: Said<Definitions>,               // particle kinds and effects, in order
    pub simulation: SimDesc,
    pub spawners: Vec<Call>,
    pub entities: Vec<EntityDesc>,
    pub extras: BTreeMap<String, Box<RawValue>>,      // not read by the engine, written back
}
/// The two ways, and where the data is when it is data.
pub enum Said<T> { Code(String), File(PathBuf), Here(T) }
/// Registered code and its parameters. `with` is kept as text and parsed by the code named.
pub struct Call { pub code: String, pub with: Box<RawValue> /* default "()" */ }
pub struct WorldDesc { pub seed: u64, pub depth: u32, pub far: Option<FarDesc>,
                       pub block: i64 /* 16 */, pub place_seed: u64 }
pub struct FarDesc { pub voxel_m: f64, pub depth: u32 }
pub enum LayerDesc {
    Generator { code: String, with: Box<RawValue> },          // any Arc<dyn VoxelSource>
    Placed { id: String, models: Vec<ModelRef>, by: PlacedBy },
    Edits { id: String, file: PathBuf },                      // step 5
}
pub enum ModelRef { Generated { code: String, with: Box<RawValue> },
                    File { path: PathBuf, palette: BTreeMap<String, String> } }   // step 7
pub enum PlacedBy { Rule { code: String, with: Box<RawValue> }, Entities }
pub struct EntityDesc { pub id: u64, pub name: String,
                        pub has: BTreeMap<String, Box<RawValue>> }  // kind name -> its RON
pub struct MaterialDef { pub id: u8, pub name: String, pub kind: Look /* Solid|Foliage|Hard|Clear */,
    pub albedo: [f32; 3], pub variation: f32, pub macro_variation: f32, pub sways: bool,
    pub absorb: [f32; 3], pub f0: Option<f32>, pub roughness: Option<f32>, pub emission: f32 }
pub struct SkyDesc { pub sun: SunDesc, pub haze: HazeDesc, pub exposure: f32, pub wind: Option<WindDesc> }
pub struct SimDesc { pub physics: PathBuf, pub settle: Settle, pub flow: bool, pub sheets: bool,
                     pub sheet_liquid: Option<String>, pub plugins: Vec<Call> }
pub struct Definitions { pub particle_kinds: Vec<ParticleKindDef>, pub effects: Vec<EffectDef> }
```

`ron::value::RawValue` is in the pinned ron 0.12.2 (src/value/raw.rs:21; `into_rust` :126, `from_rust` :131, `Deserialize for Box<RawValue>` :206). It is what makes an open set of kinds and parameters possible with no reflection, no `ron::Value` and no new dependency. It is also what lets a kind nobody registered be carried and written back.

**The registry** (`registry.rs`): names to plain function pointers, filled from main

```rust
pub struct TreeFrame { pub voxel_m: f64, pub offset_m: [f64; 2], pub far: bool }
/// What open has made so far: later code reaches earlier results by concrete type.
pub struct Build { pub seed: u64, pub flags: BTreeMap<String, String>,
                   pub materials: MaterialRegistry, pub start: Option<Start>, /* typed bag */ }
impl Build {
    pub fn put<T: Any + Send + Sync>(&mut self, v: T);
    pub fn get<T: Any>(&self) -> Option<&T>;          // e.g. get::<Arc<AlpineSource>>()
    pub fn material(&self, name: &str) -> Result<u8>;
}
pub type Field = Arc<dyn Fn(f64, f64) -> f64 + Send + Sync>;
impl Registry {
    pub fn with_builtin() -> Self;                    // "flat", "box", "scatter"; the engine's kinds
    pub fn generator(&mut self, name: &'static str,
        f: fn(&RawValue, &TreeFrame, &mut Build) -> Result<Arc<dyn VoxelSource + Send + Sync>>);
    pub fn models(&mut self, name: &'static str,
        f: fn(&RawValue, &Build) -> Result<Vec<(String, Arc<dyn Prefab>)>>);      // name, model
    pub fn rule(&mut self, name: &'static str,
        f: fn(&RawValue, &Build, models: &[String]) -> Result<Arc<dyn Placements>>);
    pub fn field(&mut self, name: &'static str, f: fn(&Build) -> Result<Field>);
    pub fn table(&mut self, name: &'static str, f: fn() -> MaterialRegistry);     // until step 6
    pub fn spawner(&mut self, name: &'static str,
        f: fn(&RawValue, &Build, &mut Spawned) -> Result<()>);
    pub fn services(&mut self, pack: &'static str, s: Services);  // ground, water level, legacy cache tag
    pub fn plugin(&mut self, name: &'static str, f: fn(&RawValue, &mut Sim) -> Result<()>);  // step 2
    pub fn component<T: Serialize + DeserializeOwned + Send + 'static>(
        &mut self, name: &'static str, class: Class);                                         // step 4
    pub fn version(&mut self, pack: &'static str, fingerprint: u64);                         // step 6
}
```

**The opened scene** (`open.rs`). `desc` is kept alive, so the scene can be applied again to a fresh renderer (the viewer makes one on every resize, viewer.rs:630-663) and saved.

```rust
pub struct Scene {
    pub desc: SceneDesc, pub root: PathBuf,           // every path in the file is relative to root
    pub materials: MaterialRegistry,
    pub voxels: Arc<Edited>,                          // top of the stack: the run-time edit layer
    pub authored: Arc<dyn VoxelSource + Send + Sync>, // the stack under it: what the cache is built from
    pub far: Option<FarTree>,                         // source, offset, depth, voxel_m
    pub env: Environment,
    pub physics: PhysicsDefs,                         // step 2: parsed once
    pub world: World,                                 // step 4: the authoring world
    /* derived, rebuilt when `version` moves: */ effects: Effects, views: Vec<View>, start: Start,
    version: u64, pending: Vec<VoxelChange>, build: Build,
}
pub struct Overrides { pub seed: Option<u64>, pub depth: Option<u32>, pub no_far: bool,
    pub no_placed: bool, pub without_layers: Vec<String>, pub sun: Option<(f32, f32)>,
    pub haze: Option<f32>, pub exposure: Option<f32>, pub anchor: Option<Vec3>,
    pub flags: BTreeMap<String, String> }
impl Scene {
    pub fn open(path: &Path, reg: &Registry, over: &Overrides) -> Result<Scene>;   // no GPU, no window
    pub fn trees(&self, near_prefabs: Option<Arc<PrefabTable>>) -> Vec<TreeDesc>;
    pub fn cache_tag(&self, kind: TreeKind, gen_angle: f64, anchor: Vec3) -> String;
    pub fn material(&self, name: &str) -> Option<u8>;
    pub fn ground(&self, x: f64, z: f64) -> f64;      // content's service, else a walk down the voxels
    pub fn water_level(&self, x: f64, z: f64) -> Option<f64>;
    pub fn content<T: Any>(&self) -> Option<&T>;      // the typed door for content-specific checks
    pub fn effects(&self) -> &Effects;  pub fn views(&self) -> &[View];  pub fn start(&self) -> Start;
    pub fn simulation(&self) -> Result<SimParts>;     // step 2: Sim, BodyLibrary, settled boxes, Breaker
    pub fn changed(&mut self, lo: [i64; 3], hi: [i64; 3], who: Who);   // step 3: Tool | Simulation
    // step 4: the entity model
    pub fn entities(&self) -> impl Iterator<Item = (Id, &str)> + '_;
    pub fn kinds_of(&self, id: Id) -> Vec<&'static str>;
    pub fn get<T: Send + 'static>(&self, id: Id) -> Option<Ref<'_, T>>;
    pub fn get_raw(&self, id: Id, kind: &str) -> Option<Box<RawValue>>;
    pub fn apply(&mut self, change: Change) -> Result<Change>;         // returns its inverse
    pub fn pick(&self, from: DVec3, dir: Vec3, reach_m: f32, what: PickMask) -> Option<Hit>;
    // step 5
    pub fn save(&self, path: &Path) -> Result<()>;    // canonical text; .tmp then rename
}
```

**The entity model** (`entity.rs`, `kinds.rs`), on the engine's own ECS (voxel-sim/src/ecs.rs)

```rust
pub struct Id(pub u64);                  // in files and across threads; an Entity (ecs.rs:29-33) never is
pub struct Name(pub String);
pub struct Ids(HashMap<u64, Entity>);    // resource: one in each world
pub struct Transform { pub pos: [f64; 3], pub rot: [f32; 4] /* xyzw, identity */, pub scale: f32 /* 1 */ }
pub enum Class { Authored, Session /* written only into a save game */, Derived /* never written */ }
pub struct Kind { pub name: &'static str, pub class: Class,
    from_raw: fn(&RawValue) -> Result<Box<dyn Any + Send>>,
    insert:   fn(&mut World, Entity, Box<dyn Any + Send>),
    to_raw:   fn(&World, Entity) -> Option<Box<RawValue>>,
    remove:   fn(&mut World, Entity) -> bool }
// Kinds the engine registers, each a plain serde struct, serialised as written in the files above:
//   Transform; Camera { yaw_deg, pitch_deg, fov_y_deg, start }; View { caption, yaw_deg, pitch_deg,
//   stay_s, walk_m_s, turn_deg_s, on_foot, order }; Cloud {..}; WindZone { radius_m, extra };
//   ParticleZone { kind: String, radius_m, below_m, above_m }; Emitter { effect: String, scale,
//   follow_m, ride_m }; Placed { layer: String, model: String }; Body { kind: String, velocity,
//   asleep }; Joint { kind, a: Id, b: Option<Id>, .. }; Soft { kind, .. }; Spring { m3_s };
//   GasSource { gas: String, m3_s, radius_m, heat }.  Run-time only: Generated { by, key }.
pub enum Change {
    Spawn(EntityDesc),                                        // inverse: Despawn(id)
    Despawn(Id),                                              // inverse: Spawn(what it was)
    Set { id: Id, kind: String, value: Option<Box<RawValue>> },   // None takes the component away
    Rename { id: Id, name: String },
    Sky(SkyDesc),
    Voxels(VoxelPatch),                                       // step 5: a captured box of the edit layer
}
```

The camera kind holds yaw and pitch in degrees, not a quaternion. The engine's camera has no roll (types.rs:132-138), and `180.0f32.to_radians()` is the same bits as today where a quaternion round trip is not.

**Additions to the ECS itself** (step 4, each with a unit test, all additive):
- `World::entities()`.
- `contains`, `len` and the kind's name on the erased storage trait (ecs.rs:121-125).
- `remove_resource`.
- The kind named in the panics of `get` and `get_mut` (ecs.rs:281-289).
- `Storage::insert` made crate-private: it takes a dead entity today (ecs.rs:82-94).

**The one frame** (step 3: `stage.rs` in the app, moved to `voxel-runtime` in step 6)

```rust
pub enum SimLink { None, Thread(SimHandle), ByHand(Sim) }
pub enum Tick { Clock, Steps(u32), Hold }
pub struct Stage { pub scene: Scene, pub streamer: Streamer, sim: SimLink, /* models, breaker, settled */ }
impl Stage {
    /// Everything of a frame that is not Vulkan recording.
    pub fn frame(&mut self, cam: &Camera, time_s: f64, tick: Tick, streaming: bool) -> Lists<'_>;
    /// The one way a change to voxels is announced.
    pub fn changed(&mut self, lo: [i64; 3], hi: [i64; 3], who: Who);
}
pub struct Lists<'a> { pub packets: Vec<Packet>, pub bodies: &'a [BodyInstance], pub gases: &'a [GasPuff],
    pub sheets: &'a [SheetTile], pub new_models: Vec<(usize, Arc<VoxelShape>)>,
    pub changed: &'a [([i64; 3], [i64; 3])], pub effects: &'a Effects, pub stats: PhysStats }
```

**A game's main, at the end**

```rust
let mut reg = Registry::with_builtin();
content_alpine::register(&mut reg);
let scene = Scene::open(Path::new("assets/scenes/alpine/scene.ron"), &reg, &Overrides::default())?;
voxel_runtime::run(scene, settings, my_game)
```

## Crates

**Today**: voxel-engine <- voxel-sim <- voxel-app (one binary, `voxel`). The alpine content is three modules of the engine (lib.rs:1-3).

**From step 1** (new files only):
- `crates/voxel-scene`, a library: `desc.rs`, `registry.rs`, `open.rs`, `builtin.rs`. Later steps add `entity.rs`, `kinds.rs`, `change.rs`, `save.rs`. It sits above engine and sim because a scene names both effects and bodies.
- `crates/voxel-app/src/alpine_content.rs`: `register(&mut Registry)`. This is the only place the app names alpine code.
- `assets/scenes/alpine/` and `assets/scenes/yard/`.

**Steps 2 to 5** add modules, not crates. `stage.rs` joins the app in step 3.

**Step 6, the moves** (pure moves; no behaviour changes with them):

| To | What moves there |
|---|---|
| `crates/content-alpine` | alpine.rs, alpine_place.rs, alpine_effects.rs (by then spawners) and noise.rs (only alpine.rs uses it) out of voxel-engine; alpine_content.rs out of the app; the alpine-only checks out of main.rs: `--probe`, lake_test's shore finder, sheet_truth's level-ground finder, tops_check |
| `crates/voxel-ecs` | ecs.rs and app.rs, which need std only (ecs.rs:22-24, app.rs:5). voxel-sim keeps `pub use voxel_ecs as ecs;` so every `voxel_sim::ecs::World` still compiles. `Id` and `Ids` go here |
| `voxel-sim::breaking` | `Breaker`, `DigJob`, `Change`, `stood_as`, `whole_of` out of scene_sim.rs (380-1173): the engine's break-the-world service, none of it alpine's |
| `crates/voxel-runtime`, a library | stage.rs, the window loop and pacing of viewer.rs, governor.rs, `SceneSim` (as the thread form of `SimLink`) |

What stays in voxel-app: the `voxel` binary with its flags, the headless tests and the test viewer's keys. It still sets mimalloc as the global allocator; the streamer's measurements depend on it (main.rs:7-11), and every later program on the runtime must set it too.

**After the moves, three places that named alpine no longer do:**
- The three unit tests in place.rs that call `crate::alpine::tree_prefabs()` (1958, 1992, 2053) get a ten-line test model instead. A unit test inside the engine cannot use a crate that depends on the engine.
- voxel-sim/src/tests.rs:361 gets a six-material test table.
- cache.rs keeps the engine's own four files in its fingerprint: place.rs, world.rs, material.rs, source.rs. The content crate hands over its own through `Registry::version`.

**Not split**: voxel-engine into a core and a render crate. voxel-sim already uses only its CPU side, and a split buys the scene work nothing.

**Direction, unchanged**: the engine knows nothing of sim, scene or entities. It keeps taking `Effects`, `Environment`, `Camera` and lists of `BodyInstance`. That is what protects the measured frame.

## Identity

**The rule**: a file holds names and ids; an index exists only after load, assigned in one place, in file order.

**Scenes.** A `name` (folder and cache folder) and a `u64` `id` minted once. A save game names both, plus the hash of the scene's world section it was made over.

**Entities.**
- An entity is a `u64` that is never reused. Tools mint it at random, so two people adding entities in two branches do not collide. A hand-written file may use any numbers that are unique in it.
- A spawner's entities get `fnv64("<code>/<key>")`, so the storm cloud is the same id every run and can be selected and referred to.
- In memory there is an `Id` component, and an `Ids` map from id to `Entity` in each world. An `Entity` (slot and generation, ecs.rs:29-33) never leaves the thread it was made on.
- One entity refers to another by `Id` (`Joint.a`, `Joint.b`), resolved at spawn. A reference may stay unresolved while its target is not there.

**Component kinds.** A short name chosen at registration (`"Emitter"`), never a Rust type path. Each has a class: Authored, Session or Derived. A kind nobody registered is kept as text with its entity and written back unchanged.

**Materials.**
- A name for good, and a byte id pinned per scene in its table.
- Every binary file that stores voxels (`.lve`, `.lvm`) carries its own table of the names it uses and is remapped at load. A name the scene lacks must be mapped (`palette`) or the load fails saying which.
- A generator compiled against id constants (alpine.rs:10-49) checks name and id at open and refuses a table that renumbers it.
- Lookup by name is `Scene::material`. The registry has only `name(id)` today (material.rs:202).

**Models.** A name within the scene: `"boulder/2"`, `"spruce/h07/v1"`, or a file's stem. The prefab index is layer order then order within the layer, as today (place.rs:943-946). A felled tree as a body stays `PREFAB_BASE + index` in memory (bodies.rs:69-72); a save writes the model's name.

**Layers.** A string `id` in the file (`"forest"`), where the engine has a process counter (place.rs:880-883).

**Rule-placed instances.** Addressed by (layer id, plot): the boulder scatter's (px, pz) (place.rs:1561) and the forest's (gx, gz) (alpine.rs:1064). They are never an entity. This is what a save's `removed` list and a later promote-to-entity will name.

**Effects, particle kinds, body kinds, soft kinds, gas kinds.** Names. The last three already are (data.rs:144, gas.rs:114-123). `on_hit`, `Emitter.effect` and `ParticleZone.kind` become names in files and indices at load.

**Registered code.** `"pack.thing"` (`"alpine.forest"`). A pack registers a version fingerprint, which goes into the cache key and into `requires`.

**Shapes in an edit layer.** Their order is kept. The liquid simulation holds an op's index (fluid.rs:79-81), so a writer that drops dead shapes writes a remap table beside them.

**Paths.** Relative to the scene's folder. The default scene and physics.ron keep a compiled-in copy for when the file is absent, as today (data.rs:17, 164-171).

## The voxel world: layers, edits, regions, saves

**The stack.** Weakest first, all of it behind `VoxelSource`, which stays the only door:
1. Generator: named code plus parameters.
2. Placed layers: models plus a rule, or models plus entities.
3. Authored edits: a `.lve` file.
4. Run-time edits: the save's.

`Scene::open` builds it as main() does today: `Composed::over_base(base, block, place_seed).with(models, placed)` per layer, then `Edited::new`. The top `Arc<Edited>` is what the streamer, the simulation, digs and picks read.

**Generator.** One `Generator` layer. The engine asks the registered function once per tree frame: near at 6.25 cm, far at `far.voxel_m` with the offset it works out. That replaces the second hand-made `AlpineSource` of main.rs:2464-2467. A generator may return a whole stack of its own, and step 1 uses exactly that. `boulders` and `Forest` are private in alpine_place.rs (lines 69, 150), a file the cache key hashes, so listing alpine's three layers separately waits for step 6.

**Placed layers.**
- `Rule`: registered `Placements`. The engine's own `scatter` is one of them, with its two closures named as fields.
- `Entities`: the `Placed` entities of that layer, gathered at open in id order into a `PlacementList`.

`PlacementList` as written scans everything and walks a randomly seeded HashMap (place.rs:87, 107-110). That is correct for a few non-overlapping models, and open warns when two placed boxes overlap. It has to be replaced before large or editable hand-placed scenes; that belongs to the free-placement work.

**Authored edits and run-time edits.** Two `Edited`, the same type, the run-time one on top. `Edited` already nests, and an empty one costs one atomic load per call (edit.rs:764, 947-950).
- The alpine scene has no authored layer, so its stack is exactly today's.
- The simulation's handle (`WorldVoxels.edits`) is the run-time layer. Water in the authored layer is therefore the world's own, not water that was poured (fluid.rs:186-193).
- Play/stop is emptying the run-time layer.

What two non-empty layers cost a build is not known. It is measured in step 5 before any scene relies on it.

**The hybrid case.** Procedural terrain, with specific hand-made places:
- A generator and rule layers for the whole world.
- One `Placed(by: Entities)` layer for the village's buildings, as stored models. The placement layer makes every coarser view of them.
- An `Edits` layer for sculpting and cuts.

Two things are deliberately not in this plan:
- Keeping a rule's trees out of an authored area: a mask over (layer, plot) and clearing volumes.
- Authored ground that counts as ground: `grounded` says an edit is not ground (edit.rs:923-934).

They need engine work in place.rs and edit.rs, not format work, and the format has the ids they will use.

**Large hand-built content.** It belongs in models, not in the edit layer. Single edited voxels are ignored by cells wider than 1 m (edit.rs:1007-1010), and a mixed 1 m block costs about 4.6 kB in memory.

**The `.lve` file** (step 5, written and read inside edit.rs, whose fields are private):
- A header: magic, version, voxel size, chunk edge, the material names used.
- The shapes in order, geometry as exact f64 bits. Membership is a float comparison (edit.rs:91-96).
- A directory of 16 m sub-blocks, then each sub-block deflated on its own: per block a 3-byte key, a flag byte, the 512-byte bitmap unless all changed, one material byte or one per changed voxel.

This is the compact form persistence.md modelled (a 2.2 m blast 66 kB in memory, about 4 kB so). The whole layer is loaded at open in the first version. Because the directory is already per sub-block, reading by region later is a change to the reader, not to the file.

**Huge worlds and regions.**
- The world's size costs the scene nothing: the generator is a name.
- Entities are all resident; there are tens to thousands of them. Nothing is cut into cells by an author. Ids are global and references soft, so bucketing by `Transform` at load can come later with no file change.
- A scene is one world frame. Positions are f64 metres or i64 voxels, never f32, with no frame id.

**The far tree.** Derived from the same generator, per scene (`far: Some(..)` or `None`). Placed layers and edits do not reach it. Its source is the bare generator (main.rs:2464-2467) and every rebuild names tree 0. So hand-made content ends at the hand-over, about 18 km at 1440p (the figure is content-boundary.md's, from shaders/trace.comp:209-213). The limit is stated; curing it is engine work for later. A small hand-built scene says `far: None`.

**The world cache.** Derived and deletable, never part of a scene or a save.
- It is built from `scene.authored`, never through the run-time layer. Today the background build after a quick start takes the edited source (main.rs:2412-2418), so a dig made meanwhile is cached as the pristine world. Step 5 fixes that by construction.
- Steps 1 to 5: the key is unchanged. The content pack supplies the tag, and alpine's is the two `format!` strings of main.rs:2364-2378 and 2468-2473, moved verbatim. A scene with no such service gets `"{name}|{kind}|{hash of its world section}|gen=..|pos=.."`.
- Step 6: one key for every scene, `fnv(engine fingerprint | each used pack's version | canonical text of world + materials + layers | hash of each authored .lve and model file | gen angle | anchor)`, in `.cache/<scene name>/`, two files kept per kind per scene.
- Between those points, no world-deciding number lives in a file unless it was already in the tag (seed, depth, variant). That is why materials stay `Code(..)` until step 6.

**A save game.** One more layer of the same types over a named scene, in `saves/<name>/`:

```ron
(format: 1, scene: (name: "alpine", id: 0x6c76616c70696e65, world: 0x<hash of its world section>),
 camera: (pos: (..), yaw_deg: .., pitch_deg: ..), time_s: .., step: ..,
 edits: "run.lve", removed: [],
 entities: [ /* same records: an authored id = that entity as play left it; a new id = made in play */ ],
 despawned: [ /* authored ids that are gone */ ])
```

- The first version (step 5) holds the run-time edit layer, the camera, and bodies of named kinds that are asleep.
- It is taken when nothing is afoot: digs waited for, no write-back running (`Edited::afoot`, edit.rs:801).
- Later, as physics resumes: `removed` rule instances in place of thousands of voxels for a felled tree, wet sheet tiles, soft points, the liquid's bookkeeping.
- Never saved: gas grids, live particles, contact memory, the physics chunk cache, anything of the renderer's.

**When the generator changes under saved work.** `requires` and the pack version are in the file. A mismatch is a warning that names both versions. There is no migration and no re-anchoring.

## What an editor does

Everything an editor does goes through two doors. `Scene::apply(Change)` returns the inverse change and does the announcing. `Scene::changed(lo, hi)` is for voxels. Nothing below needs a renderer change.

**List.**
- `scene.entities()` gives id and name; `kinds_of(id)` gives the components (step 4). The yard prints 8 rows, the alpine scene 17, generated ones marked.
- Layers come from `desc.layers`. A rule layer is one row; its million instances are not rows.
- Sun, air and wind are the scene's own properties (`desc.sky`).
- Definitions and materials are listed from their tables.

**Select and pick.** `scene.pick(ray, mask)` returns a `Hit`:
- A voxel: position, material, edited or not. This exists today as `Breaker::look` (scene_sim.rs:480-501), a CPU march that passes through foliage. The mask says what it may pass through.
- A placed entity: ray against the boxes of `Placed` entities, then the model's voxels.
- A rule instance: (layer, plot), through `instance_at`.
- A body: its `Id`, from the snapshot's poses and shapes. The snapshot carries the id from step 4.
- A non-visual entity: a sphere at its Transform.

Only the voxel pick is built in this plan. The ids every other pick returns exist from step 4.

**Move.** `apply(Set { id, kind: "Transform", value })`. What happens next depends on what else the entity has:
- Emitter, zone, wind zone, view: `version` moves and the derived `Effects` is rebuilt before the next frame.
- Cloud, or the sun: the same, plus a cloud re-bake between frames. That waits for the device (renderer.rs:962-986), so never inside a frame.
- Body: a job to the simulation by `Id`.
- Placed model: the list layer changes and both boxes are announced. Until the list layer can change under readers (free-placement work), this returns `Err(NeedsReopen)`. Stated, not hidden.

**Edit a field.** `get_raw(id, kind)` gives the component as RON text; `apply(Set ..)` takes text back. The registry's `from_raw` is the validation: unknown fields are errors. A generic inspector needs no more than that. Per-field hints (range, unit) can be an optional table per kind when the editor exists.

**Undo and redo.** `apply` returns the inverse `Change`, and the editor keeps two stacks. For voxels, step 5 adds `EditLayer::capture(lo, hi) -> VoxelPatch` and `apply_patch(patch) -> (lo, hi)`. A dig's side effects (bodies thrown, rubble settling) belong to play and are not undoable, so an editor's brush writes the authored layer directly and never goes through `Breaker::dig`.

**Save and load.** `Scene::save` writes `desc` with its entity list taken from the world (Authored kinds only, generated entities left to their spawner). It is canonical, so a diff is the change. Authored edits go to their `.lve`. `Scene::open` is the load, and step 5 tests that open, save, open gives an equal `desc`.

**Play and stop.**
- Play starts a session over the scene: a `Sim` from `scene.simulation()`, the simulated entities mirrored into it by `Id`, the run-time edit layer empty.
- Stop drops the session (the thread joins), calls `Edited::clear()` (new in step 5, returning the boxes it held), announces those boxes and restores the camera.
- No copy of the world is made, and the authoring world is not touched by play.
- In edit mode the simulation is absent, so nothing settles into the authored layer.

**Hot reload.** Read the file again and compare the two `SceneDesc`, section by section. Each difference has a cost class:
- Nothing: effect parameters, emitters, views, extras.
- A re-upload: a material's colour, the sky.
- Boxes rebuilt: a placement, an authored edit.
- The voxel world opened again under the living window: generator parameters, a model's voxels, a material's flags (they are baked into nodes: world.rs:364, 407, 421-424), the layer list.

The first three follow from `apply` and `changed`. The last needs the runtime to replace `GpuWorld` and `Streamer` under a living window, which is later work.

## Later features

Each one is a new kind, a new variant of something the file already has, or a new consumer of `Transform`. None needs a new format.

**Free placement, any position and angle.** The file already has it: `Transform.rot` on a `Placed` entity. The engine work, in order:
1. A list layer that can change under readers, with an index over x and z and id order. It replaces `PlacementList`.
2. The 24 axis orientations as extra shared copies of a model.
3. Arbitrary angles as a copy re-voxelised for its angle, with `ModelLod` made from that.

Until then a turned `Placed` loads with a warning.

**`.vox` and voxelised meshes.** `ModelRef::File` with a `palette`. A `.vox` palette index, or a mesh's material name, maps to a material name of the scene. The importer writes `.lvm`: dims, the material names used, bytes deflated. `VoxelModel` gets a constructor from bytes, in step 7, for the yard's two baked models. The 255-material limit is per scene and the importer says when a palette does not fit. A body kind made from a model is one more `ShapeDef` variant in physics.ron.

**MESH characters that are not voxels.** A `Mesh { asset: "characters/guard.glb" }` kind on an entity with a Transform, and a third kind of asset beside models and effects. It is drawn in the overlay pass where bodies and particles already are (viewer.rs:1224-1268). After step 3 that is one place to add a draw. Their poses are published as previous and current, as `BodyPose` is, so they are smooth at 250 fps.

**Local lights.** A `Light { color, intensity, radius_m }` kind. The yard file already carries one as text. The scene keeps a flat `Vec` of them, rebuilt on change, and the renderer takes a list as it does bodies. Emissive voxels need no format: `emission` is already in the material record, read by no shader today.

**UI.** Not scene data. It is one more record call in the overlay closure, nothing when empty, at window resolution. Gizmos draw from each entity's Transform; text get and set by kind name is the inspector's whole contract. The stage hands the UI the frame's input and the pick.

**Audio.** An `AudioSource { sound, gain, radius_m }` kind. The listener is the active camera. The mixer has its own thread and is handed a flat list when the scene's `version` moves.

**Characters.** A `Character` kind in the authoring world, mirrored into the simulation by `Id` as a kinematic body with a controller in `StepSet::Control`. That set is unused today (app.rs:11-15); step 4's gas source is its first user. Animation runs per frame on the main thread.

**Also waiting on the same ids:** a mask of removed rule instances, clearing volumes, a felled tree saved as a posed model, a height layer for sculpting at the square kilometre.

## Cost

I measured nothing. The costs below are read from the code, and every step's check includes the frame times.

**Per frame: nothing new that scales with the scene.**
- The renderer is handed the same values as today: `&Effects`, `Environment`, `Camera` and the body, gas and sheet lists. `Effects` is a value kept by the scene, rebuilt only when `Scene::apply` moves `version`. In a flight that is never; step 4 asserts zero rebuilds during the benchmark flight in debug builds.
- The entity world is not walked per frame by anything.
- Added by step 3: draining a list of changed boxes that is almost always empty. That is the drain the viewer already does (viewer.rs:991-1000), in one place where there were three.
- Removed along the way: one `std::env::var_os` per body per frame (scene_sim.rs:1283).
- A cloud or sun change re-bakes between frames, as `set_effects` must (renderer.rs:962-986).

**Per step.**
- The simulation's world and schedule are as they are.
- `BodyPose` grows by a `u64` tag. At the cap of 2,400 bodies that is 19 kB more in the snapshot cloned each step (runner.rs:115).
- A spring or gas-source entity is one small system over a handful of entities.
- A command from the scene is one closure over the existing channel (runner.rs:134-137), as now.

**At load.**
- Reading and parsing about 15 kB of RON for the alpine scene's three files. The physics.ron parse that happens twice today (scene_sim.rs:45, 461) happens once.
- Seventeen entities spawned; names resolved to indices through small maps.
- Everything heavy is unchanged: tree models "a few seconds" (alpine.rs:764), the world from the cache or 40 s of build (main.rs:2342-2350).
- Step 1 keeps today's three `AlpineSource` instances. Step 6 drops to two, each with a height-tile store the inventory puts at up to about 150 MB.

**Disk.**
- Scene text in kilobytes; a `.lve` per persistence.md's model (a house 16-300 kB).
- The cache keeps two files per kind per scene, for alpine about 0.93 GB the full pair today.
- One rebuild in the whole path, at step 6, when the fingerprinted files move. It leaves the old files for the keep-two rule to drop.

## Steps

### 1. 0. Land what is in flight; write down what must not move

No engine code.

Four branches are unmerged: fix/midair-freeze (5 commits ahead of main), smoke/own-layer (3), water/lake-in-motion (2), water/meets-physics (9). By the notes they rewrite about 630 lines of scene_sim.rs and add flags and Snapshot fields. Until they land, only new files are written: the voxel-scene crate can be built beside the app, unused.

One new script, tools/measure/scene_golden.sh, prints in one block the lines every later step diffs:
1. The 'loaded cached near world' and 'loaded cached far world' lines of a plain headless run.
2. LV_WORLD_HASH for --no-placed, --scene-forest, --no-forest, then the default, in that order: three hashes per tree. The cache keeps the two files written last (cache.rs:20), so the default must be written last or its 0.9 GB is evicted.
3. Two stills at the spawn: '--no-stream --no-effects --frames 96' and '--no-stream --frames 300'.
4. '--stream-test 300,0,0 --edit-test'.
5. 'tools/measure/lod_truth.sh forest --view-pos 30128,0,30788 --agl 80 --yaw 225 --pitch -38'.
6. '--blast-test 10', '--hang-test', '--lake-test 20 --dig 12', '--spring-test 20 --spring 3'.
7. 'LV_DUMP_TIMES=.. --path bench:40@300 --frames 3600 --out flight.png', and tools/measure/ab_time.sh on the binary.
8. cargo test --workspace.

Headless only. nvidia-smi is checked first, and the user's viewer is never killed.

**Check:** The script is run twice on the same binary (A against A).
- Every hash and count line is identical between the two runs.
- Each still is compared with 'voxel --diff a.png b.png 0'. If a still is not identical to itself, its largest difference becomes the tolerance used for that still in every later step.
- The flight's median and slowest hundredth from the two runs give the noise band every later timing is read against.

The block is committed beside the script as the golden text.

### 2. 1. The alpine scene from a file, through a registry

The whole file, assets/scenes/alpine/scene.ron, also compiled in as the fallback the way physics.ron is:

(format: 1, name: 'alpine',
 world: (seed: 1337, depth: 10, far: Some((voxel_m: 16.0, depth: 9))),
 materials: Code('alpine.materials'),
 layers: [Generator(code: 'alpine.world')],
 sky: (sun: (azimuth_deg: 125.0, elevation_deg: 34.0), exposure: 1.0),
 spawners: [(code: 'alpine.spawn'), (code: 'alpine.effects'), (code: 'alpine.tour')])

(double quotes in the real file). Every part is the name of today's code.

New:
- crates/voxel-scene: desc.rs, registry.rs, open.rs, and builtin.rs with a 'flat' generator and a 'box' model (about 120 lines).
- crates/voxel-app/src/alpine_content.rs, whose registered functions are today's lines moved verbatim:
  - 'alpine.materials' = alpine::materials().
  - 'alpine.world' = AlpineSource::new(seed) put in the typed bag for the app's questions, then compose_all / compose / the bare source by the same three flags (main.rs:2396-2402); asked for the far frame, AlpineSource::with_voxel_size(..).with_origin_offset(..) (2464-2467).
  - 'alpine.spawn' = the search of 2273-2292.
  - 'alpine.effects' and 'alpine.tour' = alpine_effects() and alpine_tour() on the start point.
  - The pack's cache tag = the two format! strings of 2364-2378 and 2468-2473.
  - Its ground service = height_m(x, z, 1.0).0.
- assets/scenes/yard/scene.ron in its first form, 25 lines: flat ground, its own materials, two box models placed by three entities, a start camera. It is the loader's second customer from the first day, and from now on the fixture that opens in well under a second.

Why one registered stack and not three layers: 'boulders' and 'Forest' are private in alpine_place.rs (lines 69, 150), and that file is one of the seven the cache key hashes (cache.rs:32-40). Opening it up is a rebuild of every cached world, kept for step 6.

Changed: the workspace member list, voxel-app/Cargo.toml, and main.rs.
- Deleted from main.rs: 29-30, 2249-2250, 2273-2292, 2294-2301, 2315-2318, 2364-2378, 2396-2407, 2464-2467, 2468-2473, 2600-2604. About 90 lines.
- In their place: 'let scene = Scene::open(..)' and the same local names (near_src, registry, pos, effects, tour, edits, world_src, far_src, env) bound from it, so nothing below them changes.
- The flags --seed, --depth, --no-far, --no-placed, --no-forest, --scene-forest, --sun-az, --sun-el, --haze, --exposure and --pos now fill Overrides. '--scene <name|path>' is new, default alpine.

Untouched: every file of voxel-engine and voxel-sim; viewer.rs; scene_sim.rs; governor.rs; the cache code (main.rs:346-423, 2409-2434, 2485-2511); every test function. The alpine-only tests keep their concrete source through scene.content::<Arc<AlpineSource>>().

**Check:** In this order:
1. 'git diff --stat' shows no path under crates/voxel-engine or crates/voxel-sim, so the cache fingerprint cannot have moved.
2. With the golden binary's cache in place, the new binary's first plain run logs 'loaded cached near world' and 'loaded cached far world'. The keys are byte for byte the old ones.
3. The twelve LV_WORLD_HASH numbers (four variants, default last) equal the golden text.
4. A unit test in the app opens the file and compares against direct calls: the material table's gpu_bytes(), the Debug text of Effects, the tour, and the start point bit for bit.
5. Both stills: --diff 0, or the tolerance step 0 found.
6. '--stream-test 300,0,0 --edit-test' and lod_truth.sh forest print the golden lines.
7. The four simulation tests print the golden counts.
8. The flight's last frame equals the golden one, and its times lie inside the noise band, old and new binary interleaved, two runs each.
9. '--scene yard --frames 96 --out yard.png' draws two boxes on flat ground, and '--scene yard --stream-test 20,0,0' passes. Its hashes and still become its own golden lines.

### 3. 2. The simulation built by the scene

Scene::simulation() returns { sim, library, settled, breaker } from ONE parse of the physics file, whose path the scene names. The parse is kept in Scene.physics.

It replaces the hand-written triple (build, settling, Breaker::new) at main.rs:560-566, 852-854, 1001-1003, 1270-1272, 2830-2842 and 2857, the pair at 1901-1902, and the same triple inside SceneSim::start (scene_sim.rs:1350-1352). Scene::simulation_core() replaces the lone build at 1669.

scene_sim.rs:
- 'build', 'settling' and 'Breaker::new' take &PhysicsDefs. Const DEFS (:41) and the second load (:461) are deleted.
- The rubble numbers (:363-364) and LV_NO_FLOW (:371) are read from desc.simulation; the env var still overrides.
- The bodies of Breaker, DigJob and Change are not touched.

main.rs:
- The wind for the gases (2605-2614) moves verbatim to Scene::gas_wind().
- The sky is still set only at the two sites that set it today (2695, 2831). The tests run without it, and their counts are the check.

Material constants become lookups by name: mat::WATER (main.rs:2113, 2740, 2846; viewer.rs:428, 1059), ROCK (viewer.rs:430; main.rs:1489), DIRT and BARK (main.rs:1000). The alpine ids are the same numbers.

New in the file: 'simulation: (physics: "../../physics.ron", settle: (after_s: 1.0, most: 8), flow: true, sheets: true, sheet_liquid: "water")'.

Not moved: what a dig throws and lets out (scene_sim.rs:99-135). These are the test viewer's rules, and they already skip names a scene lacks.

Untouched: voxel-sim, voxel-engine, the frame code, and everything of viewer.rs but the three material lookups.

**Check:** - '--blast-test 10', '--hang-test', '--spring-test 20 --spring 3' and '--lake-test 20 --dig 12' print the golden counts. They are stepped by hand, so they repeat.
- cargo test -p voxel-sim: all pass, unchanged.
- The headless dig picture '--view-pos 30005,1300,30803 --yaw 213 --pitch -40 --dig-at 29986,1280,30788 --dig 12 --no-effects --frames 700' equals the same command on the golden binary (--diff 0).
- 'grep -c "PhysicsDefs::load" crates/voxel-app/src' is 0.
- 'grep -n "mat::" crates/voxel-app/src' finds nothing.
- Run from another directory, the compiled-in physics still loads.
- '--scene yard --bodies 20 --frames 400' shows crates at rest on the yard; that is its new golden still.

### 4. 3. One frame for window and headless; one way a change to voxels is announced

New crates/voxel-app/src/stage.rs: Stage { scene, streamer, sim: SimLink (None | Thread | ByHand), body models, breaker, settled boxes }.

Stage::frame(cam, time_s, tick, streaming) does once what is written twice today:
- streamer camera, view and seen, and drain_some (viewer.rs:950-966; main.rs:3105-3117);
- step or snapshot, and the body, gas and sheet lists (viewer.rs:985-989; main.rs:3076-3103);
- settled boxes and landed digs (viewer.rs:991-1031; main.rs:3091-3094).

Stage::changed(lo, hi, who) is the only caller of Streamer::rebuild and note_changed_box, and it sends the simulation one job that makes the five calls of scene_sim.rs:265-279. It replaces the pairs at viewer.rs:434-437, 993-998, 1017-1019 and main.rs:1853-1854, 1893, 2116-2117, 2847-2848, 2890-2891, 2937-2938, 3092-3093. stream_test keeps its direct rebuilds (main.rs:1519-1610): it tests the streamer itself.

In voxel-engine, a new file overlays.rs groups the particle, body, gas and sheet renderers with one prepare(). The viewer's SwapCtx and HeadlessRenderer both hold one; it replaces viewer.rs:974-983 and 1041-1061, and the block written twice in headless.rs (232-245, 284-297). headless.rs is not one of the fingerprinted files, so the cache is untouched.

scene_sim.rs loses SceneSim::frame and world_changes (1368-1386, 1416-1418) to the stage, and the per-body environment lookup (:1283) to two booleans read once.

Not touched, by rule: the present and pacing sequence (viewer.rs:1285-1444), the governor, every shader, voxel-sim.

**Check:** - Pictures equal the golden ones (--diff 0 or the tolerance): both stills, the dig picture, the flight's last frame, yard.png.
- 'tools/measure/ab_time.sh <old binary> old' and '... <new binary> new', interleaved, two runs each: every steady line inside the noise band.
- '--path bench:40@300 --frames 3600' with LV_DUMP_TIMES through quiet_frames.py: median and slowest hundredth inside the band.
- Windowed, because this step is the one that touches the windowed frame: '--view --bench 20' on old and new binary, interleaved, two runs each, comparing the 'BENCH internal' lines. Only when the user says the window may open; it appears on their desktop.
- 'grep -n "rebuild(0\|note_changed_box" crates/voxel-app/src' finds stage.rs and stream_test only.
- '--stream-test 300,0,0 --edit-test' prints the golden lines.

### 5. 4. Entities: identity, names, the component registry

voxel-sim/src/ecs.rs gains, additively and each with a unit test: World::entities(); contains, len and the kind's name on the erased storage; remove_resource; the kind named in get/get_mut panics; Storage::insert made crate-private (it accepts a dead entity today, ecs.rs:82-94).

New in voxel-sim: Id(u64) and Ids. BodyPose gets 'tag: u64' (runner.rs:17-34), filled in the physics extract.

New in voxel-scene:
- entity.rs (Name, Transform), kinds.rs (the kinds listed under types, registered by name with from_raw / to_raw), change.rs (Change and Scene::apply, which returns the inverse).
- Scene gets its authoring World. The file's entities are spawned into it; before this step they were only read for Placed and Camera.
- Simulated kinds are mirrored when a simulation starts, through calls that exist: Body by BodyLibrary::body, Spring by Sheeted::spring. A GasSource is one new 20-line system in StepSet::Control, the first user of that set.

alpine_effects.rs (not a fingerprinted file) is split:
- Its 2 kinds and 23 effects go to assets/scenes/alpine/effects.ron, as written in this report.
- Its instances are made as entities by the spawner. Each spawner entity carries Generated { by, key } and the id fnv64('<code>/<key>').
- TourStop becomes the View kind (viewer.rs:54, 706, 714 change type).

Effects is now DERIVED: definitions in file order, instances in spawn order, rebuilt only when Scene.version moves.

viewer.rs: ViewerConfig loses prefabs, tour, effects, ground, materials, env, spawn, yaw, pitch and world to one handle on the stage.

New flag '--list' prints id, name and kinds of every entity.

Not in this step: any change to the renderer, emitter state keyed by id (needed the day an editor deletes an emitter live), moving a placed model.

**Check:** - A unit test asserts that the derived Effects of the alpine scene equals alpine_effects() of the golden commit as Debug text, order included. Emitter state on the GPU is keyed by position in the list (particles.rs:697-700), so order is part of the picture.
- Both stills and '--tour-stop 3' equal golden (--diff 0 or the tolerance).
- The flight: times inside the band, and a debug-build counter shows Effects rebuilt 0 times during it.
- The 3 ecs tests plus the new ones pass, and so do all voxel-sim tests.
- '--scene alpine --list' prints 17 rows with the same ids on two runs; '--scene yard --list' prints the rows of its file.
- For the yard, set a Transform, apply the returned inverse, and the entity's get_raw text is identical to before.

### 6. 5. Save and load

(a) Entities. Scene::save writes the description with the entity list taken from the world: Authored kinds only, sorted by id, defaults left out, to a .tmp then renamed. '--bake' also writes spawner-made entities as stored records and drops their spawner lines.

(b) The edit layer. First settle the fault content-boundary.md found by reading: for cells wider than 1 m, Edited ignores single voxels (edit.rs:1007-1010) while kept_empty passes the question to the inner source (905-909), so an edit alone in an empty 16 m cube can be dropped for good once seen from afar. Test it with voxels put 40 m over the ground, the camera sent 6 km off and back, and fix if it shows. Then, inside edit.rs (not a fingerprinted file):
- EditLayer::write / read in the .lve form: material names, shapes in order with exact f64 bits, a directory of 16 m sub-blocks each deflated on its own.
- capture(lo, hi) -> VoxelPatch and apply_patch, for undo.
- Edited::clear(), returning the boxes it held, for stop.

LayerDesc::Edits is read: a second Edited under the run-time one. A scene that has one gets '|edits=<hash>' on its cache tag; alpine has none, so its key stays.

The cache is now built from scene.authored, both at start and in the background (main.rs:2412-2418), never through the run-time layer.

(c) A save game, the least one: saves/<name>/save.ron (scene name, id and world hash; camera; clocks; bodies of named kinds that are asleep) and run.lve. It is taken when digs have been waited for and Edited::afoot is empty. '--save <name>' and '--load <name>' on the binary.

Not in this step: water tiles, soft bodies, bodies in flight, regions.

**Check:** - The yard opened, saved and opened again has an equal SceneDesc, and a second save is byte-identical to the first.
- 'voxel --scene alpine --bake' into a scratch folder: the baked scene's stills, and the Debug text of its Effects, equal the spawned scene's (--diff 0). This is the round trip of the alpine scene through data, and the numbers it prints are the ones question 1 is about.
- For the yard after the --edit-test changes, write the layer, read it in a new process, and LV_WORLD_HASH of a fresh build equals that of the process that made the edits.
- '--stream-test 20,0,0 --edit-test' passes, as does the new far-edit test.
- LV_WORLD_HASH of the alpine default, built from scene.authored, equals golden. That shows the empty edit layer was adding nothing.
- Dig 12 m, step until every body is asleep, save, load in a new process: the still equals the still of the run that never saved (--diff 0). The comparison is at rest because physics after a load is not step for step the same; storage order differs.
- Build time of the yard with and without its authored layer is noted: the first measure of what two layers cost.

### 7. 6. The crate moves, and the one cache rebuild

Three commits, each with its own check.

(a) The moves named under 'crates':
- alpine.rs, alpine_place.rs, alpine_effects.rs, noise.rs and alpine_content.rs to crates/content-alpine, with the alpine-only checks.
- ecs.rs and app.rs to crates/voxel-ecs, re-exported.
- Breaker, DigJob and Change to voxel-sim::breaking.
- stage.rs, the window loop and governor.rs to crates/voxel-runtime.
- cache.rs keeps the engine's four files and takes the content's fingerprint as an argument.
- place.rs's three tests and voxel-sim's one get built-in test content.
- The log lines the measurement scripts cut ('frame(s)', 'path ends at', 'at rest where', 'flight:', 'BENCH internal', 'rays:') keep the target 'voxel': the scripts' sed patterns expect the prefix to end in 'voxel]' or 'stream]' (long_flight.sh:10-15).

(b) The key from the scene, and the world-deciding parts out of code. These go together because data that decides the world must be in the key the day it leaves a fingerprinted file.
- Key = fnv(engine fingerprint | pack versions used | canonical text of world, materials and layers | hashes of authored files | gen angle | anchor), in .cache/<scene>/.
- materials: File('materials.ron').
- alpine_place.rs opened up, so the file lists three layers.
- The boulder scatter's numbers as the 'scatter' rule's parameters, with two named fields.
- water_level_m as a generator parameter.
- The weather spawner's numbers as its parameters.
- Scatter's per-thread memo keyed by a fresh id in place of the seed alone (place.rs:1553-1571).

This is the state of the three alpine files written out in this report.

(c) main.rs: 'use voxel_engine::alpine' is gone. The app names alpine in content_alpine::register(&mut reg) and in the default scene's name.

**Check:** - After (a): the twelve LV_WORLD_HASH numbers equal golden. This is the proof that moving the files changed no voxel. The first run rebuilds once and the next logs 'loaded cached'. cargo test --workspace passes.
- After (b): the twelve numbers equal golden again, with materials, layers and scatter now read from the file. The unit test of step 1 still holds for gpu_bytes(). Changing one albedo in materials.ron and starting again logs 'generating near world' and not 'loaded cached'; put it back.
- After (c): every picture of the golden block equals golden; times inside the band.
- Each script in tools/measure that cuts log text is run once (ab_time.sh, long_flight.sh, lod_truth.sh, ray_stats.sh) and prints its numbers.
- 'grep -rn alpine crates/voxel-engine/src crates/voxel-sim/src crates/voxel-ecs crates/voxel-scene/src crates/voxel-runtime/src' finds nothing but comments.
- The user is told that the old .cache files are stale and theirs to delete.

### 8. 7. The second scene, whole

The yard grows to the file written out in this report.

- VoxelModel::from_bytes, and the .lvm file (dims, material names, bytes deflated).
- A small tool flag, '--bake-model <registered model> <path>', writes models/boulder.lvm and models/spruce.lvm from the alpine generators.
- ModelRef::File with its palette is read.
- The yard gets its stored models, an authored wall (built.lve, written by step 5's test), an emitter with an effect defined in the file, a body, a spring, a view, and a Light component the engine does not know yet.
- The engine's and the simulation's unit tests that still wanted content use the yard's pieces (flat, box).

Nothing in this step adds a concept. It is the acceptance of the six before it: one binary, one loader, two scenes that share no code but the engine's.

**Check:** - '--scene yard --list' prints the 8 entities of its file.
- Open, save, open is equal, with the Light component's text unchanged.
- 'yard --frames 300 --out yard.png' shows the three models, the wall, embers at the lantern, the crate at rest on the plinth and water spreading from the spring; it becomes the yard's golden still.
- '--scene yard --stream-test 20,0,0 --edit-test' passes; '--scene yard --blast-test 2' runs.
- With the yard as the scene, every flag of the binary either works or fails with a sentence naming what the scene lacks: '--lake-test', '--probe' and '--sheet-truth' say they are the alpine pack's.
- The whole golden block of the alpine scene is run once more and equals golden.

## Not doing

- No reflection system, no derive macro of our own, no foreign ECS, no ron::Value. serde on the scene's own structs, RawValue, and a table of named kinds give save, load and text get/set.
- No serde in voxel-engine. The file types live in voxel-scene and convert, so the renderer's crate and its fingerprinted files are not touched for the format's sake.
- No expressions, anchors or 'stand on the ground' rules in the file. A stored position is absolute; a position that follows the terrain is a spawner's. Snapping is an editor action that writes a number.
- No prefab-instance overrides, nesting or variants. An entity has a source and whole components, and the file shape (a map from kind to value) can take field patches later.
- No entity per tree, water column, gas cell, voxel or particle. The rule, the sheet resource, the puff and the emitter are the things with identity.
- The sun, the air and the wind are not entities. There is one of each (shader tables hold one wind and two clouds), so they are a block; an editor shows them as the scene's own properties.
- The two worlds are not merged or shared across threads. The simulation keeps its world on its thread behind jobs and snapshots (runner.rs:1-8); the authoring world is the main thread's.
- Viewer keys, dig rules, body caps, trace share, governor floor, resolution, quick start and cache policy do not go into the scene. They are the running program's.
- The built tree and the .lvw cache are not the scene or the save and are not extended toward either.
- Nothing derived is saved: ModelLod, the edit layer's index, shape mass and shell, cloud volumes, gas grids, live particles, contact memory.
- No region paging, entity cells, one-file-per-entity or multi-frame worlds in this plan. The .lve directory and global ids leave room.
- No rotation in the tree, mutable placement list, rule masks or clearing volumes in this plan. The format carries the Transform and the ids they will use.
- No change to the present and pacing code, the streamer's interface or any shader, at any step.
- No change to the seven fingerprinted engine files (alpine.rs, alpine_place.rs, place.rs, noise.rs, world.rs, material.rs, source.rs) before step 6, so the cache is rebuilt once in the whole path.
- The headless tests do not become separate binaries or cargo tests. Flag names and log texts are what the measurement scripts and the working habits use.
- No dynamic plugin loading. A content crate registers by name from main.
- No new LV_ switch and no path relative to the working directory in new code.

## Risks

- I ran nothing. Three things the alpine file leans on are unverified: the start's x and z are inferred from the search grid and the scripts, the cache and world sizes are the notes' figures, and whether a still is identical run to run is only found by step 0's A-against-A.
- Float text may not round to today's bits. A short decimal parsed by ron as f64 and narrowed to f32 should equal the Rust literal (the gap to any f32 midpoint is far above f64 error), but the guard is the test, not the argument: gpu_bytes() of the file's table against alpine::materials() before the file replaces the code (steps 1 and 6).
- List order is part of the picture. Emitter state on the GPU is keyed by position in the list (particles.rs:697-700), and an effect's index is its place in the table. Derived lists must keep file and spawn order; step 4 tests Debug-equality with order. Deleting an emitter live will shift state until that state is keyed by id.
- Step 3 touches the measured frame path on both sides. A regression in the slowest hundredth would not show in a still. Hence the interleaved A/B with two or more runs, the windowed benchmark with the user's leave, and the pacing code left alone.
- The four unmerged branches rewrite scene_sim.rs and add to main.rs, viewer.rs and runner.rs. Steps 2 to 4 before they land would mean conflicts in the files this plan edits most. Step 1's edit to main.rs is confined to the set-up block, but should still follow them.
- The edit layer's coarse-cell fault (found by reading in content-boundary.md, not run) bites the first time stored edits are loaded far from the camera. Step 5 tests it before anything relies on stored edits.
- TODO.md records that the streamer's round trip (LV_TEST_ROUND_TRIP) differs from a fresh build for an unknown reason. A load test that moves the camera cannot be told from that fault, so step 5's checks compare fresh builds and stills at rest.
- One scene per process until step 6. Scatter's per-thread memo is keyed by seed alone (place.rs:1553-1571), the tree models are a process-wide OnceLock (alpine.rs:764-787), and the build's stop flag is a static. A test binary that opens alpine and yard in one process, or an editor holding edit and play at once, would get stale answers before those are keyed by instance.
- What two non-empty edit layers cost a build and the streamer is unknown: a second lock and lookup per sampled block. It is measured on the yard in step 5; if dear, the authored layer is merged into one layer with a flag per chunk.
- RawValue fragments are parsed with default options and report positions inside the fragment. Every such error must be wrapped with the entity id and kind, or the file is hard to mend by hand. No RON extension may be used in scene files, because a fragment would not inherit it.
- Strict parsing (deny_unknown_fields) with a format number means an older build cannot read a newer file. From the first field added after step 1, a format 2 reader must also read format 1; only the newest is written.
- The cache check in step 1 needs a cache made by the golden binary from the same engine sources. If a branch lands between the baseline and step 1 and touches a fingerprinted file, the 'loaded cached' line proves nothing; redo the baseline first.
- Hand-placed content is invisible past the near tree's hand-over (about 18 km), and a large hand-built thing kept as edits vanishes in cells wider than 1 m. The format cannot cure either. The yard avoids both by size; a real village needs models, not edits.
- Physics after a load is not step for step what it was, because storage order differs. Anyone who later wants 'save, load, continue identically' will find the first save game does not give it.
- The format invites more than the path needs: overrides, anchors, nested templates, a rule language. The not-doing list is the guard. The test for any addition is which step's check it makes possible.

## Questions for the user

- Should the alpine scene's storm, emitters, tour and start camera become stored objects at fixed coordinates, or stay generated from the terrain? Stored, each can be dragged in an editor like any object, but they are right for seed 1337 only, and `--pos` stops moving the storm with it. Generated, `--seed` still gives a sensible scene, but moving one means detaching it first. I recommend baking them at step 5, once the baked file is shown to draw the same picture: every measurement script already assumes seed 1337's coordinates, and no script passes `--seed`. The spawner code stays in the content crate as the tool that made them.
- Step 6 rebuilds every cached world once (about 40 s for the near tree, plus the far) and leaves the old files in .cache, which are yours to delete. After it, caches live per scene. How many should be kept? I recommend two per tree kind per scene, as now: about 0.9 GB for the alpine pair, a few MB for a small scene, with the sizes printed at start. The alternative is one size budget across all scenes.
- How much of a running world must the first 'save' hold? I recommend: the authored scene; plus, as step 5's last part, a save game with digs and settled rubble (the run-time edit layer), the camera, and bodies at rest. Water that has moved, soft things and bodies in flight would wait until physics work resumes, since each needs state the simulation cannot hand out yet. A drained lake would come back full after a load until then.
- Is one scene one world: a 65 km near cube with its far tree around it? I recommend yes. A space game is then a scene per planet with the game's own universe above them, and positions in files carry no frame id. Saying no means every position and id in the format gets a frame now.
- Are you content that an editor rewrites scene.ron whole (sorted, defaults dropped, comments lost) while materials.ron, effects.ron and physics.ron stay hand-written files no tool rewrites? I recommend yes; it is the split Godot arrived at. The alternative, tools that preserve comments everywhere, means writing our own RON writer.