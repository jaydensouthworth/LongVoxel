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

/// Everything of the kind a scene has.
#[derive(Clone, Debug, Default)]
pub struct Effects {
    pub particle_kinds: Vec<ParticleKind>,
    pub particle_zones: Vec<ParticleZone>,
}
