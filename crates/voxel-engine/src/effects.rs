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
#[derive(Clone, Debug, PartialEq)]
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
    /// How hard it blows. What sways slides downwind as a gust passes,
    /// by any fraction of a voxel: about half a voxel at the height of a
    /// gust of strength 1, three quarters at 2, and never more than
    /// nine tenths - a voxel keeps a foot on the one under it.
    pub strength: f32,
    /// A gust's length along the wind (metres), and how fast it travels
    /// (metres a second).
    pub gust_m: f32,
    pub speed_m_s: f32,
    /// Sway is worked out for what is within this distance of the camera
    /// (metres), dying away over the last quarter of it. Beyond it a
    /// voxel is a few pixels and its sliding part of one is not missed;
    /// within it, the rays of the tiles that show such voxels are walked
    /// a second time, for the ones that move: what sway costs.
    ///
    /// (That cost is by the tile, so it matters how much of the screen
    /// near the camera shows something that sways. Grass does at head
    /// height and not from the air. With tree foliage
    /// marked as swaying too, every near tile in a forest did: 0.1 ms
    /// more walking through it, 0.3-0.4 ms standing in a meadow or under
    /// the storm, 0.75 ms strafing between trunks (2.95 -> 3.69 ms) -
    /// for boughs within these twenty metres sliding part of a voxel,
    /// which three stills a third of a second apart barely show. Its
    /// foliage keeps the gust bands and stands still. 2026-12-08.)
    pub reach_m: f32,
}

/// Where an emitter's particles begin, around its position.
#[derive(Clone, Copy, Debug)]
pub enum EmitShape {
    Point,
    /// Anywhere within a ball of this radius (metres).
    Sphere(f32),
    /// Anywhere within a box of these half-sizes (metres).
    Box([f32; 3]),
    /// Anywhere on a level disc of this radius (metres).
    Disc(f32),
}

/// What a simulated particle does when its way meets the world's voxels
/// (found by a ray along each step of its flight).
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Collide {
    /// Nothing: it goes through.
    None,
    /// It is gone.
    Die,
    /// It stays where it struck for the rest of its life.
    Stick,
    /// It comes off again, with this share of its speed (and lies still
    /// once it has none left; water swallows it).
    Bounce(f32),
}

/// Whether a particle begins where it is emitted, or on something found
/// from there by a ray straight down.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Snap {
    None,
    /// On whatever is below.
    Any,
    /// On foliage, if that is what is below: leaves begin on trees.
    Foliage,
    /// On water (anything transparent), if that is what is below.
    Water,
    /// On water no deeper than this (metres): where waves break.
    Shallows(f32),
}

