//! Display-space construction guides. Lazy in the editor and completely
//! absent in games. Projection, snapping and picking share the same plane.
use crate::{gas::GasRenderer, gpu::Gpu, ray::VoxelHit, shaders, VOXEL_SIZE_M};
use anyhow::Result;
use ash::vk;
use glam::DVec3;

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
#[repr(u32)]
pub enum Axis {
    X,
    #[default]
    Y,
    Z,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Plane {
    pub axis: Axis,
    /// Coordinate of the face, in signed voxel units.
    pub level: i64,
}

#[derive(Clone, Copy)]
pub struct Projection {
    axis: Axis,
    phase: [f32; 2],
    to_zero: [f32; 2],
    distance: f32,
    reach: f32,
}

const UNIT: f64 = VOXEL_SIZE_M as f64;

impl Plane {
    pub fn metres(self) -> f64 {
        self.level as f64 * UNIT
    }

    /// The phase of all visible lines repeats in 64 m. Subtract and
    /// reduce in doubles before narrowing, including for negative worlds.
    pub fn project(self, eye: DVec3, reach: f64) -> Option<Projection> {
        let k = self.axis as usize;
        let distance = self.metres() - eye[k];
        if !eye.is_finite() || !reach.is_finite() || distance.abs() > reach || distance == 0. {
            return None;
        }
        let coord = [eye[(k + 1) % 3], eye[(k + 2) % 3]];
        Some(Projection {
            axis: self.axis,
            phase: coord.map(|x| x.rem_euclid(64.) as f32),
            to_zero: coord.map(|x| (-x).clamp(-reach * 4., reach * 4.) as f32),
            distance: distance as f32,
            reach: reach as f32,
        })
    }

    /// A face only. The adjacent cell on the viewer's side receives an
    /// addition. Carving and eyedroppers must use an actual surface.
    pub fn hit(self, eye: DVec3, dir: DVec3, reach: f64) -> Option<VoxelHit<()>> {
        let axis = self.axis as usize;
        if !eye.is_finite() || !dir.is_finite() || dir[axis].abs() <= 1e-7 {
            return None;
        }
        let t = (self.metres() - eye[axis]) / dir[axis];
        if !(t > 0. && t <= reach) {
            return None;
        }
        let mut p = (eye + dir * t) / UNIT;
        let mut normal = [0i8; 3];
        normal[axis] = if dir[axis] < 0. { 1 } else { -1 };
        // Exact lattice boundaries use the cell being entered, as in ray::cast.
        for i in 0..3 {
            if p[i] == p[i].floor() && dir[i] < 0. {
                p[i] -= 1.;
            }
        }
        let mut cell = p.floor().as_i64vec3().to_array();
        cell[axis] = self.level.checked_sub(i64::from(normal[axis] > 0))?;
        Some(VoxelHit {
            voxel: cell,
            distance_m: t,
            exit_m: t,
            entry_normal: normal,
            value: (),
        })
    }
}

#[derive(Clone, Copy, bytemuck::Pod, bytemuck::Zeroable)]
#[repr(C)]
struct Push {
    display: [f32; 4],
    phase: [f32; 2],
    distance: f32,
    reach: f32,
    to_zero: [f32; 2],
    axis: u32,
    bodies: u32,
}

pub struct GridRenderer {
    layout: vk::PipelineLayout,
    pipeline: vk::Pipeline,
}

impl GridRenderer {
    pub fn new(
        gpu: &Gpu,
        frame_layout: vk::DescriptorSetLayout,
        gas_layout: vk::DescriptorSetLayout,
        format: vk::Format,
    ) -> Result<Self> {
        Self::with_shader::<Push>(gpu, &[frame_layout, gas_layout], format, shaders::GRID_FRAG)
    }

    /// Common depth-aware, premultiplied full-screen guide pipeline.
    pub(crate) fn with_shader<T: bytemuck::Pod>(
        gpu: &Gpu,
        layouts: &[vk::DescriptorSetLayout],
        format: vk::Format,
        fragment: &[u8],
    ) -> Result<Self> {
        let push = [vk::PushConstantRange::default()
            .stage_flags(vk::ShaderStageFlags::FRAGMENT)
            .size(std::mem::size_of::<T>() as u32)];
        let layout = unsafe {
            gpu.device.create_pipeline_layout(
                &vk::PipelineLayoutCreateInfo::default()
                    .set_layouts(layouts)
                    .push_constant_ranges(&push),
                None,
            )?
        };
        match GasRenderer::composite_pipeline(gpu, layout, format, shaders::GRID_VERT, fragment) {
            Ok(pipeline) => Ok(Self { layout, pipeline }),
            Err(err) => {
                unsafe {
                    gpu.device.destroy_pipeline_layout(layout, None);
                }
                Err(err)
            }
        }
    }

    pub fn destroy(self, gpu: &Gpu) {
        unsafe {
            gpu.device.destroy_pipeline(self.pipeline, None);
            gpu.device.destroy_pipeline_layout(self.layout, None);
        }
    }

