//! The engine's own entity-component store, and the frame systems are
//! run in. A crate by itself, leaning on nothing but the standard
//! library, because more than one part of the engine is to keep a world
//! in it: the simulation on its thread (`voxel-sim`, which hands the
//! first two modules on under the names they have always had there),
//! and a scene, for what is in it.
//!
//! - [`ecs`]: entities, their components, resources, and what is put off
//!   until nothing of the world is held;
//! - [`query`]: every entity that has several kinds of component at
//!   once, with all of them in hand (also under `ecs`, where a world's
//!   users look);
//! - [`group`]: kinds of component the world keeps packed in one order,
//!   to be taken as slices that match row for row;
//! - [`link`]: components that name other entities, kept true when one
//!   of those is despawned;
//! - [`app`]: a world with the systems run on it, in a set order, a step
//!   at a time;
//! - [`id`]: what a thing is called outside its world - in a file, in a
//!   save, in what one world tells another - and how a world finds its
//!   entity by that.

pub mod app;
pub mod ecs;
pub mod group;
pub mod id;
pub mod link;
pub mod query;
