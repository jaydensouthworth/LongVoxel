# Design A: the scene as a stack of layers

**Strata: the scene is a stack of sparse layers**

## Thesis

1. A scene IS a stack of layer files, weakest first. A layer says only what it adds, what it overrides (same key: the whole record; for an entity, the whole component) and what it masks. Nothing else composes: no inheritance, no variant sets, no expressions.
2. Composing the stack gives one flat description, the stage: a world frame, a material table, named assets, an ordered voxel stack, simulation settings, entity records. Everything that runs (the VoxelSource stack, indices, the entity worlds, the renderer's lists, the cache key) is derived from the stage and can be derived again at any time.
3. The voxel world is the stage's voxel stack: one named generator with parameters at the bottom (code the game registers), then placement layers (a registered rule, or a list of placed entities), then edit layers (shapes as text, changed voxels as binary packs by 1,024 m region), and always one session edit layer on top. It maps one to one onto what the engine has: generator -> Composed -> Edited -> Edited.
4. An entity IS a record in a layer: a 64-bit id that is never reused, a name, tags, and components by registered name, each kept as its own RON text until a registered kind reads it. The millions of things a rule places are not records; each is addressable as (layer, corner voxel), so a stronger layer can remove one.
5. The one idea: only what differs from the layer below is ever written. A procedural world writes a generator's name and numbers. A hand-built area writes models, placements, shapes and changed voxels over it. A variant or a mod writes overrides and masks. A save game is the session layer written out. Play and stop are pushing and dropping that layer; undo is the inverse of a change to a layer.
6. Text for what a person decides (RON, sorted, diffable); binary for bulk (voxels by region, models, water tiles); derived trees (.lvw) never in a scene, keyed by a hash of the procedural part of the stage only, so saving a scene or a game never rebuilds the world.
7. The frame never sees any of it. The renderer keeps taking the same Effects, Environment, Camera and body lists; they are rebuilt when a change is applied, not walked each frame.

## The alpine scene in this format

Five text files in assets/scenes/alpine/, no binary (the scene has no authored edits and its 185 models are made by registered code in a few seconds). Spawn 30128, 30788 is what main.rs:2273-2292 finds for seed 1337 at depth 10 (logged 'auto spawn: 30128,1354,30788' in 459 run logs in the scratchpad); every x and z below follows from it and the constants in alpine_effects.rs. Heights I cannot know without running are written with `on:` (metres over the ground, or over ground-or-water); step 3 of the plan replaces each with the height today's code finds, so the picture is the same to the pixel. Comments are mine; the two machine-written files lose theirs on rewrite.

// ======================================================================
// alpine.scene.ron     text, machine-written (canonical). The root layer.
// ======================================================================
#![enable(implicit_some)]
(
    format: 1,
    name: "alpine",
    role: Scene,
    // content that must be registered by name before this opens
    needs: ["alpine"],
    // weaker layers, weakest first; this file is stronger than all of them
    layers: ["materials.defs.ron", "kinds.defs.ron", "effects.defs.ron", "setting.layer.ron"],

    // 4^10 voxels of 6.25 cm = 65,536 m a side, corner at the origin; around it
    // the same content at 16 m, 4^9 units = 4,194,304 m, the near world in its middle
    world: (
        voxel_m: 0.0625,
        block: 16,            // instance block, voxels (1 m)
        place_seed: 20902,    // 0x51A6
        near: (depth: 10),
        far: (voxel_m: 16.0, depth: 9),
    ),

    models: {
        // five: alpine:boulder/0 .. /4
        "alpine:boulder": Made(by: "alpine:boulders", with: (count: 5)),
        // 180: alpine:tree/<spruce|larch|arolla>/<00..14>/<a..d>, in that order; not seeded
        "alpine:tree": Made(by: "alpine:trees", with: (heights: 15, shapes: 4)),
    },

    // The voxel world, weakest first. Prefab numbers follow this order
    // (boulders 0-4, trees 5-184, as today). The session edit layer is not
    // written: every opened scene has one on top.
    voxels: [
        (name: "ground", is: Generator(kind: "alpine:ground", with: (seed: 1337, water_level_m: 1152.0))),
        (name: "boulders", is: Placed(
            models: ["alpine:boulder"],
            by: Rule(kind: "alpine:boulders", with: (
                seed: 45085,      // 0xB01D
                plot: 6, sunk: 6, whole_blocks: false,
                // chance in a plot = (base + high * h * h) * (1 - forest)^2,
                // h = clamp((ground - from_m) / over_m, 0, 1); none within dry_m of the water
                base: 0.03, high: 0.22, from_m: 1250.0, over_m: 700.0, dry_m: 0.5,
            )),
        )),
        (name: "forest", is: Placed(
            models: ["alpine:tree"],
            by: Rule(kind: "alpine:forest", with: (list_most: 256)),
        )),
    ],

    sim: (
        tick_hz: 60.0, substeps: 4, gravity: (0.0, -9.81, 0.0),
        plugins: ["physics", "soft", "gas", "rubble", "flow", "sheets"],   // added in this order
        liquids: (steps_hz: 30.0, most_a_step: 4096, most_made: 2097152),
        gas_steps_hz: 30.0,
        rubble: (after_s: 1.0, most_a_step: 8),
    ),

    // names the engine needs from a scene
    roles: { "sheet-liquid": "water" },

    // not the engine's: kept as written and handed to whoever asks for the key
    extra: {
        "viewer": (
            build: "rock", pour: "water",
            dig: (flash: "blast flash", fire: "blast fire", bits: "rubble ", lumps: "debris ", smoke: "smoke", dust: "dust"),
        ),
    },
)

// ======================================================================
// materials.defs.ron   text, kept by hand; no tool rewrites it
// ======================================================================
#![enable(implicit_some)]
(
    format: 1, name: "alpine/materials", role: Defs,
    // id: the byte in a voxel. Pinned: "alpine:ground" is compiled against these and says so when it registers.
    // look: Solid | Foliage | Hard | Clear as material.rs:66-138 (vary: per-voxel jitter, drift: metre-scale tint).
    // matter: Solid(density kg/m3, friction, restitution) | Liquid(density) | Nothing.
    //   Left out: Liquid(1000) if clear, Nothing if it sways, else Solid(1500, 0.6, 0.05).
    materials: {
        "grass":              (id: 1,  look: Foliage(albedo: (0.105, 0.175, 0.045), vary: 0.30, drift: 0.35), matter: Solid(density: 1400.0, friction: 0.65, restitution: 0.02)),
        "dirt":               (id: 2,  look: Solid(albedo: (0.160, 0.110, 0.070), vary: 0.22, drift: 0.20), matter: Solid(density: 1500.0, friction: 0.70, restitution: 0.02)),
        "stone":              (id: 3,  look: Solid(albedo: (0.220, 0.220, 0.230), vary: 0.16, drift: 0.20), matter: Solid(density: 2650.0, friction: 0.75, restitution: 0.08)),
        "snow":               (id: 4,  look: Solid(albedo: (0.860, 0.890, 0.940), vary: 0.03, drift: 0.05), matter: Solid(density: 400.0, friction: 0.25, restitution: 0.0)),
        "sand":               (id: 5,  look: Solid(albedo: (0.450, 0.400, 0.280), vary: 0.12, drift: 0.15), matter: Solid(density: 1600.0, friction: 0.60, restitution: 0.01)),
        "water":              (id: 6,  look: Clear(scatter: (0.026, 0.117, 0.124), absorb: (1.05, 0.21, 0.15), f0: 0.02), matter: Liquid(density: 1000.0)),
        "rock":               (id: 7,  look: Solid(albedo: (0.265, 0.250, 0.235), vary: 0.22, drift: 0.30), matter: Solid(density: 2700.0, friction: 0.80, restitution: 0.08)),
        "meadow":             (id: 8,  look: Foliage(albedo: (0.150, 0.200, 0.060), vary: 0.28, drift: 0.40), matter: Solid(density: 1400.0, friction: 0.65, restitution: 0.02)),
        "scree":              (id: 9,  look: Solid(albedo: (0.330, 0.310, 0.290), vary: 0.28, drift: 0.25), matter: Solid(density: 1900.0, friction: 0.85, restitution: 0.03)),
        "bark":               (id: 10, look: Hard(albedo: (0.130, 0.090, 0.060), vary: 0.35, drift: 0.10), matter: Solid(density: 620.0, friction: 0.55, restitution: 0.12)),
        "spruce":             (id: 11, look: Foliage(albedo: (0.034, 0.082, 0.034), vary: 0.40, drift: 0.25), matter: Nothing),
        "spruce-inner":       (id: 12, look: Foliage(albedo: (0.020, 0.050, 0.024), vary: 0.40, drift: 0.25), matter: Nothing),
        "spruce-tip":         (id: 13, look: Foliage(albedo: (0.066, 0.140, 0.044), vary: 0.35, drift: 0.25), matter: Nothing),
        "larch":              (id: 14, look: Foliage(albedo: (0.095, 0.160, 0.038), vary: 0.35, drift: 0.25), matter: Nothing),
        "larch-tip":          (id: 15, look: Foliage(albedo: (0.170, 0.240, 0.050), vary: 0.30, drift: 0.25), matter: Nothing),
        "needle-litter":      (id: 16, look: Solid(albedo: (0.185, 0.120, 0.062), vary: 0.30, drift: 0.25), matter: Solid(density: 900.0, friction: 0.60, restitution: 0.01)),
        "moss":               (id: 17, look: Foliage(albedo: (0.085, 0.150, 0.036), vary: 0.30, drift: 0.20), matter: Solid(density: 1200.0, friction: 0.60, restitution: 0.01)),
        "flower-yellow":      (id: 18, look: Foliage(albedo: (0.780, 0.560, 0.050), vary: 0.10, drift: 0.0), sways: true),
        "flower-white":       (id: 19, look: Foliage(albedo: (0.850, 0.850, 0.800), vary: 0.08, drift: 0.0), sways: true),
        "flower-violet":      (id: 20, look: Foliage(albedo: (0.340, 0.150, 0.560), vary: 0.12, drift: 0.0), sways: true),
        "grass-dry":          (id: 21, look: Foliage(albedo: (0.290, 0.260, 0.105), vary: 0.25, drift: 0.20), matter: Solid(density: 1400.0, friction: 0.65, restitution: 0.02)),
        "arolla":             (id: 22, look: Foliage(albedo: (0.028, 0.076, 0.048), vary: 0.40, drift: 0.25), matter: Nothing),
        "arolla-tip":         (id: 23, look: Foliage(albedo: (0.055, 0.125, 0.070), vary: 0.35, drift: 0.25), matter: Nothing),
        "lakebed":            (id: 24, look: Solid(albedo: (0.210, 0.200, 0.165), vary: 0.25, drift: 0.25), matter: Solid(density: 1700.0, friction: 0.55, restitution: 0.01)),
        "grass-blade":        (id: 25, look: Foliage(albedo: (0.105, 0.175, 0.045), vary: 0.30, drift: 0.35), sways: true),
        "straw-blade":        (id: 26, look: Foliage(albedo: (0.290, 0.260, 0.105), vary: 0.25, drift: 0.20), sways: true),
        // turf with what grows on it as one colour: what a cell coarser than a voxel is given
        "grass-sward":        (id: 27, look: Foliage(albedo: (0.1189, 0.1814, 0.0495), vary: 0.30, drift: 0.35), matter: Solid(density: 1400.0, friction: 0.65, restitution: 0.02)),
        "grass-sward-bloom":  (id: 28, look: Foliage(albedo: (0.1285, 0.1873, 0.0521), vary: 0.30, drift: 0.35), matter: Solid(density: 1400.0, friction: 0.65, restitution: 0.02)),
        "meadow-sward":       (id: 29, look: Foliage(albedo: (0.1301, 0.1876, 0.0533), vary: 0.28, drift: 0.40), matter: Solid(density: 1400.0, friction: 0.65, restitution: 0.02)),
        "meadow-sward-bloom": (id: 30, look: Foliage(albedo: (0.1397, 0.1936, 0.0556), vary: 0.28, drift: 0.40), matter: Solid(density: 1400.0, friction: 0.65, restitution: 0.02)),
        "forest-floor-sward": (id: 31, look: Foliage(albedo: (0.1445, 0.1747, 0.0553), vary: 0.30, drift: 0.30), matter: Solid(density: 1300.0, friction: 0.65, restitution: 0.02)),
    },
)

// ======================================================================
// kinds.defs.ron       text, kept by hand (what assets/physics.ron holds today, less its materials and step rate)
// ======================================================================
#![enable(implicit_some)]
(
    format: 1, name: "alpine/kinds", role: Defs,
    // shapes in voxels: Box(x, y, z), Ball(radius); numbered for the renderer in name order, as now
    bodies: {
        "crate":   (shape: Box(12, 12, 12), material: "bark"),
        "plank":   (shape: Box(40, 3, 8),   material: "bark"),
        "log":     (shape: Box(8, 8, 36),   material: "bark"),
        "boulder": (shape: Ball(7.5),       material: "rock"),
        "stone":   (shape: Ball(3.5),       material: "stone"),
        "slab":    (shape: Box(24, 5, 16),  material: "stone"),
        "tile":    (shape: Box(4, 1, 4),    material: "snow"),
        "block":   (shape: Box(4, 4, 4),    material: "moss"),
    },
    soft: {
        "cloth": (piece: "tile",  mass: 0.4, stretch: 0.000001, shear: 0.00002, bend: 0.002, damping: 0.4, friction: 0.6),
        "jelly": (piece: "block", mass: 2.0, stretch: 0.00002,  shear: 0.00004, bend: 0.0,   damping: 0.6, friction: 0.7),
    },
    gases: {
        "smoke": (rise: 4.5, settle: -0.4, spread: 0.35, press: 1.6, swirl: 0.9, drift: 1.0, fade: 0.07, cool: 0.35, colour: (0.17, 0.16, 0.15), thick: 1.2),
        "dust":  (rise: 2.2, settle: 0.5,  spread: 0.5,  press: 1.2, swirl: 0.6, drift: 1.0, fade: 0.16, cool: 1.4,  colour: (0.46, 0.39, 0.30), thick: 0.8),
        "steam": (rise: 2.5, settle: -0.8, spread: 0.9,  press: 0.8, swirl: 0.7, drift: 1.0, fade: 0.45, cool: 0.2,  colour: (0.86, 0.87, 0.90), thick: 0.5),
    },
)

// ======================================================================
// effects.defs.ron     text, kept by hand. Lists, because order is the GPU table's order.
// A field left out has the value of ParticleEffect::default() (effects.rs:289-335).
// ======================================================================
#![enable(implicit_some)]
(
    format: 1, name: "alpine/effects", role: Defs,
    particles: [
        (name: "rain", color: (0.86, 0.92, 1.0, 0.75), width_m: 0.02, streak_s: 0.05, velocity: (2.6, -9.5, 1.5),
         density: 0.55, range_m: 44.0, near_m: 2.5, glow: 0.7, lands: true,
         splash: (color: (0.9, 0.95, 1.0, 0.85), size_m: 0.22, time_s: 0.2, water_size_m: 0.55, water_time_s: 0.7)),
        (name: "rain, from afar", color: (0.80, 0.86, 0.96, 0.5), width_m: 0.075, streak_s: 0.22, velocity: (2.6, -9.5, 1.5),
         density: 0.0065, range_m: 1800.0, near_m: 110.0, min_width_px: 1.0, glow: 0.6, lands: true),
    ],
    effects: [
        (name: "storm leaves", shape: Box(30.0, 3.0, 30.0), snap: Foliage, snap_reach_m: 70.0, rate: 11000.0, gusts: 0.4,
         clear_s: 0.4, rest_s: 3.0, through_foliage: true, streak_s: 0.03, life_s: (6.0, 10.0), spread: 0.5, speed: (0.6, 2.4),
         gravity: 1.7, drag: 1.2, wind: 0.9, turbulence: 9.0, collide: Stick, floats: true, size_m: (0.1, 0.1),
         color: ((0.70, 0.80, 0.46, 1.0), (0.72, 0.72, 0.40, 1.0), (0.68, 0.60, 0.34, 0.0)), color_mid_at: 0.8,
         flutter_hz: 2.5, range_m: 260.0, collide_m: 120.0, on_hit: ("ring on water", 1)),
        (name: "ring on water", snap: Water, life_s: (0.7, 1.0), size_m: (0.25, 0.7),
         color: ((0.9, 0.95, 1.0, 0.8), (0.9, 0.95, 1.0, 0.8), (0.9, 0.95, 1.0, 0.8)), flat: true, ring: true, glow: 0.4),
        (name: "whitecaps", shape: Box(48.0, 1.0, 48.0), snap: Water, snap_reach_m: 70.0, rate: 110000.0, gusts: 0.6,
         life_s: (0.8, 1.8), wind: 0.6, floats: true, size_m: (0.25, 0.25), lace: 0.4,
         color: ((0.95, 0.97, 1.0, 0.0), (0.95, 0.97, 1.0, 0.85), (0.95, 0.97, 1.0, 0.0)), color_mid_at: 0.2,
         flat: true, glow: 0.2, range_m: 320.0),
        (name: "shore foam", shape: Box(45.0, 1.0, 45.0), snap: Shallows(0.6), snap_reach_m: 70.0, rate: 60000.0,
         life_s: (5.0, 9.0), size_m: (0.1875, 0.1875), lace: 0.55,
         color: ((0.96, 0.98, 1.0, 0.0), (0.96, 0.98, 1.0, 0.85), (0.96, 0.98, 1.0, 0.0)), color_mid_at: 0.15,
         swash: (0.5, 0.28), flat: true, glow: 0.15, range_m: 500.0),
        (name: "motes", shape: Sphere(10.0), rate: 260.0, burst: 1800, life_s: (6.0, 12.0), spread: 1.0, speed: (0.05, 0.3),
         gravity: -0.03, drag: 0.8, wind: 0.25, turbulence: 1.3, size_m: (0.03, 0.03),
         color: ((1.0, 0.96, 0.7, 0.0), (1.0, 0.96, 0.7, 0.95), (1.0, 0.92, 0.6, 0.0)), color_mid_at: 0.3,
         glow: 0.9, lit: 0.0, needs_sun: 0.92, backdrop_m: 300.0, collide: Die, range_m: 110.0, collide_m: 45.0, near_m: 1.2),
        (name: "sparks", shape: Sphere(0.15), burst: 400, life_s: (0.9, 2.6), spread: 0.8, speed: (3.0, 9.0), gravity: 9.8,
         drag: 0.4, wind: 0.1, collide: Bounce(0.5), size_m: (0.04, 0.025),
         color: ((1.0, 0.95, 0.7, 1.0), (1.0, 0.6, 0.15, 1.0), (0.8, 0.15, 0.03, 0.0)), color_mid_at: 0.4,
         streak_s: 0.03, glow: 1.0, lit: 0.0, range_m: 200.0, collide_m: 150.0, on_hit: ("spark bits", 2)),
        (name: "spark bits", life_s: (0.25, 0.6), spread: 0.7, speed: (0.8, 2.5), gravity: 9.8, drag: 0.5, collide: Die,
         size_m: (0.022, 0.012), color: ((1.0, 0.8, 0.4, 1.0), (1.0, 0.5, 0.1, 1.0), (0.7, 0.1, 0.02, 0.0)),
         streak_s: 0.03, glow: 1.0, lit: 0.0),
        (name: "dust", shape: Sphere(0.45), burst: 260, life_s: (0.7, 2.2), spread: 0.75, speed: (0.4, 2.6), gravity: 1.6,
         drag: 2.2, wind: 0.7, turbulence: 1.5, collide: Die, through_foliage: true, size_m: (0.06, 0.13),
         color: ((0.52, 0.45, 0.33, 0.85), (0.56, 0.50, 0.40, 0.5), (0.6, 0.55, 0.47, 0.0)), color_mid_at: 0.35,
         range_m: 250.0, clear_s: 0.25, near_m: 0.6),
        (name: "smoke", shape: Sphere(0.9), burst: 700, life_s: (1.8, 5.5), spread: 0.9, speed: (0.6, 4.5), gravity: -1.1,
         drag: 1.3, wind: 1.0, turbulence: 2.2, size_m: (0.12, 0.42),
         color: ((0.10, 0.10, 0.10, 0.9), (0.28, 0.27, 0.26, 0.6), (0.5, 0.5, 0.5, 0.0)), color_mid_at: 0.3,
         lit: 0.85, range_m: 400.0, near_m: 1.0),
        // what a dig breaks that is too small to be a body: one per colour of ground
        (name: "rubble earth", shape: Sphere(0.6), burst: 420, life_s: (1.6, 4.5), spread: 0.8, speed: (1.5, 8.0), gravity: 9.8, drag: 0.2, collide: Bounce(0.3), rest_s: 1.5, size_m: (0.07, 0.07), color: ((0.36, 0.27, 0.18, 1.0), (0.36, 0.27, 0.18, 1.0), (0.36, 0.27, 0.18, 0.0)), color_mid_at: 0.85, range_m: 300.0, collide_m: 100.0, clear_s: 0.12),
        (name: "rubble rock",  shape: Sphere(0.6), burst: 420, life_s: (1.6, 4.5), spread: 0.8, speed: (1.5, 8.0), gravity: 9.8, drag: 0.2, collide: Bounce(0.3), rest_s: 1.5, size_m: (0.07, 0.07), color: ((0.50, 0.50, 0.50, 1.0), (0.50, 0.50, 0.50, 1.0), (0.50, 0.50, 0.50, 0.0)), color_mid_at: 0.85, range_m: 300.0, collide_m: 100.0, clear_s: 0.12),
        (name: "rubble sand",  shape: Sphere(0.6), burst: 420, life_s: (1.6, 4.5), spread: 0.8, speed: (1.5, 8.0), gravity: 9.8, drag: 0.2, collide: Bounce(0.3), rest_s: 1.5, size_m: (0.07, 0.07), color: ((0.76, 0.70, 0.55, 1.0), (0.76, 0.70, 0.55, 1.0), (0.76, 0.70, 0.55, 0.0)), color_mid_at: 0.85, range_m: 300.0, collide_m: 100.0, clear_s: 0.12),
        (name: "rubble wood",  shape: Sphere(0.6), burst: 420, life_s: (1.6, 4.5), spread: 0.8, speed: (1.5, 8.0), gravity: 9.8, drag: 0.2, collide: Bounce(0.3), rest_s: 1.5, size_m: (0.07, 0.07), color: ((0.32, 0.22, 0.14, 1.0), (0.32, 0.22, 0.14, 1.0), (0.32, 0.22, 0.14, 0.0)), color_mid_at: 0.85, range_m: 300.0, collide_m: 100.0, clear_s: 0.12),
        (name: "rubble turf",  shape: Sphere(0.6), burst: 420, life_s: (1.6, 4.5), spread: 0.8, speed: (1.5, 8.0), gravity: 9.8, drag: 0.2, collide: Bounce(0.3), rest_s: 1.5, size_m: (0.07, 0.07), color: ((0.36, 0.44, 0.20, 1.0), (0.36, 0.44, 0.20, 1.0), (0.36, 0.44, 0.20, 0.0)), color_mid_at: 0.85, range_m: 300.0, collide_m: 100.0, clear_s: 0.12),
        (name: "rubble snow",  shape: Sphere(0.6), burst: 420, life_s: (1.6, 4.5), spread: 0.8, speed: (1.5, 8.0), gravity: 9.8, drag: 0.2, collide: Bounce(0.3), rest_s: 1.5, size_m: (0.07, 0.07), color: ((0.93, 0.95, 0.97, 1.0), (0.93, 0.95, 0.97, 1.0), (0.93, 0.95, 0.97, 0.0)), color_mid_at: 0.85, range_m: 300.0, collide_m: 100.0, clear_s: 0.12),
        // what a great blast throws: lumps of four voxels, seen from as far as the blast is
        (name: "debris earth", shape: Sphere(4.0), burst: 170, life_s: (2.5, 7.0), spread: 0.7, speed: (5.0, 21.0), gravity: 9.8, drag: 0.05, collide: Bounce(0.25), rest_s: 2.5, size_m: (0.25, 0.25), color: ((0.36, 0.27, 0.18, 1.0), (0.36, 0.27, 0.18, 1.0), (0.36, 0.27, 0.18, 0.0)), color_mid_at: 0.9, range_m: 3000.0, collide_m: 500.0, clear_s: 0.35, on_hit: ("dust", 1)),
        (name: "debris rock",  shape: Sphere(4.0), burst: 170, life_s: (2.5, 7.0), spread: 0.7, speed: (5.0, 21.0), gravity: 9.8, drag: 0.05, collide: Bounce(0.25), rest_s: 2.5, size_m: (0.25, 0.25), color: ((0.50, 0.50, 0.50, 1.0), (0.50, 0.50, 0.50, 1.0), (0.50, 0.50, 0.50, 0.0)), color_mid_at: 0.9, range_m: 3000.0, collide_m: 500.0, clear_s: 0.35, on_hit: ("dust", 1)),
        (name: "debris sand",  shape: Sphere(4.0), burst: 170, life_s: (2.5, 7.0), spread: 0.7, speed: (5.0, 21.0), gravity: 9.8, drag: 0.05, collide: Bounce(0.25), rest_s: 2.5, size_m: (0.25, 0.25), color: ((0.76, 0.70, 0.55, 1.0), (0.76, 0.70, 0.55, 1.0), (0.76, 0.70, 0.55, 0.0)), color_mid_at: 0.9, range_m: 3000.0, collide_m: 500.0, clear_s: 0.35, on_hit: ("dust", 1)),
        (name: "debris snow",  shape: Sphere(4.0), burst: 170, life_s: (2.5, 7.0), spread: 0.7, speed: (5.0, 21.0), gravity: 9.8, drag: 0.05, collide: Bounce(0.25), rest_s: 2.5, size_m: (0.25, 0.25), color: ((0.93, 0.95, 0.97, 1.0), (0.93, 0.95, 0.97, 1.0), (0.93, 0.95, 0.97, 0.0)), color_mid_at: 0.9, range_m: 3000.0, collide_m: 500.0, clear_s: 0.35, on_hit: ("dust", 1)),
        (name: "blast flash", shape: Sphere(1.2), burst: 70, life_s: (0.12, 0.3), spread: 1.0, speed: (10.0, 30.0), drag: 5.0,
         size_m: (1.6, 0.6), color: ((1.0, 0.97, 0.8, 1.0), (1.0, 0.8, 0.35, 0.9), (1.0, 0.45, 0.1, 0.0)), color_mid_at: 0.4,
         glow: 1.0, lit: 0.0, range_m: 4000.0, near_m: 2.0),
        (name: "blast fire", shape: Sphere(2.2), burst: 300, life_s: (0.5, 1.5), spread: 0.8, speed: (4.0, 17.0), gravity: -3.5,
         drag: 2.2, turbulence: 3.0, size_m: (0.7, 1.9),
         color: ((1.0, 0.78, 0.3, 1.0), (0.95, 0.33, 0.06, 0.9), (0.12, 0.11, 0.1, 0.0)), color_mid_at: 0.45,
         glow: 0.7, lit: 0.0, range_m: 4000.0, near_m: 2.5),
        (name: "blast smoke", shape: Sphere(2.6), burst: 420, life_s: (4.0, 11.0), spread: 0.5, speed: (3.0, 15.0), gravity: -2.0,
         drag: 0.8, wind: 1.0, turbulence: 3.0, size_m: (0.8, 3.0),
         color: ((0.09, 0.085, 0.08, 0.95), (0.26, 0.25, 0.24, 0.7), (0.5, 0.5, 0.5, 0.0)), color_mid_at: 0.25,
         lit: 0.85, range_m: 4000.0, near_m: 3.0),
        (name: "blast dust", shape: Disc(5.0), burst: 380, life_s: (2.0, 6.0), spread: 0.75, speed: (1.0, 7.0), gravity: 0.8,
         drag: 1.6, wind: 0.7, turbulence: 2.0, size_m: (0.5, 1.4),
         color: ((0.50, 0.44, 0.33, 0.6), (0.56, 0.50, 0.40, 0.35), (0.6, 0.55, 0.47, 0.0)), color_mid_at: 0.35,
         range_m: 4000.0, near_m: 3.0),
    ],
)

// ======================================================================
// setting.layer.ron    text, machine-written: the entities. Sorted by id on rewrite.
// The storm stands at spawn + (-560, -330) = 29568, 30458 (alpine_effects.rs:15, 29).
// on: Ground = metres over the ground; Surface = over the ground or the water, whichever is higher.
// ======================================================================
#![enable(implicit_some)]
(
    format: 1, name: "alpine/setting", role: Layer,
    entities: [
        (id: "sun", name: "sun", parts: {
            "Sun": (azimuth_deg: 125.0, elevation_deg: 34.0, radius: 0.012, intensity: 1.75),
        }),
        (id: "air", name: "air", parts: {
            // ground_albedo is compiled into atmosphere.rs:120 today; read from here when a second scene wants another
            "Air": (haze: 1.1e-5, haze_height_m: 1400.0, ground_albedo: (0.105, 0.125, 0.070)),
        }),
        (id: "wind", name: "a breeze up the valley", parts: {
            "Wind": (direction: (0.8, 0.6), strength: 1.25, gust_m: 9.0, speed_m_s: 3.2, reach_m: 14.0),
        }),

        (id: "storm.cloud", name: "storm cloud", parts: {
            "Transform": (at: (29568.0, 150.0, 30458.0), on: Surface),
            "Cloud": (radius_m: 170.0, height_m: 95.0, color: (0.86, 0.87, 0.90), cell_m: 5.0, sun_through: 0.22, veil_per_m: 0.004, seed: 7),
        }),
        (id: "storm.rain", name: "rain", parts: {
            "Transform": (at: (29568.0, 0.0, 30458.0), on: Surface),
            "ParticleZone": (kind: "rain", radius_m: 95.0, below_m: 110.0, above_m: 150.0),
        }),
        (id: "storm.rain-far", name: "rain, from afar", parts: {
            "Transform": (at: (29568.0, 0.0, 30458.0), on: Surface),
            "ParticleZone": (kind: "rain, from afar", radius_m: 95.0, below_m: 110.0, above_m: 150.0),
        }),
        (id: "storm.wind", name: "wind under the storm", parts: {
            "Transform": (at: (29568.0, 0.0, 30458.0), on: Surface),
            "WindZone": (radius_m: 190.0, extra: 1.6),
        }),
        (id: "storm.leaves", name: "leaves torn off", parts: {
            "Transform": (at: (29568.0, 0.0, 30458.0), on: Surface),
            "Emitter": (effect: "storm leaves", follow_m: 150.0, ride_m: 38.0),
        }),
        (id: "storm.whitecaps", name: "whitecaps", parts: {
            "Transform": (at: (29568.0, 0.0, 30458.0), on: Surface),
            "Emitter": (effect: "whitecaps", follow_m: 170.0, ride_m: 6.0),
        }),
        (id: "storm.foam", name: "shore foam", parts: {
            "Transform": (at: (29568.0, 0.0, 30458.0), on: Surface),
            "Emitter": (effect: "shore foam", follow_m: 900.0, ride_m: 6.0),
        }),
        (id: "meadow.motes", name: "motes in the meadow", parts: {
            "Transform": (at: (30108.0, 0.0, 30780.0), on: Ground),
            "Emitter": (effect: "motes", follow_m: 70.0, ride_m: 0.5),
        }),

        // where a session starts, where the world is built around unless told otherwise,
        // and the benchmark's flight (a kind the test viewer registers)
        (id: "spawn", name: "spawn", parts: {
            "Transform": (at: (30128.0, 24.0, 30788.0), on: Ground, rot: YawPitch(180.0, -6.0)),
            "View": (fov_deg: 60.0, exposure: 1.0),
            "Spawn": (),
            "viewer:flight": (speed_m_s: 40.0, over_ground_m: 34.0, weave_rad: 0.45, look_ahead_m: (40.0, 90.0, 160.0)),
        }),
        (id: "vista", name: "vista", parts: {
            "Transform": (at: (30128.0, 4600.0, 30788.0), on: Ground, rot: YawPitch(225.0, -6.0)),
            "View": (fov_deg: 60.0),
        }),

        (id: "tour.1", name: "tour 1", parts: {
            "Transform": (at: (30128.0, 24.0, 30788.0), on: Ground, rot: YawPitch(188.0, -7.0)),
            "View": (fov_deg: 60.0),
            "Tour": (order: 1, stay_s: 6.0, walk_m_s: 0.0, turn_deg_s: 3.0, on_foot: false,
                     caption: "the valley from where it starts: a storm stands over the lake's near shore"),
        }),
        (id: "tour.2", name: "tour 2", parts: {
            "Transform": (at: (29700.0, 1156.0, 30250.0), rot: YawPitch(122.0, 5.0)),      // 4 m over the lake
            "View": (fov_deg: 60.0),
            "Tour": (order: 2, stay_s: 8.0, walk_m_s: 1.5, turn_deg_s: 0.0, on_foot: false,
                     caption: "the cloud is mist in big voxels: lit through, with its shadow and its image in the lake"),
        }),
        (id: "tour.3", name: "tour 3", parts: {
            "Transform": (at: (29560.0, 1.7, 30455.0), on: Surface, rot: YawPitch(222.0, -9.0)),
            "View": (fov_deg: 60.0),
            "Tour": (order: 3, stay_s: 10.0, walk_m_s: 0.5, turn_deg_s: -1.5, on_foot: true,
                     caption: "rain lands: each drop stops where it meets water, leaf or ground, and leaves a ring"),
        }),
        (id: "tour.4", name: "tour 4", parts: {
            "Transform": (at: (29598.0, 0.8, 30484.0), on: Surface, rot: YawPitch(205.0, -16.0)),
            "View": (fov_deg: 60.0),
            "Tour": (order: 4, stay_s: 9.0, walk_m_s: 0.35, turn_deg_s: 2.0, on_foot: true,
                     caption: "wind in the storm: the grass leans hard with the gusts"),
        }),
        (id: "tour.5", name: "tour 5", parts: {
            "Transform": (at: (29598.0, 1.7, 30484.0), on: Surface, rot: YawPitch(300.0, 6.0)),
            "View": (fov_deg: 60.0),
            "Tour": (order: 5, stay_s: 13.0, walk_m_s: 0.0, turn_deg_s: -6.0, on_foot: true,
                     caption: "in the storm's wind: leaves torn from the trees in each gust and carried inland; turning to the lake, whitening under the same gusts"),
        }),
        (id: "tour.6", name: "tour 6", parts: {
            "Transform": (at: (30114.0, 1.1, 30782.0), on: Surface, rot: YawPitch(200.0, -20.0)),
            "View": (fov_deg: 60.0),
            "Tour": (order: 6, stay_s: 9.0, walk_m_s: 0.4, turn_deg_s: 2.0, on_foot: true,
                     caption: "away from the storm, a breeze: the same grass at head height"),
        }),
        (id: "tour.7", name: "tour 7", parts: {
            "Transform": (at: (30108.0, 1.5, 30780.0), on: Surface, rot: YawPitch(215.0, -4.0)),
            "View": (fov_deg: 60.0),
            "Tour": (order: 7, stay_s: 10.0, walk_m_s: 0.3, turn_deg_s: 3.0, on_foot: true,
                     caption: "motes: they show where the sun reaches them (a ray from each) and are gone where they touch a leaf - B throws sparks"),
        }),
    ],

    // Records made by registered code when the scene opens (the entity-side twin of a placement rule).
    // The eighth stop stands where a walk from open water first meets land (alpine_effects.rs:569-586):
    // a search, so it is named with its parameters; the record it makes has the id given, and the
    // emit step of the plan writes it out as tour.1-7 are and drops this entry.
    made: [
        (by: "alpine:shore-view", with: (
            id: "tour.8", order: 8,
            from: (29700.0, 30250.0), toward: (132.0, -208.0), most_m: 700.0,
            over_water_m: 0.05, inland_m: 2.5, eye_m: 1.7,
            pitch_deg: -14.0, stay_s: 12.0, walk_m_s: 0.0, turn_deg_s: 1.5, on_foot: true,
            caption: "a calm shore: foam where the waves run up it, begun where rays find the water shallow",
        )),
    ],
)

What became of the rest of the inventory. The three flag variants and the five LV_ switches inside the content file are layers of two or three lines, or the same thing on the command line: --no-forest is `mask: (voxels: ["forest"])`; --no-placed adds "boulders"; --scene-forest is an override of "ground" with `own_forest: true` plus the forest mask; LV_NO_RAIN is `mask: (entities: ["storm.rain", "storm.rain-far"])`; LV_NO_WIND masks "wind"; LV_RAIN_AT overrides the storm's Transforms; LV_SPARKS adds an emitter at (30103, 2.5 on Ground, 30776) and overrides "sparks" with burst_every_s 2. The far-forest stand-ins, the terrain's octave tables, grass, flowers, snow line and the forest rule's constants stay inside "alpine:ground" and "alpine:forest" as code; the far tree asks the same generator record for a second instance at 16 m and tells it no placement layer reaches that tree, so it draws its own stand-ins as now. The wind the gases drift on is derived from "wind" and "sun" by the bridge (the formula of main.rs:2605-2614), not stored. Resolution, trace share, governor, quick start, cache policy, light budget and every test flag stay with the app.

## A second, hand-built scene

One file, assets/scenes/yard/yard.scene.ron: a 1,024 m world of flat turf with nothing procedural beyond that, three placed models, a pond that is two authored shapes, a lantern, a crate on a spring, a water spring and a camera. It uses no content crate (needs is empty): generator, model makers and every component kind here are the engine's own. Nothing in it is alpine-shaped: no far tree, no rule, no tour, no storm, a different material table with other ids.

#![enable(implicit_some)]
(
    format: 1,
    name: "yard",
    role: Scene,

    world: (voxel_m: 0.0625, block: 16, place_seed: 1, near: (depth: 7)),      // 4^7 voxels = 1,024 m; no far tree

    materials: {
        "turf":  (id: 1, look: Foliage(albedo: (0.11, 0.18, 0.05), vary: 0.30, drift: 0.30), matter: Solid(density: 1400.0, friction: 0.65, restitution: 0.02)),
        "stone": (id: 2, look: Hard(albedo: (0.30, 0.29, 0.27), vary: 0.20, drift: 0.20), matter: Solid(density: 2600.0, friction: 0.80, restitution: 0.08)),
        "oak":   (id: 3, look: Hard(albedo: (0.20, 0.13, 0.07), vary: 0.30, drift: 0.10), matter: Solid(density: 700.0, friction: 0.55, restitution: 0.10)),
        "water": (id: 4, look: Clear(scatter: (0.03, 0.12, 0.13), absorb: (1.0, 0.2, 0.15), f0: 0.02)),
        "ember": (id: 5, look: Solid(albedo: (1.0, 0.55, 0.15), vary: 0.20, drift: 0.0), emission: 4.0),
    },

    models: {
        "yard:wall":  Made(by: "core:box",  with: (size: (96, 40, 8), material: "stone")),     // 6 x 2.5 x 0.5 m
        "yard:post":  Made(by: "core:box",  with: (size: (4, 48, 4), material: "oak")),        // 3 m
        "yard:cairn": Made(by: "core:ball", with: (radius: 14.0, material: "stone")),
        // an imported one reads:  "yard:well": File("models/well.lvm"),
    },

    bodies: {
        "yard:crate": (shape: Box(12, 12, 12), material: "oak"),
    },

    effects: [
        (name: "embers", shape: Sphere(0.1), rate: 24.0, life_s: (0.8, 1.8), spread: 0.4, speed: (0.3, 1.2), gravity: -0.6,
         drag: 0.8, wind: 0.5, size_m: (0.03, 0.02),
         color: ((1.0, 0.8, 0.4, 1.0), (1.0, 0.45, 0.1, 1.0), (0.6, 0.1, 0.02, 0.0)), glow: 1.0, lit: 0.0, range_m: 120.0),
    ],

    voxels: [
        // turf half a metre deep over stone, its top at 32 m (voxel y 512)
        (name: "ground", is: Generator(kind: "core:flat", with: (top_m: 32.0, surface: "turf", depth_m: 0.5, under: "stone"))),
        // the models placed by hand: the placements are the entities below that name this layer
        (name: "props", is: Placed(models: ["yard:wall", "yard:post", "yard:cairn"], by: List)),
        // what was dug and filled by hand, in voxels: a pit 6 x 1 x 6 m, then water to a quarter metre under the turf.
        // Shapes apply in seq order; changed single voxels, had there been any, would be in built.edits/r.0.0.0.lvr
        (name: "built", is: Edits(shapes: [
            (seq: 1, shape: Box(lo: (8256, 496, 8128), hi: (8351, 511, 8223)), mat: "air"),
            (seq: 2, shape: Box(lo: (8256, 496, 8128), hi: (8351, 507, 8223)), mat: "water"),
        ])),
    ],

    sim: (tick_hz: 60.0, substeps: 4, gravity: (0.0, -9.81, 0.0), plugins: ["physics", "rubble", "flow", "sheets"]),
    roles: { "sheet-liquid": "water" },

    entities: [
        (id: "sun", name: "sun", parts: { "Sun": (azimuth_deg: 220.0, elevation_deg: 28.0, radius: 0.012, intensity: 1.75) }),
        (id: "air", name: "air", parts: { "Air": (haze: 1.1e-5, haze_height_m: 1400.0) }),

        (id: "start", name: "start", parts: {
            "Transform": (at: (505.0, 1.7, 503.0), on: Ground, rot: YawPitch(30.0, -4.0)),
            "View": (fov_deg: 60.0),
            "Spawn": (),
        }),

        // Transform.at of a placed model is the middle of its base
        (id: "wall.north", name: "north wall", parts: {
            "Transform": (at: (519.0, 0.0, 516.0), on: Ground),
            "Placed": (model: "yard:wall", layer: "props"),
        }),
        // carried by the format now; honoured when free placement lands (until then: a warning, and it stands unturned)
        (id: "wall.east", name: "east wall", parts: {
            "Transform": (at: (524.0, 0.0, 511.0), on: Ground, rot: Yaw(90.0)),
            "Placed": (model: "yard:wall", layer: "props"),
        }),
        (id: "post", name: "lantern post", parts: {
            "Transform": (at: (515.0, 0.0, 507.0), on: Ground),
            "Placed": (model: "yard:post", layer: "props"),
        }),
        (id: "cairn", name: "cairn", tags: ["landmark"], parts: {
            "Transform": (at: (509.0, 0.0, 515.0), on: Ground),
            "Placed": (model: "yard:cairn", layer: "props"),
        }),

        // a kind no engine draws yet is kept as written and reported once; when local lights land it lights
        (id: "lantern", name: "lantern", parts: {
            "Transform": (at: (515.1, 35.2, 507.1)),
            "Light": (color: (1.0, 0.72, 0.38), intensity: 60.0, radius_m: 12.0),
            "Emitter": (effect: "embers"),
        }),

        (id: "crate", name: "crate", parts: {
            "Transform": (at: (510.0, 2.0, 510.0), on: Ground),
            "Body": (kind: "yard:crate"),
        }),
        // a joint is an entity of its own and names its bodies by id; no b: it holds to the world
        (id: "crate.spring", name: "crate on a spring", parts: {
            "Joint": (kind: Spring(length: 2.0, stiffness: 900.0, damping: 30.0), a: "crate",
                      on_a: (0.0, 0.375, 0.0), on_b: (510.0, 36.5, 510.0)),
        }),

        // water out of the ground, 20 litres a second, into the pit
        (id: "pond.spring", name: "pond spring", parts: {
            "Transform": (at: (519.0, 31.2, 511.0)),
            "Spring": (m3_s: 0.02),
        }),
    ],
)

A game saved in this yard is one more layer over it, of the same types, in a folder of its own (saves/first/save.layer.ron); only what play changed is in it:

#![enable(implicit_some)]
(
    format: 1, name: "first", role: Save,
    layers: ["../../scenes/yard/yard.scene.ron"],
    over_rev: "9c41d7e02b6a5f13",            // what the scene was when this was saved
    clock: (scene_s: 312.4, step: 18744),
    voxels: [ (name: "session", is: Edits(store: "session.edits")) ],          // one dig: a 4 kB pack
    entities: [
        (id: "crate", parts: { "Transform": (at: (511.37, 32.41, 509.80), rot: Quat(0.0, 0.38, 0.0, 0.92)), "Motion": (asleep: true) }),
        (id: "#7ZK4M9Q2A1B3C", name: "crate", parts: { "Transform": (at: (513.9, 32.38, 512.2)), "Body": (kind: "yard:crate"), "Motion": (asleep: true) }),
        (id: "start", parts: { "Transform": (at: (508.2, 33.7, 506.1), rot: YawPitch(41.0, -9.0)) }),
    ],
    mask: (entities: ["crate.spring"]),      // it broke
    state: { "sheets": "water.lvt" },
)

## Types and calls

Paths are under /home/jayden/Documents/LongVoxel/crates. All of this is CPU-side; the renderer's types do not change.

// ---------- voxel-ecs (new leaf: voxel-sim/src/ecs.rs and app.rs moved as they are) ----------
#[derive(Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Debug)]
pub struct Id(pub u64);                       // a component: never reused, never an Entity, the only thing written to a file
impl World {
    pub fn spawn_id(&mut self, id: Id, bundle: impl Bundle) -> Entity;      // keeps the Ids resource (Id -> Entity)
    pub fn by_id(&self, id: Id) -> Option<Entity>;
    pub fn entities(&self) -> impl Iterator<Item = Entity> + '_;            // today: none (ecs.rs:169-201)
    pub fn kinds_of(&self, e: Entity) -> Vec<&'static str>;                 // erased storages gain contains(e) and a name
    pub fn remove_resource<T: Send + 'static>(&mut self) -> Option<T>;
}
// Storage::insert becomes crate-private (it takes dead entities today, ecs.rs:82-94).

// ---------- voxel-scene: the document ----------
pub enum Role { Scene, Defs, Layer, Variant, Save }
pub struct Layer {                            // one file as read; every table may be empty: no opinion
    pub path: PathBuf, pub format: u32, pub name: String, pub role: Role,
    pub needs: Vec<String>,
    pub layers: Vec<PathBuf>,                 // weaker layers, weakest first
    pub world: Option<Frame>,
    pub materials: BTreeMap<String, MaterialDef>,
    pub models: BTreeMap<String, ModelDef>,   // Made { by, with } | File(path)
    pub bodies: BTreeMap<String, BodyDef>, pub soft: BTreeMap<String, SoftDef>, pub gases: BTreeMap<String, GasDef>,
    pub particles: Vec<ParticleDef>, pub effects: Vec<EffectDef>,           // ordered, keyed by name
    pub voxels: Vec<VoxelLayerDef>,           // ordered, keyed by name
    pub sim: Option<SimDef>,
    pub roles: BTreeMap<String, String>,
    pub extra: BTreeMap<String, Box<RawValue>>,
    pub entities: BTreeMap<Id, Record>,
    pub made: Vec<Made>,                      // records by registered code
    pub mask: Mask,                           // entities: Vec<Id>, voxels: Vec<String>
    pub removed: BTreeMap<String, BTreeSet<[i64; 3]>>,                      // rule-placed instances gone: layer -> corner voxels
    pub over_rev: Option<String>, pub clock: Option<Clock>, pub state: BTreeMap<String, PathBuf>,   // a save's
}
pub struct Record {
    pub id: Id, pub label: Option<String>,    // the id as written, when it was a label
    pub name: String, pub tags: Vec<String>,
    pub parts: BTreeMap<String, Box<ron::value::RawValue>>,                 // component name -> its RON, unread
    pub without: Vec<String>,                 // an override may take parts away
}
pub struct VoxelLayerDef { pub name: String, pub is: VoxelLayer }
pub enum VoxelLayer {
    Generator { kind: String, with: Box<RawValue> },
    Placed { models: Vec<String>, by: PlacedBy },                           // PlacedBy::Rule { kind, with } | List
    Edits { shapes: Vec<ShapeRec>, store: Option<PathBuf>, ground: bool },  // ShapeRec { seq, shape, mat: name, top }
}
pub struct Stack { /* layers weakest first; which one is written to */ }
impl Stack {
    pub fn open(root: &Path) -> Result<Stack>;                              // the file and all it lists, checked
    pub fn compose(&self, reg: &Registry) -> Result<Stage>;
    pub fn push(&mut self, layer: Layer) -> usize;  pub fn pop(&mut self) -> Layer;
    pub fn target(&self) -> usize;                  pub fn set_target(&mut self, i: usize);
    pub fn write(&self, i: usize) -> Result<()>;                            // canonical, to a temporary file, then renamed
}
pub struct Stage {                            // composed and checked; no options left
    pub frame: Frame,
    pub materials: Vec<(u8, String, MaterialDef)>,
    pub models: Vec<(String, ModelDef)>,
    pub bodies, soft, gases, particles, effects, sim, roles, extra,         // as above, whole
    pub voxels: Vec<VoxelLayerDef>,           // bottom to top; shape checked: Generator, Placed*, Edits*
    pub removed: BTreeMap<String, BTreeSet<[i64; 3]>>,
    pub entities: BTreeMap<Id, Record>,       // overrides applied, masked ones gone; each knows its defining layer
    pub procedural_hash: u64,                 // what decides generated voxels: the cache key's content part
    pub authored_rev: u64,                    // everything but Save layers: what a save names
}
Composition, the whole of it: world, sim: the strongest layer that has one, whole. Maps: by key, strongest whole record. Ordered lists: a same name replaces in place, a new name appends. Entities: a record whose id a weaker layer has is an override; its parts replace parts of the same name, `without` removes. mask drops what weaker layers defined. removed is a union. Limits are checked here and said, not truncated: 2 clouds, 2 wind zones, 1 wind, 32 effects, 255 materials, unique ids and names.

// ---------- voxel-scene: what a game registers ----------
pub struct Registry { .. }
impl Registry {
    pub fn core() -> Registry;                // "core:empty", "core:flat"; "core:box", "core:ball"; the parts below; the six sim plugins
    pub fn pack(&mut self, name: &str);       // satisfies `needs`
    pub fn generator(&mut self, kind: &str, info: CodeInfo, make: fn(&RawValue, &Tree, &Build) -> Result<Ground>);
    pub fn rule(&mut self, kind: &str, info: CodeInfo, make: fn(&RawValue, &Build) -> Result<Arc<dyn Placements>>);
    pub fn models(&mut self, by: &str, info: CodeInfo, make: fn(&RawValue, &Build) -> Result<Vec<(String, Arc<dyn Prefab>)>>);
    pub fn maker(&mut self, by: &str, make: fn(&RawValue, &Build) -> Result<Vec<Record>>);
    pub fn part<P: Part>(&mut self);
    pub fn plugin(&mut self, name: &str, add: fn(&SimDef, &mut Sim, &Build) -> Result<()>);
    pub fn state(&mut self, name: &str, save: SaveFn, load: LoadFn);        // binary side state of a save: "sheets", "liquid"
}
pub struct CodeInfo {
    pub version: u32,                         // raised by its author when what it makes changes; recorded in edit stores and saves
    pub fingerprint: u64,                     // hash of its own source text; keys the cache only
    pub materials: &'static [(&'static str, u8)],                           // names it is compiled against, checked against the table
}
pub struct Tree { pub voxel_m: f64, pub origin_m: [f64; 2], pub stand_ins: bool }   // stand_ins: no placement layer reaches this tree
pub struct Ground {
    pub source: Arc<dyn VoxelSource + Send + Sync>,
    pub terrain: Option<Arc<dyn Terrain>>,
    pub this: Arc<dyn Any + Send + Sync>,     // the concrete source, for the same pack's rules and makers
}
pub trait Terrain: Send + Sync {              // what the app asks AlpineSource directly today (main.rs:2262-2289, 2723-2726)
    fn height_m(&self, x: f64, z: f64, step_m: f64) -> f64;
    fn water_m(&self, x: f64, z: f64) -> Option<f64>;
    fn field(&self, name: &str, x: f64, z: f64) -> Option<f32>;             // "forest"
}
impl Build<'_> {                              // what is already made while a scene opens
    pub fn ground<T: Any + Send + Sync>(&self) -> Option<Arc<T>>;           // Forest gets its Arc<AlpineSource> here
    pub fn terrain(&self) -> Option<&dyn Terrain>;
    pub fn material(&self, name: &str) -> Result<u8>;  pub fn model(&self, name: &str) -> Result<u32>;
    pub fn frame(&self) -> &Frame;
}
pub trait Part: Serialize + DeserializeOwned + Clone + Send + 'static {
    const NAME: &'static str;
    const KEPT: Kept = Kept::Authored;        // Authored | Saved (written by saves only) | Never
    fn touched(_was: Option<&Self>, _is: Option<&Self>, _at: Option<&Transform>, _out: &mut Touched) {}
}
pub struct Touched { pub effects: bool, pub clouds: bool, pub env: bool, pub boxes: Vec<([i64; 3], [i64; 3])>, pub sim: Vec<SimCmd> }

