use super::{Bounds, Selection};
use anyhow::{ensure, Result};
use glam::DVec3;
use voxel_engine::types::Camera;

#[derive(Clone, Copy, Debug, Default)]
struct Axis {
    dir: DVec3,
    lo: f64,
    hi: f64,
}

/// A perspective selection volume for a rectangle of a viewport. Built
/// once per drag position, then reusable across multiple spatial indices.
#[derive(Clone, Debug)]
pub struct SelectionFrustum {
    eye: DVec3,
    axes: [Axis; 26],
}

impl SelectionFrustum {
    /// Coordinates are pixels from the top left of the viewport. Either
    /// drag order is valid. Clip the rectangle at the viewport edges.
    /// Near and far are forward depths in metres, independent of the
    /// reverse depth convention in the rasterizer.
    pub fn new(
        camera: &Camera,
        viewport: [u32; 2],
        a: [f64; 2],
        b: [f64; 2],
        near_m: f64,
        far_m: f64,
    ) -> Result<Self> {
        ensure!(
            a.into_iter().chain(b).all(f64::is_finite),
            "non-finite selection rectangle"
        );
        ensure!(
            near_m >= 0. && far_m > near_m && far_m.is_finite(),
            "invalid selection depths"
        );
        let [w, h] = viewport.map(f64::from);
        let x0 = a[0].min(b[0]).max(0.);
        let y0 = a[1].min(b[1]).max(0.);
        let x1 = a[0].max(b[0]).min(w);
        let y1 = a[1].max(b[1]).min(h);
        ensure!(
            x1 > x0 && y1 > y0,
            "selection rectangle has no area in viewport"
        );
        let mut rays = [DVec3::ZERO; 4];
        for (ray, p) in rays
            .iter_mut()
            .zip([[x0, y0], [x1, y0], [x1, y1], [x0, y1]])
        {
            *ray = camera
                .viewport_direction(viewport, p)
                .ok_or_else(|| anyhow::anyhow!("invalid selection camera"))?;
            ensure!((*ray * far_m).is_finite(), "selection depth overflow");
        }
        let basis = camera.basis();
        let right = basis.x_axis.as_dvec3();
        let up = basis.y_axis.as_dvec3();
        // Separating axes for two convex polyhedra are face normals and
        // cross products of edge pairs. The frustum has five unique face
        // normals and six edge directions. A plane-only test can select
        // a disjoint box just beyond a corner of a rotated volume.
        let mut axes = [Axis::default(); 26];
        let mut dirs = [DVec3::ZERO; 26];
        dirs[0] = right.cross(up);
        for i in 0..4 {
            dirs[1 + i] = rays[i].cross(if i % 2 == 0 { right } else { up });
        }
        dirs[5..8].copy_from_slice(&DVec3::AXES);
        for (i, edge) in rays.into_iter().chain([right, up]).enumerate() {
            for (j, axis) in DVec3::AXES.into_iter().enumerate() {
                dirs[8 + 3 * i + j] = edge.cross(axis);
            }
        }
        for (slot, dir) in axes.iter_mut().zip(dirs) {
            let Some(dir) = dir.try_normalize() else {
                continue;
            };
            let mut lo = f64::INFINITY;
            let mut hi = f64::NEG_INFINITY;
            for ray in rays {
                let d = dir.dot(ray);
                lo = lo.min(d * near_m).min(d * far_m);
                hi = hi.max(d * near_m).max(d * far_m);
            }
            ensure!(
                lo.is_finite() && hi.is_finite(),
                "selection projection overflow"
            );
            *slot = Axis { dir, lo, hi };
        }
        Ok(Self {
            eye: camera.pos,
            axes,
        })
    }

    /// Test one world-space box, including the boundary.
    pub fn matches(&self, bounds: Bounds, mode: Selection) -> bool {
        super::valid(bounds) && self.test(bounds, mode, true)
    }

    pub(super) fn test(&self, bounds: Bounds, mode: Selection, leaf: bool) -> bool {
        let lo = DVec3::from(bounds.lo) - self.eye;
        let hi = DVec3::from(bounds.hi) - self.eye;
        let mid = (lo + hi) * 0.5;
        let radius = (hi - lo) * 0.5;
        let eps = 16.
            * f64::EPSILON
            * (self.eye.abs().max_element() + mid.abs().max_element() + radius.max_element() + 1.);
        // For containment only the frustum's planes are needed. Branches
        // can overlap even if a child is fully contained, so prune them
        // conservatively on the cheaper face tests.
        let contained = leaf && mode == Selection::Contained;
        let n = if !leaf {
            8
        } else if contained {
            5
        } else {
            26
        };
        for axis in &self.axes[..n] {
            let center = axis.dir.dot(mid);
            let half = axis.dir.abs().dot(radius);
            let extent = if contained { -half } else { half };
            if center + extent < axis.lo - eps || center - extent > axis.hi + eps {
                return false;
            }
        }
        true
    }
}
