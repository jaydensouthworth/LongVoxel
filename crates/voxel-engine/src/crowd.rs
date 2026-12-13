//! Instanced voxel characters. The asset owns one surface mesh, a sampled
//! joint palette and a set of directional depth images derived from the
//! same mesh. Moving a character only changes one instance record.
mod atlas;
mod surface;
use crate::types::Camera;
use anyhow::{ensure, Result};
use bytemuck::{Pod, Zeroable};
use glam::{DVec3, Quat, Vec2, Vec3, Vec3A};

/// One sample of a part's rigid transform, from its model's low corner
/// (metres) into the character's coordinate system. +Y is up, +X forward.
#[derive(Debug, Clone, Copy)]
pub struct Pose {
    pub rotation: Quat,
    pub translation: Vec3,
}

/// Per-part transforms in sample-major order. The last sample precedes
/// the end of the cycle by one sample interval.
pub const SAMPLES: usize = 64;
pub const MAX_PARTS: usize = 256;

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct Joint {
    rotation: [f32; 4],
    translation: [f32; 4],
}

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
pub(crate) struct Vertex {
    position: [f32; 3],
    // material (8), axis * 2 + positive (3), corner occlusion (5), part
    face: u32,
}

/// A rigid, dense piece of a crowd model. Cells are x-fastest material
/// indices, with zero for air. Its pose places the low corner in metres.
/// A model can mix resolutions without changing the skeleton, instance
/// layout, world grid, or the scale of its distant views.
#[derive(Clone, Copy, Debug)]
pub struct Part<'a> {
    pub dims: [u32; 3],
    pub cells: &'a [u8],
    pub voxel_size_m: f32,
}

pub struct Model {
    vertices: Vec<Vertex>,
    indices: Vec<u32>,
    joints: Vec<Joint>,
    atlas: Vec<u32>,
    phases: usize,
    center_y: f32,
    radius: f32,
    width: f32,
    height: f32,
}

impl Model {
    /// Surface extraction and view generation happen once, at asset load.
    /// A piece is a dense x-fastest array of material IDs. Zero is air.
    pub fn bake(parts: &[([u32; 3], &[u8])], poses: &[Pose]) -> Result<Self> {
        Self::build(
            parts.iter().map(|&(dims, cells)| Part {
                dims,
                cells,
                voxel_size_m: crate::VOXEL_SIZE_M as f32,
            }),
            poses,
            atlas::PHASES,
        )
    }

