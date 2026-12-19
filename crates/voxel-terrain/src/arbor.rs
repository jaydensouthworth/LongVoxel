//! Reusable, column-sampled tree geometry. A species author places
//! limbs and groups of leaves in model metres. Instances can share a
//! model with distinct scales, orientations and material palettes.
mod baked;
mod skeleton;
use super::Pillar;
pub use baked::BakedArbor;
use glam::{Vec2, Vec3, Vec3Swizzles};
use voxel_engine::VOXEL_SIZE_M;

/// The first entries of `leaves` are the deepest shade. All material
/// IDs must be nonzero so vegetation never excavates existing layers.
#[derive(Clone, Copy)]
pub struct Foliage {
    pub wood: u8,
    pub leaves: [u8; 8],
}

struct Limb {
    root: Vec3,
    delta: Vec3,
    inv: f32,
    radius: Vec2,
}

struct Tuft {
    center: Vec3,
    radii: Vec3,
    major: Vec2,
    minor: Vec2,
    rise: f32,
    porous: bool,
    salt: u32,
}
/// An arbitrary arrangement of tapering branches and porous ellipsoids.
/// The model's vertical axis is Y. A horizontal column coordinate is XZ.
#[derive(Default)]
pub struct Arbor {
    limbs: Vec<Limb>,
    tufts: Vec<Tuft>,
    bins: Option<Projection>,
}

// A column through the extremity of one bough should not check the
// limbs and leaf clusters on the other side of the tree. Index the
// projection once, in local metres, for all uses of the model.
const SIDE: usize = 16;
struct Projection {
    low: Vec2,
    step: Vec2,
    bins: Vec<Bin>,
}
#[derive(Default)]
struct Bin {
    limbs: Vec<usize>,
    tufts: Vec<usize>,
}
impl Projection {
    fn tile(&self, p: Vec2) -> usize {
        let t = ((p - self.low) * self.step)
            .clamp(Vec2::ZERO, Vec2::splat((SIDE - 1) as f32))
            .as_uvec2();
        t.x as usize + t.y as usize * SIDE
    }

    fn insert(&mut self, lo: Vec2, hi: Vec2, mut add: impl FnMut(&mut Bin)) {
        // Pad for the last ulp of a segment ending on a bin edge.
        let a = self.tile(lo - 0.0001);
        let b = self.tile(hi + 0.0001);
        for row in a / SIDE..=b / SIDE {
            for col in a % SIDE..=b % SIDE {
                add(&mut self.bins[row * SIDE + col]);
            }
        }
    }
}

#[inline]
fn candidates<'a, T>(
    values: &'a [T],
    selected: Option<&'a [usize]>,
) -> impl Iterator<Item = &'a T> {
    let n = selected.map_or(values.len(), |s| s.len());
    (0..n).map(move |i| &values[selected.map_or(i, |s| s[i])])
}