// The engine's parts (file-side types of voxel-scene; names resolved to indices when the stage is built):
pub struct Transform { pub at: [f64; 3], pub on: On, pub rot: Rot, pub scale: f32 }
pub enum On { World, Ground, Water, Surface }                               // not World: at[1] is metres over it, found at open
pub enum Rot { None, Yaw(f32), YawPitch(f32, f32), Quat(f32, f32, f32, f32) }
Sun, Air, Wind, WindZone, Cloud, ParticleZone { kind, radius_m, below_m, above_m }, Emitter { effect, scale, follow_m, ride_m },
View { fov_deg, exposure }, Spawn, Tour { order, stay_s, walk_m_s, turn_deg_s, on_foot, caption },
Placed { model, layer }, Exclude { layers, half_m },
Body { kind | model | grid }, Motion { vel, spin, asleep } (Saved), Joint { kind, a: Id, b: Option<Id>, on_a, on_b, axis, breaks_at, collide, limits, motor },
Soft { kind, make: Cloth{..} | Lump{..}, points (Saved) }, Spring { m3_s }, GasSource { gas, m3_s, radius_m, heat }.
A game adds its own: reg.part::<Health>() with NAME "mygame:health". A part whose name nothing registered is kept as written and reported once.

// ---------- voxel-scene: an opened scene ----------
pub struct OpenOptions { pub cache_dir: Option<PathBuf>, pub anchor: Option<[f64; 3]>, pub gen_angle: f64, pub quick: Option<f64>, pub far: bool, pub sim: SimMode }   // None | Stepped | Threaded
impl Scene {
    pub fn open(root: &Path, reg: &Registry, opt: &OpenOptions) -> Result<Scene>;          // no GPU, no window
    // what a runtime takes; all of it can be given again to a fresh renderer (the viewer re-applies on resize)
    pub fn materials(&self) -> &MaterialRegistry;
    pub fn built(&mut self) -> Built;         // World nodes, TreeDescs, WorldInfo, prefab table, deferred full builds
    pub fn voxels(&self) -> &Arc<Edited>;     // top of the stack: what streamer and simulation read
    pub fn procedural(&self) -> &Arc<dyn VoxelSource + Send + Sync>;        // under every edit layer: what the cache is built from
    pub fn env(&self) -> Environment;         pub fn effects(&self) -> (&Effects, u64);    // with a version
    pub fn view(&self, id: Option<Id>) -> Camera;   pub fn tour(&self) -> Vec<TourStop>;
    pub fn role(&self, name: &str) -> Option<u8>;   pub fn extra<T: DeserializeOwned>(&self, key: &str) -> Option<T>;
    pub fn simulation(&mut self) -> Result<SimBridge>;                      // one parse; plugins by name in order; sky from Sun and Wind
    // entities
    pub fn world(&self) -> &World;            // the scene world, on the caller's thread
    pub fn list(&self) -> impl Iterator<Item = Row<'_>>;                    // id, name, tags, part names, layer, made-by-code
    pub fn get(&self, id: Id, part: &str) -> Option<&RawValue>;
    pub fn tagged(&self, tag: &str) -> Vec<Id>;
    pub fn mint(&self) -> Id;                 // any thread
    // change: the one door
    pub fn apply(&mut self, c: Change) -> Result<Change>;                   // returns the inverse
    pub fn drain(&mut self, out: &mut Vec<Changed>);                        // once a frame by the runtime: boxes, effects, clouds, env, sim commands
    // queries
    pub fn ground(&self, x: f64, z: f64, step_m: f64) -> Option<f64>;       // Terrain, else a march down the voxels
    pub fn water(&self, x: f64, z: f64) -> Option<f64>;
    pub fn pick(&self, from: [f64; 3], dir: [f32; 3], reach_m: f64, through: Through) -> Option<Hit>;
    // layers
    pub fn stack(&self) -> &Stack;            pub fn set_target(&mut self, layer: usize);
    pub fn play(&mut self) -> Result<()>;     pub fn stop(&mut self) -> Result<()>;
    pub fn save(&mut self) -> Result<()>;     // every dirty written layer and its dirty region packs
    pub fn save_game(&mut self, dir: &Path) -> Result<()>;
    pub fn reload(&mut self, file: &Path) -> Result<Reloaded>;              // Applied(n) | NeedsReopen(why)
}
pub enum Change {
    Add(Record), Remove(Id),
    Set { id: Id, part: String, value: Option<Box<RawValue>> },             // None takes the part away
    Rename { id: Id, name: String },
    Voxels { layer: String, patch: EditPatch },
    Instances { layer: String, corners: Vec<[i64; 3]>, gone: bool },
    Group(Vec<Change>),
}
pub enum Hit {
    Voxel { at: [f64; 3], voxel: [i64; 3], material: u8, layer: Option<String> },          // layer: the edit layer that changed it
    Instance { layer: String, model: String, corner: [i64; 3], entity: Option<Id> },       // entity: when hand-placed
    Body { id: Option<Id>, at: [f64; 3] }, Water { at: [f64; 3] }, Entity { id: Id, at: [f64; 3] },
}

