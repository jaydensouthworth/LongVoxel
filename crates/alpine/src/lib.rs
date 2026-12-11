//! Terrain, placement rules, and authoring tools for the Alpine sample game.
pub mod author;
mod content;
pub mod effects;
mod ground;
pub mod noise;
pub mod placement;
pub mod terrain;

pub use content::{fingerprint, made, open, physics_from, register, write_setting, Variant};
pub use ground::source;
pub use terrain::AlpineSource;

/// Original physical definitions used by the legacy layer maker.
pub const SAMPLE_PHYSICS: &str = include_str!("../../../assets/physics.ron");

/// Height above the terrain for the sample game's panoramic view, in metres.
pub const VISTA_AGL_M: f32 = 4600.0;
