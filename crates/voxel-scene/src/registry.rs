//! What a scene's files may name: kinds, and code.
//!
//! A file says `Generator(kind: "core:flat", with: (..))`; what that is,
//! is whatever was registered under the name before the file was opened.
//! The engine registers its own ([`Registry::core`]); a game adds its
//! pack beside them. Names are chosen by whoever registers (`pack:what`),
//! never a Rust path, so code can move without a file changing.

use crate::file::{Fields, Layer};
use crate::kinds::material_id;
use crate::world::{Bounds, WorldTransform};
use voxel_ecs::ecs::Entity;
use anyhow::{anyhow, Result};
use ron::value::RawValue;
use serde::de::DeserializeOwned;
use serde::Serialize;
use std::any::Any;
use std::collections::BTreeMap;
use std::sync::{Arc, Mutex};
use voxel_engine::edit::Edited;
use voxel_engine::effects::Effects;
use voxel_engine::material::MaterialRegistry;
use voxel_engine::source::{Prefab, VoxelSource};
use voxel_sim::app::Sim;
use voxel_sim::data::{BodyLibrary, PhysicsDefs};
use voxel_sim::gas::GasKind;
use voxel_sim::physics::Matters;

/// A kind of row: a part of an entity (`Sun`, `Transform`) or a kind of
/// definition (`material`, `layer`). Its name is its author's choice and
/// is what files write.
pub trait Part: Serialize + DeserializeOwned + Clone + Send + 'static {
    const NAME: &'static str;
    /// Raised by its author when a row of it is written otherwise than
    /// it was: a file says which version its rows are in (`kinds`, in its
    /// header), and an older one is read through [`Kind::migrate`].
    const VERSION: u32 = 1;

    /// The row that says nothing: every field at what it is when a file
    /// leaves it out. None for a kind whose rows have to say what they
    /// are - a material its look, a layer of voxels what makes it - and
    /// have no such row.
    ///
    /// (A method, where a bound of `Default` on the trait would have
    /// asked those kinds for a row that is none: a material with no
    /// look, which every reader after would have to refuse again.)
    fn blank() -> Option<Self> {
        None
    }
}

/// Which files a kind's rows are written to.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Class {
    /// Whoever makes the scene writes it: any layer's.
    Authored,
    /// What a session comes to: a save's alone. (There is no save yet,
    /// so such a part is written nowhere.)
    Saved,
    /// Worked out as the scene runs, and written by nothing.
    Never,
}

/// Who holds a kind's rows while a scene is open.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Home {
    /// The scene's own world of entities: a component there
    /// (`world.rs`).
    Main,
    /// The simulation's world, on its thread: mirrored into it by id.
    Sim,
    /// The voxel world.
    Voxels,
    /// A definition: a row of a table, no entity's.
    Def,
}

/// What has to be done again when a row of a kind changes: what
/// [`crate::Scene::drain`] tells whoever runs the scene. In the order of
/// what each costs.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Cost {
    Nothing,
    /// The scene's effects are made again from its rows (they are, when
    /// the change is made: `Scene::effects_version` moves).
    Effects,
    /// Spatial audio sources or clip assignments changed.
    Audio,
    /// Only the authored event points changed. Geometry, poses, and
    /// formation routes can stay resident.
    Markers,
    /// A table goes to the graphics card again.
    Reupload,
    /// An animation rig or the geometry of one of its bones changed.
    Rig,
    /// A formation's slots, transform, playback or route changed.
    /// The referenced rig and materials can still be shared.
    Formation,
    /// A triangle mesh definition changed.
    Mesh,
    /// The clouds are worked out again, between two frames: for a cloud
    /// that changed, or for the sun moved.
    CloudBake,
    /// Boxes of the voxel world are built again.
    Boxes,
    /// The simulation is told, or made again.
    Sim,
    /// The voxel world is opened again.
    World,
}

/// Something a row names: what [`Kind::refs`] lists.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RefTo<'a> {
    /// An entity, by its id.
    Entity(&'a str),
    /// A definition, by its kind and its name.
    Def { kind: &'static str, name: &'a str },
}

