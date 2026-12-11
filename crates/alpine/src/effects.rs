//! The alpine test scene's effects: content, like its terrain and its
//! materials, not part of the engine. (Kept apart from `alpine.rs` so that
//! changing it does not make a new world.)

use crate::terrain::AlpineSource;
use voxel_engine::effects::{
    Cloud, Collide, Effects, EmitShape, Emitter, ParticleEffect, ParticleKind, ParticleZone, Snap,
    Splash, Wind, WindZone,
};

/// Where the scene's rain falls, from its spawn point: on the near shore
/// of the lake below it, to the right of where the camera starts out
/// looking - over water, meadow and trees. (And 180 m to the side of the
/// benchmark's flight, which passes it without entering it.)
pub const RAIN_FROM_SPAWN_M: [f64; 2] = [-560.0, -330.0];
pub const RAIN_RADIUS_M: f32 = 95.0;

/// What the scene has besides voxels. `spawn`: its spawn point (metres).
pub fn alpine_effects(source: &AlpineSource, spawn: [f64; 3]) -> Effects {
    // (diagnostic: LV_RAIN_AT=dx,dz puts the storm elsewhere - over the
    // lake, say, at -560,-330, to look at rain on water)
    let at = std::env::var("LV_RAIN_AT")
        .ok()
        .and_then(|v| {
            let (a, b) = v.split_once(',')?;
            Some([a.trim().parse().ok()?, b.trim().parse().ok()?])
        })
        .unwrap_or(RAIN_FROM_SPAWN_M);
    let (x, z) = (spawn[0] + at[0], spawn[2] + at[1]);
    // (the rain falls to whatever is highest there: the ground, or the lake)
    let ground = source.height_m(x, z, 1.0).0.max(source.water_level());
    // (it comes down on the wind)
    let fall = [2.6, -9.5, 1.5];
    // The drops, to whoever stands in it: each a short bright stroke that
    // stops where it meets a leaf, a bough or the ground, and leaves a
    // ring there for a moment.
    let rain = ParticleKind {
        name: "rain".into(),
        color: [0.86, 0.92, 1.0, 0.75],
        width_m: 0.02,
        streak_s: 0.05,
        velocity: fall,
        wander_m: 0.0,
        wander_hz: 0.0,
        density: 0.55,
        range_m: 44.0,
        // (a drop an arm's length off is a pale bar across the view)
        near_m: 2.5,
        min_width_px: 0.0,
        glow: 0.7,
        lands: true,
        splash: Some(Splash {
            color: [0.9, 0.95, 1.0, 0.85],
            size_m: 0.22,
            time_s: 0.2,
            water_size_m: 0.55,
            water_time_s: 0.7,
        }),
    };
    // ... and what it is from a distance: long strokes, far fewer, each
    // standing for the drops of a gust. They land too, on the roof of
    // the forest.
    let rain_far = ParticleKind {
        name: "rain, from afar".into(),
        color: [0.80, 0.86, 0.96, 0.5],
        width_m: 0.075,
        streak_s: 0.22,
        velocity: fall,
        wander_m: 0.0,
        wander_hz: 0.0,
        // (what these cost is the pixels they cover: 50,000 strokes of
        // thirty pixels each)
        density: 0.0065,
        range_m: 1800.0,
        near_m: 110.0,
        // (a stroke stands for a gust: it is drawn a pixel wide however
        // far off, or from the far side of the valley there is no rain)
        min_width_px: 1.0,
        glow: 0.6,
        lands: true,
        splash: None,
    };
    // ---- Simulated particles (the numbers are indices into the list) ----
    const LEAVES: usize = 0;
    const LEAF_RING: usize = 1;
    const WHITECAPS: usize = 2;
    const SWASH: usize = 3;
    const MOTES: usize = 4;
    const SPARKS: usize = 5;
    const SPARK_BITS: usize = 6;
    // (and of the dust a spade throws up: what a lump of debris knocks up)
    const DUST: usize = 7;
    // Leaves the storm tears from the trees. Each begins on a tree (found
    // by a ray down from above the forest) where a gust is passing, is
    // carried off by the wind - a dash, at the speed it goes - comes down
    // through the boughs, and lies where it lands: on the ground a
    // moment, on the lake afloat, with a ring where it came down.
    let leaves = ParticleEffect {
        name: "storm leaves".into(),
        shape: EmitShape::Box([30.0, 3.0, 30.0]),
        snap: Snap::Foliage,
        snap_reach_m: 70.0,
        rate: 11000.0,
        gusts: 0.4,
        clear_s: 0.4,
        rest_s: 3.0,
        through_foliage: true,
        streak_s: 0.03,
        life_s: [6.0, 10.0],
        spread: 0.5,
        speed: [0.6, 2.4],
        gravity: 1.7,
        drag: 1.2,
        wind: 0.9,
        turbulence: 9.0,
        collide: Collide::Stick,
        floats: true,
        size_m: [0.1, 0.1],
        color: [[0.70, 0.80, 0.46, 1.0], [0.72, 0.72, 0.40, 1.0], [0.68, 0.60, 0.34, 0.0]],
        color_mid_at: 0.8,
        flutter_hz: 2.5,
        range_m: 260.0,
        collide_m: 120.0,
        on_hit: Some((LEAF_RING, 1)),
        ..Default::default()
    };
    // (the ring one leaves where it comes down on water - and only there)
    let leaf_ring = ParticleEffect {
        name: "ring on water".into(),
        snap: Snap::Water,
        life_s: [0.7, 1.0],
        size_m: [0.25, 0.7],
        color: [[0.9, 0.95, 1.0, 0.8]; 3],
        flat: true,
        ring: true,
        glow: 0.4,
        ..Default::default()
    };
    // The lake under the storm, whitening where the gusts cross it:
    // flecks of foam that begin on water (and not at all where there is
    // none below) under a gust, lie on it, and drift with the wind. The
    // same gusts that show on the trees are seen coming over the water.
    let whitecaps = ParticleEffect {
        name: "whitecaps".into(),
        shape: EmitShape::Box([48.0, 1.0, 48.0]),
        snap: Snap::Water,
        snap_reach_m: 70.0,
        rate: 110000.0,
        gusts: 0.6,
        life_s: [0.8, 1.8],
        wind: 0.6,
        floats: true,
        size_m: [0.25, 0.25],
        lace: 0.4,
        color: [[0.95, 0.97, 1.0, 0.0], [0.95, 0.97, 1.0, 0.85], [0.95, 0.97, 1.0, 0.0]],
        color_mid_at: 0.2,
        flat: true,
        glow: 0.2,
        range_m: 320.0,
        ..Default::default()
    };
    // Foam where the lake's waves run up its shores. Flecks begin on
    // water less than 0.6 m deep - found by a ray down through the water
    // to its bed - and each shows as a wave's front passes over the depth
    // it lies at: lines of foam that run in to the shore.
    let swash = ParticleEffect {
        name: "shore foam".into(),
        shape: EmitShape::Box([45.0, 1.0, 45.0]),
        snap: Snap::Shallows(0.6),
        snap_reach_m: 70.0,
        rate: 60000.0,
        life_s: [5.0, 9.0],
        size_m: [0.1875, 0.1875],
        lace: 0.55,
        color: [[0.96, 0.98, 1.0, 0.0], [0.96, 0.98, 1.0, 0.85], [0.96, 0.98, 1.0, 0.0]],
        color_mid_at: 0.15,
        swash: [0.5, 0.28],
        flat: true,
        glow: 0.15,
        range_m: 500.0,
        ..Default::default()
    };
    // Motes in the calm meadow. They drift and wander, are gone where
    // they touch anything, and show only where the sun reaches them
    // (asked of a ray): bright in the open, nothing in a tree's shade.
    let motes = ParticleEffect {
        name: "motes".into(),
        shape: EmitShape::Sphere(10.0),
        rate: 260.0,
        burst: 1800,
        life_s: [6.0, 12.0],
        spread: 1.0,
        speed: [0.05, 0.3],
        gravity: -0.03,
        drag: 0.8,
        wind: 0.25,
        turbulence: 1.3,
        size_m: [0.03, 0.03],
        color: [[1.0, 0.96, 0.7, 0.0], [1.0, 0.96, 0.7, 0.95], [1.0, 0.92, 0.6, 0.0]],
        color_mid_at: 0.3,
        glow: 0.9,
        lit: 0.0,
        needs_sun: 0.92,
        // (seen against the wood and the hillside, not against the sky)
        backdrop_m: 300.0,
        collide: Collide::Die,
        range_m: 110.0,
        collide_m: 45.0,
        near_m: 1.2,
        ..Default::default()
    };
    // Sparks: a burst that falls, bounces off whatever it meets and
    // throws off smaller ones where it does (the viewer's B key throws
    // one ahead of the camera).
    let sparks = ParticleEffect {
        name: "sparks".into(),
        shape: EmitShape::Sphere(0.15),
        burst: 400,
        // (diagnostic: LV_SPARKS has them thrown every two seconds by the
        // motes' meadow, with no key pressed)
        burst_every_s: if std::env::var_os("LV_SPARKS").is_some() { 2.0 } else { 0.0 },
        life_s: [0.9, 2.6],
        spread: 0.8,
        speed: [3.0, 9.0],
        gravity: 9.8,
        drag: 0.4,
        wind: 0.1,
        collide: Collide::Bounce(0.5),
        size_m: [0.04, 0.025],
        color: [[1.0, 0.95, 0.7, 1.0], [1.0, 0.6, 0.15, 1.0], [0.8, 0.15, 0.03, 0.0]],
        color_mid_at: 0.4,
        streak_s: 0.03,
        glow: 1.0,
        lit: 0.0,
        range_m: 200.0,
        collide_m: 150.0,
        on_hit: Some((SPARK_BITS, 2)),
        ..Default::default()
    };
    let spark_bits = ParticleEffect {
        name: "spark bits".into(),
        life_s: [0.25, 0.6],
        spread: 0.7,
        speed: [0.8, 2.5],
        gravity: 9.8,
        drag: 0.5,
        collide: Collide::Die,
        size_m: [0.022, 0.012],
        color: [[1.0, 0.8, 0.4, 1.0], [1.0, 0.5, 0.1, 1.0], [0.7, 0.1, 0.02, 0.0]],
        streak_s: 0.03,
        glow: 1.0,
        lit: 0.0,
        ..Default::default()
    };
    // What a spade throws up, and what a blast does: dust that hangs a
    // moment in the wind and is gone, smoke that rises and thins as it
    // goes. (Neither has an emitter: whoever digs or blasts throws them
    // where it does - the viewer's F and R.)
    let dust = ParticleEffect {
        name: "dust".into(),
        shape: EmitShape::Sphere(0.45),
        burst: 260,
        life_s: [0.7, 2.2],
        direction: [0.0, 1.0, 0.0],
        spread: 0.75,
        speed: [0.4, 2.6],
        gravity: 1.6,
        drag: 2.2,
        wind: 0.7,
        turbulence: 1.5,
        collide: Collide::Die,
        through_foliage: true,
        size_m: [0.06, 0.13],
        color: [[0.52, 0.45, 0.33, 0.85], [0.56, 0.50, 0.40, 0.5], [0.6, 0.55, 0.47, 0.0]],
        color_mid_at: 0.35,
        lit: 1.0,
        range_m: 250.0,
        collide_m: 60.0,
        clear_s: 0.25,
        near_m: 0.6,
        ..Default::default()
    };
    let smoke = ParticleEffect {
        name: "smoke".into(),
        shape: EmitShape::Sphere(0.9),
        burst: 700,
        life_s: [1.8, 5.5],
        direction: [0.0, 1.0, 0.0],
        spread: 0.9,
        speed: [0.6, 4.5],
        gravity: -1.1,
        drag: 1.3,
        wind: 1.0,
        turbulence: 2.2,
        collide: Collide::None,
        size_m: [0.12, 0.42],
        color: [[0.10, 0.10, 0.10, 0.9], [0.28, 0.27, 0.26, 0.6], [0.5, 0.5, 0.5, 0.0]],
        color_mid_at: 0.3,
        lit: 0.85,
        range_m: 400.0,
        near_m: 1.0,
        ..Default::default()
    };
    // Rubble: what a dig or a blast breaks that is too small to be a
    // body of its own - most of it. Voxel-sized bits that fly, fall,
    // bounce and lie a moment, in the colour of what was broken (whoever
    // breaks it takes the effect named "rubble ..." nearest in colour).
    let rubble = |name: &str, c: [f32; 3]| ParticleEffect {
        name: format!("rubble {name}"),
        shape: EmitShape::Sphere(0.6),
        burst: 420,
        life_s: [1.6, 4.5],
        direction: [0.0, 1.0, 0.0],
        spread: 0.8,
        speed: [1.5, 8.0],
        gravity: 9.8,
        drag: 0.2,
        collide: Collide::Bounce(0.3),
        rest_s: 1.5,
        size_m: [0.07, 0.07],
        color: [[c[0], c[1], c[2], 1.0], [c[0], c[1], c[2], 1.0], [c[0], c[1], c[2], 0.0]],
        color_mid_at: 0.85,
        lit: 1.0,
        range_m: 300.0,
        collide_m: 100.0,
        clear_s: 0.12,
        ..Default::default()
    };
    let rubbles = [
        rubble("earth", [0.36, 0.27, 0.18]),
        rubble("rock", [0.50, 0.50, 0.50]),
        rubble("sand", [0.76, 0.70, 0.55]),
        rubble("wood", [0.32, 0.22, 0.14]),
        rubble("turf", [0.36, 0.44, 0.20]),
        rubble("snow", [0.93, 0.95, 0.97]),
    ];
    // What a great blast throws: lumps the size of four voxels, to be
    // seen from as far off as the blast is (bits of one voxel are not),
    // and its cloud - smoke in puffs a metre and more across that rolls
    // up and hangs, dust that spreads low and wide. Sized for a crater
    // eight metres across; whoever blasts scales them to the blast.
    let debris = |name: &str, c: [f32; 3]| ParticleEffect {
        name: format!("debris {name}"),
        shape: EmitShape::Sphere(4.0),
        burst: 170,
        life_s: [2.5, 7.0],
        direction: [0.0, 1.0, 0.0],
        spread: 0.7,
        speed: [5.0, 21.0],
        gravity: 9.8,
        drag: 0.05,
        collide: Collide::Bounce(0.25),
        rest_s: 2.5,
        size_m: [0.25, 0.25],
        color: [[c[0], c[1], c[2], 1.0], [c[0], c[1], c[2], 1.0], [c[0], c[1], c[2], 0.0]],
        color_mid_at: 0.9,
        lit: 1.0,
        range_m: 3000.0,
        collide_m: 500.0,
        clear_s: 0.35,
        // (where a lump comes down it knocks up dust)
        on_hit: Some((DUST, 1)),
        ..Default::default()
    };
    let debrises = [
        debris("earth", [0.36, 0.27, 0.18]),
        debris("rock", [0.50, 0.50, 0.50]),
        debris("sand", [0.76, 0.70, 0.55]),
        debris("snow", [0.93, 0.95, 0.97]),
    ];
    // (a flash, gone in a quarter of a second; a ball of fire that
    // swells, rises and goes dark; smoke that goes up in a column and
    // drifts off; dust that boils up off the whole of the crater)
    let blast_flash = ParticleEffect {
        name: "blast flash".into(),
        shape: EmitShape::Sphere(1.2),
        burst: 70,
        life_s: [0.12, 0.3],
        direction: [0.0, 1.0, 0.0],
        spread: 1.0,
        speed: [10.0, 30.0],
        drag: 5.0,
        collide: Collide::None,
        size_m: [1.6, 0.6],
        color: [[1.0, 0.97, 0.8, 1.0], [1.0, 0.8, 0.35, 0.9], [1.0, 0.45, 0.1, 0.0]],
        color_mid_at: 0.4,
        glow: 1.0,
        lit: 0.0,
        range_m: 4000.0,
        near_m: 2.0,
        ..Default::default()
    };
    let blast_fire = ParticleEffect {
        name: "blast fire".into(),
        shape: EmitShape::Sphere(2.2),
        burst: 300,
        life_s: [0.5, 1.5],
        direction: [0.0, 1.0, 0.0],
        spread: 0.8,
        speed: [4.0, 17.0],
        gravity: -3.5,
        drag: 2.2,
        turbulence: 3.0,
        collide: Collide::None,
        size_m: [0.7, 1.9],
        color: [[1.0, 0.78, 0.3, 1.0], [0.95, 0.33, 0.06, 0.9], [0.12, 0.11, 0.1, 0.0]],
        color_mid_at: 0.45,
        glow: 0.7,
        lit: 0.0,
        range_m: 4000.0,
        near_m: 2.5,
        ..Default::default()
    };
    let blast_smoke = ParticleEffect {
        name: "blast smoke".into(),
        shape: EmitShape::Sphere(2.6),
        burst: 420,
        life_s: [4.0, 11.0],
        direction: [0.0, 1.0, 0.0],
        spread: 0.5,
        speed: [3.0, 15.0],
        gravity: -2.0,
        drag: 0.8,
        wind: 1.0,
        turbulence: 3.0,
        collide: Collide::None,
        size_m: [0.8, 3.0],
        color: [[0.09, 0.085, 0.08, 0.95], [0.26, 0.25, 0.24, 0.7], [0.5, 0.5, 0.5, 0.0]],
        color_mid_at: 0.25,
        lit: 0.85,
        range_m: 4000.0,
        near_m: 3.0,
        ..Default::default()
    };
    let blast_dust = ParticleEffect {
        name: "blast dust".into(),
        shape: EmitShape::Disc(5.0),
        burst: 380,
        life_s: [2.0, 6.0],
        direction: [0.0, 1.0, 0.0],
        spread: 0.75,
        speed: [1.0, 7.0],
        gravity: 0.8,
        drag: 1.6,
        wind: 0.7,
        turbulence: 2.0,
        collide: Collide::None,
        size_m: [0.5, 1.4],
        color: [[0.50, 0.44, 0.33, 0.6], [0.56, 0.50, 0.40, 0.35], [0.6, 0.55, 0.47, 0.0]],
        color_mid_at: 0.35,
        lit: 1.0,
        range_m: 4000.0,
        near_m: 3.0,
        ..Default::default()
    };
    let meadow = [spawn[0] - 20.0, spawn[2] - 8.0];
    let meadow_y = source.height_m(meadow[0], meadow[1], 1.0).0;
    let mut emitters = vec![
        // Wherever the camera is under the storm: over its trees, its
        // water, and - around the whole lake - its shallows. (They go
        // with the camera: what is emitted is what can be seen.)
        Emitter {
            follow_m: 150.0,
            ride_m: 38.0,
            ..Emitter::at(LEAVES, [x, ground, z])
        },
        Emitter {
            follow_m: 170.0,
            ride_m: 6.0,
            ..Emitter::at(WHITECAPS, [x, ground, z])
        },
        Emitter {
            follow_m: 900.0,
            ride_m: 6.0,
            ..Emitter::at(SWASH, [x, ground, z])
        },
        // in the meadows about the spawn point, around whoever walks there
        Emitter {
            follow_m: 70.0,
            ride_m: 0.5,
            ..Emitter::at(MOTES, [meadow[0], meadow_y, meadow[1]])
        },
    ];
    if let Ok(only) = std::env::var("LV_ONLY") {
        let names = ["storm leaves", "ring on water", "whitecaps", "shore foam", "motes", "sparks", "spark bits"];
        emitters.retain(|e| names[e.effect] == only);
    }
    if std::env::var_os("LV_SPARKS").is_some() {
        emitters.push(Emitter::at(SPARKS, [meadow[0] - 5.0, meadow_y + 2.5, meadow[1] - 4.0]));
    }
    let base = ground + 150.0;
    let zone = |kind| ParticleZone {
        kind,
        center: [x, z],
        radius_m: RAIN_RADIUS_M,
        // (from under the ground wherever it dips, to the cloud)
        bottom_m: ground - 110.0,
        top_m: base,
    };
    Effects {
        particle_kinds: vec![rain, rain_far],
        // (diagnostic: LV_NO_RAIN leaves the rain out, to see what else is in the air)
        particle_zones: if std::env::var_os("LV_NO_RAIN").is_some() { Vec::new() } else { vec![zone(0), zone(1)] },
        // the cloud it falls from: wider than the rain
        clouds: vec![Cloud {
            base: [x, base, z],
            radius_m: 170.0,
            height_m: 95.0,
            color: [0.86, 0.87, 0.90],
            cell_m: 5.0,
            sun_through: 0.22,
            veil_per_m: 0.004,
            seed: 7,
        }],
        // a breeze up the valley: the grass leans with its gusts
        // (diagnostic: LV_NO_WIND leaves the wind out, and with it all sway)
        wind: std::env::var_os("LV_NO_WIND").is_none().then_some(Wind {
            direction: [0.8, 0.6],
            strength: 1.25,
            gust_m: 9.0,
            speed_m_s: 3.2,
            // (20 m until every blade leaned, and not only those that
            // stand two voxels high: a slide of a voxel is four pixels
            // at 20 m, and working it out that far cost 0.1 ms at head
            // height in a meadow)
            reach_m: 14.0,
        }),
        // ... and under the storm it blows
        wind_zones: vec![WindZone {
            center: [x, z],
            radius_m: 190.0,
            extra: 1.6,
        }],
        // (diagnostic: LV_ONLY=name keeps one effect's emitters only)
        particle_effects: [leaves, leaf_ring, whitecaps, swash, motes, sparks, spark_bits, dust, smoke]
            .into_iter()
            .chain(rubbles)
            .chain(debrises)
            .chain([blast_flash, blast_fire, blast_smoke, blast_dust])
            .collect(),
        emitters,
    }
}