    #[allow(clippy::too_many_arguments)]
    pub(crate) fn record(
        &self,
        d: &ash::Device,
        cb: vk::CommandBuffer,
        sets: [vk::DescriptorSet; 2],
        target: vk::ImageView,
        area: vk::Rect2D,
        bodies: bool,
        projection: Projection,
    ) {
        let width = area.extent.width as f32;
        let height = area.extent.height as f32;
        let x = area.offset.x as f32;
        let y = area.offset.y as f32;
        let push = Push {
            display: [width, height, x, y],
            phase: projection.phase,
            distance: projection.distance,
            reach: projection.reach,
            to_zero: projection.to_zero,
            axis: projection.axis as u32,
            bodies: bodies as u32,
        };
        self.draw(d, cb, &sets, target, area, &push);
    }

    pub(crate) fn draw<T: bytemuck::Pod>(
        &self,
        d: &ash::Device,
        cb: vk::CommandBuffer,
        sets: &[vk::DescriptorSet],
        target: vk::ImageView,
        area: vk::Rect2D,
        push: &T,
    ) {
        let width = area.extent.width as f32;
        let height = area.extent.height as f32;
        let x = area.offset.x as f32;
        let y = area.offset.y as f32;
        unsafe {
            let color = vk::PipelineStageFlags2::COLOR_ATTACHMENT_OUTPUT;
            let mem = [vk::MemoryBarrier2::default()
                .src_stage_mask(vk::PipelineStageFlags2::COMPUTE_SHADER | color)
                .src_access_mask(
                    vk::AccessFlags2::SHADER_WRITE | vk::AccessFlags2::COLOR_ATTACHMENT_WRITE,
                )
                .dst_stage_mask(vk::PipelineStageFlags2::FRAGMENT_SHADER | color)
                .dst_access_mask(
                    vk::AccessFlags2::SHADER_READ
                        | vk::AccessFlags2::COLOR_ATTACHMENT_READ
                        | vk::AccessFlags2::COLOR_ATTACHMENT_WRITE,
                )];
            d.cmd_pipeline_barrier2(cb, &vk::DependencyInfo::default().memory_barriers(&mem));
            let attachments = [vk::RenderingAttachmentInfo::default()
                .image_view(target)
                .image_layout(vk::ImageLayout::COLOR_ATTACHMENT_OPTIMAL)
                .load_op(vk::AttachmentLoadOp::LOAD)
                .store_op(vk::AttachmentStoreOp::STORE)];
            d.cmd_begin_rendering(
                cb,
                &vk::RenderingInfo::default()
                    .render_area(area)
                    .layer_count(1)
                    .color_attachments(&attachments),
            );
            d.cmd_set_viewport(
                cb,
                0,
                &[vk::Viewport {
                    x,
                    y,
                    width,
                    height,
                    min_depth: 0.,
                    max_depth: 1.,
                }],
            );
            d.cmd_set_scissor(cb, 0, &[area]);
            d.cmd_bind_pipeline(cb, vk::PipelineBindPoint::GRAPHICS, self.pipeline);
            d.cmd_bind_descriptor_sets(
                cb,
                vk::PipelineBindPoint::GRAPHICS,
                self.layout,
                0,
                sets,
                &[],
            );
            d.cmd_push_constants(
                cb,
                self.layout,
                vk::ShaderStageFlags::FRAGMENT,
                0,
                bytemuck::bytes_of(push),
            );
            d.cmd_draw(cb, 3, 1, 0, 0);
            d.cmd_end_rendering(cb);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn signed_faces_and_repeating_lines_keep_voxel_precision() {
        for axis in [Axis::X, Axis::Y, Axis::Z] {
            let n = axis as usize;
            for m in [-2_000_000, 0, 2_000_000] {
                let plane = Plane {
                    axis,
                    level: m * 16 + 1,
                };
                for side in [-1, 1] {
                    let mut eye = DVec3::splat(m as f64 + UNIT * 0.5);
                    eye[n] = plane.metres() + side as f64 * 3.;
                    let mut dir = DVec3::ZERO;
                    dir[n] = -side as f64;
                    let h = plane.hit(eye, dir, 3.).unwrap();
                    assert_eq!(h.entry_normal[n], side);
                    assert_eq!(h.voxel[n], plane.level - i64::from(side > 0));
                    assert_eq!(h.voxel[(n + 1) % 3], m * 16);
                    assert_eq!(h.distance_m, 3.);
                    let p = plane.project(eye, 3.).unwrap();
                    assert_eq!(p.phase, [0.03125; 2]);
                    assert_eq!(p.distance, -side as f32 * 3.);
                    assert!(plane.project(eye, 2.).is_none());
                    assert!(plane.hit(eye, -dir, 10.).is_none());
                    assert!(plane.hit(eye, dir, 2.).is_none());
                    assert!(plane.hit(eye, DVec3::ZERO, 10.).is_none());
                }
            }
        }
    }
}
