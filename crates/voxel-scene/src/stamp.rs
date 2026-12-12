//! Dense, named-palette selections cut from the composited fine grid.
//! The same samples back the 3D preview, brush paste and model export.
use crate::{Change, Scene};
use anyhow::{ensure, Context, Result};
use rayon::prelude::*;
use std::sync::Arc;
use voxel_engine::{
    edit::{Edited, Shape},
    material::MaterialRegistry,
    place::{AxisRotation, VoxelModel},
    source::VoxelSource,
};

/// Bound temporary memory and the possible number of partly touched chunks.
pub const MAX_STAMP_CELLS: u64 = 8 * 1024 * 1024;
const MAX_EDGE: u64 = 4096;

#[derive(Clone)]
pub struct VoxelStamp {
    data: Arc<VoxelModel>,
    names: Arc<[(u8, String)]>,
    solid: usize,
}

impl std::fmt::Debug for VoxelStamp {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("VoxelStamp")
            .field("size", &self.size())
            .field("solid", &self.solid)
            .field("names", &self.names)
            .finish_non_exhaustive()
    }
}

impl PartialEq for VoxelStamp {
    fn eq(&self, other: &Self) -> bool {
        self.names == other.names
            && (Arc::ptr_eq(&self.data, &other.data)
                || (self.data.grid() == other.data.grid()
                    && self.data.voxels() == other.data.voxels()))
    }
}

impl VoxelStamp {
    pub fn size(&self) -> [u32; 3] {
        self.data.grid().size
    }
    pub fn occupied(&self) -> usize {
        self.solid
    }
    pub fn palette(&self) -> &[(u8, String)] {
        &self.names
    }

    pub fn dimensions(lo: [i64; 3], hi: [i64; 3]) -> Result<[u32; 3]> {
        Shape::Box { lo, hi }.validate()?;
        let size = [0, 1, 2].map(|a| hi[a].abs_diff(lo[a]) + 1);
        ensure!(
            size.iter().all(|&n| n <= MAX_EDGE),
            "Region edges can have at most {MAX_EDGE} voxels"
        );
        ensure!(
            size.iter().product::<u64>() <= MAX_STAMP_CELLS,
            "Region exceeds {MAX_STAMP_CELLS} voxels"
        );
        Ok(size.map(|n| n as u32))
    }

    /// Rotate by a signed permutation, without sampling or rounding.
    pub fn rotated(&self, turn: AxisRotation) -> Result<Self> {
        Ok(Self {
            data: Arc::new(self.data.rotated(turn)?),
            ..self.clone()
        })
    }

    /// Interpret stored materials by name, even if palette slots have moved.
    pub fn model(&self, scene: &Scene) -> Result<Arc<VoxelModel>> {
        self.remap(scene.materials(), scene.frame().block)
    }

    pub(crate) fn remap(&self, palette: &MaterialRegistry, block: i64) -> Result<Arc<VoxelModel>> {
        let grid = self.data.grid();
        let mut changed = block != grid.block;
        let mut mapping = [0u8; 256];
        for &(slot, ref name) in self.names.iter() {
            let new = palette
                .id(name)
                .with_context(|| format!("Paste needs material {name:?}"))?;
            mapping[usize::from(slot)] = new;
            changed |= new != slot;
        }
        if !changed {
            return Ok(self.data.clone());
        }
        let cells = self
            .data
            .voxels()
            .iter()
            .map(|&m| mapping[usize::from(m)])
            .collect();
        Ok(Arc::new(
            VoxelModel::from_voxels(grid.size, block, cells)?.with_pivot(grid.pivot)?,
        ))
    }

    pub(crate) fn bounds(&self, lo: [i64; 3]) -> Shape {
        let size = self.size();
        Shape::Box {
            lo,
            hi: std::array::from_fn(|a| lo[a].saturating_add(i64::from(size[a]) - 1)),
        }
    }

    /// An ordinary undoable brush operation. Coordinates are absolute fine
    /// voxel indices. With include_air, empty cells erase existing content.
    pub fn paste(&self, layer: &str, lo: [i64; 3], include_air: bool) -> Change {
        Change::Paste {
            layer: layer.into(),
            lo,
            stamp: self.clone(),
            include_air,
        }
    }
}

