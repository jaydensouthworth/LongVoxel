//! Draws the particles of [`Effects`] over a finished frame: a rasteriser
//! on top of the traced image, using the depth the rays found.
//!
//! One instanced draw per zone within reach of the camera; no buffers,
//! nothing kept from frame to frame (see `shaders/particle.vert`). Drawn
//! after the temporal resolve and into the image that is shown, not the
//! one that is accumulated: the resolve takes the world to stand still.

use crate::effects::Effects;
use crate::gpu::Gpu;
use crate::types::Camera;
use anyhow::Result;
use ash::vk;
use bytemuck::{Pod, Zeroable};

/// Push constants of one draw (mirrors `Draw` in the particle shaders).
#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
pub struct ParticleDraw {
    box_origin: [f32; 4],
    box_centre: [f32; 4],
    travel: [f32; 4],
    velocity: [f32; 4],
    zone: [f32; 4],
    zone2: [f32; 4],
    color: [f32; 4],
    target: [f32; 4],
    // (not pushed)
    instances: u32,
    _pad: [u32; 3],
}

/// The most particles one zone is drawn with.
const MAX_INSTANCES: f64 = 400_000.0;

/// What there is to draw from where the camera is, at `time_s`: one entry
/// for each zone that reaches into the camera's box.
pub fn particle_draws(effects: &Effects, cam: &Camera, cam_pos: [f64; 3], time_s: f64) -> Vec<ParticleDraw> {
    let forward = cam.basis().z_axis;
    let mut out = Vec::new();
    for (zi, zone) in effects.particle_zones.iter().enumerate() {
        let Some(kind) = effects.particle_kinds.get(zone.kind) else {
            continue;
        };
        let l = kind.range_m as f64;
        if l <= 0.0 || kind.density <= 0.0 {
            continue;
        }
        // the box: a cube of side L, most of it ahead of the camera
        let centre: [f64; 3] = std::array::from_fn(|a| cam_pos[a] + forward[a] as f64 * 0.4 * l);
        let (dx, dz) = (zone.center[0] - centre[0], zone.center[1] - centre[2]);
        let reach = zone.radius_m as f64 + l * 0.75;
        if dx * dx + dz * dz > reach * reach
            || centre[1] - l * 0.5 > zone.top_m
            || centre[1] + l * 0.5 < zone.bottom_m
        {
            continue;
        }
        let frac = |v: f64| v.rem_euclid(1.0) as f32;
        out.push(ParticleDraw {
            box_origin: [frac(centre[0] / l), frac(centre[1] / l), frac(centre[2] / l), l as f32],
            box_centre: [
                (centre[0] - cam_pos[0]) as f32,
                (centre[1] - cam_pos[1]) as f32,
                (centre[2] - cam_pos[2]) as f32,
                (time_s % 4096.0) as f32,
            ],
            travel: [
                frac(kind.velocity[0] as f64 * time_s / (6.0 * l)),
                frac(kind.velocity[1] as f64 * time_s / (6.0 * l)),
                frac(kind.velocity[2] as f64 * time_s / (6.0 * l)),
                kind.streak_s,
            ],
            velocity: [kind.velocity[0], kind.velocity[1], kind.velocity[2], kind.width_m],
            zone: [
                (zone.center[0] - cam_pos[0]) as f32,
                (zone.bottom_m - cam_pos[1]) as f32,
                (zone.center[1] - cam_pos[2]) as f32,
                zone.radius_m,
            ],
            zone2: [
                (zone.top_m - zone.bottom_m) as f32,
                kind.wander_m,
                kind.wander_hz,
                (zi as u32 * 7919 + 17) as f32,
            ],
            color: kind.color,
            target: [0.0; 4],
            instances: (kind.density as f64 * l * l * l).min(MAX_INSTANCES) as u32,
            _pad: [0; 3],
        });
    }
    out
}

pub struct ParticleRenderer {
    layout: vk::PipelineLayout,
    pipeline: vk::Pipeline,
}