/// Mix model-space cells. Discontinuities are intentional on the
/// silhouette. The same cell takes the same colour at every visit.
#[inline]
fn mix(mut x: u32) -> u32 {
    x ^= x >> 16;
    x = x.wrapping_mul(0x7feb352d);
    x ^= x >> 15;
    x = x.wrapping_mul(0x846ca68b);
    x ^ (x >> 16)
}
impl Arbor {
    /// Append a taper from `a` to `b` with the given end radii, in metres.
    pub fn limb(&mut self, a: Vec3, b: Vec3, start: f32, end: f32) {
        assert!(
            a.is_finite()
                && b.is_finite()
                && start > 0.
                && end >= 0.
                && start.is_finite()
                && end.is_finite()
        );
        let delta = b - a;
        let inv = 1. / delta.xz().length_squared().max(1e-10);
        self.bins = None;
        self.limbs.push(Limb {
            root: a,
            delta,
            inv,
            radius: Vec2::new(start, end),
        });
    }
    /// Append a crown segment. The extremities, including the broken
    /// boundary of the foliage, stay inside the given radii.
    pub fn tuft(&mut self, center: Vec3, radii: Vec3, salt: u32) {
        assert!(center.is_finite() && radii.is_finite() && radii.min_element() > 0.);
        self.bins = None;
        self.tufts.push(Tuft {
            center,
            radii,
            major: Vec2::X / radii.x,
            minor: Vec2::Y / radii.z,
            rise: 0.,
            porous: false,
            salt,
        });
    }
    /// A spray of leaves following a branch. The horizontal projection
    /// is an ellipse from base to tip with `width` as its full cross span.
    /// Leaves follow the slope of the branch, with a vertical spread of
    /// `depth`. All lengths are in metres.
    pub fn spray(&mut self, base: Vec3, tip: Vec3, width: f32, depth: f32, salt: u32) {
        assert!(base.is_finite() && tip.is_finite() && width.is_finite() && depth.is_finite());
        assert!(width > 0. && depth > 0.);
        let delta = (tip - base) * 0.5;
        let across = delta.xz().try_normalize().unwrap_or(Vec2::X).perp();
        let along = delta.xz().length();
        if along < 1e-5 {
            self.tuft(
                (base + tip) * 0.5,
                Vec3::new(width * 0.5, delta.y.abs() + depth * 0.5, width * 0.5),
                salt,
            );
            return;
        }
        let reach = delta.xz().abs() + across.abs() * (0.5 * width);
        self.bins = None;
        self.tufts.push(Tuft {
            center: (base + tip) * 0.5,
            radii: Vec3::new(reach.x, depth * 0.5, reach.y),
            major: delta.xz() / (along * along),
            minor: across * (2. / width),
            rise: delta.y,
            porous: true,
            salt,
        });
    }

    /// Index the horizontal reach of each part of a frequently reused
    /// tree. This does not change paint order or resolution. Adding a
    /// limb or tuft discards the index until the next call.
    pub fn prepare(&mut self) {
        let limb_box = |l: &Limb| {
            let a = l.root.xz();
            let b = a + l.delta.xz();
            let r = l.radius.max_element();
            (a.min(b) - r, a.max(b) + r)
        };
        let leaf_box = |t: &Tuft| (t.center.xz() - t.radii.xz(), t.center.xz() + t.radii.xz());
        let mut low = Vec2::splat(f32::INFINITY);
        let mut high = Vec2::splat(f32::NEG_INFINITY);
        for (a, b) in self
            .limbs
            .iter()
            .map(limb_box)
            .chain(self.tufts.iter().map(leaf_box))
        {
            low = low.min(a);
            high = high.max(b);
        }
        if !low.is_finite() || !high.is_finite() {
            return;
        }
        let mut index = Projection {
            low,
            step: (SIDE as f32) / (high - low).max(Vec2::splat(0.01)),
            bins: (0..SIDE * SIDE).map(|_| Bin::default()).collect(),
        };
        for (i, limb) in self.limbs.iter().enumerate() {
            let (a, b) = limb_box(limb);
            index.insert(a, b, |bin| bin.limbs.push(i));
        }
        for (i, tuft) in self.tufts.iter().enumerate() {
            let (a, b) = leaf_box(tuft);
            index.insert(a, b, |bin| bin.tufts.push(i));
        }
        self.bins = Some(index);
    }

