//! The union of streaming writes may enclose the camera. Retain the
//! empty ball from each pass so an unchanged foreground needn't lose
//! its subpixel coverage every time detail arrives behind it.
use crate::place::VoxelBox;
use crate::types::FrameParams;
use glam::{DVec3, Mat3, Vec2, Vec3};
use std::sync::Arc;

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

// A finer block can put a surface into a cell that was previously
// empty. Its old start can be entirely beyond the new surface. Keep
// these changes separate from the much larger colour-history union.
type Map = [[u8; 48]; 20];
const CLEAR: Map = [[u8::MAX; 48]; 20];

pub(super) struct Additions {
    frame: u64,
    boxes: Arc<[VoxelBox]>,
    tiles: Map,
}

pub(super) fn insert(list: &mut Vec<Additions>, frame: u64, boxes: &Arc<[VoxelBox]>) {
    if boxes.is_empty() { return; }
    list.push(Additions { frame, boxes: boxes.clone(), tiles: CLEAR });
}

fn project(boxes: &[VoxelBox], eye: DVec3, fp: &FrameParams) -> Map {
    let mut out = CLEAR;
    let eye = eye / f64::from(crate::VOXEL_SIZE_M);
    let axis = |v: [f32; 4]| Vec3::new(v[0], v[1], v[2]);
    let basis = Mat3::from_cols(axis(fp.right), -axis(fp.up), axis(fp.forward)).transpose();
    let extent = Mat3::from_cols(basis.x_axis.abs(), basis.y_axis.abs(), basis.z_axis.abs());
    let [tan, aspect, w, h] = fp.params;
    // Include the whole jitter pattern, even a centre across a tile edge.
    let half = Vec2::new(24., 10.);
    let scale = half / Vec2::new(tan * aspect, tan);
    let margin = 2. * half / Vec2::new(w, h);
    for b in boxes {
        let lo = (DVec3::from_array(b.lo.map(|v| v as f64)) - eye).as_vec3();
        let size = Vec3::from_array([0, 1, 2].map(|i| (b.hi[i] - b.lo[i] + 1) as f32));
        let c = basis * (lo + 0.5 * size);
        let r = extent * (0.5 * size) + Vec3::splat(0.03125);
        let far = c.z + r.z;
        if far <= 0. { continue; }
        // Project a camera-aligned enclosure, allowing the box to
        // straddle the eye plane. Each extreme may lie on either face.
        let near = (c.z - r.z).max(1e-6).min(far);
        let a = (c - r).truncate() * scale;
        let b = (c + r).truncate() * scale;
        let low = half - margin + (a / near).min(a / far);
        let high = half + margin + (b / near).max(b / far);
        if high.x < 0. || high.y < 0. || low.x >= 48. || low.y >= 20. { continue; }
        let x0 = low.x as usize;
        let x1 = high.x.min(47.) as usize;
        let y0 = low.y as usize;
        let y1 = high.y.min(19.) as usize;
        // True distance to the box, rounded down in half-metre steps.
        // 255 is reserved for tiles where no start needs shortening.
        let d = lo.max(-lo - size).max(Vec3::ZERO).length();
        let cut = ((d * 0.996 - 2.5) / 8.).min(254.) as u8;
        for row in &mut out[y0..=y1] {
            for v in &mut row[x0..=x1] { *v = (*v).min(cut); }
        }
    }
    out
}

pub(super) fn starts(
    list: &mut Vec<Additions>,
    frame: u64,
    fixed_frames: u32,
    eye: DVec3,
    fp: &mut FrameParams,
) {
    // Give moving rays one visit each. At a fixed pose keep a whole
    // jitter cycle so even a subpixel edge can seed sticky near-depth.
    let interval = 1_u64 << fp.misc2[3] as u32;
    let keep = interval + u64::from(fixed_frames).min(7 * interval);
    list.retain(|c| frame - c.frame < keep);
    if list.is_empty() { return; }
    for c in list {
        if c.frame == frame || fixed_frames == 0 {
            c.tiles = project(&c.boxes, eye, fp);
        }
        for (out, row) in fp.added_depth.iter_mut().zip(&c.tiles) {
            for (v, d) in out.iter_mut().zip(row) { *v = (*v).min(*d); }
        }
    }
    if fp.added_depth != CLEAR {
        fp.added_scale = [48. / fp.params[2], 20. / fp.params[3]];
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_probe_in_front_of_known_empty_space_is_visible_at_the_next_visit() {
        use bytemuck::Zeroable;
        let mut fp = FrameParams::zeroed();
        fp.right = [0., 0., 1., 0.];
        fp.up = [0., 1., 0., 0.5];
        fp.forward = [1., 0., 0., 0.];
        fp.params = [0.5, 16. / 9., 2463., 1388.];
        fp.misc2[3] = 2.; // one pixel of each 2x2
        // A detached slab. All nine neighbouring near-depth samples
        // still describe the wall behind it. Nothing tells the ordinary
        // temporal start where the new surface could be.
        let old_start = 1500. * 0.996 - 2.5;
        let o = 1_i64 << 36;
        let slab = VoxelBox {
            lo: [o + 400, o - 3, o - 3],
            hi: [o + 407, o + 2, o + 2],
        };
        let eye = DVec3::splat(o as f64 * f64::from(crate::VOXEL_SIZE_M));
        let boxes = Arc::from([slab]);
        let mut a = vec![];
        insert(&mut a, 11, &boxes);
        for age in 0..=32 {
            fp.added_scale = [0.; 2];
            fp.added_depth = CLEAR;
            starts(&mut a, 11 + age, 49 + age as u32, eye, &mut fp);
            if age < 32 {
                let cut = f32::from(fp.added_depth[10][24]) * 8.;
                assert!(cut < 400. && 400. < old_start);
                assert!(cut > 384.); // nearer, unchanged geometry retains its skip
                assert_eq!(fp.added_depth[10][20], u8::MAX);
                assert!(fp.added_scale[0] > 0.);
            } else {
                assert_eq!(fp.added_depth, CLEAR);
                assert_eq!(fp.added_scale[0], 0.);
            }
        }
        // Reproject while moving. A quarter-rate sweep needs four frames.
        insert(&mut a, 43, &boxes);
        for age in 0..=4 {
            fp.added_scale = [0.; 2];
            fp.added_depth = CLEAR;
            starts(&mut a, 43 + age, 0, eye - DVec3::Z * age as f64, &mut fp);
            if age < 4 {
                assert_ne!(fp.added_depth[10][24 + age as usize], u8::MAX);
                if age > 1 { assert_eq!(fp.added_depth[10][24], u8::MAX); }
            } else {
                assert_eq!(fp.added_depth, CLEAR);
            }
        }
    }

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
