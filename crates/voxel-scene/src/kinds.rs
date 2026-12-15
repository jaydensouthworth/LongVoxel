//! The engine's own kinds, as a file writes them, and what the engine
//! takes each for.
//!
//! Here: the world's frame, a layer of its voxels, a material (how it
//! looks, and what it is to a body), a kind of body, of soft thing and of
//! gas, a part a material plays; a sun, the air, a place and a turn, a
//! view, the mark of where a session starts, and a stop of a tour. (What
//! a scene has besides voxels - particles, effects, and the things that
//! have them - is `effects.rs`; the rows of a simulation's parts are with
//! the parts, `sim.rs`.) Each engine struct is made from its kind by a
//! literal that names every field, so one added to the engine does not
//! compile until its kind has said what it is.
//!
//! Not yet: a model and a thing placed, a keep-out, a body standing
//! somewhere, a joint, a spring, a source of gas - each comes with what
//! reads it (placed models, the simulation mirrored by id).

use crate::file::{Fields, Table};
use crate::registry::{Cost, RefTo, Registry};
use crate::Part;
use anyhow::{anyhow, bail, ensure, Result};
use ron::value::RawValue;
use serde::{Deserialize, Serialize};
use voxel_engine::atmosphere::Environment;
use voxel_engine::material::{Material, MaterialRegistry};

/// The world's frame - of the windows the engine looks at it through,
/// not of the world, which has no size: the detailed tree is `4^depth`
/// voxels of `voxel_m` a side, the far one (if there is one) the same
/// generator again at its own. A scene that wants an edge says `bounds`
/// (metres, the two corners); nothing is done with it yet but to read it.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
#[serde(default, deny_unknown_fields)]
pub struct WorldDef {
    pub voxel_m: f64,
    pub depth: u32,
    /// The edge of the blocks models are placed in, voxels.
    pub block: i64,
    pub place_seed: u64,
    pub far: Option<FarDef>,
    pub bounds: Option<([f64; 3], [f64; 3])>,
}

impl Default for WorldDef {
    fn default() -> Self {
        Self { voxel_m: voxel_engine::VOXEL_SIZE_M as f64, depth: 10, block: 16, place_seed: 0, far: None, bounds: None }
    }
}

impl Part for WorldDef {
    const NAME: &'static str = "world";
    fn blank() -> Option<Self> {
        Some(Self::default())
    }
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct FarDef {
    pub voxel_m: f64,
    pub depth: u32,
}

/// One layer of the voxel world, starting with the ground generator.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct LayerDef {
    pub is: LayerIs,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub enum LayerIs {
    /// Code the game has registered, by name, with its numbers.
    Generator {
        kind: String,
        #[serde(deserialize_with = "crate::file::trimmed")]
        with: Box<RawValue>,
    },
    Placed { #[serde(default)] models: Vec<String>, by: PlacementBy },
    Edits {
        store: std::path::PathBuf,
        #[serde(default)] ground: bool,
        #[serde(default)] standing: bool,
    },
}

impl Part for LayerDef {
    const NAME: &'static str = "layer";
}

/// A registered placement rule, with its typed parameters.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub enum PlacementBy {
    List,
    Rule {
        kind: String,
        #[serde(deserialize_with = "crate::file::trimmed")]
        with: Box<RawValue>,
    },
}

/// A named set of models, in the order returned by its maker.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct ModelDef {
    pub from: ModelRef,
}

impl Part for ModelDef {
    const NAME: &'static str = "model";
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub enum ModelRef {
    File(std::path::PathBuf),
    Made {
        by: String,
        #[serde(deserialize_with = "crate::file::trimmed")]
        with: Box<RawValue>,
    },
}

/// Hand placement anchored at the entity's composed world transform.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct Placed {
    pub model: String,
    pub layer: String,
}

impl Part for Placed {
    const NAME: &'static str = "Placed";
}

#[derive(Serialize, Deserialize)]
#[serde(remote = "voxel_engine::material::Pattern")]
enum Pattern {
    Mineral,
    RunningBond,
    Boards,
    Grain,
    Overlap,
    Weave,
    Lattice,
    Setts,
    Aggregate,
}

/// Detail below one voxel. Size in metres along the surface, before
/// filtering by a ray's footprint. Lattice requires solid glazing.
/// All other patterns require an opaque finish.
#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct Relief {
    #[serde(with = "Pattern")]
    pub pattern: voxel_engine::material::Pattern,
    pub size_m: [f32; 2],
    pub strength: f32,
}

/// Opt-in response of an opaque surface at close range. The renderer
/// gathers short-range diffuse reflection on these receivers.
#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct Finish {
    /// Perceptual roughness from polished (0) to matte (1).
    pub roughness: f32,
    /// Fraction of light reflected at normal incidence.
    pub f0: f32,
}

