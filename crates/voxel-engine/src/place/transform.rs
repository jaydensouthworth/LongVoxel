//! Rasterization of an authored transform on the world's true voxel lattice.

use super::*;
use glam::{DQuat, DVec3, Quat};

impl VoxelModel {
    /// Rotate and uniformly scale about the grid's pivot. For an off-axis turn
    /// `phase` is the fractional part of the desired world pivot in voxels.
    /// Place the returned corner at world pivot minus its returned grid pivot.
    pub fn transformed(&self, rotation: Quat, scale: f32, phase: [f64; 3]) -> Result<Self> {
        ensure!(rotation.is_finite() && rotation.length_squared() > 0., "invalid model rotation");
        ensure!(scale.is_finite() && scale > 0., "invalid model scale");
        ensure!(phase.iter().all(|v| (0.0..1.0).contains(v)), "invalid model lattice phase");
        if let Some(axis) = AxisRotation::from_quat(rotation) {
            let turned = self.rotated(axis)?;
            return if scale == 1. { Ok(turned) } else { turned.scaled(scale) };
        }

        let turn: DQuat = rotation.as_dquat().normalize();
        let scale = f64::from(scale);
        let pivot = DVec3::from_array(self.pivot);
        let phase = DVec3::from_array(phase);
        let forward = |v: DVec3| phase + turn * ((v - pivot) * scale);
        let inverse = |v: DVec3| pivot + (turn.conjugate() * (v - phase)) / scale;
        let mut low = DVec3::splat(f64::INFINITY);
        let mut high = DVec3::splat(f64::NEG_INFINITY);
        for corner in 0..8 {
            let p = [0, 1, 2].map(|a| if corner & (1 << a) == 0 { 0. } else { self.size[a] as f64 });
            let v = forward(DVec3::from_array(p));
            low = low.min(v);
            high = high.max(v);
        }
        let low = low.floor();
        let spans = (high.ceil() - low).to_array();
        ensure!(spans.iter().all(|&s| s >= 1. && s <= f64::from(u32::MAX)), "rotated grid exceeds voxel coordinates");
        let size = spans.map(|s| s as u32);
        let mut out = Self::try_from_fn(size, self.block, |x, y, z| {
            let centre = low + DVec3::new(f64::from(x) + 0.5, f64::from(y) + 0.5, f64::from(z) + 0.5);
            self.at(inverse(centre).floor().as_i64vec3().to_array())
        })?;
        // Keep isolated voxels and one-voxel slivers whose transformed volume
        // falls between output centres. Inverse-sampled material has priority.
        for (index, &m) in self.vox.iter().enumerate().filter(|(_, &m)| m != 0) {
            let i = index as i64;
            let coord = [i % self.size[0], i / self.size[0] % self.size[1], i / (self.size[0] * self.size[1])];
            let centre = DVec3::from_array(coord.map(|n| n as f64 + 0.5));
            let cell = (forward(centre) - low).floor().as_i64vec3().to_array();
            let [x, y, z] = [0, 1, 2].map(|a| cell[a].clamp(0, out.size[a] - 1));
            let slot = (x + out.size[0] * (y + out.size[1] * z)) as usize;
            if out.vox[slot] == 0 {
                out.vox[slot] = m;
            }
        }
        out.with_pivot((phase - low).to_array())
    }
}
