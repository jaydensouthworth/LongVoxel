//! Models placed in a world - and every coarser view of them, made by the
//! engine.
//!
//! Content says two things: what its models are (voxel grids: a tree, a
//! boulder, a wall - [`Prefab`]s, however they were made) and where they
//! stand ([`Placements`]: a list, or a rule such as [`Scatter`]). It does
//! not say what a model looks like from a kilometre off. The engine has
//! every model's voxels, so it works that out itself:
//!
//! - up close, a block of a model standing clear of the ground is a
//!   pointer to the one copy of that model (as `source.rs` describes),
//!   and where a model meets the ground or another model their voxels
//!   are laid together;
//! - at every coarser cell size, a cell takes what the model has there:
//!   it is filled as often as a ray through it would meet one of the
//!   model's voxels, with a material drawn from those such a ray would
//!   meet, in their shares ([`ModelLod`], worked out once per model from
//!   its voxels).
//!
//! [`Composed`] is a base source (the ground: whatever is not placed)
//! with placed models over it, seen as one [`VoxelSource`]. Nothing in a
//! scene has to answer for a placed model at any resolution.

use crate::source::{InstanceRef, Prefab, PrefabGrid, RegionClass, VoxelSource};
use anyhow::{ensure, Context, Result};
use std::cell::RefCell;
use std::collections::HashMap;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, OnceLock};

/// One model, standing somewhere.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Placement {
    /// Which of the models given to [`Composed`].
    pub model: u32,
    /// The world voxel of the model's corner. Where it is a multiple of
    /// the instance block each way, the model's blocks that stand clear
    /// of everything else are shared with every other copy of it; set
    /// anywhere else (a boulder at the exact height of its ground), its
    /// voxels are this copy's own. (A model placed off the blocks must
    /// answer for any cube of its voxels, as [`VoxelModel`] does.)
    pub origin: [i64; 3],
}

/// How thickly models stand over a stretch of ground.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Stand {
    /// Models to a voxel's square of ground, on average over the stretch.
    pub per_area: f32,
    /// Which models, and the share of each (adding up to 1).
    pub models: Vec<(u32, f32)>,
    /// The lowest and the highest the ground lies in it, voxels.
    pub ground: [f64; 2],
}

/// Copies of one model on a horizontal lattice. The two corners are
/// inclusive origins, and counts run along X and Z respectively.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Repetitions {
    pub first: [i64; 3],
    pub last: [i64; 3],
    pub count: [u32; 2],
}

/// A regular placement rule can describe arbitrarily large regions
/// without allocating individual placements, including in a second tree.
pub trait RepeatedPlacements {
    /// Origins for this model in the half-open query, or None if absent.
    fn copies(&self, model: u32, min: [i64; 3], max: [i64; 3]) -> Option<Repetitions>;
}

/// Where models stand.
pub trait Placements: Send + Sync {
    /// Every placement whose corner lies in the box from `min` up to (not
    /// including) `max`.
    fn within(&self, min: [i64; 3], max: [i64; 3], out: &mut Vec<Placement>);

    /// Opt into bounded queries and projection onto the far terrain.
    /// Other rules can have their own representation in that generator.
    fn repeated(&self) -> Option<&dyn RepeatedPlacements> {
        None
    }

    /// For a stretch of ground too wide to list what stands on it (x and
    /// z from `min` up to `max`): how thickly models stand there. `None`:
    /// there is no saying short of listing them - which is right for
    /// models placed one by one. (A stand that misses what stands in a
    /// corner of a wide stretch costs that corner its models until the
    /// stretch is seen from near enough to be listed.)
    fn stand(&self, _min: [i64; 2], _max: [i64; 2]) -> Option<Stand> {
        None
    }

    /// The widest cube (voxels) whose models are still listed one by one
    /// though `stand` could speak for them: up to there each model is
    /// where it stands, beyond it they are where they are likely to be.
    /// Four metres unless said: small things strewn about. (Sixteen, and
    /// a world of the test scene took 5 s more to build than its ground
    /// alone: every plot out to where cells are four metres was asked
    /// for its density and height.) Things whose places show from afar -
    /// single trees on a slope - want more.
    fn list_most(&self) -> i64 {
        64
    }
}

/// Placements listed one by one.
#[derive(Default)]
pub struct PlacementList {
    /// By the 64-voxel block the corner is in.
    cells: HashMap<[i64; 3], Vec<Placement>>,
}

const LIST_CELL: i64 = 64;

impl PlacementList {
    pub fn new(list: impl IntoIterator<Item = Placement>) -> Self {
        let mut cells: HashMap<[i64; 3], Vec<Placement>> = HashMap::new();
        for p in list {
            cells.entry(p.origin.map(|v| v.div_euclid(LIST_CELL))).or_default().push(p);
        }
        Self { cells }
    }
}

impl Placements for PlacementList {
    fn within(&self, min: [i64; 3], max: [i64; 3], out: &mut Vec<Placement>) {
        let (lo, hi) = (min.map(|v| v.div_euclid(LIST_CELL)), max.map(|v| (v - 1).div_euclid(LIST_CELL)));
        let count = (0..3).map(|a| (hi[a] - lo[a] + 1).max(0) as u128).product::<u128>();
        let inside = |p: &Placement| (0..3).all(|a| p.origin[a] >= min[a] && p.origin[a] < max[a]);
        if count > self.cells.len() as u128 {
            // (a box of more cells than there are: look at what there is)
            out.extend(self.cells.values().flatten().filter(|p| inside(p)).copied());
            return;
        }
        for z in lo[2]..=hi[2] {
            for y in lo[1]..=hi[1] {
                for x in lo[0]..=hi[0] {
                    if let Some(c) = self.cells.get(&[x, y, z]) {
                        out.extend(c.iter().filter(|p| inside(p)).copied());
                    }
                }
            }
        }
    }
}

mod list;
mod lvm;
mod transform;
pub use list::{FarLayer, FarListLayer, ListLayer, VoxelBox};

#[cfg(test)]
mod model_tests;

/// A model as a plain grid of voxels: what an importer or a voxelizer
/// makes of an asset, or a generator of its idea. Nothing else has to be
/// said of it - not how it looks from afar, nor what its blocks are.
pub struct VoxelModel {
    /// Its size, voxels.
    size: [i64; 3],
    block: i64,
    /// Grid coordinates relative to its low corner.
    pivot: [f64; 3],
    /// A material a voxel (0: none), `x + sx (y + sy z)`.
    vox: Vec<u8>,
    /// Shared by list placements and their streamers, including after undo.
    lod: Arc<OnceLock<ModelLod>>,
}

impl VoxelModel {
    /// A model of `size` voxels, for a world whose instance blocks are
    /// `block` voxels: `voxel(x, y, z)` says what each is made of (0:
    /// nothing).
    pub fn from_fn(size: [u32; 3], block: i64, voxel: impl Fn(u32, u32, u32) -> u8) -> Self {
        Self::try_from_fn(size, block, voxel).expect("valid generated model dimensions")
    }

    pub fn try_from_fn(size: [u32; 3], block: i64, voxel: impl Fn(u32, u32, u32) -> u8) -> Result<Self> {
        let mut vox = Vec::new();
        vox.try_reserve_exact(grid_len(size, block)?).context("allocating model grid")?;
        for z in 0..size[2] {
            for y in 0..size[1] {
                for x in 0..size[0] {
                    vox.push(voxel(x, y, z));
                }
            }
        }
        Self::from_voxels(size, block, vox)
    }

    /// Import x-fastest material bytes. Zero is empty; every other material ID
    /// is preserved. The initial pivot is the centre of the base.
    pub fn from_voxels(size: [u32; 3], block: i64, vox: Vec<u8>) -> Result<Self> {
        let len = grid_len(size, block)?;
        ensure!(vox.len() == len, "model {size:?} needs {len} material bytes, got {}", vox.len());
        Ok(Self { size: size.map(i64::from), block, pivot: [size[0] as f64 / 2.0, 0.0, size[2] as f64 / 2.0], vox, lod: Default::default() })
    }

    pub fn grid(&self) -> PrefabGrid {
        PrefabGrid { size: self.size.map(|s| s as u32), block: self.block, pivot: self.pivot }
    }

    /// The bytes of the exact grid, without instance-block padding.
    pub fn voxels(&self) -> &[u8] {
        &self.vox
    }

    /// Build coarse cells before publishing a large grid to streaming readers.
    pub fn prepare_lod(&self) {
        if self.lod.get().is_none() {
            // A parallel build may run other Rayon work while it joins. Keep
            // the shared OnceLock free until the finished pyramid is ready.
            let _ = self.lod.set(ModelLod::build(self, self.block));
        }
    }

    /// Resample a uniform scale at voxel centres and scale the authored pivot.
    pub fn scaled(&self, scale: f32) -> Result<Self> {
        self.resample_axes(AxisRotation::IDENTITY, scale)
    }

    fn resample_axes(&self, turn: AxisRotation, scale: f32) -> Result<Self> {
        if scale == 1. {
            return self.rotated(turn);
        }
        let axes = turn.axes();
        let turned = self.grid().turned(axes);
        let grid = turned.scaled(scale)?;
        let [width, height, _] = grid.size.map(|n| n as usize);
        let (first, strides) = self.turned_strides(axes);
        let source = |v: usize, axis: usize| {
            let cell = ((v as f64 + 0.5) / f64::from(scale)).floor() as i64;
            cell.min(i64::from(turned.size[axis]) - 1) * strides[axis]
        };
        // Each output row uses the same X samples. Bound the scratch space
        // even for long, one-voxel-wide assets imported along another axis.
        let fill = |start_row: usize, rows: &mut [u8]| {
            let mut offsets = [0i64; 512];
            for x in (0..width).step_by(offsets.len()) {
                let count = (width - x).min(offsets.len());
                for (i, offset) in offsets[..count].iter_mut().enumerate() {
                    *offset = source(x + i, 0);
                }
                for (i, row) in rows.chunks_exact_mut(width).enumerate() {
                    let r = start_row + i;
                    let base = first + source(r / height, 2) + source(r % height, 1);
                    for (dest, dx) in row[x..x + count].iter_mut().zip(&offsets[..count]) {
                        *dest = self.vox[(base + dx) as usize];
                    }
                }
            }
        };
        Self::from_rows(grid, fill)
    }

    /// Fill independent rows, keeping small models on the calling thread.
    fn from_rows(grid: PrefabGrid, fill: impl Fn(usize, &mut [u8]) + Sync) -> Result<Self> {
        let len = grid_len(grid.size, grid.block)?;
        let mut vox = Vec::new();
        vox.try_reserve_exact(len).context("allocating transformed model")?;
        vox.resize(len, 0);
        if len < 256 * 1024 {
            fill(0, &mut vox);
        } else {
            use rayon::prelude::*;
            let width = grid.size[0] as usize;
            let rows = (64 * 1024 / width).max(1);
            vox.par_chunks_mut(rows * width).enumerate()
                .for_each(|(i, chunk)| fill(i * rows, chunk));
        }
        Self::from_voxels(grid.size, grid.block, vox)?.with_pivot(grid.pivot)
    }

    /// Set a pivot in grid coordinates; a hinge or socket may lie outside the box.
    pub fn with_pivot(mut self, pivot: [f64; 3]) -> Result<Self> {
        ensure!(pivot.iter().all(|v| v.is_finite()), "model pivot must be finite, got {pivot:?}");
        self.pivot = pivot;
        Ok(self)
    }

    /// Read a prefab’s voxel extent and pivot without sampling its contents.
    /// The source that placed the prefab supplies its instance block edge.
    /// Legacy procedural prefabs declare a block box and use its base centre
    /// as their pivot. Exact grid metadata preserves partial blocks and pivots.
    pub fn prefab_grid(prefab: &dyn Prefab, block: i64) -> Result<PrefabGrid> {
        validate_block(block)?;
        let blocks = prefab.dims();
        let marked = prefab.voxel_grid();
        let size = if let Some(grid) = marked {
            ensure!(grid.block == block, "prefab uses {}-voxel blocks, requested {block}", grid.block);
            ensure!(
                grid.size.map(|n| u64::from(n).div_ceil(block as u64) as u32) == blocks,
                "prefab's exact size {:?} does not match its block dimensions {blocks:?}",
                grid.size
            );
            ensure!(grid.pivot.iter().all(|v| v.is_finite()), "prefab has a non-finite pivot");
            grid.size
        } else {
            let extent = |n| {
                u32::try_from(u64::from(n).checked_mul(block as u64).context("prefab extent overflow")?)
                    .context("prefab extent exceeds u32 voxel coordinates")
            };
            [extent(blocks[0])?, extent(blocks[1])?, extent(blocks[2])?]
        };
        let pivot = marked.map_or([size[0] as f64 * 0.5, 0., size[2] as f64 * 0.5], |g| g.pivot);
        Ok(PrefabGrid { size, block, pivot })
    }

    /// Sample a prefab at the true voxel resolution, retaining its exact pivot.
    pub fn bake(prefab: &dyn Prefab, block: i64) -> Result<Self> {
        let grid = Self::prefab_grid(prefab, block)?;
        let size = grid.size;
        let len = grid_len(size, block)?;
        let mut vox = Vec::new();
        vox.try_reserve_exact(len).context("allocating dense prefab voxels")?;
        vox.resize(len, 0);
        let [sx, sy, sz] = size.map(i64::from);
        for z in (0..sz).step_by(4) {
            for y in (0..sy).step_by(4) {
                for x in (0..sx).step_by(4) {
                    let mut mats = [0; 64];
                    let mut mask = prefab.sample_block([x, y, z], 1, &mut mats, &mut [0.0; 3]);
                    while mask != 0 {
                        let bit = mask.trailing_zeros() as usize;
                        mask &= mask - 1;
                        let (px, py, pz) = (x + (bit & 3) as i64, y + ((bit >> 2) & 3) as i64, z + (bit >> 4) as i64);
                        ensure!(
                            px < sx && py < sy && pz < sz,
                            "occupied prefab voxel [{px}, {py}, {pz}] outside {size:?}"
                        );
                        ensure!(mats[bit] != 0, "occupied prefab voxel [{px}, {py}, {pz}] has the empty material");
                        vox[(px + sx * (py + sy * pz)) as usize] = mats[bit];
                    }
                }
            }
        }
        Self::from_voxels(size, block, vox)?.with_pivot(grid.pivot)
    }

