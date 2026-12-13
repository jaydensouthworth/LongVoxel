//! What a scene has besides voxels, as rows: kinds of particle and
//! effects (definitions), and the things that stand somewhere and have
//! them - a zone of rain, an emitter, a cloud, the wind and where it
//! blows harder (parts of entities) - and the engine's [`Effects`] made
//! of them.
//!
//! The engine's value is a set of lists that name one another by where
//! they stand: an emitter its effect, a zone its kind of particle, an
//! effect what it leaves where it lands. A file names them by name; the
//! names become places here, in [`build`], and nowhere else.
//!
//! Each engine struct is made from its kind by a literal that names
//! every field, and each kind's defaults are taken from the engine's by
//! taking the engine's struct apart field by field: one added to the
//! engine does not compile until its kind has said what it is.

use crate::file::IdText;
use crate::registry::{Cost, Prebuilt, RefTo, Registry};
use crate::stack::{Note, Stage};
use crate::world::{Bounds, Off, WorldTransform};
use crate::Part;
use anyhow::{ensure, Result};
use serde::{Deserialize, Serialize};
use voxel_ecs::ecs::World;
use voxel_engine::effects as engine;
use voxel_engine::effects::Effects;

/// How many effects the engine's table of them holds (`particles.rs`,
/// MAX_EFFECTS: it takes the first so many of the list).
const MOST_EFFECTS: usize = 32;

/// A kind of particle whose particles are a formula of place and time:
/// rain. (What each number is, is said where the engine's own struct is:
/// voxel-engine, `effects.rs`, `ParticleKind`.)
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
#[serde(default, deny_unknown_fields)]
pub struct ParticleDef {
    pub color: [f32; 4],
    pub width_m: f32,
    pub streak_s: f32,
    pub velocity: [f32; 3],
    pub wander_m: f32,
    pub wander_hz: f32,
    pub density: f32,
    pub range_m: f32,
    pub near_m: f32,
    pub min_width_px: f32,
    pub glow: f32,
    pub lands: bool,
    pub splash: Option<SplashDef>,
}

impl Default for ParticleDef {
    /// A white square the size of a voxel that hangs still, and none of
    /// them: the engine has no such thing of its own to take this from.
    fn default() -> Self {
        Self {
            color: [1.0; 4],
            width_m: voxel_engine::VOXEL_SIZE_M,
            streak_s: 0.0,
            velocity: [0.0; 3],
            wander_m: 0.0,
            wander_hz: 0.0,
            density: 0.0,
            range_m: 100.0,
            near_m: 0.0,
            min_width_px: 0.0,
            glow: 0.0,
            lands: false,
            splash: None,
        }
    }
}

impl Part for ParticleDef {
    const NAME: &'static str = "particle";
    fn blank() -> Option<Self> {
        Some(Self::default())
    }
}

/// What a particle leaves where it lands. (It says all of itself.)
#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct SplashDef {
    pub color: [f32; 4],
    pub size_m: f32,
    pub time_s: f32,
    pub water_size_m: f32,
    pub water_time_s: f32,
}

impl ParticleDef {
    /// As the engine has one, under the name of its row.
    pub fn kind(&self, name: &str) -> engine::ParticleKind {
        engine::ParticleKind {
            name: name.to_string(),
            color: self.color,
            width_m: self.width_m,
            streak_s: self.streak_s,
            velocity: self.velocity,
            wander_m: self.wander_m,
            wander_hz: self.wander_hz,
            density: self.density,
            range_m: self.range_m,
            near_m: self.near_m,
            min_width_px: self.min_width_px,
            glow: self.glow,
            lands: self.lands,
            splash: self.splash.map(|s| engine::Splash {
                color: s.color,
                size_m: s.size_m,
                time_s: s.time_s,
                water_size_m: s.water_size_m,
                water_time_s: s.water_time_s,
            }),
        }
    }
}

/// Where an emitter's particles begin, about its place: metres.
#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq)]
pub enum EmitFrom {
    Point,
    /// Anywhere within a ball of this radius.
    Sphere(f32),
    /// Anywhere within a box of these half-sizes.
    Box(f32, f32, f32),
    /// Anywhere on a level disc of this radius.
    Disc(f32),
}

/// What a simulated particle does when it meets the world's voxels.
#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq)]
pub enum Meets {
    None,
    Die,
    Stick,
    /// It comes off again with this share of its speed.
    Bounce(f32),
}