/// What is known of a registered kind: what its author says of it
/// (public, and set on what [`Registry::part`] and [`Registry::def`] hand
/// back), and what registering its type made.
#[derive(Clone, Copy)]
pub struct Kind {
    pub name: &'static str,
    pub version: u32,
    pub class: Class,
    pub home: Home,
    /// What a change to a row of it costs - or to one field of it, where
    /// `field_cost` says otherwise for that field.
    pub cost: Cost,
    pub field_cost: &'static [(&'static str, Cost)],
    /// Optional inspector hints. They do not participate in scene
    /// persistence, component validation or the gameplay hot path.
    pub controls: &'static [(&'static str, crate::FieldHint)],
    /// When attaching a component needs an existing asset, ask for its
    /// definition name and construct the initial fields in one edit.
    pub from_asset: Option<crate::ComponentAsset>,
    /// The most of them a scene may have in use: one sun. (More is an
    /// error when the scene is composed. The sizes of the engine's
    /// tables - two clouds, thirty-two effects - are not this: a scene
    /// may hold more than a table does, and is told how many are drawn.)
    pub most: Option<u32>,
    /// A row written in version `from` made one of the next: what a
    /// renamed field is read through. (It may be handed a row that says
    /// only some of its fields: what a layer lays over another.)
    pub migrate: Option<fn(from: u32, &mut Fields) -> Result<()>>,
    /// Every id and every definition's name a row holds.
    pub refs: Option<fn(&Fields, &mut dyn FnMut(RefTo<'_>))>,
    /// Runtime files used by a game-defined asset. Each pair names the
    /// field that supplies the path, and the path relative to that field's
    /// layer. Consulted by asset queries and packaging, outside the game loop.
    pub files: Option<fn(&Fields) -> Result<Vec<(&'static str, std::path::PathBuf)>>>,
    /// Rewrite entity references inside a duplicated branch. Definitions
    /// and references outside the branch keep their original identities.
    pub remap_entities: Option<fn(&mut Fields, &std::collections::HashMap<crate::IdText, crate::IdText>) -> Result<()>>,
    /// The box a row takes up in the world, standing where its entity
    /// does: what it is picked by, and what a gizmo is drawn about.
    pub bounds: Option<fn(&Fields, &WorldTransform) -> Bounds>,
    /// The type's own name, as Rust has it: what the store of entities
    /// knows a component by (`World::kinds_of`).
    pub(crate) type_name: &'static str,
    /// The names of its fields in the order it declares them, if it is
    /// a struct of named fields.
    pub(crate) fields: Option<&'static [&'static str]>,
    /// Do these fields read as the kind?
    pub(crate) check: fn(&Fields) -> Result<()>,
    /// The row that says nothing, every field written out.
    pub(crate) blank: fn() -> Option<Fields>,
    /// A row with every field written out, defaults among them.
    pub(crate) full: fn(&Fields) -> Result<Fields>,
    /// A part read and given to an entity as a component.
    pub(crate) insert: fn(&mut voxel_ecs::ecs::World, Entity, &Fields) -> Result<()>,
}

impl Kind {
    /// What a change to this field of a row costs.
    pub fn cost_of(&self, field: &str) -> Cost {
        self.field_cost.iter().find(|(name, _)| *name == field).map_or(self.cost, |(_, cost)| *cost)
    }

    /// The row that says nothing, every field written out (None: the
    /// kind has no such row).
    pub fn blank(&self) -> Option<Fields> {
        (self.blank)()
    }

    /// The names of its fields, in the order it declares them.
    pub fn fields(&self) -> &'static [&'static str] {
        self.fields.unwrap_or(&[])
    }
}

