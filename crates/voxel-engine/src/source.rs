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

/// One block of a prefab, as a source has placed it in the world.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct InstanceRef {
    /// Index into [`VoxelSource::prefabs`].
    pub prefab: u32,
    /// Which block of the prefab, in instance blocks from its corner.
    pub block: [u32; 3],
}

/// Exact bounds of an authored model, before its last blocks are padded.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PrefabGrid {
    pub size: [u32; 3],
    /// Edge of the instance blocks used by `Prefab::dims`, in voxels.
    pub block: i64,
    /// Grid coordinates relative to its low corner. A voxel centre is at i + 0.5.
    pub pivot: [f64; 3],
}

/// A voxel model a source places many times: a tree, a boulder, a wall
/// segment. The engine builds it once at full detail and every placement
/// *points at* that one copy - a forest costs a pointer per block of each
/// tree, whatever the trees are made of, and never has to be generated,
/// refined or coarsened as the camera moves.
///
/// A prefab is a box of instance blocks (see
/// [`VoxelSource::instance_block`]) in its own voxel coordinates, origin at
/// its corner.
pub trait Prefab: Send + Sync {
    /// Share an existing concrete voxel grid with a second sampler.
    /// Procedural models without a grid can be baked once on demand.
    fn shared_model(self: std::sync::Arc<Self>) -> Option<std::sync::Arc<crate::place::VoxelModel>> {
        None
    }

    /// Size in instance blocks.
    fn dims(&self) -> [u32; 3];

    /// Exact voxel dimensions and pivot, when known by the model. A procedural
    /// prefab without metadata occupies its full box of instance blocks.
    fn voxel_grid(&self) -> Option<PrefabGrid> {
        None
    }

    /// Contiguous x-fastest material bytes for the exact dimensions in
    /// `voxel_grid`. Zero denotes an empty voxel. Procedural prefabs can
    /// continue to supply their voxels through `sample_block`.
    fn dense_voxels(&self) -> Option<&[u8]> {
        None
    }

    /// As [`VoxelSource::sample_block`], in the prefab's coordinates. Only
    /// true voxels are asked for (`cell_vox == 1`).
    fn sample_block(
        &self,
        origin_vox: [i64; 3],
        cell_vox: i64,
        mats: &mut [u8; 64],
        normal: &mut [f32; 3],
    ) -> u64;
}

pub trait VoxelSource: Sync {
    /// May a completely filled sampled block use the dominant material on
    /// its top face? Terrain generators can opt in for their stratified
    /// ground. Authored materials keep their full palette by default.
    fn allows_dominant_material(&self, _origin: [i64; 3], _size: i64) -> bool {
        false
    }

    /// Edge length in voxels of the blocks prefabs are placed in: a power
    /// of four, at least 16. Placements are aligned to the world grid of
    /// that size. 0: this source places no prefabs.
    fn instance_block(&self) -> i64 {
        0
    }

    /// The prefabs this source places.
    fn prefabs(&self) -> Vec<std::sync::Arc<dyn Prefab>> {
        Vec::new()
    }

    /// If the instance block at `origin_vox` holds exactly one block of one
    /// prefab and nothing else - no terrain, no second prefab reaching in -
    /// say which. The engine then links the shared copy instead of
    /// sampling. Whatever is returned must be voxel for voxel what
    /// `sample_block` would produce there.
    fn instance_at(&self, _origin_vox: [i64; 3]) -> Option<InstanceRef> {
        None
    }

    /// Classify region [origin, origin + size)³. Must be *conservative*:
    /// returning Empty/Solid when the region is not is a content bug that
    /// produces holes; returning Mixed is always safe (just slower).
    fn classify(&self, origin_vox: [i64; 3], size_vox: i64) -> RegionClass;

    /// Is there something in the cube that [`VoxelSource::sample_block`]
    /// gave no cell for - too slight to show in cells a quarter of its
    /// size, there when it is looked at closer? Asked of a block that
    /// came back empty. Such a block is not in the tree - it costs no ray
    /// anything - and whoever refines the tree as the camera nears looks
    /// into it again: a block the source does not say this of is never
    /// asked about again. (A source that fills cells by how likely a ray
    /// is to meet something in them needs this: the tip of a bough in a
    /// block of four metres is no cell of one, and is a bough when the
    /// camera comes.) Default: no - what is empty is empty.
    fn kept_empty(&self, _origin_vox: [i64; 3], _size_vox: i64) -> bool {
        false
    }

