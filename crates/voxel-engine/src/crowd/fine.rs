//! An optional surface for voxel features visible at close range.
//! Each corner follows one joint. Unchanged geometry
//! shares its original vertices. The additional surface is built once.
mod contact;
mod interior;
use super::{surface, Model, Part, Vertex, MAX_PARTS};
use anyhow::{ensure, Result};
use glam::{Mat3, Quat, Vec3};

pub(super) struct Level {
    pub start: u32,
    pub error_m: f32,
    pub radius: f32,
}

/// Constructed by [Model::refine]. The first stamp on a joint replaces
/// that joint's base geometry. Further stamps add to the replacement.
/// Joints without stamps keep the original geometry.
pub struct FineSurface {
    parts: usize,
    replaced: [bool; MAX_PARTS],
    stamps: Vec<usize>,
    vertices: Vec<Vertex>,
    indices: Vec<u32>,
}

impl FineSurface {
    /// Attach a voxel grid to a joint. `place` maps a corner in integer
    /// cell coordinates to that joint's local frame in metres, relative
    /// to the low corner of the original part. Give integer grid planes
    /// where the slope changes in `breaks`. An affine transform needs
    /// none. Preserve axis handedness and keep grid edges straight
    /// between breaks so neighbouring cells share the same boundary.
    /// Rounding runs from zero for planar facets to one for a full
    /// occupancy gradient.
    pub fn stamp(
        &mut self,
        joint: usize,
        grid: Part<'_>,
        rounding: f32,
        breaks: [&[u32]; 3],
        place: impl Fn([u32; 3]) -> Vec3,
    ) -> Result<()> {
        self.skin(&[joint], grid, rounding, breaks, |key| (joint, place(key)))
    }

    /// Replace several rigid pieces with a connected grid. Return a joint
    /// and position for each corner in a **common bind frame** in metres.
    /// The joint's pose takes that frame into the actor's pose. Every
    /// occurrence of a corner must get the same binding. Add breaks where
    /// bindings change so no unsplit edge crosses a moving row.
    ///
    /// This works with the ordinary packed vertex and one transform per
    /// vertex. A cell spanning joints cannot be split into components.
    pub fn skin(
        &mut self,
        replace: &[usize],
        grid: Part<'_>,
        rounding: f32,
        breaks: [&[u32]; 3],
        bind: impl Fn([u32; 3]) -> (usize, Vec3),
    ) -> Result<()> {
        ensure!(
            !replace.is_empty() && replace.iter().all(|&i| i < self.parts),
            "unknown fine surface joint"
        );
        let joint = replace[0];
        ensure!((0. ..=1.).contains(&rounding), "invalid surface rounding");
        let begin = self.vertices.len();
        let index = self.indices.len();
        let result = (|| {
            surface::extract_split(
                joint as u32,
                grid,
                breaks,
                &mut self.vertices,
                &mut self.indices,
            )?;
            ensure!(self.vertices.len() > begin, "empty fine part");
            let vertices = &mut self.vertices[begin..];
            if rounding > 0. {
                surface::sculpt(grid, vertices, rounding);
            }
            for quad in vertices.chunks_exact_mut(4) {
                // The mean tangents are shared by the two triangles.
                // Keep one diffuse plane across a slightly twisted block.
                let mut p = [Vec3::ZERO; 4];
                for (corner, point) in quad.iter_mut().zip(&mut p) {
                    let c = (Vec3::from(corner.position) / grid.voxel_size_m)
                        .round()
                        .as_uvec3();
                    let (id, pos) = bind(c.to_array());
                    ensure!(id < self.parts, "unknown skin joint");
                    corner.face = (corner.face & !(255 << 16)) | (id as u32) << 16;
                    *point = pos;
                }
                let u = p[1] - p[0] + (p[2] - p[3]);
                let v = p[3] - p[0] + (p[2] - p[1]);
                let Some(n) = u.cross(v).try_normalize() else {
                    anyhow::bail!("degenerate fine cell on joint {joint} at {p:?}")
                };
                let f = quad[0].face;
                let axis = ((f >> 9) & 3) as usize;
                let sign = if f & 256 != 0 { 1. } else { -1. };
                let mut transform = Mat3::IDENTITY;
                *transform.col_mut(axis) = sign * n;
                let a = if sign > 0. { u } else { v };
                *transform.col_mut((axis + 1) % 3) = a.normalize();
                *transform.col_mut((axis + 2) % 3) = sign * n.cross(a.normalize());
                for (corner, point) in quad.iter_mut().zip(p) {
                    let normal = if rounding == 0. {
                        n
                    } else {
                        transform * surface::normal(corner.face)
                    };
                    corner.position = point.to_array();
                    corner.face = orient(corner.face, normal);
                }
            }
            Ok(())
        })();
        if result.is_ok() {
            self.stamps.push(begin/4);
            for &id in replace {
                self.replaced[id] = true;
            }
        } else {
            self.vertices.truncate(begin);
            self.indices.truncate(index);
        }
        result
    }
}