/// The names of the fields a type reads, in the order it declares them:
/// asked of the type's own `Deserialize`, which hands them over when it
/// asks for a struct. None: it asks for something else.
fn field_names<T: DeserializeOwned>() -> Option<&'static [&'static str]> {
    use serde::de::{self, Visitor};
    struct Asked<'a>(&'a mut Option<&'static [&'static str]>);
    impl<'de> serde::Deserializer<'de> for Asked<'_> {
        type Error = de::value::Error;
        fn deserialize_any<V: Visitor<'de>>(self, _: V) -> Result<V::Value, Self::Error> {
            Err(de::Error::custom("only asked what it reads"))
        }
        fn deserialize_struct<V: Visitor<'de>>(self, _: &'static str, fields: &'static [&'static str], _: V) -> Result<V::Value, Self::Error> {
            *self.0 = Some(fields);
            Err(de::Error::custom("only asked what it reads"))
        }
        serde::forward_to_deserialize_any! {
            bool i8 i16 i32 i64 i128 u8 u16 u32 u64 u128 f32 f64 char str string bytes byte_buf option unit
            unit_struct newtype_struct seq tuple tuple_struct map enum identifier ignored_any
        }
    }
    let mut fields = None;
    let _ = T::deserialize(Asked(&mut fields));
    fields
}

/// A pack of registered code, as a scene's `needs` names it.
#[derive(Clone)]
pub struct CodeInfo {
    /// Raised by its author when what it makes changes on purpose.
    pub version: u32,
    /// A hash of its own source text: for the cache key and nothing else.
    pub fingerprint: u64,
}

/// The tree a generator is asked to answer for: one `layer` row is asked
/// once for the detailed tree and, where the world has a far one, once
/// more for that.
pub struct Tree {
    pub voxel_m: f64,
    /// Where this tree's corner is in the world, metres.
    pub origin_m: [f64; 3],
    pub far: bool,
}

/// What a generator hands back.
pub struct Ground {
    pub source: Arc<dyn VoxelSource + Send + Sync>,
    /// What it can say of its ground without being asked for voxels, if
    /// anything.
    pub terrain: Option<Arc<dyn Terrain>>,
}

/// A generator's ground, asked directly. It must answer without waiting:
/// a frame may ask it.
pub trait Terrain: Any + Send + Sync {
    /// How high the ground is at a place, metres. `step_m`: how finely it
    /// is asked - part of the question, since ground looked at more
    /// coarsely is smoother ground.
    fn height_m(&self, x: f64, z: f64, step_m: f64) -> f64;

    /// Optional estimate of [nodes, material bytes] resident at a typical
    /// detailed camera position for the requested angular resolution. A
    /// distant spawn can need far less. This sizes the streaming pool only,
    /// subject to device limits. Zero leaves sizing to the measured build.
    fn streaming_estimate(&self, _gen_angle: f64) -> [u32; 2] { [0; 2] }
}

/// A layer made by registered code, and with it whatever of the scene
/// that code still makes as engine values rather than as rows.
pub struct MadeLayer {
    pub layer: Layer,
    pub built: Prebuilt,
}

/// Engine values handed over whole, while a part of a scene is still
/// code: nothing of them is in any row, nothing can be changed from a
/// file. A scene whose every part is data hands none.
#[derive(Default, Clone)]
pub struct Prebuilt {
    /// The whole material table (and then the scene has no `material`
    /// rows).
    pub materials: Option<MaterialRegistry>,
    pub effects: Option<Effects>,
    /// The scene's physical side as the simulation's own data has it
    /// (voxel-sim, `data`): what its materials are to a body, by their
    /// names, and the kinds of body, of soft thing and of gas it has.
    /// Rows of the scene say more beside these (a `body`, a material's
    /// `matter`). How the simulation runs is not taken from here: its
    /// rates are the `sim` rows', which a maker that hands this over
    /// writes from it.
    pub physics: Option<PhysicsDefs>,
    /// Whatever else, by its type: what the pack's own code asks back
    /// through [`crate::Scene::content`].
    pub content: Vec<Arc<dyn Any + Send + Sync>>,
}

/// What registered code is handed besides its own parameters.
pub struct Build<'a> {
    /// The scene's materials. (To a maker, which is called before there
    /// is a scene: none.)
    pub materials: &'a MaterialRegistry,
    /// The edge of the blocks models are placed in, voxels (the world
    /// row's; to a maker, 0).
    pub block: i64,
    /// Where the world is to be built around, if whoever opens the scene
    /// has said (`Overrides::anchor`).
    pub anchor: Option<[f64; 3]>,
    pub(crate) content: &'a [Arc<dyn Any + Send + Sync>],
}