    /// Make an exact grid for a cube rotation. Place it at `anchor - grid.pivot`
    /// to leave the anchor fixed. Coarse views are built by `ModelLod` from the turned grid.
    pub fn rotated(&self, turn: AxisRotation) -> Result<Self> {
        let axes = turn.axes();
        let grid = self.grid().turned(axes);
        let size = grid.size.map(i64::from);
        let pivot = grid.pivot;
        let (first, stride) = self.turned_strides(axes);
        let mut vox = Vec::new();
        vox.try_reserve_exact(self.vox.len()).context("allocating rotated model")?;
        for z in 0..size[2] {
            for y in 0..size[1] {
                let row = first + z * stride[2] + y * stride[1];
                if stride[0] == 1 {
                    vox.extend_from_slice(&self.vox[row as usize..(row + size[0]) as usize]);
                } else {
                    for x in 0..size[0] {
                        vox.push(self.vox[(row + x * stride[0]) as usize]);
                    }
                }
            }
        }
        Ok(Self { size, block: self.block, pivot, vox, lod: Default::default() })
    }

    fn turned_strides(&self, axes: [i8; 3]) -> (i64, [i64; 3]) {
        let source = axes.map(|a| a.unsigned_abs() as usize - 1);
        let strides = [1, self.size[0], self.size[0] * self.size[1]];
        let stride = std::array::from_fn(|i| strides[source[i]] * i64::from(axes[i].signum()));
        let first = (0..3).filter(|&i| axes[i] < 0)
            .map(|i| (self.size[source[i]] - 1) * strides[source[i]]).sum();
        (first, stride)
    }

    #[inline]
    fn at(&self, p: [i64; 3]) -> u8 {
        if (0..3).any(|a| p[a] < 0 || p[a] >= self.size[a]) {
            return 0;
        }
        self.vox[(p[0] + self.size[0] * (p[1] + self.size[1] * p[2])) as usize]
    }
}

fn validate_block(block: i64) -> Result<()> {
    ensure!(
        block >= 16 && block.count_ones() == 1 && block.trailing_zeros() % 2 == 0,
        "invalid instance block edge {block}, expected a power of four of at least 16 voxels"
    );
    Ok(())
}

fn grid_len(size: [u32; 3], block: i64) -> Result<usize> {
    validate_block(block)?;
    ensure!(size.iter().all(|&s| s > 0), "model extents must be positive, got {size:?}");
    // The dense grids in ModelLod include the padding to whole instance blocks.
    let padded = size.map(|s| u128::from(s).div_ceil(block as u128) * block as u128);
    let fits = padded.into_iter().try_fold(1u128, u128::checked_mul).is_some_and(|n| n <= isize::MAX as u128);
    ensure!(fits, "padded model {size:?} in blocks of {block} exceeds the addressable grid size");
    Ok(size.into_iter().map(|s| s as usize).product())
}

/// A proper axis-aligned rotation. Each output coordinate selects a signed
/// input axis: `[-3, 2, 1]` maps (x, y, z) to (-z, y, x).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct AxisRotation([i8; 3]);

impl AxisRotation {
    pub const IDENTITY: Self = Self([1, 2, 3]);

    pub fn axes(self) -> [i8; 3] {
        self.0
    }

    /// Reflections and duplicated or missing axes are not rotations.
    pub fn from_axes(axes: [i8; 3]) -> Option<Self> {
        Self::all().find(|r| r.0 == axes)
    }

    /// Read an authored transform. Quarter turns tolerate f32 trigonometric
    /// roundoff; an arbitrary angle has no exact grid rotation.
    pub fn from_quat(rotation: glam::Quat) -> Option<Self> {
        let length = rotation.length_squared();
        if !length.is_finite() || length == 0.0 { return None; }
        let rows = glam::Mat3::from_quat(rotation.normalize()).transpose().to_cols_array_2d();
        let mut axes = [0; 3];
        for (i, row) in rows.into_iter().enumerate() {
            let axis = (0..3).max_by(|&a, &b| row[a].abs().total_cmp(&row[b].abs()))?;
            let mut unit = [0.0; 3];
            unit[axis] = row[axis].signum();
            if !glam::Vec3::from(row).abs_diff_eq(unit.into(), 8.0 * f32::EPSILON) { return None; }
            axes[i] = (axis as i8 + 1) * unit[axis] as i8;
        }
        Self::from_axes(axes)
    }

    /// The cube's 24 orientations. The third sign follows from the determinant.
    pub fn all() -> impl Iterator<Item = Self> {
        let permutations =
            [([1, 2, 3], 1), ([1, 3, 2], -1), ([2, 1, 3], -1), ([2, 3, 1], 1), ([3, 1, 2], 1), ([3, 2, 1], -1)];
        permutations.into_iter().flat_map(|(axes, parity)| {
            [(1, 1), (1, -1), (-1, 1), (-1, -1)]
                .into_iter()
                .map(move |(x, y)| Self([x * axes[0], y * axes[1], parity * x * y * axes[2]]))
        })
    }
}

impl Prefab for VoxelModel {
    fn shared_model(self: Arc<Self>) -> Option<Arc<VoxelModel>> {
        Some(self)
    }
    fn dense_voxels(&self) -> Option<&[u8]> {
        Some(self.voxels())
    }

    fn voxel_grid(&self) -> Option<PrefabGrid> {
        Some(self.grid())
    }

    fn dims(&self) -> [u32; 3] {
        self.size.map(|s| ((s + self.block - 1) / self.block) as u32)
    }

    fn sample_block(&self, o: [i64; 3], _cell: i64, mats: &mut [u8; 64], _normal: &mut [f32; 3]) -> u64 {
        let mut mask = 0u64;
        for i in 0..64i64 {
            let m = self.at([o[0] + (i & 3), o[1] + ((i >> 2) & 3), o[2] + (i >> 4)]);
            if m != 0 {
                mask |= 1u64 << i;
                mats[i as usize] = m;
            }
        }
        mask
    }
}

