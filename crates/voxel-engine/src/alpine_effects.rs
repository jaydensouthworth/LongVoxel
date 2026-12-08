//! The alpine test scene's effects: content, like its terrain and its
//! materials, not part of the engine. (Kept apart from `alpine.rs` so that
//! changing it does not make a new world.)

use crate::alpine::AlpineSource;
use crate::effects::{Cloud, Effects, ParticleKind, ParticleZone, Wind};

/// Where the scene's rain falls, from its spawn point: ahead and a little
/// to the right of where the camera starts out looking.
pub const RAIN_FROM_SPAWN_M: [f64; 2] = [-290.0, 40.0];
pub const RAIN_RADIUS_M: f32 = 95.0;

/// What the scene has besides voxels. `spawn`: its spawn point (metres).
pub fn alpine_effects(source: &AlpineSource, spawn: [f64; 3]) -> Effects {
    let (x, z) = (spawn[0] + RAIN_FROM_SPAWN_M[0], spawn[2] + RAIN_FROM_SPAWN_M[1]);
    let ground = source.height_m(x, z, 1.0).0;
    let fall = [1.6, -10.0, 0.6];
    // the drops, to whoever stands in it
    let rain = ParticleKind {
        name: "rain".into(),
        color: [0.74, 0.80, 0.90, 0.55],
        width_m: 0.022,
        streak_s: 0.045,
        velocity: fall,
        wander_m: 0.0,
        wander_hz: 0.0,
        density: 0.5,
        range_m: 44.0,
        near_m: 1.0,
    };
    // ... and what it is from a distance: long strokes, far fewer, each
    // standing for the drops of a gust
    let rain_far = ParticleKind {
        name: "rain, from afar".into(),
        color: [0.70, 0.76, 0.86, 0.62],
        width_m: 0.075,
        streak_s: 0.36,
        velocity: fall,
        wander_m: 0.0,
        wander_hz: 0.0,
        // (what these cost is the pixels they cover: 50,000 strokes of
        // thirty pixels each)
        density: 0.0055,
        range_m: 1400.0,
        near_m: 50.0,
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
            color: [0.84, 0.85, 0.88],
            cell_m: 5.0,
            sun_through: 0.10,
            veil_per_m: 0.004,
            seed: 7,
        }],
        // a breeze up the valley: the grass leans with its gusts
        wind: Some(Wind {
            direction: [0.8, 0.6],
            strength: 1.25,
            gust_m: 9.0,
            speed_m_s: 3.2,
            reach_m: 24.0,
        }),
    }
}