    /// Write one column. `xz` is relative to the foot in model metres,
    /// with rotation and scale already removed. `base` is the foot's
    /// Y in voxels. `scale` maps model metres back to world metres.
    pub fn paint(
        &self,
        xz: Vec2,
        base: i32,
        scale: f32,
        step: i64,
        palette: Foliage,
        c: &mut Pillar<'_>,
    ) {
        debug_assert!(step > 0 && scale > 0. && scale.is_finite());
        debug_assert!(palette.wood != 0 && !palette.leaves.contains(&0));
        let n = scale / VOXEL_SIZE_M;
        let at = |v: f32| base + (n * v).round() as i32;
        let bin = self.bins.as_ref().map(|b| &b.bins[b.tile(xz)]);
        for l in candidates(&self.limbs, bin.map(|b| b.limbs.as_slice())) {
            let a = xz - l.root.xz();
            let d = l.delta.xz();
            let along = a.dot(d) * l.inv;
            let t = along.clamp(0., 1.);
            let rr = (a - d * t).length_squared();
            let r = l.radius;
            if rr > r.max_element().powi(2) {
                continue;
            }
            // The horizontal section at t contains the column if
            // |a - d*t|² <= (r.x + t*(r.y-r.x))². Solve from
            // either end, including vertical limbs and linear cases.
            let change = r.y - r.x;
            let aa = d.length_squared() - change * change;
            let b = a.dot(d) + r.x * change;
            let c0 = a.length_squared() - r.x * r.x;
            let c1 = (a - d).length_squared() - r.y * r.y;
            let discr = b * b - aa * c0;
            if discr < 0. && c0 > 0. && c1 > 0. {
                continue;
            }
            let root = discr.max(0.).sqrt();
            let lo = if c0 <= 0. {
                0.
            } else if b + root > 0. {
                c0 / (b + root)
            } else {
                continue;
            };
            let hi = if c1 <= 0. {
                1.
            } else if aa - b + root > 0. {
                1. - c1 / (aa - b + root)
            } else {
                continue;
            };
            if lo > hi {
                continue;
            }
            let v = l.root.y + lo * l.delta.y;
            let w = l.root.y + hi * l.delta.y;
            let a = r.x + change * lo;
            let b = r.x + change * hi;
            let low = at((v - a).min(w - b));
            c.fill(low, at((v + a).max(w + b)).max(low + 1), palette.wood);
        }
        let p = (xz * 5.).floor().as_ivec2();
        let key = (p.x as u32).wrapping_mul(0x9e3779b9) ^ (p.y as u32).wrapping_mul(0xd1b54a35);
        for t in candidates(&self.tufts, bin.map(|b| b.tufts.as_slice())) {
            let local = xz - t.center.xz();
            let u = local.dot(t.major);
            let rr = u * u + local.dot(t.minor).powi(2);
            if rr >= 1. {
                continue;
            }
            let extent = (1. - rr).sqrt() * t.radii.y;
            let center = t.center.y + u * t.rise;
            let bottom = at(center - extent);
            let top = at(center + extent);
            if step >= 16 {
                // Use the same model-space clumps and expected porosity
                // as the finer shells. A solid, flat-coloured ellipsoid
                // otherwise switches on at the metre cut.
                let s = mix(t.salt ^ key);
                let gap = (s & 1023) as f32 * (0.41 / 1023.);
                if rr + gap < 1. {
                    let v = (1. - rr - gap).sqrt() * t.radii.y;
                    let middle = at(center);
                    let light = ((s >> 30) as usize) + 2;
                    c.fill(at(center - v), middle, palette.leaves[light - 1]);
                    c.fill(middle, at(center + v), palette.leaves[light + 1]);
                }
                continue;
            }
            // Changing only the rim height produces vertical streaks
            // several metres long. Test small volumes in all three axes.
            // Deep leaves stay connected and the shell breaks into sprays.
            let cell = if t.porous {
                1
            } else {
                (0.172 * n).round().clamp(2., 6.) as i32
            };
            let z = mix(t.salt ^ key);
            let fine = if t.porous {
                let q = (xz * n).floor().as_ivec2();
                mix(z
                    ^ (q.x as u32).wrapping_mul(0x5bd1e995)
                    ^ (q.y as u32).wrapping_mul(0x27d4eb2f))
            } else {
                z
            };
            let mut low = bottom;
            while low < top {
                let k = (low - base).div_euclid(cell);
                let high = (base + (k + 1) * cell).min(top);
                let v = (((low - base) + (high - base)) as f32 * (0.5 / n) - center) / t.radii.y;
                let s = mix(fine ^ (k as u32).wrapping_mul(0xa511e9b3));
                let energy = rr + v * v;
                let bite = if t.porous {
                    // Holes at twig scale, then a finer broken fringe.
                    let group = mix(z ^ (k.div_euclid(3) as u32).wrapping_mul(0xd1b54a35));
                    (group & 255) as f32 * (0.48 / 255.) + (s & 255) as f32 * (0.75 / 255.) - 0.21
                } else {
                    (s & 1023) as f32 * (0.41 / 1023.)
                };
                if energy + bite <= 1. {
                    let tone = ((s >> 30) as i32
                        + 2
                        + (v * 2.1).round() as i32
                        + i32::from(t.salt & 1 != 0))
                    .clamp(0, 7);
                    c.fill(low, high, palette.leaves[tone as usize]);
                }
                low = high;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Layers;
    use glam::vec3;
    fn sample(tree: &Arbor, y: i64) -> [u8; 64] {
        let mut l = Layers::default();
        l.build(0, 0, 1, |x, z, c| {
            tree.paint(
                Vec2::new(x as f32, z as f32) * VOXEL_SIZE_M,
                0,
                1.,
                1,
                Foliage {
                    wood: 42,
                    leaves: [1, 2, 3, 4, 5, 6, 7, 8],
                },
                c,
            );
        });
        let mut m = [0; 64];
        l.sample(y, 1, &mut m, &mut [0.; 3]);
        m
    }
    #[test]
    fn indexing_preserves_every_sample_and_new_growth() {
        let mut tree = Arbor::default();
        tree.limb(vec3(0., -0.3, 0.), Vec3::Y * 5., 0.37, 0.098);
        for i in 0..18 {
            let (u, v) = (2.4 * i as f32).sin_cos();
            let start = Vec3::Y * (1. + i as f32 * 0.22);
            let end = start + vec3(u, 0.54, v) * 1.8;
            tree.limb(start, end, 0.13, 0.065);
            tree.tuft(end, vec3(0.93, 0.82, 1.25), i * 79);
        }
        let probes = |tree: &Arbor| {
            let mut l = Layers::default();
            let mut answers = Vec::new();
            for step in [1, 4, 16] {
                for x in -10..=10 {
                    for z in -10..=10 {
                        l.build(x * 4, z * 4, 1, |u, v, c| {
                            tree.paint(
                                Vec2::new(u as f32, v as f32) * 0.095,
                                0,
                                1.,
                                step,
                                Foliage {
                                    wood: 99,
                                    leaves: [1, 2, 3, 4, 5, 6, 7, 8],
                                },
                                c,
                            )
                        });
                        for y in (-8..120).step_by(4 * step as usize) {
                            let mut mats = [0; 64];
                            let bits = l.sample(y, step, &mut mats, &mut [0.; 3]);
                            answers.push((bits, mats));
                        }
                    }
                }
            }
            answers
        };
        let raw = probes(&tree);
        tree.prepare();
        assert!(tree.bins.is_some());
        assert_eq!(probes(&tree), raw);
        tree.tuft(Vec3::ZERO, Vec3::splat(0.33), 43);
        assert!(tree.bins.is_none());
        assert_ne!(probes(&tree), raw);
        tree.prepare();
        tree.limb(Vec3::ZERO, Vec3::X * 4., 0.15, 0.12);
        assert!(tree.bins.is_none());
    }

    #[test]
    fn a_plumb_stem_actually_tapers() {
        let mut stem = Arbor::default();
        stem.limb(Vec3::ZERO, Vec3::Y * 4., 0.39, 0.05);
        let foot = sample(&stem, 0);
        let head = sample(&stem, 60);
        assert!(foot.iter().all(|m| *m == 42));
        assert_eq!(head[0], 42);
        assert_eq!(head[3], 0);
        let mut back = Arbor::default();
        back.limb(Vec3::Y * 4., Vec3::ZERO, 0.05, 0.39);
        assert_eq!(head, sample(&back, 60));
    }
    #[test]
    fn vertical_limb_and_two_separate_crowns() {
        let mut tree = Arbor::default();
        tree.limb(Vec3::ZERO, Vec3::Y * 3., 0.34, 0.21);
        tree.tuft(Vec3::Y * 2.5, Vec3::splat(0.62), 675);
        tree.tuft(Vec3::Y * 5.5, vec3(0.82, 1., 0.82), 76);
        assert!(sample(&tree, 15).iter().all(|m| *m == 42));
        assert!(sample(&tree, 63).iter().all(|m| *m == 0));
        let m = sample(&tree, 87);
        assert!(m.iter().all(|m| (1..=8).contains(m)));
        assert!(m.iter().any(|&x| x != m[0]));
        assert_eq!(m, sample(&tree, 87));
    }
}
