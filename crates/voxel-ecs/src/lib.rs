//! The engine's own entity-component store, and the frame systems are
//! run in. A crate by itself, leaning on nothing but the standard
//! library, because more than one part of the engine is to keep a world
//! in it: the simulation on its thread (`voxel-sim`, which hands these
//! two modules on under the names they have always had there), and a
//! scene, for what is in it.
//!
//! - [`ecs`]: entities, their components, resources, and what is put off
//!   until nothing of the world is held;
//! - [`app`]: a world with the systems run on it, in a set order, a step
//!   at a time.

pub mod app;
pub mod ecs;
