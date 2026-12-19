//! The simulation side of the engine: everything in a scene that has a
//! state of its own and changes it over time.
//!
//! The renderer (`voxel-engine`) draws a world and knows nothing of what
//! is in it. This crate is where a game's things live:
//!
//! - an **ECS** ([`ecs`], the engine's own): entities are ids, what they
//!   are is the components they carry, what happens to them is systems
//!   run in a set order;
//! - a **fixed step** ([`app::Sim`]): its systems run at a set rate
//!   whatever the frame rate is, on a thread of its own
//!   ([`runner`]) that the renderer never waits for - a frame takes the
//!   last finished state and shows a moment between its last two steps;
//! - **definitions as data** ([`data`]): what materials weigh and how they
//!   rub, what bodies there are to spawn, how fast the simulation runs -
//!   read from a file, not written into the engine;
//! - **physics** ([`physics`]) on the voxels themselves: a body is a small
//!   grid of voxels ([`shape`]), and what it collides with is the voxels
//!   of the world as the scene's `VoxelSource` gives them ([`voxels`]) -
//!   the same ones the renderer draws, whatever the camera is looking at;
//! - **rubble** ([`rubble`]): what breaks off the world is a body while it
//!   moves, and world again once it lies still;
//! - **liquids** ([`fluid`]): voxels of the world that run - a lake into
//!   what is dug beside it, what is poured to the lowest place it can
//!   reach;
//! - **liquid in bodies** ([`sheet`]): a lake let out, a river, a valley
//!   filling - a column of liquid to each cell of ground, pushing on its
//!   neighbours, at a cost by the ground covered and not by the depth;
//! - **gases** ([`gas`]): smoke and dust as how much of them there is in
//!   each cell of a grid, rising, spreading and thinning, kept out of
//!   what the world fills;
//! - **what comes loose** ([`fracture`]): a thing that is not the ground
//!   and is no longer joined to it - a tree cut through - is found, for
//!   whoever cut it to let fall.
//!
//! The dependency goes one way: this crate reads the engine's content
//! interface and material table; the engine does not know this crate
//! exists. An application joins the two (it hands the renderer the poses
//! this crate publishes).
//!
//! The ECS and the fixed step are a crate of their own, `voxel-ecs`,
//! which knows nothing of voxels: a scene keeps a world of its own in the
//! same store. They are handed on here under the names they had when
//! they were this crate's, so `voxel_sim::ecs::World` and
//! `voxel_sim::app::Sim` are what they were.

pub use voxel_ecs::{app, ecs};

pub mod animation;
pub mod character;
pub mod data;
pub mod fluid;
pub mod fracture;
pub mod gas;
pub mod joints;
pub mod locomotion;
pub mod navigation;
pub mod physics;
pub mod rubble;
pub mod runner;
pub mod shape;
pub mod sheet;
pub mod soft;
pub mod spatial;
pub mod sweep;
pub mod voxels;

/// Edge of a voxel, metres.
pub const VOXEL_M: f32 = voxel_engine::VOXEL_SIZE_M;

#[cfg(test)]
mod tests;
