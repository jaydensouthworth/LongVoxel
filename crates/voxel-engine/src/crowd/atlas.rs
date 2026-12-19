//! Orthographic directional views of the posed voxel surface. Each
//! A texel packs paint (8 bits), a local octahedral normal (6+6 bits),
//! four coverage samples and signed depth (8 bits) in one word.
//! Sunlight, team colours and fog are applied at draw time.
use super::{Model, SAMPLES};
use anyhow::{ensure, Result};
use glam::{Quat, Vec2, Vec3};
use rayon::prelude::*;
use std::f32::consts::{PI, TAU};

pub(super) const SIDE: usize = 32;
pub(super) const AZIMUTHS: usize = 16;
pub(super) const ELEVATIONS: usize = 9;
pub(super) const PHASES: usize = 16;
// Four floats describe the image rectangle about the model's centre.
// See shaders/crowd.glsl for matching addressing and orientation.
const WORDS: usize = 4 + SIDE * SIDE;
pub(super) const fn words(phases: usize) -> usize {
    AZIMUTHS * ELEVATIONS * phases * WORDS
}

#[derive(Clone, Copy)]
struct Basis {
    right: Vec3,
    up: Vec3,
    eye: Vec3,
}

impl Basis {
    fn new(azimuth: usize, elevation: usize) -> Self {
        let (sa, ca) = (TAU * azimuth as f32 / AZIMUTHS as f32).sin_cos();
        let (se, ce) = (PI * (elevation as f32 / (ELEVATIONS - 1) as f32 - 0.5)).sin_cos();
        let eye = Vec3::new(ca * ce, se, sa * ce);
        let right = Vec3::new(sa, 0., -ca);
        Self {
            right,
            up: eye.cross(right),
            eye,
        }
    }

    fn project(self, p: Vec3) -> Vec3 {
        Vec3::new(self.right.dot(p), self.up.dot(p), self.eye.dot(p))
    }
}

fn oct(n: Vec3) -> u32 {
    let mut p = n.truncate() / n.abs().element_sum();
    if n.z < 0. {
        use glam::Vec2Swizzles;
        let sign = Vec2::select(p.cmplt(Vec2::ZERO), Vec2::NEG_ONE, Vec2::ONE);
        p = (Vec2::ONE - p.yx().abs()) * sign;
    }
    // Leave 63 unused. The six cardinal directions then encode exactly.
    let v = ((p + Vec2::ONE) * 31.).round().as_uvec2();
    v.x | v.y << 6
}

// Projected origin and two edges of a parallelogram. Rasterising one
// rectangle at a time avoids cracks along the two triangles' diagonal.
struct Quad {
    origin: Vec3,
    u: Vec3,
    v: Vec3,
    surface: u32,
}

