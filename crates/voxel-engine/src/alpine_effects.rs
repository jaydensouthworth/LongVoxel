//! The alpine test scene's effects: content, like its terrain and its
//! materials, not part of the engine. (Kept apart from `alpine.rs` so that
//! changing it does not make a new world.)

use crate::alpine::AlpineSource;
use crate::effects::{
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
    // Leaves the storm tears from the trees: each begins on a tree (found
    // by a ray down from above the forest), is carried off by the wind,
    // tumbling, and comes to rest on whatever it meets - ground, bough,
    // or the lake, where it floats on.
    let leaves = ParticleEffect {
        name: "storm leaves".into(),
        shape: EmitShape::Box([85.0, 5.0, 85.0]),
        snap: Snap::Foliage,
        snap_reach_m: 45.0,
        rate: 260.0,
        burst: 0,
        life_s: [6.0, 11.0],
        direction: [0.0, 1.0, 0.0],
        spread: 0.6,
        speed: [0.4, 1.8],
        gravity: 1.5,
        drag: 1.1,
        wind: 0.9,
        turbulence: 7.0,
        collide: Collide::Stick,
        floats: true,
        size_m: [0.07, 0.07],
        color: [[0.42, 0.50, 0.13, 1.0], [0.46, 0.36, 0.10, 0.0]],
        streak_s: 0.0,
        flat: false,
        glow: 0.0,
        lit: 1.0,
        range_m: 320.0,
        collide_m: 140.0,
    };
    // Flecks of foam the storm raises on the lake: they begin on water
    // (and not at all where there is none below), lie on it, and drift
    // with the wind.
    let foam = ParticleEffect {
        name: "lake foam".into(),
        shape: EmitShape::Box([75.0, 1.0, 75.0]),
        snap: Snap::Water,
        snap_reach_m: 14.0,
        rate: 900.0,
        burst: 0,
        life_s: [3.0, 7.0],
        direction: [0.0, 1.0, 0.0],
        spread: 0.0,
        speed: [0.0, 0.0],
        gravity: 0.0,
        drag: 0.0,
        wind: 0.8,
        turbulence: 0.0,
        collide: Collide::None,
        floats: true,
        size_m: [0.10, 0.26],
        color: [[0.92, 0.96, 1.0, 0.75], [0.92, 0.96, 1.0, 0.0]],
        streak_s: 0.0,
        flat: true,
        glow: 0.25,
        lit: 1.0,
        range_m: 340.0,
        collide_m: 0.0,
    };
    // Motes in the sun, in the calm meadow: they drift and wander, and
    // are gone where they touch anything.
    let motes = ParticleEffect {
        name: "motes".into(),
        shape: EmitShape::Sphere(16.0),
        snap: Snap::None,
        snap_reach_m: 0.0,
        rate: 110.0,
        burst: 600,
        life_s: [6.0, 12.0],
        direction: [0.0, 1.0, 0.0],
        spread: 1.0,
        speed: [0.05, 0.3],
        gravity: -0.03,
        drag: 0.8,
        wind: 0.25,
        turbulence: 1.3,
        collide: Collide::Die,
        floats: false,
        size_m: [0.028, 0.028],
        color: [[1.0, 0.95, 0.62, 0.9], [1.0, 0.9, 0.5, 0.0]],
        streak_s: 0.0,
        flat: false,
        glow: 0.85,
        lit: 0.15,
        range_m: 110.0,
        collide_m: 45.0,
    };
    // Sparks: a burst that falls and bounces off whatever it meets (the
    // viewer's B key throws one ahead of the camera).
    let sparks = ParticleEffect {
        name: "sparks".into(),
        shape: EmitShape::Sphere(0.15),
        snap: Snap::None,
        snap_reach_m: 0.0,
        rate: 0.0,
        burst: 500,
        life_s: [0.8, 2.4],
        direction: [0.0, 1.0, 0.0],
        spread: 0.85,
        speed: [2.5, 9.0],
        gravity: 9.8,
        drag: 0.5,
        wind: 0.1,
        turbulence: 0.0,
        collide: Collide::Bounce(0.5),
        floats: false,
        size_m: [0.035, 0.02],
        color: [[1.0, 0.82, 0.35, 1.0], [0.9, 0.2, 0.05, 0.0]],
        streak_s: 0.035,
        flat: false,
        glow: 1.0,
        lit: 0.0,
        range_m: 200.0,
        collide_m: 120.0,
    };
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
        wind: Some(Wind {
            direction: [0.8, 0.6],
            strength: 1.25,
            gust_m: 9.0,
            speed_m_s: 3.2,
            reach_m: 20.0,
        }),
        // ... and under the storm it blows
        wind_zones: vec![WindZone {
            center: [x, z],
            radius_m: 190.0,
            extra: 1.6,
        }],
        particle_effects: vec![leaves, foam, motes, sparks],
        emitters: vec![
            // over the storm's trees, and its water
            Emitter {
                effect: 0,
                pos: [x, ground + 30.0, z],
                scale: 1.0,
            },
            Emitter {
                effect: 1,
                pos: [x - 45.0, source.water_level() + 6.0, z - 45.0],
                scale: 1.0,
            },
            // in the meadow by the spawn point
            Emitter {
                effect: 2,
                pos: [spawn[0] - 20.0, source.height_m(spawn[0] - 20.0, spawn[2] - 8.0, 1.0).0 + 1.6, spawn[2] - 8.0],
                scale: 1.0,
            },
        ],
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
            "leaves the storm tears from the trees: each lands where a ray says it does; foam drifts on the lake",
            stand(sx + 18.0, sz - 24.0, 2.2),
            240.0,
            2.0,
            10.0,
            0.4,
            -2.0,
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
            "motes in the sun: simulated particles, wandering, gone where they touch a leaf (B throws sparks)",
            stand(spawn[0] - 20.0, spawn[2] - 8.0, 1.5),
            215.0,
            -4.0,
            10.0,
            0.3,
            3.0,
            true,
        ),
    ]
}
