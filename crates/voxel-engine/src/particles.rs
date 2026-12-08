//! Draws the particles of [`Effects`] over a finished frame: a rasteriser
//! on top of the traced image, using what the rays found.
//!
//! One instanced draw per zone within reach of the camera and in view; no
//! particle is simulated or stored (see `shaders/particle_common.glsl`).
//! Drawn after the temporal resolve and into the image that is shown, not
//! the one that is accumulated: the resolve takes the world to stand
//! still.
//!
//! What the rays give it:
//! - each pixel of a particle is kept where the particle is nearer than
//!   what the pixel's ray met;
//! - a kind that lands has, for each of its particles, the height at
//!   which the line it falls along meets the world's voxels - found by a
//!   ray down that line through the same tree the image is traced from, a
//!   few thousand particles a frame in turn (`shaders/landing.comp`). The
//!   particle is not drawn below it, and its splash is drawn there.

use crate::effects::Effects;
use crate::gpu::{Buffer, Gpu};
use crate::types::Camera;
use anyhow::{Context as _, Result};
use ash::vk;
use bytemuck::{Pod, Zeroable};
use gpu_allocator::MemoryLocation;

/// A draw's parameters (mirrors `ParticleDrawParams` in the shaders).
#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct DrawParams {
    box_origin: [f32; 4],
    box_size: [f32; 4],
    box_centre: [f32; 4],
    travel: [f32; 4],
    velocity: [f32; 4],
    zone: [f32; 4],
    color: [f32; 4],
    misc: [f32; 4],
    cell: [i32; 4],
    splash: [f32; 4],
    splash_color: [f32; 4],
    pad: [f32; 4],
}

/// One zone's particles, as they are to be drawn this frame.
#[derive(Clone, Copy)]
pub struct ParticleDraw {
    params: DrawParams,
    instances: u32,
    /// Which of the landing records it has (its particles land), if any.
    slot: Option<u32>,
    splashes: bool,
}

/// The most particles one zone is drawn with; and with, if they land.
const MAX_INSTANCES: f64 = 400_000.0;
const SLOT_LEN: u32 = 1 << 17;
/// Kinds that land, drawn at once.
const SLOTS: u32 = 4;
/// Draws in a frame.
const MAX_DRAWS: usize = 16;
/// Particles whose landing is found each frame, per draw.
const LANDINGS_A_FRAME: u32 = 4096;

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
    let mut out: Vec<ParticleDraw> = Vec::new();
    let mut slots = 0;
    for (zi, zone) in effects.particle_zones.iter().enumerate() {
        let Some(kind) = effects.particle_kinds.get(zone.kind) else {
            continue;
        };
        let range = kind.range_m as f64;
        if range <= 0.0 || kind.density <= 0.0 || out.len() == MAX_DRAWS {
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
        let v = kind.velocity.map(|c| c as f64);
        // a particle's line of fall leans as the kind's velocity does
        let lean = if v[1].abs() > 1e-4 { [v[0] / v[1], v[2] / v[1]] } else { [0.0; 2] };
        let lands = kind.lands && v[1] < -1e-3;
        let slot = (lands && slots < SLOTS).then(|| {
            slots += 1;
            slots - 1
        });
        let most = if slot.is_some() { SLOT_LEN as f64 } else { MAX_INSTANCES };
        let splash = kind.splash.filter(|_| slot.is_some());
        out.push(ParticleDraw {
            params: DrawParams {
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
                    frac(lean[0] * centre[1] / size[0]),
                    frac(v[1] * time_s / (6.0 * size[1])),
                    frac(lean[1] * centre[1] / size[2]),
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
                misc: [
                    (zone.top_m - zone.bottom_m) as f32,
                    kind.wander_m,
                    kind.min_width_px,
                    kind.glow.clamp(0.0, 1.0),
                ],
                cell: [
                    ((centre[0] / size[0]).floor() as i64 & 0xFFF) as i32,
                    slot.map_or(-1, |s| (s * SLOT_LEN) as i32),
                    ((centre[2] / size[2]).floor() as i64 & 0xFFF) as i32,
                    // (each zone its own particles: they are told apart by number)
                    (zi as u32 * 1_000_003) as i32,
                ],
                splash: splash.map_or([0.0; 4], |s| [s.size_m, s.time_s, s.water_size_m, s.water_time_s]),
                splash_color: splash.map_or([0.0; 4], |s| s.color),
                pad: [zi as f32, 0.0, 0.0, 0.0],
            },
            instances: (kind.density as f64 * size[0] * size[1] * size[2]).min(most) as u32,
            slot,
            splashes: splash.is_some(),
        });
    }
    out
}