    /// The smallest cells (voxels) of a block this source says
    /// [`VoxelSource::kept_empty`] of; `i64::MAX`: it says it of none,
    /// and is never asked. (A streamer looks through the empty slots
    /// only of nodes whose slots have cells that size or larger.)
    fn keeps_from(&self) -> i64 {
        i64::MAX
    }

    /// ... and the largest (none larger, unless said).
    fn keeps_to(&self) -> i64 {
        i64::MAX
    }

    /// [`VoxelSource::kept_empty`] of each of the 64 cubes a quarter the
    /// size that the cube at `origin_vox` is made of, a bit each (x + 4y
    /// + 16z): what a streamer asks of a node when it looks through its
    /// empty slots. A source that keeps anything will want to answer
    /// this in one go.
    fn kept_slots(&self, origin_vox: [i64; 3], size_vox: i64) -> u64 {
        let c = size_vox / 4;
        let mut mask = 0u64;
        for bit in 0..64i64 {
            let o = [origin_vox[0] + (bit & 3) * c, origin_vox[1] + ((bit >> 2) & 3) * c, origin_vox[2] + (bit >> 4) * c];
            if self.kept_empty(o, c) {
                mask |= 1u64 << bit;
            }
        }
        mask
    }

    /// What is there that [`VoxelSource::sample_block`] leaves out because
    /// it cannot be seen. A source may draw only the skin of what is
    /// solid - ground a few cells deep and nothing under it - and a world
    /// is much the lighter for it. But what a body comes to rest on, and
    /// what shows when a hole is dug, is what is really there: so for the
    /// block `sample_block` would be asked for, this gives the cells that
    /// are filled all the same, and what of. (It may name cells
    /// `sample_block` fills too.) The engine asks where the world has
    /// been changed and for what moves in it, not for what it draws
    /// untouched. Default: nothing - the source draws all there is.
    fn buried(&self, _origin_vox: [i64; 3], _cell_vox: i64, _mats: &mut [u8; 64]) -> u64 {
        0
    }

    /// Which of the 64 voxels of the block at `origin_vox` are the ground
    /// itself - what everything else stands on - and not something set
    /// on it or into it: a placed model, what has been built? This is
    /// what decides whether a thing still stands: something solid that
    /// is not ground, and is no longer joined to any, falls
    /// (`voxel-sim`, `fracture`). Default: everything `sample_block` and
    /// `buried` give is ground - a world all of a piece.
    fn grounded(&self, origin_vox: [i64; 3]) -> u64 {
        let (mut mats, mut normal) = ([0u8; 64], [0f32; 3]);
        let mask = self.sample_block(origin_vox, 1, &mut mats, &mut normal);
        mask | self.buried(origin_vox, 1, &mut mats)
    }

    /// Which of the 64 child regions of `[origin, origin + size)³` (bit =
    /// x + 4y + 16z) can hold anything at all? A source that can answer for
    /// all 64 at once - from one look at its terrain under the block, say -
    /// saves the engine asking about each: in open country most of a
    /// block's children are plain air or buried rock. Must be
    /// conservative: a cleared bit means the child is empty at every
    /// resolution. The default knows nothing.
    fn child_mask(&self, _origin_vox: [i64; 3], _size_vox: i64) -> u64 {
        u64::MAX
    }

