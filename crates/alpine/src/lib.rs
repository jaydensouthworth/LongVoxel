//! Terrain, placement rules, and authoring tools for the Alpine sample game.
pub mod author;
mod content;
pub mod effects;
pub mod noise;
pub mod placement;
pub mod terrain;

pub use content::{fingerprint, made, open, physics_from, register, source, write_setting, Variant};
pub use terrain::AlpineSource;

/// Height above the terrain for the sample game's panoramic view, in metres.
pub const VISTA_AGL_M: f32 = 4600.0;