/// A place worth showing, and what to say of it: the scene's guided tour
/// (the viewer's `--tour`), each stop a camera that shows what its
/// caption names.
#[derive(Clone, Debug)]
pub struct TourStop {
    pub caption: &'static str,
    /// Where the camera stands (world metres) and how it looks (degrees).
    pub pos: [f64; 3],
    pub yaw_deg: f32,
    pub pitch_deg: f32,
    /// How long it stays (seconds), and how it moves meanwhile: forward
    /// (metres a second, keeping its height over the ground if `on_foot`)
    /// and turning (degrees a second).
    pub stay_s: f32,
    pub walk_m_s: f32,
    pub turn_deg_s: f32,
    pub on_foot: bool,
}

/// The alpine scene's tour, from its spawn point.
pub fn alpine_tour(source: &AlpineSource, spawn: [f64; 3]) -> Vec<TourStop> {
    let ground = |x: f64, z: f64| source.height_m(x, z, 0.5).0.max(source.water_level());
    let (sx, sz) = (spawn[0] + RAIN_FROM_SPAWN_M[0], spawn[2] + RAIN_FROM_SPAWN_M[1]);
    let stand = |x: f64, z: f64, over: f64| [x, ground(x, z) + over, z];
    // A calm shore, away from the storm: from open water in the lake's
    // middle, away from the storm, to where the land begins.
    let water = source.water_level();
    let from = [sx + 132.0, sz - 208.0];
    let away = {
        let l = (132.0f64 * 132.0 + 208.0 * 208.0).sqrt();
        [132.0 / l, -208.0 / l]
    };
    let mut shore = from;
    for m in 0..700 {
        shore = [from[0] + away[0] * m as f64, from[1] + away[1] * m as f64];
        if source.height_m(shore[0], shore[1], 0.5).0 > water + 0.05 {
            break;
        }
    }
    // (looking back over the water, along the shore)
    let along = [-away[0] * 0.5 + away[1] * 0.87, -away[1] * 0.5 - away[0] * 0.87];
    let shore_yaw = along[1].atan2(along[0]).to_degrees() as f32;
    let stop = |caption, pos, yaw_deg, pitch_deg, stay_s, walk_m_s, turn_deg_s, on_foot| TourStop {
        caption,
        pos,
        yaw_deg,
        pitch_deg,
        stay_s,
        walk_m_s,
        turn_deg_s,
        on_foot,
    };
    vec![
        stop(
            "the valley from where it starts: a storm stands over the lake's near shore",
            spawn,
            188.0,
            -7.0,
            6.0,
            0.0,
            3.0,
            false,
        ),
        stop(
            "the cloud is mist in big voxels: lit through, with its shadow and its image in the lake",
            [sx + 132.0, source.water_level() + 4.0, sz - 208.0],
            122.0,
            5.0,
            8.0,
            1.5,
            0.0,
            false,
        ),
        stop(
            "rain lands: each drop stops where it meets water, leaf or ground, and leaves a ring",
            stand(sx - 8.0, sz - 3.0, 1.7),
            222.0,
            -9.0,
            10.0,
            0.5,
            -1.5,
            true,
        ),
        stop(
            "wind in the storm: the grass leans hard with the gusts",
            stand(sx + 30.0, sz + 26.0, 0.8),
            205.0,
            -16.0,
            9.0,
            0.35,
            2.0,
            true,
        ),
        stop(
            "in the storm's wind: leaves torn from the trees in each gust and carried inland; turning to the lake, whitening under the same gusts",
            stand(sx + 30.0, sz + 26.0, 1.7),
            300.0,
            6.0,
            13.0,
            0.0,
            -6.0,
            true,
        ),
        stop(
            "away from the storm, a breeze: the same grass at head height",
            stand(spawn[0] - 14.0, spawn[2] - 6.0, 1.1),
            200.0,
            -20.0,
            9.0,
            0.4,
            2.0,
            true,
        ),
        stop(
            "motes: they show where the sun reaches them (a ray from each) and are gone where they touch a leaf - B throws sparks",
            stand(spawn[0] - 20.0, spawn[2] - 8.0, 1.5),
            215.0,
            -4.0,
            10.0,
            0.3,
            3.0,
            true,
        ),
        stop(
            "a calm shore: foam where the waves run up it, begun where rays find the water shallow",
            stand(shore[0] + away[0] * 2.5, shore[1] + away[1] * 2.5, 1.7),
            shore_yaw,
            -14.0,
            12.0,
            0.0,
            1.5,
            true,
        ),
    ]
}
