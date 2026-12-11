# The scene format and the entity model

**Status: proposed (2026-12-10). Nothing of it is built.** Steps 0-2 do not depend on the questions at the end; they are asked before step 3.

**Revised the same day, after the user's answer to question 1: a scene has no size.** "I don't want 65km world limits at first ... something like minecraft type world terrain for a massive, massive map, but specific human-authored settlements/parts of the game." What that changes is in one place, [The world has no edge](#the-world-has-no-edge), with a new step 4b and additions to steps 6, 11, 12 and 13. The rest of the design stood on absolute positions already and is as it was.

How it was arrived at: six readings of the code as it stands (`docs/notes/2026-12-scene/*.md`), then three designs from three angles - the scene as a stack of layers, everything authored as an entity, the smallest steps that get there - each judged from three seats (whoever writes the editor in two years; the engine as it runs; a game that is nothing like the test scene), then joined into this one with the faults the judges found answered. The three designs and the judgements are kept in `docs/notes/2026-12-scene/designs/`. The author of the joined design ran nothing: every claim that something stays bit for bit the same is a plan, proved or not by its step's check.

## The design in eleven lines

1. A scene IS a folder of text layer files, weakest first, over binary side files for bulk voxels. A layer says only what it defines and what it changes in the layers under it. A hybrid area, a variant, a mod, a play session and a save game are each one more layer of the same types.
2. Every layer has one grammar with two kinds of row. A definition is keyed by (kind, name): the world frame, a voxel layer, a material, a model, an effect, a body kind, a simulation subsystem. An entity is keyed by an id that is never reused, and carries a name, an optional parent and parts by registered kind name. One registry describes every kind, and one call (apply a Change, get its inverse) edits any of them.
3. Defining and overriding are written differently: `defs` and `entities` define, `over` changes. An id or name defined twice is an error naming both files. An override whose target is gone is reported and never becomes a thing. Overrides are per field.
4. The voxel world is the ordered `layer` definitions: one generator (code the game registers, named with parameters), placement layers (a registered rule, or the list of entities carrying `Placed`), authored edit layers, and always one session edit layer on top. It maps onto what the engine has: source -> Composed -> Edited.
5. The millions of things a rule places are never rows. Each is addressable as (layer, corner voxel), which is enough to pick one, remove one or make one yours.
6. The one idea: the composed description (the stage) is the truth, and everything that runs is derived from it and redone only for what a change touched. That covers the source stack, indices, the scene's ECS world, the simulation's world, the renderer's Effects, Environment and body lists, and the cache key.
7. Two worlds of the engine's own ECS, never sharing memory: the scene's on the main thread and the simulation's on its thread. They are joined by the id: commands go in as data, snapshots come out carrying ids.
8. Authored and run-time are two strengths of the same types. Play pushes a session layer over an empty session edit layer; stop drops both; a save game is that layer written out; undo is the inverse of a Change.
9. The cached tree holds the procedural part only, keyed by a hash of resolved values. Hand placements, masks and edits are laid in after load, so saving never rebuilds the world.
10. A scene has no size. Everything stored is at an absolute place (f64 metres, i64 voxels), and the detailed tree and the far tree are windows the engine moves with the camera. An authored place - a settlement's layer, its edits, its entities - says where it is and is resident only while the camera is near it; the generator answers everywhere else. A map thousands of kilometres across with hand-made places in it is the ordinary case, not an extension.
11. The route is part of the design. The alpine scene first opens through the format with every part made by today's code, with the cache key and world hash unmoved. Then one part at a time becomes data, each move proved by a hash, a count or a picture that must not change.

## The alpine scene in this format

Five text files and no binary: the scene has no authored edits, and its 185 models are made by registered code in a few seconds. This is the form after the step that moves the alpine code out of the engine. Before that step, `layer` holds one row naming today's whole stack (see the steps).

Conventions for every file:
- Plain RON as ron 0.12.3 reads it, with no extensions, so an Option is written `Some(..)`. A part's text is parsed on its own with default options (ron-0.12.2/src/value/raw.rs:126-128), so an extension in the file header would not reach it.
- Positions are f64 metres in the world's own space, y up. Rotations are degrees.
- A field left out has its kind's default.
- Heights marked /*H*/ come out of the terrain and I ran nothing, so they are stand-ins of the right size. `voxel --author alpine` writes the real ones with the same calls and the same f32/f64 arithmetic as today (main.rs:2289; alpine_effects.rs:29-31), and a test holds the file equal to its output.
- Spawn x and z (30128, 30788) are from the logged 'auto spawn' line that two of the three designs cite; I did not see the logs myself.

```ron
// ===== assets/scenes/alpine/alpine.scene.ron =====   the root: strongest. Machine-written, canonical.
(
    format: 1,
    name: "alpine",
    role: Scene,
    needs: ["alpine"],                       // packs whose registered code is named below
    layers: [                                // weaker layers, weakest first
        File("materials.defs.ron"),
        File("../../lib/kinds.defs.ron"),
        File("effects.defs.ron"),
        File("setting.layer.ron"),
    ],
    defs: {
        // The windows, not the world: the detailed one is 4^10 voxels of 6.25 cm = 65,536 m a
        // side, the far one the same generator at 16 m, 4^9 units = 4,194,304 m. The engine moves
        // both with the camera. The world has no size; a scene that wants an edge says `bounds`.
        "world": {
            "main": (voxel_m: 0.0625, depth: 10, block: 16, place_seed: 20902 /*0x51A6*/,
                     far: Some((voxel_m: 16.0, depth: 9))),
        },
        "model": {
            // five: alpine:boulder/0 .. /4
            "alpine:boulder": (from: Made(by: "alpine:boulders", with: (count: 5))),
            // 180: alpine:tree/<spruce|larch|arolla>/<00..14>/<a..d>. Not seeded and not
            // parameterised: the maker takes no numbers because the code has none to give
            "alpine:tree": (from: Made(by: "alpine:trees", with: ())),
        },
        // The voxel stack, weakest first. Prefab numbers follow this order (boulders 0-4,
        // trees 5-184, as today). The session edit layer is not written: every opened scene has one.
        "layer": {
            "ground": (is: Generator(kind: "alpine:ground", with: (seed: 1337, water_level_m: 1152.0))),
            "boulders": (is: Placed(models: ["alpine:boulder"], by: Rule(kind: "alpine:boulders", with: (
                seed: 45085 /*0xB01D*/, plot: 6, sunk: 6, whole_blocks: false,
                // chance in a plot = (base + high*h*h) * (1 - forest)^2, h = clamp((ground - from_m)/over_m, 0, 1);
                // none within dry_m of the water (alpine_place.rs:160-169)
                base: 0.03, high: 0.22, from_m: 1250.0, over_m: 700.0, dry_m: 0.5,
            )))),
            "forest": (is: Placed(models: ["alpine:tree"], by: Rule(kind: "alpine:forest", with: ()))),
        },
        // Subsystems are switched by being named; the engine keeps their order.
        "sim": {
            "physics": (tick_hz: 60.0, substeps: 4, gravity: (0.0, -9.81, 0.0)),
            "soft":    (),
            "gases":   (steps_hz: 30.0),
            "rubble":  (after_s: 1.0, most_a_step: 8),
            "liquids": (steps_hz: 30.0, most_a_step: 4096, most_made: 2097152),
            "sheets":  (),
        },
        "role": { "sheet-liquid": (material: "water") },
    },
    // not the engine's: kept as written and handed to whoever asks for the key
    extra: {
        "viewer": (build: "rock", pour: "water",
                   dig: (flash: "blast flash", fire: "blast fire", bits: "rubble ", lumps: "debris ", smoke: "smoke", dust: "dust")),
    },
)

// ===== assets/scenes/alpine/materials.defs.ron =====   kept by hand; no tool rewrites it
// id: the byte in a voxel. Pinned: "alpine:ground" is compiled against these and says so when it registers.
// look: Solid | Foliage | Hard | Clear (vary: per-voxel jitter, drift: metre-scale tint).
// matter: Solid(density kg/m3, friction, restitution) | Liquid(density) | Nothing.
//   Left out: Liquid(1000) if clear, Nothing if it sways, else Solid(1500, 0.6, 0.05).
(
    format: 1, name: "alpine/materials", role: Defs,
    defs: { "material": {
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
    } },
)

// ===== assets/lib/kinds.defs.ron =====   kept by hand; shared by scenes (what assets/physics.ron holds, less its materials and rates)
// Shapes in voxels: Box(x, y, z), Ball(radius). A kind whose material a scene lacks is reported and left out.
(
    format: 1, name: "lib/kinds", role: Defs,
    defs: {
        "body": {
            "crate":   (shape: Box(12, 12, 12), material: "bark"),
            "plank":   (shape: Box(40, 3, 8),   material: "bark"),
            "log":     (shape: Box(8, 8, 36),   material: "bark"),
            "boulder": (shape: Ball(7.5),       material: "rock"),
            "stone":   (shape: Ball(3.5),       material: "stone"),
            "slab":    (shape: Box(24, 5, 16),  material: "stone"),
            "tile":    (shape: Box(4, 1, 4),    material: "snow"),
            "block":   (shape: Box(4, 4, 4),    material: "moss"),
        },
        "soft": {
            "cloth": (piece: "tile",  mass: 0.4, stretch: 0.000001, shear: 0.00002, bend: 0.002, damping: 0.4, friction: 0.6),
            "jelly": (piece: "block", mass: 2.0, stretch: 0.00002,  shear: 0.00004, bend: 0.0,   damping: 0.6, friction: 0.7),
        },
        "gas": {
            "smoke": (rise: 4.5, settle: -0.4, spread: 0.35, press: 1.6, swirl: 0.9, drift: 1.0, fade: 0.07, cool: 0.35, colour: (0.17, 0.16, 0.15), thick: 1.2),
            "dust":  (rise: 2.2, settle: 0.5,  spread: 0.5,  press: 1.2, swirl: 0.6, drift: 1.0, fade: 0.16, cool: 1.4,  colour: (0.46, 0.39, 0.30), thick: 0.8),
            "steam": (rise: 2.5, settle: -0.8, spread: 0.9,  press: 0.8, swirl: 0.7, drift: 1.0, fade: 0.45, cool: 0.2,  colour: (0.86, 0.87, 0.90), thick: 0.5),
        },
    },
)

// ===== assets/scenes/alpine/effects.defs.ron =====   kept by hand. Order as written is the GPU table's order (32 at most).
// A field left out has the value of ParticleEffect::default(). on_hit names an effect.
(
    format: 1, name: "alpine/effects", role: Defs,
    defs: {
        "particle": {
            "rain": (color: (0.86, 0.92, 1.0, 0.75), width_m: 0.02, streak_s: 0.05, velocity: (2.6, -9.5, 1.5), density: 0.55, range_m: 44.0, near_m: 2.5, glow: 0.7, lands: true,
                     splash: Some((color: (0.9, 0.95, 1.0, 0.85), size_m: 0.22, time_s: 0.2, water_size_m: 0.55, water_time_s: 0.7))),
            "rain, from afar": (color: (0.80, 0.86, 0.96, 0.5), width_m: 0.075, streak_s: 0.22, velocity: (2.6, -9.5, 1.5), density: 0.0065, range_m: 1800.0, near_m: 110.0, min_width_px: 1.0, glow: 0.6, lands: true),
        },
        "effect": {
            "storm leaves": (shape: Box(30.0, 3.0, 30.0), snap: Foliage, snap_reach_m: 70.0, rate: 11000.0, gusts: 0.4, clear_s: 0.4, rest_s: 3.0, through_foliage: true, streak_s: 0.03, life_s: (6.0, 10.0), spread: 0.5, speed: (0.6, 2.4), gravity: 1.7, drag: 1.2, wind: 0.9, turbulence: 9.0, collide: Stick, floats: true, size_m: (0.1, 0.1),
                color: ((0.70, 0.80, 0.46, 1.0), (0.72, 0.72, 0.40, 1.0), (0.68, 0.60, 0.34, 0.0)), color_mid_at: 0.8, flutter_hz: 2.5, range_m: 260.0, collide_m: 120.0, on_hit: Some(("ring on water", 1))),
            "ring on water": (snap: Water, life_s: (0.7, 1.0), size_m: (0.25, 0.7), color: ((0.9, 0.95, 1.0, 0.8), (0.9, 0.95, 1.0, 0.8), (0.9, 0.95, 1.0, 0.8)), flat: true, ring: true, glow: 0.4),
            "whitecaps": (shape: Box(48.0, 1.0, 48.0), snap: Water, snap_reach_m: 70.0, rate: 110000.0, gusts: 0.6, life_s: (0.8, 1.8), wind: 0.6, floats: true, size_m: (0.25, 0.25), lace: 0.4,
                color: ((0.95, 0.97, 1.0, 0.0), (0.95, 0.97, 1.0, 0.85), (0.95, 0.97, 1.0, 0.0)), color_mid_at: 0.2, flat: true, glow: 0.2, range_m: 320.0),
            "shore foam": (shape: Box(45.0, 1.0, 45.0), snap: Shallows(0.6), snap_reach_m: 70.0, rate: 60000.0, life_s: (5.0, 9.0), size_m: (0.1875, 0.1875), lace: 0.55,
                color: ((0.96, 0.98, 1.0, 0.0), (0.96, 0.98, 1.0, 0.85), (0.96, 0.98, 1.0, 0.0)), color_mid_at: 0.15, swash: (0.5, 0.28), flat: true, glow: 0.15, range_m: 500.0),
            "motes": (shape: Sphere(10.0), rate: 260.0, burst: 1800, life_s: (6.0, 12.0), spread: 1.0, speed: (0.05, 0.3), gravity: -0.03, drag: 0.8, wind: 0.25, turbulence: 1.3, size_m: (0.03, 0.03),
                color: ((1.0, 0.96, 0.7, 0.0), (1.0, 0.96, 0.7, 0.95), (1.0, 0.92, 0.6, 0.0)), color_mid_at: 0.3, glow: 0.9, lit: 0.0, needs_sun: 0.92, backdrop_m: 300.0, collide: Die, range_m: 110.0, collide_m: 45.0, near_m: 1.2),
            "sparks": (shape: Sphere(0.15), burst: 400, life_s: (0.9, 2.6), spread: 0.8, speed: (3.0, 9.0), gravity: 9.8, drag: 0.4, wind: 0.1, collide: Bounce(0.5), size_m: (0.04, 0.025),
                color: ((1.0, 0.95, 0.7, 1.0), (1.0, 0.6, 0.15, 1.0), (0.8, 0.15, 0.03, 0.0)), color_mid_at: 0.4, streak_s: 0.03, glow: 1.0, lit: 0.0, range_m: 200.0, collide_m: 150.0, on_hit: Some(("spark bits", 2))),
            "spark bits": (life_s: (0.25, 0.6), spread: 0.7, speed: (0.8, 2.5), gravity: 9.8, drag: 0.5, collide: Die, size_m: (0.022, 0.012), color: ((1.0, 0.8, 0.4, 1.0), (1.0, 0.5, 0.1, 1.0), (0.7, 0.1, 0.02, 0.0)), streak_s: 0.03, glow: 1.0, lit: 0.0),
            "dust": (shape: Sphere(0.45), burst: 260, life_s: (0.7, 2.2), spread: 0.75, speed: (0.4, 2.6), gravity: 1.6, drag: 2.2, wind: 0.7, turbulence: 1.5, collide: Die, through_foliage: true, size_m: (0.06, 0.13),
                color: ((0.52, 0.45, 0.33, 0.85), (0.56, 0.50, 0.40, 0.5), (0.6, 0.55, 0.47, 0.0)), color_mid_at: 0.35, range_m: 250.0, clear_s: 0.25, near_m: 0.6),
            "smoke": (shape: Sphere(0.9), burst: 700, life_s: (1.8, 5.5), spread: 0.9, speed: (0.6, 4.5), gravity: -1.1, drag: 1.3, wind: 1.0, turbulence: 2.2, size_m: (0.12, 0.42),
                color: ((0.10, 0.10, 0.10, 0.9), (0.28, 0.27, 0.26, 0.6), (0.5, 0.5, 0.5, 0.0)), color_mid_at: 0.3, lit: 0.85, range_m: 400.0, near_m: 1.0),
            // what a dig breaks that is too small to be a body: one per colour of ground
            "rubble earth": (shape: Sphere(0.6), burst: 420, life_s: (1.6, 4.5), spread: 0.8, speed: (1.5, 8.0), gravity: 9.8, drag: 0.2, collide: Bounce(0.3), rest_s: 1.5, size_m: (0.07, 0.07), color: ((0.36, 0.27, 0.18, 1.0), (0.36, 0.27, 0.18, 1.0), (0.36, 0.27, 0.18, 0.0)), color_mid_at: 0.85, range_m: 300.0, collide_m: 100.0, clear_s: 0.12),
            "rubble rock":  (shape: Sphere(0.6), burst: 420, life_s: (1.6, 4.5), spread: 0.8, speed: (1.5, 8.0), gravity: 9.8, drag: 0.2, collide: Bounce(0.3), rest_s: 1.5, size_m: (0.07, 0.07), color: ((0.50, 0.50, 0.50, 1.0), (0.50, 0.50, 0.50, 1.0), (0.50, 0.50, 0.50, 0.0)), color_mid_at: 0.85, range_m: 300.0, collide_m: 100.0, clear_s: 0.12),
            "rubble sand":  (shape: Sphere(0.6), burst: 420, life_s: (1.6, 4.5), spread: 0.8, speed: (1.5, 8.0), gravity: 9.8, drag: 0.2, collide: Bounce(0.3), rest_s: 1.5, size_m: (0.07, 0.07), color: ((0.76, 0.70, 0.55, 1.0), (0.76, 0.70, 0.55, 1.0), (0.76, 0.70, 0.55, 0.0)), color_mid_at: 0.85, range_m: 300.0, collide_m: 100.0, clear_s: 0.12),
            "rubble wood":  (shape: Sphere(0.6), burst: 420, life_s: (1.6, 4.5), spread: 0.8, speed: (1.5, 8.0), gravity: 9.8, drag: 0.2, collide: Bounce(0.3), rest_s: 1.5, size_m: (0.07, 0.07), color: ((0.32, 0.22, 0.14, 1.0), (0.32, 0.22, 0.14, 1.0), (0.32, 0.22, 0.14, 0.0)), color_mid_at: 0.85, range_m: 300.0, collide_m: 100.0, clear_s: 0.12),
            "rubble turf":  (shape: Sphere(0.6), burst: 420, life_s: (1.6, 4.5), spread: 0.8, speed: (1.5, 8.0), gravity: 9.8, drag: 0.2, collide: Bounce(0.3), rest_s: 1.5, size_m: (0.07, 0.07), color: ((0.36, 0.44, 0.20, 1.0), (0.36, 0.44, 0.20, 1.0), (0.36, 0.44, 0.20, 0.0)), color_mid_at: 0.85, range_m: 300.0, collide_m: 100.0, clear_s: 0.12),
            "rubble snow":  (shape: Sphere(0.6), burst: 420, life_s: (1.6, 4.5), spread: 0.8, speed: (1.5, 8.0), gravity: 9.8, drag: 0.2, collide: Bounce(0.3), rest_s: 1.5, size_m: (0.07, 0.07), color: ((0.93, 0.95, 0.97, 1.0), (0.93, 0.95, 0.97, 1.0), (0.93, 0.95, 0.97, 0.0)), color_mid_at: 0.85, range_m: 300.0, collide_m: 100.0, clear_s: 0.12),
            // what a great blast throws: lumps of four voxels, seen from as far as the blast is
            "debris earth": (shape: Sphere(4.0), burst: 170, life_s: (2.5, 7.0), spread: 0.7, speed: (5.0, 21.0), gravity: 9.8, drag: 0.05, collide: Bounce(0.25), rest_s: 2.5, size_m: (0.25, 0.25), color: ((0.36, 0.27, 0.18, 1.0), (0.36, 0.27, 0.18, 1.0), (0.36, 0.27, 0.18, 0.0)), color_mid_at: 0.9, range_m: 3000.0, collide_m: 500.0, clear_s: 0.35, on_hit: Some(("dust", 1))),
            "debris rock":  (shape: Sphere(4.0), burst: 170, life_s: (2.5, 7.0), spread: 0.7, speed: (5.0, 21.0), gravity: 9.8, drag: 0.05, collide: Bounce(0.25), rest_s: 2.5, size_m: (0.25, 0.25), color: ((0.50, 0.50, 0.50, 1.0), (0.50, 0.50, 0.50, 1.0), (0.50, 0.50, 0.50, 0.0)), color_mid_at: 0.9, range_m: 3000.0, collide_m: 500.0, clear_s: 0.35, on_hit: Some(("dust", 1))),
            "debris sand":  (shape: Sphere(4.0), burst: 170, life_s: (2.5, 7.0), spread: 0.7, speed: (5.0, 21.0), gravity: 9.8, drag: 0.05, collide: Bounce(0.25), rest_s: 2.5, size_m: (0.25, 0.25), color: ((0.76, 0.70, 0.55, 1.0), (0.76, 0.70, 0.55, 1.0), (0.76, 0.70, 0.55, 0.0)), color_mid_at: 0.9, range_m: 3000.0, collide_m: 500.0, clear_s: 0.35, on_hit: Some(("dust", 1))),
            "debris snow":  (shape: Sphere(4.0), burst: 170, life_s: (2.5, 7.0), spread: 0.7, speed: (5.0, 21.0), gravity: 9.8, drag: 0.05, collide: Bounce(0.25), rest_s: 2.5, size_m: (0.25, 0.25), color: ((0.93, 0.95, 0.97, 1.0), (0.93, 0.95, 0.97, 1.0), (0.93, 0.95, 0.97, 0.0)), color_mid_at: 0.9, range_m: 3000.0, collide_m: 500.0, clear_s: 0.35, on_hit: Some(("dust", 1))),
            "blast flash": (shape: Sphere(1.2), burst: 70, life_s: (0.12, 0.3), spread: 1.0, speed: (10.0, 30.0), drag: 5.0, size_m: (1.6, 0.6), color: ((1.0, 0.97, 0.8, 1.0), (1.0, 0.8, 0.35, 0.9), (1.0, 0.45, 0.1, 0.0)), color_mid_at: 0.4, glow: 1.0, lit: 0.0, range_m: 4000.0, near_m: 2.0),
            "blast fire": (shape: Sphere(2.2), burst: 300, life_s: (0.5, 1.5), spread: 0.8, speed: (4.0, 17.0), gravity: -3.5, drag: 2.2, turbulence: 3.0, size_m: (0.7, 1.9), color: ((1.0, 0.78, 0.3, 1.0), (0.95, 0.33, 0.06, 0.9), (0.12, 0.11, 0.1, 0.0)), color_mid_at: 0.45, glow: 0.7, lit: 0.0, range_m: 4000.0, near_m: 2.5),
            // the two below (and "smoke" above) have no caller since a dig's smoke and dust became gases: kept as the code keeps them
            "blast smoke": (shape: Sphere(2.6), burst: 420, life_s: (4.0, 11.0), spread: 0.5, speed: (3.0, 15.0), gravity: -2.0, drag: 0.8, wind: 1.0, turbulence: 3.0, size_m: (0.8, 3.0), color: ((0.09, 0.085, 0.08, 0.95), (0.26, 0.25, 0.24, 0.7), (0.5, 0.5, 0.5, 0.0)), color_mid_at: 0.25, lit: 0.85, range_m: 4000.0, near_m: 3.0),
            "blast dust": (shape: Disc(5.0), burst: 380, life_s: (2.0, 6.0), spread: 0.75, speed: (1.0, 7.0), gravity: 0.8, drag: 1.6, wind: 0.7, turbulence: 2.0, size_m: (0.5, 1.4), color: ((0.50, 0.44, 0.33, 0.6), (0.56, 0.50, 0.40, 0.35), (0.6, 0.55, 0.47, 0.0)), color_mid_at: 0.35, range_m: 4000.0, near_m: 3.0),
        },
    },
)

// ===== assets/scenes/alpine/setting.layer.ron =====   machine-written by `voxel --author alpine`; sorted as written here.
// The ids are labels the authoring code gives, so writing it twice gives the same bytes; what an editor adds gets a random "#..." id.
// The storm stands at spawn + (-560, -330) = 29568, 30458, on the higher of ground and lake (alpine_effects.rs:15, 29-31).
(
    format: 1, name: "alpine/setting", role: Layer,
    entities: [
        (id: "sun",  name: "sun",  parts: { "Sun": (azimuth_deg: 125.0, elevation_deg: 34.0, radius: 0.012, intensity: 1.75) }),
        (id: "air",  name: "air",  parts: { "Air": (haze: 0.000011, haze_height_m: 1400.0) }),
        (id: "wind", name: "a breeze up the valley", parts: { "Wind": (direction: (0.8, 0.6), strength: 1.25, gust_m: 9.0, speed_m_s: 3.2, reach_m: 14.0) }),

        // one group: move "storm" and all of it moves. A child with no Transform stands where its parent does.
        (id: "storm", name: "storm", parts: { "Transform": (at: (29568.0, /*H*/ 1152.0, 30458.0)) }),
        (id: "storm.cloud", name: "storm cloud", parent: Some("storm"), parts: {
            "Transform": (at: (0.0, 150.0, 0.0)),
            "Cloud": (radius_m: 170.0, height_m: 95.0, color: (0.86, 0.87, 0.90), cell_m: 5.0, sun_through: 0.22, veil_per_m: 0.004, seed: 7) }),
        (id: "storm.rain", name: "rain", parent: Some("storm"), parts: { "ParticleZone": (kind: "rain", radius_m: 95.0, below_m: 110.0, above_m: 150.0) }),
        (id: "storm.rain-far", name: "rain, from afar", parent: Some("storm"), parts: { "ParticleZone": (kind: "rain, from afar", radius_m: 95.0, below_m: 110.0, above_m: 150.0) }),
        (id: "storm.wind", name: "wind under the storm", parent: Some("storm"), parts: { "WindZone": (radius_m: 190.0, extra: 1.6) }),
        (id: "storm.leaves", name: "leaves torn off", parent: Some("storm"), parts: { "Emitter": (effect: "storm leaves", follow_m: 150.0, ride_m: 38.0) }),
        (id: "storm.whitecaps", name: "whitecaps", parent: Some("storm"), parts: { "Emitter": (effect: "whitecaps", follow_m: 170.0, ride_m: 6.0) }),
        (id: "storm.foam", name: "shore foam", parent: Some("storm"), parts: { "Emitter": (effect: "shore foam", follow_m: 900.0, ride_m: 6.0) }),
        (id: "meadow.motes", name: "motes in the meadow", parts: {
            "Transform": (at: (30108.0, /*H*/ 1329.6, 30780.0)),
            "Emitter": (effect: "motes", follow_m: 70.0, ride_m: 0.5) }),

        // where a session starts, and the benchmark's flight (a kind the test viewer registers)
        (id: "spawn", name: "spawn", parts: {
            "Transform": (at: (30128.0, /*H*/ 1354.0, 30788.0), rot: YawPitch(180.0, -6.0)),
            "View": (fov_deg: 60.0, exposure: 1.0),
            "Spawn": (),
            "viewer:flight": (speed_m_s: 40.0, over_ground_m: 34.0, weave_rad: 0.45, look_ahead_m: (40.0, 90.0, 160.0)) }),
        (id: "vista", name: "vista", parts: {
            "Transform": (at: (30128.0, /*H*/ 5930.0, 30788.0), rot: YawPitch(225.0, -6.0)),
            "View": (fov_deg: 60.0) }),

        (id: "tour", name: "tour", parts: {}),
        (id: "tour.1", name: "tour 1", parent: Some("tour"), parts: {
            "Transform": (at: (30128.0, /*H*/ 1354.0, 30788.0), rot: YawPitch(188.0, -7.0)), "View": (fov_deg: 60.0),
            "Tour": (order: 1, stay_s: 6.0, turn_deg_s: 3.0, caption: "the valley from where it starts: a storm stands over the lake's near shore") }),
        (id: "tour.2", name: "tour 2", parent: Some("tour"), parts: {
            "Transform": (at: (29700.0, 1156.0, 30250.0), rot: YawPitch(122.0, 5.0)), "View": (fov_deg: 60.0),
            "Tour": (order: 2, stay_s: 8.0, walk_m_s: 1.5, caption: "the cloud is mist in big voxels: lit through, with its shadow and its image in the lake") }),
        (id: "tour.3", name: "tour 3", parent: Some("tour"), parts: {
            "Transform": (at: (29560.0, /*H*/ 1153.7, 30455.0), rot: YawPitch(222.0, -9.0)), "View": (fov_deg: 60.0),
            "Tour": (order: 3, stay_s: 10.0, walk_m_s: 0.5, turn_deg_s: -1.5, on_foot: true, caption: "rain lands: each drop stops where it meets water, leaf or ground, and leaves a ring") }),
        (id: "tour.4", name: "tour 4", parent: Some("tour"), parts: {
            "Transform": (at: (29598.0, /*H*/ 1154.2, 30484.0), rot: YawPitch(205.0, -16.0)), "View": (fov_deg: 60.0),
            "Tour": (order: 4, stay_s: 9.0, walk_m_s: 0.35, turn_deg_s: 2.0, on_foot: true, caption: "wind in the storm: the grass leans hard with the gusts") }),
        (id: "tour.5", name: "tour 5", parent: Some("tour"), parts: {
            "Transform": (at: (29598.0, /*H*/ 1155.1, 30484.0), rot: YawPitch(300.0, 6.0)), "View": (fov_deg: 60.0),
            "Tour": (order: 5, stay_s: 13.0, turn_deg_s: -6.0, on_foot: true, caption: "in the storm's wind: leaves torn from the trees in each gust and carried inland; turning to the lake, whitening under the same gusts") }),
        (id: "tour.6", name: "tour 6", parent: Some("tour"), parts: {
            "Transform": (at: (30114.0, /*H*/ 1330.7, 30782.0), rot: YawPitch(200.0, -20.0)), "View": (fov_deg: 60.0),
            "Tour": (order: 6, stay_s: 9.0, walk_m_s: 0.4, turn_deg_s: 2.0, on_foot: true, caption: "away from the storm, a breeze: the same grass at head height") }),
        (id: "tour.7", name: "tour 7", parent: Some("tour"), parts: {
            "Transform": (at: (30108.0, /*H*/ 1331.1, 30780.0), rot: YawPitch(215.0, -4.0)), "View": (fov_deg: 60.0),
            "Tour": (order: 7, stay_s: 10.0, walk_m_s: 0.3, turn_deg_s: 3.0, on_foot: true, caption: "motes: they show where the sun reaches them (a ray from each) and are gone where they touch a leaf - B throws sparks") }),
        // found by a walk from open water to where land first rises (alpine_effects.rs:566-586): place and yaw are the walk's result
        (id: "tour.8", name: "tour 8", parent: Some("tour"), parts: {
            "Transform": (at: (/*H*/ 29781.7, /*H*/ 1153.8, /*H*/ 30121.2), rot: YawPitch(/*H*/ -177.49, -14.0)), "View": (fov_deg: 60.0),
            "Tour": (order: 8, stay_s: 12.0, turn_deg_s: 1.5, on_foot: true, caption: "a calm shore: foam where the waves run up it, begun where rays find the water shallow") }),
    ],
)
```

