//! Scenes as files: what a scene is on disk, and how one is opened.
//!
//! A scene is a folder of text layer files, weakest first (`file.rs`).
//! Opened, they are a [`Stack`]; composed, a [`Stage`] - flat, checked,
//! and the truth everything that runs is derived from (`stack.rs`). What
//! a file names - a generator, a maker of layers, a kind of part - is
//! whatever was registered under that name ([`Registry`]); the engine's
//! own are the pack "core" (`builtin.rs`), a game adds its own beside them.
//! A [`Scene`] is the stage with the engine's values made of it: a
//! material table, an environment, a place to start, the trees - and
//! the simulation its `sim` table names (`sim.rs`).
//!
//! The only crate that knows a text format. No GPU: everything in it can
//! be tested without one.
//!
//! This is the first cut (docs/design/scene-and-entities.md, steps 2 and
//! 3): enough to open the test scene through a file with every part of
//! it still made by its own code, and a second scene made of nothing but
//! the engine's; and to make each one's simulation of what the scene
//! says. No changes, sessions or saves, no entity world, no writer.

pub mod builtin;
pub mod file;
pub mod key;
pub mod kinds;
pub mod project;
pub mod registry;
pub mod scene;
pub mod sim;
pub mod stack;

pub use file::{Fields, IdText, Layer, LayerRef, Over, OverRec, Record, Role, Table};
// (text kept as written: what registered code is handed its parameters as)
pub use ron::value::RawValue;
pub use project::Project;
pub use registry::{Build, Changed, CodeInfo, Ground, Kind, MadeLayer, Part, Prebuilt, Registry, SimBuild, TagAsk, Terrain, Tree};
pub use scene::{Built, OpenOptions, Scene, Start};
pub use sim::Simulation;
pub use stack::{Note, Overrides, Stack, Stage};