/// Whether a particle begins where it is emitted, or on something found
/// from there by a ray straight down.
#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq)]
pub enum SnapTo {
    None,
    Any,
    Foliage,
    Water,
    /// On water no deeper than this, metres.
    Shallows(f32),
}

/// A kind of simulated particle and how it is emitted: an effect. (What
/// each number is, is said where the engine's own struct is:
/// voxel-engine, `effects.rs`, `ParticleEffect`. A field left out has
/// the value that struct's default has.)
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
#[serde(default, deny_unknown_fields)]
pub struct EffectDef {
    pub shape: EmitFrom,
    pub snap: SnapTo,
    pub snap_reach_m: f32,
    pub rate: f32,
    pub burst: u32,
    pub burst_every_s: f32,
    pub life_s: [f32; 2],
    pub direction: [f32; 3],
    pub spread: f32,
    pub speed: [f32; 2],
    pub gravity: f32,
    pub drag: f32,
    pub wind: f32,
    pub turbulence: f32,
    pub collide: Meets,
    pub through_foliage: bool,
    pub floats: bool,
    pub size_m: [f32; 2],
    pub color: [[f32; 4]; 3],
    pub color_mid_at: f32,
    pub streak_s: f32,
    pub flat: bool,
    pub ring: bool,
    pub glow: f32,
    pub lit: f32,
    pub range_m: f32,
    pub collide_m: f32,
    pub near_m: f32,
    pub clear_s: f32,
    pub rest_s: f32,
    pub lace: f32,
    pub gusts: f32,
    pub swash: [f32; 2],
    pub flutter_hz: f32,
    pub needs_sun: f32,
    pub backdrop_m: f32,
    pub soft: bool,
    /// What it leaves where it meets the world, and where its life ends:
    /// another effect, by name, and how many particles of it.
    pub on_hit: Option<(String, u32)>,
    pub on_end: Option<(String, u32)>,
}

impl Default for EffectDef {
    fn default() -> Self {
        // (taken apart with every field named: see the head of the file)
        let engine::ParticleEffect {
            name: _,
            shape,
            snap,
            snap_reach_m,
            rate,
            burst,
            burst_every_s,
            life_s,
            direction,
            spread,
            speed,
            gravity,
            drag,
            wind,
            turbulence,
            collide,
            through_foliage,
            floats,
            size_m,
            color,
            color_mid_at,
            streak_s,
            flat,
            ring,
            glow,
            lit,
            range_m,
            collide_m,
            near_m,
            clear_s,
            rest_s,
            lace,
            gusts,
            swash,
            flutter_hz,
            needs_sun,
            backdrop_m,
            soft,
            on_hit: _,
            on_end: _,
        } = engine::ParticleEffect::default();
        Self {
            shape: match shape {
                engine::EmitShape::Point => EmitFrom::Point,
                engine::EmitShape::Sphere(r) => EmitFrom::Sphere(r),
                engine::EmitShape::Box([x, y, z]) => EmitFrom::Box(x, y, z),
                engine::EmitShape::Disc(r) => EmitFrom::Disc(r),
            },
            snap: match snap {
                engine::Snap::None => SnapTo::None,
                engine::Snap::Any => SnapTo::Any,
                engine::Snap::Foliage => SnapTo::Foliage,
                engine::Snap::Water => SnapTo::Water,
                engine::Snap::Shallows(d) => SnapTo::Shallows(d),
            },
            snap_reach_m,
            rate,
            burst,
            burst_every_s,
            life_s,
            direction,
            spread,
            speed,
            gravity,
            drag,
            wind,
            turbulence,
            collide: match collide {
                engine::Collide::None => Meets::None,
                engine::Collide::Die => Meets::Die,
                engine::Collide::Stick => Meets::Stick,
                engine::Collide::Bounce(k) => Meets::Bounce(k),
            },
            through_foliage,
            floats,
            size_m,
            color,
            color_mid_at,
            streak_s,
            flat,
            ring,
            glow,
            lit,
            range_m,
            collide_m,
            near_m,
            clear_s,
            rest_s,
            lace,
            gusts,
            swash,
            flutter_hz,
            needs_sun,
            backdrop_m,
            soft,
            // (the engine's default leaves nothing, and names none)
            on_hit: None,
            on_end: None,
        }
    }
}

impl Part for EffectDef {
    const NAME: &'static str = "effect";
    fn blank() -> Option<Self> {
        Some(Self::default())
    }
}

