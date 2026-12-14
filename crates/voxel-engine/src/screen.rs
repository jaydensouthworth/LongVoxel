//! Fullscreen triangles over a display target. The first draw can write
//! an opaque frame. Later passes carry the transmittance in their alpha.
use crate::{gpu::Gpu, shaders};
use anyhow::Result;
use ash::vk;

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Mode {
    Replace,
    Over,
}

pub(crate) fn pipeline(
    gpu: &Gpu,
    layout: vk::PipelineLayout,
    format: vk::Format,
    vert: &[u8],
    frag: &[u8],
    mode: Mode,
) -> Result<vk::Pipeline> {
    let d = &gpu.device;
    gpu.surface_pipeline(vert, frag, |stages| unsafe {
        let vertex_input = vk::PipelineVertexInputStateCreateInfo::default();
        let assembly = vk::PipelineInputAssemblyStateCreateInfo::default()
            .topology(vk::PrimitiveTopology::TRIANGLE_STRIP);
        let viewport = vk::PipelineViewportStateCreateInfo::default()
            .viewport_count(1)
            .scissor_count(1);
        let raster = vk::PipelineRasterizationStateCreateInfo::default()
            .polygon_mode(vk::PolygonMode::FILL)
            .cull_mode(vk::CullModeFlags::NONE)
            .line_width(1.0);
        let multisample = vk::PipelineMultisampleStateCreateInfo::default()
            .rasterization_samples(vk::SampleCountFlags::TYPE_1);
        // (what the shader puts out is the light an overlay adds, and
        // how much of what is there already shows through it; the
        // image's fourth component is left as it is)
        let blend_att = [vk::PipelineColorBlendAttachmentState::default()
            .blend_enable(mode == Mode::Over)
            .src_color_blend_factor(vk::BlendFactor::ONE)
            .dst_color_blend_factor(vk::BlendFactor::SRC_ALPHA)
            .color_blend_op(vk::BlendOp::ADD)
            .src_alpha_blend_factor(vk::BlendFactor::ZERO)
            .dst_alpha_blend_factor(vk::BlendFactor::ONE)
            .alpha_blend_op(vk::BlendOp::ADD)
            .color_write_mask(if mode == Mode::Over {
                vk::ColorComponentFlags::R | vk::ColorComponentFlags::G | vk::ColorComponentFlags::B
            } else {
                vk::ColorComponentFlags::RGBA
            })];
        let blend = vk::PipelineColorBlendStateCreateInfo::default().attachments(&blend_att);
        let dynamic = [vk::DynamicState::VIEWPORT, vk::DynamicState::SCISSOR];
        let dynamic_state = vk::PipelineDynamicStateCreateInfo::default().dynamic_states(&dynamic);
        let formats = [format];
        let mut rendering =
            vk::PipelineRenderingCreateInfo::default().color_attachment_formats(&formats);
        d.create_graphics_pipelines(
            gpu.pipeline_cache(),
            &[vk::GraphicsPipelineCreateInfo::default()
                .stages(stages)
                .vertex_input_state(&vertex_input)
                .input_assembly_state(&assembly)
                .viewport_state(&viewport)
                .rasterization_state(&raster)
                .multisample_state(&multisample)
                .color_blend_state(&blend)
                .dynamic_state(&dynamic_state)
                .layout(layout)
                .push_next(&mut rendering)],
            None,
        )
    })
}

pub(crate) struct Pass {
    layout: vk::PipelineLayout,
    pipeline: vk::Pipeline,
    mode: Mode,
}

impl Pass {
    pub(crate) fn new<T: bytemuck::Pod>(
        gpu: &Gpu,
        layouts: &[vk::DescriptorSetLayout],
        format: vk::Format,
        fragment: &[u8],
        mode: Mode,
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
        match pipeline(gpu, layout, format, shaders::GRID_VERT, fragment, mode) {
            Ok(pipeline) => Ok(Self {
                layout,
                pipeline,
                mode,
            }),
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

    pub(crate) fn draw<T: bytemuck::Pod>(
        &self,
        d: &ash::Device,
        cb: vk::CommandBuffer,
        sets: &[vk::DescriptorSet],
        target: vk::ImageView,
        area: vk::Rect2D,
        push: &T,
    ) {
        self.draw_in(d, cb, sets, target, area, area, push);
    }

    fn draw_in<T: bytemuck::Pod>(
        &self,
        d: &ash::Device,
        cb: vk::CommandBuffer,
        sets: &[vk::DescriptorSet],
        target: vk::ImageView,
        area: vk::Rect2D,
        surface: vk::Rect2D,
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
                .load_op(if self.mode == Mode::Over {
                    vk::AttachmentLoadOp::LOAD
                } else if area != surface {
                    vk::AttachmentLoadOp::CLEAR
                } else {
                    vk::AttachmentLoadOp::DONT_CARE
                })
                .clear_value(vk::ClearValue {
                    color: vk::ClearColorValue { float32: [0., 0., 0., 1.] },
                })
                .store_op(vk::AttachmentStoreOp::STORE)];
            d.cmd_begin_rendering(
                cb,
                &vk::RenderingInfo::default()
                    .render_area(surface)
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

/// Reconstruct and sharpen the resolved world before the overlaid geometry.
/// The display transform never feeds back into temporal history.
pub struct Detail(Pass);

#[repr(C)]
#[derive(Clone, Copy, bytemuck::Zeroable, bytemuck::Pod)]
struct Settings {
    origin: [i32; 2],
    source: [u32; 2],
    destination: [u32; 2],
    amount: f32,
}

impl Detail {
    pub fn new(gpu: &Gpu, layout: vk::DescriptorSetLayout, format: vk::Format) -> Result<Self> {
        Ok(Self(Pass::new::<Settings>(
            gpu,
            &[layout],
            format,
            shaders::DETAIL_FRAG,
            Mode::Replace,
        )?))
    }

    /// `target` must already be in COLOR_ATTACHMENT_OPTIMAL. Supply the
    /// same frame set and size as the trace that immediately preceded this.
    pub fn record(
        &self,
        d: &ash::Device,
        cb: vk::CommandBuffer,
        set: vk::DescriptorSet,
        target: vk::ImageView,
        area: vk::Rect2D,
        amount: f32,
    ) {
        self.record_scaled(d, cb, set, target, area, area, area.extent, amount);
    }

    /// Draw the active portion of the trace image into the display viewport.
    /// Clear any bars between it and the full presentation surface. The
    /// active trace can be smaller than its allocation after a dock resize.
    pub fn record_scaled(
        &self,
        d: &ash::Device,
        cb: vk::CommandBuffer,
        set: vk::DescriptorSet,
        target: vk::ImageView,
        surface: vk::Rect2D,
        area: vk::Rect2D,
        source: vk::Extent2D,
        amount: f32,
    ) {
        self.0.draw_in(
            d,
            cb,
            &[set],
            target,
            area,
            surface,
            &Settings {
                origin: [area.offset.x, area.offset.y],
                source: [source.width, source.height],
                destination: [area.extent.width, area.extent.height],
                amount: amount.clamp(0., 1.),
            },
        );
    }

    pub fn destroy(self, gpu: &Gpu) {
        self.0.destroy(gpu);
    }
}