/// A kind of simulated particle and how it is emitted: an effect. Unlike
/// a `ParticleKind`, whose particles are a formula of place and time,
/// these are kept - where each is, how fast it goes, how old it is - and
/// moved every frame by what acts on them. All of it on the GPU; none of
/// it when no emitter is within its range of the camera.
#[derive(Clone, Debug)]
pub struct ParticleEffect {
    pub name: String,
    pub shape: EmitShape,
    pub snap: Snap,
    /// How far down a snapping particle looks for its surface (metres).
    pub snap_reach_m: f32,
    /// Particles a second (an emitter may scale it).
    pub rate: f32,
    /// Particles at once, when an emitter of it begins - and again every
    /// `burst_every_s` seconds, if that is not zero.
    pub burst: u32,
    pub burst_every_s: f32,
    /// How long one lives (seconds): between these.
    pub life_s: [f32; 2],
    /// How it sets out: along `direction`, or - by `spread`, 0 to 1 -
    /// any way at all; at a speed between these (metres a second).
    pub direction: [f32; 3],
    pub spread: f32,
    pub speed: [f32; 2],
    /// What acts on it: gravity (metres a second squared, downward;
    /// negative rises), drag (a second: how fast it loses its speed), how
    /// much of the scene's wind it takes on (0 to 1), and a wandering
    /// (metres a second squared).
    pub gravity: f32,
    pub drag: f32,
    pub wind: f32,
    pub turbulence: f32,
    pub collide: Collide,
    /// It meets ground, trunks and water, and goes through foliage: a
    /// leaf comes down through the boughs.
    pub through_foliage: bool,
    /// A particle that has stuck to water drifts on with the wind, flat
    /// on the surface.
    pub floats: bool,
    /// Size (metres) when it begins and when it ends; colour (as
    /// displayed, with opacity) when it begins, at `color_mid_at` of its
    /// life (0..1), and when it ends.
    pub size_m: [f32; 2],
    pub color: [[f32; 4]; 3],
    pub color_mid_at: f32,
    /// Drawn as the path it covers in this time (0: a square).
    pub streak_s: f32,
    /// Lying flat (a square on the ground or the water) instead of
    /// facing the camera; and, lying flat, drawn as a ring that spreads
    /// as it ages, in squares the size of a voxel.
    pub flat: bool,
    pub ring: bool,
    /// How much of its light is added to what is behind it (0..1), and
    /// how much of its colour is the scene's light on it (1) or its own
    /// (0: it shines).
    pub glow: f32,
    pub lit: f32,
    /// Emitters of it work within this distance of the camera (metres),
    /// and its particles meet the world's voxels within `collide_m`.
    pub range_m: f32,
    pub collide_m: f32,
    /// It fades away within this distance of the eye (metres; 0: it does
    /// not): a mote is not to be a square across half the screen.
    pub near_m: f32,
    /// How long after it begins before it can meet the world (seconds):
    /// time to get clear of what it began on or in.
    pub clear_s: f32,
    /// Once it has come to rest on something solid it lasts this long at
    /// most (seconds; 0: its life out). What has landed is not what the
    /// eye follows.
    pub rest_s: f32,
    /// Lying flat and more than a voxel across, it shows only this share
    /// of its voxels (which, differs from one particle to the next): 1 is
    /// a solid square, less is lace - foam.
    pub lace: f32,
    /// 0: it begins wherever it is emitted. More, up to 1: only where a
    /// gust of the scene's wind is passing, and only nearer the gust's
    /// height the higher this is. (Leaves come off the trees, and a lake
    /// whitens, in the same gusts the foliage shows.)
    pub gusts: f32,
    /// Begun on shallows (`Snap::Shallows`), it shows only as a wave
    /// passes over it. Waves run in to the shore: one for every so many
    /// metres of the water's depth, so many a second. ([0, 0]: it shows
    /// all the time.)
    pub swash: [f32; 2],
    /// A square that tumbles shows now its face, now its edge: turns a
    /// second (0: it does not tumble).
    pub flutter_hz: f32,
    /// How much of it is lost out of the sun (0..1): a mote shows in a
    /// shaft of sunlight and not beside it. Whether the sun reaches a
    /// particle is found by a ray through the world, now and then, as it
    /// is for the particles the scene lights (`lit`).
    pub needs_sun: f32,
    /// A square facing the eye shows only against something that stands
    /// within this many metres behind it, fading from half of that (0:
    /// against anything). A mote is a speck of light: against a dark
    /// wood it glints, against the open sky it is not seen at all - and
    /// drawn there all the same, a forest's motes were white squares
    /// scattered over the blue.
    pub backdrop_m: f32,
    /// Smooth the edge of an airborne, camera-facing particle and
    /// soften intersections in proportion to its radius. Useful for
    /// translucent mist, dust and vapour. Streaks and flat particles
    /// keep their own profiles.
    pub soft: bool,
    /// What it leaves where it meets the world, and where its life ends:
    /// so many particles (8 at most) of another effect, an index into
    /// [`Effects::particle_effects`]. They set out with the struck
    /// surface for their ground. One whose effect begins on water
    /// (`Snap::Water`, `Snap::Shallows`) is left only on water, one that
    /// begins on `Snap::Any` or `Snap::Foliage` only on what is not.
    pub on_hit: Option<(usize, u32)>,
    pub on_end: Option<(usize, u32)>,
}

impl Default for ParticleEffect {
    /// A white square the size of a voxel that lives a second and does
    /// nothing: every field at the value that leaves its feature out.
    fn default() -> Self {
        Self {
            name: String::new(),
            shape: EmitShape::Point,
            snap: Snap::None,
            snap_reach_m: 0.0,
            rate: 0.0,
            burst: 0,
            burst_every_s: 0.0,
            life_s: [1.0, 1.0],
            direction: [0.0, 1.0, 0.0],
            spread: 0.0,
            speed: [0.0, 0.0],
            gravity: 0.0,
            drag: 0.0,
            wind: 0.0,
            turbulence: 0.0,
            collide: Collide::None,
            through_foliage: false,
            floats: false,
            size_m: [0.0625, 0.0625],
            color: [[1.0; 4]; 3],
            color_mid_at: 0.5,
            streak_s: 0.0,
            flat: false,
            ring: false,
            glow: 0.0,
            lit: 1.0,
            range_m: 100.0,
            collide_m: 60.0,
            near_m: 0.0,
            clear_s: 0.0,
            rest_s: 0.0,
            lace: 1.0,
            gusts: 0.0,
            swash: [0.0, 0.0],
            flutter_hz: 0.0,
            needs_sun: 0.0,
            backdrop_m: 0.0,
            soft: false,
            on_hit: None,
            on_end: None,
        }
    }
}

