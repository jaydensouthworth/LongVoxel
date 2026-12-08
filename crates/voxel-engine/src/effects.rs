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
    /// ... and beyond this one, fading in over its second half. A kind
    /// that stands in for a finer one at a distance (rain as a few long
    /// strokes, where the drops themselves are too small to draw) begins
    /// where the finer one gives out.
    pub near_m: f32,
    /// Drawn at least this wide (pixels), at full strength: for a kind
    /// that stands for many. Zero: as thin as it is, and fainter where
    /// that is less than a pixel.
    pub min_width_px: f32,
    /// How much of its light is added to what is behind it instead of
    /// laid over it (0..1). Rain glints; it does not paint.
    pub glow: f32,
    /// It falls until it meets the world's voxels and is not drawn below
    /// where it does: rain stops at a canopy and the ground under it
    /// stays dry. (Where it meets them is found by rays down the lines
    /// its particles fall along: see `particles.rs`.)
    pub lands: bool,
    /// What it leaves where it lands (if it does).
    pub splash: Option<Splash>,
}

/// What a particle leaves where it lands: a ring that spreads over the
/// surface for a moment, drawn in squares the size of a voxel. On water
/// (anything transparent) it may be larger and last longer.
#[derive(Clone, Copy, Debug)]
pub struct Splash {
    pub color: [f32; 4],
    /// How far across it gets (metres), and how long it lasts (seconds).
    pub size_m: f32,
    pub time_s: f32,
    pub water_size_m: f32,
    pub water_time_s: f32,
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

/// The wind: what moves the voxels of materials that sway
/// (`Material::swaying`). Gusts are waves that travel with it.
#[derive(Clone, Copy, Debug)]
pub struct Wind {
    /// Where it blows to (x, z); any length.
    pub direction: [f32; 2],
    /// How far the height of a gust moves a swaying voxel, in voxels
    /// (they move by whole ones: at 1 a cell downwind, from 1.5 or so
    /// diagonally too).
    pub strength: f32,
    /// A gust's length along the wind (metres), and how fast it travels
    /// (metres a second).
    pub gust_m: f32,
    pub speed_m_s: f32,
    /// Sway is worked out for what is within this distance of the camera
    /// (metres). Beyond it a voxel is a few pixels and its moving one
    /// cell is not missed; within it, rays through swaying leaves start
    /// further back every frame, which is what sway costs.
    pub reach_m: f32,
}

/// Everything of the kind a scene has.
#[derive(Clone, Debug, Default)]
pub struct Effects {
    pub particle_kinds: Vec<ParticleKind>,
    pub particle_zones: Vec<ParticleZone>,
    pub clouds: Vec<Cloud>,
    pub wind: Option<Wind>,
}

/// Heaps to a cloud (CLOUD_PUFFS in weather.glsl).
const PUFFS: usize = 8;

impl Effects {
    /// The clouds as the shaders take them: each a few heaps (ellipsoids
    /// standing on or over its base) set out from its seed - one in the
    /// middle as high as the cloud, four around it filling out its
    /// radius, three smaller ones riding on top.
    pub fn cloud_params(&self) -> crate::types::CloudParams {
        let mut p = crate::types::CloudParams::default();
        for (i, c) in self.clouds.iter().take(MAX_CLOUDS).enumerate() {
            p.n[0] = (i + 1) as f32;
            p.a[i] = [c.base[0] as f32, c.base[1] as f32, c.base[2] as f32, c.radius_m];
            p.b[i] = [c.height_m, c.sun_through, c.veil_per_m, 0.0];
            p.c[i] = [c.color[0], c.color[1], c.color[2], c.cell_m];
            let (r, h) = (c.radius_m, c.height_m);
            let mut state = c.seed.wrapping_mul(747796405).wrapping_add(2891336453);
            let mut rnd = move || {
                state = state.wrapping_mul(1664525).wrapping_add(1013904223);
                (state >> 8) as f32 / (1u32 << 24) as f32
            };
            let mut puff = |k: usize, at: [f32; 3], rh: f32, rv: f32| {
                p.puff_a[i * PUFFS + k] = [at[0], at[1], at[2], rh];
                p.puff_b[i * PUFFS + k] = [rv, 0.0, 0.0, 0.0];
            };
            puff(0, [0.0, 0.18 * h, 0.0], 0.52 * r, 0.80 * h);
            let turn = rnd() * std::f32::consts::TAU;
            for k in 0..4 {
                let a = turn + (k as f32 + 0.5 * rnd()) * std::f32::consts::FRAC_PI_2;
                let rh = r * (0.36 + 0.10 * rnd());
                let out = (r - rh) * (0.92 + 0.08 * rnd());
                puff(1 + k, [a.cos() * out, 0.06 * h, a.sin() * out], rh, h * (0.38 + 0.26 * rnd()));
            }
            for k in 0..3 {
                let a = rnd() * std::f32::consts::TAU;
                let out = r * (0.18 + 0.30 * rnd());
                let y = h * (0.38 + 0.14 * rnd());
                let rh = r * (0.20 + 0.10 * rnd());
                puff(5 + k, [a.cos() * out, y, a.sin() * out], rh, (h - y) * (0.80 + 0.2 * rnd()));
            }
        }
        p
    }
}