    /// Like [Self::bake], with independent voxel sizes for each piece.
    /// Provide one [Pose] per part for each sample in sample-major order.
    pub fn bake_parts(parts: &[Part<'_>], poses: &[Pose]) -> Result<Self> {
        Self::bake_parts_with_phases(parts, poses, atlas::PHASES)
    }

    /// Select the number of poses used for distant images and projected
    /// shadows (1, 2, 4, 8, or 16). All [SAMPLES] joint poses still drive
    /// close geometry. A phase costs about 578 KiB per model. Rigid models
    /// always share a single phase, including when using [Self::bake].
    pub fn bake_parts_with_phases(
        parts: &[Part<'_>],
        poses: &[Pose],
        phases: usize,
    ) -> Result<Self> {
        Self::build(parts.iter().copied(), poses, phases)
    }

    fn build<'a>(
        parts: impl ExactSizeIterator<Item = Part<'a>>,
        poses: &[Pose],
        phases: usize,
    ) -> Result<Self> {
        ensure!(
            phases.is_power_of_two() && phases <= atlas::PHASES,
            "invalid number of directional phases"
        );
        let count = parts.len();
        ensure!((1..=MAX_PARTS).contains(&count), "invalid crowd part count");
        ensure!(
            poses.len() == count * SAMPLES,
            "incorrect crowd pose palette length"
        );
        let mut vertices = Vec::new();
        let mut indices = Vec::new();
        let mut lo = Vec3::splat(f32::INFINITY);
        let mut hi = -lo;
        let mut joints = Vec::with_capacity(poses.len());
        for p in poses {
            ensure!(
                p.translation.is_finite() && p.rotation.is_normalized(),
                "invalid crowd transform"
            );
            joints.push(Joint {
                rotation: p.rotation.to_array(),
                translation: p.translation.extend(0.).to_array(),
            });
        }
        let mut radius_xz_sq: f32 = 0.;
        for (part, piece) in parts.enumerate() {
            let start = vertices.len();
            surface::extract(part as u32, piece, &mut vertices, &mut indices)?;
            ensure!(vertices.len() > start, "empty part {part} in crowd model");
            for p in poses[part..].iter().step_by(count) {
                for v in &vertices[start..] {
                    let point = p.rotation * Vec3::from(v.position) + p.translation;
                    lo = lo.min(point);
                    hi = hi.max(point);
                    radius_xz_sq = radius_xz_sq.max(point.x * point.x + point.z * point.z);
                }
            }
        }
        let center_y = 0.5 * (hi.y + lo.y);
        let height = hi.y - lo.y;
        let radius = (radius_xz_sq + 0.25 * height * height).sqrt();
        ensure!(
            radius > 0. && radius.is_finite() && center_y.is_finite(),
            "invalid crowd extent"
        );
        let rigid = poses
            .iter()
            .skip(count)
            .zip(poses)
            .all(|(a, b)| a.rotation == b.rotation && a.translation == b.translation);
        let mut model = Model {
            phases: if rigid { 1 } else { phases },
            vertices,
            indices,
            joints,
            center_y,
            radius,
            height,
            width: 2. * radius_xz_sq.sqrt(),
            atlas: Vec::new(),
        };
        model.atlas = atlas::bake(&model)?;
        Ok(model)
    }

    /// Install a material variant before calling set_crowd. Each variant
    /// occupies 256 bytes once on the model, shared by both detail levels.
    /// Index 0 is the authored appearance. Remaps are simultaneous and
    /// apply before the instance's optional uniform colour.
    pub fn add_palette(&mut self, changes: &[[u8; 2]]) -> Result<u16> {
        let index = self.palettes() + 1;
        ensure!(index < 1 << 15, "too many crowd palettes");
        let mut table = std::array::from_fn::<_, 256, _>(|i| i as u8);
        for &[from, to] in changes {
            ensure!(from != 0 && to != 0, "crowd palette changes occupancy");
            table[from as usize] = to;
        }
        self.atlas.extend(
            table
                .chunks_exact(4)
                .map(|q| u32::from_le_bytes(q.try_into().unwrap())),
        );
        Ok(index)
    }

    fn palettes(&self) -> u16 {
        ((self.atlas.len() - atlas::words(self.phases)) / 64) as u16
    }

    pub(crate) fn buffers(&self) -> [&[u8]; 4] {
        [
            bytemuck::cast_slice(&self.joints),
            bytemuck::cast_slice(&self.atlas),
            bytemuck::cast_slice(&self.vertices),
            bytemuck::cast_slice(&self.indices),
        ]
    }

    pub(crate) fn radius(&self) -> f32 {
        self.radius
    }

    /// Actual number of animation steps in the directional image atlas.
    pub fn view_phases(&self) -> usize {
        self.phases
    }

    pub fn part_count(&self) -> usize {
        self.joints.len() / SAMPLES
    }
    pub fn triangle_count(&self) -> usize {
        self.indices.len() / 3
    }
    pub fn bytes(&self) -> usize {
        use std::mem::size_of_val;
        size_of_val(self.vertices.as_slice())
            + size_of_val(self.indices.as_slice())
            + size_of_val(self.joints.as_slice())
            + size_of_val(self.atlas.as_slice())
    }

    /// Conservative axis-aligned bounds about the vertical axis, in metres.
    pub fn half_size(&self) -> Vec3 {
        Vec3::new(self.width, self.height, self.width) * 0.5
    }

    pub fn center_y(&self) -> f32 {
        self.center_y
    }
}

/// World-relative data is narrowed to f32 after subtracting the eye.
/// Facing is (cos yaw, sin yaw), turning +X toward +Z.
#[derive(Debug, Clone, Copy)]
pub struct Instance {
    pub at: DVec3,
    pub facing: Vec2,
    /// Cycles, in [0, 1).
    pub phase: f32,
    /// Replace one uniform material by another, [source, destination].
    /// [0, 0] keeps the authored palette.
    pub uniform: [u8; 2],
    pub selected: bool,
}

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
pub(crate) struct DrawUnit {
    position: [f32; 3],
    phase: f32,
    facing: [f32; 2],
    style: u32,
    gradient: u32,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Counts {
    pub geometry: usize,
    pub distant: usize,
    pub culled: usize,
}

impl Counts {
    pub fn submitted(&self) -> usize {
        self.geometry + self.distant
    }
    pub fn total(&self) -> usize {
        self.submitted() + self.culled
    }
}

#[derive(Default)]
struct Batch {
    geometry: Vec<DrawUnit>,
    distant: Vec<DrawUnit>,
}

/// Reuse across frames. Only instances intersecting the camera frustum
/// enter the upload lists. No count-based LOD or arbitrary draw limit.
#[derive(Default)]
pub struct Frame {
    batches: Vec<Batch>,
    culled: usize,
    // Bytes 44..64 of CrowdPass. Height, eye-relative actor anchor and radius.
    pub(crate) sight: [f32; 5],
}

impl Frame {
    pub(crate) fn buffers(&self) -> impl ExactSizeIterator<Item = [&[u8]; 2]> {
        self.batches.iter().map(|batch| {
            [
                bytemuck::cast_slice(&batch.geometry),
                bytemuck::cast_slice(&batch.distant),
            ]
        })
    }