/// Something that emits an effect, somewhere.
#[derive(Clone, Copy, Debug)]
pub struct Emitter {
    /// Index into [`Effects::particle_effects`].
    pub effect: usize,
    /// World metres.
    pub pos: [f64; 3],
    /// Multiplies the effect's rate and the size of its shape.
    pub scale: f32,
    /// If not zero: it goes with the camera, as far as this many metres
    /// (level) from `pos`, and `ride_m` above the camera. What is
    /// everywhere in a region - leaves in a storm, foam along a shore -
    /// is then emitted where it can be seen, at the cost of what can be.
    pub follow_m: f32,
    pub ride_m: f32,
}

impl Emitter {
    /// An emitter that stays where it is put.
    pub fn at(effect: usize, pos: [f64; 3]) -> Self {
        Self {
            effect,
            pos,
            scale: 1.0,
            follow_m: 0.0,
            ride_m: 0.0,
        }
    }

    /// Where it is, with the camera at `cam` (world metres).
    pub fn place(&self, cam: [f64; 3]) -> [f64; 3] {
        if self.follow_m <= 0.0 {
            return self.pos;
        }
        let (dx, dz) = (cam[0] - self.pos[0], cam[2] - self.pos[2]);
        let k = (self.follow_m as f64 / (dx * dx + dz * dz).sqrt().max(1e-6)).min(1.0);
        [self.pos[0] + dx * k, cam[1] + self.ride_m as f64, self.pos[2] + dz * k]
    }
}

/// A place where the wind blows harder than the scene's: under a storm,
/// in a pass. Full strength within six tenths of its radius.
#[derive(Clone, Copy, Debug)]
pub struct WindZone {
    /// Its centre (world metres: x, z) and radius.
    pub center: [f64; 2],
    pub radius_m: f32,
    /// How much harder, in multiples of the scene's wind, added to it.
    pub extra: f32,
}

/// The most wind zones a scene can have.
pub const MAX_WIND_ZONES: usize = 2;

/// Everything of the kind a scene has.
#[derive(Clone, Debug, Default)]
pub struct Effects {
    pub particle_kinds: Vec<ParticleKind>,
    pub particle_zones: Vec<ParticleZone>,
    pub clouds: Vec<Cloud>,
    pub wind: Option<Wind>,
    pub wind_zones: Vec<WindZone>,
    pub particle_effects: Vec<ParticleEffect>,
    pub emitters: Vec<Emitter>,
}

impl Effects {
    /// Which of `particle_effects` has this name.
    pub fn effect_named(&self, name: &str) -> Option<usize> {
        self.particle_effects.iter().position(|e| e.name == name)
    }
}

/// A cloud's volume is at most this many cells (CLOUD_GRID in
/// weather.glsl); clouds lie side by side along x in one image.
pub const CLOUD_GRID: [u32; 3] = [96, 40, 96];

/// The scene's clouds worked out once, cell by cell: what the shaders
/// march through (see `Effects::cloud_volume`).
pub struct CloudVolume {
    pub dims: [u32; 3],
    pub rgba: Vec<u8>,
}

/// Heaps to a cloud.
pub(crate) const PUFFS: usize = 8;

/// A heap: its centre from the middle of the cloud's base (m), its radius
/// and its height above its centre.
type Puff = ([f32; 3], f32, f32);

