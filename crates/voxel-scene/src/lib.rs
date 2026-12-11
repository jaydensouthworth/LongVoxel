//! Scenes as files: what a scene is on disk, how one is opened, and how
//! one is changed and written back.
//!
//! A scene is a folder of text layer files, weakest first (`file.rs`).
//! Opened, they are a [`Stack`]; composed, a [`Stage`] - flat, checked,
//! and the truth everything that runs is derived from (`stack.rs`). What
//! a file names - a generator, a maker of layers, a kind of part - is
//! whatever was registered under that name ([`Registry`]); the engine's
//! own are the pack "core" (`builtin.rs`) and its kinds (`kinds.rs`,
//! `effects.rs`), a game adds its own beside them.
//!
//! A [`Scene`] is the stage with everything made of it: the engine's
//! values - a material table, an environment, the effects, a place to
//! start, the trees - a world of entities, one a row (`world.rs`), and
//! the simulation its `sim` table names (`sim.rs`). It is changed through
//! one call ([`Scene::apply`], `change.rs`), which writes a [`Change`]
//! into a layer, makes again what the change touched, and hands back
//! what undoes it; and written back by another ([`Scene::save`],
//! `write.rs`), in one spelling whoever wrote the files. Layers that say
//! where they are come and go as they are near (`place.rs`).
//!
//! The only crate that knows a text format. No GPU: everything in it can
//! be tested without one.
//!
//! Where it stands (docs/design/scene-and-entities.md, steps 2, 3 and
//! 6): the test scene is still opened through a file with every part of
//! it made by its own code; a second scene is made of nothing but the
//! engine's. No sessions or saves, no placed models, no stored edits:
//! the voxel stack is one generator.

pub mod builtin;
pub mod change;
pub mod effects;
pub mod file;
pub mod key;
pub mod kinds;
pub mod mirror;
pub mod place;
pub mod project;
pub mod registry;
pub mod scene;
pub mod session;
pub mod sim;
pub mod stack;
#[cfg(test)]
mod tests;
pub mod text;
pub mod world;
pub mod write;

pub use change::{Change, Restore, Target};
pub use file::{Fields, IdText, Layer, LayerRef, Over, OverRec, Record, Role, Table};
// (text kept as written: what registered code is handed its parameters as)
pub use ron::value::RawValue;
pub use place::{Place, PlaceHead};
pub use project::Project;
pub use registry::{Build, Changed, Class, CodeInfo, Cost, Ground, Home, Kind, MadeLayer, Part, Prebuilt, RefTo, Registry, SimBuild, TagAsk, Terrain, Tree};
pub use scene::{Built, OpenOptions, Row, Scene, Start};
pub use sim::Simulation;
pub use session::SimMode;
pub use stack::{Note, Opened, Overrides, Stack, Stage, Waiting};
// (what a thing is called in a world of entities, and the store itself:
// handed on, so that whoever reads a scene's world names one crate)
pub use voxel_ecs::ecs::{Entity, World as Entities};
pub use voxel_ecs::id::{Id, Name, Parent};
pub use world::{Bounds, Off, Tags, WorldTransform};
