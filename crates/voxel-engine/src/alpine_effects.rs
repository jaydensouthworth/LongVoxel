//! The alpine test scene's effects: content, like its terrain and its
//! materials, not part of the engine. (Kept apart from `alpine.rs` so that
//! changing it does not make a new world.)

use crate::alpine::AlpineSource;
use crate::effects::{Cloud, Effects, ParticleKind, ParticleZone, Splash, Wind, WindZone};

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
        particle_zones: vec![zone(0), zone(1)],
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
            "away from the storm, a breeze: the same grass at head height",
            stand(spawn[0] - 14.0, spawn[2] - 6.0, 1.1),
            200.0,
            -20.0,
            9.0,
            0.4,
            2.0,
            true,
        ),
    ]
}
