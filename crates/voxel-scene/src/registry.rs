//! What a scene's files may name: kinds, and code.
//!
//! A file says `Generator(kind: "core:flat", with: (..))`; what that is,
//! is whatever was registered under the name before the file was opened.
//! The engine registers its own ([`Registry::core`]); a game adds its
//! pack beside them. Names are chosen by whoever registers (`pack:what`),
//! never a Rust path, so code can move without a file changing.

use crate::file::{Fields, Layer};
use crate::kinds::material_id;
use crate::stack::Stage;
use anyhow::{anyhow, Result};
use ron::value::RawValue;
use serde::de::DeserializeOwned;
use serde::Serialize;
use std::any::Any;
use std::collections::BTreeMap;
use std::sync::Arc;
use voxel_engine::effects::Effects;
use voxel_engine::material::MaterialRegistry;
use voxel_engine::source::{Prefab, VoxelSource};

/// A kind of row: a part of an entity (`Sun`, `Transform`) or a kind of
/// definition (`material`, `layer`). Its name is its author's choice and
/// is what files write.
pub trait Part: Serialize + DeserializeOwned + Clone + Send + 'static {
    const NAME: &'static str;
    const VERSION: u32 = 1;
}

/// What is known of a registered kind. (What an editor will ask of one -
/// its costs, hints, bounds, references - joins this as it is built.)
pub struct Kind {
    pub name: &'static str,
    pub version: u32,
    /// Do these fields read as the kind?
    pub(crate) check: fn(&Fields) -> Result<()>,
}

/// A pack of registered code, as a scene's `needs` names it.
pub struct CodeInfo {
    /// Raised by its author when what it makes changes on purpose.
    pub version: u32,
    /// A hash of its own source text: for the cache key and nothing else.
    pub fingerprint: u64,
    /// A pack whose worlds were cached before scenes were files says here
    /// what its world was asked for under, as text, so that those files
    /// are still found (`None` from it: not one of those; the new key).
    /// Gone when the pack's cached worlds have been built again under the
    /// new key.
    pub legacy_cache_tag: Option<fn(&Stage, &TagAsk) -> Option<String>>,
}

/// Which built tree a cache tag is asked for.
pub struct TagAsk {
    /// The far tree's (else the detailed one's).
    pub far: bool,
    pub gen_angle: f64,
    /// Where the world is built around, metres.
    pub anchor: [f32; 3],
    /// Where the detailed tree's corner stands in the far one, in the far
    /// tree's voxels (x and z).
    pub far_offset: f64,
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
pub trait Terrain: Send + Sync {
    /// How high the ground is at a place, metres. `step_m`: how finely it
    /// is asked - part of the question, since ground looked at more
    /// coarsely is smoother ground.
    fn height_m(&self, x: f64, z: f64, step_m: f64) -> f64;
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
#[derive(Default)]
pub struct Prebuilt {
    /// The whole material table (and then the scene has no `material`
    /// rows).
    pub materials: Option<MaterialRegistry>,
    pub effects: Option<Effects>,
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
    pub anchor: Option<[f32; 3]>,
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

/// A registered generator: its parameters' key, and itself.
pub(crate) struct Generator {
    pub key: Box<dyn Fn(&RawValue) -> Result<u64> + Send + Sync>,
    pub make: Box<dyn Fn(&RawValue, &Tree, &Build) -> Result<Ground> + Send + Sync>,
}

type ModelMaker = Box<dyn Fn(&RawValue, &Build) -> Result<Vec<(String, Arc<dyn Prefab>)>> + Send + Sync>;

#[derive(Default)]
pub struct Registry {
    pub(crate) packs: BTreeMap<&'static str, CodeInfo>,
    pub(crate) parts: BTreeMap<&'static str, Kind>,
    pub(crate) defs: BTreeMap<&'static str, Kind>,
    pub(crate) generators: BTreeMap<&'static str, Arc<Generator>>,
    pub(crate) model_makers: BTreeMap<&'static str, ModelMaker>,
    pub(crate) makers: BTreeMap<&'static str, fn(&RawValue, &Build) -> Result<MadeLayer>>,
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
        reg
    }

    /// A pack: what a scene's `needs` asks for.
    pub fn pack(&mut self, name: &'static str, info: CodeInfo) {
        self.packs.insert(name, info);
    }

    fn kind<T: Part>() -> Kind {
        Kind { name: T::NAME, version: T::VERSION, check: |fields| fields.to::<T>().map(|_| ()) }
    }

    /// A kind of part an entity may carry.
    pub fn part<T: Part>(&mut self) {
        self.parts.insert(T::NAME, Self::kind::<T>());
    }

    /// A kind of definition.
    pub fn def<T: Part>(&mut self) {
        self.defs.insert(T::NAME, Self::kind::<T>());
    }

    /// A generator of ground. `P`: its parameters, as their own type -
    /// what a `layer` row's `with` is read as, and what the cached
    /// world's key is taken of, defaults filled in (`key.rs`).
    pub fn generator<P: Serialize + DeserializeOwned + 'static>(&mut self, kind: &'static str, f: fn(&P, &Tree, &Build) -> Result<Ground>) {
        self.generators.insert(
            kind,
            Arc::new(Generator {
                key: Box::new(move |with| Ok(crate::key::of(&read::<P>(kind, with)?))),
                make: Box::new(move |with, tree, build| f(&read::<P>(kind, with)?, tree, build)),
            }),
        );
    }

    /// A maker of models: one, or a set whose members it names in an
    /// order that does not change.
    pub fn models<P: DeserializeOwned + 'static>(&mut self, by: &'static str, f: fn(&P, &Build) -> Result<Vec<(String, Arc<dyn Prefab>)>>) {
        self.model_makers.insert(by, Box::new(move |with, build| f(&read::<P>(by, with)?, build)));
    }

    /// A maker of layers: what `Made(by: .., with: ..)` in a scene's
    /// `layers` calls when the scene is opened.
    pub fn maker(&mut self, by: &'static str, f: fn(&RawValue, &Build) -> Result<MadeLayer>) {
        self.makers.insert(by, f);
    }

    /// The models `by` makes of `with`.
    pub fn make_models(&self, by: &str, with: &RawValue, build: &Build) -> Result<Vec<(String, Arc<dyn Prefab>)>> {
        let maker = self.model_makers.get(by).ok_or_else(|| anyhow!("no maker of models is registered as \"{by}\""))?;
        maker(with, build)
    }
}
