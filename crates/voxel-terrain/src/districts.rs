//! Bounded planar Voronoi cells for irregular subdivisions. Clip in
//! seed-relative coordinates to keep centimetre lots stable far from zero.
use crate::Cover;
use anyhow::{ensure, Result};
use glam::{dvec2, DVec2};

/// Directed, with the owner's interior on the left. The opposite cell
/// has an edge with reversed endpoints. None denotes the outer rectangle.
#[derive(Clone, Copy, Debug)]
pub struct Side {
    pub a: DVec2,
    pub b: DVec2,
    pub neighbor: Option<usize>,
}
#[derive(Clone, Debug)]
pub struct Cell {
    pub seed: DVec2,
    pub sides: Vec<Side>,
}
impl Cell {
    /// Area and centroid, in input units squared and input coordinates.
    pub fn moments(&self) -> (f64, DVec2) {
        let mut twice = 0.;
        let mut first = DVec2::ZERO;
        for s in &self.sides {
            let a = s.a - self.seed;
            let b = s.b - self.seed;
            let w = a.perp_dot(b);
            twice += w;
            first += (a + b) * w;
        }
        (0.5 * twice, self.seed + first / (3. * twice))
    }
    pub fn contains(&self, p: DVec2) -> bool {
        self.sides
            .iter()
            .all(|s| (s.b - s.a).perp_dot(p - s.a) >= 0.)
    }
}

// Median split. Cutting nearer seeds first rapidly contracts the circle
// containing the current polygon. Beyond twice this radius a site cannot
// own any point of the cell, so whole branches can be skipped exactly.
struct Branch {
    bounds: Cover,
    range: std::ops::Range<usize>,
    split: Option<[usize; 2]>,
}
impl Branch {
    fn build(
        tree: &mut Vec<Self>,
        points: &[DVec2],
        permutation: &mut [usize],
        offset: usize,
    ) -> usize {
        let mut low = DVec2::splat(f64::MAX);
        let mut high = -low;
        for &id in permutation.iter() {
            low = low.min(points[id]);
            high = high.max(points[id]);
        }
        let n = permutation.len();
        let split = if n <= 8 {
            None
        } else {
            let span = high - low;
            let k = usize::from(span.y > span.x);
            let mid = n / 2;
            permutation.select_nth_unstable_by(mid, |&a, &b| {
                points[a][k].total_cmp(&points[b][k]).then(a.cmp(&b))
            });
            let (a, b) = permutation.split_at_mut(mid);
            Some([
                Self::build(tree, points, a, offset),
                Self::build(tree, points, b, offset + mid),
            ])
        };
        let id = tree.len();
        tree.push(Self {
            bounds: Cover::new(low, high),
            range: offset..offset + n,
            split,
        });
        id
    }
    fn distance(&self, p: DVec2) -> f64 {
        p.distance_squared(p.clamp(self.bounds.low, self.bounds.high))
    }
}

#[derive(Clone, Copy)]
struct Corner {
    p: DVec2,
    from: Option<usize>,
}
#[derive(Default)]
struct Cut {
    polygon: Vec<Corner>,
    scratch: Vec<Corner>,
    radius2: f64,
    nearest: f64,
}
impl Cut {
    fn reset(&mut self, lo: DVec2, hi: DVec2) {
        self.polygon.clear();
        self.nearest = f64::INFINITY;
        self.polygon.extend(
            [lo, dvec2(hi.x, lo.y), hi, dvec2(lo.x, hi.y)].map(|p| Corner { p, from: None }),
        );
        self.radius2 = lo.abs().max(hi.abs()).length_squared();
    }
    fn trim(&mut self, dir: DVec2, id: usize) {
        let length2 = dir.length_squared();
        self.nearest = self.nearest.min(length2);
        if length2 > 4. * self.radius2 {
            return;
        }
        let projection = |p: DVec2| p.dot(dir) - length2 * 0.5;
        let Some(&last) = self.polygon.last() else {
            return;
        };
        let mut prev = last.p;
        let mut before = projection(prev);
        self.scratch.clear();
        let mut radius = 0f64;
        for &corner in &self.polygon {
            let at = projection(corner.p);
            if (before > 0.) != (at > 0.) {
                let p = prev.lerp(corner.p, before / (before - at));
                self.scratch.push(Corner {
                    p,
                    from: if before > 0. { Some(id) } else { corner.from },
                });
                radius = radius.max(p.length_squared());
            }
            if at <= 0. {
                self.scratch.push(corner);
                radius = radius.max(corner.p.length_squared());
            }
            prev = corner.p;
            before = at;
        }
        std::mem::swap(&mut self.polygon, &mut self.scratch);
        self.radius2 = radius;
    }
    fn visit(
        &mut self,
        tree: &[Branch],
        permutation: &[usize],
        points: &[DVec2],
        idx: usize,
        owner: usize,
    ) {
        let branch = &tree[idx];
        let p = points[owner];
        if let Some([a, b]) = branch.split {
            let near = tree[a].distance(p);
            let far = tree[b].distance(p);
            let pair = if near <= far {
                [(near, a), (far, b)]
            } else {
                [(far, b), (near, a)]
            };
            for (distance, i) in pair {
                if distance <= 4. * self.radius2 {
                    self.visit(tree, permutation, points, i, owner);
                }
            }
        } else {
            for &id in &permutation[branch.range.clone()] {
                if id != owner {
                    self.trim(points[id] - p, id);
                }
            }
        }
    }
}