/// A cloud's heaps (ellipsoids standing on or over its base), set out from
/// its seed: one in the middle as high as the cloud, four around it
/// filling out its radius, three smaller ones riding on top.
pub(crate) fn cloud_puffs(c: &Cloud) -> [Puff; PUFFS] {
    let (r, h) = (c.radius_m, c.height_m);
    let mut state = c.seed.wrapping_mul(747796405).wrapping_add(2891336453);
    let mut rnd = move || {
        state = state.wrapping_mul(1664525).wrapping_add(1013904223);
        (state >> 8) as f32 / (1u32 << 24) as f32
    };
    let mut puffs = [([0.0f32; 3], 1.0f32, 1.0f32); PUFFS];
    puffs[0] = ([0.0, 0.18 * h, 0.0], 0.52 * r, 0.80 * h);
    let turn = rnd() * std::f32::consts::TAU;
    for k in 0..4 {
        let a = turn + (k as f32 + 0.5 * rnd()) * std::f32::consts::FRAC_PI_2;
        let rh = r * (0.36 + 0.10 * rnd());
        let out = (r - rh) * (0.92 + 0.08 * rnd());
        puffs[1 + k] = ([a.cos() * out, 0.06 * h, a.sin() * out], rh, h * (0.38 + 0.26 * rnd()));
    }
    for k in 0..3 {
        let a = rnd() * std::f32::consts::TAU;
        let out = r * (0.18 + 0.30 * rnd());
        let y = h * (0.38 + 0.14 * rnd());
        let rh = r * (0.20 + 0.10 * rnd());
        puffs[5 + k] = ([a.cos() * out, y, a.sin() * out], rh, (h - y) * (0.80 + 0.2 * rnd()));
    }
    puffs
}

fn hash3(x: i32, y: i32, z: i32) -> f32 {
    let mut v = (x as u32).wrapping_mul(73856093) ^ (y as u32).wrapping_mul(19349663) ^ (z as u32).wrapping_mul(83492791);
    v = v.wrapping_mul(747796405).wrapping_add(2891336453);
    v = ((v >> ((v >> 28) + 4)) ^ v).wrapping_mul(277803737);
    (((v >> 22) ^ v) & 1023) as f32 / 1023.0
}

/// What makes a heap of ellipsoids a cloud: 0..1, smooth over `breadth`.
fn lump(q: [f32; 3], breadth: f32) -> f32 {
    let p = q.map(|c| c / breadth);
    let i = p.map(|c| c.floor());
    let f: [f32; 3] = std::array::from_fn(|a| {
        let t = p[a] - i[a];
        t * t * (3.0 - 2.0 * t)
    });
    let at = |dx: i32, dy: i32, dz: i32| hash3(i[0] as i32 + dx, i[1] as i32 + dy, i[2] as i32 + dz);
    let mix = |a: f32, b: f32, t: f32| a + (b - a) * t;
    mix(
        mix(mix(at(0, 0, 0), at(1, 0, 0), f[0]), mix(at(0, 1, 0), at(1, 1, 0), f[0]), f[1]),
        mix(mix(at(0, 0, 1), at(1, 0, 1), f[0]), mix(at(0, 1, 1), at(1, 1, 1), f[0]), f[1]),
        f[2],
    )
}

/// How many cells cloud `c` is in each direction.
pub(crate) fn cloud_cells(c: &Cloud) -> [usize; 3] {
    let across = ((2.0 * c.radius_m / c.cell_m).ceil() as usize).clamp(1, CLOUD_GRID[0] as usize);
    // (the top layer of the image is kept for its shadow)
    let up = ((c.height_m / c.cell_m).ceil() as usize).clamp(1, CLOUD_GRID[1] as usize - 1);
    [across, up, across]
}

/// Keep the normalized light directions identical for the CPU reference
/// and the GPU bake. The steeper second direction places rain shadows
/// closer to the foot of the cloud.
pub(crate) fn cloud_directions(sun: [f32; 3]) -> ([f32; 3], [f32; 3]) {
    let len = (sun[0] * sun[0] + sun[1] * sun[1] + sun[2] * sun[2]).sqrt().max(1e-6);
    let to_sun = sun.map(|v| v / len);
    let steep = [to_sun[0], to_sun[1] + 2.0, to_sun[2]];
    let sl = (steep[0] * steep[0] + steep[1] * steep[1] + steep[2] * steep[2]).sqrt();
    (to_sun, steep.map(|v| v / sl))
}

impl Effects {
    /// The clouds as the shaders take them.
    pub fn cloud_params(&self) -> crate::types::CloudParams {
        let mut p = crate::types::CloudParams::default();
        for (i, c) in self.clouds.iter().take(MAX_CLOUDS).enumerate() {
            let cells = cloud_cells(c);
            p.n[0] = (i + 1) as f32;
            p.a[i] = [c.base[0] as f32, c.base[1] as f32, c.base[2] as f32, c.radius_m];
            p.b[i] = [c.height_m, c.sun_through, c.veil_per_m, cells[1] as f32];
            p.c[i] = [c.color[0], c.color[1], c.color[2], c.cell_m];
        }
        p
    }