/// A material: the byte a voxel of it is, and how it looks.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct MaterialDef {
    /// The byte, pinned. (0: not said - which is refused for now: there
    /// is no rule yet for giving out the bytes nobody pinned.)
    #[serde(default)]
    pub id: u8,
    pub look: Look,
    #[serde(default, deserialize_with = "said", serialize_with = "as_said", skip_serializing_if = "Option::is_none")]
    pub finish: Option<Finish>,
    #[serde(default, deserialize_with = "said", serialize_with = "as_said", skip_serializing_if = "Option::is_none")]
    pub relief: Option<Relief>,
    /// Emitted linear radiance in units of the material's albedo.
    #[serde(default)]
    pub emission: f32,
    /// Moves in the wind: a blade of grass, a flower's head.
    #[serde(default)]
    pub sways: bool,
    /// What it is to a body that meets it. Left out: a liquid as heavy as
    /// water if it is clear, nothing at all if it sways, and otherwise
    /// solid, of middling weight (the simulation's own rule: voxel-sim,
    /// `PhysicsDefs::matters`).
    #[serde(default, deserialize_with = "said", serialize_with = "as_said", skip_serializing_if = "Option::is_none")]
    pub matter: Option<Matter>,
}

/// A field that is written bare where it is written (`matter: Nothing`,
/// not `matter: Some(Nothing)`), and is none where it is left out.
fn said<'de, D: serde::Deserializer<'de>, T: Deserialize<'de>>(d: D) -> Result<Option<T>, D::Error> {
    T::deserialize(d).map(Some)
}

fn as_said<S: serde::Serializer, T: Serialize>(value: &Option<T>, s: S) -> Result<S::Ok, S::Error> {
    // (one that is none is not written at all: `skip_serializing_if`)
    value.as_ref().expect("a field that is none is left out").serialize(s)
}

/// What a material is to a body: `density` kg/m3, `friction` from 0 (ice)
/// to 1 (rubber), `restitution` how much of the speed of a blow comes
/// back. A number left out is the simulation's own for a thing of that
/// sort.
#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq)]
pub enum Matter {
    /// Stops it.
    Solid {
        #[serde(default = "Matter::middling_density")]
        density: f32,
        #[serde(default = "Matter::middling_friction")]
        friction: f32,
        #[serde(default = "Matter::middling_restitution")]
        restitution: f32,
    },
    /// Lets it in, bears it up and slows it.
    Liquid {
        #[serde(default = "Matter::waters_density")]
        density: f32,
    },
    /// Is not there for it: a blade of grass, the needles of a tree.
    Nothing,
}

impl Matter {
    fn middling_density() -> f32 {
        voxel_sim::physics::Matter::default().density
    }

    fn middling_friction() -> f32 {
        voxel_sim::physics::Matter::default().friction
    }

    fn middling_restitution() -> f32 {
        voxel_sim::physics::Matter::default().restitution
    }

    fn waters_density() -> f32 {
        1000.0
    }

    /// As the simulation has it. (Every field is named: one added to the
    /// simulation's is asked of this kind by the compiler.)
    pub fn matter(&self) -> voxel_sim::physics::Matter {
        use voxel_sim::voxels::Phase;
        let own = voxel_sim::physics::Matter::default();
        match *self {
            Matter::Solid { density, friction, restitution } => voxel_sim::physics::Matter { phase: Phase::Solid, density, friction, restitution },
            Matter::Liquid { density } => voxel_sim::physics::Matter { phase: Phase::Liquid, density, friction: own.friction, restitution: own.restitution },
            Matter::Nothing => voxel_sim::physics::Matter { phase: Phase::Nothing, density: own.density, friction: own.friction, restitution: own.restitution },
        }
    }
}

/// `vary`: brightness from voxel to voxel; `drift`: tint over metres;
/// both as a share of the albedo.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub enum Look {
    Solid {
        albedo: [f32; 3],
        #[serde(default)]
        vary: f32,
        #[serde(default)]
        drift: f32,
    },
    /// Thin and lit through: leaves, grass.
    Foliage {
        albedo: [f32; 3],
        #[serde(default)]
        vary: f32,
        #[serde(default)]
        drift: f32,
    },
    /// Cut surfaces with a shared vertical plane, even on an oblique grid.
    Planar {
        /// Recover courses sampled on a voxel_engine::source::WallGrid.
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        contour: bool,
        albedo: [f32; 3],
        #[serde(default)]
        vary: f32,
        #[serde(default)]
        drift: f32,
    },
    /// Shaded as crisp cubes: bark, what is built.
    Hard {
        albedo: [f32; 3],
        #[serde(default)]
        vary: f32,
        #[serde(default)]
        drift: f32,
    },
    /// Light passes through: the colour a deep body of it shows, what a
    /// metre of it takes from light, and what its surface sends back
    /// seen head on.
    Clear {
        scatter: [f32; 3],
        absorb: [f32; 3],
        f0: f32,
        /// Surface chop in the scene wind, from still (0) to rough (1).
        #[serde(default)]
        waves: f32,
    },
}