fn image(
    model: &Model,
    normals: &[Vec3],
    sample: usize,
    view: Basis,
    quads: &mut Vec<Quad>,
    out: &mut [u32],
) -> Result<()> {
    let frame = sample * model.part_count();
    let mut low = Vec2::splat(f32::INFINITY);
    let mut high = -low;
    quads.clear();
    for (f, &shading) in model.vertices.chunks_exact(4).zip(normals) {
        if shading==Vec3::ZERO {continue;}
        let j = model.joints[frame + ((f[0].face >> 16) & 255) as usize];
        let q = Quat::from_array(j.rotation);
        let at = Vec3::from_array([
            j.translation[0],
            j.translation[1] - model.center_y,
            j.translation[2],
        ]);
        let axis = (f[0].face >> 9) & 3;
        let mut local = Vec3::ZERO;
        local[axis as usize] = if f[0].face & 256 != 0 { 1. } else { -1. };
        let normal = q * local;
        if view.eye.dot(normal) <= 1e-6 {
            continue;
        }
        let vertex = |i: usize| q * Vec3::from(f[i].position) + at;
        let p = view.project(vertex(0));
        let u = view.project(vertex(1)) - p;
        let v = view.project(vertex(3)) - p;
        if u.truncate().perp_dot(v.truncate()) <= 0. {
            continue;
        }
        low = low.min((p + u.min(Vec3::ZERO) + v.min(Vec3::ZERO)).truncate());
        high = high.max((p + u.max(Vec3::ZERO) + v.max(Vec3::ZERO)).truncate());
        quads.push(Quad {
            origin: p,
            u,
            v,
            surface: (f[0].face & 255) | oct(q * shading) << 8,
        });
    }
    let span = high - low;
    ensure!(
        span.is_finite() && span.min_element() > 0.,
        "empty crowd view"
    );
    let center = (low + high) * 0.5;
    out[..4].copy_from_slice(&[center.x, center.y, span.x * 0.5, span.y * 0.5].map(f32::to_bits));
    let image = &mut out[4..];
    let scale = Vec2::splat(SIDE as f32) / span;
    let depth_scale = 127.5 / model.radius;
    // Each lane is in a different quadrant. The rotated pattern
    // separates both rows and columns even on near-axial slivers.
    use glam::Vec4;
    const X: Vec4 = Vec4::new(-0.125,0.375,-0.375,0.125);
    const Y: Vec4 = Vec4::new(-0.375,-0.125,0.125,0.375);
    for f in quads.iter() {
        let p = (f.origin.truncate() - low) * scale - Vec2::splat(0.5);
        let u = f.u.truncate() * scale;
        let v = f.v.truncate() * scale;
        let start = (p + u.min(Vec2::ZERO) + v.min(Vec2::ZERO) - Vec2::splat(0.3751))
            .ceil()
            .as_uvec2();
        let end = (p + u.max(Vec2::ZERO) + v.max(Vec2::ZERO) + Vec2::splat(0.3751))
            .floor()
            .as_uvec2();
        let det = u.perp_dot(v);
        if det <= 0. {
            continue;
        }
        let ds = (X*v.y - Y*v.x)/det;
        let dt = (Y*u.x - X*u.y)/det;
        for y in start.y..=end.y.min(SIDE as u32 - 1) {
            for x in start.x..=end.x.min(SIDE as u32 - 1) {
                let d = Vec2::new(x as f32, y as f32) - p;
                let a = d.perp_dot(v) / det;
                let b = u.perp_dot(d) / det;
                let hit = (ds + Vec4::splat(a-0.5)).abs().max((dt + Vec4::splat(b-0.5)).abs());
                let mask = hit.cmple(Vec4::splat(0.50001)).bitmask();
                if mask == 0 {continue;}
                // Prefer a particular sample of the four, alternating
                // over a 2x2 patch. Keep its nearest surface. A tiny
                // foreground triangle mustn't paint an entire texel.
                let dst = &mut image[x as usize + y as usize * SIDE];
                let previous = (*dst >> 20)&15;
                let choice = (x & 1) | ((y & 1)<<1);
                let bits = mask | previous;
                let i = (((bits | (bits<<4))>>choice).trailing_zeros()+choice)&3;
                *dst |= mask<<20;
                if mask & (1<<i) == 0 { continue; }
                let i=i as usize;
                let z = f.origin.z + (a+ds[i])*f.u.z + (b+dt[i])*f.v.z;
                let depth = (z * depth_scale + 127.5).round().clamp(0., 255.) as u32;
                if previous & (1<<i)==0 || depth >= *dst >> 24 {
                    *dst = f.surface | depth << 24 | bits<<20;
                }
            }
        }
    }
    Ok(())
}

