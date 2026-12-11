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
        // A yaw maps entire vertical columns together. Amortize each lookup
        // across at least eight rows and bound both scratch table dimensions.
        let reusable = |[x, y, z]: [u32; 3]| {
            y >= 8 && y <= 65536 && u64::from(x) * u64::from(z) <= 512 * 1024
        };
        if turn.x == 0. && turn.z == 0. && reusable(self.grid().size) && reusable(size) {
            return self.yaw_columns(grid, |v| forward(v) - low, |v| inverse(low + v));
        }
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

    fn yaw_columns(
        &self,
        grid: PrefabGrid,
        forward: impl Fn(DVec3) -> DVec3,
        inverse: impl Fn(DVec3) -> DVec3,
    ) -> Result<Self> {
        let [w, h, d] = grid.size.map(|n| n as usize);
        let [sx, sy, sz] = self.size.map(|n| n as usize);
        let centre = |x, y, z| DVec3::new(x as f64 + 0.5, y as f64 + 0.5, z as f64 + 0.5);
        let mut columns = Vec::with_capacity(w * d);
        for z in 0..d {
            for x in 0..w {
                let p = inverse(centre(x, 0, z)).floor().as_i64vec3();
                let (ix, iz) = (p.x as usize, p.z as usize);
                columns.push(if ix < sx && iz < sz { ix + sx * sy * iz } else { usize::MAX });
            }
        }
        let heights: Vec<_> = (0..h).map(|y| inverse(centre(0, y, 0)).y.floor() as i64).collect();

        // A source centre can land on an empty inverse sample, especially in
        // thin walls. Keep all candidates in the original Z, Y, X order.
        let mut by_depth = vec![Vec::new(); d];
        let mut by_height = vec![Vec::new(); h];
        for z in 0..sz {
            for x in 0..sx {
                let p = forward(centre(x, 0, z));
                by_depth[(p.z as usize).min(d - 1)].push((z, x, (p.x as usize).min(w - 1)));
            }
        }
        for y in 0..sy {
            let p = forward(centre(0, y, 0));
            by_height[(p.y as usize).min(h - 1)].push(y);
        }
        Self::from_rows(grid, |start, rows| {
            for (i, row) in rows.chunks_exact_mut(w).enumerate() {
                let (y, z) = ((start + i) % h, (start + i) / h);
                let iy = heights[y];
                if (0..self.size[1]).contains(&iy) {
                    let y_offset = iy as usize * sx;
                    for (m, &offset) in row.iter_mut().zip(&columns[z * w..]) {
                        if offset != usize::MAX { *m = self.vox[offset + y_offset]; }
                    }
                }
                if by_height[y].is_empty() { continue; }
                for strip in by_depth[z].chunk_by(|a, b| a.0 == b.0) {
                    for &source_y in &by_height[y] {
                        let base = sx * (source_y + sy * strip[0].0);
                        for &(_, source_x, target_x) in strip {
                            if row[target_x] == 0 {
                                row[target_x] = self.vox[base + source_x];
                            }
                        }
                    }
                }
            }
        })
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