impl Build<'_> {
    /// The byte of a material the scene has, by name.
    pub fn material(&self, name: &str) -> Result<u8> {
        material_id(self.materials, name).ok_or_else(|| anyhow!("the scene has no material \"{name}\""))
    }

    /// What a maker of the scene handed over, by its type.
    pub fn content<T: Any + Send + Sync>(&self) -> Option<Arc<T>> {
        content_of(self.content)
    }
}

pub(crate) fn content_of<T: Any + Send + Sync>(bag: &[Arc<dyn Any + Send + Sync>]) -> Option<Arc<T>> {
    bag.iter().find_map(|c| c.clone().downcast::<T>().ok())
}

/// Boxes of the world's voxels that have been changed, left for whoever
/// draws the world to take: each is to be built again.
pub type Changed = Arc<Mutex<Vec<([i64; 3], [i64; 3])>>>;

/// What a subsystem of a simulation is handed besides its own row: the
/// scene the simulation is of, as far as a simulation reads one.
pub struct SimBuild<'a> {
    /// The scene's materials.
    pub materials: &'a MaterialRegistry,
    /// The world, with the voxels changed since over it: what the
    /// simulation reads the world through, and where it writes what it
    /// changes of it.
    pub voxels: &'a Arc<Edited>,
    /// What each material is to a body.
    pub matters: &'a Matters,
    /// The kinds of body and of soft thing there are.
    pub library: &'a BodyLibrary,
    /// The kinds of gas there are, by name.
    pub gases: &'a BTreeMap<String, GasKind>,
    /// Where the boxes of world the simulation changes are to be left.
    pub changed: &'a Changed,
    /// The material of the liquid that lies in sheets, if the scene says
    /// which it is (its "sheet-liquid" role).
    pub sheet_liquid: Option<u8>,
}

/// A registered part of a simulation: where it stands among the others,
/// whether a row reads as its own, and itself.
pub(crate) struct Subsystem {
    pub order: u32,
    pub check: Box<dyn Fn(&Fields) -> Result<()> + Send + Sync>,
    pub add: Box<dyn Fn(&Fields, &mut Sim, &SimBuild) -> Result<()> + Send + Sync>,
}

/// Typed defaults and validation for an editable procedural row.
pub(crate) type ParameterFields = Box<dyn Fn(&RawValue) -> Result<Fields> + Send + Sync>;

pub(crate) struct Generator {
    pub fields: ParameterFields,
    pub key: Box<dyn Fn(&RawValue) -> Result<u64> + Send + Sync>,
    pub make: Box<dyn Fn(&RawValue, &Tree, &Build) -> Result<Ground> + Send + Sync>,
}

type ParameterKey = Box<dyn Fn(&RawValue) -> Result<u64> + Send + Sync>;

pub(crate) struct ModelMaker {
    pub key: ParameterKey,
    make: Box<dyn Fn(&RawValue, &Build) -> Result<Vec<(String, Arc<dyn Prefab>)>> + Send + Sync>,
}

pub(crate) struct Rule {
    pub fields: ParameterFields,
    pub key: ParameterKey,
    pub make: Box<dyn Fn(&RawValue, &Ground, &[Arc<dyn Prefab>], &Build) -> Result<Arc<dyn voxel_engine::place::Placements>> + Send + Sync>,
}

type GeneratorCheck = dyn Fn(&RawValue, &crate::kinds::WorldDef) -> Result<()> + Send + Sync;

type LayerMaker = dyn Fn(&RawValue, &Build, &std::path::Path) -> Result<MadeLayer> + Send + Sync;

