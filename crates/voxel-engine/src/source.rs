//! The engine↔content boundary.
//!
//! The engine owns representation (64-tree), LOD, streaming and rendering.
//! Games own *content*: they implement [`VoxelSource`] with procedural
//! generators, authored data, or layered hybrids (authored regions overriding
//! procedural fill). The engine queries content at exactly the resolution it
//! will render — a source never computes detail the camera can't see.
//!
//! Coordinates are global voxel coordinates (i64, 6.25 cm units).

/// Result of classifying a cubic region.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RegionClass {
    /// No voxels anywhere in the region.
    Empty,
    /// Entirely solid; all of it reads as this material at any resolution.
    Solid(u8),
    /// Anything else — the engine will subdivide or sample.
    Mixed,
}

pub trait VoxelSource: Sync {
    /// Classify region [origin, origin + size)³. Must be *conservative*:
    /// returning Empty/Solid when the region is not is a content bug that
    /// produces holes; returning Mixed is always safe (just slower).
    fn classify(&self, origin_vox: [i64; 3], size_vox: i64) -> RegionClass;

    /// Sample a 4×4×4 block of cells, each `cell_vox` voxels wide, with cell
    /// (x,y,z) at `origin + (x,y,z)*cell_vox`. Write a material per occupied
    /// cell into `mats[x + 4y + 16z]` and return the occupancy mask with the
    /// same bit layout. `cell_vox == 1` samples true voxels; larger cells are
    /// the source's own idea of its content at that resolution.
    /// `normal` receives the average surface normal of the block's content
    /// (used for smooth far-field shading); leave it as written if unknown.
    fn sample_block(
        &self,
        origin_vox: [i64; 3],
        cell_vox: i64,
        mats: &mut [u8; 64],
        normal: &mut [f32; 3],
    ) -> u64;
}