    pub fn counts(&self) -> Counts {
        Counts {
            geometry: self.batches.iter().map(|b| b.geometry.len()).sum(),
            distant: self.batches.iter().map(|b| b.distant.len()).sum(),
            culled: self.culled,
        }
    }

    pub fn clear(&mut self) {
        for b in &mut self.batches {
            b.geometry.clear();
            b.distant.clear();
        }
        self.culled = 0;
        self.sight = [0.; 5];
    }

    pub fn begin<'a>(
        &'a mut self,
        models: &'a [Model],
        camera: Camera,
        viewport: [u32; 2],
    ) -> Result<Collector<'a>> {
        let [w, h] = viewport;
        ensure!(
            w > 0
                && h > 0
                && camera.pos.is_finite()
                && camera.yaw.is_finite()
                && camera.pitch.is_finite()
                && camera.fov_y > 0.
                && camera.fov_y < std::f32::consts::PI,
            "invalid crowd viewport"
        );
        self.clear();
        self.batches.resize_with(models.len(), Batch::default);
        let basis = camera.basis();
        let y = (camera.fov_y * 0.5).tan();
        let x = y * w as f32 / h as f32;
        Ok(Collector {
            frame: self,
            models,
            eye: camera.pos,
            right: basis.x_axis.into(),
            up: basis.y_axis.into(),
            forward: basis.z_axis.into(),
            tan: Vec2::new(x, y),
            margin: Vec2::new(1f32.hypot(x), 1f32.hypot(y)),
            detail: h as f32 / (2. * y * 32.),
        })
    }
}

/// Built once per view. Call push for each simulation instance.
pub struct Collector<'a> {
    frame: &'a mut Frame,
    models: &'a [Model],
    eye: DVec3,
    right: Vec3A,
    up: Vec3A,
    forward: Vec3A,
    tan: Vec2,
    margin: Vec2,
    detail: f32,
}