/// (It can be copied: an opened scene keeps the one it was read with,
/// to compose its layers again when one of them is changed.)
#[derive(Default, Clone)]
pub struct Registry {
    pub(crate) packs: BTreeMap<&'static str, CodeInfo>,
    pub(crate) generator_packs: std::collections::BTreeSet<&'static str>,
    pub(crate) parts: BTreeMap<&'static str, Kind>,
    pub(crate) sim_parts: BTreeMap<&'static str, Arc<crate::mirror::Adapter>>,
    pub(crate) defs: BTreeMap<&'static str, Kind>,
    /// The order parts were registered in: the order an entity's are
    /// given to it in.
    pub(crate) part_order: Vec<&'static str>,
    /// Names kinds used to have, and what each is called now.
    pub(crate) aliases: BTreeMap<&'static str, &'static str>,
    pub(crate) recipes: BTreeMap<&'static str, crate::SceneRecipe>,
    pub(crate) generators: BTreeMap<&'static str, Arc<Generator>>,
    pub(crate) generator_checks: BTreeMap<&'static str, Arc<GeneratorCheck>>,
    pub(crate) model_makers: BTreeMap<&'static str, Arc<ModelMaker>>,
    pub(crate) rules: BTreeMap<&'static str, Arc<Rule>>,
    pub(crate) makers: BTreeMap<&'static str, Arc<LayerMaker>>,
    pub(crate) maker_inputs: BTreeMap<&'static str, Vec<std::path::PathBuf>>,
    pub(crate) subsystems: BTreeMap<&'static str, Arc<Subsystem>>,
}

/// The pack a registered name is of: what stands before its colon.
pub fn pack_of(name: &str) -> &str {
    name.split(':').next().unwrap_or(name)
}

/// Parameters, as a file wrote them, read as their type: what is left out
/// has the type's default, what the type has not is an error.
fn read<P: DeserializeOwned>(what: &str, with: &RawValue) -> Result<P> {
    with.into_rust::<P>().map_err(|e| anyhow!("{what}: {} in {}", e.code, with.get_ron()))
}

impl Registry {
    /// With the engine's own kinds and code in it.
    pub fn core() -> Registry {
        let mut reg = Registry::default();
        crate::builtin::register(&mut reg);
        crate::array::register(&mut reg);
        crate::recipe::register(&mut reg);
        // (what a simulation is made of decides no voxel: it is registered
        // apart from the file whose text is the fingerprint of the worlds
        // made by the engine's own code - and so are the kinds that are
        // no voxel, and what each of the engine's kinds costs to change)
        crate::sim::register(&mut reg);
        crate::kinds::register(&mut reg);
        crate::effects::register(&mut reg);
        crate::audio::register(&mut reg);
        crate::animation::register(&mut reg);
        crate::crowd::register(&mut reg);
        crate::mesh::register(&mut reg);
        reg.def::<crate::Template>().cost = Cost::Reupload;
        crate::mirror::register(&mut reg);
        crate::inspection::register(&mut reg);
        reg
    }

    /// A pack: what a scene's `needs` asks for.
    pub fn pack(&mut self, name: &'static str, info: CodeInfo) {
        self.packs.insert(name, info);
        self.generator_packs.remove(name);
    }

    /// Register a pack that only adds voxel generators and starter data.
    /// A generator's implementation fingerprint is part of its world's
    /// key. Unused libraries must not invalidate another game's save.
    /// Packs with shared components or simulation code should use pack().
    pub fn generator_pack(&mut self, name: &'static str, info: CodeInfo) {
        self.packs.insert(name, info);
        self.generator_packs.insert(name);
    }

    fn kind<T: Part>(home: Home) -> Kind {
        Kind {
            name: T::NAME,
            version: T::VERSION,
            class: Class::Authored,
            home,
            cost: Cost::Nothing,
            field_cost: &[],
            controls: &[],
            from_asset: None,
            most: None,
            migrate: None,
            refs: None,
            files: None,
            remap_entities: None,
            bounds: None,
            type_name: std::any::type_name::<T>(),
            fields: field_names::<T>(),
            check: |fields| fields.to::<T>().map(|_| ()),
            blank: || T::blank().and_then(|row| Fields::of(&row).ok()),
            full: |fields| Fields::of(&fields.to::<T>()?),
            insert: |world, e, fields| {
                world.insert(e, fields.to::<T>()?);
                Ok(())
            },
        }
    }