pub struct ParticleRenderer {
    layout: vk::PipelineLayout,
    pipeline: vk::Pipeline,
    landing_pipeline: vk::Pipeline,
    set_layout: vk::DescriptorSetLayout,
    pool: vk::DescriptorPool,
    set: vk::DescriptorSet,
    /// This frame's draws and last frame's (two frames may be in flight).
    draws: Buffer,
    /// See `landing.comp`.
    landings: Buffer,
}

const STAGES: vk::ShaderStageFlags = vk::ShaderStageFlags::from_raw(
    vk::ShaderStageFlags::VERTEX.as_raw()
        | vk::ShaderStageFlags::FRAGMENT.as_raw()
        | vk::ShaderStageFlags::COMPUTE.as_raw(),
);

impl ParticleRenderer {
    /// `frame_layout`: the layout of the trace renderer's descriptor sets
    /// (its frame parameters, depths and tree are what the shaders read).
    /// `format`: of the images that will be drawn to.
    pub fn new(gpu: &mut Gpu, frame_layout: vk::DescriptorSetLayout, format: vk::Format) -> Result<Self> {
        let draws = gpu.create_buffer(
            "particle-draws",
            (2 * MAX_DRAWS * std::mem::size_of::<DrawParams>()) as u64,
            vk::BufferUsageFlags::STORAGE_BUFFER,
            MemoryLocation::CpuToGpu,
        )?;
        let landings = gpu.create_buffer(
            "particle-landings",
            (SLOTS * SLOT_LEN) as u64 * 8,
            vk::BufferUsageFlags::STORAGE_BUFFER | vk::BufferUsageFlags::TRANSFER_DST,
            MemoryLocation::GpuOnly,
        )?;
        // (nothing is known of any particle yet)
        let raw = landings.raw;
        gpu.one_shot(|d, cb| unsafe { d.cmd_fill_buffer(cb, raw, 0, vk::WHOLE_SIZE, 0) })?;
        unsafe {
            let d = &gpu.device;
            let bindings = [0u32, 1].map(|b| {
                vk::DescriptorSetLayoutBinding::default()
                    .binding(b)
                    .descriptor_type(vk::DescriptorType::STORAGE_BUFFER)
                    .descriptor_count(1)
                    .stage_flags(STAGES)
            });
            let set_layout = d.create_descriptor_set_layout(
                &vk::DescriptorSetLayoutCreateInfo::default().bindings(&bindings),
                None,
            )?;
            let pool = d.create_descriptor_pool(
                &vk::DescriptorPoolCreateInfo::default().max_sets(1).pool_sizes(&[
                    vk::DescriptorPoolSize {
                        ty: vk::DescriptorType::STORAGE_BUFFER,
                        descriptor_count: 2,
                    },
                ]),
                None,
            )?;
            let set = d.allocate_descriptor_sets(
                &vk::DescriptorSetAllocateInfo::default()
                    .descriptor_pool(pool)
                    .set_layouts(&[set_layout]),
            )?[0];
            let infos = [&draws, &landings].map(|b| {
                [vk::DescriptorBufferInfo::default()
                    .buffer(b.raw)
                    .offset(0)
                    .range(vk::WHOLE_SIZE)]
            });
            let writes: Vec<_> = infos
                .iter()
                .enumerate()
                .map(|(b, info)| {
                    vk::WriteDescriptorSet::default()
                        .dst_set(set)
                        .dst_binding(b as u32)
                        .descriptor_type(vk::DescriptorType::STORAGE_BUFFER)
                        .buffer_info(info)
                })
                .collect();
            d.update_descriptor_sets(&writes, &[]);

            let push = [vk::PushConstantRange::default().stage_flags(STAGES).size(16)];
            let layouts = [frame_layout, set_layout];
            let layout = d.create_pipeline_layout(
                &vk::PipelineLayoutCreateInfo::default()
                    .set_layouts(&layouts)
                    .push_constant_ranges(&push),
                None,
            )?;
            let entry = std::ffi::CStr::from_bytes_with_nul(b"main\0")?;

            let landing = gpu.create_shader_module(crate::shaders::LANDING)?;
            let landing_pipeline = d
                .create_compute_pipelines(
                    vk::PipelineCache::null(),
                    &[vk::ComputePipelineCreateInfo::default()
                        .stage(
                            vk::PipelineShaderStageCreateInfo::default()
                                .stage(vk::ShaderStageFlags::COMPUTE)
                                .module(landing)
                                .name(entry),
                        )
                        .layout(layout)],
                    None,
                )
                .map_err(|(_, e)| e)?[0];
            d.destroy_shader_module(landing, None);

            let vert = gpu.create_shader_module(crate::shaders::PARTICLE_VERT)?;
            let frag = gpu.create_shader_module(crate::shaders::PARTICLE_FRAG)?;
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
            // (what the shader puts out is colour times strength, and how
            // much of what is behind it covers: a particle's light can be
            // laid over the image, added to it, or anything between)
            let blend_att = [vk::PipelineColorBlendAttachmentState::default()
                .blend_enable(true)
                .src_color_blend_factor(vk::BlendFactor::ONE)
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
            Ok(Self {
                layout,
                pipeline,
                landing_pipeline,
                set_layout,
                pool,
                set,
                draws,
                landings,
            })
        }
    }

    /// Hand over the parameters of the draws `record` will be given for
    /// the frame of `parity` (before recording it).
    pub fn prepare(&mut self, parity: usize, draws: &[ParticleDraw]) -> Result<()> {
        let params: Vec<DrawParams> = draws.iter().take(MAX_DRAWS).map(|d| d.params).collect();
        let bytes: &[u8] = bytemuck::cast_slice(&params);
        let at = parity * MAX_DRAWS * std::mem::size_of::<DrawParams>();
        self.draws
            .mapped_slice_mut()
            .context("particle draws not mapped")?[at..at + bytes.len()]
            .copy_from_slice(bytes);
        Ok(())
    }

    /// Draw `draws` onto `target`, which is in the layout
    /// COLOR_ATTACHMENT_OPTIMAL and shows the frame whose depths
    /// `frame_set` (the trace renderer's set for the frame of `parity`)
    /// holds. `frame`: a count of frames.
    #[allow(clippy::too_many_arguments)]
    pub fn record(
        &self,
        d: &ash::Device,
        cb: vk::CommandBuffer,
        frame_set: vk::DescriptorSet,
        parity: usize,
        frame: u64,
        target: vk::ImageView,
        extent: vk::Extent2D,
        draws: &[ParticleDraw],
    ) {
        if draws.is_empty() {
            return;
        }
        let draws = &draws[..draws.len().min(MAX_DRAWS)];
        let base = (parity * MAX_DRAWS) as u32;
        unsafe {
            let sets = [frame_set, self.set];
            // where this frame's share of the particles that land do so
            let landing: Vec<(u32, &ParticleDraw)> = (base..)
                .zip(draws)
                .filter(|(_, dr)| dr.slot.is_some() && dr.instances > 0)
                .collect();
            if !landing.is_empty() {
                d.cmd_bind_pipeline(cb, vk::PipelineBindPoint::COMPUTE, self.landing_pipeline);
                d.cmd_bind_descriptor_sets(cb, vk::PipelineBindPoint::COMPUTE, self.layout, 0, &sets, &[]);
                for (index, dr) in landing {
                    let n = LANDINGS_A_FRAME.min(dr.instances);
                    let first = ((frame * n as u64) % dr.instances as u64) as u32;
                    let pass: [u32; 4] = [index, first, dr.instances, 0];
                    d.cmd_push_constants(cb, self.layout, STAGES, 0, bytemuck::cast_slice(&pass));
                    d.cmd_dispatch(cb, n.div_ceil(64), 1, 1);
                }
            }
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
            d.cmd_bind_descriptor_sets(cb, vk::PipelineBindPoint::GRAPHICS, self.layout, 0, &sets, &[]);
            let size = [extent.width as f32, extent.height as f32];
            for (index, dr) in (base..).zip(draws) {
                let first = dr.params.cell[3] as u32;
                // (splashes under the particles that make them)
                for mode in [1u32, 0] {
                    if mode == 1 && !dr.splashes {
                        continue;
                    }
                    let mut pass = [0u8; 16];
                    pass[..4].copy_from_slice(&index.to_ne_bytes());
                    pass[4..8].copy_from_slice(&mode.to_ne_bytes());
                    pass[8..].copy_from_slice(bytemuck::cast_slice(&size));
                    d.cmd_push_constants(cb, self.layout, STAGES, 0, &pass);
                    d.cmd_draw(cb, 4, dr.instances, 0, first);
                }
            }
            d.cmd_end_rendering(cb);
        }
    }

    pub fn destroy(self, gpu: &mut Gpu) {
        unsafe {
            gpu.device.destroy_pipeline(self.pipeline, None);
            gpu.device.destroy_pipeline(self.landing_pipeline, None);
            gpu.device.destroy_pipeline_layout(self.layout, None);
            gpu.device.destroy_descriptor_pool(self.pool, None);
            gpu.device.destroy_descriptor_set_layout(self.set_layout, None);
        }
        gpu.destroy_buffer(self.draws);
        gpu.destroy_buffer(self.landings);
    }
}