// ---------- additions to voxel-engine (inside the files that own the private fields) ----------
impl EditLayer {      // edit.rs
    pub fn dirty_regions(&mut self) -> Vec<[i32; 3]>;                       // 1,024 m cubes changed since last asked
    pub fn write_region(&self, r: [i32; 3], name_of: &dyn Fn(u8) -> &str, out: &mut dyn Write) -> io::Result<u64>;   // content hash
    pub fn read_region(&mut self, id_of: &dyn Fn(&str) -> Option<u8>, bytes: &[u8]) -> Result<([i64; 3], [i64; 3])>; // box to rebuild
    pub fn shapes(&self) -> Vec<ShapeOut>;    pub fn lay_shape(&mut self, seq: u64, shape: Shape, mat: u8, top: i64); // kept as a shape whatever its size
    pub fn capture(&self, lo: [i64; 3], hi: [i64; 3]) -> EditPatch;         pub fn restore(&mut self, p: &EditPatch) -> ([i64; 3], [i64; 3]);
    pub fn clear(&mut self) -> Vec<([i64; 3], [i64; 3])>;
}
impl Edited { pub fn as_ground(self) -> Self; }                             // what this layer puts in counts as ground (authored terrain)
impl VoxelModel { pub fn from_voxels(size: [u32; 3], block: i64, vox: Vec<u8>) -> Self; pub fn voxels(&self) -> &[u8]; }   // place.rs
pub struct Masked { .. }  impl Placements for Masked                        // a layer less its removed corners and keep-out boxes
pub struct ListLayer { .. }                                                 // replaces PlacementList: by x,z cell, in id order; insert/remove return boxes
impl MaterialRegistry { pub fn id(&self, name: &str) -> Option<u8>; }       // and a name twice is an error
pub fn engine_fingerprint() -> u64;                                         // cache.rs: place.rs, world.rs, material.rs, source.rs only
pub fn content_key(procedural_hash: u64, params: &str) -> u64;
pub fn slot_path(dir: &Path, scene: &str, kind: &str, params: &str) -> PathBuf;

