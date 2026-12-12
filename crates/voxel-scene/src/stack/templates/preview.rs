//! An integer translation of a linked group shifts every descendant by
//! exactly that many voxels. Measure the group at the origin once, so
//! moving the pointer can reuse the same bounds and pivot at any depth.
use super::Compiler;
use crate::{kinds::Placed, Scene};
use anyhow::{ensure, Context, Result};
use std::collections::HashMap;
use voxel_engine::{place::VoxelModel, source::PrefabGrid};

struct Stamp {
    name: String,
    corner: [f64; 3],
    rotation: glam::Quat,
    scale: f32,
    phase: [f64; 3],
    source: PrefabGrid,
    size: [u32; 3],
}

impl Scene {
    /// Bounds of all enabled placed voxels, relative to an unrotated
    /// template instance on a voxel boundary. Returns None for logic-only
    /// groups. Does not insert an instance or allocate the combined volume.
    pub fn template_grid(&self, name: &str) -> Result<Option<PrefabGrid>> {
        self.template_layout(name, |_| Ok(())).map(|p| p.0)
    }

    /// Rasterize a compact group for inspection. The budget counts voxels
    /// in the output and all input and transformed grids. A sparse village
    /// can still be placed when it exceeds this preview budget. This only
    /// flattens Placed geometry. Earlier members win where solids overlap.
    pub fn bake_template(&self, name: &str, budget: usize) -> Result<Option<VoxelModel>> {
        let mut remaining = budget;
        let mut charge = |size: [u32; 3]| -> Result<()> {
            let n = size
                .into_iter()
                .try_fold(1usize, |n, d| n.checked_mul(d as usize));
            remaining = n
                .and_then(|n| remaining.checked_sub(n))
                .context("template exceeds preview budget")?;
            Ok(())
        };
        let (Some(grid), stamps) = self.template_layout(name, |stamp| {
            charge(stamp.source.size)?;
            charge(stamp.size)
        })?
        else {
            return Ok(None);
        };
        charge(grid.size)?;
        let [w, h, d] = grid.size.map(|n| n as usize);
        let mut voxels = vec![0; w * h * d];
        for stamp in stamps {
            let base = self.bake_model(&stamp.name)?;
            ensure!(
                base.grid() == stamp.source,
                "template source changed during preview"
            );
            let turned = base.transformed(stamp.rotation, stamp.scale, stamp.phase)?;
            ensure!(
                turned.grid().size == stamp.size,
                "template geometry changed during preview"
            );
            let [x, y, z] = [0, 1, 2].map(|a| (stamp.corner[a] + grid.pivot[a]) as usize);
            let [sx, sy, sz] = stamp.size.map(|n| n as usize);
            ensure!(
                x + sx <= w && y + sy <= h && z + sz <= d,
                "template exceeds preview dimensions"
            );
            for (row, line) in turned.voxels().chunks_exact(sx).enumerate() {
                let i = x + w * (y + row % sy + h * (z + row / sy));
                for (out, id) in voxels[i..i + sx].iter_mut().zip(line) {
                    if *out == 0 {
                        *out = *id;
                    }
                }
            }
        }
        VoxelModel::from_voxels(grid.size, grid.block, voxels)?
            .with_pivot(grid.pivot)
            .map(Some)
    }

    fn template_layout(
        &self,
        name: &str,
        mut check: impl FnMut(&Stamp) -> Result<()>,
    ) -> Result<(Option<PrefabGrid>, Vec<Stamp>)> {
        let mut compiler = Compiler::new(self.stage(), &self.stack.templates, self.registry())?;
        let proto = compiler.compile(name)?;
        let parents = proto
            .rows
            .iter()
            .map(|(r, _)| {
                r.parent
                    .as_ref()
                    .map(|key| {
                        proto
                            .by_id
                            .get(key)
                            .copied()
                            .with_context(|| format!("unknown parent {key} in template {name}"))
                    })
                    .transpose()
            })
            .collect::<Result<Vec<_>>>()?;
        let (poses, enabled) =
            self.stage()
                .resolve_poses(|i| &proto.rows[i].0, &parents, |i| &proto.rows[i].1)?;
        let mut known = HashMap::new();
        let mut low = [f64::INFINITY; 3];
        let mut high = [f64::NEG_INFINITY; 3];
        let mut stamps = Vec::new();
        for (i, (r, _)) in proto.rows.iter().enumerate() {
            if !enabled[i] {
                continue;
            }
            let Some(placed) = self.stage().part::<Placed>(r)? else {
                continue;
            };
            let name = placed.model;
            if !known.contains_key(&name) {
                let (base, _) = crate::hand::model_key(self.stage(), &name)?;
                known.extend(self.placement_models(base)?);
            }
            let source = *known
                .get(&name)
                .with_context(|| format!("unknown template model member {name}"))?;
            let pose = poses[i];
            let anchor = pose.at.map(|m| m / self.frame().voxel_m);
            let phase = anchor.map(|v| v.rem_euclid(1.) % 1.);
            let mut rotation = pose.rot.normalize();
            if rotation.w < 0. {
                rotation = -rotation;
            }
            let grid = source.transformed(rotation, pose.scale, phase)?;
            let corner = [0, 1, 2].map(|a| (anchor[a] - grid.pivot[a] + 0.5).floor());
            for a in 0..3 {
                ensure!(
                    corner[a].abs() < (1u64 << 52) as f64,
                    "template exceeds exact voxel coordinates"
                );
                low[a] = low[a].min(corner[a]);
                high[a] = high[a].max(corner[a] + grid.size[a] as f64);
            }
            let stamp = Stamp {
                name,
                corner,
                rotation,
                scale: pose.scale,
                phase,
                source,
                size: grid.size,
            };
            check(&stamp)?;
            stamps.push(stamp);
        }
        if stamps.is_empty() {
            return Ok((None, stamps));
        }
        let spans = [0, 1, 2].map(|a| high[a] - low[a]);
        ensure!(
            spans.iter().all(|&n| n >= 1. && n <= u32::MAX as f64),
            "template bounds exceed the placement grid"
        );
        let grid = PrefabGrid {
            size: spans.map(|n| n as u32),
            pivot: low.map(|n| -n),
            block: self.frame().block,
        };
        Ok((Some(grid), stamps))
    }
}