impl Part for MaterialDef {
    const NAME: &'static str = "material";
}

impl MaterialDef {
    pub fn material(&self) -> Material {
        // (what the engine makes of each look - its roughness, its f0 -
        // stays the engine's to say ...)
        let base = match self.look {
            Look::Solid { albedo, vary, drift } => Material::solid(albedo, vary, drift),
            Look::Foliage { albedo, vary, drift } => Material::foliage(albedo, vary, drift),
            Look::Planar { albedo, vary, drift, contour } => Material {
                contour, ..Material::planar(albedo, vary, drift)
            },
            Look::Hard { albedo, vary, drift } => Material::hard(albedo, vary, drift),
            Look::Clear { scatter, absorb, f0, waves } => Material { waves, ..Material::clear(scatter, absorb, f0) },
        };
        let base = match self.finish {
            Some(finish) => base.finished(finish.roughness, finish.f0),
            None => base,
        };
        // (... and every field is named here, so that a new one is asked
        // of this kind by the compiler)
        Material {
            albedo: base.albedo,
            variation: base.variation,
            macro_variation: base.macro_variation,
            roughness: base.roughness,
            emission: self.emission,
            foliage: base.foliage,
            hard_faces: base.hard_faces || base.transparent && matches!(self.matter, Some(Matter::Solid { .. })),
            planar: base.planar,
            contour: base.contour,
            finish: base.finish,
            relief: self.relief.map(|r| voxel_engine::material::Relief {
                pattern: r.pattern, size_m: r.size_m, strength: r.strength,
            }),
            transparent: base.transparent,
            waves: base.waves,
            sways: self.sways,
            absorb: base.absorb,
            f0: base.f0,
        }
    }
}

/// The table a scene's `material` rows make. A byte two rows pin is an
/// error that says which are free.
pub fn material_table(rows: &Table<Fields>) -> Result<MaterialRegistry> {
    let mut table = MaterialRegistry::new();
    let mut taken: Vec<Option<&str>> = vec![None; 256];
    for (name, fields) in rows.iter() {
        let def: MaterialDef = fields.to().map_err(|e| anyhow!("material \"{name}\": {e}"))?;
        ensure!(def.id != 0, "material \"{name}\" has no id: the byte of each material is written, for now");
        if let Some(other) = taken[def.id as usize] {
            let free: Vec<String> = (1..256).filter(|&i| taken[i].is_none()).take(8).map(|i| i.to_string()).collect();
            bail!("materials \"{other}\" and \"{name}\" both pin the byte {}; free: {} ..", def.id, free.join(", "));
        }
        taken[def.id as usize] = Some(name);
        table.try_set(def.id, name, def.material())?;
    }
    Ok(table)
}

/// The byte of the material of this name.
pub fn material_id(table: &MaterialRegistry, name: &str) -> Option<u8> {
    table.id(name).filter(|&id| id != 0)
}

/// A kind of body there is to spawn: a shape of one material. (What a
/// crate is, not a crate standing somewhere.)
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct BodyDef {
    pub shape: Shape,
    /// One of the scene's materials, by name.
    pub material: String,
}

/// In voxels.
#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq)]
pub enum Shape {
    /// A full box: x, y, z.
    Box(u32, u32, u32),
    /// A ball of this radius.
    Ball(f32),
}

impl Part for BodyDef {
    const NAME: &'static str = "body";
}

impl BodyDef {
    /// As the simulation reads one.
    pub fn def(&self) -> voxel_sim::data::BodyDef {
        voxel_sim::data::BodyDef {
            shape: match self.shape {
                Shape::Box(x, y, z) => voxel_sim::data::ShapeDef::Box(x, y, z),
                Shape::Ball(radius) => voxel_sim::data::ShapeDef::Ball(radius),
            },
            material: self.material.clone(),
        }
    }
}

/// A part a material plays in the scene, said by the scene and not found
/// by looking: "sheet-liquid" is what the liquid that lies in sheets is.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct RoleDef {
    /// One of the scene's materials, by name.
    pub material: String,
}

impl Part for RoleDef {
    const NAME: &'static str = "role";
}

/// The role of the liquid that lies in sheets: what a pour, a spring and
/// a lake let out are made of.
pub const SHEET_LIQUID: &str = "sheet-liquid";

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
#[serde(default, deny_unknown_fields)]
pub struct Sun {
    pub azimuth_deg: f32,
    pub elevation_deg: f32,
    /// Its angular radius, radians (the real sun's is 0.0047; larger
    /// softens shadows).
    pub radius: f32,
    pub intensity: f32,
}

impl Default for Sun {
    fn default() -> Self {
        Self { azimuth_deg: 125.0, elevation_deg: 34.0, radius: 0.012, intensity: 1.75 }
    }
}

