//! Rasterization of an authored transform on the world's true voxel lattice.

use super::*;
use glam::{DQuat, DVec3, Quat};

impl PrefabGrid {
    pub(super) fn turned(self, axes: [i8; 3]) -> Self {
        let source = axes.map(|a| a.unsigned_abs() as usize - 1);
        let size = source.map(|a| self.size[a]);
        let pivot = std::array::from_fn(|i| {
            if axes[i] < 0 {
                f64::from(size[i]) - self.pivot[source[i]]
            } else {
                self.pivot[source[i]]
            }
        });
        Self {
            size,
            pivot,
            ..self
        }
    }

    pub(super) fn scaled(self, scale: f32) -> Result<Self> {
        let factor = f64::from(scale);
        ensure!(factor.is_finite() && factor > 0., "invalid model scale");
        let size = self.size.map(|n| (f64::from(n) * factor).round().max(1.));
        ensure!(
            size.iter().all(|&n| n <= f64::from(u32::MAX)),
            "scaled model dimensions exceed grid coordinates"
        );
        Ok(Self {
            size: size.map(|n| n as u32),
            pivot: self.pivot.map(|p| p * factor),
            ..self
        })
    }

    /// Dimensions and pivot of the rasterized model, without allocating or sampling its voxels.
    pub fn transformed(self, rotation: Quat, scale: f32, phase: [f64; 3]) -> Result<Self> {
        ensure!(
            rotation.is_finite() && rotation.length_squared() > 0.,
            "invalid model rotation"
        );
        ensure!(scale.is_finite() && scale > 0., "invalid model scale");
        ensure!(
            phase.iter().all(|v| (0.0..1.0).contains(v)),
            "invalid model lattice phase"
        );
        if let Some(axis) = AxisRotation::from_quat(rotation) {
            return self.turned(axis.axes()).scaled(scale);
        }
        let turn: DQuat = rotation.as_dquat().normalize();
        let phase = DVec3::from(phase);
        let pivot = DVec3::from(self.pivot);
        let mut low = DVec3::splat(f64::INFINITY);
        let mut high = DVec3::splat(f64::NEG_INFINITY);
        for corner in 0..8 {
            let p = [0, 1, 2].map(|a| {
                if corner & (1 << a) == 0 {
                    0.
                } else {
                    f64::from(self.size[a])
                }
            });
            let v = phase + turn * ((DVec3::from(p) - pivot) * f64::from(scale));
            low = low.min(v);
            high = high.max(v);
        }
        let low = low.floor();
        let spans = (high.ceil() - low).to_array();
        ensure!(
            spans.iter().all(|&n| n >= 1. && n <= f64::from(u32::MAX)),
            "rotated grid exceeds voxel coordinates"
        );
        Ok(Self {
            size: spans.map(|n| n as u32),
            pivot: (phase - low).into(),
            ..self
        })
    }
}

impl VoxelModel {
    /// Rotate and uniformly scale about the grid's pivot. For an off-axis turn
    /// `phase` is the fractional part of the desired world pivot in voxels.
    /// Place the returned corner at world pivot minus its returned grid pivot.
    pub fn transformed(&self, rotation: Quat, scale: f32, phase: [f64; 3]) -> Result<Self> {
        let grid = self.grid().transformed(rotation, scale, phase)?;
        if let Some(axis) = AxisRotation::from_quat(rotation) {
            return self.resample_axes(axis, scale);
        }
        let turn: DQuat = rotation.as_dquat().normalize();
        let scale = f64::from(scale);
        let pivot = DVec3::from(self.pivot);
        let phase = DVec3::from(phase);
        let low = (phase - DVec3::from(grid.pivot)).round();
        let size = grid.size;
        let forward = |v: DVec3| phase + turn * ((v - pivot) * scale);
        let inverse = |v: DVec3| pivot + (turn.conjugate() * (v - phase)) / scale;
        let [width, height, _] = size.map(|n| n as usize);
        let fill = |start_row: usize, rows: &mut [u8]| {
            for (i, row) in rows.chunks_exact_mut(width).enumerate() {
                let r = start_row + i;
                let y = (r % height) as f64 + 0.5;
                let z = (r / height) as f64 + 0.5;
                for (x, m) in row.iter_mut().enumerate() {
                    let centre = low + DVec3::new(x as f64 + 0.5, y, z);
                    *m = self.at(inverse(centre).floor().as_i64vec3().to_array());
                }
            }
        };
        let mut out = Self::from_rows(grid, fill)?;
        // Keep isolated voxels and one-voxel slivers whose transformed volume
        // falls between output centres. Inverse-sampled material has priority.
        // Source order breaks ties when several centres land on one empty cell.
        let [sx, sy, _] = self.size.map(|n| n as usize);
        let target = |centre| {
            let cell = (forward(centre) - low).floor().as_i64vec3().to_array();
            let [x, y, z] = [0, 1, 2].map(|a| cell[a].clamp(0, out.size[a] - 1));
            (x + out.size[0] * (y + out.size[1] * z)) as usize
        };
        if self.vox.len() < 256 * 1024 || sx > 1024 * 1024 {
            visit_occupied(&self.vox, sx, sy, 0, |centre, m| {
                let slot = target(centre);
                if out.vox[slot] == 0 { out.vox[slot] = m; }
            });
        } else {
            use rayon::prelude::*;
            // Workers read the inverse grid and return only uncovered cells.
            // Merge in source order and bound temporary memory to one batch.
            let job_rows = (32 * 1024 / sx).max(1);
            let batch_rows = job_rows * (1024 * 1024 / (sx * job_rows)).max(1);
            for (batch_id, batch) in self.vox.chunks(batch_rows * sx).enumerate() {
                let patches: Vec<_> = batch.par_chunks(job_rows * sx).enumerate().map(|(job, bytes)| {
                    let mut patch = Vec::new();
                    visit_occupied(bytes, sx, sy, batch_id * batch_rows + job * job_rows, |centre, m| {
                        let slot = target(centre);
                        if out.vox[slot] == 0 { patch.push((slot, m)); }
                    });
                    patch
                }).collect();
                for (slot, m) in patches.into_iter().flatten() {
                    if out.vox[slot] == 0 { out.vox[slot] = m; }
                }
            }
        }
        Ok(out)
    }
}


fn visit_occupied(rows: &[u8], sx: usize, sy: usize, start_row: usize, mut visit: impl FnMut(DVec3, u8)) {
    for (i, row) in rows.chunks_exact(sx).enumerate() {
        let r = start_row + i;
        let y = (r % sy) as f64 + 0.5;
        let z = (r / sy) as f64 + 0.5;
        for (x, &m) in row.iter().enumerate().filter(|(_, &m)| m != 0) {
            visit(DVec3::new(x as f64 + 0.5, y, z), m);
        }
    }
}
