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
            let turned = self.rotated(axis)?;
            return if scale == 1. {
                Ok(turned)
            } else {
                turned.scaled(scale)
            };
        }
        let turn: DQuat = rotation.as_dquat().normalize();
        let scale = f64::from(scale);
        let pivot = DVec3::from(self.pivot);
        let phase = DVec3::from(phase);
        let low = (phase - DVec3::from(grid.pivot)).round();
        let size = grid.size;
        let forward = |v: DVec3| phase + turn * ((v - pivot) * scale);
        let inverse = |v: DVec3| pivot + (turn.conjugate() * (v - phase)) / scale;
        let mut out = Self::try_from_fn(size, self.block, |x, y, z| {
            let centre =
                low + DVec3::new(f64::from(x) + 0.5, f64::from(y) + 0.5, f64::from(z) + 0.5);
            self.at(inverse(centre).floor().as_i64vec3().to_array())
        })?;
        // Keep isolated voxels and one-voxel slivers whose transformed volume
        // falls between output centres. Inverse-sampled material has priority.
        for (index, &m) in self.vox.iter().enumerate().filter(|(_, &m)| m != 0) {
            let i = index as i64;
            let coord = [
                i % self.size[0],
                i / self.size[0] % self.size[1],
                i / (self.size[0] * self.size[1]),
            ];
            let centre = DVec3::from_array(coord.map(|n| n as f64 + 0.5));
            let cell = (forward(centre) - low).floor().as_i64vec3().to_array();
            let [x, y, z] = [0, 1, 2].map(|a| cell[a].clamp(0, out.size[a] - 1));
            let slot = (x + out.size[0] * (y + out.size[1] * z)) as usize;
            if out.vox[slot] == 0 {
                out.vox[slot] = m;
            }
        }
        out.with_pivot(grid.pivot)
    }
}