/// Read off the viewer thread. Sparse stores may have to fetch cold pages.
pub struct StampCapture {
    lo: [i64; 3],
    size: [u32; 3],
    source: Arc<Edited>,
    versions: Vec<(Arc<Edited>, u64)>,
    palette: MaterialRegistry,
    block: i64,
}

impl Scene {
    /// Inclusive boundaries in signed fine voxels. Sampling follows the
    /// generator, placements and saved brush overlays, excluding actors.
    pub fn plan_copy_voxels(&self, lo: [i64; 3], hi: [i64; 3]) -> Result<StampCapture> {
        ensure!(!self.playing(), "Stop Play before copying authored voxels");
        let size = VoxelStamp::dimensions(lo, hi)?;
        self.edit_storage_status()?;
        let source = self.voxels()?;
        let mut versions = Vec::new();
        for name in self.edit_layer_names() {
            let layer = self.edit_layer(name)?;
            let revision = layer.revision();
            versions.push((layer, revision));
        }
        Ok(StampCapture {
            lo,
            size,
            source,
            versions,
            palette: self.materials().clone(),
            block: self.frame().block,
        })
    }
}

impl StampCapture {
    pub fn run(self) -> Result<VoxelStamp> {
        let [w, h, d] = self.size.map(|s| s as usize);
        let mut cells = vec![0u8; w * h * d];
        // Split only at source block boundaries. A skewed selection reads
        // each 4^3 block once, including its normally invisible interior.
        let first = ((-self.lo[2]).rem_euclid(4) as usize).min(d);
        let (prefix, rest) = cells.split_at_mut(first * w * h);
        if first != 0 {
            self.slab(self.lo[2], prefix);
        }
        rest.par_chunks_mut(4 * w * h)
            .enumerate()
            .for_each(|(i, slab)| {
                self.slab(self.lo[2] + (first + i * 4) as i64, slab);
            });
        for (layer, revision) in &self.versions {
            layer.read(|l| l.archive_status())?;
            ensure!(layer.revision() == *revision, "Terrain changed during copy");
        }
        let mut used = [false; 256];
        let mut solid = 0;
        for &mat in &cells {
            if mat != 0 {
                used[mat as usize] = true;
                solid += 1;
            }
        }
        let mut names = Vec::new();
        for (id, _) in used.iter().enumerate().filter(|(_, u)| **u) {
            let name = self.palette.name(id as u8);
            ensure!(
                !name.is_empty(),
                "Voxel material #{id} has no palette entry"
            );
            names.push((id as u8, name.to_owned()));
        }
        Ok(VoxelStamp {
            data: Arc::new(VoxelModel::from_voxels(self.size, self.block, cells)?),
            names: names.into(),
            solid,
        })
    }

    fn slab(&self, z0: i64, dest: &mut [u8]) {
        let [w, h, _] = self.size.map(i64::from);
        let [x0, y0, _] = self.lo;
        let z1 = z0 + dest.len() as i64 / (w * h);
        let z = z0.div_euclid(4) * 4;
        for y in (y0.div_euclid(4) * 4..y0 + h).step_by(4) {
            for x in (x0.div_euclid(4) * 4..x0 + w).step_by(4) {
                let mut mats = [0u8; 64];
                let visible = self
                    .source
                    .sample_block([x, y, z], 1, &mut mats, &mut [0.; 3]);
                if visible != u64::MAX {
                    let mut under = [0u8; 64];
                    let buried = self.source.buried([x, y, z], 1, &mut under);
                    if visible | buried == 0 {
                        continue;
                    }
                    // A source may leave arbitrary data in unoccupied cells.
                    let mut absent = !visible;
                    while absent != 0 {
                        let i = absent.trailing_zeros() as usize;
                        absent &= absent - 1;
                        mats[i] = if buried >> i & 1 != 0 { under[i] } else { 0 };
                    }
                }
                let start = x.max(x0);
                let n = ((x + 4).min(x0 + w) - start) as usize;
                for k in z0..z1 {
                    for j in y.max(y0)..(y + 4).min(y0 + h) {
                        let i = (start - x + 4 * (j - y) + 16 * (k - z)) as usize;
                        let at = (start - x0 + w * ((j - y0) + h * (k - z0))) as usize;
                        dest[at..at + n].copy_from_slice(&mats[i..i + n]);
                    }
                }
            }
        }
    }
}