Where the rest of the inventory is:
- **Variants.** The three flag variants are two-line layers or the same thing on the command line. `--no-forest` is `over: (hide: {"layer": ["forest"]})`; `--no-placed` hides "boulders" too; `--scene-forest` overrides "ground" with `own_forest: true` and hides "forest".
- **Diagnostic switches.** The five LV_ switches in the content file become `off` overrides (LV_NO_RAIN turns off the two rain entities) or stay inside the authoring code.
- **Stays code inside the pack.** The terrain's octave tables, snow line, grass, flowers and sward rule, the forest rule's constants, and the far-forest stand-ins stay in "alpine:ground" and "alpine:forest". The far tree asks the same generator row for a second instance at 16 m.
- **Derived, not stored.** The wind the gases drift on is derived from "wind" and "sun" by the bridge (the formula of main.rs:2605-2614).
- **Still engine constants.** The sky's ground-bounce colour and the still-water ripple table stay in the engine until a second scene wants other values.
- **Stays with the app.** Resolution, trace share, governor, quick start, cache policy, light budget, dig rules and caps, viewer keys and every test flag.

## A second, hand-built scene

assets/scenes/yard/: a 1,024 m world of flat turf, hand-built, using no content crate (`needs` is empty). The generator, the model makers and every kind are the engine's own. Nothing in it is alpine-shaped: no far tree, no rule, no tour, no storm, another material table with other ids.

```ron
// ===== assets/scenes/yard/yard.scene.ron =====
(
    format: 1,
    name: "yard",
    role: Scene,
    defs: {
        "world": { "main": (voxel_m: 0.0625, depth: 7, block: 16, place_seed: 1,           // a 1,024 m window; far left out: no far tree
                            bounds: Some(((0.0, 0.0, 0.0), (1024.0, 1024.0, 1024.0))) ) },   // a scene with an edge: nothing is, beyond it
        "material": {
            "turf":  (id: 1, look: Foliage(albedo: (0.11, 0.18, 0.05), vary: 0.30, drift: 0.30), matter: Solid(density: 1400.0, friction: 0.65, restitution: 0.02)),
            "stone": (id: 2, look: Hard(albedo: (0.30, 0.29, 0.27), vary: 0.20, drift: 0.20), matter: Solid(density: 2600.0, friction: 0.80, restitution: 0.08)),
            "oak":   (id: 3, look: Hard(albedo: (0.20, 0.13, 0.07), vary: 0.30, drift: 0.10), matter: Solid(density: 700.0, friction: 0.55, restitution: 0.10)),
            "water": (id: 4, look: Clear(scatter: (0.03, 0.12, 0.13), absorb: (1.0, 0.2, 0.15), f0: 0.02)),
        },
        "model": {
            "yard:wall":  (from: Made(by: "core:box",  with: (size: (96, 40, 8), material: "stone"))),     // 6 x 2.5 x 0.5 m
            "yard:post":  (from: Made(by: "core:box",  with: (size: (4, 48, 4), material: "oak"))),        // 3 m
            "yard:cairn": (from: Made(by: "core:ball", with: (radius: 14.0, material: "stone"))),
            // an imported one reads:  "yard:well": (from: File("models/well.lvm")),
        },
        "body": { "yard:crate": (shape: Box(12, 12, 12), material: "oak") },
        "effect": {
            "embers": (shape: Sphere(0.1), rate: 24.0, life_s: (0.8, 1.8), spread: 0.4, speed: (0.3, 1.2), gravity: -0.6, drag: 0.8, wind: 0.5, size_m: (0.03, 0.02),
                       color: ((1.0, 0.8, 0.4, 1.0), (1.0, 0.45, 0.1, 1.0), (0.6, 0.1, 0.02, 0.0)), glow: 1.0, lit: 0.0, range_m: 120.0),
        },
        "layer": {
            // turf half a metre deep over stone, its top at 32 m
            "ground": (is: Generator(kind: "core:flat", with: (top_m: 32.0, surface: "turf", depth_m: 0.5, under: "stone"))),
            // models placed by hand: its placements are the entities below whose Placed names this layer
            "props":  (is: Placed(by: List)),
            // dug and filled by hand. standing: false = the pond is this much water and no more
            "built":  (is: Edits(store: "built.edits", ground: false, standing: false)),
        },
        "sim": { "physics": (), "rubble": (), "liquids": (), "sheets": () },
        "role": { "sheet-liquid": (material: "water") },
    },
    entities: [
        (id: "sun", name: "sun", parts: { "Sun": (azimuth_deg: 220.0, elevation_deg: 28.0) }),
        (id: "air", name: "air", parts: { "Air": () }),
        (id: "start", name: "start", parts: {
            "Transform": (at: (505.0, 33.7, 503.0), rot: YawPitch(30.0, -4.0)), "View": (fov_deg: 60.0), "Spawn": () }),

        // Transform.at of a placed model is its pivot: the middle of its base unless the model says otherwise
        (id: "wall.north", name: "north wall", parts: { "Transform": (at: (519.0, 32.0, 516.0)), "Placed": (model: "yard:wall", layer: "props") }),
        // a turn is carried by the format now and honoured when free placement lands (until then: one warning, and it stands unturned)
        (id: "wall.east", name: "east wall", parts: { "Transform": (at: (524.0, 32.0, 511.0), rot: Yaw(90.0)), "Placed": (model: "yard:wall", layer: "props") }),
        (id: "post", name: "lantern post", parts: { "Transform": (at: (515.0, 32.0, 507.0)), "Placed": (model: "yard:post", layer: "props") }),
        (id: "cairn", name: "cairn", tags: ["landmark"], parts: { "Transform": (at: (509.0, 32.0, 515.0)), "Placed": (model: "yard:cairn", layer: "props") }),

        // a child rides its parent's Transform. "Light" is a kind no engine draws yet: kept as written, listed,
        // reported once, written back untouched; it lights when local lights land
        (id: "lantern", name: "lantern", parent: Some("post"), parts: {
            "Transform": (at: (0.0, 3.1, 0.0)),
            "Light": (color: (1.0, 0.72, 0.38), intensity: 60.0, radius_m: 12.0),
            "Emitter": (effect: "embers") }),

        (id: "crate", name: "crate", parts: { "Transform": (at: (510.0, 34.0, 510.0)), "Body": (kind: "yard:crate") }),
        // a joint is an entity of its own and names its bodies by id; no b: it holds to the world
        (id: "crate.spring", name: "crate on a spring", parts: {
            "Joint": (kind: Spring(length: 2.0, stiffness: 900.0, damping: 30.0), a: "crate", on_a: (0.0, 0.375, 0.0), on_b: (510.0, 36.5, 510.0)) }),
        // water out of the ground, 20 litres a second, into the pit
        (id: "pond.spring", name: "pond spring", parts: { "Transform": (at: (519.0, 31.2, 511.0)), "Spring": (m3_s: 0.02) }),
        (id: "gate.view", name: "from the gate", parts: { "Transform": (at: (498.0, 33.7, 512.0), rot: YawPitch(0.0, -4.0)), "View": (fov_deg: 60.0) }),
    ],
)

// ===== assets/scenes/yard/built.edits/shapes.ron =====   machine-written. Shapes apply in seq order; lo and hi in voxels, inclusive.
// Changed single voxels, had there been any, would be beside it as r.X.Y.Z.lvr, one per 256 m cube.
(
    format: 1, over: (generator: "core:flat", version: 1, probe: "5d0c2a9e41b77f03"),
    shapes: [
        (seq: 1, shape: Box(lo: (8256, 496, 8128), hi: (8351, 511, 8223)), mat: "air"),      // a pit 6 x 1 x 6 m
        (seq: 2, shape: Box(lo: (8256, 496, 8128), hi: (8351, 507, 8223)), mat: "water"),    // water to a quarter metre under the turf
    ],
)
```

A game saved in this yard is one more layer over it, of the same types, in its own folder. Only what play changed is in it.

```ron
// ===== saves/first/gen-0002/save.layer.ron =====
(
    format: 1, name: "first", role: Save,
    layers: [File("../../../assets/scenes/yard/yard.scene.ron")],
    save: Some((over_rev: "9c41d7e02b6a5f13", scene_s: 312.4, step: 18744,
                files: { "session.edits/r.2.0.1.lvr": "a91f03c2", "water.lvt": "07be11d4" })),     // the commit record: names and hashes
    entities: [   // made in play: session ids have the top bit set and are written "~"
        (id: "~0000000000007", name: "crate", parts: { "Transform": (at: (513.9, 32.38, 512.2)), "Body": (kind: "yard:crate"), "Motion": (asleep: true) }),
    ],
    over: (
        entities: {
            "crate": (parts: { "Transform": (at: (511.37, 32.41, 509.80), rot: Quat(0.0, 0.38, 0.0, 0.92)), "Motion": (asleep: true) }),
            "start": (parts: { "Transform": (at: (508.2, 33.7, 506.1), rot: YawPitch(41.0, -9.0)) }),
            "crate.spring": (off: Some(true)),          // it broke
        },
    ),
    state: { "sheets": "water.lvt" },
)
```

What the yard proves that alpine cannot:
- another generator and another material table;
- a model made by engine code, and the slot for a stored one;
- placement by entity, on and off the 1 m blocks;
- an authored edit layer under the session's, with finite water;
- a parent;
- a body, a joint by id, a spring, an emitter and a camera;
- a kind the engine does not know yet surviving a load and a save;
- a save as a layer.

`grep alpine` in voxel-scene and the runtime must find nothing.

## Types and calls

Paths are under /home/jayden/Documents/LongVoxel/crates. Everything here is CPU-side; the renderer's types do not change.

```rust
// ---------- voxel-ecs (new leaf: voxel-sim/src/ecs.rs and app.rs moved as they are) ----------
#[derive(Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Debug)]
pub struct Id(pub u64);            // component. Never reused, never an Entity. Bit 63 set: made by a session.
pub struct Name(pub String);       // component
pub struct Parent(pub Entity);     // component, same world only
#[derive(Clone)] pub struct IdMint(Arc<AtomicU64>);    // session ids: a counter any thread may hold, so headless runs repeat
impl World {
    pub fn spawn_id(&mut self, id: Id, bundle: impl Bundle) -> Entity;    // keeps the Ids resource (Id -> Entity)
    pub fn by_id(&self, id: Id) -> Option<Entity>;
    pub fn entities(&self) -> impl Iterator<Item = Entity> + '_;          // today there is none
    pub fn kinds_of(&self, e: Entity) -> Vec<&'static str>;               // erased storages gain contains(e), len, name
    pub fn remove_resource<T: Send + 'static>(&mut self) -> Option<T>;
}
// Storage::insert becomes pub(crate): it takes a dead entity today (ecs.rs:82-94). get/get_mut panics name the kind.

// ---------- voxel-scene: a file as read ----------
pub enum Role { Scene, Layer, Defs, Save }                 // Defs: kept by hand, never rewritten by a tool
pub struct Layer {
    pub path: PathBuf, pub format: u32, pub name: String, pub role: Role,
    pub needs: Vec<String>,
    pub kinds: BTreeMap<String, u32>,                      // versions of the kinds used, where not 1
    pub layers: Vec<LayerRef>,                             // weaker, weakest first
    pub defs: Table<Table<Fields>>,                        // def kind -> name -> fields; file order kept
    pub entities: Vec<Record>,
    pub over: Over,
    pub extra: BTreeMap<String, Box<RawValue>>,
    pub state: BTreeMap<String, PathBuf>, pub save: Option<SaveHead>,     // a save's
}
pub enum LayerRef { File(PathBuf), Made { by: String, with: Box<RawValue> } }   // Made: a layer built by registered code at open
pub struct Record { pub id: IdText, pub name: String, pub parent: Option<IdText>, pub tags: Vec<String>,
                    pub off: bool, pub from: Option<String> /* reserved: template */, pub parts: Table<Fields> }
pub struct Over {
    pub defs: Table<Table<Fields>>,                        // only the fields changed
    pub entities: Table<OverRec>,                          // by id
    pub hide: Table<Vec<String>>,                          // def kind -> names a weaker layer defined
    pub removed: Table<Vec<[i64; 3]>>,                     // rule layer -> corner voxels of instances gone
}
pub struct OverRec { pub name: Option<String>, pub parent: Option<Option<IdText>>, pub off: Option<bool>,
                     pub parts: Table<Fields>, pub without: Vec<String> }
pub struct Table<T>(pub Vec<(String, T)>);                 // a RON map, read in the order written
pub struct Fields(pub Vec<(String, Box<ron::value::RawValue>)>);   // one level of field names over RON text
impl Fields { pub fn of<T: Serialize>(v: &T) -> Fields;  pub fn to<T: DeserializeOwned>(&self) -> Result<T>;
              pub fn overlay(&mut self, stronger: &Fields);  pub fn without(&self, weaker: &Fields) -> Fields; }
pub struct IdText(pub String);     // "#7ZK4M9Q2A1B3C" minted at random | "~..." session | a label a person wrote ("storm.cloud")

// ---------- voxel-scene: composed ----------
pub struct Stack { /* layers weakest first; which one changes are written to */ }
impl Stack {
    pub fn open(root: &Path, reg: &Registry, over: &Overrides) -> Result<Stack>;
    pub fn compose(&self, reg: &Registry) -> Result<Stage>;
    pub fn push(&mut self, l: Layer) -> usize;   pub fn pop(&mut self) -> Layer;
    pub fn target(&self) -> usize;               pub fn set_target(&mut self, i: usize);
    pub fn write(&self, i: usize) -> Result<()>;           // canonical; to a temporary file, then renamed
}
pub struct Stage {                 // flat and checked; nothing optional left
    pub defs: Table<Table<Fields>>, pub entities: BTreeMap<Id, Record>,   // each row knows the layer that defines it
    pub removed: Table<Vec<[i64; 3]>>, pub extra: BTreeMap<String, Box<RawValue>>,
    pub procedural_hash: u64,      // what decides generated voxels, from resolved values
    pub authored_rev: u64,         // everything outside Save layers: what a save names
    pub notes: Vec<Note>,          // dangling overrides, unknown kinds, tables over their size: said, not hidden
}
```

**Composition, the whole of it.**
- `defs` and `entities` define. A key defined twice anywhere in the stack is an error naming both files.
- `over` overlays fields onto what weaker layers defined. A target that is not there is a Note and is dropped.
- `hide` and `off` deactivate; nothing is erased.
- `removed` is a union.
- Tables keep the order of the weakest layer that mentions a key; new keys append.
- Limits: Sun, Air and Wind may be one each (an error otherwise). Clouds (2), wind zones (2), zone draws (16), emitters asking a frame (64) and effects (32) are table sizes. A scene may hold more: the bridge keeps the nearest to the active camera live and says how many of how many.

```rust
// ---------- voxel-scene: the registry ----------
pub trait Part: Serialize + DeserializeOwned + Default + Clone + Send + 'static {
    const NAME: &'static str;      // "Emitter", "harrow:npc": chosen by its author, never a Rust path
    const VERSION: u32 = 1;
}
pub enum Class { Authored, Saved /* written by saves only */, Never }
pub enum Home  { Main, Sim, Voxels, Def }
pub enum Cost  { Nothing, Effects, Reupload, CloudBake, Boxes, Sim, World /* reopen the voxel world */ }
pub struct Kind {
    pub name: &'static str, pub version: u32, pub class: Class, pub home: Home,
    pub cost: Cost, pub field_cost: &'static [(&'static str, Cost)],      // material.albedo: Reupload; material.look's class: World
    pub most: Option<u32>,
    pub hints: &'static [Hint],    // per field: unit, range, Colour, NameOf("effect"), EntityRef
    pub migrate: Option<fn(from: u32, &mut Fields) -> Result<()>>,
    pub refs: Option<fn(&Fields, &mut dyn FnMut(RefTo<'_>))>,             // every id or def name it holds
    pub bounds: Option<fn(&Fields, &WorldTransform) -> Bounds>,           // gizmo, pick, boxes to rebuild
    /* made by Registry::part::<T>(): read, write, remove, has, default(), schema() */
}
impl Registry {
    pub fn core() -> Registry;     // core:empty, core:flat; core:box, core:ball; every kind below; the six subsystems
    pub fn pack(&mut self, name: &'static str, info: CodeInfo);           // satisfies `needs`
    pub fn part<T: Part>(&mut self) -> &mut Kind;    pub fn def<T: Part>(&mut self) -> &mut Kind;
    pub fn alias(&mut self, old: &'static str, new: &'static str);        // a renamed kind still reads
    pub fn generator(&mut self, kind: &'static str, f: fn(&RawValue, &Tree, &Build) -> Result<Ground>);
    pub fn rule(&mut self, kind: &'static str, f: fn(&RawValue, &Build) -> Result<Arc<dyn Placements>>);
    pub fn models(&mut self, by: &'static str, f: fn(&RawValue, &Build) -> Result<Vec<(String, Arc<dyn Prefab>)>>);
    pub fn maker(&mut self, by: &'static str, f: fn(&RawValue, &Build) -> Result<MadeLayer>);
    pub fn subsystem(&mut self, name: &'static str, order: u32, add: fn(&Fields, &mut Sim, &Build) -> Result<()>);
    pub fn sim_part(&mut self, kind: &'static str, upsert: fn(&mut World, Id, &str /* the part's RON */, Option<Pose>), remove: fn(&mut World, Id));
    pub fn state(&mut self, name: &'static str, save: SaveFn, load: LoadFn);      // "sheets", "liquid"
}
pub struct CodeInfo { pub version: u32,                    // raised by its author when what it makes changes on purpose
                      pub fingerprint: u64,                // hash of its own source text: the cache key only
                      pub materials: &'static [(&'static str, u8)],               // names and bytes it is compiled against
                      pub legacy_cache_tag: Option<fn(&Stage, &TagAsk) -> Option<String>> }   // alpine's, until the move
pub struct Tree { pub voxel_m: f64, pub origin_m: [f64; 3], pub far: bool }        // one row, two trees
pub struct Ground { pub source: Arc<dyn VoxelSource + Send + Sync>, pub terrain: Option<Arc<dyn Terrain>>,
                    pub this: Arc<dyn Any + Send + Sync> } // the concrete source, for the same pack's rules and makers
pub trait Terrain: Send + Sync {   // must answer without waiting: the frame path may call it
    fn height_m(&self, x: f64, z: f64, step_m: f64) -> f64;                        // the step is part of the question (alpine.rs:1112-1118)
    fn water_m(&self, x: f64, z: f64) -> Option<f64>;
    fn field(&self, name: &str, x: f64, z: f64) -> Option<f32>;                    // "forest"
}
pub struct MadeLayer { pub layer: Layer, pub built: Prebuilt }   // Prebuilt: engine values handed over whole (materials, Effects,
                                                                 // tour, start) while a part is still today's code; empty at the end
```

**The engine's kinds.**
- Parts:
  - `Transform { at: [f64; 3], rot: Rot, scale: f32 }`, with `enum Rot { None, Yaw(f32), YawPitch(f32, f32), Quat(f32, f32, f32, f32) }`. Degrees, so today's camera angles keep their bits; any angle is sayable.
  - Sun, Air, Wind, WindZone, Cloud, ParticleZone { kind, radius_m, below_m, above_m }, Emitter { effect, scale, follow_m, ride_m }.
  - View { fov_deg, exposure }, Spawn, Tour { order, stay_s, walk_m_s, turn_deg_s, on_foot, caption }.
  - Placed { model, layer }, Exclude { layers, half_m }.
  - Body { kind | model | grid }, Motion { vel, spin, asleep } (Saved), Joint { kind, a, b, on_a, on_b, axis, breaks_at, collide, limits, motor }, Soft { kind, make, points (Saved) }, Spring { m3_s }, GasSource { gas, m3_s, radius_m, heat }.
- Defs: world, layer, material, model, particle, effect, body, soft, gas, sim, role.
- A game adds its own of either sort (`reg.part::<Npc>()`, `reg.def::<Recipe>()`). Per-material game data is a def kind of the game's, keyed by the material's name.
- Each engine struct is built from its file-side kind by an exhaustive literal (no `..Default`), so a field added to ParticleEffect or Material fails to compile until its kind has it.

**How fields are read and written.**
- A part's body is captured as (field name, RON text) pairs by a Deserialize impl that asks for a struct and reads keys as strings and values as RawValue. That is serde's public contract; ron is pinned at 0.12.3, and a test round-trips every kind's default. If it ever breaks, a 100-line splitter of one struct level replaces it.
- Typed read is `ron::from_str::<T>` of the joined text: a missing field takes the default, an unknown one is an error naming file, record, kind and line.
- Write is a small Serializer that takes a struct and emits each field with `ron::to_string`, leaving out fields equal to the default.
- `schema()` is a probe Deserializer that records what `T::deserialize` asks for (field names, primitive types, enum variants, options). The inspector gets types and variant lists with no derive macro. It is built with the editor; the slot is in Kind now.
- Unknown kinds are kept as text and written back untouched.

