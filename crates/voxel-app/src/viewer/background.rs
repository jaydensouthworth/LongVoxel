//! Display the resolved frame without writing another frame of history.
//! The same display pass handles a native or scaled viewport. At zero
//! sharpness the transfer path remains available for a plain blit.
use super::*;

type Target = (vk::ImageLayout, vk::PipelineStageFlags2, vk::AccessFlags2);
impl SwapCtx {
    pub(super) fn background(
        &self,
        d: &ash::Device,
        cb: vk::CommandBuffer,
        renderer: &TraceRenderer,
        parity: usize,
        idx: usize,
        shown_at: vk::Rect2D,
        sharpness: f32,
    ) -> Target {
        let swap_img = self.surface.images[idx];
        if let Some(pass) = self.detail.as_ref().filter(|_| sharpness > 0.) {
            let target = (
                vk::ImageLayout::COLOR_ATTACHMENT_OPTIMAL,
                vk::PipelineStageFlags2::COLOR_ATTACHMENT_OUTPUT,
                vk::AccessFlags2::COLOR_ATTACHMENT_WRITE,
            );
            let barriers = [vk::ImageMemoryBarrier2::default()
                .src_stage_mask(vk::PipelineStageFlags2::TOP_OF_PIPE)
                .dst_stage_mask(target.1)
                .dst_access_mask(target.2)
                .old_layout(vk::ImageLayout::UNDEFINED)
                .new_layout(target.0)
                .image(swap_img)
                .subresource_range(COLOR_SUBRANGE)];
            unsafe {
                d.cmd_pipeline_barrier2(
                    cb,
                    &vk::DependencyInfo::default().image_memory_barriers(&barriers),
                );
            }
            pass.record_scaled(
                d,
                cb,
                renderer.frame_set(parity),
                self.surface.views[idx],
                vk::Rect2D { offset: vk::Offset2D::default(), extent: self.surface.extent },
                shown_at,
                vk::Extent2D { width: renderer.width, height: renderer.height },
                sharpness,
            );
            return target;
        }

        unsafe {
            let out_img = renderer.output().raw;

            let screen_transfer = vk::PipelineStageFlags2::BLIT | vk::PipelineStageFlags2::CLEAR;
            let barriers = [vk::ImageMemoryBarrier2::default()
                .src_stage_mask(vk::PipelineStageFlags2::TOP_OF_PIPE)
                .dst_stage_mask(screen_transfer)
                .dst_access_mask(vk::AccessFlags2::TRANSFER_WRITE)
                .old_layout(vk::ImageLayout::UNDEFINED)
                .new_layout(vk::ImageLayout::TRANSFER_DST_OPTIMAL)
                .image(swap_img)
                .subresource_range(COLOR_SUBRANGE)];
            d.cmd_pipeline_barrier2(
                cb,
                &vk::DependencyInfo::default().image_memory_barriers(&barriers),
            );
            let whole = |w: u32, h: u32| {
                [
                    vk::Offset3D::default(),
                    vk::Offset3D {
                        x: w as i32,
                        y: h as i32,
                        z: 1,
                    },
                ]
            };
            if shown_at.extent != self.surface.extent {
                d.cmd_clear_color_image(
                    cb,
                    swap_img,
                    vk::ImageLayout::TRANSFER_DST_OPTIMAL,
                    &vk::ClearColorValue {
                        float32: [0.0, 0.0, 0.0, 1.0],
                    },
                    &[COLOR_SUBRANGE],
                );
                // The central blit overwrites part of the cleared image.
                let cleared = vk::ImageMemoryBarrier2::default()
                    .src_stage_mask(vk::PipelineStageFlags2::CLEAR)
                    .src_access_mask(vk::AccessFlags2::TRANSFER_WRITE)
                    .dst_stage_mask(vk::PipelineStageFlags2::BLIT)
                    .dst_access_mask(vk::AccessFlags2::TRANSFER_WRITE)
                    .old_layout(vk::ImageLayout::TRANSFER_DST_OPTIMAL)
                    .new_layout(vk::ImageLayout::TRANSFER_DST_OPTIMAL)
                    .image(swap_img)
                    .subresource_range(COLOR_SUBRANGE);
                d.cmd_pipeline_barrier2(
                    cb,
                    &vk::DependencyInfo::default()
                        .image_memory_barriers(std::slice::from_ref(&cleared)),
                );
            }
            d.cmd_blit_image(
                cb,
                out_img,
                vk::ImageLayout::GENERAL,
                swap_img,
                vk::ImageLayout::TRANSFER_DST_OPTIMAL,
                &[vk::ImageBlit {
                    src_subresource: vk::ImageSubresourceLayers {
                        aspect_mask: vk::ImageAspectFlags::COLOR,
                        mip_level: 0,
                        base_array_layer: 0,
                        layer_count: 1,
                    },
                    src_offsets: whole(renderer.width, renderer.height),
                    dst_subresource: vk::ImageSubresourceLayers {
                        aspect_mask: vk::ImageAspectFlags::COLOR,
                        mip_level: 0,
                        base_array_layer: 0,
                        layer_count: 1,
                    },
                    dst_offsets: [
                        vk::Offset3D {
                            x: shown_at.offset.x,
                            y: shown_at.offset.y,
                            z: 0,
                        },
                        vk::Offset3D {
                            x: shown_at.offset.x + shown_at.extent.width as i32,
                            y: shown_at.offset.y + shown_at.extent.height as i32,
                            z: 1,
                        },
                    ],
                }],
                vk::Filter::LINEAR,
            );
            // ... drawn onto the frame where it is shown (what the
            // renderer keeps is also its history).
            (
                vk::ImageLayout::TRANSFER_DST_OPTIMAL,
                vk::PipelineStageFlags2::BLIT,
                vk::AccessFlags2::TRANSFER_WRITE,
            )
        }
    }
}
