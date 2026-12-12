use super::{valid, Bounds, Id, Kind, SelectionFrustum, SpatialIndex, NONE};
use anyhow::{ensure, Result};
use glam::DVec3;

/// Include touching boxes, or require the entire box to be inside.
/// Boundaries belong to the query in both modes.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Selection {
    Intersects,
    Contained,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct BoxHit {
    pub id: Id,
    /// Metres to the nearest point in the box, or the ray entry.
    /// Zero for an origin inside the box.
    pub distance_m: f64,
}

fn point_distance_sq(p: DVec3, b: Bounds) -> f64 {
    p.distance_squared(p.clamp(b.lo.into(), b.hi.into()))
}

impl SpatialIndex {
    fn select(&self, out: &mut Vec<Id>, test: impl Fn(Bounds, bool) -> bool) {
        fn walk(
            index: &SpatialIndex,
            at: usize,
            out: &mut Vec<Id>,
            test: &impl Fn(Bounds, bool) -> bool,
        ) {
            let n = &index.nodes[at];
            match n.kind {
                Kind::Leaf(id) => {
                    if test(n.bounds, true) {
                        out.push(id);
                    }
                }
                Kind::Branch([a, b]) => {
                    if test(n.bounds, false) {
                        walk(index, a, out, test);
                        walk(index, b, out, test);
                    }
                }
            }
        }
        out.clear();
        if self.root != NONE {
            walk(self, self.root, out, &test);
            out.sort_unstable();
        }
    }

    /// Replace `out` with matching IDs in ascending order.
    pub fn in_box(&self, bounds: Bounds, mode: Selection, out: &mut Vec<Id>) -> Result<()> {
        ensure!(valid(bounds), "invalid selection box");
        let min = DVec3::from(bounds.lo);
        let max = DVec3::from(bounds.hi);
        self.select(out, |b, leaf| {
            let lo = DVec3::from(b.lo);
            let hi = DVec3::from(b.hi);
            if leaf && mode == Selection::Contained {
                min.cmple(lo).all() && max.cmpge(hi).all()
            } else {
                min.cmple(hi).all() && max.cmpge(lo).all()
            }
        });
        Ok(())
    }

    /// Query a sphere in absolute metres. Tests the closest or farthest
    /// point of each box depending on the selection mode.
    pub fn in_sphere(
        &self,
        center: DVec3,
        radius_m: f64,
        mode: Selection,
        out: &mut Vec<Id>,
    ) -> Result<()> {
        ensure!(
            center.is_finite() && radius_m.is_finite() && radius_m >= 0.,
            "invalid selection sphere"
        );
        let r2 = radius_m * radius_m;
        self.select(out, |b, leaf| {
            if leaf && mode == Selection::Contained {
                let a = (center - DVec3::from(b.lo)).abs();
                let b = (center - DVec3::from(b.hi)).abs();
                a.max(b).length_squared() <= r2
            } else {
                point_distance_sq(center, b) <= r2
            }
        });
        Ok(())
    }

    /// Query a perspective screen rectangle. Includes occluded entities.
    pub fn in_frustum(&self, volume: &SelectionFrustum, mode: Selection, out: &mut Vec<Id>) {
        self.select(out, |b, leaf| volume.test(b, mode, leaf));
    }

    /// Nearest box within `reach_m`, breaking ties by ID.
    pub fn nearest(&self, point: DVec3, reach_m: f64) -> Result<Option<BoxHit>> {
        ensure!(
            point.is_finite() && reach_m.is_finite() && reach_m >= 0.,
            "invalid search point or range"
        );
        fn walk(
            index: &SpatialIndex,
            i: usize,
            p: DVec3,
            d2: f64,
            best: &mut f64,
            found: &mut Option<Id>,
        ) {
            if d2 > *best {
                return;
            }
            match index.nodes[i].kind {
                Kind::Leaf(id) => {
                    if d2 < *best || found.is_none_or(|old| id < old) {
                        *best = d2;
                        *found = Some(id);
                    }
                }
                Kind::Branch([a, b]) => {
                    let da = point_distance_sq(p, index.nodes[a].bounds);
                    let db = point_distance_sq(p, index.nodes[b].bounds);
                    let (first, last) = if da <= db {
                        ((a, da), (b, db))
                    } else {
                        ((b, db), (a, da))
                    };
                    walk(index, first.0, p, first.1, best, found);
                    walk(index, last.0, p, last.1, best, found);
                }
            }
        }
        let mut best = reach_m * reach_m;
        let mut found = None;
        if self.root != NONE {
            walk(
                self,
                self.root,
                point,
                point_distance_sq(point, self.nodes[self.root].bounds),
                &mut best,
                &mut found,
            );
        }
        Ok(found.map(|id| BoxHit {
            id,
            distance_m: best.sqrt(),
        }))
    }

    /// Replace the output with candidates in ray entry order, breaking
    /// ties by ID. The direction can have any nonzero length. Use the
    /// appropriate model or physics picker to narrow this to geometry.
    pub fn ray(
        &self,
        origin: DVec3,
        direction: DVec3,
        reach_m: f64,
        out: &mut Vec<BoxHit>,
    ) -> Result<()> {
        ensure!(
            origin.is_finite() && direction.is_finite() && reach_m.is_finite() && reach_m >= 0.,
            "invalid ray or range"
        );
        let length = direction.abs().max_element();
        ensure!(length > 0., "zero ray direction");
        let dir = (direction / length).normalize();
        fn walk(
            index: &SpatialIndex,
            i: usize,
            p: DVec3,
            d: DVec3,
            mut far: f64,
            out: &mut Vec<BoxHit>,
        ) {
            let node = &index.nodes[i];
            let mut near = 0f64;
            for a in 0..3 {
                let lo = node.bounds.lo[a] - p[a];
                let hi = node.bounds.hi[a] - p[a];
                if d[a] == 0. {
                    if lo > 0. || hi < 0. {
                        return;
                    }
                } else {
                    let x = lo / d[a];
                    let y = hi / d[a];
                    near = near.max(x.min(y));
                    far = far.min(x.max(y));
                    if near > far {
                        return;
                    }
                }
            }
            match node.kind {
                Kind::Leaf(id) => out.push(BoxHit {
                    id,
                    distance_m: near,
                }),
                Kind::Branch([a, b]) => {
                    walk(index, a, p, d, far, out);
                    walk(index, b, p, d, far, out);
                }
            }
        }
        out.clear();
        if self.root != NONE {
            walk(self, self.root, origin, dir, reach_m, out);
            out.sort_unstable_by(|a, b| {
                a.distance_m
                    .total_cmp(&b.distance_m)
                    .then_with(|| a.id.cmp(&b.id))
            });
        }
        Ok(())
    }
}