impl Part for Sun {
    const NAME: &'static str = "Sun";
    fn blank() -> Option<Self> {
        Some(Self::default())
    }
}

/// Localised mist. Centre and radii in world metres. Extinction at
/// the centre in inverse metres. A zero density disables the bank.
#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct Mist {
    pub center_m: [f64; 3],
    pub radii_m: [f32; 3],
    pub extinction: f32,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
#[serde(default, deny_unknown_fields)]
pub struct Air {
    /// Haze at 800 m, 1/m.
    pub haze: f32,
    pub haze_height_m: f32,
    pub mist: Option<Mist>,
    /// High cloud cover in [0, 1]. A backdrop replaces the sky.
    pub cirrus: f32,
    /// World XZ coordinates of this scene's origin in the weather field.
    pub cirrus_offset_m: [f32; 2],
    /// Average diffuse reflectance below the horizon in linear RGB.
    pub ground_albedo: [f32; 3],
    /// Linear RGB gain of the diffuse environment, after ground reflection.
    pub ambient_gain: [f32; 3],
    /// Linear RGB multiplier on the clear zenith, fading out at the horizon.
    pub sky_tint: [f32; 3],
    /// None uses the atmosphere. A colour replaces it in every direction.
    pub backdrop: Option<[f32; 3]>,
    /// Diffuse light in a scene without an atmosphere.
    pub ambient: [f32; 3],
    pub stars: f32,
    pub star_seed: u32,
}

impl Default for Air {
    fn default() -> Self {
        Self {
            haze: 1.1e-5, haze_height_m: 1400.0, mist: None, backdrop: None,
            cirrus: 0., cirrus_offset_m: [0.; 2],
            ground_albedo: Environment::default().ground_albedo.to_array(),
            ambient_gain: [1.; 3], sky_tint: [1.; 3],
            ambient: [0.12, 0.14, 0.19], stars: 0., star_seed: 0,
        }
    }
}

impl Part for Air {
    const NAME: &'static str = "Air";
    fn blank() -> Option<Self> {
        Some(Self::default())
    }
}

/// What the engine takes a sun, the air and a view's exposure for.
pub fn environment(sun: &Sun, air: &Air, view: &View) -> Environment {
    Environment {
        // (the engine's own reckoning of where the sun stands)
        sun_dir: Environment::with_sun_angles(sun.azimuth_deg, sun.elevation_deg).sun_dir,
        sun_radius: sun.radius,
        sun_intensity: sun.intensity,
        haze: air.haze,
        haze_height: air.haze_height_m,
        mist: air.mist.map(|m| voxel_engine::atmosphere::MistBank {
            center: m.center_m.into(),
            radii: m.radii_m.into(),
            extinction: m.extinction,
        }),
        cirrus: air.cirrus.clamp(0., 1.),
        cirrus_offset_m: air.cirrus_offset_m,
        ground_albedo: air.ground_albedo.map(|v| v.clamp(0., 1.)).into(),
        ambient_gain: air.ambient_gain.map(|v| v.max(0.)).into(),
        sky_tint: air.sky_tint.map(|v| v.max(0.)).into(),
        exposure: view.exposure,
        backdrop: air.backdrop.map(|color| voxel_engine::atmosphere::Backdrop {
            color: color.map(|c| c.max(0.)).into(),
            ambient: air.ambient.map(|c| c.max(0.)).into(),
            stars: air.stars.max(0.),
            seed: air.star_seed,
        }),
    }
}

/// Where a thing is: metres, y up, and turned by so many degrees - in
/// the world's own space, or, of a thing that has a parent, in its
/// parent's: from where the parent is, turned as the parent is turned
/// (`world.rs` reckons where that is in the world).
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
#[serde(default, deny_unknown_fields)]
pub struct Transform {
    pub at: [f64; 3],
    pub rot: Rot,
    pub scale: f32,
}

/// A turn. In degrees where it can be, so that an angle a person wrote
/// is the angle that is read: yaw from +x towards +z about the upright,
/// then pitch upward - how a camera says where it looks. Any other turn
/// is four numbers (x, y, z, w).
#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Default)]
pub enum Rot {
    #[default]
    None,
    Yaw(f32),
    YawPitch(f32, f32),
    Quat(f32, f32, f32, f32),
}

impl Rot {
    /// Yaw and pitch, degrees: as written, where it was written in them;
    /// else where the turn takes what looked along +x to be looking.
    pub fn yaw_pitch(self) -> (f32, f32) {
        match self {
            Rot::None => (0.0, 0.0),
            Rot::Yaw(yaw) => (yaw, 0.0),
            Rot::YawPitch(yaw, pitch) => (yaw, pitch),
            Rot::Quat(..) => yaw_pitch_of(self.quat()),
        }
    }

