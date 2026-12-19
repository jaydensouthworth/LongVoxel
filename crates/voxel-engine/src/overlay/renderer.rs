use super::{Overlay, Quad};
use crate::{
    gpu::{Buffer, Gpu},
    shaders,
};
use anyhow::{ensure, Result};
use ash::vk;
use gpu_allocator::MemoryLocation;

struct Slot {
    vertices: Option<Buffer>,
    count: u32,
    pictures: super::sprite::Bank,
}

/// Batches ordered HUD primitives into a single instanced draw. Each frame in
/// flight owns its mapped instance data until the caller's frame fence returns.
pub struct OverlayRenderer {
    layout: vk::PipelineLayout,
    pipeline: vk::Pipeline,
    format: vk::Format,
    slots: Vec<Slot>,
}

impl OverlayRenderer {
    pub fn new(gpu: &Gpu, format: vk::Format, frames: usize) -> Result<Self> {
        ensure!(frames > 0, "overlay requires a frame slot");
        let push = [vk::PushConstantRange::default()
            .stage_flags(vk::ShaderStageFlags::VERTEX)
            .size(12)];
        let layout = unsafe {
            gpu.device.create_pipeline_layout(
                &vk::PipelineLayoutCreateInfo::default().push_constant_ranges(&push),
                None,
            )?
        };
        let pipeline = match pipeline(gpu, format, layout) {
            Ok(p) => p,
            Err(e) => {
                unsafe {
                    gpu.device.destroy_pipeline_layout(layout, None);
                }
                return Err(e);
            }
        };
        Ok(Self {
            layout,
            pipeline,
            format,
            slots: (0..frames)
                .map(|_| Slot {
                    vertices: None,
                    count: 0,
                    pictures: Default::default(),
                })
                .collect(),
        })
    }

    /// Call after the prior uses of the old format have finished.
    pub fn set_format(&mut self, gpu: &Gpu, format: vk::Format) -> Result<()> {
        if self.format != format {
            let next = pipeline(gpu, format, self.layout)?;
            unsafe {
                gpu.device
                    .destroy_pipeline(std::mem::replace(&mut self.pipeline, next), None)
            };
            self.format = format;
        }
        Ok(())
    }

    /// Upload after the slot's fence signals. An empty list needs no allocation.
    pub fn prepare(&mut self, gpu: &mut Gpu, index: usize, list: &Overlay) -> Result<()> {
        let slot = &mut self.slots[index];
        let count = u32::try_from(list.quads.len())?;
        let bytes = bytemuck::cast_slice(&list.quads);
        if !bytes.is_empty() {
            let size = bytes.len() as u64;
            if slot.vertices.as_ref().is_none_or(|buf| buf.size < size) {
                let buf = gpu.create_buffer(
                    "overlay instances",
                    size.next_power_of_two(),
                    vk::BufferUsageFlags::VERTEX_BUFFER,
                    MemoryLocation::CpuToGpu,
                )?;
                if let Some(old) = slot.vertices.replace(buf) {
                    gpu.destroy_buffer(old);
                }
            }
            slot.vertices
                .as_mut()
                .unwrap()
                .mapped_slice_mut()
                .expect("mapped overlay buffer")[..bytes.len()]
                .copy_from_slice(bytes);
        }
        slot.pictures.prepare(gpu, &list.pictures, slot.vertices.as_mut())?;
        slot.count = count;
        Ok(())
    }

    pub fn has_draws(&self, index: usize) -> bool {
        self.slots[index].count != 0
    }

    /// Record into a target already in COLOR_ATTACHMENT_OPTIMAL. The viewport
    /// offset handles letterboxing. The caller owns image transitions and fences.
    pub fn record(
        &self,
        device: &ash::Device,
        cb: vk::CommandBuffer,
        target: vk::ImageView,
        area: vk::Rect2D,
        index: usize,
    ) {
        let slot = &self.slots[index];
        let (w, h) = (area.extent.width, area.extent.height);
        if slot.count == 0 || w == 0 || h == 0 {
            return;
        }
        let attachment = [vk::RenderingAttachmentInfo::default()
            .image_view(target)
            .image_layout(vk::ImageLayout::COLOR_ATTACHMENT_OPTIMAL)
            .load_op(vk::AttachmentLoadOp::LOAD)
            .store_op(vk::AttachmentStoreOp::STORE)];
        let pass = vk::RenderingInfo::default()
            .render_area(area)
            .layer_count(1)
            .color_attachments(&attachment);
        let srgb = matches!(
            self.format,
            vk::Format::B8G8R8A8_SRGB
                | vk::Format::R8G8B8A8_SRGB
                | vk::Format::A8B8G8R8_SRGB_PACK32
        );
        let pc = [
            (2. / w as f32).to_bits(),
            (2. / h as f32).to_bits(),
            u32::from(srgb),
        ];
        let view = [vk::Viewport {
            x: area.offset.x as f32,
            y: area.offset.y as f32,
            width: w as f32,
            height: h as f32,
            min_depth: 0.,
            max_depth: 1.,
        }];
        unsafe {
            device.cmd_begin_rendering(cb, &pass);
            device.cmd_set_viewport(cb, 0, &view);
            device.cmd_set_scissor(cb, 0, &[area]);
            device.cmd_bind_pipeline(cb, vk::PipelineBindPoint::GRAPHICS, self.pipeline);
            device.cmd_bind_vertex_buffers(cb, 0, &[slot.vertices.as_ref().unwrap().raw], &[0]);
            device.cmd_push_constants(
                cb,
                self.layout,
                vk::ShaderStageFlags::VERTEX,
                0,
                bytemuck::cast_slice(&pc),
            );
            device.cmd_draw(cb, 4, slot.count, 0, 0);
            device.cmd_end_rendering(cb);
        }
    }

