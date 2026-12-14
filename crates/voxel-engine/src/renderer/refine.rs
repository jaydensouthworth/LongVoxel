//! The union of streaming writes may enclose the camera. Retain the
//! empty ball from each pass so an unchanged foreground needn't lose
//! its subpixel coverage every time detail arrives behind it.
use crate::place::VoxelBox;
use glam::DVec3;

pub(super) struct Change {
    pub frame: u64,
    bounds: VoxelBox,
    centre: DVec3,
    radius: f32,
}

impl Change {
    fn clearance(&self, eye: DVec3) -> f32 {
        (self.radius - (eye.distance(self.centre) / f64::from(crate::VOXEL_SIZE_M)) as f32).max(0.)
    }
}

pub(super) fn record(
    changes: &mut Vec<Change>,
    frame: u64,
    bounds: VoxelBox,
    ball: Option<([f64; 3], f32)>,
) {
    let (at, radius) = ball.unwrap_or_default();
    let centre = DVec3::from(at);
    if let Some(last) = changes.last_mut().filter(|c| c.frame == frame) {
        last.bounds = last.bounds.union(bounds);
        // Keep one record per frame, even when it takes many packets.
        last.radius = last.clearance(centre).min(radius);
        last.centre = centre;
    } else {
        changes.push(Change {
            frame,
            bounds,
            centre,
            radius,
        });
    }
}

pub(super) fn params(changes: &[Change], origin: [i64; 3], eye: DVec3) -> [[f32; 4]; 2] {
    let Some((first, rest)) = changes.split_first() else {
        return [[0.; 4]; 2];
    };
    let mut b = first.bounds;
    let mut nearest = first.clearance(eye);
    for c in rest {
        b = b.union(c.bounds);
        nearest = nearest.min(c.clearance(eye));
    }
    let lo = [0, 1, 2].map(|i| (b.lo[i] - origin[i]) as f32);
    let hi = [0, 1, 2].map(|i| (b.hi[i] - origin[i] + 1) as f32);
    [[lo[0], lo[1], lo[2], 1.], [hi[0], hi[1], hi[2], nearest]]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn motion_and_rebasing_preserve_the_foreground_between_updates() {
        let mut a = vec![];
        let o = 1_i64 << 36;
        let eye = DVec3::splat(o as f64 * f64::from(crate::VOXEL_SIZE_M));
        let block = |d| VoxelBox {
            lo: [o + d; 3],
            hi: [o + d + 7; 3],
        };
        record(&mut a, 10, block(-520), Some((eye.to_array(), 512.)));
        record(
            &mut a,
            10,
            block(768),
            Some(((eye + DVec3::X).to_array(), 752.)),
        );
        assert_eq!(a.len(), 1);
        let p = params(&a, [o; 3], eye + 2. * DVec3::X);
        assert_eq!(p, [[-520., -520., -520., 1.], [776., 776., 776., 480.]]);
        record(&mut a, 11, block(80), Some((eye.to_array(), 80.)));
        assert_eq!(params(&a, [o; 3], eye)[1][3], 80.);
        assert_eq!(params(&a, [o; 3], eye + 10. * DVec3::Y)[1][3], 0.);
        record(&mut a, 11, block(0), None);
        assert_eq!(params(&a, [o; 3], eye)[1][3], 0.);
        assert_eq!(params(&[], [o; 3], eye), [[0.; 4]; 2]);
    }
}
