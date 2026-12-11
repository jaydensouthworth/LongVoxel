//! A depth-only pass with a local orthographic sun projection.
use super::super::{BodyRenderer, Program};
use crate::gpu::{Gpu, Image};
use anyhow::Result;
use ash::vk;

const SIDE: u32 = 1024;
pub(super) struct SunMap {
    pub image: Image,
    pub sampler: vk::Sampler,
    pub depth: vk::Pipeline,
}

impl SunMap {
    pub fn new(gpu: &mut Gpu, bodies: &BodyRenderer) -> Result<Self> {
        let image = gpu.create_depth_image("mesh-sun", SIDE, SIDE)?;
        let d = &gpu.device;
        let info = vk::SamplerCreateInfo::default()
            .mag_filter(vk::Filter::NEAREST)
            .min_filter(vk::Filter::NEAREST)
            .address_mode_u(vk::SamplerAddressMode::CLAMP_TO_BORDER)
            .address_mode_v(vk::SamplerAddressMode::CLAMP_TO_BORDER)
            .border_color(vk::BorderColor::FLOAT_OPAQUE_WHITE);
        let sampler = match unsafe { d.create_sampler(&info, None) } {
            Ok(s) => s,
            Err(e) => {
                gpu.destroy_image(image);
                return Err(e.into());
            }
        };
        let depth = match BodyRenderer::surface(
            gpu,
            bodies.layout,
            bodies.format,
            image.format,
            Program::MeshSun,
            None,
        ) {
            Ok(p) => p,
            Err(e) => {
                unsafe {
                    d.destroy_sampler(sampler, None);
                }
                gpu.destroy_image(image);
                return Err(e);
            }
        };
        Ok(Self {
            image,
            sampler,
            depth,
        })
    }

    fn barrier(&self, d: &ash::Device, cb: vk::CommandBuffer, start: bool) {
        use vk::{AccessFlags2 as A, ImageLayout as L, PipelineStageFlags2 as S};
        let range = vk::ImageSubresourceRange::default()
            .aspect_mask(vk::ImageAspectFlags::DEPTH)
            .level_count(1)
            .layer_count(1);
        let depth = S::EARLY_FRAGMENT_TESTS | S::LATE_FRAGMENT_TESTS;
        let (src, read, before, dst, write, after) = if start {
            // Discard the old map only after both the last depth pass
            // and all fragments sampling it have finished.
            (
                S::FRAGMENT_SHADER | depth,
                A::SHADER_READ | A::DEPTH_STENCIL_ATTACHMENT_WRITE,
                L::UNDEFINED,
                depth,
                A::DEPTH_STENCIL_ATTACHMENT_WRITE | A::DEPTH_STENCIL_ATTACHMENT_READ,
                L::DEPTH_ATTACHMENT_OPTIMAL,
            )
        } else {
            (
                depth,
                A::DEPTH_STENCIL_ATTACHMENT_WRITE,
                L::DEPTH_ATTACHMENT_OPTIMAL,
                S::FRAGMENT_SHADER,
                A::SHADER_READ,
                L::SHADER_READ_ONLY_OPTIMAL,
            )
        };
        let barrier = [vk::ImageMemoryBarrier2::default()
            .src_stage_mask(src)
            .src_access_mask(read)
            .old_layout(before)
            .dst_stage_mask(dst)
            .dst_access_mask(write)
            .new_layout(after)
            .image(self.image.raw)
            .subresource_range(range)];
        unsafe {
            d.cmd_pipeline_barrier2(
                cb,
                &vk::DependencyInfo::default().image_memory_barriers(&barrier),
            );
        }
    }

    pub fn begin(&self, d: &ash::Device, cb: vk::CommandBuffer) {
        self.barrier(d, cb, true);
        let area = vk::Rect2D::default().extent(vk::Extent2D {
            width: SIDE,
            height: SIDE,
        });
        let target = vk::RenderingAttachmentInfo::default()
            .image_view(self.image.view)
            .image_layout(vk::ImageLayout::DEPTH_ATTACHMENT_OPTIMAL)
            .load_op(vk::AttachmentLoadOp::CLEAR)
            .store_op(vk::AttachmentStoreOp::STORE)
            .clear_value(vk::ClearValue {
                depth_stencil: vk::ClearDepthStencilValue {
                    depth: 1.,
                    stencil: 0,
                },
            });
        let viewport = vk::Viewport::default()
            .width(SIDE as f32)
            .height(SIDE as f32)
            .max_depth(1.);
        unsafe {
            d.cmd_begin_rendering(
                cb,
                &vk::RenderingInfo::default()
                    .render_area(area)
                    .layer_count(1)
                    .depth_attachment(&target),
            );
            d.cmd_set_viewport(cb, 0, &[viewport]);
            d.cmd_set_scissor(cb, 0, &[area]);
        }
    }

    pub fn finish(&self, d: &ash::Device, cb: vk::CommandBuffer) {
        unsafe {
            d.cmd_end_rendering(cb);
        }
        self.barrier(d, cb, false);
    }

    pub fn destroy(self, gpu: &mut Gpu) {
        unsafe {
            gpu.device.destroy_pipeline(self.depth, None);
            gpu.device.destroy_sampler(self.sampler, None);
        }
        gpu.destroy_image(self.image);
    }
}
