//! Reusable, column-sampled tree geometry. A species author places
//! limbs and groups of leaves in model metres. Instances can share a
//! model with distinct scales, orientations and material palettes.
use super::Pillar;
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
    inv: Vec2,
    salt: u32,
}
/// An arbitrary arrangement of tapering branches and porous ellipsoids.
/// The model's vertical axis is Y. A horizontal column coordinate is XZ.
#[derive(Default)]
pub struct Arbor {
    limbs: Vec<Limb>,
    tufts: Vec<Tuft>,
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
        self.tufts.push(Tuft {
            center,
            radii,
            inv: radii.xz().recip(),
            salt,
        });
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
        for l in &self.limbs {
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
        for t in &self.tufts {
            let rr = ((xz - t.center.xz()) * t.inv).length_squared();
            if rr >= 1. {
                continue;
            }
            let extent = (1. - rr).sqrt() * t.radii.y;
            let bottom = at(t.center.y - extent);
            let top = at(t.center.y + extent);
            if step >= 16 {
                if rr < 0.76 {
                    c.fill(bottom, top, palette.leaves[4]);
                }
                continue;
            }
            // Changing only the rim height produces vertical streaks
            // several metres long. Test small volumes in all three axes.
            // Deep leaves stay connected and the shell breaks into sprays.
            let cell = (0.172 * n).round().clamp(2., 6.) as i32;
            let z = mix(t.salt ^ key);
            let mut low = bottom;
            while low < top {
                let k = (low - base).div_euclid(cell);
                let high = (base + (k + 1) * cell).min(top);
                let v =
                    (((low - base) + (high - base)) as f32 * (0.5 / n) - t.center.y) / t.radii.y;
                let s = mix(z ^ (k as u32).wrapping_mul(0xa511e9b3));
                let energy = rr + v * v;
                let bite = (s & 1023) as f32 * (0.41 / 1023.);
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