    /// As one turn. What stands unturned looks along +x with +y up and
    /// +z to its right, as a camera at no yaw and no pitch does.
    pub fn quat(self) -> glam::Quat {
        match self {
            Rot::None => glam::Quat::IDENTITY,
            // (yaw runs from +x towards +z, which about +y is the
            // negative way round)
            Rot::Yaw(yaw) => glam::Quat::from_rotation_y(-yaw.to_radians()),
            Rot::YawPitch(yaw, pitch) => glam::Quat::from_rotation_y(-yaw.to_radians()) * glam::Quat::from_rotation_z(pitch.to_radians()),
            Rot::Quat(x, y, z, w) => glam::Quat::from_xyzw(x, y, z, w).normalize(),
        }
    }
}

/// Which way a turn leaves what looked along +x looking: yaw and pitch,
/// degrees. (What it does about that line - a roll - a camera has not.)
pub fn yaw_pitch_of(turn: glam::Quat) -> (f32, f32) {
    let ahead = turn * glam::Vec3::X;
    (ahead.z.atan2(ahead.x).to_degrees(), ahead.y.clamp(-1.0, 1.0).asin().to_degrees())
}

impl Default for Transform {
    fn default() -> Self {
        Self { at: [0.0; 3], rot: Rot::None, scale: 1.0 }
    }
}

impl Part for Transform {
    const NAME: &'static str = "Transform";
    fn blank() -> Option<Self> {
        Some(Self::default())
    }
}

/// A camera standing where its entity is.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
#[serde(default, deny_unknown_fields)]
pub struct View {
    pub fov_deg: f32,
    pub exposure: f32,
}

impl Default for View {
    fn default() -> Self {
        Self { fov_deg: 60.0, exposure: 1.0 }
    }
}

impl Part for View {
    const NAME: &'static str = "View";
    fn blank() -> Option<Self> {
        Some(Self::default())
    }
}

/// Where a session starts: the view it is on.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Default)]
#[serde(deny_unknown_fields)]
pub struct Spawn {}

impl Part for Spawn {
    const NAME: &'static str = "Spawn";
    fn blank() -> Option<Self> {
        Some(Self::default())
    }
}

/// A stop of a scene's guided tour: a view worth showing, and what to
/// say of it. Its entity's `Transform` and `View` are where the camera
/// stands and how it looks.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Default)]
#[serde(default, deny_unknown_fields)]
pub struct Tour {
    /// Where it comes among the stops: least first.
    pub order: u32,
    /// How long the camera stays, seconds, and how it moves meanwhile:
    /// forward (metres a second - keeping its height over the ground, if
    /// it is on foot) and turning (degrees a second).
    pub stay_s: f32,
    pub walk_m_s: f32,
    pub turn_deg_s: f32,
    pub on_foot: bool,
    pub caption: String,
}

impl Part for Tour {
    const NAME: &'static str = "Tour";
    fn blank() -> Option<Self> {
        Some(Self::default())
    }
}

/// A stop of the tour as whoever plays it takes it: where the camera
/// stands (metres) and how it looks (degrees), reckoned from its entity.
#[derive(Clone, Debug, PartialEq)]
pub struct TourStop {
    pub caption: String,
    pub pos: [f64; 3],
    pub yaw_deg: f32,
    pub pitch_deg: f32,
    pub stay_s: f32,
    pub walk_m_s: f32,
    pub turn_deg_s: f32,
    pub on_foot: bool,
}

/// A kind of soft thing: the body its pieces are (one of the scene's
/// `body` rows, by name), and how its points and the links between them
/// behave. A number left out is the simulation's own.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
#[serde(default, deny_unknown_fields)]
pub struct SoftDef {
    pub piece: String,
    pub mass: f32,
    pub stretch: f32,
    pub shear: f32,
    pub bend: f32,
    pub damping: f32,
    pub friction: f32,
}

impl Default for SoftDef {
    fn default() -> Self {
        // (every field named, both ways: one added to the simulation's
        // is asked of this kind by the compiler)
        let voxel_sim::data::SoftDef { piece, mass, stretch, shear, bend, damping, friction } = voxel_sim::data::SoftDef::default();
        Self { piece, mass, stretch, shear, bend, damping, friction }
    }
}

impl Part for SoftDef {
    const NAME: &'static str = "soft";
    fn blank() -> Option<Self> {
        Some(Self::default())
    }
}

impl SoftDef {
    /// As the simulation reads one.
    pub fn def(&self) -> voxel_sim::data::SoftDef {
        voxel_sim::data::SoftDef {
            piece: self.piece.clone(),
            mass: self.mass,
            stretch: self.stretch,
            shear: self.shear,
            bend: self.bend,
            damping: self.damping,
            friction: self.friction,
        }
    }
}

/// A kind of gas: how it rises, spreads and is lost, and what it looks
/// like (voxel-sim, `gas`, says what each number is). A number left out
/// is the simulation's own.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
#[serde(default, deny_unknown_fields)]
pub struct GasDef {
    pub rise: f32,
    pub settle: f32,
    pub spread: f32,
    pub press: f32,
    pub swirl: f32,
    pub fade: f32,
    pub gone: f32,
    pub cool: f32,
    pub drift: f32,
    pub colour: [f32; 3],
    pub thick: f32,
}