    /// A kind of part an entity may carry. What is handed back is the
    /// kind as it is now known, for its author to say more of: what a
    /// change to it costs, how many a scene may have, what it names.
    pub fn part<T: Part>(&mut self) -> &mut Kind {
        if !self.part_order.contains(&T::NAME) {
            self.part_order.push(T::NAME);
        }
        self.parts.insert(T::NAME, Self::kind::<T>(Home::Main));
        self.parts.get_mut(T::NAME).expect("just put in")
    }

    /// A kind of definition.
    pub fn def<T: Part>(&mut self) -> &mut Kind {
        self.defs.insert(T::NAME, Self::kind::<T>(Home::Def));
        self.defs.get_mut(T::NAME).expect("just put in")
    }

    /// A kind that used to be called `old` is called `new`: a file that
    /// says the old name is read as saying the new one, and is written
    /// back with it. (Of a part and of a definition alike.)
    pub fn alias(&mut self, old: &'static str, new: &'static str) {
        self.aliases.insert(old, new);
    }

    /// What a kind is called now: the name itself, unless it is one a
    /// kind used to have.
    pub fn called<'a>(&'a self, name: &'a str) -> &'a str {
        self.aliases.get(name).copied().unwrap_or(name)
    }

    /// Components available to scene tools, including registrations from game packs.
    /// Names are stable across machines and sorted by the serialized component name.
    pub fn part_kinds(&self) -> impl ExactSizeIterator<Item = &Kind> {
        self.parts.values()
    }

    /// What is known of the kind of part registered under this name.
    pub fn part_kind(&self, name: &str) -> Option<&Kind> {
        self.parts.get(name)
    }

    /// What is known of the kind of definition registered under this
    /// name.
    pub fn def_kind(&self, name: &str) -> Option<&Kind> {
        self.defs.get(name)
    }

    /// As [`Registry::part_kind`], to say more of a kind registered by
    /// someone else.
    pub fn part_kind_mut(&mut self, name: &str) -> Option<&mut Kind> {
        self.parts.get_mut(name)
    }

    pub fn def_kind_mut(&mut self, name: &str) -> Option<&mut Kind> {
        self.defs.get_mut(name)
    }