// ---------- additions to voxel-sim ----------
BodyPose gains `pub scene: Id` (0: made by the simulation, not by the scene); render slots come from a free list, not id % 4096.
pub enum SimCmd { Spawn { id, body, pose, motion }, Move { id, pose }, Remove { id }, Spring { id, at, m3_s }, SpringOff { id }, Gas { id, .. }, GasOff { id } }
impl SimHandle { pub fn ask<R: Send + 'static>(&self, f: impl FnOnce(&mut World) -> R + Send + 'static) -> mpsc::Receiver<R>; pub fn step_once(&self); }
impl Sim { pub fn extract(&mut self); }                                     // publish without stepping
Serialize beside Deserialize on the data.rs types.

A game's main, whole:
    let mut reg = Registry::core();
    alpine::register(&mut reg);
    let mut scene = Scene::open("assets/scenes/alpine/alpine.scene.ron".as_ref(), &reg, &OpenOptions::default())?;
    let crate_id = scene.mint();
    scene.apply(Change::Add(Record::new(crate_id, "crate").part("Transform", "(at: (30120.0, 2.0, 30780.0), on: Ground)").part("Body", "(kind: \"crate\")")))?;
    runtime::run(scene, settings, game)       // or, headless: loop { runtime.frame(&input) }

## Crates