    /// Sample a 4×4×4 block of cells, each `cell_vox` voxels wide, with cell
    /// (x,y,z) at `origin + (x,y,z)*cell_vox`. Write a material per occupied
    /// cell into `mats[x + 4y + 16z]` and return the occupancy mask with the
    /// same bit layout. `cell_vox == 1` samples true voxels; larger cells are
    /// the source's own idea of its content at that resolution - with one
    /// obligation: a block that comes back empty (mask 0) must hold nothing
    /// at any finer resolution either, down to its voxels and any prefab
    /// placed in it. The engine drops such a block and does not look there
    /// again; content that shows only up close would never appear. (Single
    /// cells may come and go between resolutions: a block that exists is
    /// sampled afresh, all of it, when it is refined.) The usual way to
    /// meet it is to fill a coarse cell if anything inside it may be.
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

/// An oblique wall sampled on the ordinary voxel grid.
///
/// At the finest level, sample the signed distance with [`Self::project`]
/// in place of the dot product with the outward normal. Supply the same
/// normal to [`VoxelSource::sample_block`], and use a planar material with
/// `contour` enabled. Window openings, ledges, damage and the identity of
/// every stone remain in the volume. No additional surface data is stored.
#[derive(Clone, Copy, Debug)]
pub struct WallGrid {
    normal: [f32; 2],
    pitch: i16,
    across: u8,
}

impl WallGrid {
    /// Unit outward normal in the XZ plane. Construct once per wall. Match
    /// the octahedral normal the GPU reads, including its quantisation.
    pub fn new(outward: [f32; 2]) -> Self {
        let [x, _, z] =
            crate::world::oct_decode(crate::world::oct_encode([outward[0], 0., outward[1]]));
        let (major, minor, across) = if x.abs() > z.abs() {
            (x, z, 1)
        } else {
            (z, x, 0)
        };
        let pitch = (minor / major.abs() * 1024.).round() as i16;
        if pitch.abs() < 40 {
            return Self {
                normal: outward,
                pitch: 0,
                across,
            };
        }
        let rise = f32::from(pitch) / 1024.;
        let scale = 1. / (1. + rise * rise).sqrt();
        let mut normal = [major.signum() * scale, rise * scale];
        if across == 0 {
            normal.swap(0, 1);
        }
        Self {
            normal,
            pitch,
            across,
        }
    }

    /// Project the displacement of a voxel centre from a local reference
    /// point onto the wall normal. Input and output are in voxels. Pass
    /// the absolute (unrebased) XZ cell as integers to preserve the phase.
    ///
    /// For outward coordinates (u,v), a cell's depth index is
    /// `u + floor(v * slope)`. A step in that index is exactly one
    /// voxel along the dominant axis. Snap the sampling site toward
    /// the interior by the fractional part plus the centre offset.
    /// This covers the whole front of each projected course and the ray
    /// can only move deeper when finding the contact (see contour.glsl).
    #[inline]
    pub fn project(self, offset: [f64; 2], cell: [i64; 2]) -> f64 {
        let across = self.across as usize;
        let line = if self.pitch < 0 {
            !cell[across]
        } else {
            cell[across]
        };
        let pitch = i64::from(self.pitch.abs());
        let phase = ((line & 1023) * pitch) & 1023;
        let shift = (2 * phase + pitch) as f64 / 2048.;
        let [x, z] = self.normal.map(f64::from);
        offset[0] * x + offset[1] * z - shift * f64::from(self.normal[1 - across].abs())
    }
}

// The same infinite course can cross billions of grid origins. The
// offset supplied to project() stays local to a wall, but the phase must
// keep its low bits across a whole-tree rebase, also on the negative side.
#[test]
fn oblique_courses_keep_their_level_across_cell_boundaries() {
    for i in 0..360 {
        let (s, c) = (i as f32).to_radians().sin_cos();
        let grid = WallGrid::new([c, s]);
        if grid.pitch == 0 {
            let d = grid.project([4., -2.], [-18, 422]);
            assert!((d - f64::from(c * 4. - s * 2.)).abs() < 1.0e-6);
            continue;
        }
        let major = 1 - usize::from(grid.across);
        let sign = if grid.normal[major] > 0. { 1 } else { -1 };
        for start in [-(1_i64 << 48) + 31, -24, (1_i64 << 48) - 3] {
            let depth = |line: i64| {
                let q = if grid.pitch < 0 { !line } else { line };
                (q * i64::from(grid.pitch.abs())).div_euclid(1024)
            };
            let at = |line| {
                let advance = -sign * (depth(line) - depth(start));
                let mut p = [advance, line];
                let mut delta = [advance as f64, (line - start) as f64];
                if major == 1 {
                    p.swap(0, 1);
                    delta.swap(0, 1);
                }
                grid.project(delta, p)
            };
            let first = at(start);
            for n in 0..128 {
                assert!(
                    (at(start + n) - first).abs() < 1.0e-5,
                    "{i} degrees, cell {n}"
                );
            }
        }
    }
}