impl Default for GasDef {
    fn default() -> Self {
        let voxel_sim::gas::GasKind { rise, settle, spread, press, swirl, fade, gone, cool, drift, colour, thick } = voxel_sim::gas::GasKind::default();
        Self { rise, settle, spread, press, swirl, fade, gone, cool, drift, colour, thick }
    }
}

impl Part for GasDef {
    const NAME: &'static str = "gas";
    fn blank() -> Option<Self> {
        Some(Self::default())
    }
}

impl GasDef {
    /// As the simulation has one.
    pub fn kind(&self) -> voxel_sim::gas::GasKind {
        voxel_sim::gas::GasKind {
            rise: self.rise,
            settle: self.settle,
            spread: self.spread,
            press: self.press,
            swirl: self.swirl,
            fade: self.fade,
            gone: self.gone,
            cool: self.cool,
            drift: self.drift,
            colour: self.colour,
            thick: self.thick,
        }
    }
}

/// What the engine's kinds that are no voxel are registered with, and
/// what each of the first ones costs to change. (Apart from `builtin.rs`,
/// whose text is the fingerprint of the worlds `core:flat` makes: nothing
/// here decides a voxel.)
pub(crate) fn register(reg: &mut Registry) {
    // The world's frame, a layer of its voxels and a material decide what
    // the voxels are: changed, the world is opened again. (A material's
    // albedo and its flags are baked into a built tree, and are in the
    // key a built world is kept under.) What a material is to a body is
    // the simulation's alone.
    reg.part::<Placed>().cost = Cost::Boxes;
    reg.def_kind_mut(ModelDef::NAME).unwrap().cost = Cost::Boxes;
    for name in [WorldDef::NAME, LayerDef::NAME, MaterialDef::NAME] {
        reg.def_kind_mut(name).expect("registered with the engine's own").cost = Cost::World;
    }
    let material = reg.def_kind_mut(MaterialDef::NAME).expect("registered with the engine's own");
    material.field_cost = &[("matter", Cost::Sim), ("emission", Cost::Reupload), ("finish", Cost::Reupload), ("relief", Cost::Reupload)];
    // There is one sun in the sky and one air, and a session starts in
    // one place. The clouds are worked out for where the sun stands.
    let sun = reg.part_kind_mut(Sun::NAME).expect("registered with the engine's own");
    sun.most = Some(1);
    sun.cost = Cost::CloudBake;
    reg.part_kind_mut(Air::NAME).expect("registered with the engine's own").most = Some(1);
    reg.part_kind_mut(Spawn::NAME).expect("registered with the engine's own").most = Some(1);
    reg.part::<Tour>();
    let soft = reg.def::<SoftDef>();
    soft.cost = Cost::Sim;
    soft.refs = Some(|fields, say| {
        if let Ok(row) = fields.to::<SoftDef>() {
            say(RefTo::Def { kind: BodyDef::NAME, name: &row.piece });
        }
    });
    reg.def::<GasDef>().cost = Cost::Sim;
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A kind's defaults are the engine's: a scene that says nothing of
    /// its sun or its air is lit as the engine lights one that says
    /// nothing.
    #[test]
    fn the_kinds_defaults_are_the_engines() {
        let (ours, theirs) = (environment(&Sun::default(), &Air::default(), &View::default()), Environment::default());
        let bits = |e: &Environment| {
            [e.sun_dir.x, e.sun_dir.y, e.sun_dir.z, e.sun_radius, e.sun_intensity, e.haze, e.haze_height, e.exposure].map(f32::to_bits)
        };
        assert_eq!(bits(&ours), bits(&theirs));
    }

    /// Every kind's default written out and read back is itself, and
    /// written as nothing but `()` it is itself again.
    #[test]
    fn every_kinds_default_goes_round() {
        fn round<T: Part + Default + PartialEq + std::fmt::Debug>() {
            let fields = Fields::of(&T::default()).unwrap();
            assert_eq!(fields.to::<T>().unwrap(), T::default(), "{}", T::NAME);
            assert_eq!(Fields::default().to::<T>().unwrap(), T::default(), "{}", T::NAME);
        }
        round::<WorldDef>();
        round::<Sun>();
        round::<Air>();
        round::<Transform>();
        round::<View>();
        round::<Spawn>();
        // (the two that have no default: a layer and a material say what they are)
        let layer = LayerDef { is: LayerIs::Generator { kind: "core:flat".into(), with: crate::file::raw("(top_m: 1.0)").unwrap() } };
        assert_eq!(Fields::of(&layer).unwrap().to::<LayerDef>().unwrap(), layer);
        let water = MaterialDef { id: 4, finish: None, relief: None, look: Look::Clear { scatter: [0.03, 0.12, 0.13], absorb: [1.0, 0.2, 0.15], f0: 0.02, waves: 0. }, sways: false, emission: 0., matter: None };
        assert_eq!(Fields::of(&water).unwrap().to::<MaterialDef>().unwrap(), water);
        // (what it is to a body is written bare, and left out is not said)
        assert!(Fields::of(&water).unwrap().get("matter").is_none());
        let oak = MaterialDef { matter: Some(Matter::Solid { density: 700.0, friction: 0.55, restitution: 0.1 }), ..water.clone() };
        assert_eq!(Fields::of(&oak).unwrap().get("matter").unwrap().get_ron(), "Solid(density: 700.0, friction: 0.55, restitution: 0.1)");
        assert_eq!(Fields::of(&oak).unwrap().to::<MaterialDef>().unwrap(), oak);
        let a_crate = BodyDef { shape: Shape::Box(12, 12, 12), material: "oak".into() };
        assert_eq!(Fields::of(&a_crate).unwrap().to::<BodyDef>().unwrap(), a_crate);
        let role = RoleDef { material: "water".into() };
        assert_eq!(Fields::of(&role).unwrap().to::<RoleDef>().unwrap(), role);
    }

    /// What a material is to a body, as a file says it and as the
    /// simulation has it: a number left out is the simulation's own.
    #[test]
    fn what_a_material_is_to_a_body() {
        use voxel_sim::voxels::Phase;
        let read = |text: &str| ron::from_str::<Fields>(text).unwrap().to::<MaterialDef>().unwrap().matter.map(|m| m.matter());
        let look = "look: Solid(albedo: (0.2, 0.2, 0.2))";
        assert!(read(&format!("(id: 1, {look})")).is_none());
        let own = voxel_sim::physics::Matter::default();
        let stone = read(&format!("(id: 1, {look}, matter: Solid(density: 2600.0, friction: 0.8, restitution: 0.08))")).unwrap();
        assert_eq!((stone.phase, stone.density, stone.friction, stone.restitution), (Phase::Solid, 2600.0, 0.8, 0.08));
        let light = read(&format!("(id: 1, {look}, matter: Solid(density: 300.0))")).unwrap();
        assert_eq!((light.phase, light.density, light.friction, light.restitution), (Phase::Solid, 300.0, own.friction, own.restitution));
        let oil = read(&format!("(id: 1, {look}, matter: Liquid(density: 900.0))")).unwrap();
        assert_eq!((oil.phase, oil.density), (Phase::Liquid, 900.0));
        assert_eq!(read(&format!("(id: 1, {look}, matter: Liquid())")).unwrap().density, 1000.0);
        let leaf = read(&format!("(id: 1, {look}, matter: Nothing)")).unwrap();
        assert_eq!((leaf.phase, leaf.density), (Phase::Nothing, own.density));
        // (written as an Option it is not read: there is one way to say it)
        assert!(ron::from_str::<Fields>(&format!("(id: 1, {look}, matter: Some(Nothing))")).unwrap().to::<MaterialDef>().is_err());
    }

    #[test]
    fn aggregate_round_trips_and_reaches_the_device() {
        let row: MaterialDef = ron::from_str(
            "(id: 1, look: Solid(albedo: (0.4, 0.2, 0.1)), finish: (roughness: 0.9, f0: 0.03),
              relief: (pattern: Aggregate, size_m: (0.115, 0.1), strength: 0.84))"
        ).unwrap();
        let round: MaterialDef = ron::from_str(&ron::to_string(&row).unwrap()).unwrap();
        let surface = round.material();
        let relief = surface.relief.unwrap();
        assert_eq!(relief.pattern, voxel_engine::material::Pattern::Aggregate);
        assert_eq!(relief.size_m, [0.115, 0.1]);
        let mut r = MaterialRegistry::new();
        r.try_set(1, "gravel", surface).unwrap();
        let bytes = &r.gpu_bytes()[48..96];
        let flags = u32::from_ne_bytes(bytes[28..32].try_into().unwrap());
        assert_eq!((flags >> 6) & 15, 9);
        assert_eq!(f32::from_ne_bytes(bytes[40..44].try_into().unwrap()), 0.84);
    }

    #[test]
    fn contour_edits_round_trip_and_require_a_finished_wall() {
        let wall: MaterialDef = ron::from_str(
            "(id: 2, look: Planar(contour: true, albedo: (0.6, 0.5, 0.4)))"
        ).unwrap();
        let restored: MaterialDef = ron::from_str(&ron::to_string(&wall).unwrap()).unwrap();
        let mut m = restored.material();
        assert!(m.contour);
        let mut r = MaterialRegistry::new();
        assert!(r.try_set(2, "wall", m).is_err());
        m = m.finished(0.85, 0.04);
        r.try_set(2, "wall", m).unwrap();
        let contoured = r.gpu_bytes().to_vec();
        m.contour = false;
        r.try_set(2, "wall", m).unwrap();
        assert_ne!(contoured, r.gpu_bytes());
    }

    #[test]
    fn planar_is_an_opt_in_opaque_surface_with_a_distinct_device_flag() {
        let read = |look: &str| {
            let text = format!("(id: 1, look: {look}(albedo: (0.4, 0.2, 0.1), drift: 0.12))");
            let def = ron::from_str::<Fields>(&text).unwrap().to::<MaterialDef>().unwrap();
            let round = ron::from_str::<MaterialDef>(&ron::to_string(&def).unwrap()).unwrap();
            round.material()
        };
        let wall = read("Planar");
        let block = read("Hard");
        assert!(wall.planar && wall.hard_faces && !wall.transparent);
        assert!(block.hard_faces && !block.planar);
        assert_eq!(wall.albedo, block.albedo);
        assert_eq!(wall.macro_variation, block.macro_variation);
        let mut r = MaterialRegistry::new();
        r.try_set(1, "wall", wall).unwrap();
        let before = r.gpu_bytes().to_vec();
        r.try_set(1, "wall", block).unwrap();
        assert_eq!(before.len(), 2 * 48);
        assert_ne!(before, r.gpu_bytes());
    }

    #[test]
    fn water_motion_is_opt_in_and_limited_to_the_unit_interval() {
        let read = |waves: &str| {
            let text = format!("(id: 3, look: Clear(scatter: (0.1, 0.1, 0.1), absorb: (0.3, 0.9, 2.), f0: 0.026{waves}))");
            ron::from_str::<MaterialDef>(&text).unwrap().material()
        };
        let mut r = voxel_engine::material::MaterialRegistry::new();
        let still = read("");
        assert_eq!(still.waves, 0.0);
        assert!(!still.hard_faces);
        let pane = ron::from_str::<MaterialDef>(
            "(id: 3, look: Clear(scatter: (0.1,0.1,0.2), absorb: (0.4,0.2,0.1), f0:0.03), matter:Solid())",
        ).unwrap().material();
        assert!(pane.transparent && pane.hard_faces);
        r.try_set(3, "water", read(", waves: 0.4")).unwrap();
        let bytes = r.gpu_bytes().to_owned();
        assert_eq!(bytes.len(), 4 * 48);
        assert!(r.is_transparent(3));
        assert!(r.try_set(3, "water", read(", waves: 1.1")).is_err());
        assert_eq!(r.gpu_bytes(), bytes);
        r.try_set(3, "water", still).unwrap();
        assert_ne!(r.gpu_bytes(), bytes);
    }

    #[test]
    fn a_table_of_materials() {
        let rows: Table<Fields> = ron::from_str(
            r#"{
                "turf":  (id: 1, look: Foliage(albedo: (0.11, 0.18, 0.05), vary: 0.30, drift: 0.30)),
                "water": (id: 4, look: Clear(scatter: (0.03, 0.12, 0.13), absorb: (1.0, 0.2, 0.15), f0: 0.02)),
                "bloom": (id: 2, look: Foliage(albedo: (0.8, 0.6, 0.1)), sways: true),
            }"#,
        )
        .unwrap();
        let table = material_table(&rows).unwrap();
        // as the engine's own constructors make them
        let mut direct = MaterialRegistry::new();
        direct.set(1, "turf", Material::foliage([0.11, 0.18, 0.05], 0.30, 0.30));
        direct.set(4, "water", Material::clear([0.03, 0.12, 0.13], [1.0, 0.2, 0.15], 0.02));
        direct.set(2, "bloom", Material::foliage([0.8, 0.6, 0.1], 0.0, 0.0).swaying());
        assert_eq!(table.gpu_bytes(), direct.gpu_bytes());
        assert_eq!((material_id(&table, "water"), material_id(&table, "bloom"), material_id(&table, "oak")), (Some(4), Some(2), None));

        assert_eq!(material_id(&table, ""), None);
        assert_eq!(material_id(&table, "air"), None);
        let reserved: Table<Fields> =
            ron::from_str(r#"{ "air": (id: 3, look: Solid(albedo: (0.0, 0.0, 0.0))) }"#).unwrap();
        assert!(material_table(&reserved).err().unwrap().to_string().contains("already belongs to id 0"));
        let twice: Table<Fields> =
            ron::from_str(r#"{ "a": (id: 3, look: Solid(albedo: (1.0, 1.0, 1.0))), "b": (id: 3, look: Solid(albedo: (0.0, 0.0, 0.0))) }"#).unwrap();
        let said = material_table(&twice).err().unwrap().to_string();
        assert!(said.contains("\"a\" and \"b\"") && said.contains("free: 1, 2, 4"), "{said}");
        let unpinned: Table<Fields> = ron::from_str(r#"{ "a": (look: Solid(albedo: (1.0, 1.0, 1.0))) }"#).unwrap();
        assert!(material_table(&unpinned).is_err());
    }
}
