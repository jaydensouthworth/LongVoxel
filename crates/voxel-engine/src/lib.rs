pub mod alpine;
pub mod cache;
pub mod gpu;
pub mod headless;
pub mod material;
pub mod noise;
pub mod renderer;
pub mod source;
pub mod types;
pub mod world;

/// Embedded SPIR-V binaries compiled by build.rs.
pub mod shaders {
    pub const TRACE: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/trace.comp.spv"));
    pub const BEAM: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/beam.comp.spv"));
    pub const RESOLVE: &[u8] =
        include_bytes!(concat!(env!("OUT_DIR"), "/resolve.comp.spv"));
}

/// Edge length of one voxel in meters (6.25 cm).
pub const VOXEL_SIZE_M: f32 = 0.0625;