impl EffectDef {
    /// As the engine has one, under the name of its row. `place`: where
    /// in the engine's list the effect of a name stands; what this one
    /// leaves behind that is no effect of the scene, it does not leave.
    pub fn effect(&self, name: &str, place: &dyn Fn(&str) -> Option<usize>) -> engine::ParticleEffect {
        let leaves = |left: &Option<(String, u32)>| left.as_ref().and_then(|(effect, count)| Some((place(effect)?, *count)));
        engine::ParticleEffect {
            name: name.to_string(),
            shape: match self.shape {
                EmitFrom::Point => engine::EmitShape::Point,
                EmitFrom::Sphere(r) => engine::EmitShape::Sphere(r),
                EmitFrom::Box(x, y, z) => engine::EmitShape::Box([x, y, z]),
                EmitFrom::Disc(r) => engine::EmitShape::Disc(r),
            },
            snap: match self.snap {
                SnapTo::None => engine::Snap::None,
                SnapTo::Any => engine::Snap::Any,
                SnapTo::Foliage => engine::Snap::Foliage,
                SnapTo::Water => engine::Snap::Water,
                SnapTo::Shallows(d) => engine::Snap::Shallows(d),
            },
            snap_reach_m: self.snap_reach_m,
            rate: self.rate,
            burst: self.burst,
            burst_every_s: self.burst_every_s,
            life_s: self.life_s,
            direction: self.direction,
            spread: self.spread,
            speed: self.speed,
            gravity: self.gravity,
            drag: self.drag,
            wind: self.wind,
            turbulence: self.turbulence,
            collide: match self.collide {
                Meets::None => engine::Collide::None,
                Meets::Die => engine::Collide::Die,
                Meets::Stick => engine::Collide::Stick,
                Meets::Bounce(k) => engine::Collide::Bounce(k),
            },
            through_foliage: self.through_foliage,
            floats: self.floats,
            size_m: self.size_m,
            color: self.color,
            color_mid_at: self.color_mid_at,
            streak_s: self.streak_s,
            flat: self.flat,
            ring: self.ring,
            glow: self.glow,
            lit: self.lit,
            range_m: self.range_m,
            collide_m: self.collide_m,
            near_m: self.near_m,
            clear_s: self.clear_s,
            rest_s: self.rest_s,
            lace: self.lace,
            gusts: self.gusts,
            swash: self.swash,
            flutter_hz: self.flutter_hz,
            needs_sun: self.needs_sun,
            backdrop_m: self.backdrop_m,
            soft: self.soft,
            on_hit: leaves(&self.on_hit),
            on_end: leaves(&self.on_end),
        }
    }
}

/// The wind, on the one entity that carries it: what moves what sways.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
#[serde(default, deny_unknown_fields)]
pub struct Wind {
    /// Where it blows to (x, z); any length.
    pub direction: [f32; 2],
    pub strength: f32,
    /// A gust's length along the wind, metres, and how fast it travels.
    pub gust_m: f32,
    pub speed_m_s: f32,
    /// Sway is worked out for what is within this distance of the eye.
    pub reach_m: f32,
}

impl Default for Wind {
    /// A light breeze to the east, its gusts as the test scene's are (the
    /// engine has no wind of its own to take this from).
    fn default() -> Self {
        Self { direction: [1.0, 0.0], strength: 1.0, gust_m: 9.0, speed_m_s: 3.2, reach_m: 14.0 }
    }
}

impl Part for Wind {
    const NAME: &'static str = "Wind";
    fn blank() -> Option<Self> {
        Some(Self::default())
    }
}

impl Wind {
    pub fn wind(&self) -> engine::Wind {
        engine::Wind { direction: self.direction, strength: self.strength, gust_m: self.gust_m, speed_m_s: self.speed_m_s, reach_m: self.reach_m }
    }
}

/// A place where the wind blows harder: about where its entity stands.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
#[serde(default, deny_unknown_fields)]
pub struct WindZone {
    pub radius_m: f32,
    /// How much harder, in multiples of the scene's wind, added to it.
    pub extra: f32,
}

impl Default for WindZone {
    fn default() -> Self {
        Self { radius_m: 100.0, extra: 1.0 }
    }
}

impl Part for WindZone {
    const NAME: &'static str = "WindZone";
    fn blank() -> Option<Self> {
        Some(Self::default())
    }
}

impl WindZone {
    pub fn zone(&self, at: &WorldTransform) -> engine::WindZone {
        engine::WindZone { center: [at.at[0], at.at[2]], radius_m: self.radius_m, extra: self.extra }
    }
}

