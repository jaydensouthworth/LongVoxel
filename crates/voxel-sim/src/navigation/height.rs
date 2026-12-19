//! Immutable terrain samples for navigation and contacts in large crowds.
//!
//! One vertex per grid corner, bilinear within a cell. The profile along a
//! straight ray is a quadratic, so even grazing hits on a diagonal ridge
//! can be found without voxel stepping. Structures and overhangs belong to
//! the collision layer above this field.
use glam::{UVec2, Vec2, Vec3, Vec3Swizzles};

pub struct Heights {
    min: Vec2,
    extent: UVec2,
    scale: f32,
    y: Box<[f32]>,
}

impl Heights {
    /// Sample all four corners of the outermost cells too.
    pub fn new(min: Vec2, extent: UVec2, spacing: f32, mut f: impl FnMut(Vec2) -> f32) -> Self {
        assert!(min.is_finite() && extent.min_element() > 0 && spacing > 0. && spacing.is_finite());
        let mut y = Vec::with_capacity((extent.x as usize + 1) * (extent.y as usize + 1));
        for z in 0..=extent.y {
            for x in 0..=extent.x {
                y.push(f(min + Vec2::new(x as f32, z as f32) * spacing));
            }
        }
        Self {
            min,
            extent,
            scale: spacing.recip(),
            y: y.into_boxed_slice(),
        }
    }

    #[inline]
    fn coords(&self, p: Vec2) -> Vec2 {
        ((p - self.min) * self.scale).clamp(Vec2::ZERO, self.extent.as_vec2())
    }

    #[inline]
    fn square(&self, q: Vec2) -> (UVec2, Vec2) {
        let xy = q.as_uvec2().min(self.extent - UVec2::ONE);
        (xy, q - xy.as_vec2())
    }

    #[inline]
    fn corners(&self, xy: UVec2) -> [f32; 4] {
        let n = self.extent.x as usize + 1;
        let i = xy.y as usize * n + xy.x as usize;
        [self.y[i], self.y[i + 1], self.y[i + n], self.y[i + n + 1]]
    }

    /// Outside the rectangle use the nearest point on the boundary.
    #[inline]
    pub fn height(&self, p: Vec2) -> f32 {
        let (xy, uv) = self.square(self.coords(p));
        let [a, b, c, d] = self.corners(xy);
        let s = a + (b - a) * uv.x;
        s + (c + (d - c) * uv.x - s) * uv.y
    }

    /// Height range over an axis-aligned box, including its partially
    /// covered cells. At exact grid lines only count the enclosed side.
    pub fn range(&self, min: Vec2, max: Vec2) -> [f32; 2] {
        let first = self.coords(min).floor().as_uvec2();
        let last = self.coords(max).ceil().as_uvec2();
        let n = self.extent.x as usize + 1;
        let mut low = f32::INFINITY;
        let mut high = f32::NEG_INFINITY;
        for z in first.y..=last.y {
            let row = n * z as usize;
            for &h in &self.y[row + first.x as usize..=row + last.x as usize] {
                low = low.min(h);
                high = high.max(h);
            }
        }
        [low, high]
    }

    /// Fraction at which the segment enters the ground, including an
    /// endpoint on the surface. A miss returns infinity. Outside the
    /// field the same boundary rule applies as for `height`.
    pub fn hit(&self, start: Vec3, end: Vec3) -> f32 {
        let a = (start.xz() - self.min) * self.scale;
        let v = (end.xz() - start.xz()) * self.scale;
        let dy = end.y - start.y;
        let extent = self.extent.as_vec2();
        let mut t = 0.;
        let mut next = Vec2::splat(f32::INFINITY);
        let mut step = next;
        for k in 0..2 {
            if v[k].abs() <= 1e-8 {
                continue;
            }
            let edge = if v[k] > 0. {
                (a[k].floor() + 1.).max(0.)
            } else {
                (a[k].ceil() - 1.).min(extent[k])
            };
            if !(0. ..=extent[k]).contains(&edge) {
                continue;
            }
            next[k] = (edge - a[k]) / v[k];
            step[k] = v[k].abs().recip();
        }
        loop {
            let stop = next.min_element().min(1.);
            let start_p = (a + v * t).clamp(Vec2::ZERO, extent);
            let end_p = (a + v * stop).clamp(Vec2::ZERO, extent);
            let (xy, _) = self.square((start_p + end_p) * 0.5);
            let [h, r, b, corner] = self.corners(xy);
            let y = start.y + t * dy;
            let z = start.y + stop * dy;
            if y.min(z) <= h.max(r).max(b).max(corner) {
                let q = start_p - xy.as_vec2();
                let w = end_p - start_p;
                let side = r - h;
                let down = b - h;
                let twist = (corner - b) - side;
                // Signed vertical clearance over u in [0,1].
                let c = (y - h) - q.x * side - q.y * (down + twist * q.x);
                if c <= 0. {
                    return t;
                }
                let b = z - y - w.x * (side + twist * q.y) - w.y * (down + twist * q.x);
                let d = -twist * w.x * w.y;
                // Convex clearance can cross twice within one patch.
                if c + b + d <= 0. || (d > 0. && b < 0. && b > -2. * d && b * b >= 4. * d * c) {
                    let disc = (b * b - 4. * d * c).max(0.).sqrt();
                    let u = if b > 0. {
                        (-b - disc) / (2. * d)
                    } else {
                        2. * c / (disc - b)
                    };
                    return t + (stop - t) * u.clamp(0., 1.);
                }
            }
            if stop >= 1. {
                return f32::INFINITY;
            }
            t = stop;
            for k in 0..2 {
                if next[k] <= t {
                    next[k] = if v[k] > 0. && end_p[k] + 1e-5 >= extent[k]
                        || v[k] < 0. && end_p[k] <= 1e-5
                    {
                        f32::INFINITY
                    } else {
                        next[k] + step[k]
                    };
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use glam::{uvec2, vec2, vec3};

    #[test]
    fn a_diagonal_can_hit_despite_clear_corners() {
        let h = Heights::new(Vec2::ZERO, UVec2::ONE, 1., |p| (p.x - p.y).abs());
        let a = vec3(0., 0.375, 0.);
        let b = vec3(1., 0.375, 1.);
        assert!((h.hit(a, b) - 0.25).abs() < 1.0e-6);
        assert!((h.hit(b, a) - 0.25).abs() < 1.0e-6);
        assert!(h.hit(a + Vec3::Y, b + Vec3::Y).is_infinite());
    }

    #[test]
    fn borders_and_axes_are_inclusive() {
        let h = Heights::new(vec2(-4., 0.), uvec2(4, 3), 2., |p| p.x + 0.5 * p.y);
        assert_eq!(h.range(vec2(-2., 2.), vec2(0., 4.)), [-1., 2.]);
        assert_eq!(h.height(vec2(4., 6.)), 7.);
        assert_eq!(h.hit(vec3(4., 8., 6.), vec3(4., 6., 6.)), 0.5);
        assert_eq!(h.hit(vec3(6., 2., 3.), vec3(-8., 5., 0.)), 0.);
        assert_eq!(h.hit(vec3(-8., 5., 2.), vec3(4., 5., 2.)), 1.);
        assert!((h.hit(vec3(8., 6., 3.), vec3(4., 4., 3.)) - 0.25).abs() < 1.0e-5);
        assert_eq!(h.hit(vec3(-1., 1., 5.), vec3(-1., 1., 5.)), 0.);
    }
}