pub(super) fn bake(model: &Model, samples: Option<&[usize]>, held:&[bool]) -> Result<Vec<u32>> {
    // The average direction belongs to the paint. Winding and
    // visibility above always use the actual plane of the rectangle.
    let normals = model
        .vertices
        .chunks_exact(4)
        .map(|f| {
            if held[((f[0].face>>16)&255) as usize] {return Vec3::ZERO;}
            let avg = f
                .iter()
                .map(|v| super::surface::normal(v.face))
                .sum::<Vec3>();
            avg.try_normalize()
                .unwrap_or_else(|| super::surface::normal(f[0].face))
        })
        .collect::<Vec<_>>();
    let mut views = vec![0u32; words(model.phases)];
    views.par_chunks_mut(WORDS).enumerate().try_for_each_init(
        Vec::new,
        |quads, (index, out)| {
            let view = Basis::new(index % AZIMUTHS, (index / AZIMUTHS) % ELEVATIONS);
            let phase=index/(AZIMUTHS*ELEVATIONS);
            let sample=samples.map_or(phase*(SAMPLES/model.phases),|v|v[phase]);
            image(
                model,
                &normals,
                sample,
                view,
                quads,
                out,
            )
        },
    )?;
    Ok(views)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::crowd::{Frame, Instance, Pose};
    use crate::types::Camera;
    use glam::DVec3;

    #[test]
    fn fewer_view_phases_keep_the_sampled_images_and_joint_data() -> Result<()> {
        let parts = [crate::crowd::Part {
            dims: [2, 1, 1],
            cells: &[1, 12],
            voxel_size_m: 0.1,
        }];
        let poses = std::array::from_fn::<_, SAMPLES, _>(|i| Pose {
            rotation: Quat::from_rotation_y(i as f32 * 0.08),
            translation: Vec3::new(-0.1, i as f32 / 100., -0.05),
        });
        let full = Model::bake_parts(&parts, &poses)?;
        assert_eq!(full.view_phases(), PHASES);
        for n in [0, 3, PHASES * 2] {
            assert!(Model::bake_parts_with_phases(&parts, &poses, n).is_err());
        }
        for n in [1, 2, 4, 8] {
            let mut m = Model::bake_parts_with_phases(&parts, &poses, n)?;
            assert_eq!(m.view_phases(), n);
            assert_eq!(m.buffers()[0], full.buffers()[0]);
            assert_eq!(full.bytes() - m.bytes(), 4 * words(PHASES - n));
            for (i, image) in m.atlas.chunks_exact(words(1)).enumerate() {
                let j = words(i * PHASES / n);
                assert_eq!(image, &full.atlas[j..j + words(1)]);
            }
            assert_eq!(m.add_palette(&[[1, 12]])?, 1);
            assert_eq!(m.palettes(), 1);
            assert_eq!(m.atlas[words(n)] >> 8 & 255, 12);
        }
        Ok(())
    }

    #[test]
    fn a_thin_blade_survives_between_texel_centres() -> Result<()> {
        // Width of the bounding box is two metres. The edge-on blade
        // covers 0.32 of a texel at the very right edge, missing every
        // centre. It should still cover a fraction of each row, and the
        // shadow must see the same area as the actor.
        let parts = [
            crate::crowd::Part {
                dims: [2, 16, 4],
                cells: &[1; 128],
                voxel_size_m: 0.125,
            },
            crate::crowd::Part {
                dims: [1, 50, 1],
                cells: &[2; 50],
                voxel_size_m: 0.02,
            },
        ];
        let poses = [
            Pose { rotation: Quat::IDENTITY, translation: Vec3::new(0., 0., 0.5) },
            Pose { rotation: Quat::IDENTITY, translation: Vec3::new(0., 0.5, -1.) },
        ].repeat(SAMPLES);
        let model = Model::bake_parts(&parts, &poses)?;
        let front = 4 * AZIMUTHS * WORDS + 4;
        let side = &model.atlas[front..front+SIDE*SIDE];
        for row in 8..24 {
            let blade = side[row*SIDE+31];
            assert_eq!(blade & 255, 2);
            assert_eq!(blade >> 20 & 15, 2);
            assert_eq!(side[row*SIDE+30], 0);
        }
        // A rigid track can instead retain this part in 3D. Its
        // triangles are reused at the start of the base level. It
        // must be absent from every directional view to avoid ghosts.
        let retained=Model::bake_tracks_retaining(&parts,&poses,&[0],&[0.;2],&[1.;2*SAMPLES],&[1])?;
        assert_eq!(retained.retained,36);
        assert_eq!(retained.indices.len(),model.indices.len());
        for &i in &retained.indices[..36] {
            assert_eq!((retained.vertices[i as usize].face>>16)&255,1);
        }
        for v in retained.atlas.chunks_exact(WORDS) {
            assert!(!v[4..].iter().any(|&p| p&255==2));
        }
        assert!(Model::bake_tracks_retaining(&parts,&poses,&[0],&[0.;2],&[1.;2*SAMPLES],&[2]).is_err());
        Ok(())
    }

    #[test]
    fn depth_tracks_the_nearest_material_on_all_six_sides() -> Result<()> {
        let mut grid = [0u8; 8];
        for (i, v) in grid.iter_mut().enumerate() {
            *v = i as u8 + 1;
        }
        let poses = [Pose {
            rotation: Quat::IDENTITY,
            translation: Vec3::new(-0.0625, 0., -0.0625),
        }; SAMPLES];
        let mut m = Model::bake(&[([2; 3], &grid)], &poses)?;
        let palette = m.add_palette(&[[1, 139], [5, 239], [255, 49]])?;
        assert_eq!(palette, 1);
        assert!(m.add_palette(&[[1, 0]]).is_err());
        assert_eq!(m.add_palette(&[[1, 7]])?, 2);
        assert_eq!(m.view_phases(), 1);
        assert_eq!(m.atlas.len(), words(1) + 128);
        for (data, expected) in m.atlas[words(1)..]
            .chunks_exact(64)
            .zip([[0, 139, 239, 49], [0, 7, 5, 255]])
        {
            assert_eq!(
                [0, 1, 5, 255].map(|j| (data[j / 4] >> ((j % 4) * 8)) as u8),
                expected
            );
        }
        for (a, b, axis, positive) in [
            (0, 4, 0, true),
            (8, 4, 0, false),
            (4, 4, 2, true),
            (12, 4, 2, false),
            (0, 8, 1, true),
            (0, 0, 1, false),
        ] {
            let start = (a + b * AZIMUTHS) * WORDS;
            let view = &m.atlas[start..start + WORDS];
            assert!((f32::from_bits(view[2]) - 0.0625).abs() < 1e-6);
            for &pixel in &view[4..] {
                assert_ne!(pixel & 255, 0);
                assert_eq!(pixel >> 20 & 15, 15);
                assert_eq!(((pixel & 255) - 1) >> axis & 1, positive as u32);
                assert!(pixel >> 24 > 128);
            }
        }
        let cam = Camera {
            pos: DVec3::new(2e6, 0., -2e6),
            yaw: 0.,
            pitch: 0.,
            fov_y: 1.,
        };
        let mut frame = Frame::default();
        let models = [m];
        let mut view = frame.begin(&models, cam, [2560, 1440])?;
        for x in [-1., 1., 250.] {
            view.push_with_palette(
                0,
                Instance {
                    at: cam.pos + DVec3::new(x, 0., 0.01),
                    facing: Vec2::X,
                    phase: 0.,
                    uniform: [0, 0],
                    selected: true,
                },
                Vec2::ZERO,
                palette,
            );
        }
        let count = frame.counts();
        for item in frame.batches[0]
            .geometry
            .iter()
            .chain(&frame.batches[0].distant)
        {
            assert_eq!(item.style, 1 << 17 | 1 << 16);
        }
        assert_eq!((count.geometry, count.distant, count.culled), (1, 1, 1));
        assert!((frame.batches[0].geometry[0].position[2] - 0.01).abs() < 1e-7);
        Ok(())
    }
}