impl Collector<'_> {
    /// Dither intervening close actors along the line of sight to keep one
    /// subject in view. All pieces submitted at its exact world anchor
    /// remain opaque. Aim `height_m` above that anchor, with the given
    /// radius in the horizontal plane. Leaves shadows and distant images intact.
    /// This optional setting lasts for one frame. Zero radius disables it.
    pub fn keep_in_view(&mut self, anchor: DVec3, height_m: f32, radius_m: f32) {
        let p = (anchor - self.eye).as_vec3();
        self.frame.sight =
            if p.is_finite() && height_m.is_finite() && radius_m.is_finite() && radius_m > 0. {
                [height_m, p.x, p.y, p.z, radius_m]
            } else {
                [0.; 5]
            };
    }

    #[inline]
    pub fn push(&mut self, model: usize, unit: Instance) {
        self.push_on_slope(model, unit, Vec2::ZERO)
    }

    /// Project the silhouette onto the local ground tangent. The contact
    /// check in the shader still uses the actual world depth.
    #[inline]
    pub fn push_on_slope(&mut self, model: usize, unit: Instance, gradient: Vec2) {
        self.push_with_palette(model, unit, gradient, 0)
    }

    /// Like push_on_slope with a material variant from Model::add_palette.
    /// A palette must belong to the selected model.
    #[inline]
    pub fn push_with_palette(
        &mut self,
        model: usize,
        unit: Instance,
        gradient: Vec2,
        palette: u16,
    ) {
        let m = &self.models[model];
        assert!(
            palette == 0 || palette <= m.palettes(),
            "unknown crowd palette"
        );
        let delta = (unit.at - self.eye).as_vec3a();
        let center = delta + Vec3A::Y * m.center_y;
        let z = self.forward.dot(center);
        let screen = Vec2::new(self.right.dot(center), self.up.dot(center)).abs();
        let limit = self.tan * z + self.margin * m.radius;
        if z < -m.radius || screen.cmpgt(limit).any() {
            self.frame.culled += 1;
            return;
        }
        let batch = &mut self.frame.batches[model];
        let instances = if z < m.height.max(m.width) * self.detail + m.radius {
            &mut batch.geometry
        } else {
            &mut batch.distant
        };
        let [src, dst] = unit.uniform;
        instances.push(DrawUnit {
            position: delta.into(),
            phase: unit.phase,
            facing: unit.facing.to_array(),
            style: u32::from(src)
                | u32::from(dst) << 8
                | (u32::from(unit.selected) << 16)
                | (u32::from(palette) << 17),
            gradient: pack_gradient(gradient),
        });
    }
}

#[inline]
fn pack_gradient(v: Vec2) -> u32 {
    let packed = (v.clamp(Vec2::splat(-1.), Vec2::ONE) * 32767.).as_ivec2();
    (packed.x as u32 & 0xffff) | ((packed.y as u32) << 16)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sight_is_camera_relative_and_only_applies_to_one_frame() -> Result<()> {
        let mut frame = Frame::default();
        let camera = Camera {
            pos: DVec3::new(2e6, 40., -3e6),
            yaw: 0.,
            pitch: 0.,
            fov_y: 1.,
        };
        let at = camera.pos + DVec3::new(0.0625, -0.125, 3.3125);
        frame
            .begin(&[], camera, [1600, 900])?
            .keep_in_view(at, 1.2, 0.75);
        assert_eq!(frame.sight, [1.2, 0.0625, -0.125, 3.3125, 0.75]);
        frame.begin(&[], camera, [1600, 900])?;
        assert_eq!(frame.sight, [0.; 5]);
        frame
            .begin(&[], camera, [1600, 900])?
            .keep_in_view(at, f32::NAN, 0.75);
        assert_eq!(frame.sight, [0.; 5]);
        Ok(())
    }

    #[test]
    fn mixed_grids_share_metric_joints_and_distant_views() -> Result<()> {
        let cell = crate::VOXEL_SIZE_M as f32;
        let poses = [
            Pose {
                rotation: Quat::IDENTITY,
                translation: Vec3::ZERO,
            },
            Pose {
                rotation: Quat::IDENTITY,
                translation: Vec3::Y * cell,
            },
        ]
        .repeat(SAMPLES);
        let coarse = Part {
            dims: [1; 3],
            cells: &[3],
            voxel_size_m: cell,
        };
        let fine = Part {
            dims: [4; 3],
            cells: &[5; 64],
            voxel_size_m: cell * 0.25,
        };
        let mixed = Model::bake_parts(&[coarse, fine], &poses)?;
        let solid = Model::bake(&[([1; 3], &[3]), ([1; 3], &[5])], &poses)?;
        assert_eq!(mixed.half_size(), solid.half_size());
        assert_eq!(mixed.center_y(), cell);
        assert_eq!(mixed.part_count(), 2);
        // A uniformly painted cube merges to six faces at either pitch.
        assert_eq!(mixed.triangle_count(), 24);
        for (a, b) in mixed.buffers().into_iter().zip(solid.buffers()) {
            assert!(a == b, "different GPU data for physically identical parts");
        }
        for size in [0., -cell, f32::NAN, f32::INFINITY] {
            assert!(Model::bake_parts(
                &[
                    coarse,
                    Part {
                        voxel_size_m: size,
                        ..fine
                    }
                ],
                &poses
            )
            .is_err());
        }
        Ok(())
    }
}