/// Partition a closed, finite rectangle by nearest site. Each input site
/// returns one cell in input order. Sites may be on the boundary. Reject
/// duplicate or numerically indistinguishable sites rather than assigning
/// their territory to a different owner.
pub fn voronoi(bounds: Cover, points: &[DVec2]) -> Result<Vec<Cell>> {
    let span = bounds.high - bounds.low;
    ensure!(
        span.min_element() > 0. && span.length_squared().is_finite(),
        "invalid bounds"
    );
    let tolerance = span.max_element() * f64::EPSILON * 16.;
    for &p in points {
        ensure!(
            p.cmpge(bounds.low).all() && p.cmple(bounds.high).all(),
            "site outside bounds"
        );
    }
    if points.is_empty() {
        return Ok(vec![]);
    }
    let mut permutation: Vec<_> = (0..points.len()).collect();

    let mut tree = vec![];
    let root = Branch::build(&mut tree, points, &mut permutation, 0);
    let mut cut = Cut::default();
    let mut cells = Vec::with_capacity(points.len());
    for (i, &seed) in points.iter().enumerate() {
        cut.reset(bounds.low - seed, bounds.high - seed);
        cut.visit(&tree, &permutation, points, root, i);
        ensure!(cut.nearest > tolerance * tolerance, "duplicate sites");
        let mut sides = Vec::with_capacity(cut.polygon.len());
        let mut a = cut
            .polygon
            .last()
            .ok_or_else(|| anyhow::anyhow!("degenerate partition"))?
            .p
            + seed;
        for vertex in &cut.polygon {
            let b = vertex.p + seed;
            if a.distance_squared(b) > tolerance * tolerance {
                sides.push(Side {
                    a,
                    b,
                    neighbor: vertex.from,
                });
                a = b;
            }
        }
        let cell = Cell { seed, sides };
        ensure!(
            cell.sides.len() >= 3 && cell.moments().0 > 0.,
            "collapsed cell"
        );
        cells.push(cell);
    }
    Ok(cells)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn bounded_cells_reconstruct_the_region() -> Result<()> {
        let origin = dvec2(1_974_402., -2_876_431.);
        let rect = Cover::new(origin, origin + dvec2(401., 217.));
        let mut points = vec![origin, rect.high];
        for k in 0..173 {
            points.push(origin + dvec2((k * 73 % 392 + 5) as f64, (k * 582 % 210 + 1) as f64));
        }
        let cells = voronoi(rect, &points)?;
        let mut area = 0.;
        for (i, c) in cells.iter().enumerate() {
            let (a, center) = c.moments();
            assert!(a > 0. && c.contains(center));
            area += a;
            for edge in &c.sides {
                if let Some(n) = edge.neighbor {
                    assert!(cells[n].sides.iter().any(|s| s.neighbor == Some(i)
                        && s.a.distance(edge.b) < 1e-7
                        && s.b.distance(edge.a) < 1e-7));
                }
                let mid = edge.a.lerp(edge.b, 0.5);
                assert!(points
                    .iter()
                    .all(|&p| p.distance(mid) + 1e-6 >= mid.distance(c.seed)));
            }
        }
        assert!((area - 401. * 217.).abs() < 1e-6);
        Ok(())
    }
    #[test]
    fn uniform_coincident_and_collinear() -> Result<()> {
        let r = Cover::new(DVec2::ZERO, DVec2::splat(4.));
        let p: Vec<_> = (0..16)
            .map(|i| dvec2((i % 4) as f64 + 0.5, (i / 4) as f64 + 0.5))
            .collect();
        for c in voronoi(r, &p)? {
            assert_eq!(c.sides.len(), 4);
            let (area, center) = c.moments();
            assert!((area - 1.).abs() < 1e-12 && center.distance(c.seed) < 1e-12);
        }
        assert_eq!(voronoi(r, &p[..4])?[2].moments().0, 4.);
        assert_eq!(voronoi(r, &p[..1])?[0].moments().0, 16.);
        assert!(voronoi(r, &[p[1], p[1]]).is_err());
        assert!(voronoi(r, &[DVec2::NAN]).is_err());
        assert!(voronoi(r, &[DVec2::splat(9.)]).is_err());
        assert!(voronoi(r, &[])?.is_empty());
        Ok(())
    }
}
