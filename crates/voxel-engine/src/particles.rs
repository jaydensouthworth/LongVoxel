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
    /// xyz = the box's centre, in boxes (fraction only); w = wander phase
    box_origin: [f32; 4],
    /// xyz = the box's size (m); w = range (m)
    box_size: [f32; 4],
    /// xyz = the box's centre from the camera (m); w = near (m)
    box_centre: [f32; 4],
    /// xyz = velocity * time / 6 box sizes (fraction only); w = streak (s)
    travel: [f32; 4],
    /// xyz = m/s; w = width (m)
    velocity: [f32; 4],
    /// xyz = the zone's axis at its floor, from the camera (m); w = radius
    zone: [f32; 4],
    color: [f32; 4],
    /// x = the zone's height (m), y = wander (m), zw = size of the image
    /// drawn to (px)
    misc: [f32; 4],
    // (not pushed)
    instances: u32,
    first: u32,
    _pad: [u32; 2],
}

/// The most particles one zone is drawn with.
const MAX_INSTANCES: f64 = 400_000.0;

/// What there is to draw from where the camera is, at `time_s`: one entry
/// for each zone with particles within their range of the camera.
///
/// A zone's particles live in a box of space that repeats through the
/// world, and one copy of it is drawn: the one around a point ahead of
/// the camera, as large as the kind's range - or, where the zone is
/// smaller than that, as large as the zone and placed in it. So a kind
/// seen from far off (its range more than the zone's size) is drawn as
/// the zone's whole content, and one seen only from close as the part of
/// the zone around the camera.
///
/// `aspect`: the image's width over its height. A box no part of which is
/// in view is not drawn.
pub fn particle_draws(
    effects: &Effects,
    cam: &Camera,
    cam_pos: [f64; 3],
    aspect: f32,
    time_s: f64,
) -> Vec<ParticleDraw> {
    let basis = cam.basis();
    let forward = basis.z_axis;
    // the view's four sides, as directions that point into it
    let (tv, th) = ((cam.fov_y * 0.5).tan(), (cam.fov_y * 0.5).tan() * aspect);
    let sides = [
        forward,
        forward * th - basis.x_axis,
        forward * th + basis.x_axis,
        forward * tv - basis.y_axis,
        forward * tv + basis.y_axis,
    ];
    let mut out = Vec::new();
    for (zi, zone) in effects.particle_zones.iter().enumerate() {
        let Some(kind) = effects.particle_kinds.get(zone.kind) else {
            continue;
        };
        let range = kind.range_m as f64;
        if range <= 0.0 || kind.density <= 0.0 {
            continue;
        }
        let r = zone.radius_m as f64;
        let lo = [zone.center[0] - r, zone.bottom_m, zone.center[1] - r];
        let hi = [zone.center[0] + r, zone.top_m, zone.center[1] + r];
        let mut size = [0.0f64; 3];
        let mut centre = [0.0f64; 3];
        let mut away2 = 0.0; // how far the box is from the camera, squared
        for a in 0..3 {
            size[a] = range.min(hi[a] - lo[a]);
            let ahead = cam_pos[a] + forward[a] as f64 * 0.4 * range;
            centre[a] = ahead.clamp(lo[a] + size[a] * 0.5, hi[a] - size[a] * 0.5);
            let d = (cam_pos[a] - centre[a]).abs() - size[a] * 0.5;
            away2 += d.max(0.0) * d.max(0.0);
        }
        if size.iter().any(|&s| s <= 0.0) || away2 > range * range {
            continue;
        }
        // (the box, wholly to the wrong side of one of the view's sides?)
        let out_of_view = sides.iter().any(|n| {
            (0..3)
                .map(|a| n[a] as f64 * (centre[a] - cam_pos[a]) + (n[a] as f64).abs() * size[a] * 0.5)
                .sum::<f64>()
                < 0.0
        });
        if out_of_view {
            continue;
        }
        let frac = |v: f64| v.rem_euclid(1.0) as f32;
        let tau = std::f64::consts::TAU;
        out.push(ParticleDraw {
            box_origin: [
                frac(centre[0] / size[0]),
                frac(centre[1] / size[1]),
                frac(centre[2] / size[2]),
                (time_s * kind.wander_hz as f64 * tau).rem_euclid(tau * 4096.0) as f32,
            ],
            box_size: [size[0] as f32, size[1] as f32, size[2] as f32, kind.range_m],
            box_centre: [
                (centre[0] - cam_pos[0]) as f32,
                (centre[1] - cam_pos[1]) as f32,
                (centre[2] - cam_pos[2]) as f32,
                kind.near_m,
            ],
            travel: [
                frac(kind.velocity[0] as f64 * time_s / (6.0 * size[0])),
                frac(kind.velocity[1] as f64 * time_s / (6.0 * size[1])),
                frac(kind.velocity[2] as f64 * time_s / (6.0 * size[2])),
                kind.streak_s,
            ],
            velocity: [kind.velocity[0], kind.velocity[1], kind.velocity[2], kind.width_m],
            zone: [
                (zone.center[0] - cam_pos[0]) as f32,
                (zone.bottom_m - cam_pos[1]) as f32,
                (zone.center[1] - cam_pos[2]) as f32,
                zone.radius_m,
            ],
            color: kind.color,
            misc: [(zone.top_m - zone.bottom_m) as f32, kind.wander_m, 0.0, 0.0],
            instances: (kind.density as f64 * size[0] * size[1] * size[2]).min(MAX_INSTANCES) as u32,
            // (each zone its own particles: they are told apart by number)
            first: zi as u32 * 1_000_003,
            _pad: [0; 2],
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
    /// (the trace renderer's set for that frame) holds.
    pub fn record(
        &self,
        d: &ash::Device,
        cb: vk::CommandBuffer,
        dset: vk::DescriptorSet,
        target: vk::ImageView,
        extent: vk::Extent2D,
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
                dc.misc[2] = extent.width as f32;
                dc.misc[3] = extent.height as f32;
                d.cmd_push_constants(
                    cb,
                    self.layout,
                    vk::ShaderStageFlags::VERTEX | vk::ShaderStageFlags::FRAGMENT,
                    0,
                    &bytemuck::bytes_of(&dc)[..128],
                );
                d.cmd_draw(cb, 4, dc.instances, 0, dc.first);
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