Target, with what each depends on:

crates/voxel-ecs (new leaf, std only). voxel-sim/src/ecs.rs and app.rs moved as they are, with their three tests; plus Id, Ids, entities(), kinds_of(), remove_resource. voxel-sim keeps `pub use voxel_ecs::ecs; pub use voxel_ecs::app;` so every `crate::ecs::` and `voxel_sim::ecs::` path still compiles. None of the four branches in flight touches these two files.

crates/voxel-engine (as it is, minus the test scene; no serde added). Leaves: alpine.rs, alpine_place.rs, alpine_effects.rs, noise.rs, and the include_str! of them in cache.rs:32-40. Gains, inside the files that own the private fields: the region reader and writer, shapes with sequence numbers, patches, dirty regions and the far-cell fix in edit.rs; VoxelModel::from_voxels, Masked and ListLayer in place.rs; MaterialRegistry::id; a cache key that takes its content hash from the caller. It never learns what a scene or an entity is: it keeps taking Effects, Environment, Camera, BodyInstance lists, TreeDescs.

crates/voxel-sim (on voxel-engine, voxel-ecs). Gains Serialize on data.rs; Id in what it publishes; SimCmd, ask(), extract(), step_once(); Control-set systems that reconcile Spring and GasSource by Id (the first users of StepSet::Control). Later takes Breaker, DigJob and Change from voxel-app/src/scene_sim.rs:242-1173: they are the engine's break-the-world service, not the test scene's.