```rust
// ---------- voxel-scene: an opened scene ----------
pub struct Overrides { pub hide: Vec<(String, String)>, pub set: Vec<(String, String, String, String)>,   // --hide layer:forest, --set id.Kind.field=value
                       pub replace: Vec<(String, LayerRef)>,       // --seed/--depth/--pos: "alpine/setting" made in memory
                       pub anchor: Option<[f32; 3]>, pub no_far: bool }
pub struct OpenOptions { pub cache_dir: PathBuf, pub gen_angle: f64, pub quick: Option<f64>, pub editable: bool, pub memory_budget: u64 }
impl Scene {
    pub fn read(root: &Path, reg: &Registry, over: &Overrides) -> Result<Scene>;   // parse, compose, check. No voxels, no GPU.
    pub fn build_voxels(&mut self, opt: &OpenOptions) -> Result<Built>;            // sources, World nodes, TreeDescs, prefab table
    pub fn materials(&self) -> &MaterialRegistry;      pub fn material(&self, name: &str) -> Option<u8>;
    pub fn voxels(&self) -> &Arc<Edited>;              // top of the stack: what streamer, simulation and digs read
    pub fn procedural(&self) -> &Arc<dyn VoxelSource + Send + Sync>;               // the only thing a cache build is ever handed
    pub fn env(&self) -> Environment;                  pub fn effects(&self) -> (&Effects, u64 /* version */);
    pub fn view(&self, id: Option<Id>) -> Camera;      pub fn tour(&self) -> Vec<TourStop>;
    pub fn role(&self, name: &str) -> Option<u8>;      pub fn extra<T: DeserializeOwned>(&self, key: &str) -> Option<T>;
    pub fn content<T: Any + Send + Sync>(&self) -> Option<Arc<T>>;                 // the typed door for a pack's own checks
    // list and read
    pub fn world(&self) -> &World;                     // the scene world, on the caller's thread
    pub fn list(&self) -> impl Iterator<Item = Row<'_>>;    // id, name, parent, tags, kinds, defining layer, generated, off
    pub fn defs(&self, kind: &str) -> impl Iterator<Item = (&str, &Fields)>;
    pub fn get(&self, t: &Target, kind: &str) -> Option<Fields>;                   // every field, defaults included
    pub fn typed<T: Part>(&self, id: Id) -> Option<Ref<'_, T>>;
    // change, for editors and tools: text, an inverse, written to the target layer
    pub fn apply(&mut self, c: Change) -> Result<Change>;
    // change, for game code every step or frame: typed, no text, no undo record; lands in the session layer
    pub fn set<T: Part>(&mut self, id: Id, v: &T);     pub fn spawn(&mut self, r: Record) -> Id;   pub fn despawn(&mut self, id: Id);
    pub fn drain(&mut self, out: &mut Changed);        // once a frame by the runtime: boxes, effects, clouds, env, SimCmds
    // ask
    pub fn ground(&self, x: f64, z: f64) -> Option<f64>;    // Terrain at step 1.0 (main.rs:2723-2726); None if the generator has none
    pub fn water(&self, x: f64, z: f64) -> Option<f64>;
    pub fn pick(&self, from: [f64; 3], dir: [f32; 3], reach_m: f64, through: Through) -> Option<Hit>;   // on a click; never per frame
    // sessions and files
    pub fn session(&mut self, mode: SimMode) -> Result<()>;     // None | Paused (edit: shown, not stepped) | Stepped | Threaded
    pub fn play(&mut self) -> Result<()>;   pub fn stop(&mut self) -> Result<()>;
    pub fn save(&mut self) -> Result<()>;   pub fn save_game(&mut self, dir: &Path) -> Result<()>;
    pub fn reload(&mut self, file: &Path) -> Result<Reloaded>;  // Applied(Cost) | NeedsReopen(why)
}
pub enum Target { Entity(Id), Def(String, String) }
pub enum Change {
    Add(Record), Remove(Id),
    Define { kind: String, name: String, fields: Fields }, Undefine { kind: String, name: String },
    Set { target: Target, kind: String, field: String, value: Option<Box<RawValue>> },     // None: back to what is under it
    SetPart { target: Target, kind: String, fields: Option<Fields> },                      // None takes the part away
    Rename { id: Id, name: String }, Reparent { id: Id, parent: Option<Id> }, SetOff { target: Target, off: bool },
    Voxels { layer: String, patch: EditPatch },
    Instances { layer: String, corners: Vec<[i64; 3]>, gone: bool },
    Group(Vec<Change>),
}
pub enum Hit {
    Voxel { at: [f64; 3], voxel: [i64; 3], material: u8, layer: Option<String> },          // layer: the edit layer that changed it
    Instance { layer: String, model: String, corner: [i64; 3], entity: Option<Id> },       // entity: when hand-placed
    Body { id: Option<Id>, at: [f64; 3] }, Entity { id: Id, at: [f64; 3] }, Water { at: [f64; 3] },
}
pub enum SimCmd { Upsert { id: Id, kind: Arc<str>, ron: Box<str>, at: Option<Pose> }, Remove { id: Id }, VoxelsChanged([i64; 3], [i64; 3]) }

// ---------- additions to voxel-engine (inside the files that own the private fields) ----------
impl EditLayer {      // edit.rs
    pub fn dirty_regions(&mut self) -> Vec<[i32; 3]>;      // 256 m cubes changed since last asked
    pub fn write_region(&self, r: [i32; 3], name_of: &dyn Fn(u8) -> &str, out: &mut dyn Write) -> io::Result<u64>;   // content hash
    pub fn read_region(&mut self, id_of: &dyn Fn(&str) -> Option<u8>, bytes: &[u8]) -> Result<([i64; 3], [i64; 3])>;
    pub fn shapes(&self) -> Vec<ShapeOut>;                 pub fn lay_shape(&mut self, seq: u64, s: Shape, mat: u8, top: i64);
    pub fn capture(&self, lo: [i64; 3], hi: [i64; 3]) -> EditPatch;   pub fn restore(&mut self, p: &EditPatch) -> ([i64; 3], [i64; 3]);
    pub fn clear(&mut self) -> Vec<([i64; 3], [i64; 3])>;
}
impl Edited { pub fn as_ground(self) -> Self; }            // what this layer puts in counts as ground
impl VoxelModel { pub fn from_voxels(size: [u32; 3], block: i64, vox: Vec<u8>) -> Self;  pub fn bake(p: &dyn Prefab) -> Self; }   // place.rs
pub struct ListLayer { .. }   // replaces PlacementList: by x,z cell, in id order; insert/remove/move return boxes; its models
                              // are its own (a slot array that grows), never in the prefab table
pub struct Masked { .. }      // a rule layer less its removed corners and keep-out boxes
impl Composed { pub fn bump(&self);                        // a generation in the per-thread memo keys (place.rs:880, 1002-1035)
                pub fn sibling(&self, f: impl Fn(usize, Arc<dyn Placements>) -> Arc<dyn Placements>) -> Composed; }   // same base, models and coarse tables
impl MaterialRegistry { pub fn id(&self, name: &str) -> Option<u8>; }              // and a name twice is an error
pub fn engine_fingerprint() -> u64;                        // cache.rs: place.rs, world.rs, material.rs, source.rs
pub fn slot_path(dir: &Path, scene: &str, kind: &str, key: u64) -> PathBuf;        // .cache/<scene>/near_<key>.lvw, two kept per kind per scene
// particles.rs: remap_emitters(old_to_new) so an emitter's state follows it (state is by list position today)

// ---------- additions to voxel-sim ----------
// BodyPose gains `pub scene: u64` (0: made by the simulation). `id` and the render slot stay as they are (scene_sim.rs:1297).
impl Sim { pub fn extract(&mut self); }                    // publish without stepping
impl SimHandle { pub fn command(&self, c: SimCmd);  pub fn step_once(&self); }     // and it publishes after jobs while paused
// Serialize beside Deserialize on the data.rs types.
```

A game's main, whole:
```rust
let mut reg = Registry::core();
alpine::register(&mut reg);
let scene = Scene::read("assets/scenes/alpine/alpine.scene.ron".as_ref(), &reg, &Overrides::default())?;
voxel_runtime::run(scene, settings, my_game)     // or headless: loop { runtime.frame(&input) }
```

## Crates

**Target, with what each depends on.**

- **crates/voxel-ecs** (new leaf, std only). voxel-sim/src/ecs.rs and app.rs moved as they are, with their three tests. Adds Id, Name, Parent, Ids, IdMint, entities(), kinds_of(), remove_resource. voxel-sim keeps `pub use voxel_ecs::{ecs, app};` so every `crate::ecs::` and `voxel_sim::ecs::` path still compiles. The notes report that none of the four unmerged branches touches these two files.

- **crates/voxel-engine** (as it is, minus the test scene; no serde added). It never learns what a scene or an entity is: it keeps taking Effects, Environment, Camera, BodyInstance lists and TreeDescs.
  - Leaves at the rebuild step: alpine.rs, alpine_place.rs, alpine_effects.rs, noise.rs, and their include_str! in cache.rs:32-36.
  - Gains: the region reader and writer, shapes with sequence numbers, patches, dirty regions and the coarse-cell fix in edit.rs; ListLayer and Masked in new files; Composed::bump and sibling, VoxelModel::from_voxels and bake in place.rs; MaterialRegistry::id; a cache key handed in by the caller.

- **crates/voxel-sim** (on voxel-engine, voxel-ecs).
  - Gains: Serialize on data.rs; the scene id in what it publishes; SimCmd and the per-kind upsert/remove table; extract() and step_once(); Control-set systems that reconcile Spring and GasSource by Id (the first users of StepSet::Control).
  - Later takes Breaker, DigJob and Change from voxel-app/src/scene_sim.rs: they are the engine's break-the-world service, not the test scene's.

- **crates/voxel-scene** (new; on voxel-ecs, voxel-engine, voxel-sim, serde, ron =0.12.3). The only crate that knows text formats.
  - Layer, Stack, Stage, composition, ids, the canonical writer.
  - The file-side kinds and their conversion to the engine's (names to indices, in one place).
  - Registry and the engine's own registrations (core:flat, core:empty, core:box, core:ball), with a fingerprint of that file.
  - Scene (read, build_voxels, apply, set, drain, pick, ground, session, save, reload).
  - The bridge that mirrors sim-homed parts by Id and turns snapshots into draw lists.
  - No GPU: everything in it tests headless.

- **crates/voxel-runtime** (last; on voxel-scene). The one frame that viewer.rs and main.rs both write today, for a swapchain or an offscreen target. The pacing code moves untouched, with the governor, input state, and the fan-out of drained changes to streamer.rebuild, renderer.note_changed_box and the simulation. Until it exists the frame lives in voxel-app/src/live.rs.

- **crates/alpine** (new content crate; on voxel-engine, voxel-scene).
  - alpine.rs, alpine_place.rs, noise.rs.
  - alpine_effects.rs becomes author.rs: `pub fn author(seed, depth, pos) -> Layer`, which holds the spawn search, the shore walk and the storm's placing, and WRITES records.
  - `pub fn register(&mut Registry)` for "alpine:ground", "alpine:boulders", "alpine:forest", "alpine:trees" and the maker "alpine:setting".
  - Its own fingerprint and its own checks (--probe, lake_test's shore finder, sheet_truth's level-ground finder).
  - Until this crate exists the same registrations live in voxel-app/src/alpine_content.rs.

- **crates/voxel-app** (bin `voxel`; name and flags unchanged for tools/measure). main() becomes: flags to Overrides, registry, Scene::read, then viewer or headless. viewer.rs keeps the test viewer's keys, tour player and benchmark, and registers "viewer:flight". mimalloc stays the bin's choice (main.rs:7-11), and every later bin must set it.

**Tests that lean on alpine from inside the engine and the sim** (place.rs:1958, 1992, 2053 and voxel-sim tests.rs:361, by the notes) get a twenty-line content of their own: a flat ground, two box models, three materials.

**Where the three designs disagreed.**
- *Definitions as entities, or as typed tables?* Neither. They are rows in generic tables through the same registry and Change path. An editor then edits a material the way it edits an emitter, without giving the world frame an id, a parent and an off-switch.
- *Sun and wind as a sky block, or entities?* Entities: one of each is a checked limit, and a gizmo and a clock can reach them.
- *Not split:* voxel-engine into core and render crates. voxel-sim already uses only its CPU side.

## Identity

**Entities.**
- An Id is a u64 that is never reused. It is the only thing a file, a save, a command to the simulation or a snapshot carries. An Entity (slot and generation) never leaves its World.
- In a file an id is a string, in one of three spellings:
  - `#` and 13 base-32 characters: minted at random by a tool (63 bits from the OS), so two people adding things on two branches cannot collide.
  - `~` and digits: made by a running session (bit 63 set, from an IdMint counter any thread may hold). Authored and session ids cannot meet, headless runs repeat, and these appear only in saves.
  - A label a person or an authoring function wrote ("storm.cloud"). Its u64 is a hash of the label, checked unique at load. The label is kept, so the file is written back as it was read.
- A label is its own id on purpose. What made that dangerous in the layers design is gone: defining and overriding are written differently. Two definitions of one id anywhere in the stack are an error naming both files. An `over` whose target does not exist is reported and dropped, never spawned as half a thing.
- The display name is a separate field, free to change, never a key.
- A reference (parent, Joint.a) is the target's id string. The canonical writer may add the target's name after a space as a hint for reviewers; the reader ignores it.
- A kind's `refs` hook lists every reference it holds. That gives a dangling check at load (with the nearest spelling) and remapping when things are duplicated or a template is instanced.
- A template's child, when templates land, is mix(instance id, child id), written `instance/child`.

**Definitions.**
- Keyed by (kind, name), so "stone" the material and "stone" the body, or "smoke" the effect and "smoke" the gas, do not collide.
- Names are declared in a table, by convention pack:path ("alpine:tree/larch/07/c", "yard:crate"). They are never derived from a file path: moving a .lvm touches one line.
- Renaming a definition is a refactor. `voxel --rename effect old new` walks every scene under the project root through `refs` and rewrites machine-written files. Hand-kept files it lists for the person to change.
- A model set made by code names its members in a fixed order. A rule layer lists sets and single names, and that list's order is the prefab numbering.

**Materials.**
- Names in every file. The byte is pinned (`id: 6`) where compiled code needs it: a generator declares the (name, byte) pairs it was compiled against when it registers, and the loader checks them.
- A material with no id is given a free byte at compose, from 255 downward in layer then name order. That suits a mod; it is not stable when materials are added, and it says so.
- Every binary file that holds voxels carries its own table of local byte to material name and is remapped when read. Two layers pinning one byte is an error that lists the free ones.

**Code.**
- A generator, rule, model maker or subsystem has a registered name. Its pack has a version its author raises when output changes on purpose, and a fingerprint of its source text.
- The fingerprint goes into the cache key and nowhere else.
- The version, and a probe hash, are recorded in every edit store and save made over it. The probe is the generator's answers for a fixed handful of blocks and placements, taken at open in a few milliseconds.
- A changed generator, or another machine's libm in the tree-growing code, is then detected and said. The scene still opens, marked as standing on other ground. It never refuses: an editor must be able to open a scene to re-anchor it.

**Things too many to be rows.**
- A rule-placed instance is (layer name, corner voxel), in three dimensions. That is what Composed::instance_at and the dig's stood_as already recover, it asks nothing of the rule's code, and it works where there is no ground plane. I chose it over the 2D plot key of the other two designs for those reasons.
- A shape in an edit layer is (layer, seq). The liquid simulation holds shape handles, and seq replaces the Vec position it uses today.
- A changed voxel is (layer, voxel).

**Kinds.** A short name chosen at registration. Renames go through `Registry::alias`. A file's header lists the versions of the kinds it uses where not 1; `migrate` steps one version at a time and only the newest is written.

**Positions.** f64 metres and i64 voxels, absolute, in the world's own space (the generator's), which has no edge. Where the near and far windows stand at a given moment is the engine's and is never stored: no row, no edit, no id and no save holds a number that is relative to a window, to the spawn or to a tree. Nothing stored is f32. (Today the near tree stands at the origin and refuses anything below zero, stream.rs:1261; step 4b ends that.)

**In memory, after load only.** Material u8, prefab index (layer order, then set order), body model number (name order, as data.rs has it), effect and particle-kind index (table order), Entity. All are assigned in one function of voxel-scene from the stage, and none is ever written.

**The project.** The folder holding `project.ron` (name, format, cache folder, the scenes and shared libraries it contains). Paths in a layer are relative to that layer's file. The cache folder and the rename pass are the project's.

## The world has no edge

Added 2026-12-10, on the user's answer to question 1. The first version of this document made one 65.5 km cube the unit of a scene and left anything larger to later engine work. That is withdrawn: a game on this engine may be a generated map thousands of kilometres across, a hand-built yard, or the first with hand-built places standing in it, and the scene format, the entity model and the engine's trees serve all three from the first version.

