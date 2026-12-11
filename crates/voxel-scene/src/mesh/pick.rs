use super::{Meshes, Poses};
use crate::{Bounds, Id};
use anyhow::{ensure, Context, Result};
use glam::DVec3;

#[derive(Clone, Copy, Debug)]
pub struct Hit {
    pub entity: Id,
    pub triangle: usize,
    pub distance_m: f64,
    /// Unit face normal on the side the ray came from.
    pub normal: DVec3,
}

fn reaches(bounds: Bounds, from: DVec3, d: DVec3, mut limit: f64) -> bool {
    let mut near = 0f64;
    for k in 0..3 {
        let lo = bounds.lo[k] - from[k];
        let hi = bounds.hi[k] - from[k];
        if d[k] == 0. {
            if lo > 0. || hi < 0. {
                return false;
            }
        } else {
            let (a, b) = (lo / d[k], hi / d[k]);
            near = near.max(a.min(b));
            limit = limit.min(a.max(b));
        }
    }
    near <= limit
}

impl Meshes {
    pub fn pick(
        &self,
        poses: &Poses,
        origin: DVec3,
        direction: DVec3,
        reach: f64,
    ) -> Result<Option<Hit>> {
        let d = direction
            .try_normalize()
            .context("invalid mesh pick direction")?;
        ensure!(
            origin.is_finite() && reach.is_finite() && reach >= 0.,
            "invalid mesh pick ray"
        );
        let start = origin - poses.eye;
        let mut limit = reach;
        let mut best = None;
        for p in &poses.instances {
            if !reaches(p.bounds, origin, d, limit) {
                continue;
            }
            let mesh = &self.assets.get(p.mesh).context("stale mesh pose")?.geometry;
            let palette = poses
                .frame
                .joints
                .get(p.first..p.first + mesh.joints)
                .context("stale skin palette")?;
            let point = |i: u32| mesh.vertices[i as usize].skinned(palette).as_dvec3();
            for (triangle, idx) in mesh.indices.chunks_exact(3).enumerate() {
                let a = point(idx[0]);
                let ab = point(idx[1]) - a;
                let ac = point(idx[2]) - a;
                let cross = d.cross(ac);
                let det = ab.dot(cross);
                if det.abs() <= f64::EPSILON * ab.length() * ac.length() {
                    continue;
                }
                let s = start - a;
                let u = s.dot(cross) / det;
                if !(0.0..=1.0).contains(&u) {
                    continue;
                }
                let q = s.cross(ab);
                let v = d.dot(q) / det;
                if v < 0. || u + v > 1. {
                    continue;
                }
                let t = ac.dot(q) / det;
                if t < 0. || t > limit || (t == limit && best.is_some()) {
                    continue;
                }
                let normal = ab.cross(ac).normalize() * det.signum();
                limit = t;
                best = Some(Hit {
                    entity: p.id,
                    triangle,
                    distance_m: t,
                    normal,
                });
            }
        }
        Ok(best)
    }
}