crates/voxel-scene (new; on voxel-ecs, voxel-engine, voxel-sim, serde, ron 0.12). The only crate that knows file formats for text: Layer, Stack, Stage, composition, ids, the canonical writer; the file-side definition types and their conversion to the engine's (names to indices, in one place); Registry and the engine's own registrations; Scene (open, apply, drain, pick, ground, play/stop, save, reload); the bridge that mirrors sim-backed parts by Id and turns snapshots into draw lists (SceneSim::frame and instances() from scene_sim.rs:1257-1500).

crates/voxel-runtime (later; on voxel-scene). The one frame that viewer.rs:950-1061 and main.rs:3069-3119 both write today, with a swapchain or an offscreen target; the pacing code moved untouched; governor; input state; the fan-out of drained changes to streamer.rebuild, renderer.note_changed_box and the simulation.

crates/alpine (new content crate; on voxel-engine, voxel-scene). alpine.rs, alpine_place.rs, noise.rs; alpine_effects.rs becomes its authoring tool (emit: the spawn search, the shore search, the storm's placing, writing setting.layer.ron); `pub fn register(&mut Registry)` for "alpine:ground", "alpine:boulders", "alpine:forest", "alpine:trees", "alpine:shore-view"; its own FINGERPRINT (include_str! of its own files); its alpine-only checks (--probe, the shore and level-ground finders of lake_test and sheet_truth). assets/scenes/alpine/ holds the five files.

crates/voxel-app (bin `voxel`, name and flags unchanged for tools/measure). main() becomes: flags, registry, Scene::open, then viewer or headless. viewer.rs keeps the test viewer's keys, tour player and benchmark, and registers "viewer:flight". mimalloc stays the bin's choice.

Tests that lean on alpine from inside the engine (place.rs:1958, 1992, 2053) and the sim (tests.rs:361) get a twenty-line content of their own (a flat ground, two box models, three materials).

## Identity

Entities. An Id is a u64 that is never reused; it is the only thing a file, a save, a command to the simulation or a snapshot ever carries. An Entity (slot and generation) stays inside one World. Three ways to get an Id, one space: (1) the editor and running code mint one (Scene::mint: a per-scene salt and a counter through a mixer, so headless runs repeat), written in a file as '#' and 13 base-32 characters; (2) a person writes a label ("storm.cloud") and its Id is the 64-bit FNV-1a of the label; the label is kept so the file is written back as it was read; (3) a record made by registered code gets hash(maker, key), so it is the same id at every open and a stronger layer can override or mask it. Two definitions of one id in one layer are an error; the same id in a stronger layer is an override. The display name is a separate field, free to change, never a key. References between entities (Joint.a, a camera's target later) are Ids in the same string form, and may be unresolved while their target is not loaded.

Assets (models, body kinds, soft kinds, gases, particle kinds, effects) are named strings, by convention pack:path ("alpine:tree/larch/07/c", "yard:crate"; today's bare physics names like "crate" stay valid). The name is declared in a table of a layer, not derived from a file path, so moving a .lvm touches one line, and a stronger layer that defines the same name replaces it: a mod's retexture or a variant's lighter crate needs no other mechanism. A model set made by code names its members in a fixed order; a placement layer lists sets and single names, and that list's order is the prefab numbering.

Materials are names in every file. The byte is pinned in the table (id: 6) because it is baked into built trees, edit chunks and model voxels, and because a compiled generator may be written against it; a generator declares the names and ids it needs when it registers and the loader checks them. Every binary file that holds voxels carries its own small table of local byte to material name and is remapped when read, so a table can change without rewriting packs.

Code. A generator, rule or model maker has a registered name, a version its author raises when its output changes on purpose, and a fingerprint of its own source text. The fingerprint goes into the cache key and nowhere else; the version is recorded in every edit store and save made over it, so a changed generator under stored edits is detected and said.

Things too many to be records. A rule-placed instance is (voxel layer name, corner voxel): exactly what Composed::instance_at and the dig's stood_as already recover, and what `removed` stores. A shape in an edit layer is (layer, seq). A changed voxel is (layer, voxel). A water tile is its integer key with the grid constants written in the file's header.

Voxel layers are keyed by name within a scene. A scene has a name and two hashes: procedural_hash (what decides generated voxels) and authored_rev (everything outside Save layers), which a save records as over_rev.

In memory, after load only: material u8, prefab index (voxel-stack order, then set order), body model number (name order, as data.rs:211-224 has it), effect index (list order), Entity. All are assigned in one function of voxel-scene from the stage, deterministically, and none is ever written.

## The voxel world: layers, edits, regions, saves

THE STACK AND HOW IT IS BUILT. The stage's voxel list, weakest first, becomes: the generator (near instance, and a far instance from the same record when the frame has a far tree); all Placed layers folded into one Composed::over_base(ground, block, place_seed).with(models, placements) in list order, each wrapped in Masked only if something is removed from it; one Edited per authored Edits layer; one Edited for the session on top, always there and empty at open. For alpine that is byte for byte what main.rs:2396-2407 builds today (two AlpineSource instances in place of three: the ground-only one also answers the height queries). The first loader accepts the shape Generator, Placed*, Edits* because that is what the engine is tested for; the file can say more.

WHAT EACH KIND OF LAYER IS ON DISK.
- Generator: one line of text. Nothing generated is ever stored.
- Placed by rule: text (rule name, numbers, model names). Its instances exist nowhere.
- Placed by list: the entities that carry a Placed part, in text. For tens of thousands of props a binary instance table (key, model, voxel corner, later rotation) addressed like rule instances; reserved, not built now.
- Removed instances: text, per layer, a sorted list of corner voxels (24 bytes each). Keep-out volumes: Exclude entities.
- Edits: NAME.edits/ beside the layer file. Shapes are text (in the layer record, or shapes.ron when many): seq, Ball or Box, material name, optional top; f64 geometry must round-trip bit for bit since membership is a float compare (edit.rs:91-96). Changed single voxels are binary packs r.X.Y.Z.lvr, one per 1,024 m cube (level 5 of the layer's own index: 16 x 4^5 voxels).
- .lvr: magic and version; voxel size, chunk 16, sub-block 256; region key; newest shape seq folded in; generator name and version it was made over; content hash; material-name table; a table of (16 m sub-block key, offset, length); then each sub-block deflated on its own: per 1 m chunk a 12-bit key, a flag byte (all voxels changed; all one material), the 512-byte bitmap unless all, one byte if uniform else one byte per changed voxel. The notes' model of this form: 16-260 bytes a block against 650-4,760 in memory; a 2.2 m blast 4 kB, its 96 settled pieces 10 kB.
- Model: .lvm binary (size, block, pivot, material-name table, run-length voxels, deflated) with a hand-kept .import.ron beside it when it came from a .vox or a mesh (source file, palette index to material name).

EDITS: TWO HEIGHTS, ONE TYPE. Authored edit layers sit under the session layer. The simulation's handle (WorldVoxels.edits, Settling, Flow) is the session's, so rubble, digs and run water never touch authored content, authored water counts as the world's own (fluid.rs:186-193 asks whether the edit layer changed the voxel), start-again is clearing one layer, and a save is small. An authored layer marked ground: true answers grounded() for what it puts in, so a sculpted bank is ground and not a thing that falls when undermined.

A FAULT TO FIX BEFORE ANY EDIT IS STORED. Edited::sample_block ignores single voxels for cells wider than 16 (edit.rs:998-1010) while classify says Mixed, which breaks the rule of source.rs:168-175; the streamer unlinks such a block and, since keeps_from is read once and is i64::MAX here (stream.rs:2337, place.rs:559), never looks again. Fix inside edit.rs: keep, beside the index of blocks that hold a change, the blocks that hold something put in, and fill a coarse cell that holds one. That is the layer's own stated rule (edit.rs:13-16), costs the streamer nothing, and at the distance such a cell is drawn it is about a pixel. Removals stay unseen in coarse cells unless they are shapes, as now.

THE HYBRID CASE: a hamlet in the alpine valley is one more layer file (areas/hamlet.layer.ron) listed by the scene or by a variant of it. It holds: an Exclude entity, a box naming "forest" and "boulders" (Masked drops their placements inside it and thins their far stand by the covered share); its models (.lvm); a list layer "hamlet.props" and the Placed entities for houses and fences (placed models get every coarser view from ModelLod, so they read from far); an Edits layer "hamlet.ground", ground: true, with shapes for the terrace and the cellar pits and a region pack for fine work; its emitters, springs, lights. Nothing of the valley is copied. Built things are meant to end as models: the editor's bake turns a box of an authored edit layer into a .lvm and a placement and removes the voxels (a village is 200-450 MB as edits in memory and 1-3 MB as eight models placed, by the notes' model). What I do not offer yet: a placed model that carves (a 'make this air' voxel value in models), and sculpting by height patches at kilometre scale; a hand-sculpted square kilometre as changed voxels is about 190 MB on disk and does not fit in memory, and no file format cures that.

WHEN THE GROUND CHANGES UNDER STORED EDITS. Every edit store and save records the generator's name and version. On a mismatch the scene still opens (edits are absolute voxels and still apply), says so once with both versions, and the editor shows the layer as standing on other ground. Entities that carry on: Ground follow the new ground; pinned heights and voxel edits do not. No re-anchoring is attempted.

HUGE WORLDS: WHAT IS PARTITIONED AND HOW. The generator and the rules cost nothing on disk at any size. Changed voxels: by 1,024 m region file, 16 m sub-blocks inside, each readable alone; a pack's header and table are a few kB and say where anything is without its voxels. First version: an edit layer is read whole at open (off the lock, one insert per region, then the boxes rebuilt nearest first). When a scene outgrows that, sub-blocks are read ahead of the camera within the ring where cells are a metre or finer and a late arrival is laid in and rebuilt; the format does not change. Entities: by layer file; an entry in `layers` may carry bounds so an area's records can be left unread until near (reserved; the first loader reads all). Water tiles: by 64 m tile in one file with a table. A report per layer and region of bytes on disk and in memory, with a budget warning, so the edit store never ends as a silent cap.
One scene is one near cube of 65.5 km with the far tree around it. The far tree is built from the generator alone: placed and edited content is not in it, and rays hand over to it at about 18 km at 1440p. So what is hand-built shows to the hand-over and is the untouched ground beyond. Curing that is engine work (a far overlay fed from shapes and model outlines), not format work, and the layers already say everything it would need.

THE CACHE AND ITS KEY. key = hash(engine_fingerprint, tree format, frame, the material table's baked fields (id, albedo, the four flags), and for the generator and each rule layer in order: name, fingerprint, canonical parameter text, model names and their hashes; then the build parameters: anchor, generation angle, depth). List placements and every edit layer are NOT in it: the cached tree is the procedural world, built from Scene::procedural(), and hand placements and edits are laid in after load by Streamer::rebuild of their boxes. So saving a scene or a game never costs the 40-second build or rewrites 579 MB, and the background build after a quick start can no longer bake a dig into the cache (it is handed the Edited today, main.rs:2412-2418). Files are .cache/SCENE.near_HASH.lvw and .far_, the last two per scene and tree. Adding a model to a scene's table changes the key once.

A VARIANT, A MOD. alpine-bare.scene.ron in full: `(format: 1, name: "alpine-bare", role: Variant, layers: ["alpine.scene.ron"], mask: (voxels: ["forest"]))`. A mod is a layer the game lists above the scene: new models, a rule, overrides of materials by name, more entities.

A SAVE GAME is the session layer written to a folder, over a named scene (the yard's is shown with the second scene):
- save.layer.ron (text): over_rev, engine and generator versions, the clocks (scene seconds and step count), removed instances, entity overrides (a body that moved: Transform and Motion), entities made in play (with minted ids; a broken-off piece carries its grid of at most 512 voxels inline), masks for authored things that are gone, the player's view.
- session.edits/ (shapes and region packs): digs, settled rubble, poured and run liquid.
- water.lvt (binary): each wet or taken sheet tile's key, depths as u16 millimetres, held and cut bitmaps, the books; no flux (a wave in flight is still water after a load).
- liquid.lvf (binary): the liquid's fed map by region, the made count, floods naming their shape by seq.
Never saved: gas grids, live particles, contact impulses, the physics chunk cache, lighting and picture history. Saving: pause, wait until nothing is afoot (Edited::afoot) and no fallen tree is being written, ask the simulation for its bodies, write to temporary files, rename. Loading: open the stack with the save on top; the cached tree is the authored world's; the session packs go in before the streamer starts and their boxes are rebuilt nearest first; entities spawn; the simulation is told of each loaded box as Change::apply tells it of a dig; tiles restored. A felled tree is a removed corner and a body (about 80 bytes) once digs remove instances by mask; until then it is its voxels in the session pack (about 80 kB), which is also correct.

## What an editor does

List. Scene::list() gives every record of the stage: id, name, tags, part names, the layer that defines it, whether code made it. Voxel layers, assets and materials are their own short lists from the stage. A rule layer is one row; its million trees are never rows. The stack's layers are the editor's layer panel, with one of them the target that changes are written to.

Select and pick. Scene::pick marches the top Edited (what Breaker::look does, scene_sim.rs:480-501, with a caller's choice of what a ray passes through: an editor hits what is drawn, a game may pass foliage). A voxel hit is then asked of the placement layers (which placement reaches this voxel: Composed has the list for the square already) and answers Instance { layer, model, corner } with the entity id when it is hand-placed; bodies are tested against the last snapshot's boxes and grids and answer their Id; entities with no voxels (emitter, zone, cloud, view, spring) are picked by a ball or box their part gives. Done on a click, never per frame. Picking a rule's tree gives (layer, corner): 'make it mine' is one Group change: Instances { gone: true } for that corner plus Add of a Placed entity with the same model and place.

Move. apply(Set { id, "Transform", .. }). The part's `touched` says who must hear: an Emitter, zone or wind zone bumps the effects version; a Cloud or the Sun asks for a cloud bake, which the runtime does outside a frame (renderer.rs:962-986 waits for the device); a Placed entity gives its old and new boxes; a Body becomes a Move command to the simulation; a Spring or GasSource a command by Id; an Exclude its old and new boxes. The runtime drains these once a frame.

Edit a field. The inspector reads get(id, part), the part's RON text, and writes it back whole with apply(Set). The registered kind parses it strictly (unknown field: an error shown, nothing applied). No reflection: field names and types are what serde already has; range and unit hints can be a small optional table per kind when the editor's UI exists. Renaming is Rename; it never changes the id.

Undo and redo. apply returns the inverse change; the editor keeps two stacks of them. For voxels the inverse is an EditPatch: what the layer said of the box before (EditLayer::capture) restored by EditLayer::restore, which returns the box to rebuild. Brushes write the target authored layer directly; they do not go through Breaker::dig, whose thrown bodies and settled rubble are play, not edits.

Save and load. save() rewrites each dirty machine-written layer canonically (sorted by id, defaults left out, fixed number form) to a temporary file and renames it; each dirty edit region likewise. Files kept by hand (role Defs) are never rewritten: a change the editor makes to something they define goes into a stronger written layer as an override, which is the same mechanism as everything else and keeps their comments. A file that cannot be read is renamed aside and reported, never overwritten. Load is Scene::open.

Play and stop. play(): the target becomes a fresh session layer; the simulation is built from the stage and started; the session Edited is already on top and empty. Everything play does lands in that layer, that Edited and the simulation. stop(): the simulation is dropped; EditLayer::clear on the session returns the boxes it touched and they are rebuilt; session-made entities are removed and overridden ones re-read from the stage; the view is restored. No copy of the world, no reload, and exact by construction. save_game() at any moment writes that same layer out.

Hot reload. The app polls file times about once a second off the frame; reload(file) re-reads one layer, composes, and compares the two stages record by record. Each difference has a known price: nothing (an effect's numbers: the table is rewritten to the GPU every frame as it is); a re-upload (a material's look, the sun and air, an emitter or zone); a box rebuilt (a placement, a shape, a removed instance); a cloud bake; or NeedsReopen with the reason (generator parameters, a model's voxels, a material's flags or id, the frame). Reopening under a living window is the runtime's job later; the answer is honest now.

Generated records. What code made (alpine's eighth tour stop; a procedural game's villages) is listed with that mark. Moving it writes an override into the target layer; deleting it writes a mask. Bake replaces a `made` entry by the records it makes.

## Later features

Free placement at any position and angle. The file already carries it: Placed entities have a Transform with rot and scale (the yard's east wall is turned in its file today). What lands is engine work behind the same record: ListLayer (insert, move, remove under readers, boxes returned, memos keyed by instance and generation; the Scatter memo keyed by seed alone, place.rs:1553-1571, is fixed with it); the 24 axis orientations as further shared prefabs on the block grid; any other angle resampled once into a VoxelModel of its own (cached by model hash and rotation) so it has the same coarse views as everything else; small moving things stay bodies. Removed instances and Exclude arrive with it, and the felled tree becomes a mask and a body.

.vox and voxelised meshes. An importer is a tool that writes a .lvm (run-length voxels with a material-name table) and keeps a hand-edited .import.ron beside it (source file, palette index or colour to material name; a colour with no mapping is an error naming it, since the table is 255 a scene). The scene sees one more line in `models: { "town:well": File("models/well.lvm") }`. The same asset serves a Placed entity (ModelLod makes its far views) and a Body (`Body: (model: "town:well")`: VoxelShape derives mass and shell from the same bytes).

Mesh characters that are not voxels. One more asset table (`meshes: { "hero": File("hero.glb") }`, glTF as the import format: metres, +Y up, quaternions, which Transform already matches) and one more part (`Mesh: (mesh: "hero", clip: "idle")`). Drawn in the overlay pass where bodies are, positions published as previous and current like BodyPose so 250 fps is smooth over a 60 Hz step. No change to layers, ids or saves.

Local lights. `Light: (color, intensity, radius_m)` on any entity with a Transform (the yard's lantern is in its file already and is kept unread until the kind is registered), and `emission` on materials, which the table and the GPU record already have. The scene hands the renderer the nearest N by the active view, chosen when the view has moved some metres, not per frame.

UI. A screen is a document of the same grammar: records with ids, names and parts (Panel, Text, Image, anchors), layered the same way, so a theme or a mod's HUD is a stronger layer and the editor lists and edits it with the same three verbs. It is drawn in the existing overlay pass and costs nothing when nothing changed. It is not placed in world scenes; a world entity that shows something on screen (a name over a head) carries a part that names a screen record.

Audio. `sounds:` asset table and a `Sound: (clip, gain, radius_m, looped)` part; the listener is the active View. One-shot sounds are commands like particle bursts and are never saved.

Characters. `Character: (height_m, radius_m, speed..)` is a sim-backed part like Body (a controller in StepSet::Control against the same WorldVoxels), with `Mesh` for how it is drawn and Motion saved by saves. Spawners for a procedural game are `made` entries.

Time of day, more than one liquid, navigation, triggers: each is a part or a role name. None needs a new file kind.

## Cost

Per frame: nothing new. The renderer is handed the same Effects, Environment, Camera, body, gas and sheet lists as today; the scene's document and its entity world are not walked. Scene::drain is a check of an empty Vec on a frame where nothing was changed. Effects, the environment and the placement list are rebuilt only inside apply(), on the frame a change is made, and a cloud bake only when a cloud or the sun changed. The snapshot grows by 8 bytes a body (its Id). Following emitters already move by Emitter::place in the particle pass.

Per step: the Spring and GasSource reconcilers run only when a command arrived. The snapshot-to-draw-list code moves crates and loses its per-body environment lookup (scene_sim.rs:1283).

Per source query, which is where a stack could cost (classify is asked hundreds of millions of times in a build, alpine.rs:984-986): the alpine stack is the same objects in the same order as today, so nothing. A scene with an authored edit layer has one more Edited under the session: one atomic load per call while it is empty of changes near the query, a read lock and an index lookup where it is not. Masked exists only on a layer that has removals. Both are for scenes that use them and both are to be timed before they are relied on; neither is on the alpine path.

At load: parsing and composing about 45 kB of RON, resolving names, spawning some thirty entities and finding about twenty heights: milliseconds, against a 0.5 s cache read and a few seconds of tree models that are there today. A save adds reading its packs (a session of thirty blasts is under a megabyte) and rebuilding their boxes, spread nearest first because rebuilds go ahead of all other streaming.

On disk: the alpine scene is five text files, about 45 kB. No generated ground is ever stored. The cache is as large as now and is no longer invalidated by saving anything.

At save: writing the dirty text layers and dirty region packs; a save game also one question to the simulation for its bodies. Neither happens on the render thread's time unless asked to.

## Steps

### 1. 0. Baseline; let the four branches land

No change to main.rs, viewer.rs or scene_sim.rs until smoke/own-layer, water/lake-in-motion, water/meets-physics and fix/midair-freeze are merged (TODO.md:6-10). Meanwhile only new crates and files. Record what later steps are held to, for seed 1337 at depth 10: LV_WORLD_HASH of a fresh near and far build; a still with effects and one with --no-effects --no-stream; the headless flight --path bench:40@300 --frames 3600; the counts printed by --blast-test, --hang-test, --spring-test and --lake-test.

**Check:** The baseline is written down beside the notes. All GPU runs headless, after checking nvidia-smi for the user's own viewer, which is never killed.

### 2. 1. voxel-ecs: the ECS as a leaf crate, with identity

Move ecs.rs and app.rs to crates/voxel-ecs unchanged and re-export them from voxel-sim. Add Id, Ids, spawn_id, by_id, entities(), kinds_of(), remove_resource; make Storage::insert crate-private; name the kind in get/get_mut panics.

**Check:** cargo test for voxel-sim: its 93 tests and the 3 ECS tests pass with no test edited. New unit tests: an Id survives despawn and respawn of its slot without resolving to the new entity; entities() lists exactly what was spawned. No behaviour of any binary changes.

### 3. 2. voxel-scene: the document, composition and registry, wired to nothing

Layer, Record, Stack, Stage; reading and the canonical writer; the three composition rules; ids (labels, minted, derived); limit checks; Registry with the engine's own entries. No engine object is built yet.

**Check:** Unit tests, no GPU: every file of this design parses, and write-then-read is a fixed point; any f64 goes through the writer and back bit for bit (property test); override, mask and append behave as stated, including a two-line variant that masks 'forest'; a duplicate id, an unknown field and a third cloud are each an error that names the file and the thing; a part of an unregistered kind is written back byte for byte.

### 4. 3. Emit the alpine scene from today's code and prove it equal

A flag in the existing binary (voxel --emit-scene DIR) that, after main() has built materials, effects, tour, environment and spawn as it does now, writes the five files with every height resolved by the same calls the code makes today (so `on:` disappears from the emitted file and the eighth tour stop is a plain record). A second flag (--check-scene) reads the files back through Stack and Stage into Effects, Vec<TourStop>, MaterialRegistry, PhysicsDefs, Environment and spawn.

**Check:** The values built from the files equal the values built by code: Debug text of Effects, the tour and PhysicsDefs identical; the GPU material table identical byte for byte; sun direction and spawn identical as f32. The emitted files are committed and differ from the ones in this design only where a height was found.

### 5. 4. Scene::open replaces the hand assembly; a second scene opens in the same binary

main.rs:2249-2537 and 2600-2614 become one Scene::open with alpine registered by name (its files still where they are). ViewerConfig takes tour, effects, materials, env, spawn and ground from the scene; mat::WATER and mat::ROCK in viewer.rs and main.rs become role and extra lookups. The cache key comes from the stage. Flags that described the scene become overrides: --seed overrides the generator and warns that the setting was made for 1337; --no-forest, --no-placed, --scene-forest and --no-effects are masks. --scene FILE. assets/scenes/yard is added.

**Check:** LV_WORLD_HASH of fresh near and far builds equals the baseline. --stream-test with --edit-test passes and tools/measure/lod_truth.sh is unchanged. The two stills compare with --diff at tolerance 0. The headless flight is within noise over two or more interleaved runs. The four simulation tests print the baseline counts. grep for 'alpine' in voxel-app finds the registration and the default path only. The yard opens, renders a still that shows its walls and pond, and passes --stream-test.

### 6. 5. The simulation built from the scene; sim-backed parts mirrored by id

Scene::simulation() replaces build + settling + Breaker::new at their seven sites with one construction from the stage (plugins by name in the listed order, sky from Sun and Wind by the formula now in main.rs:2605-2614). Body, Joint, Soft, Spring and GasSource parts become SimCmds; the snapshot carries Id; render slots from a free list. SimHandle::ask, Sim::extract, step_once.

**Check:** PhysicsDefs from the stage equals PhysicsDefs parsed from assets/physics.ron (already proven in step 3). --blast-test, --hang-test, --spring-test, --lake-test give the baseline counts; cargo test for voxel-sim. In the yard, stepped by hand: the crate hangs at rest on its spring after 240 steps within a centimetre of the same place on every run, and the pond spring's tile is wet.

### 7. 6. Edit layers on disk, the far-cell fault fixed, the session layer, save and load

First the fault of edit.rs:998-1010 with its own test. Then in edit.rs: region packs, shapes with seq, dirty regions, capture/restore, clear. In voxel-scene: authored Edits layers under an always-present session layer; the simulation handed the session; save_game and opening a save; the cache built from Scene::procedural().

**Check:** The fault: voxels put 40 m above the ground, camera taken 6 km off and back, streamed tree equals a fresh build (--stream-test --edit-test extended so); lod_truth.sh. Unit: a layer written to packs and read into an empty layer answers get() the same for every changed voxel and lays the same shapes in the same order. Headless: several digs, let settle, render; save; reopen from the save; render the same pose: --diff at tolerance 0. The .lvw files' times are unchanged by a save. LV_WORLD_HASH of the scene without a session equals the baseline.

### 8. 7. Scene::apply and the change bus; undo; play and stop; one frame for window and headless

Change and its inverses; drain() and the one fan-out to streamer.rebuild, note_changed_box and the simulation in place of the ten hand-wired sites (scene_sim.rs:265-279 and its callers). The frame of viewer.rs:950-1061 and main.rs:3069-3119 becomes one function with two targets; the present and pacing code moves untouched. play() and stop().

**Check:** For each kind of change: apply then apply the inverse leaves the stage hash and, for voxels, the rebuilt tree equal to before (--stream-test against a fresh build). play, ten blasts, stop: a still equals the still before play at tolerance 0 and the session layer is empty. The windowed benchmark before and after, interleaved, two or more runs each, on the user's say-so since it opens a window; headless flight and stills otherwise. BENCH and the other log lines the scripts cut are unchanged.

### 9. 8. The test scene leaves the engine crate

alpine.rs, alpine_place.rs, alpine_effects.rs and noise.rs move to crates/alpine with register() and their own fingerprint; cache.rs keeps engine files only; the four tests that used alpine from inside the engine and the simulation get a small content of their own.

**Check:** LV_WORLD_HASH equals the baseline (one rebuild is expected since the key's fingerprint changes; the old cache files are dropped by the keep-two rule). cargo tree shows voxel-engine and voxel-sim with no path to alpine. All tests pass; --stream-test with --edit-test; lod_truth.sh.

### 10. 9. Placements that can change: list layers, removed instances, keep-out volumes

ListLayer in place of PlacementList (fixed order, x-z index, insert and remove returning boxes); Masked; `removed` and Exclude compiled into it; memos keyed by instance and generation, including Scatter's. A dig that fells a rule's tree records a removed corner instead of erasing its voxels. This is the door to free placement, the next item in the user's order.

**Check:** A full build's time is within noise of the baseline with no masks present. Moving a placed wall in the yard and rebuilding its old and new boxes gives the tree a fresh build gives. --hang-test counts as baseline; a save after felling one tree holds no voxel pack for it. With a keep-out box in the forest: no tree inside it near or in the 1-4 m rings, by lod_truth.sh over that pose.

## Not doing

- No composition beyond add, override and mask: no inheritance between records, no variant sets, no field-level patches yet (an override restates one whole component or one whole record). The file shape leaves room for a patch form if whole components prove too coarse.
- No expression language and no formulas in files. The only thing found at open is a height (`on: Ground | Water | Surface`); everything else is a number, or code registered by name with numbers.
- No reflection system and no derive macro of our own. serde, a registry of kinds by name, and each component kept as its own RON text.
- No storing of generated terrain, ever, and no .lvw as a scene or a save: it is a tree cut for one camera position and resolution.
- No authored structures of any size kept as changed voxels as the intended end state: they are baked to models and placed. The edit layers are for sculpting, digging and what play does.
- No entity per tree, per water column, per gas cell, per particle or per changed voxel. The rule, the layer, the tile map and the emitter are what is listed.
- No sharing of one World between the render thread and the simulation, and no lock a frame could wait on.
- No serde in voxel-engine and no change to what the renderer takes. Text formats live in voxel-scene; binary voxel formats live beside the private fields they read.
- No tool rewrites a hand-kept definitions file. An editor's change to something such a file defines is an override in a written layer above it.
- No spatial streaming of entities, no region grid for them, no one-file-per-entity now. An entry in `layers` can carry bounds later; ids and soft references already allow it.
- No paging of edit layers in the first version: a layer is read whole. The region format is the one paging will use.
- No authored content in the far tree and no rotation honoured in the tree in this piece of work; both are stated in files and reports, not hidden.
- No byte-identical cache keys across the change. The world hash is the proof of sameness; one rebuild is the price of a key that comes from the scene.
- No viewer tools, key bindings, resolution, trace share, governor floor, light budget, quick start or cache policy in a scene. What the test viewer needs by name rides in `extra`.
- No more than one world frame per scene and no origin rebasing. A planet is a scene.

## Risks

- I ran nothing. Sizes, times and distances here are the notes' or the code comments'; the spawn point is from run logs in the scratchpad, to the metre only. Step 3 exists so that no number in the alpine files is mine.
- RON details: RawValue exists in ron 0.12.2 (src/value/raw.rs) but must not sit inside flattened or untagged types, which is why components are under an explicit `parts` map. Still to prove in step 2: exact f64 round trip through the writer, a canonical form stable enough for small diffs with PrettyConfig, and that `#![enable(implicit_some)]` behaves with RawValue fields. Fallback: a writer of our own for the two machine-written file kinds.
- Whole-component override may be too coarse for mods that want to change one number of a large component; they must restate it and will drift from the base. Accepted for now; a patch form is the remedy.
- The far-cell fix changes how single added voxels look between 5 and 18 km (a cell of 4 m where there was nothing). On a hillside of settled rubble that could read as speckle. It needs a picture before it is kept; the alternative (answer kept_empty from the layer's index) costs the streamer a look through empty slots, which is the kind of work that made detail arrive late at speed before (place.rs:536-541).
- A second Edited under the session and a Masked wrapper are unmeasured on the build's hot path. They are off the alpine path by construction, but a scene with authored edits pays them; time a build of the yard and of alpine with an empty authored layer before the hybrid case is promised.
- Opening a large save queues many rebuilds, and rebuilds go ahead of all streaming. Nearest first and a cap per frame are planned; the cost for thousands of boxes is not known.
- Saved removals of rule instances and stored edits depend on the generator giving the same voxels and the same corners for the same name, version and numbers. Terrain and tree code use libm (alpine.rs:480-551); bit-equality across machines and compilers is not established. On one machine it holds; a save carried to another may show a tree that was felled.
- The version an author must raise by hand when a generator's output changes will be forgotten sometimes. The fingerprint catches it for the cache; for edits and saves a forgotten bump means no warning. A check in the content crate's tests (a world hash of a small fixed box per version) closes it.
- Label ids are 64-bit hashes of what a person typed: a collision is unlikely and is an error at load, not a silent merge; a duplicate label in two layers is read as an override, which is the design but will surprise someone once.
- Process-wide state stands in the way of opening two scenes or reopening one: the tree models' OnceLock, Scatter's memo keyed by seed alone (place.rs:1553-1571), BUILD_STOP and the call counters (world.rs:948-953), exit(2) in cached_world. Harmless for step 4 (one scene per process); must be gone before hot reopen and before the editor holds two scenes.
- Emitter state in the particle renderer is kept by position in the list (particles.rs:697-700). With emitters ordered by id and rebuilt on change, adding one in the middle hands its neighbours' state on. A key per emitter fixes it and is needed before an editor adds emitters live.
- Entity text does not scale to hundreds of thousands of hand placements; the binary instance table is reserved, not built. A city of props placed one by one would hit this first.
- Four branches still edit main.rs, viewer.rs, scene_sim.rs and runner.rs; steps 4, 5 and 7 conflict with them if started early. Steps 1 to 3 do not.
- Scope: `made`, `on`, `roles` and `extra` are each one small thing that answers a named gap. Each further convenience of that sort should have to argue for itself.

## Questions for the user

- Should the alpine scene's storm, emitters, bookmarks and tour be fixed things in the world that you can select and drag in an editor, written for seed 1337? I recommend yes. The price: --seed stops moving them with the spawn; another seed becomes a variant of the scene that names its own setting, and --pos no longer moves the storm.
- What must a saved game hold in its first version? I recommend: dug and settled voxels, removed trees, every body with its motion (broken pieces with their small grids), joints, cloths, springs, standing and taken water without its waves, the view and the clocks; and not smoke or particles. The alternative of waiting for everything to settle before a save is simpler and makes saving during a blast impossible.
- Is it acceptable for now that hand-built places are seen only to about 18 km (beyond that the far tree shows the untouched ground), and that things built voxel by voxel rather than as placed models coarsen to 4 m cells beyond about 5 km? I recommend accepting both for this work and treating landmarks as placed models; the cure for the first is engine work that can follow free placement.
- Is one scene one 65 km world with the far view around it, with a space game made of a scene per planet and a large map made of one scene? I recommend yes; it keeps every position in a file a plain number.
- The world cache with more than one scene: keep the last two builds per scene (about 1.9 GB for alpine alone at today's sizes, more for each further large scene), or the last two overall so that switching scenes costs a rebuild? Given your wish for a small footprint I recommend two overall, never evicting the scene that is open.
- Do you want the definition files (materials, body and gas kinds, effects) kept by hand with their comments and never rewritten by the editor, as designed, with the editor's changes going into a layer above them? The alternative is that the editor owns every file and comments are lost on its first save.