fn mix(mut h: u64) -> u64 {
    h = (h ^ (h >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
    h = (h ^ (h >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
    h ^ (h >> 31)
}

fn hash3(p: [i64; 3], salt: u64) -> u64 {
    mix(mix(mix(p[0] as u64 ^ salt).wrapping_add(p[1] as u64)).wrapping_add(p[2] as u64))
}

/// A number in [0, 1) that is always the same for the same `n`, and as
/// good as random from one `n` to the next: for content that wants
/// things to differ without keeping a generator.
pub fn chance_of(n: u64) -> f32 {
    unit(mix(mix(n)))
}

/// A number in [0, 1) from a hash.
fn unit(h: u64) -> f32 {
    (h >> 40) as f32 / (1u64 << 24) as f32
}

/// What a model has in one cube of its box, seen from outside the cube.
#[derive(Clone, Copy, Default, Debug, PartialEq)]
pub struct LodCell {
    /// Along x, y and z: of the lines through the cube that way, the
    /// share that meet a voxel (of 255).
    pub cover: [u8; 3],
    /// The materials such lines meet, most first, and their shares (of
    /// 255; 0: no more).
    pub mats: [u8; 3],
    pub share: [u8; 3],
}

impl LodCell {
    /// How likely a ray through the cube is to meet the model.
    pub fn chance(&self) -> f32 {
        (self.cover[0] as f32 + self.cover[1] as f32 + self.cover[2] as f32) / (3.0 * 255.0)
    }

    /// One of its materials, by their shares (`r` in [0, 1)).
    pub fn pick(&self, r: f32) -> u8 {
        let mut at = r * 255.0;
        for i in 0..3 {
            if at < self.share[i] as f32 || i == 2 || self.share[i + 1] == 0 {
                return self.mats[i];
            }
            at -= self.share[i] as f32;
        }
        self.mats[0]
    }
}

/// Top three of a count by material, as shares of 255.
fn shares(hist: &[f32; 256]) -> ([u8; 3], [u8; 3]) {
    let mut top = [(0f32, 0u8); 3];
    for (m, &n) in hist.iter().enumerate().skip(1) {
        if n > top[2].0 {
            top[2] = (n, m as u8);
            top.sort_by(|a, b| b.0.partial_cmp(&a.0).unwrap());
        }
    }
    let total: f32 = top.iter().map(|t| t.0).sum();
    if total <= 0.0 {
        return ([0; 3], [0; 3]);
    }
    let mut share = top.map(|t| (t.0 / total * 255.0).round() as u8);
    if share[0] == 0 {
        share[0] = 1;
    }
    (top.map(|t| t.1), share)
}

/// A model at every cell size coarser than its voxels: made from the
/// voxels, once.
pub struct ModelLod {
    /// The model's size in instance blocks, and the block's edge (voxels).
    pub dims: [i64; 3],
    pub block: i64,
    /// For cell sizes 4, 16, ... up to the block: the cells of the
    /// model's box, `x + nx (y + ny z)`.
    levels: Vec<Vec<LodCell>>,
    /// For each of those sizes: how much less (or more) often than its
    /// cover says a cell is to be filled (see [`calibrate`]).
    gain: Vec<f32>,
    /// Which blocks hold any voxel.
    solid: Vec<bool>,
    /// For cells larger than a block (4, 16, ... blocks, until one holds
    /// the model's height): the model in slices that tall, from its foot
    /// up - how much ground each slice covers seen from above (voxels
    /// squared), and what of.
    bands: Vec<Vec<Band>>,
}

/// A slice of a model, as it covers the ground under it.
#[derive(Clone, Copy, Default, Debug)]
pub struct Band {
    pub area: f32,
    pub mats: [u8; 3],
    pub share: [u8; 3],
}

mod dense_lod;

impl ModelLod {
    pub fn build(model: &dyn Prefab, block: i64) -> Self {
        Self::build_inner(model, block, true)
    }

    fn build_inner(model: &dyn Prefab, block: i64, parallel: bool) -> Self {
        if let Some(lod) = dense_lod::build(model, block, parallel) { return lod; }

        let dims = model.dims().map(|d| d as i64);
        let b = block as usize;
        let mut sizes = Vec::new();
        let mut c = 4i64;
        while c <= block {
            sizes.push(c);
            c *= 4;
        }
        let mut levels: Vec<Vec<LodCell>> = sizes
            .iter()
            .map(|c| vec![LodCell::default(); ((dims[0] * dims[1] * dims[2]) * (block / c).pow(3)) as usize])
            .collect();
        let mut solid = vec![false; (dims[0] * dims[1] * dims[2]) as usize];
        // each block seen from above: a bit a column of its voxels
        let words = b * b / 64;
        let mut above = vec![0u64; (dims[0] * dims[1] * dims[2]) as usize * words];
        // every block's voxels (kept while the model is looked through)
        let index_of = |bx: i64, by: i64, bz: i64| (bx + dims[0] * (by + dims[1] * bz)) as usize;
        let mut blocks: Vec<Option<Box<[u8]>>> = (0..dims[0] * dims[1] * dims[2]).map(|_| None).collect();
        for bz in 0..dims[2] {
            for by in 0..dims[1] {
                for bx in 0..dims[0] {
                    let mut vox = vec![0u8; b * b * b];
                    let mut any = false;
                    for z in (0..b).step_by(4) {
                        for y in (0..b).step_by(4) {
                            for x in (0..b).step_by(4) {
                                let mut mats = [0u8; 64];
                                let mut normal = [0f32; 3];
                                let o = [bx * block + x as i64, by * block + y as i64, bz * block + z as i64];
                                let mut mask = model.sample_block(o, 1, &mut mats, &mut normal);
                                any |= mask != 0;
                                while mask != 0 {
                                    let bit = mask.trailing_zeros() as usize;
                                    mask &= mask - 1;
                                    vox[x + (bit & 3) + b * (y + ((bit >> 2) & 3) + b * (z + (bit >> 4)))] = mats[bit];
                                }
                            }
                        }
                    }
                    let index = index_of(bx, by, bz);
                    solid[index] = any;
                    if any {
                        for z in 0..b {
                            for x in 0..b {
                                if (0..b).any(|y| vox[x + b * (y + b * z)] != 0) {
                                    above[index * words + (x + b * z) / 64] |= 1u64 << ((x + b * z) % 64);
                                }
                            }
                        }
                        blocks[index] = Some(vox.into_boxed_slice());
                    }
                }
            }
        }
        for bz in 0..dims[2] {
            for by in 0..dims[1] {
                for bx in 0..dims[0] {
                    let Some(vox) = &blocks[index_of(bx, by, bz)] else { continue };
                    for (l, &c) in sizes.iter().enumerate() {
                        let per = (block / c) as usize;
                        let n = [dims[0] as usize * per, dims[1] as usize * per];
                        for cz in 0..per {
                            for cy in 0..per {
                                for cx in 0..per {
                                    let cell = cube(vox, b, [cx, cy, cz].map(|k| k * c as usize), c as usize);
                                    let (gx, gy, gz) =
                                        (bx as usize * per + cx, by as usize * per + cy, bz as usize * per + cz);
                                    levels[l][gx + n[0] * (gy + n[1] * gz)] = cell;
                                }
                            }
                        }
                    }
                }
            }
        }
        // (the model's outline along each axis, and each size's gain by it)
        let outline = outlines(&blocks, dims, b);
        // (... and what it hides seen aslant: rays through it, and for
        // each size the cells each ray goes through)
        let aslant = Aslant::through(&blocks, &solid, dims, b, &sizes);
        drop(blocks);
        Self::from_levels(dims, block, &sizes, levels, solid, &above, outline, &aslant)
    }

    fn from_levels(
        dims: [i64; 3], block: i64, sizes: &[i64], levels: Vec<Vec<LodCell>>,
        solid: Vec<bool>, above: &[u64], outline: [f64; 3], aslant: &Aslant,
    ) -> Self {
        let words = (block * block / 64) as usize;
        let gain = sizes
            .iter()
            .zip(&levels)
            .enumerate()
            .map(|(l, (&c, cells))| calibrate(cells, dims.map(|d| (d * (block / c)) as usize), c, outline, aslant, l))
            .collect();
        let mut lod = Self { dims, block, levels, gain, solid, bands: Vec::new() };
        // slices 4, 16, ... blocks tall
        let mut tall = 4i64;
        loop {
            let mut slices = Vec::new();
            for y0 in (0..dims[1]).step_by(tall as usize) {
                let top = lod.levels.last().unwrap();
                let mut hist = [0f32; 256];
                let mut area = 0f32;
                let mut seen = vec![0u64; words];
                for bz in 0..dims[2] {
                    for bx in 0..dims[0] {
                        // the ground this column of blocks covers: where
                        // any of them has a voxel over it (one under
                        // another covers no more - a trunk is as wide
                        // however tall)
                        seen.fill(0);
                        for by in y0..(y0 + tall).min(dims[1]) {
                            let index = (bx + dims[0] * (by + dims[1] * bz)) as usize;
                            for (s, a) in seen.iter_mut().zip(&above[index * words..(index + 1) * words]) {
                                *s |= a;
                            }
                            let c = top[index];
                            for i in 0..3 {
                                hist[c.mats[i] as usize] += c.cover[1] as f32 * c.share[i] as f32;
                            }
                        }
                        area += seen.iter().map(|w| w.count_ones()).sum::<u32>() as f32;
                    }
                }
                let (mats, share) = shares(&hist);
                slices.push(Band { area, mats, share });
            }
            lod.bands.push(slices);
            if tall >= dims[1] {
                break;
            }
            tall *= 4;
        }
        lod
    }

    /// How often a cell of `size` voxels (a block at most) is to be
    /// filled, of how often its [`LodCell::chance`] says.
    #[inline]
    pub fn gain(&self, size: i64) -> f32 {
        let l = (size.trailing_zeros() as usize / 2).saturating_sub(1);
        self.gain.get(l).copied().unwrap_or(1.0)
    }

    /// The slice of the model that a cell of `size` voxels (more than a
    /// block) holds whose foot is `up` voxels above the model's.
    pub fn band(&self, up: i64, size: i64) -> Band {
        if up < 0 {
            return Band::default();
        }
        let mut tall = 4 * self.block;
        let mut k = 0;
        while tall < size && k + 1 < self.bands.len() {
            tall *= 4;
            k += 1;
        }
        if tall < size {
            // (a cell taller than the tallest slice kept holds all of it)
            return if up == 0 { self.bands[k][0] } else { Band::default() };
        }
        self.bands[k].get((up / tall) as usize).copied().unwrap_or_default()
    }

    /// How high the model stands, voxels.
    pub fn height(&self) -> i64 {
        self.dims[1] * self.block
    }

    /// Does the block at `b` (in blocks from the model's corner) hold a
    /// voxel?
    pub fn block_solid(&self, b: [i64; 3]) -> bool {
        (0..3).all(|a| b[a] >= 0 && b[a] < self.dims[a])
            && self.solid[(b[0] + self.dims[0] * (b[1] + self.dims[1] * b[2])) as usize]
    }

    /// The model in the cube of `size` voxels at `at` (voxels from its
    /// corner; a multiple of `size` if that is no larger than the block).
    pub fn cell(&self, at: [i64; 3], size: i64) -> LodCell {
        if size <= self.block {
            // (sizes are powers of four: a shift each)
            let shift = size.trailing_zeros();
            let l = (shift as usize / 2).saturating_sub(1);
            let per = self.block >> shift;
            let (nx, ny, nz) = (self.dims[0] * per, self.dims[1] * per, self.dims[2] * per);
            let (gx, gy, gz) = (at[0] >> shift, at[1] >> shift, at[2] >> shift);
            if gx < 0 || gy < 0 || gz < 0 || gx >= nx || gy >= ny || gz >= nz {
                return LodCell::default();
            }
            return self.levels[l][(gx + nx * (gy + ny * gz)) as usize];
        }
        // larger than a block: from the blocks in it. Along each axis a
        // line meets the model if it meets it in any block on its way.
        let top = self.levels.last().unwrap();
        let lo = at.map(|v| v.div_euclid(self.block));
        let n = size / self.block;
        let mut hist = [0f32; 256];
        // by axis, by line: the chance of meeting nothing (on the stack
        // for cells of four blocks, which is nearly all that are asked)
        let mut few = [1f32; 48];
        let mut many = Vec::new();
        let miss: &mut [f32] = if n == 4 {
            &mut few
        } else {
            many.resize((3 * n * n) as usize, 1f32);
            &mut many
        };
        let mut any = false;
        for z in 0..n {
            for y in 0..n {
                for x in 0..n {
                    let b = [lo[0] + x, lo[1] + y, lo[2] + z];
                    if !self.block_solid(b) {
                        continue;
                    }
                    any = true;
                    let c = top[(b[0] + self.dims[0] * (b[1] + self.dims[1] * b[2])) as usize];
                    let lines = [y + n * z, x + n * z, x + n * y];
                    for a in 0..3 {
                        miss[(a as i64 * n * n + lines[a]) as usize] *= 1.0 - c.cover[a] as f32 / 255.0;
                    }
                    let w = c.chance();
                    for i in 0..3 {
                        hist[c.mats[i] as usize] += w * c.share[i] as f32;
                    }
                }
            }
        }
        if !any {
            return LodCell::default();
        }
        let cover = [0, 1, 2].map(|a: usize| {
            let lines = &miss[a * (n * n) as usize..(a + 1) * (n * n) as usize];
            let met: f32 = lines.iter().map(|m| 1.0 - m).sum::<f32>() / (n * n) as f32;
            ((met * 255.0).round() as u8).max(1)
        });
        let (mats, share) = shares(&hist);
        LodCell { cover, mats, share }
    }
}

/// What the voxels of the cube of `c` at `o` in a block of edge `b` look
/// like from outside it.
/// A block of cells this size or larger in which models are, but no cell
/// of which came up filled - each is filled as often as a ray through it
/// would meet a model, and none was - is left out of the tree, and the
/// source says of it that something too slight for such cells is there
/// (`VoxelSource::kept_empty`): the streamer looks into it again when the
/// camera nears (stream.rs, the planner's empty slots). In blocks of
/// smaller cells the likeliest cell is filled instead, so that the block
/// is in the tree to be refined.
///
/// The likeliest cell is filled in all of them, as things stand: a cube
/// of a metre, or of four, in every block a bough's tip reaches - a tree
/// half again as wide seen from the side, and a forest in cells of four
/// metres 8/255 darker than its voxels (86 116 55 for 95 124 54).
///
/// With such blocks left out instead (0 here) and rays aslant counted
/// (`ASLANT_WEIGHT`), that forest is 93 122 58, and in cells of a metre
/// 91 118 55 for 87 115 54; a streamed tree is still node for node a
/// fresh one (the streamer's own test, three places); and the benchmark
/// flight costs what it did (2.90 ms a frame for 2.92, 2026-12-09). But
/// a block that is not there shows nothing until the planner has looked
/// into it, where one with a cell forced into it shows that cell: at
/// 170 m/s, 3.1% of the moving picture was more than 8/255 from what it
/// should be, for 0.17% with the cells forced (at 93 m/s, 0.07% for
/// 0.06%), and the planner's passes took a fifth longer. So it is off.
/// What would make it right at speed is looking into such blocks before
/// they are wanted, by as far as the camera goes in the time that takes.
///
/// (And only from cells of a metre up - 16 here - so that nothing near
/// the camera is ever waited for: the same colours, and 2.8% at
/// 170 m/s all the same - it is the far forest that is waited for; and
/// a streamed tree then lacked a block of sixteen metres or sixty-four
/// that a fresh one had, at two places of three in the streamer's test:
/// `kept_slots` answered for a node from one listing of what stands over
/// it, which leaves out the slots that go by how thickly things stand.
/// Answered slot by slot there, the test passes in every mode.)
///
/// (Before that, such blocks were kept in the tree as leaves with no
/// cell: the same colours, but a ray that takes such a block whole has
/// to be told it is nothing, and with that question in the walk through
/// what is clear the benchmark's slowest hundredth of frames fell from
/// 237 fps to 160-207.)
const KEEP_EMPTY_FROM: i64 = i64::MAX;
/// ... and of cells no larger than this (voxels: four metres). Beyond,
/// the likeliest cell is filled whatever the above says. With no bound
/// (2026-12-09, 0 above, three seconds of the benchmark flight) four
/// probes in ten were of blocks 64 m and wider, nineteen parts in twenty
/// of the time all probes took, and one in a hundred and fifty of them
/// found anything: a block that wide is "reached" wherever the ground
/// under it may come within a tree's height, and what is in it is a few
/// treetops at the foot of it or nothing. Looking into those, the
/// streamer refined 300 000 blocks in the flight for the 650 000 it
/// does with the cells forced.
///
/// With this bound, and such blocks looked into before they are wanted
/// (see the planner): 460 000 blocks, and more of the moving picture
/// behind than before, not less - 0.54% at 88 m/s, 5.6% at 165, 12% at
/// 209, for 0.06-0.1%, 0.17% and 4.9% with the cells forced
/// (tools/measure/lod_lag_moving.sh). A probe builds a block's
/// sixty-four children to find out whether one of them has anything,
/// and there is one to make for every empty block the boughs reach at
/// every level the camera crosses: a batch took 2.4 times as long to
/// generate. Leaving blocks out costs what it saves in colour several
/// times over in detail that comes late, however they are looked into;
/// what is left to try is in the cells themselves - forcing one only
/// where what is in the block would cover a fair part of it, and
/// keeping the rest for good.
const KEEP_EMPTY_TO: i64 = 64;

/// Is a block of cells this size left out of the tree when it samples
/// empty (and looked into later), or its likeliest cell filled?
fn left_empty(cell: i64) -> bool {
    (KEEP_EMPTY_FROM..=KEEP_EMPTY_TO).contains(&cell)
}

/// Rays are cast this far apart, voxels.
const ASLANT_STEP: i64 = 6;
/// What a ray aslant counts for beside a line along an axis (6: the rays
/// then count twice what the three axes do). 0: not counted, and not
/// cast - as things stand. Counted, the scene's trees in metre cells
/// hide 14% too much aslant and 10% too little along the axes, where
/// without they hide 24-37% too much aslant; a forest in cells of a
/// metre is then 89 117 54 for its voxels' 95 124 54 instead of
/// 87 115 54 (91 118 55 with no cells forced: `KEEP_EMPTY_FROM`; at 16
/// the same as at 6), and the benchmark flight costs 0.01 ms a frame
/// more. Two parts in eight of what is wrong, for a world built anew:
/// left for when the rest is put right with it.
const ASLANT_WEIGHT: f64 = 0.0;

/// A model seen aslant, by parallel rays through it going down at 37
/// degrees: how many of them its voxels stop, and for each size of cell
/// the cells every ray goes through (each ray's, then `u32::MAX`).
struct Aslant {
    met: u32,
    cells: Vec<Vec<u32>>,
}

impl Aslant {
    fn through(blocks: &[Option<Box<[u8]>>], solid: &[bool], dims: [i64; 3], b: usize, sizes: &[i64]) -> Self {
        let n = dims.map(|d| d * b as i64);
        let mut out = Self { met: 0, cells: sizes.iter().map(|_| Vec::new()).collect() };
        if ASLANT_WEIGHT == 0.0 {
            return out;
        }
        // down at 37 degrees, and across the grid at an angle to both
        // its horizontal axes
        let dir = [0.5647f32, -0.6018, 0.5647];
        let u = [0.70711f32, 0.0, -0.70711];
        let v = [0.42554f32, 0.79864, 0.42554];
        let c = [n[0] as f32 * 0.5, n[1] as f32 * 0.5, n[2] as f32 * 0.5];
        let r = (c[0] * c[0] + c[1] * c[1] + c[2] * c[2]).sqrt();
        let half = (r / ASLANT_STEP as f32).ceil() as i64;
        let block = b as f32;
        for kv in -half..=half {
            for ku in -half..=half {
                let (ju, jv) = ((ku * ASLANT_STEP) as f32, (kv * ASLANT_STEP) as f32);
                let o = [0, 1, 2].map(|a| c[a] + u[a] * ju + v[a] * jv - dir[a] * r);
                let mut last = [u32::MAX; 4];
                let (mut hit, mut any) = (false, false);
                let mut t = 0f32;
                while t < 2.0 * r {
                    let p = [0, 1, 2].map(|a| o[a] + dir[a] * t);
                    let q = [p[0].floor() as i64, p[1].floor() as i64, p[2].floor() as i64];
                    let inside = (0..3).all(|a| q[a] >= 0 && q[a] < n[a]);
                    let bq = [q[0].div_euclid(b as i64), q[1].div_euclid(b as i64), q[2].div_euclid(b as i64)];
                    let bi = if inside { (bq[0] + dims[0] * (bq[1] + dims[1] * bq[2])) as usize } else { usize::MAX };
                    if !inside || !solid[bi] {
                        // (out of the model, or in a block with nothing
                        // in it: on to where the ray leaves the block)
                        let mut leave = f32::MAX;
                        for a in 0..3 {
                            let edge = if dir[a] > 0.0 { (bq[a] + 1) as f32 * block } else { bq[a] as f32 * block };
                            if dir[a].abs() > 1e-6 {
                                leave = leave.min((edge - p[a]) / dir[a]);
                            }
                        }
                        t += leave.max(0.0) + 0.01;
                        continue;
                    }
                    any = true;
                    let l = [(q[0] % b as i64) as usize, (q[1] % b as i64) as usize, (q[2] % b as i64) as usize];
                    hit |= blocks[bi].as_ref().is_some_and(|vox| vox[l[0] + b * (l[1] + b * l[2])] != 0);
                    for (s, &size) in sizes.iter().enumerate().take(4) {
                        let per = b as i64 / size;
                        let g = [q[0] / size, q[1] / size, q[2] / size];
                        let i = (g[0] + dims[0] * per * (g[1] + dims[1] * per * g[2])) as u32;
                        if i != last[s] {
                            last[s] = i;
                            out.cells[s].push(i);
                        }
                    }
                    t += 0.7;
                }
                if any {
                    out.met += hit as u32;
                    for list in &mut out.cells {
                        list.push(u32::MAX);
                    }
                }
            }
        }
        out
    }
}

/// What a model hides seen along x, along y and along z: of the lines of
/// voxels that way through its box, how many meet one.
fn outlines(blocks: &[Option<Box<[u8]>>], dims: [i64; 3], b: usize) -> [f64; 3] {
    let d = dims.map(|d| d as usize);
    let n = d.map(|d| d * b);
    let mut seen = [vec![false; n[1] * n[2]], vec![false; n[0] * n[2]], vec![false; n[0] * n[1]]];
    for bz in 0..d[2] {
        for by in 0..d[1] {
            for bx in 0..d[0] {
                let Some(vox) = &blocks[bx + d[0] * (by + d[1] * bz)] else { continue };
                for z in 0..b {
                    for y in 0..b {
                        for x in 0..b {
                            if vox[x + b * (y + b * z)] != 0 {
                                let (gx, gy, gz) = (bx * b + x, by * b + y, bz * b + z);
                                seen[0][gy + n[1] * gz] = true;
                                seen[1][gx + n[0] * gz] = true;
                                seen[2][gx + n[0] * gy] = true;
                            }
                        }
                    }
                }
            }
        }
    }
    seen.map(|s| s.iter().filter(|&&v| v).count() as f64)
}

/// The factor on the chances of a size's cells (`n` of them each way,
/// `c` voxels wide) at which the model made of them - each filled, whole,
/// as often as its chance says, and none minding its neighbours - hides
/// as much as the model does, seen along the three axes together.
///
/// A cell's chance is right for the cell: a line through it meets the
/// model that often. But a line through a model goes through several
/// cells, and what is in them is not strewn at random: a crown is boughs
/// with air between, the same air cell after cell along a line through
/// it, and cells filled each by its own chance close those gaps. (A
/// spruce in cells of a metre came out a column half again as wide as
/// the tree: a hillside of them a seventh darker than the same hillside
/// close by.) A solid thing needs no such correction, and gets none.
///
/// And seen aslant - from the height a camera over the land looks down
/// from, and the sun shines from - a crown is not what it is along the
/// axes: its boughs are plates, one over another, and hide one another
/// that way as cubes strewn through the same space do not. With the
/// axes alone to go by, the scene's trees in cells of a metre hid a
/// quarter to a third more aslant than their voxels do (measured by
/// rays: `tests::a_tree_seen_aslant`), and a forest two to eight
/// kilometres off was 8/255 darker for it. So rays aslant are counted
/// too, twice over for each axis: the cells are filled as often as
/// makes the model hide what it should over all of these together -
/// a little too much aslant then, a little too little along the axes.
fn calibrate(cells: &[LodCell], n: [usize; 3], c: i64, outline: [f64; 3], aslant: &Aslant, level: usize) -> f32 {
    // (voxels squared: an axis's lines of voxels, a ray's share of the
    // plane it is cast from)
    let per_ray = (ASLANT_STEP * ASLANT_STEP) as f64 * ASLANT_WEIGHT;
    let want: f64 = outline.iter().sum::<f64>() + aslant.met as f64 * per_ray;
    if want <= 0.0 {
        return 1.0;
    }
    let chance: Vec<_> = cells.iter().map(LodCell::chance).collect();
    let [nx, ny, nz] = n;
    let mut along_y = vec![1f32; nx * nz];
    let mut along_z = vec![1f32; nx * ny];
    let mut hidden = |k: f32| -> f64 {
        // One contiguous read supplies all three projections. Multiply each
        // ray in coordinate order and sum the rays in their original order.
        along_y.fill(1.);
        along_z.fill(1.);
        let mut lines = 0f64;
        for (z, plane) in chance.chunks_exact(nx * ny).enumerate() {
            let y_rays = &mut along_y[z * nx..(z + 1) * nx];
            for (row, z_rays) in plane.chunks_exact(nx).zip(along_z.chunks_exact_mut(nx)) {
                let mut x_miss = 1f32;
                for ((&p, y_miss), z_miss) in row.iter().zip(&mut *y_rays).zip(z_rays) {
                    let miss = 1. - (k * p).min(1.);
                    x_miss *= miss;
                    *y_miss *= miss;
                    *z_miss *= miss;
                }
                lines += f64::from(1. - x_miss);
            }
        }
        for &miss in along_y.iter().chain(&along_z) {
            lines += f64::from(1. - miss);
        }
        // aslant: a ray is stopped unless every cell it goes through
        // is empty
        let mut rays = 0f64;
        for ray in aslant.cells[level].split(|&i| i == u32::MAX) {
            if !ray.is_empty() {
                let miss: f32 = ray.iter().map(|&i| 1.0 - (k * chance[i as usize]).min(1.0)).product();
                rays += (1.0 - miss) as f64;
            }
        }
        lines * (c * c) as f64 + rays * per_ray
    };
    let (mut lo, mut hi) = (0.05f32, 2.0f32);
    if hidden(hi) <= want {
        return hi;
    }
    if hidden(lo) >= want {
        return lo;
    }
    for _ in 0..12 {
        let mid = 0.5 * (lo + hi);
        if hidden(mid) < want {
            lo = mid;
        } else {
            hi = mid;
        }
    }
    0.5 * (lo + hi)
}

fn cube(vox: &[u8], b: usize, o: [usize; 3], c: usize) -> LodCell {
    let at = |x: usize, y: usize, z: usize| vox[x + b * (y + b * z)];
    let mut cover = [0u32; 3];
    let mut any = false;
    for u in 0..c {
        for v in 0..c {
            let mut hit = [false; 3];
            for w in 0..c {
                hit[0] |= at(o[0] + w, o[1] + u, o[2] + v) != 0;
                hit[1] |= at(o[0] + u, o[1] + w, o[2] + v) != 0;
                hit[2] |= at(o[0] + u, o[1] + v, o[2] + w) != 0;
            }
            for a in 0..3 {
                cover[a] += hit[a] as u32;
            }
            any |= hit[0];
        }
    }
    if !any {
        return LodCell::default();
    }
    // the voxels a line from outside can meet: those with an open side
    let mut hist = [0f32; 256];
    let open = |x: i64, y: i64, z: i64| {
        x < 0 || y < 0 || z < 0 || x >= b as i64 || y >= b as i64 || z >= b as i64 || at(x as usize, y as usize, z as usize) == 0
    };
    for z in o[2]..o[2] + c {
        for y in o[1]..o[1] + c {
            for x in o[0]..o[0] + c {
                let m = at(x, y, z);
                if m == 0 {
                    continue;
                }
                let (xi, yi, zi) = (x as i64, y as i64, z as i64);
                if open(xi - 1, yi, zi) || open(xi + 1, yi, zi) || open(xi, yi - 1, zi) || open(xi, yi + 1, zi)
                    || open(xi, yi, zi - 1) || open(xi, yi, zi + 1)
                {
                    hist[m as usize] += 1.0;
                }
            }
        }
    }
    let (mats, share) = shares(&hist);
    let area = (c * c) as f32;
    LodCell { cover: cover.map(|n| ((n as f32 / area * 255.0).round() as u8).max((n > 0) as u8)), mats, share }
}

thread_local! {
    /// What stands over the squares of ground lately asked about. A
    /// column of blocks is asked about one after another, each three or
    /// four times - what is it, which parts, its content, is it one
    /// model's - and a builder that works on many parts of a world by
    /// turns comes back to each: so not the last square only, but the
    /// last few dozen. (With only the last kept, a world of the test
    /// scene asked its forest what stands where a hundred million times
    /// while it was built; there are half a million squares in it.)
    static NEAR: RefCell<Near> = const { RefCell::new(Near { squares: Vec::new(), wides: Vec::new(), list: Vec::new() }) };
}

/// How many squares, and how many of a layer's widest squares, a thread
/// keeps.
const KEPT: usize = 64;

#[derive(Default)]
struct Near {
    /// By a hash of the square: which (of which world; its corner and its
    /// width), and the placements of every listed layer that can reach
    /// into it.
    squares: Vec<(usize, [i64; 2], i64, Vec<Placement>)>,
    /// By a hash of layer and square: what the layer has standing over
    /// the widest square it lists - asked of it once, and every smaller
    /// square in that answered from it.
    wides: Vec<(usize, u32, [i64; 2], i64, Vec<Placement>)>,
    /// Those of a square's that reach into the cube asked about now.
    list: Vec<Placement>,
}

thread_local! {
    /// Stands lately asked for: by whose placements, over which stretch.
    static STOOD: RefCell<Vec<(usize, usize, [i64; 2], [i64; 2], Option<Stand>)>> =
        RefCell::new((0..256).map(|_| (0, 0, [i64::MIN; 2], [0; 2], None)).collect());
}

/// A number no other layer of any world in this process has: what a
/// thread's memos know a layer by. (Its address would do while it lives;
/// but a world made after another is gone may lie where that one lay,
/// and was answered with the other's placements.)
fn fresh_id() -> usize {
    static NEXT: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(1);
    NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
}

/// Models and where they stand: one kind of thing a scene places.
struct Layer {
    id: usize,
    placed: Arc<dyn Placements>,
    /// Where its models begin among all of the world's.
    first: u32,
    /// The largest of its models' boxes, voxels: how far back from a box
    /// a corner can lie whose model still reaches into it.
    reach: [i64; 3],
}

/// A base source with models placed over it, as one source.
pub struct Composed {
    generation: AtomicUsize,
    base: Arc<dyn VoxelSource + Send + Sync>,
    layers: Vec<Layer>,
    models: Vec<Arc<dyn Prefab>>,
    /// Each model's box, voxels.
    sizes: Vec<[i64; 3]>,
    lods: Vec<Arc<OnceLock<ModelLod>>>,
    /// Present only for the private sampler of a mutable list layer.
    hand_models: Vec<Arc<list::DenseCoverage>>,
    /// How many prefabs the base has of its own (theirs come first).
    base_prefabs: u32,
    block: i64,
    seed: u64,
}

impl Composed {
    /// `base` with nothing placed over it yet. `block`: the edge of the
    /// blocks models are placed in (a power of four, at least 16; the
    /// base's own, if it places prefabs itself).
    pub fn over_base(base: Arc<dyn VoxelSource + Send + Sync>, block: i64, seed: u64) -> Self {
        let own = base.instance_block();
        assert!(own == 0 || own == block, "models are placed in the base's blocks of {own}, not {block}");
        assert!(validate_block(block).is_ok(), "block of {block}");
        Self {
            generation: AtomicUsize::new(fresh_id()),
            base_prefabs: base.prefabs().len() as u32,
            lods: Vec::new(),
            hand_models: Vec::new(),
            base,
            layers: Vec::new(),
            models: Vec::new(),
            sizes: Vec::new(),
            block,
            seed,
        }
    }

    /// One more kind of thing placed: its models, and where they stand
    /// (by their numbers among these models).
    pub fn with(mut self, models: Vec<Arc<dyn Prefab>>, placed: Arc<dyn Placements>) -> Self {
        let mut reach = [0i64; 3];
        for m in &models {
            let d = m.dims();
            for a in 0..3 {
                reach[a] = reach[a].max(d[a] as i64 * self.block);
            }
        }
        self.layers.push(Layer { id: fresh_id(), placed, first: self.models.len() as u32, reach });
        self.lods.extend(models.iter().map(|_| Arc::new(OnceLock::new())));
        self.sizes.extend(models.iter().map(|m| m.dims().map(|d| d as i64 * self.block)));
        self.models.extend(models);
        self.bump();
        self
    }

    /// Invalidate worker-local placements and stands after a change in a layer.
    pub fn bump(&self) {
        self.generation.store(fresh_id(), Ordering::Release);
    }

    /// A second view of this source with independent placements for each layer.
    /// Both views share terrain, models, and their lazily built coarse tables.
    pub fn sibling(&self, wrap: impl Fn(usize, Arc<dyn Placements>) -> Arc<dyn Placements>) -> Self {
        Self {
            generation: AtomicUsize::new(fresh_id()),
            base: self.base.clone(),
            layers: self.layers.iter().enumerate().map(|(i, layer)| Layer {
                id: fresh_id(),
                placed: wrap(i, layer.placed.clone()),
                first: layer.first,
                reach: layer.reach,
            }).collect(),
            models: self.models.clone(),
            sizes: self.sizes.clone(),
            lods: self.lods.clone(),
            hand_models: self.hand_models.clone(),
            base_prefabs: self.base_prefabs,
            block: self.block,
            seed: self.seed,
        }
    }

    /// Put one of the procedural rule layers over another source. The live
    /// stack uses this when a list layer is interleaved with its rules.
    pub fn layer_on(&self, index: usize, base: Arc<dyn VoxelSource + Send + Sync>) -> Self {
        let layer = &self.layers[index];
        let first = layer.first as usize;
        let end = self.layers.get(index + 1).map_or(self.models.len(), |l| l.first as usize);
        let mut view = Self::over_base(base, self.block, self.seed);
        view.models = self.models[first..end].to_vec();
        view.sizes = self.sizes[first..end].to_vec();
        view.lods = self.lods[first..end].to_vec();
        view.layers.push(Layer { id: fresh_id(), placed: layer.placed.clone(), first: 0, reach: layer.reach });
        view
    }

    /// A base with one kind of thing placed over it.
    pub fn new(
        base: Arc<dyn VoxelSource + Send + Sync>,
        models: Vec<Arc<dyn Prefab>>,
        placed: Arc<dyn Placements>,
        block: i64,
        seed: u64,
    ) -> Self {
        Self::over_base(base, block, seed).with(models, placed)
    }

    /// The last placed model contributing actual geometry at this true voxel.
    pub fn placement_at(&self, voxel: [i64; 3]) -> Option<Placement> {
        self.over(voxel, 1, |list| list.iter().rev().copied().find(|p| {
            let local = [0, 1, 2].map(|a| voxel[a] - p.origin[a]);
            let origin = local.map(|v| v.div_euclid(4) * 4);
            let bit = local[0].rem_euclid(4) + 4 * local[1].rem_euclid(4) + 16 * local[2].rem_euclid(4);
            self.models[p.model as usize].sample_block(origin, 1, &mut [0; 64], &mut [0.; 3]) & (1 << bit) != 0
        }))
    }

    /// The model's coarser views (made when first asked for).
    pub fn lod(&self, model: u32) -> &ModelLod {
        // Streaming workers can wait on this same OnceLock. Build on its
        // owner thread so a Rayon join cannot re-enter the initialization.
        self.lods[model as usize].get_or_init(|| {
            ModelLod::build_inner(self.models[model as usize].as_ref(), self.block, false)
        })
    }

    /// The layer's stand over the cube's ground, if cubes of this size go
    /// by it.
    fn stand_of(&self, layer: &Layer, origin: [i64; 3], size: i64) -> Option<Stand> {
        if size <= layer.placed.list_most() {
            return None;
        }
        // (a stretch is asked about several times running - is anything
        // in it, in which parts, what - and over every block of the
        // column: the last answers are kept)
        let (min, max) = ([origin[0], origin[2]], [origin[0] + size, origin[2] + size]);
        let who = layer.id;
        let generation = self.generation.load(Ordering::Acquire);
        let slot = (hash3([min[0], size, min[1]], who as u64) & 255) as usize;
        if let Some(st) = STOOD.with(|c| {
            let c = c.borrow();
            let e = &c[slot];
            (e.0 == generation && e.1 == who && e.2 == min && e.3 == max).then(|| e.4.clone())
        }) {
            return st;
        }
        let st = layer.placed.stand(min, max);
        STOOD.with(|c| c.borrow_mut()[slot] = (generation, who, min, max, st.clone()));
        st
    }

    /// Give `f` the placements (of the layers that are listed at this
    /// size) whose models reach into the cube at `origin`.
    fn over<R>(&self, origin: [i64; 3], size: i64, f: impl FnOnce(&[Placement]) -> R) -> R {
        // What stands over a square of ground is listed once for the
        // square, and for small cubes the square is four metres: every
        // cube in it, of every size up to that, at every height, is
        // answered from the one list. (Listed for each quarter-metre
        // footprint afresh, a forest's trees were a third of the time a
        // world took to build.)
        const SQUARE: i64 = 64;
        let wide = size.max(SQUARE);
        // Builder blocks align to their own edge. Sampling tools may ask for
        // an arbitrary cube crossing that grid; cache a square that contains it.
        let square_origin = |v: i64, edge: i64, span: i64| {
            let offset = v.rem_euclid(edge);
            if offset <= edge - span { v.saturating_sub(offset) } else { v }
        };
        let at = [square_origin(origin[0], wide, size), square_origin(origin[2], wide, size)];
        NEAR.with(|cell| {
            // (nothing that is asked while the list is held asks for it
            // again: `f` is given the placements and looks at models)
            let mut near = cell.borrow_mut();
            let near = &mut *near;
            let me = self.generation.load(Ordering::Acquire);
            if near.squares.is_empty() {
                near.squares.resize_with(KEPT, Default::default);
                near.wides.resize_with(KEPT, Default::default);
            }
            let slot = (hash3([at[0], wide, at[1]], me as u64) as usize) % KEPT;
            let hit = {
                let sq = &near.squares[slot];
                sq.0 == me && sq.1 == at && sq.2 == wide
            };
            if !hit {
                let Near { squares, wides, .. } = &mut *near;
                let square = &mut squares[slot];
                square.3.clear();
                for (i, layer) in self.layers.iter().enumerate() {
                    if self.stand_of(layer, origin, size).is_some() {
                        continue;
                    }
                    // the widest square this layer lists that this one
                    // is in (itself, if none is wider)
                    let most = layer.placed.list_most().max(wide);
                    let big = at.map(|v| square_origin(v, most, wide));
                    let kept = &mut wides[(hash3([big[0], most, big[1]], me as u64 ^ (i as u64 + 1) << 48) as usize) % KEPT];
                    if !(kept.0 == me && kept.1 == i as u32 && kept.2 == big && kept.3 == most) {
                        kept.4.clear();
                        let min = [big[0].saturating_sub(layer.reach[0] - 1), i64::MIN, big[1].saturating_sub(layer.reach[2] - 1)];
                        layer.placed.within(min, [big[0].saturating_add(most), i64::MAX, big[1].saturating_add(most)], &mut kept.4);
                        for p in &mut kept.4 {
                            p.model += layer.first;
                        }
                        (kept.0, kept.1, kept.2, kept.3) = (me, i as u32, big, most);
                    }
                    // those of them that can reach into this square
                    square.3.extend(kept.4.iter().filter(|p| {
                        p.origin[0].saturating_add(layer.reach[0]) > at[0]
                            && p.origin[0] < at[0].saturating_add(wide)
                            && p.origin[2].saturating_add(layer.reach[2]) > at[1]
                            && p.origin[2] < at[1].saturating_add(wide)
                    }));
                }
                (square.0, square.1, square.2) = (me, at, wide);
            }
            let Near { squares, list, .. } = &mut *near;
            list.clear();
            for p in &squares[slot].3 {
                let d = &self.sizes[p.model as usize];
                if p.origin[0] + d[0] > origin[0]
                    && p.origin[0] < origin[0] + size
                    && p.origin[1] + d[1] > origin[1]
                    && p.origin[1] < origin[1] + size
                    && p.origin[2] + d[2] > origin[2]
                    && p.origin[2] < origin[2] + size
                {
                    list.push(*p);
                }
            }
            f(&near.list)
        })
    }

    /// Has the placed model a voxel in the cube at `origin`? Exact for
    /// cubes up to four blocks (by the model's own cells and blocks);
    /// for larger ones, whether its box is in it.
    fn reaches(&self, p: &Placement, origin: [i64; 3], size: i64) -> bool {
        if let Some(model) = self.hand_models.get(p.model as usize) {
            return model.reaches([0, 1, 2].map(|a| origin[a] - p.origin[a]), size);
        }
        let lod = self.lod(p.model);
        let local = [origin[0] - p.origin[0], origin[1] - p.origin[1], origin[2] - p.origin[2]];
        // (cells of the model's own for cubes up to a block - of the
        // cube's size if it is one a model has cells of - and its blocks
        // beyond that)
        let unit = if size <= self.block { size.max(4) } else { self.block };
        if size > 4 * self.block {
            return true;
        }
        let lo = [local[0].div_euclid(unit), local[1].div_euclid(unit), local[2].div_euclid(unit)];
        let hi = [
            (local[0] + size - 1).div_euclid(unit),
            (local[1] + size - 1).div_euclid(unit),
            (local[2] + size - 1).div_euclid(unit),
        ];
        for z in lo[2]..=hi[2] {
            for y in lo[1]..=hi[1] {
                for x in lo[0]..=hi[0] {
                    let there = if unit == self.block {
                        lod.block_solid([x, y, z])
                    } else {
                        lod.cell([x * unit, y * unit, z * unit], unit).mats[0] != 0
                    };
                    if there {
                        return true;
                    }
                }
            }
        }
        false
    }

    /// For each layer that goes by how thickly its models stand over the
    /// cube at `origin`: the stand (its models numbered among all the
    /// world's), and whether any of them can reach into the cube.
    fn stands(&self, origin: [i64; 3], size: i64, mut f: impl FnMut(&Layer, &Stand, bool)) {
        for layer in &self.layers {
            let Some(mut st) = self.stand_of(layer, origin, size) else { continue };
            for m in &mut st.models {
                m.0 += layer.first;
            }
            let reaches = st.per_area > 0.0
                && (origin[1] as f64) < st.ground[1] + layer.reach[1] as f64
                && (origin[1] + size) as f64 > st.ground[0] - self.block as f64;
            f(layer, &st, reaches);
        }
    }

    /// One of a layer's models whose box is in the block at `origin` (of
    /// cells `cell` wide), if there is one: the cell its low corner is in,
    /// and what it is made of.
    fn one_in(&self, layer: &Layer, stand: &Stand, origin: [i64; 3], cell: i64) -> Option<(usize, u8)> {
        thread_local! {
            static LIST: std::cell::RefCell<Vec<Placement>> = const { std::cell::RefCell::new(Vec::new()) };
        }
        let size = 4 * cell;
        LIST.with(|list| {
            let mut list = list.borrow_mut();
            list.clear();
            if let Some(rule) = layer.placed.repeated() {
                // Only one witness per model can be needed. A coarse
                // block could span billions of identical instances.
                for &(model, _) in &stand.models {
                    let dims = self.sizes[(layer.first + model) as usize];
                    let lo = [0, 1, 2].map(|a| origin[a].saturating_sub(dims[a] - 1));
                    if let Some(group) = rule.copies(model, lo, origin.map(|v| v + size)) {
                        list.push(Placement { origin: group.last, model });
                    }
                }
            } else {
                layer.placed.within(
                    [origin[0] - layer.reach[0] + 1, i64::MIN / 4, origin[2] - layer.reach[2] + 1],
                    [origin[0] + size, i64::MAX / 4, origin[2] + size],
                    &mut list,
                );
            }
            list.iter().find_map(|p| {
                let model = p.model + layer.first;
                let d = &self.sizes[model as usize];
                if !(0..3).all(|a| p.origin[a] + d[a] > origin[a] && p.origin[a] < origin[a] + size) {
                    return None;
                }
                let k = [0, 1, 2].map(|a| ((p.origin[a] - origin[a]).max(0) / cell) as usize);
                let lod = self.lod(model);
                let of = lod.band(((origin[1] + k[1] as i64 * cell - p.origin[1]).max(0) / cell) * cell, cell).mats[0];
                (of != 0).then_some((k[0] + 4 * k[1] + 16 * k[2], of))
            })
        })
    }

    /// Dense horizontal rows have an absolute height. At landscape scale
    /// use the covered area in each cell, even above a void or cliff.
    /// Counting copies per cell keeps the outside of an array empty.
    fn strew_rows(&self, rule: &dyn RepeatedPlacements, first: u32, st: &Stand, origin: [i64; 3], cell: i64, mats: &mut [u8; 64], mask: &mut u64) {
        let area = cell as f64 * cell as f64;
        for (bit, material) in mats.iter_mut().enumerate() {
            let at = [0, 1, 2].map(|a| origin[a] + (((bit >> (2 * a)) & 3) as i64) * cell);
            for &(model, _) in &st.models {
                let dims = self.sizes[model as usize];
                let lo = [0, 1, 2].map(|a| at[a].saturating_sub(dims[a] - 1));
                let Some(group) = rule.copies(model - first, lo, at.map(|v| v + cell)) else { continue };
                let slice = self.lod(model).band((at[1] - group.first[1]).max(0), cell);
                let [nx, nz] = group.count;
                let cover = f64::from(slice.area) * f64::from(nx) * f64::from(nz) / area;
                let h = hash3(at, self.seed ^ cell as u64 ^ mix(u64::from(model)));
                if f64::from(unit(h)) < cover {
                    let palette = LodCell { cover: [0; 3], mats: slice.mats, share: slice.share };
                    let mat = palette.pick(unit(mix(h)));
                    if mat != 0 {
                        *mask |= 1u64 << bit;
                        *material = mat;
                    }
                }
            }
        }
    }

    /// A coarse block by how thickly models stand. Where the models are
    /// short beside the cell, the cell the ground is in shows them as
    /// often as they cover it seen from above; where they are tall, the
    /// cells over the ground are the models' slices at their heights,
    /// each there as often as a line down through it would meet one.
    fn strew(&self, st: &Stand, base: u64, origin: [i64; 3], cell: i64, mats: &mut [u8; 64], mask: &mut u64) {
        let tallest = st.models.iter().map(|&(m, _)| self.lod(m).height()).max().unwrap_or(0);
        let tint = 2 * tallest <= cell;
        // (the top of the cell the ground is in, where the base has no
        // ground in this block to say)
        let over_ground = (0.5 * (st.ground[0] + st.ground[1]) / cell as f64).ceil() as i64 * cell;
        for col in 0..16usize {
            let (x, z) = (col & 3, col >> 2);
            let top = (0..4usize).rev().find(|y| (base >> (x + 4 * y + 16 * z)) & 1 == 1);
            let (rows, foot) = match (tint, top) {
                (true, Some(y)) => (y..y + 1, origin[1] + y as i64 * cell),
                (true, None) => continue,
                (false, Some(y)) => (y + 1..4, origin[1] + (y as i64 + 1) * cell),
                (false, None) => (0..4, over_ground),
            };
            for y in rows {
                let bit = x + 4 * y + 16 * z;
                let up = origin[1] + y as i64 * cell - foot;
                if up < 0 || up >= tallest.max(1) {
                    continue;
                }
                // the models' slices at this height, each as thick on
                // the ground as it stands
                let mut cover = 0f32;
                for &(m, w) in &st.models {
                    cover += w * self.lod(m).band(up, cell).area;
                }
                let chance = 1.0 - (-st.per_area * cover).exp();
                if chance <= 0.0 {
                    continue;
                }
                let at = [origin[0] + x as i64 * cell, origin[1] + y as i64 * cell, origin[2] + z as i64 * cell];
                let h = hash3(at, self.seed ^ cell as u64);
                // which model's, by how much of the cover is its
                let mut pick = unit(mix(h ^ 5)) * cover;
                let mut band = Band::default();
                for &(m, w) in &st.models {
                    band = self.lod(m).band(up, cell);
                    pick -= w * band.area;
                    if pick < 0.0 {
                        break;
                    }
                }
                let of = LodCell { cover: [0; 3], mats: band.mats, share: band.share }.pick(unit(mix(h)));
                if of == 0 {
                    continue;
                }
                if unit(h) < chance {
                    *mask |= 1u64 << bit;
                    mats[bit] = of;
                }
            }
        }
    }
}

impl VoxelSource for Composed {
    fn allows_dominant_material(&self, o: [i64; 3], size: i64) -> bool {
        self.base.allows_dominant_material(o, size) && (self.hand_models.is_empty()
            || !self.over(o, size, |rows| rows.iter().any(|p| self.reaches(p, o, size))))
    }

    fn instance_block(&self) -> i64 {
        self.block
    }

    fn prefabs(&self) -> Vec<Arc<dyn Prefab>> {
        let mut all = self.base.prefabs();
        all.extend(self.models.iter().cloned());
        all
    }

    fn instance_at(&self, origin: [i64; 3]) -> Option<InstanceRef> {
        // A nested base can itself be a Composed. Release this view's
        // worker-local list before asking the base for its link or occupancy.
        let candidate = self.over(origin, self.block, |list| {
            if list.is_empty() {
                return None;
            }
            let mut here = list.iter().filter(|p| self.reaches(p, origin, self.block));
            Some(match (here.next(), here.next()) {
                (Some(p), None) if p.origin.iter().all(|v| v.rem_euclid(self.block) == 0) => {
                    let block = [0, 1, 2].map(|a| ((origin[a] - p.origin[a]) / self.block) as u32);
                    Some(InstanceRef { prefab: self.base_prefabs + p.model, block })
                }
                _ => None,
            })
        });
        match candidate {
            None => self.base.instance_at(origin),
            Some(Some(link)) if self.base.classify(origin, self.block) == RegionClass::Empty => Some(link),
            _ => None,
        }
    }

    fn classify(&self, origin: [i64; 3], size: i64) -> RegionClass {
        // The ground first: where it is mixed the cube is, whatever
        // stands in it; where it is solid through, what a model has in
        // it cannot be seen. Only empty air is asked about further - and
        // is still empty unless a model has a voxel in it (the air
        // between and above the crowns is most of a forest).
        let base = self.base.classify(origin, size);
        if base != RegionClass::Empty {
            // An authored wall embedded in solid ground can change its material.
            if matches!(base, RegionClass::Solid(_)) && !self.hand_models.is_empty()
                && self.over(origin, size, |list| list.iter().any(|p| self.reaches(p, origin, size))) {
                return RegionClass::Mixed;
            }
            return base;
        }
        let mut reached = false;
        self.stands(origin, size, |_, _, reaches| reached |= reaches);
        if reached || self.over(origin, size, |list| list.iter().any(|p| self.reaches(p, origin, size))) {
            return RegionClass::Mixed;
        }
        RegionClass::Empty
    }

    /// A block every cell of which came up empty has models in it all
    /// the same, if any reaches into it: each cell was filled as often as
    /// a ray through it would meet one, and none was. The tree keeps the
    /// block, with nothing drawn in it. (Its likeliest cell was filled
    /// instead once, so that the block was there to look into: a cube of
    /// a metre in every block of four that a tree's boughs reach was a
    /// tree half again as wide seen from the side, and a forest in cells
    /// of one to four metres 8/255 darker than its voxels.)
    fn kept_empty(&self, origin: [i64; 3], size: i64) -> bool {
        if self.base.kept_empty(origin, size) {
            return true;
        }
        if !left_empty(size / 4) {
            return false;
        }
        if self.over(origin, size, |list| list.iter().any(|p| self.reaches(p, origin, size))) {
            return true;
        }
        // (the layers that go by how thickly their models stand: asked
        // what they have placed, where the stand has any at this height)
        // Whether one of them is in fact in the block is only looked up
        // where it is in doubt and the block small: more than this may
        // be said to hold something that turns out to hold nothing (it
        // is then looked into, and nothing found), never less. (Looked
        // up always, a streamer's plan listed every plot of ground under
        // blocks hundreds of metres wide, a height apiece, sixty-four
        // times a node, and did not come to the end of one in a flight.)
        let cell = size / 4;
        self.layers.iter().any(|layer| {
            let Some(st) = self.stand_of(layer, origin, size) else { return false };
            st.per_area > 0.0
                && (origin[1] as f64) < st.ground[1] + layer.reach[1] as f64
                && (origin[1] + size) as f64 > st.ground[0] - self.block as f64
                && (size > 256
                    || st.per_area as f64 * (size as f64) * (size as f64) >= 0.5
                    || self.one_in(layer, &st, origin, cell).is_some())
        })
    }

    fn keeps_from(&self) -> i64 {
        KEEP_EMPTY_FROM.min(self.base.keeps_from())
    }

    fn keeps_to(&self) -> i64 {
        if self.base.keeps_from() == i64::MAX { KEEP_EMPTY_TO } else { KEEP_EMPTY_TO.max(self.base.keeps_to()) }
    }

    fn kept_slots(&self, origin: [i64; 3], size: i64) -> u64 {
        let mut mask = self.base.kept_slots(origin, size);
        let c = size / 4;
        if !left_empty(c / 4) || c < 4 {
            return mask;
        }
        let slot = |bit: i64| [origin[0] + (bit & 3) * c, origin[1] + ((bit >> 2) & 3) * c, origin[2] + (bit >> 4) * c];
        if size <= 64 && self.layers.iter().all(|l| size <= l.placed.list_most()) {
            // A cube small enough that everything over it is listed, and
            // in one square of ground: one listing for all 64 of its
            // slots. (Asked slot by slot, a streamer's first look through
            // a forest was three seconds of listing.)
            self.over(origin, size, |list| {
                for p in list {
                    for bit in 0..64i64 {
                        if (mask >> bit) & 1 == 0 && self.reaches(p, slot(bit), c) {
                            mask |= 1u64 << bit;
                        }
                    }
                }
            });
        } else {
            // (a larger one: slot by slot, as `kept_empty` has it - its
            // slots may go by how thickly things stand, not by a list.
            // Answered for the node from one listing as above, a
            // streamed tree lacked blocks of sixteen metres and of
            // sixty-four that a fresh one had.)
            // (... those of them, that is, at a height where anything
            // stands over the cube's ground at all: most of a large
            // cube's empty slots are air over the treetops, and asking
            // of each was a streamer's first look through the world
            // nine seconds long)
            let mut band: Option<(f64, f64)> = None;
            for layer in &self.layers {
                let b = match self.stand_of(layer, origin, size) {
                    Some(st) if st.per_area > 0.0 => (st.ground[0] - self.block as f64, st.ground[1] + layer.reach[1] as f64),
                    Some(_) => continue,
                    None => (f64::MIN, f64::MAX),
                };
                band = Some(match band {
                    Some(a) => (a.0.min(b.0), a.1.max(b.1)),
                    None => b,
                });
            }
            let Some((low, high)) = band else { return mask };
            for bit in 0..64i64 {
                let o = slot(bit);
                if (mask >> bit) & 1 == 0 && (o[1] as f64) < high && (o[1] + c) as f64 > low && self.kept_empty(o, c) {
                    mask |= 1u64 << bit;
                }
            }
        }
        mask
    }

    fn buried(&self, origin: [i64; 3], cell: i64, mats: &mut [u8; 64]) -> u64 {
        // (models are drawn whole: what is left out is the base's)
        self.base.buried(origin, cell, mats)
    }

    fn grounded(&self, origin: [i64; 3]) -> u64 {
        // (what is placed stands on the ground; it is not the ground)
        self.base.grounded(origin)
    }

    fn child_mask(&self, origin: [i64; 3], size: i64) -> u64 {
        let mut mask = self.base.child_mask(origin, size);
        if mask == u64::MAX {
            return mask;
        }
        let cs = size / 4;
        self.stands(origin, size, |_, st, reaches| {
            if reaches {
                // every child at a height its models may stand at
                let tallest = st.models.iter().map(|&(m, _)| self.lod(m).height()).max().unwrap_or(0);
                for y in 0..4i64 {
                    let lo = origin[1] + y * cs;
                    if (lo as f64) < st.ground[1] + tallest as f64 && (lo + cs) as f64 > st.ground[0] - self.block as f64 {
                        mask |= 0x000F_000F_000F_000Fu64 << (4 * y);
                    }
                }
            }
        });
        self.over(origin, size, |list| {
            for p in list {
                let d = &self.sizes[p.model as usize];
                let lo = [0, 1, 2].map(|a| (p.origin[a] - origin[a]).div_euclid(cs).clamp(0, 3));
                let hi = [0, 1, 2].map(|a| (p.origin[a] + d[a] - 1 - origin[a]).div_euclid(cs).clamp(0, 3));
                for z in lo[2]..=hi[2] {
                    for y in lo[1]..=hi[1] {
                        for x in lo[0]..=hi[0] {
                            let bit = 1u64 << (x + 4 * y + 16 * z);
                            // (a child the model's box is in but none of
                            // its voxels is still nothing)
                            if mask & bit == 0 && self.reaches(p, [origin[0] + x * cs, origin[1] + y * cs, origin[2] + z * cs], cs) {
                                mask |= bit;
                            }
                        }
                    }
                }
            }
        });
        mask
    }

    fn sample_block(&self, origin: [i64; 3], cell: i64, mats: &mut [u8; 64], normal: &mut [f32; 3]) -> u64 {
        let mut mask = self.base.sample_block(origin, cell, mats, normal);
        let ground = mask;
        self.stands(origin, 4 * cell, |layer, st, reaches| {
            if reaches {
                if let Some(rows) = layer.placed.repeated() {
                    self.strew_rows(rows, layer.first, st, origin, cell, mats, &mut mask);
                } else {
                    self.strew(st, ground, origin, cell, mats, &mut mask);
                }
            }
        });
        if mask == 0 && !left_empty(cell) {
            // A block that models are in is not left empty (where it is
            // not kept empty: see `KEEP_EMPTY_FROM`). How thickly things
            // stand does not say whether one is here - the tops of trees
            // on the slope below, in a block with nothing else in it,
            // are there or not by chance - so the layers that go by that
            // are asked what they have placed, where the stand has any
            // at this height, and a model whose box is in the block is
            // given the cell its corner is in.
            for layer in &self.layers {
                let Some(st) = self.stand_of(layer, origin, 4 * cell) else { continue };
                let may = st.per_area > 0.0
                    && (origin[1] as f64) < st.ground[1] + layer.reach[1] as f64
                    && (origin[1] + 4 * cell) as f64 > st.ground[0] - self.block as f64;
                if !may {
                    continue;
                }
                if let Some((bit, of)) = self.one_in(layer, &st, origin, cell) {
                    mask = 1u64 << bit;
                    mats[bit] = of;
                    break;
                }
            }
        }
        self.over(origin, 4 * cell, |list| {
            let mut likeliest = (0f32, 0usize, 0u8);
            for p in list {
                let local = [0, 1, 2].map(|a| origin[a] - p.origin[a]);
                if cell == 1 {
                    let mut theirs = [0u8; 64];
                    let mut n = [0f32; 3];
                    let mut m = self.models[p.model as usize].sample_block(local, 1, &mut theirs, &mut n);
                    mask |= m;
                    while m != 0 {
                        let bit = m.trailing_zeros() as usize;
                        m &= m - 1;
                        mats[bit] = theirs[bit];
                    }
                    continue;
                }
                let hand = self.hand_models.get(p.model as usize);
                let lod = self.lod(p.model);
                // the cells of the block the model's box is in
                let size = self.sizes[p.model as usize];
                let lo = [0, 1, 2].map(|a| (-local[a]).div_euclid(cell).clamp(0, 3));
                let hi = [0, 1, 2].map(|a| (size[a] - 1 - local[a]).div_euclid(cell).clamp(0, 3));
                for kz in lo[2]..=hi[2] {
                    for ky in lo[1]..=hi[1] {
                        for kx in lo[0]..=hi[0] {
                            let k = [kx, ky, kz];
                            let bit = (kx + 4 * ky + 16 * kz) as usize;
                            let at = [0, 1, 2].map(|a| local[a] + k[a] * cell);
                            let (chance, c) = if let Some(model) = hand {
                                let (chance, palette, _) = model.coarse(at, cell, lod);
                                (chance, palette)
                            } else if cell <= self.block {
                                let c = lod.cell(at, cell);
                                ((c.chance() * lod.gain(cell)).min(1.0), c)
                            } else {
                                // A cell larger than a block: the model's
                                // slice at that height, as much of it as
                                // stands over this cell's ground. (Made
                                // from every block of the model in the
                                // cell, each time, a forest's blocks of
                                // sixteen metres took a quarter of a
                                // millisecond apiece.)
                                let band = lod.band(at[1].max(0) / cell * cell, cell);
                                let part: f32 = [0, 2]
                                    .iter()
                                    .map(|&a| ((at[a] + cell).min(size[a]) - at[a].max(0)).max(0) as f32 / size[a] as f32)
                                    .product();
                                let cover = band.area * part / (cell * cell) as f32;
                                (1.0 - (-cover).exp(), LodCell { cover: [0; 3], mats: band.mats, share: band.share })
                            };
                            if chance <= 0.0 || c.mats[0] == 0 {
                                continue;
                            }
                            // (each model its own throw for the cell: sixteen
                            // bushes in a cell of four metres hide sixteen
                            // times what one does - with one throw for the
                            // cell they hid what the largest did)
                            let h = hash3(
                                [0, 1, 2].map(|a| origin[a] + k[a] * cell),
                                self.seed ^ cell as u64 ^ mix(hash3(p.origin, 0x51AB)),
                            );
                            let of = c.pick(unit(mix(h)));
                            if unit(h) < chance {
                                mask |= 1u64 << bit;
                                mats[bit] = of;
                            } else if chance > likeliest.0 {
                                likeliest = (chance, bit, of);
                            }
                        }
                    }
                }
            }
            // (where a block is not kept empty - see `KEEP_EMPTY_FROM` -
            // its likeliest cell stands for it)
            if mask == 0 && likeliest.0 > 0.0 && !left_empty(cell) {
                mask = 1u64 << likeliest.1;
                mats[likeliest.1] = likeliest.2;
            }
        });
        mask
    }
}

/// Identity of an individual scatter rule's worker-local plot memo.
#[derive(Debug)]
pub struct ScatterMemo(usize);

impl Default for ScatterMemo {
    fn default() -> Self {
        Self(fresh_id())
    }
}

/// Models strewn over the ground by rule: a grid of plots, in each of
/// which one model stands, or none, as a density says. The scene gives
/// the density and the ground's height; where each model stands, which
/// it is, and how the whole looks from any distance follow from that.
pub struct Scatter {
    /// Start with `Default::default()` for each new or revised rule.
    pub memo: ScatterMemo,
    /// The edge of a plot, in instance blocks (at least the widest model).
    pub plot: i64,
    /// The models that may stand, and how often each against the others.
    pub models: Vec<(u32, f32)>,
    pub seed: u64,
    /// How likely a plot is to hold a model, 0 to 1, at a point of the
    /// ground (x, z; voxels).
    pub density: Box<dyn Fn(f64, f64) -> f32 + Send + Sync>,
    /// The height of the ground there, voxels.
    pub ground: Box<dyn Fn(f64, f64) -> f64 + Send + Sync>,
    /// How far a model's corner is set below the ground, voxels (a
    /// model has that much root).
    pub sunk: i64,
    /// Set models at whole blocks of height, so that their blocks are
    /// shared (tall models with a root to spare: trees) - or at the
    /// ground's own height to the voxel (small ones: a boulder set half
    /// a metre out would be buried or afloat).
    pub whole_blocks: bool,
    pub block: i64,
}

thread_local! {
    /// Plots lately asked about, by scatter and plot: the same few are
    /// asked about by every block near them, at every level.
    static PLOTS: RefCell<Vec<(usize, i64, i64, Option<Placement>)>> = RefCell::new(vec![(0, i64::MIN, 0, None); 4096]);
}

impl Scatter {
    /// What stands in the plot at `(px, pz)` (in plots), if anything.
    fn plot_at(&self, px: i64, pz: i64) -> Option<Placement> {
        let slot = (hash3([px, 1, pz], self.memo.0 as u64) & 4095) as usize;
        if let Some(found) = PLOTS.with(|c| {
            let e = c.borrow()[slot];
            (e.0 == self.memo.0 && e.1 == px && e.2 == pz).then_some(e.3)
        }) {
            return found;
        }
        let p = self.plot_new(px, pz);
        PLOTS.with(|c| c.borrow_mut()[slot] = (self.memo.0, px, pz, p));
        p
    }

    fn plot_new(&self, px: i64, pz: i64) -> Option<Placement> {
        let h = hash3([px, 0, pz], self.seed);
        let edge = self.plot * self.block;
        // somewhere in the plot, on the grid of blocks
        let jx = (unit(mix(h ^ 1)) * self.plot as f32) as i64;
        let jz = (unit(mix(h ^ 2)) * self.plot as f32) as i64;
        let (x, z) = (px * edge + jx * self.block, pz * edge + jz * self.block);
        let (cx, cz) = (x as f64 + 0.5 * self.block as f64, z as f64 + 0.5 * self.block as f64);
        if unit(h) >= (self.density)(cx, cz) {
            return None;
        }
        let total: f32 = self.models.iter().map(|m| m.1).sum();
        let mut pick = unit(mix(h ^ 3)) * total;
        let mut model = self.models.last()?.0;
        for &(m, w) in &self.models {
            if pick < w {
                model = m;
                break;
            }
            pick -= w;
        }
        let mut y = (self.ground)(cx, cz).floor() as i64 - self.sunk;
        if self.whole_blocks {
            y = y.div_euclid(self.block) * self.block;
        }
        Some(Placement { model, origin: [x, y, z] })
    }
}

impl Placements for Scatter {
    fn within(&self, min: [i64; 3], max: [i64; 3], out: &mut Vec<Placement>) {
        let edge = self.plot * self.block;
        for pz in min[2].div_euclid(edge)..=(max[2] - 1).div_euclid(edge) {
            for px in min[0].div_euclid(edge)..=(max[0] - 1).div_euclid(edge) {
                if let Some(p) = self.plot_at(px, pz) {
                    if (0..3).all(|a| p.origin[a] >= min[a] && p.origin[a] < max[a]) {
                        out.push(p);
                    }
                }
            }
        }
    }

    fn stand(&self, min: [i64; 2], max: [i64; 2]) -> Option<Stand> {
        Some(self.stand_new(min, max))
    }
}

impl Scatter {
    fn stand_new(&self, min: [i64; 2], max: [i64; 2]) -> Stand {
        // The density and the ground at five points of the stretch: its
        // middle and the middles of its quarters. (Twenty-five, and a
        // world of the test scene took 4 s longer to build: the stretches
        // of sixteen metres alone are half a million, and each point is
        // the scene's own reckoning of its ground. The stretches inside
        // this one are asked about in their turn.)
        let mut sum = 0f32;
        let mut ground = [f64::MAX, f64::MIN];
        for (fx, fz) in [(0.5, 0.5), (0.25, 0.25), (0.75, 0.25), (0.25, 0.75), (0.75, 0.75)] {
            let x = min[0] as f64 + (max[0] - min[0]) as f64 * fx;
            let z = min[1] as f64 + (max[1] - min[1]) as f64 * fz;
            sum += (self.density)(x, z).clamp(0.0, 1.0);
            let g = (self.ground)(x, z);
            ground = [ground[0].min(g), ground[1].max(g)];
        }
        // (between the points the ground may lie as far again either way)
        let slack = (ground[1] - ground[0]) + self.sunk as f64;
        let total: f32 = self.models.iter().map(|m| m.1).sum();
        let edge = (self.plot * self.block) as f32;
        Stand {
            per_area: sum / 5.0 / (edge * edge),
            models: self.models.iter().map(|&(m, w)| (m, w / total.max(1e-9))).collect(),
            ground: [ground[0] - slack, ground[1] + slack],
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const BARK: u8 = 10;
    const LEAF: u8 = 11;
    const STONE: u8 = 3;

    /// A post with a ball of leaves on it: one block wide, two high.
    struct Bush;
    impl Bush {
        fn at(x: i64, y: i64, z: i64) -> u8 {
            if !(0..16).contains(&x) || !(0..32).contains(&y) || !(0..16).contains(&z) {
                return 0;
            }
            let d = [x as f64 - 7.5, y as f64 - 22.5, z as f64 - 7.5];
            if d[0] * d[0] + d[1] * d[1] + d[2] * d[2] <= 36.0 {
                // (not a solid ball: every other voxel)
                if (x + y + z) % 2 == 0 { LEAF } else { 0 }
            } else if (7..9).contains(&x) && (7..9).contains(&z) && y < 20 {
                BARK
            } else {
                0
            }
        }
    }
    impl Prefab for Bush {
        fn dims(&self) -> [u32; 3] {
            [1, 2, 1]
        }
        fn sample_block(&self, o: [i64; 3], cell: i64, mats: &mut [u8; 64], _n: &mut [f32; 3]) -> u64 {
            assert_eq!(cell, 1);
            let mut mask = 0u64;
            for i in 0..64usize {
                let m = Self::at(o[0] + (i & 3) as i64, o[1] + ((i >> 2) & 3) as i64, o[2] + (i >> 4) as i64);
                if m != 0 {
                    mask |= 1 << i;
                    mats[i] = m;
                }
            }
            mask
        }
    }

    /// Stone below voxel height 0.
    struct Ground;
    impl VoxelSource for Ground {
        fn classify(&self, o: [i64; 3], s: i64) -> RegionClass {
            if o[1] + s <= 0 {
                RegionClass::Solid(STONE)
            } else if o[1] >= 0 {
                RegionClass::Empty
            } else {
                RegionClass::Mixed
            }
        }
        fn sample_block(&self, o: [i64; 3], cell: i64, mats: &mut [u8; 64], _n: &mut [f32; 3]) -> u64 {
            let mut mask = 0u64;
            for i in 0..64usize {
                if o[1] + ((i >> 2) & 3) as i64 * cell < 0 {
                    mask |= 1 << i;
                    mats[i] = STONE;
                }
            }
            mask
        }
    }

    fn voxel(w: &dyn VoxelSource, p: [i64; 3]) -> u8 {
        let o = p.map(|v| v.div_euclid(4) * 4);
        let mut mats = [0u8; 64];
        let mut n = [0f32; 3];
        let mask = w.sample_block(o, 1, &mut mats, &mut n);
        let bit = (p[0] - o[0]) + 4 * (p[1] - o[1]) + 16 * (p[2] - o[2]);
        if (mask >> bit) & 1 != 0 { mats[bit as usize] } else { 0 }
    }

    fn world(list: Vec<Placement>) -> Composed {
        Composed::new(Arc::new(Ground), vec![Arc::new(Bush)], Arc::new(PlacementList::new(list)), 16, 7)
    }

    #[test]
    fn sibling_models_share_lods_and_keep_independent_worker_memos() {
        use std::sync::atomic::AtomicBool;
        struct Switch(AtomicBool);
        impl Placements for Switch {
            fn within(&self, min: [i64; 3], max: [i64; 3], out: &mut Vec<Placement>) {
                if self.0.load(Ordering::Relaxed) && (0..3).all(|a| min[a] <= 0 && max[a] > 0) {
                    out.push(Placement { model: 0, origin: [0; 3] });
                }
            }
            fn stand(&self, _: [i64; 2], _: [i64; 2]) -> Option<Stand> {
                Some(Stand { per_area: self.0.load(Ordering::Relaxed) as u8 as f32, ..Default::default() })
            }
        }
        let switched = Arc::new(Switch(AtomicBool::new(false)));
        let original = world(vec![Placement { model: 0, origin: [0; 3] }]);
        let sibling = original.sibling(|_, _| switched.clone());
        assert!(std::ptr::eq(original.lod(0), sibling.lod(0)));
        assert_eq!(voxel(&original, [7, 0, 7]), BARK);
        let (warm, observed) = std::sync::mpsc::channel();
        let (changed, proceed) = std::sync::mpsc::channel();
        std::thread::scope(|scope| {
            let view = &sibling;
            let worker = scope.spawn(move || {
                let sample = || (
                    voxel(view, [7, 0, 7]),
                    view.stand_of(&view.layers[0], [0; 3], 256).unwrap().per_area,
                );
                warm.send(sample()).unwrap();
                proceed.recv().unwrap();
                sample()
            });
            assert_eq!(observed.recv().unwrap(), (0, 0.));
            switched.0.store(true, Ordering::Relaxed);
            sibling.bump();
            changed.send(()).unwrap();
            assert_eq!(worker.join().unwrap(), (BARK, 1.));
        });
    }

    #[test]
    fn same_seed_scatters_memoize_their_own_rules() {
        let make = |height| Scatter {
            memo: Default::default(), plot: 1, models: vec![(0, 1.)], seed: 7,
            density: Box::new(|_, _| 1.), ground: Box::new(move |_, _| height),
            sunk: 0, whole_blocks: false, block: 16,
        };
        let (a, b) = (make(4.), make(37.));
        for s in [&a, &b, &a] {
            assert_eq!(s.plot_at(2, -3), s.plot_new(2, -3));
        }
    }

    #[test]
    fn a_model_knows_itself_at_every_size() {
        let lod = ModelLod::build(&Bush, 16);
        // the block the ball is in: the lines through it that meet a
        // leaf are those through the ball's disc - 36 pi of 256, 113 of
        // 255 - and leaf is nearly all there is to meet
        let ball = lod.cell([0, 16, 0], 16);
        assert!(ball.cover.iter().all(|&c| (105..=120).contains(&c)), "{ball:?}");
        assert_eq!(ball.mats[0], LEAF);
        assert!(ball.share[0] > 200);
        // the block the post is in: seen from the side, an eighth of the
        // lines meet it; from above, four voxels of 256 (and the ball's
        // underside)
        let post = lod.cell([0, 0, 0], 16);
        assert_eq!(post.mats[0], BARK);
        assert!(post.cover[0] > 20 && post.cover[0] < 45, "{post:?}");
        // a quarter-metre cell clear of both is empty; one on the post is not
        assert_eq!(lod.cell([0, 0, 0], 4), LodCell::default());
        assert_eq!(lod.cell([4, 0, 4], 4).mats[0], BARK);
        // larger than a block: both blocks as one
        let whole = lod.cell([0, 0, 0], 64);
        assert!(whole.cover[1] > 0 && whole.mats[0] == LEAF && whole.mats[1] == BARK, "{whole:?}");
        assert!(lod.block_solid([0, 1, 0]) && !lod.block_solid([1, 0, 0]));
    }

    #[test]
    fn voxels_are_the_model_on_the_ground() {
        let w = world(vec![Placement { model: 0, origin: [32, 0, 48] }, Placement { model: 0, origin: [64, -16, 48] }]);
        for (x, y, z) in [(0, 0, 0), (7, 3, 7), (7, 22, 7), (8, 22, 7), (2, 22, 2), (15, 31, 15), (7, 19, 8)] {
            assert_eq!(voxel(&w, [32 + x, y, 48 + z]), Bush::at(x, y, z), "at {x},{y},{z}");
        }
        assert_eq!(voxel(&w, [20, -1, 20]), STONE);
        assert_eq!(voxel(&w, [20, 0, 20]), 0);
        // (one set a block into the ground: its post is in the stone,
        // its ball over it)
        assert_eq!(voxel(&w, [64 + 7, -3, 48 + 7]), BARK);
        assert_eq!(voxel(&w, [64 + 3, -3, 48 + 3]), STONE);
        assert_eq!(voxel(&w, [64 + 7, 6, 48 + 7]), Bush::at(7, 22, 7));
        // a block of one model clear of the ground is that model's own;
        // one with ground in it, or with nothing of the model, is not
        assert_eq!(w.instance_at([32, 16, 48]), Some(InstanceRef { prefab: 0, block: [0, 1, 0] }));
        assert_eq!(w.instance_at([32, 0, 48]), Some(InstanceRef { prefab: 0, block: [0, 0, 0] }));
        assert_eq!(w.instance_at([64, -16, 48]), None);
        assert_eq!(w.instance_at([64, 0, 48]), Some(InstanceRef { prefab: 0, block: [0, 1, 0] }));
        assert_eq!(w.instance_at([0, 16, 0]), None);
        assert_eq!(w.classify([32, 16, 48], 16), RegionClass::Mixed);
        assert_eq!(w.classify([0, 64, 0], 16), RegionClass::Empty);
        assert_eq!(w.classify([0, -64, 0], 64), RegionClass::Solid(STONE));
    }

    #[test]
    fn coarser_cells_are_made_of_the_model() {
        // a field of them, a metre apart
        let mut list = Vec::new();
        for i in 0..24i64 {
            for j in 0..24i64 {
                list.push(Placement { model: 0, origin: [i * 16, 0, j * 16] });
            }
        }
        let w = world(list);
        let lod = w.lod(0);
        let mut mats = [0u8; 64];
        let mut n = [0f32; 3];
        for cell in [4i64, 16, 64] {
            // how often cells in the layer of the balls are filled, and
            // with what, against what the model says of itself there
            let (mut filled, mut cells, mut leaf, mut expect) = (0u32, 0u32, 0u32, 0f64);
            let edge = 4 * cell;
            for bz in 0..(24 * 16 / edge) {
                for bx in 0..(24 * 16 / edge) {
                    for by in 0..(32 / edge).max(1) {
                        let o = [bx * edge, by * edge, bz * edge];
                        let mask = w.sample_block(o, cell, &mut mats, &mut n);
                        for i in 0..64i64 {
                            let c = [o[0] + (i & 3) * cell, o[1] + ((i >> 2) & 3) * cell, o[2] + (i >> 4) * cell];
                            // (the layer the balls are in; a cell of four
                            // metres holds all of a bush)
                            if (cell <= 16 && (c[1] < 16 || c[1] >= 32)) || (cell > 16 && c[1] != 0) {
                                continue;
                            }
                            cells += 1;
                            let local = [c[0].rem_euclid(16), c[1], c[2].rem_euclid(16)];
                            // (as often as a line through the cell meets the
                            // model, by the size's gain: see `calibrate`)
                            expect += if cell <= 16 {
                                (lod.cell(local, cell).chance() * lod.gain(cell)).min(1.0) as f64
                            } else {
                                f64::NAN
                            };
                            if (mask >> i) & 1 == 1 {
                                filled += 1;
                                leaf += (mats[i as usize] == LEAF) as u32;
                            }
                        }
                        // a block that comes back empty, and is not one
                        // to keep and look into again, holds no voxel
                        if mask == 0 && !w.kept_empty(o, edge) {
                            for (dx, dy, dz) in [(7, 22, 7), (7, 3, 7), (2, 22, 7)] {
                                let p = [o[0] + dx % edge, o[1] + dy % edge, o[2] + dz % edge];
                                assert_eq!(voxel(&w, p), 0, "block {o:?} of {cell} came back empty");
                            }
                        }
                    }
                }
            }
            if cell <= 16 {
                let (got, want) = (filled as f64 / cells as f64, expect / cells as f64);
                assert!((got - want).abs() < 0.03 + 0.1 * want, "cells of {cell}: {got:.3} filled, the model says {want:.3}");
                assert!(leaf as f64 > 0.9 * filled as f64, "cells of {cell}: {leaf} of {filled} leaf");
            } else {
                assert!(filled > 0, "cells of {cell}: none filled");
            }
        }
    }

    #[test]
    fn a_grid_of_voxels_is_a_model() {
        // a boulder, given as nothing but its voxels
        let boulder = VoxelModel::from_fn([20, 12, 20], 16, |x, y, z| {
            let d = [x as f32 - 9.5, (y as f32 - 5.5) * 1.6, z as f32 - 9.5];
            if d[0] * d[0] + d[1] * d[1] + d[2] * d[2] < 90.0 { STONE } else { 0 }
        });
        assert_eq!(boulder.dims(), [2, 1, 2]);
        let w = Composed::new(
            Arc::new(Ground),
            vec![Arc::new(boulder)],
            Arc::new(PlacementList::new([Placement { model: 0, origin: [16, 0, 16] }])),
            16,
            1,
        );
        assert_eq!(voxel(&w, [16 + 9, 5, 16 + 9]), STONE);
        assert_eq!(voxel(&w, [16, 11, 16]), 0, "a corner of its box");
        assert_eq!(voxel(&w, [16 + 9, 12, 16 + 9]), 0, "over it");
        // ... and the engine has it at a metre and at four without being told
        assert!(w.lod(0).cell([0, 0, 0], 16).chance() > 0.3);
        let mut mats = [0u8; 64];
        let mut n = [0f32; 3];
        assert!(w.sample_block([0, 0, 0], 16, &mut mats, &mut n) != 0 || w.kept_empty([0, 0, 0], 64));
        // In cells of four metres it is there as often as a line down
        // through one would meet it - seldom - and where it is not, the
        // block it is in is one to keep and look into again; a block it
        // is not in, is not.
        if w.sample_block([0, 0, 0], 64, &mut mats, &mut n) == 0 {
            assert!(w.kept_empty([0, 0, 0], 256));
        }
        assert!(w.kept_empty([0, 0, 0], 64) || w.sample_block([0, 0, 0], 16, &mut mats, &mut n) != 0);
        assert!(!w.kept_empty([1024, 0, 1024], 256));
    }

    #[test]
    fn a_wide_stretch_goes_by_how_thickly_they_stand() {
        let scatter = || Scatter {
            memo: Default::default(),
            plot: 2,
            models: vec![(0, 1.0)],
            seed: 11,
            density: Box::new(|_, _| 0.5),
            ground: Box::new(|_, _| 0.0),
            sunk: 0,
            whole_blocks: true,
            block: 16,
        };
        let st = scatter().stand([0, 0], [4096, 4096]).unwrap();
        assert!((st.per_area - 0.5 / 1024.0).abs() < 1e-7 && st.models == vec![(0, 1.0)]);
        // a bush is two metres tall. In cells of sixteen the cell the
        // ground is in shows bush as often as bushes cover the ground;
        // nothing is put above it.
        let w = Composed::new(Arc::new(Ground), vec![Arc::new(Bush)], Arc::new(scatter()), 16, 7);
        let area = w.lod(0).band(0, 256).area;
        assert!(area > 100.0 && area < 140.0, "a bush covers {area} voxels of ground");
        let want = 1.0 - (-st.per_area * area).exp();
        let mut mats = [0u8; 64];
        let mut n = [0f32; 3];
        let (mut tinted, mut cells) = (0u32, 0u32);
        for bz in 0..24i64 {
            for bx in 0..24i64 {
                let m = w.sample_block([bx * 1024, -1024, bz * 1024], 256, &mut mats, &mut n);
                assert_eq!(m, u64::MAX, "the ground is all there");
                for i in 0..64usize {
                    let top = (i >> 2) & 3 == 3;
                    assert!(top || mats[i] == STONE, "only the top is touched");
                    if top {
                        cells += 1;
                        tinted += (mats[i] != STONE) as u32;
                    }
                }
                // (over it: the bushes stand in that block, and it is
                // not empty where there is one - one cell says so, or
                // the block is kept with none: `KEEP_EMPTY_FROM`)
                let over = w.sample_block([bx * 1024, 0, bz * 1024], 256, &mut mats, &mut n);
                assert!(over.count_ones() <= 1, "over the ground: {over:x}");
            }
        }
        let got = tinted as f32 / cells as f32;
        assert!((got - want).abs() < 0.2 * want, "{got:.4} of the ground shows bush; they cover {want:.4}");
        // a region models may stand in is not all one thing; one far
        // above them is what the base says
        assert_eq!(w.classify([0, 0, 0], 1024), RegionClass::Mixed);
        assert_eq!(w.classify([0, 4096, 0], 1024), RegionClass::Empty);
        assert_eq!(w.classify([0, -8192, 0], 1024), RegionClass::Solid(STONE));
        // tall beside the cell (a model eight blocks high in cells of
        // four metres... here: of sixteen, with a tower): cells over the
        // ground carry it
        let tower = VoxelModel::from_fn([16, 1024, 16], 16, |x, _, z| if x < 8 && z < 8 { BARK } else { 0 });
        let sc = Scatter { density: Box::new(|_, _| 1.0), ..scatter() };
        let w = Composed::new(Arc::new(Ground), vec![Arc::new(tower)], Arc::new(sc), 16, 7);
        let (mut up, mut total) = (0u32, 0u32);
        for bz in 0..12i64 {
            for bx in 0..12i64 {
                let m = w.sample_block([bx * 1024, 0, bz * 1024], 256, &mut mats, &mut n);
                total += 64;
                up += m.count_ones();
                for i in (0..64).filter(|i| (m >> i) & 1 == 1) {
                    assert_eq!(mats[i], BARK);
                }
            }
        }
        // a tower in every plot of 32 x 32 covers 64 of its 1024 voxels
        // of ground: 1 - exp(-1/16), six in a hundred
        let got = up as f32 / total as f32;
        assert!((got - 0.0606).abs() < 0.012, "{got:.4} of the cells over the ground are tower");
    }

    /// (to look at: the scene's trees as the engine has them at each size)
    #[test]
    #[ignore]
    fn tree_gains() {
        let trees: Vec<Arc<dyn Prefab>> = vec![Arc::new(Bush)];
        for k in 0..trees.len() {
            let t = &trees[k];
            let lod = ModelLod::build(t.as_ref(), 16);
            let d = lod.dims;
            // filled as often as chance x gain: mean over the cells with any chance
            let mut line = format!("tree {k}: {}x{}x{} blocks, gain {:?}", d[0], d[1], d[2], lod.gain);
            for (l, cells) in lod.levels.iter().enumerate() {
                let some: Vec<f32> = cells.iter().map(|c| c.chance()).filter(|&c| c > 0.0).collect();
                let mean = some.iter().sum::<f32>() / some.len().max(1) as f32;
                let cover: [f32; 3] = [0, 1, 2].map(|a| {
                    let v: Vec<f32> = cells.iter().filter(|c| c.chance() > 0.0).map(|c| c.cover[a] as f32 / 255.0).collect();
                    v.iter().sum::<f32>() / v.len().max(1) as f32
                });
                line += &format!(" | size {}: {} cells, mean chance {:.2}, cover x {:.2} y {:.2} z {:.2}", 4 << (2 * l), some.len(), mean, cover[0], cover[1], cover[2]);
            }
            println!("{line}");
        }
    }

    /// (to look at: one of the scene's trees alone, in cells of a metre -
    /// how many are filled, against how many its chances say)
    #[test]
    #[ignore]
    fn a_tree_in_metre_cells() {
        struct Air;
        impl VoxelSource for Air {
            fn classify(&self, _: [i64; 3], _: i64) -> RegionClass {
                RegionClass::Empty
            }
            fn sample_block(&self, _: [i64; 3], _: i64, _: &mut [u8; 64], _: &mut [f32; 3]) -> u64 {
                0
            }
        }
        let trees: Vec<Arc<dyn Prefab>> = vec![Arc::new(Bush)];
        for which in 0..trees.len() {
            let (mut filled, mut blocks_with, mut forced_like, mut expect) = (0u32, 0u32, 0u32, 0f64);
            let mut cols = std::collections::HashSet::new();
            let seeds = 16u64;
            for seed in 0..seeds {
                let w = Composed::new(
                    Arc::new(Air),
                    trees.clone(),
                    Arc::new(PlacementList::new([Placement { model: which as u32, origin: [64, 64, 64] }])),
                    16,
                    seed,
                );
                let lod = w.lod(which as u32);
                let d = lod.dims;
                if seed == 0 {
                    for z in 0..d[2] {
                        for y in 0..d[1] {
                            for x in 0..d[0] {
                                expect += (lod.cell([x * 16, y * 16, z * 16], 16).chance() * lod.gain(16)).min(1.0) as f64;
                            }
                        }
                    }
                }
                let mut mats = [0u8; 64];
                let mut n = [0f32; 3];
                for bz in 0..(d[2] + 8) / 4 + 2 {
                    for by in 0..(d[1] + 8) / 4 + 2 {
                        for bx in 0..(d[0] + 8) / 4 + 2 {
                            let m = w.sample_block([bx * 64, by * 64, bz * 64], 16, &mut mats, &mut n);
                            filled += m.count_ones();
                            blocks_with += (m != 0) as u32;
                            forced_like += (m.count_ones() == 1) as u32;
                            let mut mm = m;
                            while mm != 0 {
                                let bit = mm.trailing_zeros() as i64;
                                mm &= mm - 1;
                                cols.insert((seed, bx * 4 + (bit & 3), bz * 4 + (bit >> 4)));
                            }
                        }
                    }
                }
            }
            let lod = ModelLod::build(trees[which].as_ref(), 16);
            println!(
                "tree {which}: {} cells filled a tree ({} by its chances), in {} blocks of 4 m ({} of them with one cell); from above it covers {} m2, the voxels {} m2",
                filled as f32 / seeds as f32,
                expect as f32,
                blocks_with as f32 / seeds as f32,
                forced_like as f32 / seeds as f32,
                cols.len() as f32 / seeds as f32,
                lod.band(0, 4096).area / 256.0
            );
        }
    }

    /// (to look at: what a tree hides seen from several directions, in
    /// voxels and in metre cells each filled by its chance)
    #[test]
    #[ignore]
    fn a_tree_seen_aslant() {
        let trees: Vec<Arc<dyn Prefab>> = vec![Arc::new(Bush)];
        for which in 0..trees.len() {
            let t = &trees[which];
            let lod = ModelLod::build(t.as_ref(), 16);
            let d = lod.dims;
            let n = [d[0] * 16, d[1] * 16, d[2] * 16];
            let mut vox = vec![false; (n[0] * n[1] * n[2]) as usize];
            let mut mats = [0u8; 64];
            let mut nn = [0f32; 3];
            for z in (0..n[2]).step_by(4) {
                for y in (0..n[1]).step_by(4) {
                    for x in (0..n[0]).step_by(4) {
                        let mut m = t.sample_block([x, y, z], 1, &mut mats, &mut nn);
                        while m != 0 {
                            let b = m.trailing_zeros() as i64;
                            m &= m - 1;
                            vox[((x + (b & 3)) + n[0] * ((y + ((b >> 2) & 3)) + n[1] * (z + (b >> 4)))) as usize] = true;
                        }
                    }
                }
            }
            let fine = |p: [f32; 3]| -> bool {
                let q = p.map(|v| v.floor() as i64);
                (0..3).all(|a| q[a] >= 0 && q[a] < n[a]) && vox[(q[0] + n[0] * (q[1] + n[1] * q[2])) as usize]
            };
            let mut line = format!("tree {which}:");
            for (name, el, az) in [("from above", 90f32, 0f32), ("from the side", 0.0, 0.0), ("38 deg down", 38.0, 45.0), ("sun, 35 deg", 35.0, 200.0)] {
                let (se, ce) = el.to_radians().sin_cos();
                let (sa, ca) = az.to_radians().sin_cos();
                let dir = [ce * ca, -se, ce * sa];
                // two axes across the direction
                let up = if se.abs() > 0.99 { [1.0, 0.0, 0.0] } else { [0.0, 1.0, 0.0] };
                let cross = |a: [f32; 3], b: [f32; 3]| [a[1] * b[2] - a[2] * b[1], a[2] * b[0] - a[0] * b[2], a[0] * b[1] - a[1] * b[0]];
                let norm = |a: [f32; 3]| {
                    let l = (a[0] * a[0] + a[1] * a[1] + a[2] * a[2]).sqrt();
                    a.map(|v| v / l)
                };
                let u = norm(cross(dir, up));
                let v = cross(dir, u);
                let c = [n[0] as f32 * 0.5, n[1] as f32 * 0.5, n[2] as f32 * 0.5];
                let r = (c[0] * c[0] + c[1] * c[1] + c[2] * c[2]).sqrt();
                let (mut hit_fine, mut hit_coarse) = (0u32, 0f32);
                let seeds = 6u64;
                let steps = (2.0 * r / 0.5) as i32;
                let mut k = -r;
                while k < r {
                    let mut j = -r;
                    while j < r {
                        let o = [0, 1, 2].map(|a| c[a] + u[a] * j + v[a] * k - dir[a] * r);
                        let mut f = false;
                        let mut cells: Vec<[i64; 3]> = Vec::new();
                        for s in 0..steps {
                            let p = [0, 1, 2].map(|a| o[a] + dir[a] * 0.5 * s as f32);
                            f |= fine(p);
                            let q = p.map(|x| (x / 16.0).floor() as i64);
                            if (0..3).all(|a| q[a] >= 0 && q[a] < d[a]) && cells.last() != Some(&q) {
                                cells.push(q);
                            }
                        }
                        hit_fine += f as u32;
                        for seed in 0..seeds {
                            let h = cells.iter().any(|q| {
                                let ch = (lod.cell([q[0] * 16, q[1] * 16, q[2] * 16], 16).chance() * lod.gain(16)).min(1.0);
                                ch > 0.0 && unit(hash3(*q, seed)) < ch
                            });
                            hit_coarse += h as u32 as f32 / seeds as f32;
                        }
                        j += 1.0;
                    }
                    k += 1.0;
                }
                line += &format!(" | {name}: {:.1} m2 in voxels, {:.1} in metre cells", hit_fine as f32 / 256.0, hit_coarse / 256.0);
            }
            println!("{line}");
        }
    }

    /// Placements that count how often they are asked.
    struct Counting(PlacementList, std::sync::atomic::AtomicU32, i64);
    impl Placements for Counting {
        fn within(&self, min: [i64; 3], max: [i64; 3], out: &mut Vec<Placement>) {
            self.1.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            self.0.within(min, max, out)
        }
        fn list_most(&self) -> i64 {
            self.2
        }
    }

    #[test]
    fn a_square_is_listed_once() {
        let list = PlacementList::new([Placement { model: 0, origin: [32, 0, 48] }]);
        let placed = Arc::new(Counting(list, std::sync::atomic::AtomicU32::new(0), 256));
        let w = Composed::new(Arc::new(Ground), vec![Arc::new(Bush)], placed.clone(), 16, 7);
        let mut mats = [0u8; 64];
        let mut n = [0f32; 3];
        // every block of voxels, of quarter metres and of metres in a cube
        // of sixteen metres, asked about as a builder asks
        for (cell, step) in [(1i64, 4i64), (4, 16), (16, 64)] {
            for z in (0..256).step_by(step as usize) {
                for y in (0..64).step_by(step as usize) {
                    for x in (0..256).step_by(step as usize) {
                        let o = [x, y, z];
                        w.classify(o, 4 * cell);
                        w.child_mask(o, 4 * cell);
                        w.sample_block(o, cell, &mut mats, &mut n);
                    }
                }
            }
        }
        let asked = placed.1.load(std::sync::atomic::Ordering::Relaxed);
        assert!(asked <= 2, "the placements were asked {asked} times for one square of sixteen metres");
    }

    #[test]
    fn strewn_by_rule() {
        let s = Scatter {
            memo: Default::default(),
            plot: 2,
            models: vec![(0, 1.0)],
            seed: 3,
            density: Box::new(|x, _| if x < 2048.0 { 0.5 } else { 0.0 }),
            ground: Box::new(|x, _| 40.0 + x * 0.01),
            sunk: 4,
            whole_blocks: true,
            block: 16,
        };
        let mut all = Vec::new();
        s.within([0, -1000, 0], [4096, 1000, 4096], &mut all);
        // half the plots of the half that has any: 64 x 128 plots
        let plots = 64.0 * 128.0;
        assert!((all.len() as f64 - 0.5 * plots).abs() < 0.05 * plots, "{} placed", all.len());
        assert!(all.iter().all(|p| p.origin[0] < 2048 && p.origin.iter().all(|v| v % 16 == 0)));
        assert!(all.iter().all(|p| (32..64).contains(&p.origin[1])), "on the ground, a little sunk");
        // any box of it gives the same ones
        let mut part = Vec::new();
        s.within([512, -1000, 512], [1024, 1000, 768], &mut part);
        let want: Vec<_> = all
            .iter()
            .filter(|p| p.origin[0] >= 512 && p.origin[0] < 1024 && p.origin[2] >= 512 && p.origin[2] < 768)
            .collect();
        assert_eq!(part.len(), want.len());
        assert!(part.iter().all(|p| want.contains(&p)));
    }
}