    /// The clouds worked out cell by cell, for light from `sun` (the
    /// direction to it): a volume the shaders march through, a read a
    /// cell, where working each cell out from the cloud's shape as the
    /// ray came to it made the cloud the dearest thing in the frame.
    ///
    /// Of each cell: how thick its mist is (0: none), how much of the
    /// sun's light reaches it through the rest of the cloud, and how far
    /// it is to the nearest cell that has any (so that empty cells are
    /// passed over several at a time). Of each column, in the image's
    /// top layer: how much light comes down through the cloud to its
    /// foot (its shadow on the ground).
    pub fn cloud_volume(&self, sun: [f32; 3]) -> CloudVolume {
        let [gx, gy, gz] = CLOUD_GRID.map(|v| v as usize);
        let dims = [(gx * MAX_CLOUDS) as u32, gy as u32, gz as u32];
        let mut rgba = vec![0u8; gx * MAX_CLOUDS * gy * gz * 4];
        let at = |cloud: usize, x: usize, y: usize, z: usize| ((z * gy + y) * gx * MAX_CLOUDS + cloud * gx + x) * 4;
        for (ci, c) in self.clouds.iter().take(MAX_CLOUDS).enumerate() {
            let cells = cloud_cells(c);
            let (r, cell) = (c.radius_m, c.cell_m);
            let puffs = cloud_puffs(c);
            // (how far the lumps move its surface, at most, and how broad
            // they are: broad enough that none comes away from the body)
            let (bump, breadth) = (0.055 * r, 0.2 * r);
            let dist = |q: [f32; 3]| -> f32 {
                let mut d = f32::MAX;
                for (centre, rh, rv) in &puffs {
                    let v = [q[0] - centre[0], (q[1] - centre[1]) * rh / rv, q[2] - centre[2]];
                    let len = (v[0] * v[0] + v[1] * v[1] + v[2] * v[2]).sqrt();
                    d = d.min((len - rh) * (rv / rh).min(1.0));
                }
                d.max(-q[1])
            };
            let centre = |x: usize, y: usize, z: usize| {
                [(x as f32 + 0.5) * cell - r, (y as f32 + 0.5) * cell, (z as f32 + 0.5) * cell - r]
            };
            // how thick each cell is: thin at the cloud's edge, thick two
            // cells in
            let mut thick = vec![0f32; cells[0] * cells[1] * cells[2]];
            let idx = |x: usize, y: usize, z: usize| (z * cells[1] + y) * cells[0] + x;
            for z in 0..cells[2] {
                for y in 0..cells[1] {
                    for x in 0..cells[0] {
                        let q = centre(x, y, z);
                        let d = dist(q);
                        if d < bump {
                            let inside = -(d + bump * (1.0 - 2.0 * lump(q, breadth)));
                            if inside > 0.0 {
                                thick[idx(x, y, z)] = (0.3 + inside / (2.0 * cell)).clamp(0.3, 1.0);
                            }
                        }
                    }
                }
            }
            // how much mist lies along a way through the cloud (in cells
            // of full thickness)
            let along = |from: [f32; 3], dir: [f32; 3]| -> f32 {
                let mut sum = 0.0;
                let mut p = from;
                for _ in 0..(cells[0] + cells[1] + cells[2]) {
                    p = [p[0] + dir[0] * cell, p[1] + dir[1] * cell, p[2] + dir[2] * cell];
                    let g = [(p[0] + r) / cell, p[1] / cell, (p[2] + r) / cell];
                    if g.iter().zip(&cells).any(|(v, n)| *v < 0.0 || *v >= *n as f32) {
                        if g[1] >= cells[1] as f32 || dir[1] <= 0.0 {
                            break;
                        }
                        continue; // (not yet in it: a way that starts under the cloud)
                    }
                    sum += thick[idx(g[0] as usize, g[1] as usize, g[2] as usize)];
                }
                sum
            };
            let (to_sun, light) = cloud_directions(sun);
            // how far to the nearest cell with mist, in cells (each pass
            // lets a distance reach one cell further)
            let mut far = vec![255u8; thick.len()];
            for (f, t) in far.iter_mut().zip(&thick) {
                if *t > 0.0 {
                    *f = 0;
                }
            }
            for pass in 0..24u8 {
                let before = far.clone();
                let mut changed = false;
                for z in 0..cells[2] {
                    for y in 0..cells[1] {
                        for x in 0..cells[0] {
                            if before[idx(x, y, z)] != 255 {
                                continue;
                            }
                            let near = (z.saturating_sub(1)..=(z + 1).min(cells[2] - 1)).any(|zz| {
                                (y.saturating_sub(1)..=(y + 1).min(cells[1] - 1)).any(|yy| {
                                    (x.saturating_sub(1)..=(x + 1).min(cells[0] - 1))
                                        .any(|xx| before[idx(xx, yy, zz)] == pass)
                                })
                            });
                            if near {
                                far[idx(x, y, z)] = pass + 1;
                                changed = true;
                            }
                        }
                    }
                }
                if !changed {
                    break;
                }
            }
            for z in 0..cells[2] {
                for y in 0..cells[1] {
                    for x in 0..cells[0] {
                        let t = thick[idx(x, y, z)];
                        let o = at(ci, x, y, z);
                        rgba[o] = (t * 255.0).round() as u8;
                        if t > 0.0 {
                            // (a cloud passes light around inside itself:
                            // it darkens by cells, not by metres)
                            let sunlit = (-0.42 * along(centre(x, y, z), to_sun)).exp();
                            rgba[o + 1] = (sunlit * 255.0).round() as u8;
                        }
                        rgba[o + 2] = far[idx(x, y, z)].min(25);
                    }
                }
            }
            // its shadow: what comes down each column's way to the light.
            // (To a light that stands a good deal higher than the sun: a
            // cloud that rains is the foot of something tall, and it is
            // dark where the rain falls, not a field away from it. The
            // shaders look the shadow up along the same direction.)
            let (nx, nz) = (cells[0], cells[2]);
            let mut shade = vec![1.0f32; nx * nz];
            for z in 0..nz {
                for x in 0..nx {
                    let foot = [(x as f32 + 0.5) * cell - r, -0.5 * cell, (z as f32 + 0.5) * cell - r];
                    shade[x + nx * z] = (-0.45 * along(foot, light)).exp();
                }
            }
            // A cloud's edge is wisps, and what lies under it is lit by
            // more than one point of the sky: its shadow has no outline.
            // Each column's is spread over the columns about it, three
            // times over (seven columns from side to side: 35 m of a
            // cloud in 5 m cells).
            for _ in 0..3 {
                let before = shade.clone();
                let get = |x: i64, z: i64| {
                    if x < 0 || z < 0 || x >= nx as i64 || z >= nz as i64 {
                        1.0
                    } else {
                        before[x as usize + nx * z as usize]
                    }
                };
                for z in 0..nz as i64 {
                    for x in 0..nx as i64 {
                        let mut sum = 0.0;
                        for dz in -1..=1 {
                            for dx in -1..=1 {
                                sum += get(x + dx, z + dz);
                            }
                        }
                        shade[x as usize + nx * z as usize] = sum / 9.0;
                    }
                }
            }
            for z in 0..nz {
                for x in 0..nx {
                    rgba[at(ci, x, gy - 1, z) + 3] = (shade[x + nx * z] * 255.0).round() as u8;
                }
            }
        }
        CloudVolume { dims, rgba }
    }
}

#[cfg(test)]
mod emitter_tests {
    use super::*;

    #[test]
    fn an_emitter_that_stays_stays() {
        let e = Emitter::at(0, [10.0, 20.0, 30.0]);
        assert_eq!(e.place([500.0, 7.0, -40.0]), [10.0, 20.0, 30.0]);
    }

    #[test]
    fn an_emitter_that_follows_keeps_to_its_region() {
        let e = Emitter {
            follow_m: 100.0,
            ride_m: 5.0,
            ..Emitter::at(0, [0.0, 50.0, 0.0])
        };
        // within reach: over the camera
        assert_eq!(e.place([30.0, 2.0, -40.0]), [30.0, 7.0, -40.0]);
        // beyond it: at the edge of its region, towards the camera
        let p = e.place([300.0, 2.0, 400.0]);
        assert!((p[0] - 60.0).abs() < 1e-9 && (p[2] - 80.0).abs() < 1e-9 && p[1] == 7.0);
        // at its middle exactly
        assert_eq!(e.place([0.0, 1.0, 0.0]), [0.0, 6.0, 0.0]);
    }
}