/// A cloud: the middle of its base is where its entity stands.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
#[serde(default, deny_unknown_fields)]
pub struct Cloud {
    pub radius_m: f32,
    pub height_m: f32,
    pub color: [f32; 3],
    /// The size of its voxels, metres.
    pub cell_m: f32,
    /// The share of the sun's light it lets through to what is beneath.
    pub sun_through: f32,
    /// How much of what is seen through a metre of the air beneath it is
    /// lost to grey.
    pub veil_per_m: f32,
    pub seed: u32,
}

impl Default for Cloud {
    /// A fair-weather heap a hundred metres across: lets a good half of
    /// the light through and greys nothing under it.
    fn default() -> Self {
        Self { radius_m: 50.0, height_m: 30.0, color: [0.9, 0.9, 0.92], cell_m: 5.0, sun_through: 0.6, veil_per_m: 0.0, seed: 0 }
    }
}

impl Part for Cloud {
    const NAME: &'static str = "Cloud";
    fn blank() -> Option<Self> {
        Some(Self::default())
    }
}

impl Cloud {
    pub fn cloud(&self, at: &WorldTransform) -> engine::Cloud {
        engine::Cloud {
            base: at.at,
            radius_m: self.radius_m,
            height_m: self.height_m,
            color: self.color,
            cell_m: self.cell_m,
            sun_through: self.sun_through,
            veil_per_m: self.veil_per_m,
            seed: self.seed,
        }
    }
}

/// Where a kind of particle occurs: an upright cylinder about where its
/// entity stands, from so far below it to so far above.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
#[serde(default, deny_unknown_fields)]
pub struct ParticleZone {
    /// One of the scene's `particle` rows, by name.
    pub kind: String,
    pub radius_m: f32,
    pub below_m: f32,
    pub above_m: f32,
}

impl Default for ParticleZone {
    fn default() -> Self {
        Self { kind: String::new(), radius_m: 10.0, below_m: 0.0, above_m: 10.0 }
    }
}

impl Part for ParticleZone {
    const NAME: &'static str = "ParticleZone";
    fn blank() -> Option<Self> {
        Some(Self::default())
    }
}

impl ParticleZone {
    /// As the engine has one. `kind`: where in the engine's list the
    /// kind of particle it names stands.
    pub fn zone(&self, kind: usize, at: &WorldTransform) -> engine::ParticleZone {
        engine::ParticleZone {
            kind,
            center: [at.at[0], at.at[2]],
            radius_m: self.radius_m,
            bottom_m: at.at[1] - self.below_m as f64,
            top_m: at.at[1] + self.above_m as f64,
        }
    }
}

/// Something that emits an effect, where its entity stands.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
#[serde(default, deny_unknown_fields)]
pub struct Emitter {
    /// One of the scene's `effect` rows, by name.
    pub effect: String,
    /// Multiplies the effect's rate and the size of its shape.
    pub scale: f32,
    /// If not zero: it goes with the eye, as far as this many metres
    /// (level) from where it stands, and `ride_m` above the eye.
    pub follow_m: f32,
    pub ride_m: f32,
}

impl Default for Emitter {
    fn default() -> Self {
        // (the engine's own emitter that stays where it is put, taken
        // apart with every field named)
        let engine::Emitter { effect: _, pos: _, scale, follow_m, ride_m } = engine::Emitter::at(0, [0.0; 3]);
        Self { effect: String::new(), scale, follow_m, ride_m }
    }
}

impl Part for Emitter {
    const NAME: &'static str = "Emitter";
    fn blank() -> Option<Self> {
        Some(Self::default())
    }
}

impl Emitter {
    /// As the engine has one. `effect`: where in the engine's list the
    /// effect it names stands.
    pub fn emitter(&self, effect: usize, at: &WorldTransform) -> engine::Emitter {
        engine::Emitter { effect, pos: at.at, scale: self.scale, follow_m: self.follow_m, ride_m: self.ride_m }
    }
}

/// A finite-radius point light. Intensity is linear irradiance at one metre.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Light {
    pub color: [f32; 3],
    pub intensity: f32,
    pub radius_m: f32,
}

impl Default for Light {
    fn default() -> Self { Self { color: [1.; 3], intensity: 1., radius_m: 8. } }
}

impl Part for Light {
    const NAME: &'static str = "Light";
    fn blank() -> Option<Self> { Some(Self::default()) }
}

impl Light {
    pub(crate) fn at(&self, position: [f64; 3]) -> voxel_engine::local_light::PointLight {
        voxel_engine::local_light::PointLight { position, color: self.color, intensity: self.intensity, radius_m: self.radius_m }
    }