**What was already unbounded, and what was not.** Read from the code at 6e01763, nothing run:
- Content is asked in i64 voxels (`VoxelSource::classify(origin_vox: [i64; 3], size_vox: i64)`, source.rs), the edit layer is keyed by `[i64; 3]` (edit.rs:227-234), the simulation's poses are `DVec3` (physics.rs:141), and this design's rows were f64 metres and i64 voxels throughout.
- A tree already has a place: `TreeDesc.offset`, "tree coordinates of the world origin" (stream.rs:55), which the far tree uses to stand around the near one (main.rs:2553).
- Bounded: the near tree's root is at the origin and `locate_slot` refuses a block outside it (stream.rs:1261). `Camera.pos` is f32 metres (types.rs:138), exact to 4 mm at 32 km and to 6 cm at 1,000 km. The renderer's frame-to-frame state (history, the temporal start, the light cache's keys, world-anchored patterns in the shaders) is in the near tree's coordinates. The far tree's offset is fixed at start. Each source carries its own offset (`AlpineSource::with_origin_offset`), which is content doing the engine's work.

**The world row.** `voxel_m`, the detailed window's `depth`, the far window, `block`, `place_seed` - and `bounds: Option<(lo, hi)>` in metres. With `bounds`, nothing is outside it: the stack is not asked there and the answer is empty. Without, the generator is asked wherever the camera goes. `depth` sizes a window and is no longer the world's size; a scene's reader that finds no `bounds` assumes none.

**The windows follow the camera (step 4b).**
- A tree's corner is an absolute voxel position, a whole number of *shift cells*. The shift cell is a sixteenth of the root a side: 4,096 m for the detailed tree, 262 km for the far one. When the camera is more than half a shift cell from the middle of its window on an axis, the window moves one shift cell on that axis - any of the three, y included.
- Why a sixteenth and not a quarter: the detailed tree hands over to the far one at about 18 km at 1440p (the notes' formula). Moved by quarters, the camera could stand 16.4 km from the window's edge and the far tree's 16 m cells would show a pixel wide in that direction. Moved by sixteenths it is never nearer the edge than 30.7 km.
- What a shift does to the tree: a node is a 64-bit child mask and the index of its first child, children in a row (`GpuNode`, world.rs:39). The top two levels - the root and its 64 children, 4,096 slots - are written again from the third-level subtrees that are staying, in their new places; the slab that leaves is freed, and the slab that enters is asked of the stack coarse-first, exactly as the streamer refines any coarse region today. Nothing below the third level is touched or re-uploaded.
- What a shift does to everything else: every number relative to the window changes by a whole shift cell *in the same frame* - the camera's place and last frame's, the history's reprojection, the depth pyramid and the temporal start, the hot boxes, the lists of bodies, gas grids, sheet tiles and particles. The light cache's keys and every pattern a shader anchors to the world (voxel shading, ripples, wind, smoke's cubes) are made of window coordinates plus the corner, modulo their own period, so they do not move at all. The check is a picture: the frame before a forced shift against the frame after, camera at rest, must differ by no more than two frames at rest do.
- The engine asks the stack in absolute voxels: it adds the corner where it calls `classify` and `sample_block`, once. `with_origin_offset` goes, and a generator never knows there is a window.
- `Camera.pos` becomes f64 at the engine's API; f32 is the renderer's, relative to the window. The simulation is already f64 and asks the stack in absolute voxels; its lists handed to the renderer are converted in the one place they are handed over (Live::frame, step 4).
- The far tree is the same mechanism at 16 m, shifting every 262 km. A scene with `bounds` smaller than a window never shifts.
- The cached trees are of one corner. The key gains the corner; two are kept per kind as now. Starting somewhere new is a build, and the quick start shows the coarse world at once as it does today.

**Authored places come and go with the camera.**
- A layer may say where it is: `region: Some((lo, hi))`, metres. Such a layer is a *place*: a settlement, a dungeon's surface works, one building site. A scene lists places as it lists any layer, or by folder (`Places("areas/")`), and keeps for each only its header - name, box, file hash, and the ids and names it defines - in `places.index.ron`, which the writer keeps and open verifies against the files' hashes (a stale index is rebuilt and said so, never trusted).
- A place is made resident when the camera comes within its `reach` (default: the hand-over distance and a margin, so it is in the tree before it could be seen) and let go beyond that and half as much again. Becoming resident is what opening a layer is: its rows join the stage, its models load, its list placements and edit regions are laid in by `Streamer::rebuild` over their boxes. Letting go is the inverse, by the same `Live::changed`.
- Ids stay unique across the whole scene whether resident or not: the index holds every place's ids, so a duplicate is an error at open naming both files, as for any two layers. An `over` whose target is in a place that is not resident waits with that place and is applied when it comes; it is reported as dangling only if the index has no such target.
- Edit layers: region packs are read as the camera comes within reach and dropped behind it. `shapes.ron` is one file per 1,024 m cell a shape's bounds touch, so a crater field 400 km away is not read at open. A layer's `seq` is still its own, scene-wide.
- The session layer is no exception: a session region that is far from the camera and at rest (nothing afoot in it, `Edited::afoot`) is written to the session's folder and dropped, and read back on return. A journey of any length does not grow memory, and a save is then the flush of what is still dirty and the manifest.
- Simulation entities: a body asleep beyond the simulated distance is parked with its region - a row in the session's region file - and woken when the camera returns. The first version keeps them resident, counts them against `memory_budget` and reports; parking is its own measured step (after step 13), because it is the simulation's and not the format's.
- Rule placements are nothing on disk anywhere, as before, and their instances are (layer, corner voxel) in i64.

**What a massive hybrid map is, in files.** `world` with no `bounds`; one generator row; its rule layers; `Places("settlements/")` holding one layer file a settlement, each with its `region`, its Exclude over the forest, its models, its placed entities and its edit layer. Open reads the scene's own rows and the index. Flying 300 km makes two window shifts of the far tree's reckoning and seventy of the near one's, and whatever settlements lie along the way are resident each for as long as they are near.

**What this does not give.** A planet (a world that curves, or wraps), several worlds in a scene, or authored places seen from past the hand-over - that last is the limit of question 6, unchanged. The format's reach is i64 voxels: at 6.25 cm, 5.8e14 km each way.

**What it adds to the steps.**
- **Step 2**: the `world` row is read with `bounds`; alpine has none. The alpine stack is still built as today (one corner, at the origin); nothing moves yet.
- **Step 4b (new)**: the windows follow the camera. Below.
- **Step 6**: `region` on a layer, `Places(..)`, the index and its verification; a place resident or not; a waiting `over`.
- **Step 11**: an edit layer's regions and shape cells read within reach and dropped behind; the session's dirty regions written out and dropped when far and at rest.
- **Step 12**: the fixture gains a second hamlet 300 km from the first on the same generator.
- **Step 13**: a save is the flush and the manifest; loading a save reads only the regions near where the player stands.

## The voxel world: layers, edits, regions, saves

**The stack and how it is built.** The stage's `layer` rows, weakest first, become:
- the generator (a near instance, and a far instance from the same row when the world has a far tree);
- every Placed layer folded into one `Composed::over_base(ground, block, place_seed)` in row order;
- one Edited per authored Edits layer;
- one Edited for the session on top, always there and empty at open.

For alpine that is exactly what main.rs:2396-2407 builds: one Composed and one Edited, with no wrapper added. It uses two AlpineSource instances where a run makes three today (main.rs:2249, 2464; alpine_place.rs:131). The first loader accepts the shape Generator, Placed*, Edits*, because that is what the engine is tested for.

**Two stacks when there is an overlay.**
- `procedural()` is the generator and the rule layers only.
- `voxels()` is that plus list layers, masks and edits.
- When a scene has list layers, Exclude boxes or removed instances, the live Composed is a `sibling` of the procedural one. It shares the base, models and coarse tables, and its rule layers are wrapped in Masked.
- Rule layers are wrapped only when something is removed at open, or when the scene is opened `editable`. The benchmarked alpine scene is therefore never wrapped.
- List models are the list layer's own (unshared, in a slot array that grows). They are never in the prefab table or the cache, so dragging a new model into an open world needs no reopen and no new key. The price is that identical hand-placed copies do not share subtrees yet.
- The cache builder and the background build after a quick start are handed `procedural()` and nothing else. Today the background build is handed the Edited (main.rs:2412-2418) and can bake a dig into the cache.

**What each kind of layer is on disk.**
- **Generator:** one row of text. Nothing generated is stored.
- **Placed by rule:** text. Its instances exist nowhere.
- **Placed by list:** the entities carrying `Placed`. A binary instance table for tens of thousands of props is reserved, not built.
- **Removed instances:** `over.removed`, sorted corner voxels per layer. Keep-out volumes are Exclude entities.
- **Edits:** a folder NAME.edits/.
  - `shapes.ron` is text: seq, Ball or Box, material name, optional top. The f64 geometry must round-trip bit for bit, because membership is a float compare.
  - `r.X.Y.Z.lvr` are binary packs, one per 256 m cube: one building site, so a merge conflict is "mine or theirs" for one site.
  - A pack holds: magic and version; voxel size; region key; the generator's name, version and probe; a content hash; a material-name table; a table of (16 m sub-block, offset, length); then each sub-block deflated on its own.
  - Per 1 m chunk inside a sub-block: a key, a flag byte (all changed; all one material), the 512-byte bitmap unless all, and one byte or one per changed voxel.
  - Writing a region re-deflates only its dirty sub-blocks.
  - By the notes' model: a 2.2 m blast is about 4 kB, a house 16-300 kB.
- **Model:** `.lvm` binary (size, block, pivot, material-name table, run-length voxels, deflated). A hand-kept `.import.ron` sits beside it when it came from a .vox or a mesh.

**Edits: two heights, one type.**
- Authored edit layers sit under the session layer. The simulation's handle (WorldVoxels.edits, Settling, Flow) is the session's. So rubble, digs and run water never touch authored content, start-again is clearing one layer, and a save is small.
- `ground: true` makes what a layer puts in count as ground (a sculpted bank does not fall when undermined).
- `standing` decides what authored water is. The liquid code takes any liquid voxel the session layer has not changed for the world's own and floods a new hollow from it without limit (fluid.rs:184-199).
  - `standing: true` keeps that: a hand-made lake.
  - `standing: false` (the default) stamps the layer's liquid voxels into the session layer when a session starts. The simulation then owns them as poured water, and a pond is the water that was put in it.

**A fault to fix before any edit is stored.**
- The fault (confirmed): Edited::sample_block does nothing with single voxels for cells wider than 16 voxels (edit.rs:998-1010), while classify says Mixed (edit.rs:881-895) and kept_empty passes the question to the inner source (edit.rs:905-909). A block holding only put-in voxels samples empty at 4 m cells, is unlinked, and is not looked into again.
- The fix, inside edit.rs: keep an exact count per chunk of voxels put in, and per index level a count of chunks that hold one. Update the levels only when a chunk's count crosses zero. A coarse cell that holds one is filled, with the material of the first such chunk in key order.
- Why exact counts: an insert-only index would leave phantom cells where water ran or rubble was dug again, and a load would change the picture. Counts are a function of the layer's state alone.
- edit.rs is not one of the fingerprinted files (cache.rs:32-40), so no cache key moves.

**The hybrid case.** A hamlet in the alpine valley is one more layer file (areas/hamlet.layer.ron) in the scene's `layers`. It holds:
- an Exclude entity naming "forest" and "boulders" (Masked drops their placements inside it and thins their coarse stand by the covered share);
- its models (.lvm);
- a list layer "hamlet.props" and the Placed entities for houses and fences (Composed makes every coarser view of them);
- an Edits layer "hamlet.ground", `ground: true`, with shapes for the terrace and cellar pits and region packs for fine work;
- its emitters, springs and lights.

Nothing of the valley is copied. Built things are meant to end as models: the editor's bake turns a box of an authored edit layer into a .lvm and a placement and removes the voxels. By the notes' model a village is 200-450 MB as edits in memory and a few MB as models placed.

**Make it mine.** Picking a rule's tree gives (layer, corner). One Group change adds the corner to `removed` and adds a Placed entity. A list layer bakes any model that is not a plain grid (VoxelModel::bake), because a tree model answers only for block-aligned cubes and a promoted tree must be free to move off the grid. Beyond the distance a rule lists its instances one by one, a single removal is not seen. That is a stated limit.

**Huge worlds.** (How the windows move and how authored places come and go is [The world has no edge](#the-world-has-no-edge).)
- The generator and rules cost nothing on disk at any size.
- Changed voxels are by region file with 16 m sub-blocks, each readable alone. A layer's regions are read as the camera comes within reach of them and dropped behind it; nothing of an edit layer is read whole at open but its index.
- Entities are by layer file. A layer that says where it is (`region`) is resident only while the camera is near; a layer that does not is resident always.
- `memory_budget` is of what is resident. Open refuses with an error, not a report afterwards, when what must be resident at the start would pass it; a region that would pass it while playing is refused the same way, by name. A report per layer and region gives bytes on disk and in memory.
- A scene has no size. `world.bounds` gives one an edge when its author wants one.

**The far tree.** The generator supplies coarse terrain. Authored and play-session voxel edits project onto it in absolute world coordinates. A live edit rebuilds both trees, and a private edited build leaves the on-disk procedural caches untouched. A 512 m wide, 1,024 m tall stone tower changed 22 pixels of the clear 1440p skyline from 204.8 km away and eight pixels from 409.6 km. Each distance was tested looking east and west. Saving and reopening with a reassigned stone material ID reproduced every byte of each image. On arrival, the detailed tree distinguished a single 6.25 cm air cell inside each 204.8 km tower from the adjacent stone. At ±2,000 km, reopening restored a single placed voxel with air on both sides. Run `cargo test --release -p voxel-scene --test distant_landmarks` and, on Vulkan hardware, repeat with `-- --ignored --test-threads=1`. Placed model silhouettes and far forest exclusions have separate acceptance checks.

On the Alpine edit stress route, revealing buried terrain beyond the invalidated cells initially caused a stale far subtree. The boundary is now one far voxel on each side of the edit at every LOD. The 300 m route matched fresh builds over 61,133,632 near and 43,446,116 far nodes. The 6 km route matched over 46,770,071 near and 43,362,927 far nodes, and retained the distant edited wall. All four procedural variants retained their pre-session near and far hashes. The Alpine plain, all-effects and flight images differed from the file-backed reference by 0.0415, 0.0237 and 0.0440 out of 255 on average. The yard baseline includes its newly suspended crate.

**The cache and its key.**
- key = hash of: engine_fingerprint, the tree format, the world row, the material table's baked fields (id, albedo, the four flags), and for the generator and each rule layer in order its name, its pack's fingerprint, its parameters and its model names.
- Parameters are hashed after they are parsed into their typed struct with defaults filled, through a hashing serde Serializer. A changed default moves the key; the writer's number format cannot. Then come the build parameters (anchor, generation angle).
- An audit test changes each world-deciding input (a default in core:flat included) and asserts the key moves, and changes each that is not (an emitter, a name, a hand placement, an edit) and asserts it does not.
- List placements, masks and every edit layer are not in the key. The cached tree is the procedural world. After load, their boxes are merged per 64 m cell, sorted nearest first and handed to Streamer::rebuild (stream.rs:1059-1070).
- The proof is a test: load the cached procedural tree, lay in the overlay, drain to idle without moving the camera, and compare LV_WORLD_HASH with a fresh build of the full stack.
- With `--no-stream`, and for LV_WORLD_HASH, a scene that has an overlay builds its tree from the full stack and leaves the cache alone. The nine measure scripts that pass `--no-stream` still see everything.
- Files are `.cache/<scene>/near_<key>.lvw` and `far_`, two kept per kind per scene.
- A shipped hand-built scene can be baked (`voxel --bake`: the full authored stack, keyed by authored_rev) so a town does not lay in every house at launch. This is later and needs no new format.

**A variant, a mod.** alpine-bare.scene.ron in full:
`(format: 1, name: "alpine-bare", role: Scene, layers: [File("alpine.scene.ron")], over: (hide: {"layer": ["forest"]}))`
A mod is a layer the game lists above the scene.

**A save game** is the session layer written to a folder, over a named scene.
- `save.layer.ron` holds: over_rev, the generator's version and probe, the clocks, removed instances, entity overrides (a body that moved: Transform and Motion), entities made in play (a broken-off piece carries its grid of at most 512 voxels inline), `off` for authored things that are gone, and the player's view.
- `session.edits/` holds digs, settled rubble and run liquid.
- Registered binary state: `water.lvt` (wet or taken sheet tiles: depths, held and cut bitmaps; no flux) and `liquid.lvf` (the liquid's fed map and floods by seq).
- Never saved: gas grids, live particles, contact impulses, the physics chunk cache, lighting and picture history.
- Saving in the first version is at rest: pause, wait until nothing is afoot (Edited::afoot) and no fallen tree is being written, take the simulation's state through a snapshot, write temporary files, then write save.layer.ron LAST. It names every file with its hash, so a save without it, or with a hash that fails, is refused and the previous generation is used. Two generations are kept.
- Loading: open the stack with the save on top; the cached tree is the procedural world's; the session packs go in before the streamer starts.

**When the ground changes under stored work.** The scene opens (edits are absolute voxels and still apply) and says so once with both versions. Nothing is re-anchored.

## What an editor does

Everything an editor does is one of three things: read the list, apply a Change, ask a question. All three are text-capable (ids, kind names, field names, RON values), so the same calls serve an editor in the engine's window or in another process.

**List.**
- `Scene::list()` gives every entity: id, name, parent, tags, kinds, the layer that defines it, whether a maker generated it, whether it is off.
- `Scene::defs(kind)` gives the materials, effects, models, voxel layers, world and subsystems. They are edited through the same calls.
- A rule layer is one row; its million trees are never rows.
- The stack's layers are the layer panel, one of them the write target.
- While playing, session-made things are in the same list under their `~` ids, and bodies' live poses are read through the same `get` (Transform comes from the last snapshot by id).

**Select and pick.** `Scene::pick` marches the top Edited, which is what Breaker::look does today. The caller chooses what a ray passes through: an editor hits what is drawn, a dig tool passes foliage.
- A voxel hit is asked of the placement layers and answers `Instance { layer, model, corner, entity }`, with the entity when it is hand-placed.
- Bodies are tested against the last snapshot's boxes and answer their Id.
- Things with no voxels (emitter, zone, cloud, view, spring) are picked by the bounds their kind gives.
- It runs on a click and takes the edit layer's read lock, so it is never called on the frame path. Hover and drag-to-surface use the same march on a worker thread, polled the next frame. That is built with the editor.

**Move, rotate.** `apply(Set { Transform.at / .rot })`. The kinds on the entity and its children say who must hear:
- Emitter, zone or wind zone: the effects version moves.
- Cloud, or the Sun: a cloud bake, done between frames (it waits for the device).
- Placed: its old and new boxes, from ListLayer::move, with Composed::bump.
- Exclude: its old and new boxes.
- Body, Spring or GasSource: a SimCmd by Id.
- View: nothing.

A gizmo drag uses the typed `set` while the mouse is down and one `apply` at release, so undo is one step. Moving a parent moves its children. Snap to ground is the editor asking `ground()` and writing the height; no rule is stored.

**Edit a field.**
- `get(target, kind)` gives every field with its text, defaults included, so the inspector shows what exists.
- `apply(Set { field })` writes that one field into the target layer.
- If a weaker or hand-kept file defines the thing, the change lands as an `over` of that one field in the target layer. The row shows both layers, and later edits to the other fields of the original still come through.
- `schema()` and `hints` give types, enum variants, units, and "name of an effect" pick-lists.
- `field_cost` lets the editor warn before a change that reopens the world: a material's colour is a re-upload, its class a reopen.
- Unknown field: an error with file and line, nothing applied.

**Undo and redo.** `apply` returns the inverse Change; the editor keeps two stacks. `Group` is one step. For voxels the inverse is an EditPatch: what the layer said of the box before (EditLayer::capture), restored by restore, which returns the box to rebuild. Brushes write the target authored layer directly. They do not go through Breaker::dig, whose thrown bodies and settled rubble are play.

**Save and load.**
- `save()` rewrites each dirty machine-written layer canonically (order kept, defaults left out, shortest round-trip numbers), to a temporary file and then renamed. Each dirty edit region is written likewise.
- Opening a scene and saving with no change writes byte-identical files. That is a test from the first step that has a writer.
- Hand-kept files (role Defs) are never rewritten.
- A file that cannot be read is renamed aside and reported, never overwritten.
- Merging: layer files merge as text; random ids do not collide; a region pack is mine-or-theirs per 256 m; two new shapes with one seq are renumbered at load in file order, with a note.

**Play and stop.**
- `play()`: the write target becomes a fresh session layer; the session Edited is already on top and empty; finite authored water is stamped into it; the simulation is built from the stage and started.
- Everything play does lands in that layer, that Edited and the simulation, whether it comes through `apply` or the typed `set`.
- `stop()`: the simulation is dropped; EditLayer::clear on the session returns the boxes it touched and they are rebuilt; session-made entities are removed and overridden parts are recomposed from the layers under; the view is restored.
- No copy of the world is made. A test holds it exact: the authored layers' bytes and the world hash are the same before play and after stop.
- In edit mode the simulation is present but paused and publishes without stepping, so authored bodies are drawn and can be picked while nothing settles into authored layers.

**Hot reload.** The app polls file times about once a second, off the frame. `reload(file)` recomposes and compares the two stages row by row. Each difference has its kind's cost:
- nothing, an effects rebuild, a re-upload, a cloud bake, or boxes rebuilt: applied through the same path as a Change;
- World (generator parameters, a rule's model set, a material's class, the layer list): answers `NeedsReopen(why)`.

Reopening the voxel world under a living window is the runtime replacing GpuWorld and Streamer. It is later work, and the process-wide state in its way (one BUILD_STOP static, world.rs:953; process::exit in cached_world, main.rs:382) is removed in the steps.

## Later features

Each is a new kind, a new variant of something the file already has, or a new reader of Transform. None needs a new format.

**Free placement, any position and angle.**
- The file has it now: `Transform.rot` on a Placed entity, about the model's pivot, so no placed record moves when turning lands.
- Position to the voxel works from the hand-placement step. List models are unshared and changeable in a living world.
- Engine work, in order: the 24 axis orientations as turned copies of a model; then any angle as a copy re-voxelised for its angle, with coarse views made from that copy.
- Until then a turned Placed loads with one warning and stands unturned.

**Templates** (a house with its door, hinge and torches as data) land with free placement.
- A `template` def names a layer file. An instance is a record with `from: "harrow:house/a"` and its own Transform.
- The file's entities come along under ids `instance/child`, as children of the instance.
- A stronger layer changes one with `over: { "weaver/torch-door": (..) }`. That is the composition there already is, used once more, so no second override system is needed.
- No nesting in the first version.

**.vox and voxelised meshes.**
- A `model` row `from: File("x.lvm")`, with a hand-kept `x.import.ron` beside it: the source file, and palette index or mesh material to material name.
- The importer writes .lvm through VoxelModel::from_voxels.
- A palette entry maps to the nearest existing material within a tolerance, else to a new one. Past 255 it fails, listing the counts and the nearest candidates. Nothing is quantised silently.
- A body from a model is `Body (model: ..)`, already in the kind.

**Mesh characters that are not voxels.**
- A `mesh` def kind (asset path, import record) is a third kind of asset beside models and effects.
- A `Mesh { asset }` part goes on an entity with a Transform, drawn in the overlay pass where bodies and particles are.
- Poses are published previous-and-current, as BodyPose is, so they are smooth at 250 fps.
- A `Character` part is mirrored into the simulation by Id through `sim_part`, as a kinematic body with a controller in StepSet::Control. The simulation has no kinematic body today; that is the engine work.

**Local lights.**
- A `Light { color, intensity, radius_m }` part. The yard carries one as text today.
- The bridge keeps a flat list of the nearest N to the camera, rebuilt on change or when the camera crosses a coarse cell, and the renderer takes a list as it takes bodies.
- Emissive voxels need no format: `emission` is in the material row and no shader reads it yet.

**UI.** Not scene data. It is one more record call in the overlay pass, nothing when empty, at window resolution. The editor's gizmos draw from Transform and `bounds`. Text get and set by kind name is the inspector's whole contract. The runtime hands the UI the frame's input and the pick.

**Audio.** A `sound` def kind and an `AudioSource { sound, gain, radius_m }` part. The listener is the active View. The mixer has its own thread and is handed a flat list when the scene's version moves.

**Waiting on the same ids and rows, with nothing built now:**
- **A second voxel world** (a planet, a ship's interior). `world` rows are keyed by name and a `layer` row names its world (default "main"). An entity would carry the world and place it through `parent`.
- **Attachment to a simulated body:** a lamp on a ship.
- **A felled tree** saved as a removed corner and a posed body, in place of its voxels.
- **A height layer** for sculpting at the square kilometre.
- **A model voxel that carves.**
- **An authored clock** that moves the sun.
- **Gravity** as anything but one vector.

## Cost

I measured nothing. Costs are read from the code, and every step's check includes the frame times.

**Per frame: nothing that grows with the scene.**
- The renderer is handed the same `&Effects`, `Environment`, `Camera` and body, gas and sheet lists as today. Effects and Environment are values the scene keeps, rebuilt only when a Change or a typed `set` moves their version. In a flight that is never, and debug builds assert zero rebuilds during the benchmark flight.
- The scene's ECS world is not walked per frame by anything. `drain` returns an almost-always-empty list: the drain the viewer does today, in one place where there are about ten.
- The nearest-N choice for clouds, zones, emitters and lights runs only when a scene holds more than a table and the camera crosses a coarse cell. For alpine it never runs.
- Removed along the way: one std::env::var_os per body per frame (scene_sim.rs:1283).
- Two rules, asserted in debug builds:
  - No code on the frame path waits on the simulation. Commands are sends; answers come in snapshots.
  - No code on the frame path marches the voxels. `ground()` is the generator's Terrain or None; `pick` is for clicks.
- A cloud or sun change bakes between frames, as set_effects must today.

**Per step.**
- The simulation's world and schedule are as they are.
- BodyPose grows by a u64: at 2,400 bodies, 19 kB more in the snapshot cloned each step.
- Spring and GasSource are one Control system over a handful of entities.
- A command is one send over the existing channel. Its RON is parsed on the simulation thread, only when something changed.
- The render slot stays `id % 4096` with the simulation's small indices. Scene entities live in the other world, so nothing there changes.

**Alpine's voxel path.** Unchanged in shape: one Composed, one Edited, no Masked, no second edit layer. The coarse-cell fix adds a counter update inside EditLayer::set under the lock it already holds. It touches the index levels only when a chunk's count crosses zero, and is measured with the liquid moving 4,096 voxels a step.

**At load.**
- Parsing about 40 kB of RON and spawning about 25 entities.
- The physics data is parsed once where it is parsed twice today.
- The probe hash takes a few milliseconds.
- Everything heavy is unchanged: tree models in a few seconds, the world from the cache or about 40 s of build.
- Two AlpineSource instances in place of three after the move, each with a height store of up to about 150 MB by the notes.
- A scene with an overlay pays for laying it in: boxes merged per 64 m cell, nearest first. That cost is measured for 1,000 and 100,000 placements before any scene relies on it.

**Disk.**
- Scene text is in kilobytes; region packs are per the notes' model.
- The cache is two files per kind per scene (alpine's pair is about 0.93 GB today).
- Saving a scene or a game never touches the cache.
- There is one rebuild of the cached worlds in the whole path, at the step that touches the fingerprinted files. It is about 40 s and leaves the old files for the keep-two rule to drop.

## Steps

Each is small, leaves the engine working, and has a check that must pass before it is merged.

### Step 0: Land what is in flight; write down what must not move

No engine code.

Four branches are unmerged (fix/midair-freeze, smoke/own-layer, water/lake-in-motion, water/meets-physics), and by the notes they rewrite much of scene_sim.rs. Until they land, only new files are written.

One new script, tools/measure/scene_golden.sh, prints in one block:
1. The 'loaded cached near world' and 'loaded cached far world' lines of a plain headless run.
2. LV_WORLD_HASH for --no-placed, --scene-forest, --no-forest, then the default, in that order. The cache keeps the two files written last (cache.rs:20), so the default must be written last.
3. Two stills at the spawn: '--no-stream --no-effects --frames 96' and '--no-stream --frames 300'.
4. '--stream-test 300,0,0 --edit-test' and lod_truth.sh forest.
5. --blast-test, --hang-test, --lake-test and --spring-test counts.
6. The benchmark flight's last frame and its times, with ab_time.sh.
7. cargo test --workspace.
8. The LV_TEST_ROUND_TRIP result as it stands today (TODO.md:49-51), so later tests are not blamed for it.

Headless only; nvidia-smi is checked first and the user's viewer is never killed.

**Check.** The script is run twice on one binary (A against A).
- Every hash and count line is identical between the two runs.
- Each still is compared with 'voxel --diff a.png b.png 0'. A still that differs from itself gives the tolerance used for it from then on.
- The flight's median and slowest hundredth from the two runs give the noise band.

The block is committed beside the script as the golden text.

### Step 1: An edit that stands alone is seen at every cell size

edit.rs only, which is not one of the fingerprinted files, so no cache key moves.

Exact counts of voxels put in per chunk, and per index level counts of chunks that hold one. A coarse cell that holds one is filled. The index levels are touched only when a chunk's count crosses zero.

**Check.** - New case in --stream-test --edit-test: voxels put 40 m above the ground, the camera moved 6 km off and back. Streamed and fresh trees agree. On the binary before this step the same case fails, which shows the test can see the fault.
- Phantom test: pour water down a slope, let it run off, compare the tree's hash with a fresh build, then write the layer's state out and in and compare again.
- The golden block is unchanged.
- --lake-test and --spring-test step times are inside the noise band, with the liquid moving its 4,096 voxels a step.

**As done (2026-12-10).** The fix is as written. `--stream-test --edit-test` puts a piece of wall in the air six kilometres from the camera, tells the streamer, and asks the streamed tree whether the wall is a cell of it: "nothing within 193 voxels of it" on the binary before, a cell after. A second piece is put where the camera is going before it goes, with the streamer settled where it stands first, and is in both trees when the camera has come. Three unit tests in edit.rs hold the counts (a voxel is a cell at every size; one taken over by a shape is counted out; the same layer answers the same however it came to be). The state written out and read back waits for step 11, which writes it. The golden block moved by one line, the engine's test count. `--lake-test` and `--blast-test` take what they took, old and new binary interleaved twice. (The camera moved off and back, as the check was written, is part of the test since the commit after: what had stood in its way was the test's own fault, not the streamer's - Risks.)

### Step 2: The alpine scene opens from a file, through a registry

New crate voxel-scene: Layer, Stack, Stage, Registry, Scene::read and build_voxels, core:flat and core:box.

New voxel-app/src/alpine_content.rs registers a maker 'alpine:scene' and a generator 'alpine:stack', whose bodies are today's lines moved verbatim:
- compose_all / compose / the bare source by the same three flags;
- the far AlpineSource;
- the spawn search;
- alpine_effects() and alpine_tour() handed over whole as Prebuilt;
- the two cache tag strings of main.rs:2364-2378 and 2468-2473.

assets/scenes/alpine/alpine.scene.ron is then four lines:
(format: 1, name: "alpine", role: Scene, needs: ["alpine"],
 layers: [Made(by: "alpine:scene", with: (seed: 1337, depth: 10))])

main() binds the same local names from the Scene, so nothing below them changes. --seed, --depth, --no-far, --no-placed, --no-forest, --scene-forest, --sun-az, --sun-el, --haze, --exposure and --pos fill Overrides. '--scene <name|path>' is new, default alpine. cached_world returns an error instead of exiting the process.

assets/scenes/yard/ in its first form: flat ground, its own materials, a sun, a start view. Its cache key is the new one from the first day (resolved values, with the fingerprint of the file holding core:flat).

No file of voxel-engine or voxel-sim is touched.

**Check.** In this order:
1. 'git diff --stat' shows no path under crates/voxel-engine or crates/voxel-sim.
2. With the golden binary's cache in place, the new binary's first run logs 'loaded cached near world' and 'loaded cached far world': the keys are byte for byte the old ones.
3. The twelve LV_WORLD_HASH numbers (default last) equal the golden text.
4. A unit test opens the file and compares against direct calls: the material table's gpu_bytes(), the Debug text of Effects, the tour, and the start point bit for bit.
5. Both stills at --diff 0 (or step 0's tolerance); --stream-test --edit-test; lod_truth.sh; the four simulation counts.
6. The flight's last frame equals the golden one and its times are inside the noise band, old and new binary interleaved, two runs each.
7. '--scene yard --frames 96' draws flat turf and '--scene yard --stream-test 20,0,0' passes; these become the yard's golden lines.
8. The key audit test passes for the yard: each of core:flat's parameters and defaults moves the key; a name or an entity does not.

**As done (2026-12-10).** The crate and the two scenes are as written, and the checks pass but for one line of the golden block that turns out not to be a value (check 5, below). What the text left open, or the code said otherwise:
- *What the flags fill.* `--seed`, `--depth` and the three source flags put, in the place of the layer `alpine:scene` makes, the same maker's layer asked otherwise (`Overrides::replace`; a made layer is named there by its maker, since what it would be called is not known without making it). `--pos` is `Overrides::anchor`, and a maker is handed it (`Build::anchor`): for alpine the place the world is built around is the place its storm and its tour stand from, as it was. `--sun-az`, `--sun-el`, `--haze` and `--exposure` are `Overrides::set` on `?Sun`, `?Air` and `?Spawn` - "the one entity that carries this kind", because a command line cannot know what a scene calls its sun - so the layer alpine's maker makes has a `sun`, an `air` and a `spawn` entity now, and the camera of any scene looks as its start view does unless `--yaw` or `--pitch` says.
- *A generator is registered with the type of its parameters* (`Registry::generator::<P>`) and not handed their text: the registry reads `with` as `P` and takes the key of that, which is what "hashed after they are parsed into their typed struct with defaults filled" asks.
- *`core:flat` is a shell,* three cells deep at every size of cell, with `buried` saying what is under it - as the alpine ground is. Solid all the way down the yard was a plain of stone: the tree builder makes one block of sixty-four solid ones, of the material most of them are (world.rs, `assemble`), and half a metre of turf on stone, its top on a block's face, has no block that is mostly turf.
- *The cache.* A world whose pack gives a legacy tag is kept where the engine has always kept it (`cache::slot_path`, which is relative to the working directory, and is where the engine's own background build will write the full world after a quick start). Any other is kept as `<the project's cache>/<scene>/<kind>_<key>.lvw`, through `cache::save` and `cache::load` with a path made here: no file of the engine is touched, and a second scene's worlds push none of the first's out. Such a world is never begun coarser, because the engine's deferred build names its file by the tag. The engine's part of the new key is `cache::content_fingerprint()`, the test scene's files among them, until the engine has a fingerprint of its own (step 9).
- *The project* is the folder that holds `project.ron`: looked for upward from the scene's file, or for a scene asked by name from the program's own file, and failing that from the working directory.
- *Below the bindings in `main()`* nothing changes for what is alpine's alone - `--probe`, `--lake-test`, `--sheet-truth` and two diagnostic switches take that scene's own source through `scene.content::<AlpineSource>()` and say so of a scene that has none. The five lines that asked that source how high the ground is (`--agl`, `--vista`, the benchmark path, the viewer's ground) ask the scene's `Terrain`, since a scene made of other ground has to answer them too. The cache's two functions moved into the scene crate with the lines that called them.
- *Left to the steps that need them:* ids as numbers (rows are keyed by the id's text), `removed`, saves and their header fields, a turn by quaternion, a material's `matter`, bytes for materials that pin none, `Terrain::water_m` and `field`, `Ground::this`, a kind's `Default`. A tour is handed over through `Prebuilt::content`, the door by type, because its type is one of the test scene's.

The checks, on the tree as committed, old binary and new turn about where two were run:
1. No path under crates/voxel-engine or crates/voxel-sim.
2. The first run loaded both cached worlds (63594009 and 43452725 nodes).
3. The twelve numbers are the golden text's.
4. Three unit tests in alpine_content.rs: the file against the calls, bit for bit (and the sun, air and view against what the command line's defaults made); the cache's file names and keys for eight sets of flags against the two texts as they were; the four sun and air flags against what `main()` made of them.
5. Stills against the golden run's: 0.041/255 and 0.023/255 in the mean, 0.035% and 0.002% of pixels beyond 8/255, as the golden binary is from itself. The streamed trees match fresh builds with edits; `lod_truth.sh` gives the golden colours (one of twelve numbers 1/255 off, as it is from itself). The lake's and the spring's counts and the hang test's five lines are the golden text's. **The blast test's line is not:** "hanging 0" where the golden text has "hanging 1" - and that count is 0 or 1 from one run to the next with either binary (old 0, 1, 1; new 1, 0, 0, turn about), so the line cannot be held to a value. It is left in the golden text as step 0 wrote it.
6. The flight's last frame is 0.043/255 from the golden one, as the golden one is from itself. The flights that do not stream: 2.75-2.77 ms old, 2.76-2.78 new; the walk 2.69 and 2.71, the strafe 2.63-2.64 and 2.63-2.65, the turn 3.80-3.83 and 3.78-3.82. The flight that streams is 2.87 ms from both, and 3.1 now and then from both.
7. `--scene yard --frames 96` is flat turf to the horizon, and `--scene yard --stream-test 20,0,0` matches a fresh build (6.0 M nodes, built in 0.24 s). They are part 9 of the golden script, with the yard's world hash; its still is 0.17/255 from itself in the mean.
8. The key audit is a unit test of the scene crate (scene.rs): twelve changes that move the key, three of what the build is asked, five ways of writing or leaving out a default that do not, eight changes of names, entities and shading that do not.

Beyond the checks: a quick start with nothing in the cache gives the same coarse worlds (their hashes), under the same file names, and builds the full ones in the background under the same names, from both binaries; and a still with `--sun-az 200 --sun-el 20 --haze 0.00003 --exposure 1.3` is 0.042/255 from the old binary's.

### Step 3: The simulation built by the scene

A `sim` table (in the maker's layer for alpine, written out in the yard): subsystems named, the engine keeping their order.

Scene::simulation() returns the Sim, the library, the settled boxes and the Breaker from ONE parse. It replaces the hand-written build + settling + Breaker::new at the seven sites in main.rs and the one in SceneSim::start.

The gases' wind formula moves to the scene crate. Material constants become `scene.material("water")` and the `sheet-liquid` role; the lookup scans the registry's names inside voxel-scene, so material.rs is not touched.

The bodies of Breaker, DigJob and Change are not touched.

**Check.** - --blast-test, --hang-test, --spring-test and --lake-test print the golden counts.
- cargo test -p voxel-sim passes unchanged.
- A headless dig still equals the same command on the golden binary (--diff 0).
- 'grep -c PhysicsDefs::load crates/voxel-app/src' is 0.
- 'grep -n "mat::" crates/voxel-app/src' finds only alpine_content.rs and the alpine-only tests.
- '--scene yard --bodies 20 --frames 400' shows the yard's own crate kind at rest on the turf.

**As done (2026-12-10).** The table, the parts and `Scene::simulation()` are built, and the checks pass. What the text left open, or the code said otherwise:
- *Which crate, and the Breaker.* `Scene::simulation()` is the scene crate's, which now leans on voxel-sim (as the crate list above has it). It returns the Sim, the library and the settled boxes (`Simulation`). The Breaker it cannot return: that is voxel-app's until step 14, and the scene crate cannot know the app. So the places that dig call the app's `scene_sim::simulation(&scene)`, which is `Scene::simulation()` and then `Breaker::new` on what it made (`Simulated`: the four things). The one parse holds all the same: the breaker takes what each material is to a body from the simulation just made (its `Matters`), where it read the physics file a second time. That line, the one that read the file, and one more (below: a part left out) are all that changed in `Breaker`, each in `Breaker::new`; `DigJob` and `Change` are as they were. The two diagnostic places that never dug (`LV_TOPS_CHECK`, `LV_TRUTH_SIM`) call `Scene::simulation()` itself, and get the rubble, liquids and sheets they did not have before with it.
- *A part is registered with the type of its row* (`Registry::subsystem::<P>(name, order, add)`), as a generator is with its parameters, and is handed a `SimBuild` where the text has `Build`: the scene's materials, its voxels (the edit layer on top), what each material is to a body, the kinds of body and of gas, where changed boxes are left, the sheets' liquid. The engine's six are registered at 0, 10 .. 50, in `sim.rs` and not in `builtin.rs` - that file's text is the fingerprint of the worlds `core:flat` makes, and a simulation decides no voxel (the yard's world is still found in the cache). "physics" sets the rate everything is stepped at, and every other part says so if it is named without it. A row whose part nobody registered, or with a number the part has not, is an error when the scene is opened.
- *What a simulation is made of.* A material row has a `matter` (`Solid(..) | Liquid(..) | Nothing`, written bare; left out, voxel-sim's own rule by its look). `body` rows are the kinds of body. `role` rows give a material a part to play (`Scene::role("sheet-liquid")`). Not built: `soft` and `gas` rows - the yard names neither part, and the alpine scene's kinds are handed over whole.
- *The alpine scene's physical side* is `Prebuilt::physics`: `assets/physics.ron` as voxel-sim reads it (`PhysicsDefs`), handed over whole by the scene's maker for what its materials are to a body by name, its bodies, soft kinds and gases. The maker writes the six `sim` rows from the same file's rates (and rubble's two numbers, which were constants of `scene_sim::settling`), and the role. A handed-over file's own rates are not read by the scene crate: how a simulation runs is its rows' alone. **The file is the copy compiled into voxel-sim**, where every run until now read `assets/physics.ron` from the directory it was started in and fell back on that copy anywhere else: a change to the file is a build away until step 7 makes its tables rows. (To read it at start-up from the project instead, a maker would have to be told where the project is - a closure, or a path in `Build`; neither is in the design, and step 7 ends the need.)
- *The wind* is `voxel_scene::sim::gas_wind(Option<&Wind>)`: the formula, moved. It is still the app that sets it, and the sun, on a simulation, at the two places that did - the viewer, and a picture with a simulation in it - and of the wind that is shown, so `--no-effects` still gives the gases the light air from the west, and the four tests still step theirs in no wind at all. Set by `Scene::simulation()` for everyone, the tests would have stepped another simulation than the golden one.
- *The constants.* What lies in sheets is `scene.role("sheet-liquid")` to the headless renderer and the viewer, and inside the simulation (which, with no role said, takes the first liquid the materials have, as before). `mat::ROCK` is `scene.material("rock")`: what the viewer's T puts down and what `--edit-test` builds its walls of. A scene with no "rock" - the yard - is told so: `--scene yard --stream-test .. --edit-test` is an error that names the material, where it would have written a byte the yard has no material for. The name is the app's (`BUILDS_WITH`) until a scene's `extra: viewer` says it. `--hang-test` asks the scene for "dirt" and "bark". `mat::WATER` stays in `--sheet-truth`, which is the alpine scene's own.
- *`LV_NO_FLOW`* stays the app's: it hides the row `sim: liquids` (`Overrides::hide`). The scene crate has no switch.
- *A scene that names no simulation* opens, and is looked at: `Scene::simulates()` says so, the viewer runs without one, and what needs one says the scene has none. The app no longer takes it that every simulation has gases (`scene_sim::gas_stats`); `--spring-test`, `--blast-test` and `--hang-test` say which part they need of a scene that has not named it.
- *A part left out was a thing the app had never met.* The first dig in the yard stopped the program: `Change::apply` wakes the soft things near a change, and in a simulation that names nothing soft the kind itself was unknown. `Breaker::new` makes it known (an empty storage); a unit test digs in the yard. The other three such calls (gases, liquids, sheets) ask first whether the part is there. With that the yard is dug, its turf lies about the pit in lumps that are ground again, and the stone under it shows (`--scene yard --dig 1.5 --pitch -25 --bodies 6`).
- *Left as they were:* `viewer.rs` naming `alpine_effects::TourStop`, and each of the eight places holding its simulation, library, boxes and breaker in its own way (step 4).

The checks, on the tree as committed; old binary (main before the step) and new turn about, each run alone under the lock, on a machine that was doing other work all the while (load 5 to 37):
1. The golden block's part 5 is the committed text's, line for line: the blast test's two lines, the hang test's five (41370 voxels and 127 pieces; 791; 2327; 91 pieces; 507 pieces and 2 whole things written), the lake's (237 tiles, 0 stepped, 8 taken at 300 s) and the spring's (89 tiles, 48108 m3). Their wall times, old and new: the blast test 13.6, 11.9, 11.8 s and 11.9, 11.8, 12.0 s; the lake's 26.0, 12.6 and 13.1, 12.6 (the 26 was the machine's); the spring's 3.9, 3.9 and 3.9, 3.9. The blast test's pieces left hanging, which is not in the block: 1, 1, 1 old and 1, 1, 0 new.
2. `cargo test -p voxel-sim`: 144 passed, 1 ignored, as before; no file of voxel-sim is touched (nor of voxel-engine).
3. A headless dig, two of them; such a run streams, and is not the same picture twice from either binary, so `--diff 0` is what neither holds against itself. From the spawn (`--dig 3 --pitch -30 --frames 300`, the crater 117 m off), eight runs of each: every one says the same of its simulation (96 pieces broken off; 13 bodies six seconds on, 11 awake, 29 contacts; the five lowest at the same heights). Fourteen of the sixteen pictures are 0.047-0.058/255 from one another in the mean with 126-454 pixels of 3.7 million beyond 8/255 - a median of 248 old against old, 246 new against new, 274 old against new. Two stand apart from all the rest, at the lake's whitecaps and at the crater: one of the old binary's (1,000-1,200 pixels), and one of the new's (4,200; 0.096/255), run when the machine was busiest (its 360 steps before the first frame took three times what the others' did). In a meadow, close to (`--view-pos 30114,1325,30782 --yaw 200 --pitch -32 --dig 1.2 --frames 300`), three runs of each: 44 pieces, none of them a body six seconds on, in all six; the pictures 0.60-0.64/255 from one another whichever two are compared (grass in the wind).
4. `grep -rc PhysicsDefs::load crates/voxel-app/src`: 0 in each of its five files.
5. `grep -rn "mat::" crates/voxel-app/src`: two lines of the new test in alpine_content.rs, and the one in `--sheet-truth`.
6. `--scene yard --bodies 20 --frames 400`: twenty crates of the yard's oak lying on the turf, each with its shadow; "20 bodies, 0 awake", all at 32.37 m (the turf's top is at 32 m, a crate is 0.75 m). It is in the golden script's part 9 with its still, and a unit test of the scene crate lets one fall and finds it asleep at 32.375 m with no GPU.

The golden block, of the tree as committed and of the tree before the yard's dig was mended, two runs: it moved by the unit tests' two counts (voxel-app 10 to 12, voxel-scene 18 to 22) and the yard's two new lines; nothing else. Stills against the golden run's: 0.042/255 and 0.024/255 in the mean (0.036% and 0.002% of pixels beyond 8/255), the flight's last frame 0.045/255, the yard's 0.17/255; the yard with its crates 0.14/255 from itself, no pixel beyond 8; `lod_truth.sh` one number of twelve 1/255 off. Flights, the two runs against the golden one's: 2.85 and 2.87 ms against 2.88 streaming, 2.75 and 2.77 against 2.79 not; the strafe 2.68 and 2.65 against 2.67, the turn 3.85 and 3.81 against 3.78; the walk 2.74 and 2.70 against 2.69 - and, the two binaries turn about afterwards, 2.68, 2.69, 2.68 old and 2.69, 2.69, 2.69 new.

Unit tests beyond the checks: the alpine scene's simulation against the one `main()` and `scene_sim.rs` built by hand (their lines kept in the test) - every material's matter, the library's shapes, the gases' kinds, the rates of each part, and twenty-four bodies let fall in each lying in the same places to the bit four seconds on; a table written backwards with a game's own part in it is added in the engine's order; what a `sim` table may not say; a maker's handed-over kinds and a scene's rows beside them; the yard's key does not move with anything of its simulation; a dig in the yard, whose every piece is ground again ten seconds on.

What step 4 will meet: `scene_sim::Simulated` (a Sim to step by hand) and `SceneSim` (the same four things about a thread) are two holders of one thing, and `main()` keeps a third as a tuple with the library swapped for its models; the settled boxes are drained at two places in `main()` and one in the viewer, each calling `Streamer::rebuild` and `note_changed_box` itself; the sun and the wind are set on a simulation by its caller; and `scene_sim::instances` asks the environment for `LV_NO_TREE_DRAW` once a body a frame.

### Step 4: One frame for window and headless; one way a change to voxels is announced

New voxel-app/src/live.rs.
- Live::frame does once what viewer.rs and main.rs each write today: streamer camera and drain, step or snapshot, body, gas and sheet lists, settled boxes and landed digs.
- Live::changed(lo, hi, who) is the only caller of Streamer::rebuild and note_changed_box and sends the simulation its one notification. It replaces about ten hand-wired sites.

The pacing and present code is not touched. The env lookup per body per frame is hoisted out of the loop.

**Check.** - Golden block identical (hashes, stills, counts, the flight's last frame).
- 'grep -n "\.rebuild(" crates/voxel-app/src' finds live.rs and stream_test only.
- Headless flight times are inside the noise band, interleaved, two runs each.
- The one step that needs the window: the windowed benchmark, old and new binary interleaved, two or more runs each side, with average and 1% low inside the noise. The user is told first, since these windows appear on their desktop.

**As done (2026-12-10).** `live.rs` is built and the checks that need no window pass. **The windowed benchmark has not been run**: it is the one check left, and the step is not merged before it. What the text left open, or the code said otherwise:
- *What a `Live` is.* It holds the streamer and, if the scene runs one, its simulation - the `Sim` or its thread, the breaker, the library, the models of what has broken off, the list of boxes that settled - where there were three holders: `SceneSim` and the tuple `main()` kept are gone, and `scene_sim::Simulated` is what `scene_sim::simulation` returns, handed to `Live::simulate` (the viewer's on its own thread, a picture's stepped by the run) or kept by a test that steps it by hand. `Live::frame(camera, pace, renderer, landed)` returns the streamer's writes for the caller to apply, and leaves the frame's lists in `Live::bodies`, `gases`, `sheets` and `stats`. The sun and the wind are arguments of `Live::simulate`, which sets them as each caller did.
- *The renderer is handed in.* A `Live` holds none: the viewer makes its renderer anew with its window, and a run without a window has one wrapped with what is drawn over a frame. So it is `Live::changed(lo, hi, who, renderer)`, with the renderer left out (`None`) at the three places where it was not told before - rubble settled under the viewer's `LV_QUIET_SETTLE`, the ride `--sheet-truth` cuts, and a key pressed before there is a renderer. `frame` and `changed` take either renderer by a trait of two calls (`Picture`: what the rays met, and where the content changed), which is also how the unit tests stand in for one.
- *`who`* is who made the change, and so who has still to hear of it. `Who::Simulation`: rubble come to rest, liquid that has run - the simulation is not told what it did. `Who::Breaker(change)`: a dig, or something built - the simulation's one notification is `Change::apply`, all of it at once, applied where the simulation is stepped here and sent to its thread where it is not. `Who::Hand`: `--sheet-truth` digging its bowl, with no simulation running. There is no telling a simulation of a box alone yet (what it has to hear is a `Change`); a `Live` that has one says so in the log. A dig that cut nothing loose is not a change to voxels and does not pass through `changed`: it goes to the simulation alone.
- *What a landed dig asks of the caller.* The models of its pieces go to whatever draws bodies, its rubble is thrown up, and something is said of it: each caller does that differently (a run without a window stops on a model that cannot be set, the viewer says so and goes on), so `frame` and `Live::land` call back with each change (`landed`) before handing it on.
- *The two frames were not alike, and each is kept as it was.* Where the simulation is stepped (`live::Run`) decides four things. The order: stepped by the run, the simulation's part comes first and the streamer's second; beside a simulation on its own thread, the streamer's first. Digs: a frame that steps waits for every dig afoot, so that a run repeats; the viewer takes what has landed. The gases' eye: set before every step, or sent to the thread when it has moved a metre. What is shown: the last step's poses and the gases as far past it as the run says, or both as far between the last two steps as the clock says. How far a frame takes a simulation stepped here is the run's to say each frame (`live::Pace`): `LV_SIM_AFTER`, `LV_SIM_UNTIL` and `LV_SIM_EVERY` stay in `main()`, with `--dig-then`. And two switches were each read by one caller only, and still are (`live::Options`): `LV_NO_SEEN` by a run without a window, `LV_QUIET_SETTLE` by the viewer.
- *What moved in the viewer's frame.* One statement: the particles are prepared before the streamer is told of the camera, where they came between the streamer's part and the simulation's. Those two are one call, and the particles cannot follow it: a burst begins with the particles prepared after it, and a landed dig's rubble would begin a frame sooner than it did. Nothing the particles read is the streamer's. Within a landed dig the caller's part (rubble, models, the line in the log) now comes before the streamer, the renderer and the simulation are told, in both frames; none of these reads another. And the viewer's simulation thread is let go with the streamer as the viewer closes, a moment before it used to be.
- *The environment* is asked three things once, when a `Live` is made, that were asked every frame: which bodies are left undrawn (`LV_NO_TREE_DRAW`, `LV_NO_PIECE_DRAW`: once a body a frame before) and whether the gases are (`LV_NO_GAS_DRAW`). The viewer's `LV_QUIET_SETTLE` is read once by `main()`.
- *The test viewer's keys* (a body thrown, a heap, a cloth, a lump, a bridge, a spring, a pour, a puff) are an `impl Live` in scene_sim.rs, each a job handed to `Live::act`, which does it at once or sends it to the thread.
- *Left as they were:* `--sheet-truth` makes its own frames (camera, seen, drain) on `Live::streamer()`; the four tests of the simulation hold it themselves and apply what digs did by hand, having neither streamer nor picture; each caller still builds its `FrameSetup` (the viewer asks the streamer for the camera's clearance before the frame, a run without a window after it) and uploads the frame's lists to its own body, gas and sheet renderers; `build_with` and the sheets' liquid are still handed over beside the scene.

The checks, on the tree as committed, the old binary being main before the step; every run that draws alone under the lock, on a machine doing other work throughout (load 6 to 17):
1. The golden block is the committed text line for line but for the first `cargo test` line, voxel-app's 12 tests now 14 (the two below); the text is changed by that line. The worlds load from the cache with the node counts they had, the twelve hashes and the yard's are what they were, the streamed trees match fresh builds at 300 m and at 6 km, and the simulation's tests give their counts and keep up (the blast test left none hanging in this run, and 1,275 pieces written where the run it is set beside had 1,267 and one hanging). Stills against that run's, which was of main: 0.044/255 and 0.023/255 in the mean (0.038% and 0.002% of pixels beyond 8/255), the flight's last frame 0.044/255 (0.037%), the yard 0.17/255 and with its crates 0.14/255; `lod_truth.sh` one number of twelve 1/255 off.
2. `grep -n "\.rebuild(" crates/voxel-app/src/*.rs`: one line of live.rs and the eight of `stream_test`. `note_changed_box`: live.rs alone.
3. The flights of `ab_time.sh`, old and new turn about, two runs each, and that twice over (ms; old, new, old, new, and again). Not streaming: 2.76 all eight. The walk: 2.67, 2.69, 2.68, 2.68 and 2.69, 2.68, 2.68, 2.69. The strafe: 2.62, 2.62, 2.62, 2.63 and 2.63, 2.63, 2.63, 2.62. The turn: 3.71, 3.68, 3.66, 3.71 and 3.73, 3.75, 3.77, 3.67. Streaming: 2.85, 2.85, 2.85, 2.86 and 2.85, **2.77**, 2.85, 2.86. (In the golden run against main's: 2.85 and 2.85, 2.76 and 2.76, 2.68 and 2.68, 2.62 and 2.62, 3.68 and 3.67. The second pair of the first round ran beside a wait of this work's own that kept one core busy.) **One time is off and is not explained:** a streaming flight of the new binary at 2.77 ms, 0.08 under every other. That run kept no log. The streaming flight alone was then run ten more times with each binary, turn about, with what the streamer did kept beside the time: old 2.83-2.86 ms, new 2.84-2.86, no pair further apart than 0.02, and no 2.77 again. Those runs show one thing that might have been taken for its cause and is not shown to be: now and then the streamer makes half its passes in a flight (125 of the usual 236-254 in one run of the old binary, 135 and 218 in two of the new; the coarsest waiting block 7.9 and 3.2 px at the 95th hundredth where it is 1.7-1.8), and those flights took 2.83 and 2.85 ms like the rest. So it happens with either binary, and it did not make a flight 0.08 ms faster when it was seen. Fifteen streaming flights of the new binary in all, fourteen of them at 2.84-2.86; fourteen of the old, all at 2.83-2.86.
4. Four scenes that go through what a `Live` does for a run without a window - `--dig 3 --pitch -30 --frames 300`; `--bodies 20 --frames 300`; a spring of 30 m3/s for 600 frames; a blast of 8 m by the lake seen from 20 m, 600 frames - four runs of the old binary and three of the new, turn about. Every count the simulation says is the same in every run of a scene: 96 and 240 pieces broken off; 13, 20, 0 and 47 bodies six seconds on, with their awake, their contacts, the chunks of the world asked for and the five lowest heights; the liquids' 1,504 voxels in 89 steps and in 110. The pictures are never the same twice from one binary, so new against old is set beside old against old (mean /255, and pixels of 3.7 million beyond 8/255). The dig: 0.048-0.054 and 127-306 old against old; 0.047-0.055 and 136-343 new against old; 0.052-0.054 and 199-322 new against new. The bodies: 0.023-0.025 and 54-81 whichever two. The spring: 0.047-0.048 and 138-291 whichever two. The blast: 0.21-0.28 and 15,600-23,200 old against old; 0.08-0.28 and 2,800-22,800 new against old; 0.23-0.26 and 18,600-22,100 new against new - and one run of the old binary 2.05/255 and some 310,000 pixels from every other, old or new: it was made while the machine was at its busiest (its 360 steps before the first frame took 7.0 s where the others' took 2.0), with every count the same.
5. The windowed benchmark: **not run** (no window is opened by the work that built this). The viewer's path compiles, and was read against what it was line by line: what moved in its frame is above, and the rest of the frame - from the wait on the fence to the submit, and everything after - is not touched.

Unit tests beyond the checks, with no GPU: a `Live` over the yard's tree, built in the test, and a dig - beside frames that step the simulation themselves (the dig waited for and landed with the first frame, the models of its pieces known, the pieces drawn, come to rest and ground again, the streamer building again what changed, the renderer told of the dig and of each box that settled - or not of those, where they are to be left alone); and beside a simulation on its own thread, as the viewer has it (nothing waited for, the dig landing some frames on, its pieces drawn once the thread has them, and a key's doing reaching the thread). Both fail if the models of a change's pieces are not handed over.

What the steps after it will meet:
- *Step 4b.* The simulation's lists are made in one place (`Live::lists`: the bodies relative to the camera by `scene_sim::instances`, the gases and the sheets in the world's metres), and the streamer's packets leave `Live::frame` as what it returns. Who applies them is still each caller - the viewer's `record_packets`, `HeadlessRenderer::render_streamed`, and `--sheet-truth`'s own loop a third - so the corner a packet carries has those three places to be taken at. `Camera` is f32 throughout `live.rs`.
- *Step 8.* What is done to a simulation from outside is a closure over its world (`Live::act`) or a `Change` (`Who::Breaker`): both are where commands as data go. `Who::Hand` has nothing to send until then.
- *Step 14 and the runtime crate.* A `Live` holds no renderer, and the callback for a landed dig is the seam between a dig and whatever draws its pieces and its rubble; the frame's lists are uploaded and its `FrameSetup` built by each caller still, and how far a frame takes a stepped simulation is the caller's to say. The four tests of the simulation and `--sheet-truth` are the frames that are not `Live::frame`.

### Step 4b: The windows follow the camera

In stream.rs, world.rs, gpu_world.rs, renderer.rs and the shaders' frame block; `Camera.pos` to f64 across the app. world.rs is one of the fingerprinted files: this step costs one rebuild of the cached worlds, and is taken together with nothing else that does.

- A tree's corner in absolute voxels, in shift cells of a sixteenth of the root; `TreeDesc.offset` is that corner and moves.
- The shift: the top two levels written again from the third-level subtrees that stay; the leaving slab freed; the entering slab asked of the stack coarse-first. The streamer's own books (what is refined, what is pending, what is linked) are moved by path.
- The stack asked in absolute voxels, the corner added by the engine at its one call site; `with_origin_offset` removed from the alpine source and the far tree's offset made of the same corner.
- Every window-relative number moved in the frame of the shift; the light cache's keys and the shaders' world-anchored patterns made of window coordinates plus the corner.
- `--shift-test`: headless, forces a shift on each axis in turn with the camera at rest, and flies a straight 200 km.
- The cache key gains the corner.

**How it is built, in two parts** (written 2026-12-10, from a reading of stream.rs and world.rs as they stand; part A touches no file the scene steps touch and is begun beside them).

*Part A - the engine's side, no GPU: a tree has a corner, and the streamer can move it.*
- `voxel-engine/src/window.rs`: `Windowed { inner, corner }`, a `VoxelSource` that adds `corner` (the tree's units, a whole number of shift cells) to every origin it is asked about and hands the question on. The builder and the streamer go on thinking in the tree's own coordinates, as they do; a tree's source is its content behind a `Windowed`, and nothing inside world.rs changes (it is one of the fingerprinted files). `TreeDesc.offset` stays what it is - the tree's coordinates of the world's origin - and is the corner with its sign turned.
- `Streamer::shift(tree, by)`, done by the worker between two batches, when nothing is in flight. `by` is whole shift cells on each axis (a shift cell: a sixteenth of the root).
  - The root and its 64 children are written again from the third-level subtrees that stay: a node record (mask, base, meta) and its normal are copied to its new slot, and what hangs below it is not touched.
  - A second-level child that is not an inner node (one material through and through, or a leaf), and every third-level block of the slab that enters, is not carried: it is queued to be built again from the source, at the detail its place now wants, by the path a changed region takes (`Kind::Rebuild`), most urgent first.
  - The slab that leaves is freed, nodes and materials.
  - Everything the planner holds by a block's place (what is waiting, what is to be made coarse, what to look at again, the slots a coarsening emptied, the cache of kept slots, what the rays said was too coarse) is dropped, and the next plan is from scratch. (Translating it instead is a later saving: a plan from scratch is about half a second of the streamer's thread, once every 4 km of travel.)
  - The writes of one shift are one packet, and the packet says so: it carries the trees' corners as they are once it is applied. Whoever applies packets (the viewer's drain, headless) takes the corner with the packet, so the picture and the tree change frame together.
- The streamer's own calls take the world's coordinates, not a tree's: `set_camera` (metres, as now), `rebuild` (near-tree voxels of the world), `clearance_vox`, `submerged`. They turn them by the corner inside.
- It moves by itself: when the camera is more than half a shift cell from the middle of a tree's window on an axis, the worker shifts that tree one cell that way. A tree whose source is bounded smaller than a window is never shifted.
- `voxel --shift-test`: no GPU. For a camera at the spawn: shift the detailed tree one cell on each axis and back, in turn, and after each, settled, compare it with a fresh build at that corner (`compare_trees`); then fly 200 km in a straight line in steps of 500 m, the trees shifting as they will, and compare both trees with fresh builds where it ends. Nodes and materials in use against the fresh build's.

*Part B - what looks at the tree, after steps 3 and 4 have merged (it touches main.rs, viewer.rs and the renderer).*

The audit it rests on is `docs/notes/2026-12-scene/window-audit.md` (2026-12-10; read-only, nothing run): every place a shader or the renderer takes something from a position, sorted into what a shift leaves alone (differences, directions, patterns whose period divides a shift cell), what changes unless the corner is added, and what is kept across frames in the window's coordinates. What follows is decided from it.

- **The corner is taken with the packet.** `Packet.corners` is read where a packet is applied (the viewer's drain, the headless frame, `sheet_truth`'s loop): from the frame that packet is recorded for, the renderer's corner is the new one. Nothing else tells the renderer of a shift.
- **`Camera.pos` is f64 metres of the world** at the engine's API and in the app. The renderer makes the window's f32 camera from it each frame, and last frame's from the same corner; "at rest" and "travelled" are asked of the f64 positions, so a shift is neither. Every list that is laid over the tree relative to the eye (bodies, the gases' grids, the sheets' map, the particles' boxes) is taken from the same rounded eye the shaders are given - the corner plus the f32 window position - or it sits a millimetre or two off the voxels, moving as the camera does (the audit, precision 6).
- **What the shaders are given that they were not** (each where the audit names it): the eye's altitude over the world's datum, for the sky and the haze (they take the window's y for it today); each tree's corner in whole shift cells, for the grain of a voxel and for the lighting texels' keys, which are made absolute - the table keeps fingerprints and cannot be moved - with a texel's parents taken as the absolute key shifted down; a whole part and a fraction of the corner for each lattice of noise that is in metres (the drift's two, the ripples' three); three phases for the wind's waves and two for the swash, each reduced by itself; the near window's place in the far tree as three numbers and the far root's size outright (three shaders work both out on the footing that the near window stands in the far one's middle).
- **What is kept across frames and is moved or said anew:** last frame's camera; the boxes of recent changes (kept as the world's voxels and turned each frame); the clouds' bases and the wind zones' middles (kept f64, turned each frame); the cells rays met too coarse, which are read back two frames late and are said with the corner they were drawn at; the rain's landing heights, kept with no window in them; the particles' origin as the shaders have it. The tops of each tree's content, which cut every ray to sky, are no longer set once: they move with the corner on y and must cover what the window holds after a slab has entered.
- **Nothing is moved** that is already the world's or the eye's own: the gases' grids, the sheets' tiles and heights, the bodies' lists, the particle pool - given the world's eye in f64, which their calls already take.
- **How a window follows** (a change to part A's rule): on x and z, when the camera is more than three quarters of a shift cell from the window's middle (at nine sixteenths the test scene, whose spawn is 2,640 m from the middle of a window at the origin, shifted at every start; the camera is still never nearer the edge than 29.7 km, and the hand-over is at 18). On y not by the middle at all: the window is as tall as it is wide and nothing is seen through kilometres of ground, so it moves on y only when the camera is within 1,024 m of its top or its bottom, far enough to leave a whole cell. (Centred on y, every start from a world built at the origin was two shifts, and the camera's height - 0.12 mm fine at 1,354 m - was 2 to 4 mm fine for good.)
- **Where a scene starts** far from the origin, its trees are built with the corner a following window would have there, and the cache's key says so; at the test scene's spawn that corner is the origin's, and its cached worlds are the ones it has.
- **Not in this part:** the alpine source's own offset for the far tree stays (removing it moves the world's hashes and gains nothing here); the camera given to the shaders as whole voxels and a fraction, which would end the 2 to 4 mm step for good, is its own piece of work after.

**Check.** - Golden block identical where no shift has happened (hashes, stills, counts, the flight's last frame): the standard flight never leaves its shift cell.
- A forced shift with the camera at rest: the frame after differs from the frame before by no more than two frames at rest differ (`--flicker`'s own measure), on each axis, in the forest, over the lake and from the 6 km-up vantage.
- After a 200 km flight (about fifty shifts) and a wait until idle, the near tree's hash equals a fresh build at that corner; the same for the far tree after a forced far shift.
- `--stream-test 60,10,-45 --edit-test --no-sim` passes at the origin corner and at a corner 1,000 km out; a dig, a pour and a blast at 1,000 km behave as at the spawn (`--blast-test`, `--lake-test` counts within their usual spread).
- A still at 1,000 km from the origin beside one at the spawn: whatever the alpine generator shows of its own precision out there is written down, with the distance at which it begins.
- Frame times on the standard flight inside the noise band, interleaved, two runs each; the frame of a shift itself, and the ten after it, no slower than the 1% low of the flight around it.
- Memory: nodes and materials in use after fifty shifts within 2% of a fresh build's.

**As done, part A (2026-12-10, `engine/window-a`).** The engine's side is as written above, with what is listed under "decided on the way". No window moves unless it is told to, because nothing that draws a tree takes a corner yet: with nothing said the viewer, the headless renderer and `--stream-test` run as they did, and the golden block is the same but for the engine's count of tests (36 to 43). One of this part's own checks does not pass, and not for anything a window does: after the 200 km flight the far tree lacks a block a fresh build has (below).

**After part A (2026-12-10).** The one check part A left failing - the far tree lacking a block after 200 km, with windows moving or without - was the streamer's own and is cured in the streamer: an empty slot that a look cut short found nothing in is remembered with the cells it was looked into with, and looked into again when it is near enough for finer ones (`Worker::looked`). `--shift-test` now ends its 200 km with both trees matching fresh builds, and the planner's count of what it missed at 0 over the flight with no window moved.

*What there is.*
- `voxel-engine/src/window.rs`: `Windowed { inner, corner }`. All twelve methods of `VoxelSource` are handed on; its test reads the trait's text for its methods and fails when one is there and not in the window, and asks each of a source that answers every one from the place.
- `stream.rs`: `Streamer::shift(tree, by)`, `Streamer::follow(tree, on)` (off for every tree until asked), `Streamer::corner(tree)`; `Packet::corners` (Some on a shift's one packet: every tree's corner once it is applied, each in its own units); `rebuild`, `clearance_vox` and `submerged` take places of the world and turn them by the corner inside, under the lock the tree is read under. A tree's source goes behind a `Windowed` in `Streamer::new`, with its corner at zero: `TreeDesc` is described as before, and a corner is what the streamer has moved a tree since it was handed over. (So the far tree's source still carries its own offset; that goes in part B.) `StreamStats` gained the nodes and material bytes in use, and five counters of shifts.
- `voxel --shift-test` (main.rs), and six unit tests in stream.rs on a synthetic ground with water in its hollows, a root of 4,096 voxels: a shift on each axis, both ways, is node for node and material for material a fresh build at that corner, and back is the tree it started as; several cells at once, two shifts with nothing built between them, and a shift right out of what the tree held; a window following a flight of thirty cells with batches in flight; places said in the world's coordinates before, across and in the same breath as a shift; a slot made coarse to nothing looked into again across a shift; and the records a shift writes for the top two levels against the builder's own. Each also holds that the bytes sent to be drawn are the streamer's tree, record for record, that every shift was one packet saying the corner, and that the nodes and material bytes in use are those the tree holds, to the last one.

*A shift, as built.*
1. The worker finds one to make at the top of a pass: one asked for (`shift`), else a tree that follows and has the camera more than 9/16 of a shift cell from the middle of its window on an axis.
2. Nothing may be in flight. The batch being generated, if there is one, is waited for and taken into the tree as it was sent off for; then the window is moved, before the next is sent.
3. Under the tree's write lock: the 4,096 third-level slots are read (a record's place, or "part of a block" where a second-level child is no interior node). Blocks are taken for the new top - each second-level child's children, then the root's - before anything is given back; the records that stay are copied to them (16 bytes and a normal each), each second-level record and the root's made of its children's as the builder makes them (`summed`), and the root written where it always was. What has no slot to go to is collected and freed, nodes and materials (`collect`, as any replaced subtree), with the old top's blocks. If there is no room for the new top nothing is done, and it is tried again a second later.
4. The tree's corner, its `Windowed` and its offset are made anew; a second-level child whose 64 records all came to it solid is made one block (`merge_up`, as wherever something lands).
5. The planner's books for that tree go - what waits to be refined or made coarse, what was to be looked at again, what rays met too coarse, the cache of the source's answers about empty slots - and the next plan is from scratch.
6. Every third-level slot of the slab that entered, and of what was part of a block, is queued as a `Kind::Rebuild` at unlimited depth, the nearest the camera first and behind only a change to the world: by itself where its second-level child is there, else as that child's whole place (a region to build must be a node or exactly an empty slot).
7. The writes go to the packing thread as one set, which makes one packet of them with every tree's corner on it.

*Numbers* (the alpine scene at its spawn, 30128,1354,30788; 16 threads; the forced shifts four times over, the flight twice, the last of each on the branch as committed).
- The detailed window a cell east, west, south or north: 2.8-4.9 ms of the streamer's thread (7.5 once); 76 regions queued (64 third-level slots, and 12 whole places of second-level children that are sky), of which the 16 or 17 at ground level hold anything; a packet of 4,878 bytes. Settled 0.46-1.09 s after, 270-440 ms of it (510 once) two plans of both trees from scratch (the one a shift is followed by, and the streamer's own before it calls itself settled; so 140-220 ms each, not the half second guessed above).
- A cell up: 1.0-1.9 s, all of it giving back the slab that left, which is nearly the whole tree (62.8 million nodes, 854 MB of materials); a packet of 360 bytes; 16 regions queued and none of them anything. Down again: 0.04 ms, 91 regions, and 26-32 s for the detailed tree to be built again through the streamer, all at once.
- The far window a cell (262 km) east and back (twice): 2.3 and 8.0 ms east, 20.8 and 44.9 ms back, 76 regions queued, 16 built, 4,626 bytes, settled in 0.3 s.
- After each of the eight, the tree is a fresh build's at that corner (`compare_trees`: 63.2 million nodes identical for the detailed tree, 43.5 million for the far one, no padding), and the nodes and material bytes in use are the fresh builds' to within the two nodes and three bytes that lie between the trees.
- Following switched on at the spawn: both windows eight cells down and the detailed one a cell west (below), 2 moves, 3.6-5.5 ms, 132 regions queued, settled in 3.8 s.
- 200 km along (0.8, 0, 0.6) in steps of 500 m, one every 40 ms and not waited for, settled at every twentieth: 370 s and 346 s, all but 16 s of it waiting to be settled. 54 and 56 moves of the windows (how many of the detailed one's take two axes at once goes with the threads), one of them the far one's, at 188 km: 12.3 and 11.7 ms of the streamer's thread each in the mean, 29.5 and 27.6 ms the longest; about 128 regions queued and 4,850 bytes of packet a move. Nothing was turned away for want of room.
- Where it ended the detailed tree, at corner (38, -8, 29) cells, is a fresh build's, both times: 56.29 million nodes identical, 547 thousand blocks of padding the streamer had resolved to empty. In use: 101,969,376 nodes and 1,379,063,027 material bytes against the two fresh builds' 103,281,561 and 1,379,287,672 (-1.27% and -0.02%: the padding).
- **The far tree there is not a fresh build's**: "streamed tree lacks real content at [125984, 131264, 133952] size 16". So `--shift-test` fails as it stands. It is not a shift's doing: the same flight with no window following (`LV_SHIFT_FOLLOW=none`: no move made, corners zero) ends with the far tree lacking another such block, the same one both times it was flown; and after 20 km, with eight moves, both trees match. What it is, is under "what part B will meet".

*Decided on the way, or otherwise than written.*
- **Three things are carried across a shift, not dropped.** A plan from scratch finds again what the tree shows to be too coarse or too fine. It does not find: regions still to be built for a change to the world or for an earlier shift (they are empty slots, or stale content, like any other); empty slots waiting to be looked into because something came up against a face of them, or because their last content vanished; and the slots a coarsening emptied (`emptied`). Each is a place: moved by the shift, dropped where that is out of the window, and - where it is a place of the top two levels - turned into the shift cells it covers and built with the slab. Dropping the first loses an edit (a unit test: a change told to the streamer in the same breath as a shift). Dropping the second was healed in the test ground by probes from neighbouring faces, 382 of them, and is not to be relied on. Dropping the third is the fault of TODO.md's "made coarse to nothing" back again at every cell line: a unit test holds it, and fails when run with `LV_SHIFT_FORGETS=1`, which drops them. (The alpine scene does not show it: `LV_SHIFT_ONLY=round` - six kilometres on, 300 m off, the window moved a cell there, and back - matches a fresh build either way.)
- **A sixteenth of a cell of slack.** A window that follows is moved when the camera is more than 9/16 of a cell from its middle, not 1/2: at exactly half, a camera standing on the line moves the window with every step across it, a slab given up and one built and a plan from scratch each time. The camera is never nearer the edge than 30.5 km for it, where the half alone gives 30.7.
- **As many cells as it takes, in one shift.** A camera that has jumped is put in the middle cell by one shift, not one for each cell it crossed. (At the spawn the camera stands 1.35 km up in windows 65.5 km and 4,194 km high whose content, as built, lies in the bottom sixteenth: switched on, following moves both windows eight cells down at once.)
- **`follow` is said for each tree**, since "a tree whose source is bounded smaller than a window is never shifted" is something a scene knows and the engine has no way to ask.
- **What enters is built at full depth, not coarse first.** That is what `Kind::Rebuild` does and what this part was written to use; the slab a flying camera brings in is 30 km off, and its sixteen slots that hold anything are in the tree within the half second above. Only a forced shift of ground at the camera's feet shows the difference: the 26-32 s above.
- A test that asks whether the streamer has settled has to have said the camera in one place for a twentieth of a second first: until then the streamer is preparing for where the camera's last velocity would carry it, and a tree as small as the unit tests' it can settle for *that* camera inside the time (one run in eight, before the tests waited). `--shift-test` and the unit tests wait a tenth of a second; `Streamer::settled` is as it was.
- `--shift-test` also moves the far window a cell and back with the camera at rest (the check written above for part B), since the flight moves it only once and its comparison there is spoilt by the fault below.

*Left.*
- The planner's books moved by path instead of made again.
- `bounds`, the cache's key, `with_origin_offset`, `Camera` in f64 and everything that draws: part B.

*What part B will meet.*
- **A block the streamer does not find, in any long flight.** A block that has nothing in cells a quarter of its size and something finer - at the far tree's scale, 256 m of air with one 16 m voxel of a slope in its bottom layer (`LV_REGION=1,136736,160,137488,16`) - is not in a tree built from beyond the distance at which it would be subdivided (80 km for that block), and is found by the streamer only when a neighbour's new detail comes up against its face. That look (`Kind::Probe`) is cut by the LOD rule at the slot's own distance: when the neighbour below crosses its line a step before the slot crosses its own, the look samples the slot in the coarse cells, finds nothing, and nothing looks again once the camera is nearer (`LV_TRACE_KEY` on that block: one line, "Probe ... size 16 levels 1 -> nothing", in 200 km). A fresh build from there has the block. Seen in the far tree after 200 km, with and without windows moving (two blocks, 75 and 68 km from where the flight ended); the detailed tree has matched every time so far. It is the sibling of "made coarse to nothing", and the same memory looks to be its cure. Tried, and not kept, since it is the streamer's and not a window's: a look that found nothing and was cut before the blocks it was to reach, remembered as an emptied slot is. The block is then looked into again and found, both trees match after the 200 km, the flight takes what it took and the memory never fills; but 20,357 pieces of work then turn up in plans from scratch that the incremental planning did not have, where there were none - the remembered slot is only looked at again when a line next crosses it, or by the plan of everything. Whoever takes it up starts there. Until it is cured, "the far tree after a flight" is not a check a shift can pass.
- The corner has to be taken with the packet (`Packet::corners`), on the frame the packet is applied. Everything `WorldInfo` says is in a tree's coordinates and moves with a corner: the far tree's offset from the near one (one number for x and z today, and none for y), and both trees' tops.
- With following on, the windows centre on the camera in y as well: from the cached worlds, built at corner zero, every start is the two shifts above. A world built at the corner the camera wants (the key gaining the corner) starts without them.
- What rays report as too coarse (`set_seen`) is in the coordinates of the tree as it was drawn, a shift cell off for the frames between a shift on the streamer's side and its packet being applied. The streamer forgets what it held of them at a shift; those still to arrive name the wrong blocks, for an order of work and nothing else. To be said with the corner they were drawn at, or dropped until the packet is in.
- The streamer plans nothing else while it plans from scratch, 140-220 ms once in four kilometres: what that is in a picture at speed is for the moving-picture measure (`lod_lag_moving.sh`) across a cell line.
- A jump of many cells is a whole tree built through `Kind::Rebuild`, the cube at the camera in one piece. Starting somewhere new is still a build.
- `Streamer::settled` can be true for a camera the streamer takes to be moving (above).

*The alpine generator away from its first window.* Nothing in these runs says it is the worse for it; whether its noise is as fine is a picture's to say, and part B's. The detailed window was taken to 156 km east, 119 km south and 33 km down, a cell west of where it began (to x = -4,096 m), and a cell up and down; the far one 262 km east (its content asked to 2,360 km) and 2,097 km down. Every comparison of a tree against a build of the same generator at that corner agreed, but for the fault above. A build of the detailed tree 20 km on holds 70.2 million nodes and 8.5 million placed blocks of trees, where the spawn's holds 63.6 and 3.9; where the flight ended it holds 57.3 million and no tree, the camera being 200 m over a lake four kilometres wide. Below y = 0 the generator says "mixed" of a region, fills cells of a kilometre and nothing finer, and nothing is built there. Asked directly (`LV_REGION`), a column 1,028 km east, one at -41 km on both axes, and one a million kilometres east each hold ground, water and forest in the same proportions as the spawn's. Nothing panicked.

**Part B regression checks (2026-12-10).** The near tree moves in integer voxels relative to a drawing origin on a camera-aligned grid. The ray walk subtracts the root offset from the integer voxel containing the eye and preserves the subvoxel fraction. A camera at rest keeps its drawn position across a window shift, including at negative world coordinates. Body, particle, wind, water and lighting calculations use the same drawing coordinates.

Six forced near-tree moves, one cell west and back, north and back, down and back, were compared with a stationary control. These were 1,500-frame captures with effects on at 2560×1440 and quarter tracing on the RTX 2080 SUPER. Each shift frame and the ten frames after it were compared against the corresponding frame-to-frame differences in the control. The image metric averages the largest RGB channel difference at each pixel.

| View | Warm-up ticks per run | Largest excess in the mean | Largest excess share of pixels over 8/255 | Final still mean difference |
| --- | ---: | ---: | ---: | ---: |
| Forest at (30128.002, ground + 1.7, 30788.002) m | 3,000 | 0.0002/255 | 0.0005 percentage points | 0.1351/255 |
| Lake at (29781.7, 1153.8, 30121.2) m | 9,000 | 0.0001/255 | 0.0001 percentage points | 0.2124/255 |

The two stationary lake controls ended 0.2072/255 apart, with 0.3275% of pixels beyond 8/255. The shifted lake capture ended 0.2005 and 0.2124/255 from these two controls, with 0.3698% and 0.3685% of pixels beyond 8/255. Before the fix, the mean was 0.91/255 and 2.6% of pixels exceeded 8/255.

The forest camera's westward shift measured 0.1136/255 against 0.1137/255 in the control. The northward shift measured 0.1211 against 0.1211. Previously these measured 0.1257 and 0.1433. The lake's downward shift measured 0.0397 against 0.0398, with 0.0022% of pixels beyond 8/255 in both runs. Set `LV_SETTLE_FRAMES` with `--settle-first` to fix the tick at which a capture begins. The command verifies that the streamer has settled at that tick. Different warm-up times advance weather and water animation to different phases.

At (1026920, 1237.4, 29688) m, `--stream-test 60,10,-45 --edit-test --no-sim` matched fresh near and far trees across 70,677,764 and 43,637,882 node comparisons. The near tree retained the wall edit six kilometres away. The comparison descends through fully occupied retained subdivisions, checking each homogeneous child's material, class and sampling resolution against the reference. Its regression test rejects a missing cell, a different material and a coarser sample.

The 200 km flight from the Alpine spawn completed with 45 window moves and zero out-of-space or incremental-planning misses. At the destination, 56,286,880 near nodes and 43,119,900 far nodes matched fresh builds. The streamer had resolved 546,593 and 429,126 blocks of coarse padding to empty. The live trees used 99,851,112 nodes and 1,379,063,657 material bytes against 101,092,551 and 1,379,288,422 in the fresh builds. With eight Rayon and six generation threads the test took 798.7 seconds, including 782.2 seconds waiting for streaming. Each move used 16.22 ms of the streamer's worker thread on average, with a 40.43 ms maximum.

### Step 5: voxel-ecs and identity

ecs.rs and app.rs move to crates/voxel-ecs with re-exports.

Added, each with a unit test: Id, Name, Parent, Ids, IdMint, World::entities(), kinds_of(), remove_resource, the kind named in get/get_mut panics, Storage::insert made crate-private.

BodyPose gains `scene: u64`; `id` and the render slot are untouched.

**Check.** - The 93 voxel-sim tests and the 3 ecs tests pass with no edit to their bodies.
- New tests: an id resolves after a despawn and respawn of its slot; a stale Entity cannot corrupt a storage; entities() lists exactly the living.
- Golden block identical; simulation step times are inside the noise band.

**As done (2026-12-10).** The crate, what the store gains and the field are built, and the checks pass. What the text left open, or the code said otherwise:
- *Who leans on whom.* `voxel-ecs` leans on the standard library and on nothing else. `voxel-sim` leans on it and hands `ecs` and `app` on under the names they had (`pub use voxel_ecs::{app, ecs}`). No other crate names it yet: `voxel-scene` and `voxel-app` reach `Sim`, `World` and `Time` through `voxel-sim` as they did, and not a line of either is changed, nor of `voxel-engine`. The scene crate leans on `voxel-ecs` itself from step 6, when it keeps a world of its own; the ids are not handed on by `voxel-sim` (they are `voxel_ecs::id`).
- *The move is a commit by itself:* the two files under their new paths, neither changed by a line. The store's three tests went with their file, so `cargo test` says 141 passed and 1 ignored of voxel-sim where it said 144 and 1 (the text above has the 93 and 3 of the day it was written), and voxel-ecs has the 3, fifteen new ones, and two doc-tests.
- *Identity is a third module,* `id.rs`: `Id`, `Name`, `Parent`, `Ids`, `IdMint`, and `World::spawn_id`, `by_id` and `ids`.
- *What an id is to a world.* It is given by `spawn_id` and ended by `despawn`, and by nothing else. `by_id` answers with the entity that was made under the id while that entity lives - never with one that has gone, whoever has its slot now - and a thing that comes back under its id (a change undone, a save read in) is found by it again, as the entity it is now. The entity carries the `Id` as a component too, for a system that walks a kind and must say whose each one is; an `Id` put on an entity as any component is, by `insert` or in a bundle, is carried and not found by. Two living entities under one id stop the program saying so, as a kind held twice does: a stage has been checked for that before anything is spawned from it. Where ids come from and how a file spells them is the scene crate's (step 6); here there is only the bit a session's ids have (`Id::SESSION`, bit 63) and `IdMint`, a count from one that any thread holds a clone of.
- *`Id(0)` is no thing's,* and `spawn_id` refuses it: it is what a record that may name a thing says when it names none - `BodyPose::scene`, below. Whatever makes ids of labels or by chance keeps off it, and off bit 63.
- *`Ids` is the world's own, not a resource.* As a resource `despawn` would look for it by its type for every entity that goes, in the simulation's world as in a scene's, and a resource is anyone's to take out or to put another in the place of. As a field it costs a world in which no id was ever given one test of an empty map in `despawn`, and `spawn` nothing. `World::ids()` reads it (how many there are); it is kept in the order of the ids and not of a hash, so that nothing that comes to walk it does so in an order that changes with the run.
- *`Storage::insert` had callers outside the store.* The bodies' step gives a body its `Soak` through the kind held to write (physics.rs, two places): with the storage's `insert` made the crate's own, as written, voxel-sim does not compile. `World::write` therefore gives a `Write<T>` - the kind's storage, used as it was, with an `insert` of its own that asks the world whether the entity is alive (who is alive cannot change while a kind is held: that takes the whole world). No line of voxel-sim changed for it. The fault itself: a storage handed an entity that had gone, whose slot another had by then, pointed the slot at what it was handed and left the living entity's component where nothing found it. Its test fails in just that way on the store as it was (the door put back for the purpose), and a doc-test holds that the storage's own `insert` does not compile from outside the crate - and fails when it is made public.
- *`kinds_of`* says the kinds as Rust names their types (`voxel_sim::physics::Pose`), which is all this store knows them by, in the order of the names: the order they are kept in goes with a hash that changes with the run. Asked while a kind is held to write, it stops the program, and cannot say which kind - the name is asked of the storage, and that is what is held. Of what the erased storage was to gain, `len` has no caller and is not there.
- *`get` and `get_mut`* say "`<kind>` is being written" and "`<kind>` is already held", in the words `read` and `write` had.
- *`BodyPose::scene` is 0 for every body,* written where the two extracts make the record (physics.rs, soft.rs): the design's "made by the simulation", which is true of all of them until a scene's things are mirrored in by id (step 8). Nothing reads an entity's `Id` there yet - the simulation's world has no such kind, and so one storage fewer to ask at every `despawn`. voxel-app makes no `BodyPose` and needed no change.
- *Not built:* an `IdMint` begun past the ids a save holds (step 13); a bundle of no components.

The checks, on the tree as committed; the old binary is main before the step (9e8e565), every timed run alone under the lock, old and new turn about, on a machine doing other work throughout (load 4 to 9, and to 17 in the first round):
1. `cargo test --workspace`: voxel-app 14, voxel-ecs 18, voxel-engine 43 and 3 ignored, voxel-scene 22, voxel-sim 141 and 1 ignored; doc-tests 2 of voxel-ecs. voxel-sim's tests.rs is not touched, and the store's three tests are the same 71 lines in the file's new place.
2. The three the check names are `an_id_finds_its_entity_whoever_has_the_slot` (the slot taken by a thing with no id, by a thing with another, and by the same thing come back), `an_entity_that_is_gone_is_given_nothing` and `the_living_are_listed_and_no_one_else`; one or more for each thing added beside them. Four were run against the fault each is for, put back for the purpose, and fail on it: a storage that takes a dead entity (the living one's component is not found: `get` gives nothing where it gave `Pos(3.0)`); `Storage::insert` made public (the doc-test that must not compile does); a `despawn` that forgets no id (the index holds nine where eight live); a `by_id` that does not ask who is alive (it answers with an entity that has gone).
3. The golden block is the committed text line for line but for `cargo test`'s lines, and the text is changed by those: a line for voxel-ecs (18), voxel-sim's 144 now 141, a line of doc-tests (2). The worlds load from the cache with the node counts they had, the twelve hashes and the yard's are what they were, the streamed trees match fresh builds at 300 m and at 6 km, and the simulation's tests give their counts and keep up (the blast left one piece hanging in this run, which is in the other file). Stills against a run of main the same afternoon: 0.041/255 and 0.023/255 in the mean (0.034% and 0.002% of pixels beyond 8/255), the flight's last frame 0.043/255 (0.038%), the yard 0.17/255 and with its crates 0.14/255; `lod_truth.sh` one number of twelve 1/255 off. Flights against that run's: 2.85 and 2.85 ms streaming, 2.76 and 2.76 not, the walk 2.68 and 2.68, the strafe 2.62 and 2.62; the turn 3.72 against 3.67, with a slowest hundredth of 6.13 against 4.82 - run again turn about, 3.68, 3.64, 3.66 old (4.83-5.04) and 3.68, 3.67, 3.63 new (4.89-5.35): the machine's.
4. The simulation's times, four rounds, of which the first is not counted: it ran beside another piece of work's tests, and gave the lake test 28.4 s from the new binary against 9.3 from the old and the spring test 6.8 s from the old against 3.3 from the new. The blast test was then run three rounds more. Old, then new:
   - `--blast-test 12 --pitch -33`, six rounds. A step, all told: 4.57-4.60 ms (mean 4.585) and 4.58-4.61 (4.597). The bodies' share of it: 1.22 four times, 1.20 and 1.23; and 1.23 five times and 1.22 - a hundredth of a millisecond, in the last digit printed. The 2,040 steps: 11.3 s five times and 11.4; 11.4 four times and 11.3 twice. Wall: 14.48-14.88 s (mean 14.70) and 14.50-14.85 (14.72). Pieces left hanging, which is not a value (step 2): none in three and one in three; none in two and one in four.
   - `--lake-test 300 --dig 12`: 237 tiles, none stepped, 8 of the lake taken, in all six. A step of the sheets 0.09 ms (0.10 once, old), of all the simulation 0.36, 0.37, 0.36 from both. The 18,000 steps: 9.3, 9.4, 9.3 s and 9.1, 9.4, 9.2. Wall: 10.67, 10.80, 10.66 and 10.53, 10.75, 10.60.
   - `--spring-test 120 --spring 400 --pitch -28`: 89 tiles and 48,108 m3 in all six. A step 0.07 ms (0.08 once, new). The 7,200 steps: 3.1 s three times; 3.2, 3.1, 3.1. Wall: 4.18, 4.20, 4.22 and 4.27, 4.21, 4.15.
   - `--sheet-bench` (which touches no world of entities: what the machine does to one binary run twice). A million columns: 0.326, 0.298, 0.300 ms a step and 0.312, 0.303, 0.297. Four million: 1.372, 1.427, 1.532 and 1.368, 1.350, 1.394. A million on one thread: 2.413, 2.430, 2.413 and 2.453, 2.424, 2.419. Wall: 3.95-4.01 s and 3.90-3.93.
   - Beside the four, because the blast test is not the same work twice: a heap of 300 bodies let fall and stepped 600 times before a first frame (`--bodies 300 --sim-steps 600 --frames 2`; 187 awake, 3,928 contacts, 38,848 chunks asked for at the end of every run), seven rounds. A step: 3.90-3.92 ms from the old in five (and 4.75 and 22.4 in two that ran beside other work), 3.89-3.96 from the new in six (and 4.10 in one).
   - The store's own calls, the same source on main's store and on this one, 20,000 entities of five kinds among sixteen, the least of 300 rounds, ns each: spawn 92.9 and 92.1; despawn 25.2 and 25.3; a walk of one kind looking up another 0.91 and 0.91; a walk to change 0.15 and 0.15; a component given through the held kind 4.19 and 2.80; `World::get` 7.99 and 7.97; `get_mut` 7.91 and 7.88; `World::insert` 16.9 and 17.2.
5. The binary the block and the times are of is the committed tree's but for one comment in app.rs reworded afterwards: the two files are the same bytes from the 43rd to the 149,744,312th - everything that is loaded, and the debug sections - and differ in the symbol table and its names after it.

What step 6 will meet:
- The scene crate has to lean on `voxel-ecs` for `voxel_ecs::id`; `World`, `Sim` and the rest it can go on taking through `voxel-sim` or take from there too.
- An id's number is the scene crate's to make - the hash of a label, 63 bits of chance, a session's count - and has to keep off 0 and, unless it is a session's, off bit 63: `spawn_id` stops the program on the first and nothing checks the second. A stage must have been checked for two rows under one id before a world is made of it, for the same reason.
- `Parent` holds an `Entity`, so a parent has to be in the world before its child is spawned (rows in an order that has parents first, or two passes), and nothing keeps it up: a parent despawned leaves its children standing with a `Parent` that names nothing (`is_alive` says so), and a row moved under one of its own descendants is a ring that only the stage can refuse. A walk up for a transform has both to think of.
- `kinds_of` gives Rust's names for the types of the components, not the names kinds are registered under ("Emitter"): the registry has to keep the one beside the other (`std::any::type_name::<T>()` when `part::<T>()` is called). A part of a kind nobody registered is kept as text and is no component of its own, so it is not in that list at all.
- A row's parts are of types known only to the registry, so a row is not a tuple to spawn: it is `spawn_id(id, (Name(..),))` and then one `World::insert` a part, through whatever each kind registered. There is no bundle of nothing, and every row has a name.
- `World::get` gives a guard (`Ref<T>`), which is what `Scene::typed` was drawn as returning; `by_id` then `get` is the whole of it. A world is `Send` and not `Sync`: it stays on the thread that made it, as the design has the scene's.
- Every body says `scene: 0`, and nothing mints: `IdMint` is there, and who holds the session's one is step 8's to say.

### Step 6: Rows, kinds and the writer

In voxel-scene:
- Fields, Table, Part and Kind (class, home, cost, field_cost, most, migrate, refs, bounds), alias.
- Records and `over` with per-field overlay.
- The scene world built from the stage, with parent transforms.
- The engine's kinds registered, with exhaustive conversions to the engine's structs.
- The canonical writer.
- apply(Change) with inverses for entities and definitions; the typed set.
- Effects and Environment rebuilt from rows by version; remap_emitters in particles.rs.

The yard gains its effect, lantern (an unknown Light kind) and second view.

**Check.** All on the CPU, no GPU:
- Open then save with no change writes byte-identical files (yard).
- Every kind's default round-trips through Fields.
- An unknown kind survives open and save untouched.
- An unknown field of a known kind is an error naming file and line.
- A duplicate id across two layers is an error naming both; a dangling `over` is a Note and spawns nothing.
- apply(c) then apply(inverse) leaves the stage and the files' bytes as they were, for each Change variant.
- A version-1 file with a renamed field reads through migrate.
- Removing the first of three emitters leaves the other two's particle state with them (headless still of the yard before and after, at tolerance).
- Places: a fixture scene with two `region` layers. Open parses their headers and none of their rows (a count); a stale `places.index.ron` is rebuilt and said so; the same id in both is an error naming both files; an `over` on an entity of a place that is not resident waits, and holds when the place is made resident.

**As done (2026-12-10).** Built, and the checks pass. The alpine scene is still made by its maker: its effects, its materials and its physical side reach the engine as they did, to the letter (the unit test of step 2 holds it), and nothing of its picture or its worlds moved. What the text left open, or the code said otherwise:

- *A kind's default is `Part::blank()`,* a method of the trait that answers none unless a kind says otherwise, and not a bound of `Default`. Four of the engine's kinds have rows that must say what they are (a layer what makes it, a material its look, a body its shape, a role its material); a `Default` asked of them would be a row that is none, which every reader after would have to refuse again. Sixteen kinds have one, and check 2 goes through all of them by the registry and not by a list.
- *What a kind's fields are called* is asked of the type's own `Deserialize` when it is registered: a deserializer that answers nothing and writes down the names it is asked for a struct with. So a field a kind has not is found by its name, in a row as one layer says it - which is the only way a row that is laid over another, and says two fields of twelve, can be checked at all - and is refused where the file is known. The line is found by reading the file once more for where its rows are (`file::whereabouts`: each row as the piece of the file's text it is, so that where the piece begins is where the row is), and only when there is something to say.
- *Ids.* Rows are still kept and compared by the id's text (`IdText`). The number is made of it and never written: `#` and thirteen characters is its 63 bits, `~` and a count is a session's, anything else is a label and its number a hash of it (never 0, never with a session's bit). Two rows that come to one number are refused, naming both. `IdText::mint()` makes one from the standard library's own source of chance. A `Change` names an entity by its text (`Target::Entity(IdText)`), since a change may be to a thing that is no row yet; the scene's world, `Scene::typed` and `Scene::set` take the number.
- *What undoes a change is a `Restore`,* a variant of `Change` of its own: the rows of the layer that the change left other than they were, each as it was and with the place it stood in. The same change said backwards is not exact - a field unset and set again is written last of its row, a row taken out and added again last of its table - and "the files' bytes as they were" is asked. Applied, it hands back the `Restore` that does the change again. It is found by setting the layer as it was beside the layer as it is: a change costs a copy of the layer it is written to (kilobytes for the yard; a place of ten thousand rows would feel it, and is where to look first).
- *Where a change lands.* In the layer the stack is writing to (`Stack::target`, at first the scene's own file; not a layer kept by hand, one that code makes, or a place that is away). A thing that layer defines is changed where it is written. A thing a weaker layer defines is changed by an `over` of the one field - or, of a part given whole, of every field its kind has, so that what is under it is covered whatever it says now or later; a part of a kind this build does not read can be given whole from another layer only if it leaves no field of the row out. Such a thing cannot be taken away from there (`Remove`, `Undefine` say so, and name `SetOff`). `SetOff` of a definition is the layer's `hide`; what another layer hides cannot be brought back from this one, because the format has no way to say it.
- *The typed `set`* lands in a layer that is over every other and is no file's (`Stack::live`), which is where a session's layer will stand (step 8). It makes again only what its part is made into: the component, where the thing and what stands on it are, the effects or the environment if its kinds are theirs. A change then applied to the same part takes its place, and undoing that change brings back what was set. It writes the part out as a row as it goes - "typed, no text" is not yet so, and is a session's to make so. `spawn` and `despawn` are step 8's.
- *The writer.* One layout: sections in the format's order, a row a line, an entity with more than one part a line a part, four blanks a level, a value on one line with a blank after each comma and colon (`text::canon`, by the value's tokens). What a layer says is kept, and the order it says it in: rows, parts and fields as they stand. A number is written as it was read; one that code makes is the shortest that reads back the same. A default is left out by whoever makes a row (`Fields::of(&part)` less the kind's own row that says nothing: `Fields::without`, `Kind::blank`), never by the writer of a row it was handed: the yard says `fov_deg: 60.0` and goes on saying it. Of a file's comments only those it begins with are kept (`Layer::heading`); the yard's file was written into this spelling by hand once, with what its comments said moved to its head. ron writes a variant called `None` as `r#None`; a row made by code says it bare, as a person would, and is read as its kind's own type, which asks for the enum.
- *Everything made from the stage is made again at every change* (`Scene::restage`): the engine's values, the scene's world, what it says of its simulation; and the source of its voxels is let go when a row that decides them changed, so that the next to ask is given one of the rows as they are. "Redone only for what a change touched" is so for the typed `set` alone. For the yard a change is some tens of rows read again. The entities of the scene's world are therefore not the same entities after a change; the ids are.
- *Effects and environment.* `Scene::effects()` still hands back the effects and nothing else, with the count beside it (`effects_version()`, and `env_version()`): the callers are the app's frame paths, which another branch was changing as this was written. The count moves when the effects are to be taken again - made again from rows that changed, or to be worked out again for a sun that moved. Whether the environment is another is found by setting the two side by side, so `Cost` needs no word for it. What a change costs whoever runs the scene is kept as a set of `Cost`s until asked (`Scene::drain`). The scene itself is always what its rows say; what `drain` tells is what the caller holds of it.
- *The engine's tables.* One sun, one air, one wind, one start: `Kind::most`, an error. Two clouds, two places of harder wind, thirty-two effects: the first so many in the order of the rows, and a note saying how many of how many. The nearest to the eye is for whoever knows where the eye is (the runtime).
- *What a row names* (`Kind::refs`) and nothing answers to is a note with the nearest spelling there is, and what would have been made of the row is left out: an emitter of an effect there is not emits nothing. (A body or a role of a material the scene has not is still an error, as step 3 made it.)
- *Who stands on whom.* A parent that is not there, and a ring, are errors when the stack is composed, with the rows and their files named (it was a note). A thing with no `Transform` stands where its parent does. A parent that is not turned or scaled adds its place and nothing else, in f64, so that a height written under a parent is the height the engine is handed. What stands on a thing that is `off` is out of use with it. A view on a turned parent looks where both turns leave it looking; on none, as it was written, to the bit.
- *Places.* As the text has them, with this made definite: none is resident when a scene is opened, and one comes and goes when it is told to (`Scene::set_resident`) or by where the scene is looked at from (`Scene::keep_resident_about(eye, reach)`: in at `reach` from its box, out at half as much again; a place's own `reach` if its header says one - the default is the caller's, since this crate does not know where the trees hand over). The index is written when a scene is opened and it was not of the files, which is a file written by an open: said in a note, and a note too if it cannot be. A place lists no layers under it. A thing that stands on a thing of a place that is away is refused, as on anything that is not there. `memory_budget` is not built.
- A renderer preserves emitter state through `ParticleRenderer::remap_emitters`. The headless renderer forwards the edit to its own particles after installing the new effects. Each viewport tracks its own emitter timers and bursts.
- *The yard* has its `embers`, a `post` that is so far only a place (its model comes with placed models, step 10), the `lantern` that stands on it with its `Light` - a kind no build reads - and its `Emitter`, and `gate.view`.
- *Not built,* each with the step that needs it: `Change::Voxels` and `Instances` (11, 12); `Stack::push` and `pop`, sessions, `spawn` and `despawn` (8); `reload`, `pick`, a kind's `hints` and `schema()` (with the editor); `from` on a record, `over.removed`, a save's role and header (12, 13) - a part whose class is `Saved` is written nowhere until there are saves; the kinds `Placed`, `Exclude`, `Body`, `Motion`, `Joint`, `Soft`, `Spring`, `GasSource` and the `model` definition (8, 10, 12); nobody but `--emitter-test` yet looks at the two counts while a scene runs.

The checks, on the tree as committed. The first nine are unit tests of the scene crate (`tests.rs`), each writing in a folder of its own under the system's temporary one. Four of them were also run against a fault put in for the purpose, and fail on it: rows put back in another order than they stood in (a fault the test did not see until it was given two rows taken out of the middle at once), an index believed without its hash, a change that failed left in the layer, a parent's height left out of its child's. Check 10 has its fault in it.
1. `the_yard_opened_and_written_is_the_file_it_was`: a copy of the yard's file, 4,470 bytes, opened. `save()` writes nothing; its layer written all the same is the bytes it had; and what was written reads as the layer it was written from. `a_layer_is_written_in_one_spelling` holds every section of the layout against a literal, from a file written every other way.
2. `every_registered_kinds_default_goes_round`: the sixteen kinds that have a row that says nothing (eleven parts, five definitions), taken from the registry. Each such row is its kind's fields in the order declared, reads as itself, is what `()` reads as, and says nothing over itself. The four that have none are layer, material, body, role.
3. The lantern's `Light` is in the written file as it was (check 1), through every change of check 6, and one note when the scene is opened; `Scene::get` gives its fields as written, and it is no component of its entity.
4. `a_field_a_kind_has_not_names_the_file_and_the_line`: "…/yard.scene.ron:60: the entity "sun", its Sun has a field "elevation", and a Sun has none of that name (it has: azimuth_deg, elevation_deg, radius, intensity) - did you mean "elevation_deg"?" - and the same with the line for a field written lines after its row begins, a field of a definition, a field of what a layer lays over another's row, and a value that is not the field's (the row's line).
5. `an_id_is_defined_once_and_a_change_to_nothing_is_nothing`: "the entity "lamp" is defined twice: in …/under.layer.ron and in …/s.scene.ron"; a change laid over an entity there is not is one note, and no row, no entity, and nothing made of the sun it would have carried. Two ids that come to one number name both files too.
6. `a_change_and_what_undoes_it_leave_nothing_behind` and `a_change_to_what_another_layer_defines_is_laid_over_it`: thirty-six changes - every variant, to a thing the written layer defines and to one a layer kept by hand defines, a group of six among them. For each: the stage and the layer change; saved, the file is the layer and reads back as the stage; undone, the stage is the stage it was and the file the bytes it was; done again and undone again, the same. Twenty-one changes that do not hold (a second sun, a ring, a field the kind has not, a material a body is made of taken away, a thing of another layer taken away ..) leave the stage, the layer and whether it wants writing as they were.
7. `an_older_file_reads_through_alias_and_migrate`: a kind at version 3 whose versions 1 and 2 each called a field otherwise, registered under a name it did not always have. A file that says no version, under the old name, reads; so does a row laid over it that says one field; written, it says the new name, the new fields and `kinds: {"test:beacon": 3}`. A version this build has not come to, and one nothing reads, are errors naming the file.
8. `places_come_and_go`, two places in a folder. Opened with no index: five rows of places read, the index made, a note. Opened again: three files looked into, **no row of a place read**, no note, the index as it was. One file changed: its three rows read, "places.index.ron was not of the files as they are: made again (read again from their files: mill)". Every hash in the index altered, an index that does not read, a place no longer listed: made again and said. The same id in both, in a place and in the scene's own file, the same definition in both: errors naming both files, with neither place resident. What the scene's file lays over a well of the hamlet waits (`Stage::waiting`) and is no note; the hamlet made resident, the well has the name and the emitter's scale laid over it, its bucket stands a metre over it, and the effects have its emitter; let go, all of it is gone and the change waits again. By the eye: in at 350 m of its box with a reach of 400, still in at 550, out at 650; the other place by its own reach of 50.
9. `the_scenes_world_is_its_rows`, `what_stands_on_what`: the yard's five rows are five entities, each found by its id's number and carrying its name; the lantern's `Emitter` and `Transform` are components of their types and its `Parent` is the post's entity; it stands at 515, 32 + 3.1, 507, to the bit. On a cart turned a quarter and twice its size, a seat a metre ahead is two metres to the side, and an eye on the seat looks where both turns leave it. "the entity "lantern" (…) stands on "pots", and there is no such entity - did you mean "post"?"; "the entities "a" (…) and "b" (…) stand on one another in a ring".
10. `tools/measure/emitter_remap.sh` (headless, 2560x1440, 400 frames, alone under the lock): the yard with two braziers over it, each letting off 600 cinders once, seen from the start turned an eighth to the right; the lantern, the first emitter of the three, put out of use at frame 200. Each last frame against the first run's: the scene left as it is, again, 0.1657/255 in the mean and no pixel beyond 8/255; the lantern put out of use and the particles told, 0.1667/255 and 2 pixels; the same and the particles told nothing, 0.5181/255 and 17,000 pixels - the near brazier's cinders let off a second time. (Run again: 0.1663/255 and 7 pixels; 0.1664/255 and none; 0.5228/255 and 16,990.)
11. `cargo test --release --offline --workspace`: voxel-app 14, voxel-ecs 18, voxel-engine 44 and 3 ignored, voxel-scene 45, voxel-sim 141 and 1 ignored, doc-tests 2. The golden block is the committed text line for line but for two of `cargo test`'s lines - voxel-engine's 43 now 44, voxel-scene's 22 now 45 - and the text is changed by those two. No line of the yard's moved: its world's hash is what it was (and its world is asked for under the key it had, `near_4cb373a22dd0fd82`), the streamed tree matches a fresh build, twenty crates lie at 32.37 m. The worlds load from the cache with the node counts they had and the twelve hashes are the text's. Stills against a run of main the same day: 0.042/255 and 0.024/255 in the mean (0.036% and 0.002% of pixels beyond 8/255), the flight's last frame 0.043/255 (0.036%). The yard's: 0.173/255 with 104 pixels beyond 8, of which 103 are in a box 19 by 33 pixels where the lantern is - its embers; with its crates 0.148/255 and 295, of which 294 are about the lantern (two runs of main against a third: 6 and 7 pixels, and none and one). `lod_truth.sh` one number of twelve 1/255 off. Flights against that run's: 2.85 and 2.85 ms streaming, 2.76 and 2.76 not, the walk 2.68 and 2.68, the strafe 2.62 and 2.62, the turn 3.69 against 3.67. The blast test left one piece hanging in this run. The machine was at other work throughout (load 10 to 15).

What step 7 will meet:
- The kinds its files need are registered: `particle`, `effect`, `soft`, `gas`, `Wind`, `WindZone`, `Cloud`, `ParticleZone`, `Emitter`, `Tour`, beside those of steps 2 and 3. `viewer:flight` is the viewer's to register; unregistered, it is kept as written and noted at every open.
- What a maker hands over whole and what rows say are joined, the maker's first (`effects::build`): a row may name an effect that was handed over. Moving the alpine effects to rows is emptying `Prebuilt::effects`; the lists are then in the order of the rows - kinds of particle and effects as their tables have them, zones, clouds and emitters as the entities stand - which is the order `alpine_effects()` makes them in if the files are written in it. An effect past the thirty-second is noted, not refused.
- Heights. A child's place is its parent's and its own added in f64 (`ground + 150.0` for the cloud, as the code has it), and a zone's foot and top are its entity's height less `below_m` and plus `above_m`, each widened from f32 first.
- `author()` leaves the defaults out of the rows it writes itself (`Fields::of(&part)?.without(&blank)`, where `Record::with` and `Layer::define` write every field), and writes the file by `Layer::text`; the check that holds the file equal to it compares that text. The layout is the writer's, not the one this document's listings are set in. `materials.defs.ron`, `effects.defs.ron` and `kinds.defs.ron` are role `Defs`: any layout, comments kept, never written; what an editor changes of them lands as an `over` in the scene's own file.
- `Scene::tour()` gives the scene crate's own `TourStop` (its caption a `String`); the viewer takes the test scene's, whose caption is `&'static str`.
- The five `LV_` switches of the effects code read the environment inside what will be the authoring function; as rows they are `off` on an entity, which `Overrides` cannot yet say (it has `hide` for definitions and `set` for a field).
- Soft kinds and gases as rows join what was handed over (`sim::Asked`), as bodies do; a kind said both ways is an error. The rates are the `sim` rows' already.
- "Zero rebuilds of the effects during the flight" is `Scene::effects_version()` not moving.
- The voxel stack is still read as one `layer` row (`Stage::generator`).

### Step 7: Alpine's setting, materials, effects and kinds become its files

alpine_effects.rs's code becomes `author(seed, depth, pos) -> Layer` in alpine_content.rs: it WRITES the sun, wind, storm, emitters, spawn, vista and tour as records, with heights from the same calls and arithmetic as today.

'voxel --author alpine' writes setting.layer.ron. materials.defs.ron, effects.defs.ron and lib/kinds.defs.ron are written once from the code's tables and physics.ron, then kept by hand.

The root file lists them; Prebuilt is empty. --seed, --depth and --pos replace the setting layer with author(..) in memory, so every measure script keeps its picture.

The voxel stack is still the one row 'alpine:stack'. The cache tag is still alpine's own; it gains a suffix only if the file's materials or water level differ from the compiled ones.

**Check.** - A test holds author(1337, 10, None), written canonically, byte-equal to the checked-in setting.layer.ron.
- Effects built from the files has the same Debug text as alpine_effects() called directly; the same holds for the tour, the start camera and Environment bit for bit, and for the material table's gpu_bytes().
- PhysicsDefs from the rows equals the parse of physics.ron.
- The first run logs 'loaded cached' (the key did not move); the twelve hashes and the whole golden block are identical.
- Debug builds assert zero Effects rebuilds during the benchmark flight.
- one_motion.sh and ground_tests.sh (they pass --pos) give their golden pictures.
- Changing one albedo in the materials file gives a different key and a rebuild, not a stale hit.

#### Step 7 as implemented

Alpine reads its material palette, physics definitions, environment, emitters,
camera stops and flight settings from checked-in RON layers. The yard and
Alpine resolve build and pour materials from `extra.viewer`. The
`alpine:stack` generator supplies the terrain. The previous
`Made(by: "alpine:scene", ...)` spelling still opens older scenes.

- `voxel --author alpine` reproduced the setting byte for byte. Tests compare
  GPU material bytes, physics definitions, effects, start camera and tour
  against the old content code, including diagnostic variants and distant
  anchors.
- The existing near and far caches loaded. The deterministic golden block
  matched after updating test counts. Every node, material and normal hash
  matched for all four generator configurations. The wall edit survived the
  6 km streaming check.
- Comparing the merged step 6 baseline and the file-backed scene, mean pixel
  differences were 0.0423/255 at spawn, 0.0236/255 with effects and
  0.0440/255 in flight. The streaming flight took 2.84 ms steady on the
  GPU. Interactive fullscreen pacing is tracked in TODO.md.
- The `one_motion.sh` benchmark path with an explicit `--pos` anchor
  produced identical frames before and after. Across all four ground
  paths in `ground_tests.sh`, the largest channel difference was 1/255.
- A separate cold-cache run changed one rock albedo. The authored world used
  `near_b6b8f2c5f8b11b9f.lvw` and the edit rebuilt into
  `near_10950a0e977e9b85.lvw`. Repeating each configuration loaded its
  own file. This check used the same anchor, no far tree and generation bias
  16 for both builds.

### Step 8: Sessions: play, stop, and the simulation mirrored by id

- SimCmd, with per-kind upsert/remove registered by the plugins for Body, Joint, Soft, Spring and GasSource.
- Control-set systems reconcile springs and gas sources by Id.
- Sim::extract, publishing while paused, step_once.
- Scene::session, play and stop, with the session layer as write target and EditLayer::clear on the session.

The yard gains its crate, spring joint and water spring.

**Check.** - Stop is exact: on the yard, with the camera still, the authored layers' bytes and LV_WORLD_HASH before play equal those after play (dig, pour, throw) and stop.
- The crate hangs on its spring in a headless still stepped by hand; the count lines repeat run to run.
- Removing the spring entity stops the water (a count of wet cells stops rising).
- A body picked from a snapshot answers its scene id.
- The alpine simulation tests print the golden counts; step times are inside the noise band.

**Session implementation (2026-12-10).** The application test opens the yard, changes voxels through dig, pour and throw during play, stops, and compares the authored scene bytes and the packed tree with a fresh build. Old worker handles can write only to their detached play layer. The mirror tracks authored body and source IDs, including in paused snapshots. A snapshot pick resolves the actual occupied body voxel and returns its owner. In two 600-step headless runs the authored crate settled at 33.65 m on its spring. The dropped crates settled at 32.37 m. Changing a typed simulation part still serializes its row and rebuilds the affected mirror inputs. The windowed editor controls and on-disk voxel deltas have their own later steps.

### Step 9: The one step that touches fingerprinted files: the alpine crate, the new key, place.rs

Done as separate commits against a scratch cache folder, so the user's caches are rebuilt once, at the end.

a. alpine.rs, alpine_place.rs, noise.rs and the authoring code move to crates/alpine. 'alpine:stack' is deleted. The scene lists "ground", "boulders" and "forest" as in the final file. One near AlpineSource serves both the stack and the height queries.

b. Every scene uses the key from resolved values. engine_fingerprint is the engine's own four files; alpine hands over its own.

c. place.rs: Composed::bump and sibling, VoxelModel::from_voxels and bake, Scatter's memo keyed by an instance id rather than its seed. material.rs: id by name, unique names. world.rs: BUILD_STOP becomes per build.

Engine and sim tests that used alpine get a small content of their own.

**Check.** After each commit:
- The twelve LV_WORLD_HASH numbers equal the golden text (the keys change; the worlds may not).
- --stream-test --edit-test, lod_truth.sh, both stills at --diff 0, the simulation counts and the flight are as golden.
- 'grep -rn alpine crates/voxel-engine/src crates/voxel-scene crates/voxel-sim/src' finds nothing.
- The key audit test passes for alpine: seed, water level, each boulder number, a material's albedo and each flag variant move the key; an emitter, a tour caption, a name do not.
- Build time and peak memory of a full build are no worse than golden (two sources in place of three).

### Step 10: Hand placement: models, a list layer, Placed

- ListLayer in a new file: x,z cells, id order, insert/remove/move returning boxes, its own growing model slots.
- `model` rows (core:box, core:ball, File .lvm); Placed entities with a pivot.
- The overlay path: boxes merged per 64 m cell, nearest first; a full-stack build under --no-stream.

The yard gains its walls, post and cairn.

**Check.** - Overlay proof: the cached procedural yard plus the overlay, drained to idle with the camera still, has the same LV_WORLD_HASH as a fresh build of the full stack. Run again with 1,000 scattered test placements.
- Two runs give the same hash (the order is the ids', not a hash map's).
- Moving the cairn with apply and undoing it returns the hash.
- Dragging in a model the world was not opened with changes neither the cache key nor the prefab table.
- The yard's key is the same before and after the props are added: the audit test's 'does not move' side.
- Time to lay in 1,000 and 100,000 placements is measured and written down, with the frame times while it happens.
- Alpine's golden block is identical (it has no list layer).

**Integrated placement checks (2026-12-10).** The yard's walls, lantern post and cairn load from scene entities. File models use material names, explicit pivots, quaternion rotations and uniform scale. The test in `crates/voxel-scene/tests/distant_placements.rs` opens two file-backed entities from scene RON, locates the rotated geometry in the packed far tree at ±204.8 km and identifies each entity by its occupied near voxels on arrival. The initial 204.8 km comparison of 512 m wide, 1,024 m tall facades saw 16 changed pixels east and 15 west. At 409.6 km the east facade changed only one pixel. Independent material samples could drop adjoining panels that together cover a coarse cell's face.

The far projector now counts occupied lines along each axis of the model's clipped voxel grid. When every line in a projection meets material, its rectangle can contribute to a fully covered coarse face. A sweep over clipped rectangle edges combines adjoining and overlapping projections, including pieces from different placement layers. A gap disqualifies the combined face. The worker reuses the per-cell rectangles and sweep buffers. In the signed 1440p Vulkan tests the saved facades change 21 pixels on both 204.8 km skylines and six east and four west at 409.6 km, with a 3/255 minimum channel difference. Reopening after a material ID change reproduces the four complete images. Run `cargo test -p voxel-scene --test distant_landmarks reopened_file_models_change_the_skyline -- --ignored --nocapture --test-threads=1` on a Vulkan device. The source test `adjoining_panels_cover_a_far_cell_face_for_every_sample_seed` splits the wall across two placement layers and checks it across 16 seeds on both sides of the origin.

#### File model loading

The asset browser validates the material names, run lengths, grid size, pivot and end of an LVM file while retaining just the grid metadata. A first placement or animated rig part decodes the voxel grid once. Generated models still sample their prefab at the scene’s instance block size.

The CPU profile opens a fresh scene for each observation. The first operation obtains the bounds and pivot through the asset browser's scene API. The second initializes the scene's live voxel source, including the first placed instance. Setup, test file generation, rendering and subsequent coarse LOD construction are outside the timed regions. The checks sample both materials and holes after remapping the source palette. The comparison used four runs in baseline, candidate, candidate, baseline order on one Ryzen 7 9800X3D core. Each run gathered twelve observations after a warm-up.

| Synthetic file model | LVM bytes | Browse median before / after | First placement median before / after |
| --- | ---: | ---: | ---: |
| 256 × 128 × 256 gallery with floors, columns and two walls | 1,245 | 2.58–2.65 / 0.22 ms | 16.58–17.49 / 0.48–0.49 ms |
| 96 × 96 × 96 alternating materials | 19,769 | 25.47–25.53 / 2.86–2.87 ms | 28.39–28.51 / 3.38–3.39 ms |

The alternating grid's slowest first placement took 4.77 ms. Across separate fresh processes running the entire fixture, peak RSS fell from 24,772–24,776 KiB to 16,752 KiB. Run `cargo test -p voxel-scene --test vox_import file_model_browse_and_first_placement_profile -- --ignored --nocapture --test-threads=1` to repeat it.

### Step 11: Stored edits and undo for voxels

In edit.rs: shapes with seq (the liquid's handles follow seq), region packs of 256 m with 16 m sub-blocks, dirty regions, capture/restore, as_ground.

In voxel-scene: Edits layers under the session layer, `standing`, the probe hash in headers, Change::Voxels with its patch inverse, the memory budget at open.

The yard gains its pit and pond.

**Check.** - Write then read of a layer gives the same tree hash, and the same bytes when written again.
- A shape's f64 bits survive the text.
- A brush stroke and its undo return the hash.
- The pond holds its water and no more: dig beside it, and the wet-cell count after settling is at most what was authored. The same layer with standing: true floods the dig.
- A/B of the yard's build and stream times with one and with two non-empty edit layers, written down before any scene relies on it.
- A pack made over another probe opens with the 'other ground' note.
- Alpine's golden block is identical.
- Regions come and go: with edits at two sites 50 km apart, resident edit memory near either is that site's alone, and the tree hash over a site after leaving and returning equals the hash before.

**Integrated storage checks (2026-12-10).** Scene Save writes authored changes through `Scene::save`. Each layer records its material names, generator probe and compact shapes in `shapes.ron`. Sparse voxel overrides live in content-addressed 256 m region packs. Their 16 m sub-blocks are compressed independently. Only the manifest publishes the new generation. Reopening restores a pair of edited towers at ±204.8 km and preserves the single 6.25 cm air cell inside each, even after the material IDs change. A finite authored water layer supplies 64 voxels to a dig; the same layer set to standing supplies 128. A grouped brush with an entity rename and near and distant edits survives undo, redo and Save with both packed trees and the saved files restored exactly. The yard’s 6 m square pit and finite water are stored as two compact shapes. Disk-space reclamation and game saves remain open.

**Decoded edit residency (2026-12-11).** The first paged reader verified the v1 packs one compressed sub-block at a time and retained the compressed backing plus an index of signed chunk coordinates, extents and coarse materials. Exact reads inflate a 16 m page on demand. Each authored layer retains up to 32 MiB of decoded clean pages by default. `Scene::set_edit_page_budget` changes the per-layer limit. Writable chunks survive page eviction. Save snapshots changed regions, removes empty regions from the manifest and retains untouched pack references. At ±204.8 km the integration test moves the same streamer west, east and west again. The reachable near-tree nodes, normals and materials match on return, including the adjacent 6.25 cm opening. Both far landmarks, Play/Stop, brush undo, region removal and byte-identical manifest restoration are covered.

On Linux, the ignored `measured_region_load` case used 16,384 mixed-material chunks in 64 regions, two written voxels per chunk. Three separate processes per version gave median peak RSS of 93,664 KiB eager and 20,008 KiB paged. With a 2 MiB clean-page limit the median open was 21.1 ms. After exact reads at all 64 sites the median total was 39.4 ms, versus 45.5 ms eager. The paged layer retained 135,040 compressed bytes, zero decoded bytes at open and 1,189,928 decoded bytes after visiting every site. The limit covers retained clean decoded pages. Compressed backing, the global index, temporary decode workspace and writable chunks are additional. These figures describe the original compressed-in-memory implementation.

**File-backed authored pages (2026-12-11).** Region payloads and `shapes.ron` keep their v1 spelling and content hashes. Save also writes a reproducible `.lvi` beside each new immutable `.lvr` revision. It contains page checksums and sorted chunk summaries with local coordinates, written extents and representative material IDs. The index checksum, expected revision and region-header digest are checked on open. Coarse material and extent queries use these summaries. The first exact read seeks to the selected compressed 16 m page, checks both compressed and raw checksums, resolves its material IDs by name and puts its decoded chunks in the layer's bounded clean cache.

A missing, stale or damaged summary costs one streaming pass over that region. Open verifies its v1 revision hash and constructs the summaries one page at a time. A writable project retains the repaired index by atomic rename. A read-only project remains usable and repeats the scan at its next independent open. Older readers ignore the extra files. Copying only the original authored files also works. Save continues to report authored files. The derived indexes can be regenerated.

The process retains the global chunk/coarse indexes, per-page file ranges and checksums, resolved palettes, shape records and writable chunks. It retains zero compressed payload bytes on the heap. Each independently opened layer with sparse authored edits creates an owner-private snapshot directory in the system temporary directory (on Unix, `$TMPDIR` or `/tmp`, directory mode 0700). Opening hard-links each published region into that directory, then reads its header through the private name. Pinning the source inode before inspecting the header makes an atomic replacement safe. Palette views share these pinned revisions. A page opens its private name only for the duration of the read. All regions together hold zero idle file descriptors. Exact reads continue to work after saving a new generation, replacing the project directory or unlinking the original files.

A source on another filesystem, an un-linkable read-only volume or a symlink may require a private copy. The reader copies the complete region from one open source descriptor in 64 KiB buffers and verifies its content against the published v1 revision. This fallback costs disk space and a full read per independent open. `EditResidency::copied_file_bytes` reports the compressed payload portion of private copies, and `payload_read_bytes` includes that traffic. Hard links share the original data blocks and keep them allocated through source deletion. Releasing the final view of a layer removes its private directory and all its entries during normal shutdown. A crash or a direct process exit that skips Rust destructors can leave `longvoxel-edit-snapshot-<pid>-<serial>` directories for system temp cleanup. Opening a sparse layer reports an error if the temporary directory is unavailable or snapshot storage runs out. Layers without sparse edits need no snapshot directory.

The decoded-cache budget excludes the always-resident indexes, temporary decode buffers, writable chunks and the operating system's file cache. Saves still materialize the changed regions they encode. Checksum or read errors include the path and block. `EditLayer::try_get` returns the error directly, and an infallible streaming sample logs and records it. `Scene::edit_storage_status`, synchronous world builds and Save surface recorded faults. A failed page cannot be promoted into a writable chunk.

The ignored `edit_store::file_tests::measured_file_pages` fixture creates 16,384 mixed chunks, 128 independently compressed pages and 64 regions. It uses `LV_EDIT_MEASURE_DIR` for its directory. Run once to write the fixture and start a fresh process to measure it. The historical compressed-memory and first file-backed readers below used the same 19,496,604-byte payload and a 2 MiB clean-page budget. Measurements start after the small `shapes.ron` manifest has been read. Linux `rchar` counts bytes requested through read calls, including filesystem-cache hits.

| Median of three release processes | Compressed-in-memory v1 reader | File-backed reader |
| --- | ---: | ---: |
| Region-open read volume | 19,514,557 bytes | 152,355 bytes |
| Payload read at region open | 19,496,604 bytes | 0 bytes |
| Region-open time | 218.6 ms | 14.2 ms |
| Time through the first exact read at all 64 sites | 333.0 ms | 120.0 ms |
| Peak process RSS through all reads | 32,432 KiB | 20,384 KiB |

The file-backed reader requested 9,749,703 payload bytes by visiting one of the two pages per region. After those reads it retained 1,784,952 decoded bytes and zero compressed bytes. Both readers were measured with warm filesystem cache. The first page visit took a median 1.61 ms, with a worst measured visit of 2.17 ms across the three file-backed runs. Peak RSS includes temporary decoding and allocator memory. The new process used 11,344–11,600 KiB immediately after opening the index, up from 6,296–6,480 KiB before open.

The first file-backed version pinned one open file per region. It retained 64 descriptors for this fixture and failed opening its thirtieth region under a 32-descriptor soft limit with three inherited descriptors. In a separate round-robin comparison on the same fixture, each of the three modes ran in three fresh release processes with warm filesystem caches. The native temporary directory was on the source filesystem. A tmpfs temporary directory forced the verified-copy fallback.

| Median of three processes | Held descriptors | Private hard links | Private copies on tmpfs |
| --- | ---: | ---: | ---: |
| Idle region descriptors | 64 | 0 | 0 |
| Region-open read volume | 152,355 bytes | 152,355 bytes | 19,666,816 bytes |
| Compressed payload read at open | 0 bytes | 0 bytes | 19,496,604 bytes |
| Additional region file contents on disk | 0 bytes | 0 bytes | 19,514,461 bytes |
| Region-open time | 10.65 ms | 4.22 ms | 23.56 ms |
| Time through one exact visit to all 64 sites | 114.60 ms | 111.68 ms | 130.63 ms |
| Median first exact page visit | 1.60 ms | 1.60 ms | 1.61 ms |
| Peak process RSS | 20,300 KiB | 20,508 KiB | 20,624 KiB |

Both current storage paths also completed all 64 visits with the process soft descriptor limit set to six, including three inherited descriptors. The Linux `measured_distributed_regions` stress case, configured with `LV_EDIT_FD_DIR`, opened 2,048 distinct 256 m regions under a twelve-descriptor soft limit. All 2,048 coarse samples needed zero page faults. One exact read per region issued 2,048 faults with no retained decoded pages. Across three release processes with the fixture and temporary directory on tmpfs, median open, coarse lookup of all sites, exact reads of all sites and complete snapshot teardown took 15.19 ms, 0.155 ms, 8.12 ms and 1.33 ms respectively. Linux counted zero idle region descriptors before open, after open and after teardown. Peak descriptor use scales with simultaneous page reads and snapshot creation, while temporary directory entries and resident summaries scale with the regions and chunks in each live generation. These timings cover CPU storage operations, independent of renderer frame rate.

**Decoded chunks and painting (2026-12-11).** A material ID of zero is explicit air. A separate written bit determines whether to read the material or fall through to the underlying layer. A chunk may hold one material, one different voxel, two materials selected by a bit per voxel, a palette of up to sixteen indexed by nibbles, or a dense ID array. Reading a page chooses the representation from the resolved IDs in written order. The clean cache accounts for the actual owned arrays. Its capacity on the mixed file fixture above went from three to fifteen pages under the same 2 MiB limit. The region format and revision hashes are unchanged.

The brush computes one coverage mask per touched chunk. Box spans and sphere rows update the written bits and material storage together. History keeps the old written bits and material IDs for the covered voxels only. Undo and redo can erase overrides and restore explicit air without disturbing a neighbouring stroke. [Release measurements and limitations](../../tools/measure/edit-storage.md)

### Step 12: The hybrid: masks, keep-outs, make it mine

- Masked in a new file; `over.removed` and Exclude; Change::Instances with Composed::bump.
- pick answering Instance.
- The promote Group, baking a tree to a plain grid.
- A fixture scene, alpine-hamlet: the alpine root, one area layer with an Exclude, six placed box houses and a terrace shape with ground: true.

**Check.** - --scene alpine-hamlet --stream-test --edit-test passes (streamed equals fresh, with thinning in the coarse stand).
- The overlay proof of step 10 passes on it.
- No tree voxel is inside the keep-out box (a count over the box at cell 1).
- Promote a tree, move it 10 cm off the grid, compare with a fresh build.
- Removing an instance on one thread is seen by the streamer and the simulation (the generation): a stream test after the change.
- Plain alpine is not wrapped: its golden block and flight times are unchanged.
- A second hamlet 300 km from the first, a place with its `region` on the same generator: open reads neither; each is resident while the camera is within reach and not after; fly from one to the other and back, and the first is as it was (tree hash over its box, entity count) with resident memory back to what it was before the journey.

### Step 13: A save game

save_game and loading a Save layer: session edit packs, entity overrides and session-made entities, Motion, removed instances, registered state for sheets and liquid.

Saving is at rest, with the manifest written last and two generations kept.

The walking host implements two generations for player, fixed-clock and rigid-body state. Its v2 slot also contains the exact Play voxel layer and queued dig/fill actions. Edited 16 m blocks page from the file on demand. On a 100 km trip the character stood on the filled platform, reopened with zero terrain payload I/O, returned to the original pit and matched uninterrupted play byte for byte. Missing primaries, damaged manifests and on-demand page checksum faults recover the previous generation with a diagnostic. The Yard check below still requires fluids, rubble, and session entity codecs. [Walking saves and excavation](../game-loop.md#dig-fill-and-return-to-an-edited-world)

**Check.** - Yard: play, dig, pour, throw, wait for rest, save, quit, load. The tree hash and the body and wet-cell counts equal those at the moment of saving.
- The cached tree is not rebuilt, and no file under .cache changes (checked by modification time).
- A save whose manifest is missing or whose hash fails loads the previous generation and says so.
- The same on alpine with one blast: the session pack is kilobytes.
- A blast, then 100 km away and at rest: the session region is on disk and out of memory. Save there, quit, load: only the regions near the player are read (a count), and going back shows the crater.

### Step 14: The runtime crate and the dig service; the far keep-out

Pure moves:
- live.rs, the window loop and pacing, and the governor go to crates/voxel-runtime.
- Breaker, DigJob and Change go to voxel-sim.
- viewer.rs becomes the test viewer on the runtime.

Then, separately: the far generator is handed the Exclude boxes and tree 1 is rebuilt over them.

**Check.** - For the moves: golden block identical, and the windowed benchmark interleaved as in step 4, announced first.
- For the keep-out: a still of alpine-hamlet from 25 km shows the clearing; plain alpine's far hash is unchanged.

## Not doing

- More than one voxel world in a scene (planets, a ship's interior, a dungeon instance), or a world that curves or wraps. One flat world without an edge is in (step 4b). The format reserves `world` rows by name and `parent`; nothing is built for a second.
- Templates, nested overrides and variant sets in the first deliverable. The grammar for an instance (`from`, ids `instance/child`, the same `over`) is fixed now and built with free placement.
- Rotation of placed models, .vox import, the mesh voxeliser, mesh characters, local lights, UI and audio. Each has its kind or row named above and is its own piece of work after this.
- A stored rule for standing on the ground (`on: Ground`). Heights are stored absolute, written by the code that finds them, because the terrain answers differently for each step it is asked at (alpine.rs:1112-1118) and a tool without the generator could not place the entity.
- Entities made by code at every open, for alpine. Its storm, tour and spawn are stored rows. `Made` layers stay in the format for worlds that are truly procedural; their rows are read-only and are changed by `over`, so an edit is never lost.
- A generic data-driven scatter with named density fields, a node graph or an expression language for generators. A rule is registered code with numbers.
- Reflection, a derive macro of our own, a foreign ECS, dynamic plugin loading, or serde in voxel-engine.
- Splitting voxel-engine into core and render crates.
- Rule-placed instances as entities, or authored structures stored as edits when they could be models.
- Changing the body render slot or the 12-bit contact keys. The simulation's indices stay small because scene entities live in the other world.
- A felled tree saved as a removed corner and a posed body. Digs keep writing its voxels (about 80 kB a tree on disk by the notes' model) until that is its own measured step.
- Saving in flight, saving without a pause, autosave, and a save that spans several scenes. The first save is at rest, in generations, with a commit record.
- A height layer for kilometre-scale sculpting, coarse levels of stored voxels, and placed models in the far tree.
- Authored places scattered by a rule (a village template stood at sites a generator picks). The grammar is reserved - a rule layer whose instances are layer templates, each addressable as (layer, site) like any rule instance - and it is built with templates, after free placement.
- Reopening the voxel world under a living window. reload answers NeedsReopen with the reason.
- A one-pixel id readback for hover picking. Hover uses the CPU march on a worker thread when the editor needs it.
- Trace share, governor, resolution, light budget, quick start, cache policy, viewer keys, dig rules or test flags in a scene.
- New LV_ switches or working-directory-relative paths in new code.
- Gravity wells, a kinematic body, an authored clock that moves the sun, per-material break-into tables. These are named as later work, not designed here.

## Risks

- I ran nothing. Every bit-identity claim (the heights the authoring function writes, Effects rebuilt from rows, the key not moving in steps 2 to 8) is a plan to be proved by the step's check, not a finding. If a check fails, the step is not merged.
- Line numbers are of main at 8055e7b and will shift when the four unmerged branches land. Step 0 exists for that; steps 3, 4, 8 and 14 touch the files those branches rewrite.
- Capturing one level of field names over RON text leans on how ron 0.12.2 hands a struct to a visitor. I confirmed RawValue and its default-options parse in the source, not the capture end to end. The version is pinned, a test round-trips every kind's default, and a small splitter is the fallback.
- The overlay path (cached procedural tree, then hand placements, masks and edits laid in by Streamer::rebuild) has no measurement. rebuild runs ahead of all other streaming work, so a large overlay can make slow frames at open. Boxes are merged and budgeted and the cost is measured at 1,000 and 100,000 in step 10; if it is too high, the baked cache keyed by authored_rev becomes necessary sooner.
- The streamer's round trip (found 2026-12-10): what was taken for its fault was the test's - it told the streamer the camera once where a viewer tells it every frame, and was prepared for, tens of metres ahead, for good. Tests that move the camera are sound now and `--stream-test` settles before it moves. One real fault is left and is in the golden block as it stands: a block made coarse to nothing is not brought back when the camera returns (TODO.md), seen six kilometres from the spawn and not at it.
- The coarse-cell fix changes what distant edited cells show and adds work inside EditLayer::set under its write lock. It is small by reading and unmeasured. If the liquid's step time moves, the fallback is to answer 'kept' for such cells from the same counts instead of filling them.
- One Edited per authored edit layer: the cost of a second and third non-empty layer in classify, which is asked hundreds of millions of times in a build, is unknown. Step 11 measures it before any scene relies on it. The fallback is one authored Edited with regions owned by layers.
- Scenes with stored overlays over a code generator may be per machine: the tree models are grown with libm calls (by the notes), so a removed corner or an edit made on one machine may not match another's generator. The probe hash detects it and says so; it does not cure it. The cure is baking models to .lvm or keeping libm out of what decides a voxel.
- Beyond the hand-over to the far tree, voxel edits now appear at long range. Placed models and the change to the coarse forest when a village is cleared still need verification. This will be seen from the 6 km-up vantage.
- Unshared list models: a town of hundreds of identical houses costs nodes per copy until shared list models or the baked cache land. That is fine for the yard and a hamlet and unmeasured for a town.
- Labels as ids put a duplicate into one person's error at load, never a silent merge, but two branches that each add a label of the same name will meet that error on merge. Tool-minted ids avoid it; hand-written files are the exposure.
- Definitions are named, so renaming one is a project-wide pass; a scene outside the project root is not reached by it and will report a dangling name at its next open.
- Step 9 costs one rebuild of the cached worlds (about 40 s and about 0.9 GB rewritten), and the measure scripts' first run after it is slow.
- Two alpines exist from step 7: the checked-in setting layer and author() run in memory for --pos and --seed. The byte-equality test is what keeps them one; if it is ever skipped the file can rot unseen.
- Step 4b is the largest change to the engine in this plan. The streamer finds its nodes by their path from a root that has never moved (stream.rs), and every number the renderer keeps from frame to frame is relative to that root: a shift that moves all but one of them is a flash or a pop on that frame, and one that is wrong in the streamer is a hole 30 km wide. Its check is therefore a picture across a forced shift and a tree hash after a 200 km flight, and it is not merged on anything less. A slab that leaves the window and comes back is the round trip of TODO.md's "made coarse to nothing" at the largest scale there is: that fault is cured before this step, or with it.
- A world without an edge is as good as its generator far from the origin. The engine hands over i64 voxels and f64 metres; noise written in f32, or hashed from i32 cells, repeats or goes coarse on its own schedule. Alpine's is checked at 1,000 km in step 4b and whatever it shows is written down.
- The windowed 1% lows can only be proved in the window (steps 4 and 14). Those runs appear on the user's desktop and must be announced and interleaved.

## Questions for the user

Each with the recommendation the work will follow unless told otherwise.

1. **Answered 2026-12-10: no.** The question was whether one 65.5 km world could be the unit of a scene for now. The user: "I don't want 65km world limits at first. Remember a core part of this voxel engine is having both procedural and handcrafted worlds, as well as a mixture of the two ... minecraft type world terrain for a massive, massive map, but specific human-authored settlements/parts of the game." The design is revised for it: [The world has no edge](#the-world-has-no-edge). Still left as later engine work, and not asked for: several worlds in one scene (planets, interiors) and a world that curves or wraps.
2. Should the alpine scene's storm, tour and spawn be fixed rows in its file that an editor can drag, with the test viewer's --seed and --pos re-running the alpine authoring code in memory so the measurement scripts keep their pictures? I recommend yes. The alternative is to compute them at every open: the file then adapts to any seed, but they cannot be moved in an editor without first being baked.
3. What must the first save game keep? I recommend a save taken at rest: digs, settled rubble, water where it lies, bodies where they came to rest, the camera and the clock, with a short pause while things land. Saving a blast in mid-air or saving without any pause is more work in the simulation and can follow.
4. Are named assets acceptable, meaning a model or effect is "alpine:tree/larch/07/c" or "yard:crate" in every file, and renaming one is a tool pass over the project? I recommend names: files stay readable and a mod overrides by name. The alternative is opaque ids with a name hint: renames are free, and every reference in every file is a number.
5. Do body kinds, soft kinds and gases live in one library file that scenes share (assets/lib/kinds.defs.ron, listed by alpine), with a scene free to define its own beside it, as the yard does? I recommend that.
6. **Answered 2026-12-10.** Authored landmarks need hundreds of kilometres of sight distance when visible. Keep separate tests for far voxel edits, placed models and forest exclusions; the detailed-tree wall six kilometres away and the 200 km window flight exercise different requirements.