    pub fn destroy(self, gpu: &mut Gpu) {
        for slot in self.slots {
            slot.pictures.destroy(gpu);
            if let Some(buf) = slot.vertices {
                gpu.destroy_buffer(buf);
            }
        }
        unsafe {
            gpu.device.destroy_pipeline(self.pipeline, None);
            gpu.device.destroy_pipeline_layout(self.layout, None);
        }
    }
}

fn pipeline(gpu: &Gpu, format: vk::Format, layout: vk::PipelineLayout) -> Result<vk::Pipeline> {
    gpu.surface_pipeline(
        shaders::OVERLAY_VERT,
        shaders::OVERLAY_FRAG,
        |stages| unsafe {
            use std::mem::offset_of;
            let binding = [vk::VertexInputBindingDescription {
                binding: 0,
                stride: size_of::<Quad>() as u32,
                input_rate: vk::VertexInputRate::INSTANCE,
            }];
            let attribute = |location, format, offset| vk::VertexInputAttributeDescription {
                location,
                binding: 0,
                format,
                offset: offset as u32,
            };
            let attrs = [
                attribute(0, vk::Format::R32G32_SFLOAT, offset_of!(Quad, origin)),
                attribute(1, vk::Format::R32G32_SFLOAT, offset_of!(Quad, across)),
                attribute(2, vk::Format::R32G32_SFLOAT, offset_of!(Quad, down)),
                attribute(3, vk::Format::R8G8B8A8_UNORM, offset_of!(Quad, color)),
                attribute(4, vk::Format::R32G32B32A32_UINT, offset_of!(Quad, mask)),
                attribute(5, vk::Format::R32_UINT, offset_of!(Quad, kind)),
            ];
            let inputs = vk::PipelineVertexInputStateCreateInfo::default()
                .vertex_binding_descriptions(&binding)
                .vertex_attribute_descriptions(&attrs);
            let assembly = vk::PipelineInputAssemblyStateCreateInfo::default()
                .topology(vk::PrimitiveTopology::TRIANGLE_STRIP);
            let view = vk::PipelineViewportStateCreateInfo::default()
                .viewport_count(1)
                .scissor_count(1);
            let raster = vk::PipelineRasterizationStateCreateInfo::default()
                .polygon_mode(vk::PolygonMode::FILL)
                .line_width(1.);
            let msaa = vk::PipelineMultisampleStateCreateInfo::default()
                .rasterization_samples(vk::SampleCountFlags::TYPE_1);
            let colors = [vk::PipelineColorBlendAttachmentState::default()
                .blend_enable(true)
                .src_color_blend_factor(vk::BlendFactor::SRC_ALPHA)
                .dst_color_blend_factor(vk::BlendFactor::ONE_MINUS_SRC_ALPHA)
                .color_blend_op(vk::BlendOp::ADD)
                .color_write_mask(
                    vk::ColorComponentFlags::R
                        | vk::ColorComponentFlags::G
                        | vk::ColorComponentFlags::B,
                )];
            let blend = vk::PipelineColorBlendStateCreateInfo::default().attachments(&colors);
            let states = [vk::DynamicState::VIEWPORT, vk::DynamicState::SCISSOR];
            let dynamic = vk::PipelineDynamicStateCreateInfo::default().dynamic_states(&states);
            let formats = [format];
            let mut rendering =
                vk::PipelineRenderingCreateInfo::default().color_attachment_formats(&formats);
            let info = vk::GraphicsPipelineCreateInfo::default()
                .layout(layout)
                .stages(stages)
                .vertex_input_state(&inputs)
                .input_assembly_state(&assembly)
                .viewport_state(&view)
                .rasterization_state(&raster)
                .multisample_state(&msaa)
                .color_blend_state(&blend)
                .dynamic_state(&dynamic)
                .push_next(&mut rendering);
            gpu.device
                .create_graphics_pipelines(gpu.pipeline_cache(), &[info], None)
        },
    )
}

#[cfg(test)]
mod tests;