    pub(crate) fn checked_at(&self, position: [f64; 3], id: &str) -> Result<voxel_engine::local_light::PointLight> {
        let light = self.at(position);
        light.validate().map_err(|e| anyhow::anyhow!("entity {id:?}, Light: {e}"))?;
        Ok(light)
    }
}

pub(crate) fn register(reg: &mut Registry) {
    // A table of the scene's effects changed is the effects made again;
    // an effect names what it leaves behind.
    reg.def::<ParticleDef>().cost = Cost::Effects;
    let effect = reg.def::<EffectDef>();
    effect.cost = Cost::Effects;
    effect.refs = Some(|fields, say| {
        if let Ok(row) = fields.to::<EffectDef>() {
            for (name, _) in row.on_hit.iter().chain(&row.on_end) {
                say(RefTo::Def { kind: EffectDef::NAME, name });
            }
        }
    });
    let wind = reg.part::<Wind>();
    wind.cost = Cost::Effects;
    wind.most = Some(1);
    let zone = reg.part::<WindZone>();
    zone.cost = Cost::Effects;
    zone.bounds = Some(|fields, at| {
        let radius = fields.to::<WindZone>().map_or(0.0, |zone| zone.radius_m as f64);
        Bounds::about(at.at, radius, 0.0, 0.0)
    });
    // (a cloud is worked out cell by cell when it changes, as it is when
    // the sun moves)
    let cloud = reg.part::<Cloud>();
    cloud.cost = Cost::CloudBake;
    cloud.bounds = Some(|fields, at| {
        let cloud = fields.to::<Cloud>().unwrap_or_default();
        Bounds::about(at.at, cloud.radius_m as f64, 0.0, cloud.height_m as f64)
    });
    let zone = reg.part::<ParticleZone>();
    zone.cost = Cost::Effects;
    zone.refs = Some(|fields, say| {
        if let Ok(row) = fields.to::<ParticleZone>() {
            say(RefTo::Def { kind: ParticleDef::NAME, name: &row.kind });
        }
    });
    zone.bounds = Some(|fields, at| {
        let zone = fields.to::<ParticleZone>().unwrap_or_default();
        Bounds::about(at.at, zone.radius_m as f64, zone.below_m as f64, zone.above_m as f64)
    });
    let lamp = reg.part::<Light>();
    lamp.cost = Cost::Effects;
    lamp.bounds = Some(|fields, at| {
        let r = f64::from(fields.to::<Light>().unwrap_or_default().radius_m);
        Bounds::about(at.at, r, r, r)
    });
    let emitter = reg.part::<Emitter>();
    emitter.cost = Cost::Effects;
    emitter.refs = Some(|fields, say| {
        if let Ok(row) = fields.to::<Emitter>() {
            say(RefTo::Def { kind: EffectDef::NAME, name: &row.effect });
        }
    });
}

/// The renderer consumes a dense array in authored order. Stable IDs preserve
/// each light's identity when a structural edit moves the surrounding rows.
/// The first ids.len() values belong to those entities. A live scene may
/// append generated lights after them.
#[derive(Default)]
pub(crate) struct Lamps {
    pub ids: Vec<voxel_ecs::id::Id>,
    pub values: Vec<voxel_engine::local_light::PointLight>,
}

pub(crate) struct Made {
    pub effects: Effects,
    pub lamps: Lamps,
    /// Whose each of `effects.emitters` is, in their order: the id of
    /// the entity that carries it, or none for one handed over whole.
    pub emitters: Vec<Option<IdText>>,
    /// What a table of the engine's was too small for.
    pub notes: Vec<Note>,
}

/// Number of effect tables composed on the calling thread. Debug benchmark
/// runs check that the scene is only resolved when opened or edited.
#[cfg(debug_assertions)]
pub fn build_count() -> u64 {
    BUILDS.with(std::cell::Cell::get)
}

#[cfg(debug_assertions)]
thread_local! {
    static BUILDS: std::cell::Cell<u64> = const { std::cell::Cell::new(0) };
}

