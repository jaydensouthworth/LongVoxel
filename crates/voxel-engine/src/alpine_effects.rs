//! The alpine test scene's effects: content, like its terrain and its
//! materials, not part of the engine. (Kept apart from `alpine.rs` so that
//! changing it does not make a new world.)

use crate::alpine::AlpineSource;
use crate::effects::{Cloud, Effects, ParticleKind, ParticleZone};

/// Where the scene's rain falls, from its spawn point: ahead and a little
/// to the right of where the camera starts out looking.
pub const RAIN_FROM_SPAWN_M: [f64; 2] = [-325.0, 40.0];
pub const RAIN_RADIUS_M: f32 = 45.0;

/// What the scene has besides voxels. `spawn`: its spawn point (metres).
pub fn alpine_effects(source: &AlpineSource, spawn: [f64; 3]) -> Effects {
    let (x, z) = (spawn[0] + RAIN_FROM_SPAWN_M[0], spawn[2] + RAIN_FROM_SPAWN_M[1]);
    let ground = source.height_m(x, z, 1.0).0;
    let rain = ParticleKind {
        name: "rain".into(),
        color: [0.74, 0.80, 0.90, 0.55],
        width_m: 0.022,
        streak_s: 0.045,
        velocity: [1.6, -10.0, 0.6],
        wander_m: 0.0,
        wander_hz: 0.0,
        density: 0.5,
        range_m: 36.0,
    };
    Effects {
        particle_kinds: vec![rain],
        particle_zones: vec![ParticleZone {
            kind: 0,
            center: [x, z],
            radius_m: RAIN_RADIUS_M,
            // (from under the ground wherever it dips, to the cloud)
            bottom_m: ground - 80.0,
            top_m: ground + 120.0,
        }],
        // the cloud it falls from: dark, low, and wider than the rain
        clouds: vec![Cloud {
            base: [x, ground + 120.0, z],
            radius_m: 75.0,
            height_m: 55.0,
            // (grey matter: bright where the sun is on it, and its
            // underside as dark as the little light that comes up to it)
            color: [0.62, 0.64, 0.68],
            cell_m: 5.0,
            sun_through: 0.12,
            veil_per_m: 0.012,
            seed: 7,
        }],
    }
}