// Reuse the same tangent codes as the regular surface. Picking the
// dominant axis bounds rounding error at oblique angles.
pub(super) fn orient(face: u32, n: Vec3) -> u32 {
    let a = n.abs().max_position();
    let component = |i: usize| ((n[(a + i) % 3] * 7.).round() as i32 as u32) & 15;
    (face & 0x00fff8ff)
        | (u32::from(n[a] > 0.) << 8)
        | ((a as u32) << 9)
        | (component(1) << 24)
        | (component(2) << 28)
}

impl Model {
    /// Add a closer resolution before uploading the model. Specify the
    /// largest relevant discrepancy from the base surface in metres.
    /// Above one projected pixel the renderer switches to the finer
    /// surface. The joint palette, poses, materials, view atlas, shadows
    /// and instance count are shared. An error leaves the model intact.
    pub fn refine(
        &mut self,
        error_m: f32,
        build: impl FnOnce(&mut FineSurface) -> Result<()>,
    ) -> Result<()> {
        ensure!(
            self.sections.is_empty(),
            "refine before separating components"
        );
        ensure!(self.fine.is_none(), "model already has a fine surface");
        ensure!(
            error_m.is_finite() && error_m > 0.,
            "invalid fine surface resolution"
        );
        let mut fine = FineSurface {
            parts: self.part_count(),
            replaced: [false; MAX_PARTS],
            stamps: Vec::new(),
            vertices: Vec::new(),
            indices: Vec::new(),
        };
        build(&mut fine)?;
        ensure!(!fine.indices.is_empty(), "empty fine surface");
        // The atlas uses the original lengths. Expand the cull sphere
        // independently if a rotated patch reaches beyond it.
        let mut radius2 = self.radius * self.radius;
        let center = Vec3::Y * self.center_y;
        for v in &fine.vertices {
            let index = ((v.face >> 16) & 255) as usize;
            let point = Vec3::from(v.position);
            for j in self.joints[index..].iter().step_by(fine.parts) {
                let p = Quat::from_array(j.rotation) * point + Vec3::from_slice(&j.translation)
                    - center;
                let r2 = p.length_squared();
                ensure!(r2.is_finite(), "invalid fine surface coordinate");
                radius2 = radius2.max(r2);
            }
        }
        let base = self.vertices.len() as u32;
        let start = self.indices.len() as u32;
        for index in &mut fine.indices {
            *index += base;
        }
        for face in self.indices.chunks_exact(6) {
            let joint = ((self.vertices[face[0] as usize].face >> 16) & 255) as usize;
            if !fine.replaced[joint] {
                fine.indices.extend_from_slice(face);
            }
        }
        self.vertices.extend(fine.vertices);
        self.indices.extend(fine.indices);
        self.fine = Some(Level {
            start,
            error_m,
            radius: radius2.sqrt(),
        });
        Ok(())
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    use crate::crowd::{Frame, Instance, Pose, SAMPLES};
    use crate::types::Camera;
    use glam::{DVec3, Vec2};

    fn model() -> Result<Model> {
        let grid = Part {
            dims: [1; 3],
            cells: &[101],
            voxel_size_m: 0.5,
        };
        let joint = Pose {
            translation: Vec3::ZERO,
            rotation: Quat::IDENTITY,
        };
        Model::bake_parts(&[grid, grid], &[joint; 2 * SAMPLES])
    }
    #[test]
    fn a_shared_skin_keeps_its_seam_and_needs_no_extra_volume() -> Result<()> {
        let grid = Part {
            dims: [1; 3],
            cells: &[9],
            voxel_size_m: 0.5,
        };
        let pose = Pose {
            rotation: Quat::IDENTITY,
            translation: Vec3::ZERO,
        };
        let mut track = [pose; 3 * SAMPLES];
        for (k, frame) in track.chunks_exact_mut(3).enumerate() {
            frame[1].translation = Vec3::Y * 0.5;
            frame[2].translation.x = k as f32 * 0.04;
        }
        let mut m = Model::bake_rigged(&[grid, grid], &track, 1, &[0.; 2], 1)?;
        assert_eq!((m.part_count(), m.base_triangles()), (3, 24));
        let body = Part {
            dims: [1, 2, 1],
            cells: &[9, 9],
            ..grid
        };
        let start = m.vertices.len();
        m.refine(0.1, |surface| {
            assert!(surface
                .skin(&[0, 1], body, 0., [&[]; 3], |_| (3, Vec3::ZERO))
                .is_err());
            surface.skin(&[0, 1], body, 0., [&[], &[1], &[]], |key| {
                let p = Vec3::from(key.map(|v| v as f32)) * 0.5;
                (if key[1] == 1 { 2 } else { 0 }, p)
            })
        })?;
        assert_eq!(m.triangle_count(), 20);
        let mut seam = 0;
        for v in &m.vertices[start..] {
            let edge = v.position[1] == 0.5;
            assert_eq!((v.face >> 16) & 255, if edge { 2 } else { 0 });
            seam += usize::from(edge);
        }
        assert_eq!(seam, 16);
        assert!(m.cull_radius() > 2.5);
        assert!(m.into_components().is_err());
        Ok(())
    }
    #[test]
    fn failure_does_not_partially_replace_the_original() -> Result<()> {
        let mut m = model()?;
        let grid = Part {
            dims: [1; 3],
            cells: &[5],
            voxel_size_m: 0.25,
        };
        let start = m.bytes();
        for id in [0, 2] {
            assert!(m
                .refine(0.01, |surface| {
                    surface.stamp(1, grid, 1., [&[]; 3], |c| {
                        Vec3::from(c.map(|v| v as f32)) * 0.25
                    })?;
                    surface.stamp(id, grid, 0., [&[]; 3], |_| Vec3::ZERO)
                })
                .is_err());
            assert_eq!(m.bytes(), start);
            assert!(m.fine.is_none());
        }
        Ok(())
    }
    #[test]
    fn tilted_patch_and_shared_base_switch_at_one_pixel() -> Result<()> {
        let mut m = model()?;
        let grid = Part {
            dims: [2; 3],
            cells: &[19; 8],
            voxel_size_m: 0.25,
        };
        let start = m.vertices.len();
        let radius = m.radius;
        let atlas = m.atlas.clone();
        let rotation = Quat::from_rotation_z(0.44);
        m.refine(0.012, |surface| {
            surface.stamp(1, grid, 0., [&[], &[1], &[]], |c| {
                rotation * (Vec3::from(c.map(|v| v as f32)) * 0.25)
            })
        })?;
        assert_eq!(m.atlas, atlas);
        assert_eq!(m.radius, radius);
        assert_eq!(m.base_triangles(), 24);
        assert_eq!(m.triangle_count(), 12 + 2 * (6 + 4));
        for q in m.vertices[start..].chunks_exact(4) {
            let a = Vec3::from(q[0].position);
            let b = Vec3::from(q[1].position);
            let c = Vec3::from(q[3].position);
            let n = (b - a).cross(c - a).normalize();
            assert!(n.dot(surface::normal(q[0].face)) > 0.994);
        }
        let models = [m];
        let camera = Camera {
            pos: DVec3::ZERO,
            yaw: 0.,
            pitch: 0.,
            fov_y: std::f32::consts::FRAC_PI_2,
        };
        let mut f = Frame::default();
        for height in [1000, 2000, 1000] {
            let mut out = f.begin(&models, camera, [1920, height])?;
            for depth in [5., 7., 28.] {
                out.push(
                    0,
                    Instance {
                        at: DVec3::X * depth,
                        facing: Vec2::X,
                        phase: 0.,
                        uniform: [0; 2],
                        selected: false,
                    },
                );
            }
            if height == 1000 {
                assert_eq!(f.geometry_triangles(&models), 32 + 24);
                assert_eq!(f.counts().distant, 1);
            } else {
                assert_eq!(f.geometry_triangles(&models), 32 * 2 + 24);
            }
            assert_eq!(f.counts().total(), 3);
        }
        Ok(())
    }
}
