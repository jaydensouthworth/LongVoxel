//! Effects a game defines as data and the engine draws: kinds of particle
//! and the regions of the world where they occur.
//!
//! Nothing here is simulated or stored per particle. Where a particle is
//! follows from its number and the time, in a box that goes with the
//! camera: what is drawn, and what it costs, is what the camera could see
//! of the zones within reach, however much of the world they cover.

/// A kind of particle.
#[derive(Clone, Debug)]
pub struct ParticleKind {
    pub name: String,
    /// Colour as displayed, and opacity.
    pub color: [f32; 4],
    /// Width (metres).
    pub width_m: f32,
    /// A particle is drawn as the path it covers in this time: a streak.
    /// Zero draws a square of `width_m`.
    pub streak_s: f32,
    /// Metres a second. (Particles travel at 5/6, 6/6 or 7/6 of it.)
    pub velocity: [f32; 3],
    /// How far a particle wanders sideways as it goes (metres), and how
    /// often it does so (a second).
    pub wander_m: f32,
    pub wander_hz: f32,
    /// Particles to the cubic metre.
    pub density: f32,
    /// Drawn within this distance of the camera (metres), fading out
    /// towards it.
    pub range_m: f32,
}

/// Where a kind of particle occurs: an upright cylinder.
#[derive(Clone, Debug)]
pub struct ParticleZone {
    /// Index into [`Effects::particle_kinds`].
    pub kind: usize,
    /// The axis (world metres: x, z) and the radius around it.
    pub center: [f64; 2],
    pub radius_m: f32,
    /// From this height to that (world metres).
    pub bottom_m: f64,
    pub top_m: f64,
}

/// A cloud: a flat-bottomed heap of big voxels standing in the sky. It
/// shades what is under it, and with a `veil` the air beneath it is
/// greyed, as rain is from afar. (Not in the tree: worked out along the
/// rays that come near it.)
#[derive(Clone, Debug)]
pub struct Cloud {
    /// The middle of its base (world metres).
    pub base: [f64; 3],
    pub radius_m: f32,
    pub height_m: f32,
    /// Colour of its matter (it is lit as anything else is).
    pub color: [f32; 3],
    /// Size of its voxels (metres).
    pub cell_m: f32,
    /// Share of the sun's light it lets through to what is beneath.
    pub sun_through: f32,
    /// How much of what is seen through a metre of the air beneath it is
    /// lost to grey (0: none).
    pub veil_per_m: f32,
    pub seed: u32,
}

/// The most clouds a scene can have.
pub const MAX_CLOUDS: usize = 2;

/// Everything of the kind a scene has.
#[derive(Clone, Debug, Default)]
pub struct Effects {
    pub particle_kinds: Vec<ParticleKind>,
    pub particle_zones: Vec<ParticleZone>,
    pub clouds: Vec<Cloud>,
}

impl Effects {
    /// The clouds as the shaders take them.
    pub fn cloud_params(&self) -> crate::types::CloudParams {
        let mut p = crate::types::CloudParams::default();
        for (i, c) in self.clouds.iter().take(MAX_CLOUDS).enumerate() {
            p.n[0] = (i + 1) as f32;
            p.a[i] = [c.base[0] as f32, c.base[1] as f32, c.base[2] as f32, c.radius_m];
            p.b[i] = [c.height_m, c.sun_through, c.veil_per_m, c.seed as f32];
            p.c[i] = [c.color[0], c.color[1], c.color[2], c.cell_m];
        }
        p
    }
}
