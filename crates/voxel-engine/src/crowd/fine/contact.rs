//! Short, object-space occlusion at the boundaries between stamps.
//! The grid mesher already sees concavity *within* one stamp. A fold
//! tucked under a second, independently angled stamp needs both.
use super::*;
use rayon::prelude::*;

#[derive(Clone, Copy)]
struct Patch {
    points: [Vec3; 4],
    source: usize,
}

// Stackless traversal. An internal node skips over both children on a
// miss. A leaf skips over its short contiguous span of patches.
struct Node {
    lo: Vec3,
    hi: Vec3,
    skip: usize,
    leaf: std::ops::Range<usize>,
}

fn split(patches: &mut [Patch], nodes: &mut Vec<Node>, base: usize) {
    let mut lo = Vec3::splat(f32::INFINITY);
    let mut hi = -lo;
    for p in patches.iter() {
        for point in p.points {
            lo = lo.min(point);
            hi = hi.max(point);
        }
    }
    let here = nodes.len();
    nodes.push(Node {
        lo,
        hi,
        leaf: 0..0,
        skip: here + 1,
    });
    if patches.len() <= 3 {
        nodes[here].leaf = base..base + patches.len();
        return;
    }
    let k = (hi - lo).max_position();
    let middle = |p: &Patch| p.points[0][k] + p.points[2][k];
    let mid = patches.len() / 2;
    patches.select_nth_unstable_by(mid, |a, b| middle(a).total_cmp(&middle(b)));
    let (a, b) = patches.split_at_mut(mid);
    split(a, nodes, base);
    split(b, nodes, base + mid);
    nodes[here].skip = nodes.len();
}

fn triangle(o: Vec3, d: Vec3, a: Vec3, b: Vec3, c: Vec3) -> f32 {
    let e1 = b - a;
    let e2 = c - a;
    let n = d.cross(e2);
    let det = e1.dot(n);
    if det.abs() < 1.0e-14 {
        return f32::INFINITY;
    }
    let v = o - a;
    let u = v.dot(n) / det;
    if !(0.0..=1.).contains(&u) {
        return f32::INFINITY;
    }
    let q = v.cross(e1);
    let w = d.dot(q) / det;
    if w < 0. || u + w > 1. {
        return f32::INFINITY;
    }
    let t = e2.dot(q) / det;
    if t >= 0. {
        t
    } else {
        f32::INFINITY
    }
}

fn hit(nodes: &[Node], patches: &[Patch], source: usize, o: Vec3, d: Vec3, mut end: f32) -> f32 {
    let inv = d.recip();
    let mut next = 0;
    while next < nodes.len() {
        let node = &nodes[next];
        let a = (node.lo - o) * inv;
        let b = (node.hi - o) * inv;
        let near = a.min(b).max_element();
        let far = a.max(b).min_element();
        if near >= end || far < near.max(0.) {
            next = node.skip;
            continue;
        }
        for p in &patches[node.leaf.clone()] {
            if source == p.source {
                continue;
            }
            let [a, b, c, e] = p.points;
            end = end
                .min(triangle(o, d, a, b, c))
                .min(triangle(o, d, a, c, e));
        }
        next += 1;
    }
    end
}

impl FineSurface {
    /// Bake ambient contact between stamps on the same joint. Call after
    /// all stamps are in place, with reach in metres and a strength in
    /// 0..=1. Other joints move independently, so leave those for live
    /// shadows. There is no extra vertex or draw cost.
    pub fn bake_contact(&mut self, reach: f32, strength: f32) -> Result<()> {
        ensure!(
            reach.is_finite() && reach > 0. && (0.0..=1.).contains(&strength),
            "invalid contact settings"
        );
        if strength == 0. {
            return Ok(());
        }
        let mut groups = vec![Vec::<Patch>::new(); self.parts];
        for (source, quad) in self.vertices.chunks_exact(4).enumerate() {
            let part = ((quad[0].face >> 16) & 255) as usize;
            let points = std::array::from_fn(|i| Vec3::from(quad[i].position));
            ensure!(
                points.iter().all(|p| p.is_finite()),
                "invalid contact coordinates"
            );
            groups[part].push(Patch { points, source });
        }
        // A common set of directions means two stamps sharing a seam see
        // the same sky samples. Avoid exact axial rays at slab boundaries.
        let rays: [Vec3; 48] = std::array::from_fn(|i| {
            let z = (i as f32 + 0.5) / 24. - 1.;
            let r = (1. - z * z).sqrt();
            let (s, c) = (0.71 + 2.399_963_1 * i as f32).sin_cos();
            Vec3::new(r * s, z, r * c)
        });
        let trees: Vec<_> = groups
            .par_iter_mut()
            .map(|group| {
                let mut nodes = Vec::with_capacity(group.len());
                if !group.is_empty() {
                    split(group, &mut nodes, 0);
                }
                nodes
            })
            .collect();
        self.vertices
            .par_chunks_exact_mut(4)
            .enumerate()
            .for_each(|(index, quad)| {
                let id = ((quad[0].face >> 16) & 255) as usize;
                let nodes = &trees[id];
                let patches = &groups[id];
                let center = quad.iter().map(|v| Vec3::from(v.position)).sum::<Vec3>() * 0.25;
                for v in quad {
                    let n = surface::normal(v.face);
                    let corner = Vec3::from(v.position);
                    let o = corner
                        + (center - corner).clamp_length_max(reach * 0.009)
                        + n * (reach * 0.011);
                    let mut light = 0.;
                    let mut total = 0.;
                    for &d in &rays {
                        let cos = d.dot(n);
                        if cos <= 0. {
                            continue;
                        }
                        let t = hit(nodes, patches, index, o, d, reach);
                        light += cos * (1. - t / reach);
                        total += cos;
                    }
                    let old = (v.face >> 11) & 31;
                    let shade = (31. * strength * light / total).round() as u32;
                    v.face = (v.face & !(31 << 11)) | (old.max(shade.min(31)) << 11);
                }
            });
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn adjacent_stamps_shade_each_other_only_on_the_same_rigid_part() -> Result<()> {
        let mut fine = FineSurface {
            parts: 2,
            replaced: [false; MAX_PARTS],
            stamps: Vec::new(),
            vertices: Vec::new(),
            indices: Vec::new(),
        };
        let stone = Part {
            dims: [1; 3],
            cells: &[23],
            voxel_size_m: 1.,
        };
        // Identical plaques on different joints. Only the first shares a
        // joint with the shelf above them.
        for (i, y) in [(0, 0.), (1, 0.), (0, 1.08)] {
            fine.stamp(i, stone, 0., [&[]; 3], |p| {
                Vec3::from(p.map(|v| v as f32)) + Vec3::Y * y
            })?;
        }
        let before = fine.vertices.clone();
        let shade = |v: &Vertex| (v.face >> 11) & 31;
        assert!(fine.bake_contact(0., 1.).is_err());
        fine.bake_contact(0.8, 1.)?;
        assert!(fine.vertices[..24].iter().any(|v| shade(v) > 1));
        assert!(fine.vertices[24..48].iter().all(|v| shade(v) == 0));
        for (a, b) in fine.vertices.iter().zip(&before) {
            assert_eq!(a.position, b.position);
            assert_eq!(a.face & !(31 << 11), b.face & !(31 << 11));
        }
        Ok(())
    }
}