/// A scene's effects, from its stage and the world made of it: what its
/// maker handed over whole, if anything was, and after it what its rows
/// say. (Things out of use are passed over, and so is whatever names a
/// kind of particle or an effect the scene has not: the stage has said so
/// of each.)
pub(crate) fn build(stage: &Stage, world: &World, handed_over: &Prebuilt) -> Result<Made> {
    #[cfg(debug_assertions)]
    BUILDS.with(|count| count.set(count.get() + 1));
    let mut effects = handed_over.effects.clone().unwrap_or_default();
    let mut lamps = Lamps::default();
    let mut emitters: Vec<Option<IdText>> = vec![None; effects.emitters.len()];
    let mut notes = Vec::new();

    for (name, row) in stage.defs_of::<ParticleDef>()? {
        ensure!(
            !effects.particle_kinds.iter().any(|kind| kind.name == name),
            "particle \"{name}\" is a row of the scene, and is in what its maker handed over whole as well"
        );
        effects.particle_kinds.push(row.kind(name));
    }
    // (the names of all of them before any is made: an effect may name
    // one that comes after it)
    let rows = stage.defs_of::<EffectDef>()?;
    let mut names: Vec<String> = effects.particle_effects.iter().map(|effect| effect.name.clone()).collect();
    for (name, _) in &rows {
        ensure!(!names.iter().any(|known| known == name), "effect \"{name}\" is a row of the scene, and is in what its maker handed over whole as well");
        names.push(name.to_string());
    }
    let place = |name: &str| names.iter().position(|known| known == name);
    for (name, row) in &rows {
        effects.particle_effects.push(row.effect(name, &place));
    }
    if effects.particle_effects.len() > MOST_EFFECTS {
        notes.push(Note(format!(
            "the scene has {} effects and the engine's table holds {MOST_EFFECTS}: the first {MOST_EFFECTS} are the ones that can be emitted",
            effects.particle_effects.len()
        )));
    }

    // What stands somewhere, in the order of the rows.
    for &row in &stage.effects_rows {
        let record = &stage.entities[row];
        // (the entity is there: the world is this stage's)
        let Some(e) = world.by_id(stage.ids[row]) else { continue };
        if world.get::<Off>(e).is_some() {
            continue;
        }
        let at = stage.placed[row];
        if let Some(wind) = world.get::<Wind>(e) {
            ensure!(effects.wind.is_none(), "the entity \"{}\" carries a Wind, and the scene's maker handed its wind over whole", record.id);
            effects.wind = Some(wind.wind());
        }
        if let Some(zone) = world.get::<WindZone>(e) {
            effects.wind_zones.push(zone.zone(&at));
        }
        if let Some(cloud) = world.get::<Cloud>(e) {
            effects.clouds.push(cloud.cloud(&at));
        }
        if let Some(zone) = world.get::<ParticleZone>(e) {
            if let Some(kind) = effects.particle_kinds.iter().position(|kind| kind.name == zone.kind) {
                effects.particle_zones.push(zone.zone(kind, &at));
            }
        }
        if let Some(lamp) = world.get::<Light>(e) {
            let light = lamp.checked_at(at.at, &record.id.0)?;
            lamps.ids.push(stage.id(row));
            lamps.values.push(light);
        }
        if let Some(emitter) = world.get::<Emitter>(e) {
            if let Some(effect) = place(&emitter.effect) {
                effects.emitters.push(emitter.emitter(effect, &at));
                emitters.push(Some(record.id.clone()));
            }
        }
    }
    for (what, have, most) in [("clouds", effects.clouds.len(), engine::MAX_CLOUDS), ("places where the wind blows harder", effects.wind_zones.len(), engine::MAX_WIND_ZONES)] {
        if have > most {
            notes.push(Note(format!("the scene has {have} {what} and the engine draws {most}: the first {most} in the order of its rows")));
        }
    }
    Ok(Made { effects, lamps, emitters, notes })
}

/// Where each emitter of a list of them has gone in the next: for every
/// place of `old`, the place in `new` of the emitter that is the same
/// entity's, or none if it is there no longer. What the engine's
/// particles are told when a scene's effects have been made again
/// (voxel-engine, `ParticleRenderer::remap_emitters`), so that what each
/// emitter was in the middle of stays with it. (One handed over whole is
/// no entity's and never moves: it is found where it stood.)
pub fn emitters_moved(old: &[Option<IdText>], new: &[Option<IdText>]) -> Vec<Option<usize>> {
    let mut by_id = std::collections::HashMap::new();
    for (at, id) in new.iter().enumerate() {
        if let Some(id) = id { by_id.entry(id).or_insert(at); }
    }
    old.iter()
        .enumerate()
        .map(|(at, whose)| match whose {
            Some(id) => by_id.get(id).copied(),
            None => (new.get(at) == Some(&None)).then_some(at),
        })
        .collect()
}