impl ParticleRenderer {
    /// `set_layout`: the trace renderer's (its frame parameters and
    /// depths are what the shaders read). `format`: of the images that
    /// will be drawn to.
    pub fn new(gpu: &Gpu, set_layout: vk::DescriptorSetLayout, format: vk::Format) -> Result<Self> {
        unsafe {
            let d = &gpu.device;
            let push = [vk::PushConstantRange::default()
                .stage_flags(vk::ShaderStageFlags::VERTEX | vk::ShaderStageFlags::FRAGMENT)
                .size(128)];
            let layouts = [set_layout];
            let layout = d.create_pipeline_layout(
                &vk::PipelineLayoutCreateInfo::default()
                    .set_layouts(&layouts)
                    .push_constant_ranges(&push),
                None,
            )?;
            let vert = gpu.create_shader_module(crate::shaders::PARTICLE_VERT)?;
            let frag = gpu.create_shader_module(crate::shaders::PARTICLE_FRAG)?;
            let entry = std::ffi::CStr::from_bytes_with_nul(b"main\0")?;
            let stages = [
                vk::PipelineShaderStageCreateInfo::default()
                    .stage(vk::ShaderStageFlags::VERTEX)
                    .module(vert)
                    .name(entry),
                vk::PipelineShaderStageCreateInfo::default()
                    .stage(vk::ShaderStageFlags::FRAGMENT)
                    .module(frag)
                    .name(entry),
            ];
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
            let blend_att = [vk::PipelineColorBlendAttachmentState::default()
                .blend_enable(true)
                .src_color_blend_factor(vk::BlendFactor::SRC_ALPHA)
                .dst_color_blend_factor(vk::BlendFactor::ONE_MINUS_SRC_ALPHA)
                .color_blend_op(vk::BlendOp::ADD)
                .src_alpha_blend_factor(vk::BlendFactor::ZERO)
                .dst_alpha_blend_factor(vk::BlendFactor::ONE)
                .alpha_blend_op(vk::BlendOp::ADD)
                .color_write_mask(vk::ColorComponentFlags::RGBA)];
            let blend = vk::PipelineColorBlendStateCreateInfo::default().attachments(&blend_att);
            let dynamic = [vk::DynamicState::VIEWPORT, vk::DynamicState::SCISSOR];
            let dynamic_state =
                vk::PipelineDynamicStateCreateInfo::default().dynamic_states(&dynamic);
            let formats = [format];
            let mut rendering =
                vk::PipelineRenderingCreateInfo::default().color_attachment_formats(&formats);
            let pipeline = d
                .create_graphics_pipelines(
                    vk::PipelineCache::null(),
                    &[vk::GraphicsPipelineCreateInfo::default()
                        .stages(&stages)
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
                .map_err(|(_, e)| e)?[0];
            d.destroy_shader_module(vert, None);
            d.destroy_shader_module(frag, None);
            Ok(Self { layout, pipeline })
        }
    }

    /// Draw `draws` onto `target`, which is in the layout
    /// COLOR_ATTACHMENT_OPTIMAL and shows the frame whose depths `dset`
    /// (the trace renderer's set for that frame) holds. `internal`: the
    /// size the frame was traced at.
    pub fn record(
        &self,
        d: &ash::Device,
        cb: vk::CommandBuffer,
        dset: vk::DescriptorSet,
        target: vk::ImageView,
        extent: vk::Extent2D,
        internal: (u32, u32),
        draws: &[ParticleDraw],
    ) {
        if draws.is_empty() {
            return;
        }
        unsafe {
            // what the compute passes wrote, the shaders here read
            let mem = [vk::MemoryBarrier2::default()
                .src_stage_mask(vk::PipelineStageFlags2::COMPUTE_SHADER)
                .src_access_mask(vk::AccessFlags2::SHADER_WRITE)
                .dst_stage_mask(
                    vk::PipelineStageFlags2::VERTEX_SHADER | vk::PipelineStageFlags2::FRAGMENT_SHADER,
                )
                .dst_access_mask(vk::AccessFlags2::SHADER_READ | vk::AccessFlags2::UNIFORM_READ)];
            d.cmd_pipeline_barrier2(cb, &vk::DependencyInfo::default().memory_barriers(&mem));
            let attachments = [vk::RenderingAttachmentInfo::default()
                .image_view(target)
                .image_layout(vk::ImageLayout::COLOR_ATTACHMENT_OPTIMAL)
                .load_op(vk::AttachmentLoadOp::LOAD)
                .store_op(vk::AttachmentStoreOp::STORE)];
            let area = vk::Rect2D {
                offset: vk::Offset2D::default(),
                extent,
            };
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
                    x: 0.0,
                    y: 0.0,
                    width: extent.width as f32,
                    height: extent.height as f32,
                    min_depth: 0.0,
                    max_depth: 1.0,
                }],
            );
            d.cmd_set_scissor(cb, 0, &[area]);
            d.cmd_bind_pipeline(cb, vk::PipelineBindPoint::GRAPHICS, self.pipeline);
            d.cmd_bind_descriptor_sets(
                cb,
                vk::PipelineBindPoint::GRAPHICS,
                self.layout,
                0,
                &[dset],
                &[],
            );
            for draw in draws {
                let mut dc = *draw;
                dc.target = [
                    extent.width as f32,
                    extent.height as f32,
                    internal.0 as f32 / extent.width as f32,
                    internal.1 as f32 / extent.height as f32,
                ];
                d.cmd_push_constants(
                    cb,
                    self.layout,
                    vk::ShaderStageFlags::VERTEX | vk::ShaderStageFlags::FRAGMENT,
                    0,
                    &bytemuck::bytes_of(&dc)[..128],
                );
                d.cmd_draw(cb, 4, dc.instances, 0, 0);
            }
            d.cmd_end_rendering(cb);
        }
    }

    pub fn destroy(self, gpu: &Gpu) {
        unsafe {
            gpu.device.destroy_pipeline(self.pipeline, None);
            gpu.device.destroy_pipeline_layout(self.layout, None);
        }
    }
}