    /// The name a part is registered under, by what Rust calls its type:
    /// what turns the store's list of an entity's components
    /// (`World::kinds_of`) into the names files write.
    pub fn part_of_type(&self, type_name: &str) -> Option<&'static str> {
        self.parts.values().find(|kind| kind.type_name == type_name).map(|kind| kind.name)
    }

    /// A generator of ground. `P`: its parameters, as their own type -
    /// what a `layer` row's `with` is read as, and what the cached
    /// world's key is taken of, defaults filled in (`key.rs`).
    /// A closure can share immutable resources between several scenes in one
    /// project. Every input affecting generated voxels must still be represented
    /// in the serialized parameters or the pack fingerprint for disk caching.
    pub fn generator<P: Serialize + DeserializeOwned + 'static>(
        &mut self, kind: &'static str,
        f: impl Fn(&P, &Tree, &Build) -> Result<Ground> + Send + Sync + 'static,
    ) {
        self.generator_checks.remove(kind);
        self.generators.insert(
            kind,
            Arc::new(Generator {
                fields: Box::new(move |with| Fields::of(&read::<P>(kind, with)?)),
                key: Box::new(move |with| Ok(crate::key::of(&read::<P>(kind, with)?))),
                make: Box::new(move |with, tree, build| f(&read::<P>(kind, with)?, tree, build)),
            }),
        );
    }

    /// Optional inexpensive validation when composing a scene, before
    /// loading trees or dispatching a rebuild. Register after generator().
    /// Input validation need not change the sampling code's fingerprint.
    pub fn validate_generator<P: DeserializeOwned + 'static>(
        &mut self,
        kind: &'static str,
        check: fn(&P, &crate::kinds::WorldDef) -> Result<()>,
    ) {
        self.generator_checks.insert(kind, Arc::new(move |with, world| {
            check(&read::<P>(kind, with)?, world)
        }));
    }

    /// A maker of models: one, or a set whose members it names in an
    /// order that does not change.
    pub fn models<P: Serialize + DeserializeOwned + 'static>(&mut self, by: &'static str, f: fn(&P, &Build) -> Result<Vec<(String, Arc<dyn Prefab>)>>) {
        self.model_makers.insert(by, Arc::new(ModelMaker {
            key: Box::new(move |with| Ok(crate::key::of(&read::<P>(by, with)?))),
            make: Box::new(move |with, build| f(&read::<P>(by, with)?, build)),
        }));
    }

    /// Register a placement rule over a scene's ground and a set of models.
    pub fn rule<P: Serialize + DeserializeOwned + 'static>(
        &mut self,
        kind: &'static str,
        make: fn(&P, &Ground, &[Arc<dyn Prefab>], &Build) -> Result<Arc<dyn voxel_engine::place::Placements>>,
    ) {
        self.versioned_rule(kind, None, make);
    }

    /// Add a rule with a local revision so that changing it invalidates
    /// only those worlds that use it, even inside a large shared pack.
    pub fn versioned_rule<P: Serialize + DeserializeOwned + 'static>(
        &mut self,
        kind: &'static str,
        revision: Option<u64>,
        make: fn(&P, &Ground, &[Arc<dyn Prefab>], &Build) -> Result<Arc<dyn voxel_engine::place::Placements>>,
    ) {
        self.rules.insert(kind, Arc::new(Rule {
            fields: Box::new(move |with| Fields::of(&read::<P>(kind, with)?)),
            key: Box::new(move |with| {
                let value = read::<P>(kind, with)?;
                Ok(match revision {
                    Some(version) => crate::key::of(&(version, value)),
                    None => crate::key::of(&value),
                })
            }),
            make: Box::new(move |with, ground, models, build| make(&read::<P>(kind, with)?, ground, models, build)),
        }));
    }

    /// A maker of layers: what `Made(by: .., with: ..)` in a scene's
    /// `layers` calls when the scene is opened.
    pub fn maker(&mut self, by: &'static str, f: fn(&RawValue, &Build) -> Result<MadeLayer>) {
        self.makers.insert(by, Arc::new(move |with, build, _| f(with, build)));
    }

    /// As `maker`, also passing the directory containing the requesting
    /// layer. A game can load project files without global process state.
    pub fn maker_from(&mut self, by: &'static str, f: fn(&RawValue, &Build, &std::path::Path) -> Result<MadeLayer>) {
        self.makers.insert(by, Arc::new(f));
    }

    /// A project-relative file read by a layer maker. Only scenes using
    /// this maker require the file in their runtime distribution.
    pub fn maker_input(&mut self, by: &'static str, file: impl Into<std::path::PathBuf>) {
        self.maker_inputs.entry(by).or_default().push(file.into());
    }

    /// A part of a simulation: what a row of this name in a scene's `sim`
    /// table switches on. `P`: the row, as its own type. `order`: where
    /// it is added among the others, least first, whatever order a file
    /// names them in - the systems of a step run in the order they were
    /// added, so the order is the engine's to keep and not a file's to
    /// say.
    pub fn subsystem<P: DeserializeOwned + 'static>(&mut self, name: &'static str, order: u32, add: fn(&P, &mut Sim, &SimBuild) -> Result<()>) {
        self.subsystems.insert(
            name,
            Arc::new(Subsystem {
                order,
                check: Box::new(|fields| fields.to::<P>().map(|_| ())),
                add: Box::new(move |fields, sim, build| add(&fields.to::<P>()?, sim, build)),
            }),
        );
    }

    /// The models `by` makes of `with`.
    pub fn make_models(&self, by: &str, with: &RawValue, build: &Build) -> Result<Vec<(String, Arc<dyn Prefab>)>> {
        let maker = self.model_makers.get(by).ok_or_else(|| anyhow!("no maker of models is registered as \"{by}\""))?;
        (maker.make)(with, build)
    }
}
