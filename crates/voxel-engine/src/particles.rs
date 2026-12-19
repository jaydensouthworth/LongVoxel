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

use crate::effects::{Collide, Effects, EmitShape, Snap};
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

/// Simulated particles (`ParticleEffect`): how many the ring holds (a
/// power of two), how many kinds, and how many can begin in one frame
/// from how many emitters. (As in particle_common.glsl.)
const POOL: u32 = 1 << 17;
const MAX_EFFECTS: usize = 32;
const MAX_SPAWN: usize = 8192;
const MAX_ENTRIES: usize = 64;
/// Bytes of a particle, of an effect's parameters, and of one frame's
/// orders to the simulation (`SimFrame`).
const PARTICLE_BYTES: u64 = 64;
const EFFECT_FLOATS: usize = 60;
const EFFECT_BYTES: usize = EFFECT_FLOATS * 4;
const SIM_FRAME_BYTES: usize = 64 + MAX_ENTRIES * 32 + MAX_SPAWN * 4;
/// The most particles that particles themselves may leave in one frame
/// (`on_hit`, `on_end`), and the most one may leave at a time.
const SUB_CAP: u32 = 1024;
const SUB_MOST: u32 = 8;
/// Bytes of what the GPU keeps of the ring (`SimState`), and where in it
/// each frame's report is.
const STATE_BYTES: u64 = 32;
const STATE_REPORT: usize = 16;

/// What the simulated particles do this frame.
#[derive(Clone, Copy, Default)]
struct SimStep {
    /// How many of the ring's particles may be alive, and how many begin.
    window: u32,
    spawned: u32,
}

/// How much of the ring can be alive.
///
/// A particle takes its place in the ring on the GPU, when it has been
/// found that it begins at all: a leaf that was to begin on a tree, over
/// a spot where there is none, takes none. So the CPU does not know how
/// far the ring has been filled - it is told, two frames late
/// (`simReport`), and reckons the rest: the ring's filled end is no
/// further on than the last report and everything that has been asked to
/// begin since; and what is alive is no older than the longest life.
#[derive(Default)]
struct Ring {
    /// The furthest any report has had the ring filled.
    known: u32,
    /// How many were asked to begin in each of the last three frames.
    lately: [u32; 3],
    /// What `known` was, when: a new entry whenever it moved on.
    reached: std::collections::VecDeque<(f64, u32)>,
}

impl Ring {
    /// How many of the ring's newest places can hold a live particle, at
    /// `time_s`, with `reported` the report read this frame and
    /// `attempts` particles asked to begin in it. `longest_s`: no
    /// particle lives longer. `subs`: particles may leave particles.
    fn window(&mut self, reported: u32, attempts: u32, time_s: f64, longest_s: f64, subs: bool) -> u32 {
        if reported.wrapping_sub(self.known) < 1 << 31 {
            self.known = reported;
        }
        self.lately = [self.lately[1], self.lately[2], attempts];
        if self.reached.back().is_some_and(|&(t, _)| t > time_s) {
            // (time has gone back: all that is known is that these were
            // reached by now)
            for r in self.reached.iter_mut() {
                r.0 = time_s;
            }
        }
        if self.reached.back().map_or(true, |&(_, h)| h != self.known) {
            self.reached.push_back((time_s, self.known));
        }
        // the newest entry that is older than anything alive: what began
        // before it is dead
        while self.reached.len() >= 2 && self.reached[1].0 <= time_s - longest_s {
            self.reached.pop_front();
        }
        let dead = self.reached[0].1;
        let live = self.known.wrapping_sub(dead).wrapping_add(self.lately.iter().sum::<u32>());
        if live == 0 {
            return 0;
        }
        // (what particles left in the frames not yet reported, and will
        // leave in this one before it is drawn)
        let left = if subs { 3 * SUB_CAP } else { 0 };
        live.saturating_add(left).min(POOL - SUB_CAP)
    }
}

/// The simulated particles' side of things that is kept on the CPU: how
/// much of the ring can be alive, each emitter's fraction of a particle
/// owed and when its next burst is due.
#[derive(Default)]
struct Sim {
    ring: Ring,
    owed: Vec<f32>,
    begun: Vec<bool>,
    next_burst: Vec<f64>,
    /// Since when each emitter has been out of reach (if it is).
    out_since: Vec<Option<f64>>,
    /// Places are kept from an origin near the camera (a float is not
    /// fine enough for them from the world's corner): it moves in steps
    /// of 256 m, and every particle's place is shifted when it does.
    origin: Option<[f64; 3]>,
    last_time: Option<f64>,
    /// When a particle that can leave others was last asked to begin.
    last_leaver: f64,
    frames: u32,
    /// Effects to begin once, where asked (`ParticleRenderer::burst`).
    bursts: Vec<(usize, [f64; 3], f32)>,
    // Scratch lists keep their capacity across frames with moving sources.
    entries: Vec<([f32; 4], [u32; 4])>,
    spawn: Vec<u32>,
}

impl Sim {
    fn queue(&mut self, effect: usize, pos: [f64; 3], scale: f32) -> bool {
        if self.bursts.len() >= MAX_ENTRIES || effect >= MAX_EFFECTS
            || !pos.into_iter().all(f64::is_finite) || !scale.is_finite() || scale <= 0.0
        {
            return false;
        }
        self.bursts.push((effect, pos, scale));
        true
    }

    fn named(&mut self, effects: &Effects, name: &str, pos: [f64; 3], eye: [f64; 3], scale: f32) -> bool {
        let Some(effect) = effects.effect_named(name) else { return false };
        let reach = f64::from(effects.particle_effects[effect].range_m);
        let d2: f64 = (0..3).map(|i| (pos[i] - eye[i]).powi(2)).sum();
        d2 <= reach * reach && self.queue(effect, pos, scale)
    }
}

/// A frame's particles, as `prepare` worked them out and `record` draws
/// them.
#[derive(Clone, Default)]
pub struct ParticleFrame {
    draws: Vec<ParticleDraw>,
    sim: SimStep,
}

impl ParticleFrame {
    /// Nothing to draw or to move this frame.
    pub fn is_empty(&self) -> bool {
        self.draws.is_empty() && self.sim.window == 0 && self.sim.spawned == 0
    }
}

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
    /// Simulated particles: the pipeline that begins and moves them
    /// (`psim.comp`), the ring they are kept in, the effects' parameters,
    /// and each frame's orders (two frames may be in flight).
    sim_pipeline: vk::Pipeline,
    pool_buf: Buffer,
    effect_table: Buffer,
    sim_frames: Buffer,
    /// How far the ring has been filled: kept by the GPU, read here.
    sim_state: Buffer,
    sim: Sim,
}

const STAGES: vk::ShaderStageFlags = vk::ShaderStageFlags::from_raw(
    vk::ShaderStageFlags::VERTEX.as_raw()
        | vk::ShaderStageFlags::FRAGMENT.as_raw()
        | vk::ShaderStageFlags::COMPUTE.as_raw(),
);

impl ParticleRenderer {
    fn draw_pipeline(gpu: &Gpu, layout: vk::PipelineLayout, format: vk::Format) -> Result<vk::Pipeline> {
        let d = &gpu.device;
        gpu.surface_pipeline(crate::shaders::PARTICLE_VERT, crate::shaders::PARTICLE_FRAG, |stages| unsafe {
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
            d
                .create_graphics_pipelines(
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

    /// Change the swapchain colour format while the GPU is idle. Keep the frame and simulation data.
    pub fn set_surface_format(&mut self, gpu: &Gpu, format: vk::Format) -> Result<()> {
        let next = Self::draw_pipeline(gpu, self.layout, format)?;
        unsafe { gpu.device.destroy_pipeline(std::mem::replace(&mut self.pipeline, next), None); }
        Ok(())
    }

    /// `frame_layout`: the layout of the trace renderer's descriptor sets
    /// (its frame parameters, depths and tree are what the shaders read).
    /// `gas_layout`: of the set the gases' picture is read through
    /// (`GasRenderer::set_layout`): a particle is veiled by what gas is
    /// in front of it. `format`: of the images that will be drawn to.
    pub fn new(
        gpu: &mut Gpu,
        frame_layout: vk::DescriptorSetLayout,
        gas_layout: vk::DescriptorSetLayout,
        format: vk::Format,
    ) -> Result<Self> {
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
        let pool_buf = gpu.create_buffer(
            "particle-pool",
            POOL as u64 * PARTICLE_BYTES,
            vk::BufferUsageFlags::STORAGE_BUFFER | vk::BufferUsageFlags::TRANSFER_DST,
            MemoryLocation::GpuOnly,
        )?;
        let effect_table = gpu.create_buffer(
            "particle-effects",
            (MAX_EFFECTS * EFFECT_BYTES) as u64,
            vk::BufferUsageFlags::STORAGE_BUFFER,
            MemoryLocation::CpuToGpu,
        )?;
        let sim_frames = gpu.create_buffer(
            "particle-sim",
            (2 * SIM_FRAME_BYTES) as u64,
            vk::BufferUsageFlags::STORAGE_BUFFER,
            MemoryLocation::CpuToGpu,
        )?;
        let sim_state = gpu.create_buffer(
            "particle-ring",
            STATE_BYTES,
            vk::BufferUsageFlags::STORAGE_BUFFER | vk::BufferUsageFlags::TRANSFER_DST,
            MemoryLocation::GpuToCpu,
        )?;
        // (nothing is known of any particle yet, and none is alive)
        let (raw, raw_pool, raw_state) = (landings.raw, pool_buf.raw, sim_state.raw);
        gpu.one_shot(|d, cb| unsafe {
            d.cmd_fill_buffer(cb, raw, 0, vk::WHOLE_SIZE, 0);
            d.cmd_fill_buffer(cb, raw_pool, 0, vk::WHOLE_SIZE, 0);
            d.cmd_fill_buffer(cb, raw_state, 0, vk::WHOLE_SIZE, 0);
        })?;
        unsafe {
            let d = &gpu.device;
            let bindings = [0u32, 1, 2, 3, 4, 5].map(|b| {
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
                        descriptor_count: 6,
                    },
                ]),
                None,
            )?;
            let set = d.allocate_descriptor_sets(
                &vk::DescriptorSetAllocateInfo::default()
                    .descriptor_pool(pool)
                    .set_layouts(&[set_layout]),
            )?[0];
            let infos = [&draws, &landings, &effect_table, &sim_frames, &pool_buf, &sim_state].map(|b| {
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

            let push = [vk::PushConstantRange::default().stage_flags(STAGES).size(24)];
            let layouts = [frame_layout, set_layout, gas_layout];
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
                    gpu.pipeline_cache(),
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
            let psim = gpu.create_shader_module(crate::shaders::PSIM)?;
            let sim_pipeline = d
                .create_compute_pipelines(
                    gpu.pipeline_cache(),
                    &[vk::ComputePipelineCreateInfo::default()
                        .stage(
                            vk::PipelineShaderStageCreateInfo::default()
                                .stage(vk::ShaderStageFlags::COMPUTE)
                                .module(psim)
                                .name(entry),
                        )
                        .layout(layout)],
                    None,
                )
                .map_err(|(_, e)| e)?[0];
            d.destroy_shader_module(psim, None);

            let pipeline = Self::draw_pipeline(gpu, layout, format)?;
            Ok(Self {
                layout,
                pipeline,
                landing_pipeline,
                set_layout,
                pool,
                set,
                draws,
                landings,
                sim_pipeline,
                pool_buf,
                effect_table,
                sim_frames,
                sim_state,
                sim: Sim { last_leaver: f64::NEG_INFINITY, ..Sim::default() },
            })
        }
    }

    /// Start an independent scene or playtest with the current pipelines.
    /// Retire prior draws before clearing their state and effect indices.
    pub fn restart(&mut self, gpu: &Gpu) -> Result<()> {
        unsafe { gpu.device.device_wait_idle()?; }
        gpu.one_shot(|d, cb| unsafe {
            for buffer in [&self.landings, &self.pool_buf, &self.sim_state] {
                d.cmd_fill_buffer(cb, buffer.raw, 0, vk::WHOLE_SIZE, 0);
            }
            let barrier = vk::MemoryBarrier2::default()
                .src_stage_mask(vk::PipelineStageFlags2::TRANSFER)
                .src_access_mask(vk::AccessFlags2::TRANSFER_WRITE)
                .dst_stage_mask(vk::PipelineStageFlags2::ALL_COMMANDS)
                .dst_access_mask(vk::AccessFlags2::SHADER_READ | vk::AccessFlags2::SHADER_WRITE);
            d.cmd_pipeline_barrier2(cb, &vk::DependencyInfo::default().memory_barriers(std::slice::from_ref(&barrier)));
        })?;
        self.sim = Sim { last_leaver: f64::NEG_INFINITY, ..Sim::default() };
        Ok(())
    }

    /// Begin `effect` once at `pos` (world metres): its burst, and a
    /// frame's worth of its rate, `scale` times over. For what happens
    /// once - an impact, a blast - where an `Emitter` is a thing that
    /// goes on.
    pub fn burst(&mut self, effect: usize, pos: [f64; 3], scale: f32) {
        self.sim.queue(effect, pos, scale);
    }

    /// A transient source in world metres. Returns whether it was queued.
    /// Shares the frame's spawn budget with the scene's regular emitters.
    pub fn burst_named(&mut self, effects: &Effects, name: &str, pos: [f64; 3], eye: [f64; 3], scale: f32) -> bool {
        self.sim.named(effects, name, pos, eye, scale)
    }

    /// Work out the frame's particles for the camera at `cam_pos` (world
    /// metres) and `time_s`, and hand their parameters to the GPU for the
    /// frame of `parity`: what `record` is then to be given.
    pub fn prepare(
        &mut self,
        parity: usize,
        effects: &Effects,
        cam: &Camera,
        cam_pos: [f64; 3],
        aspect: f32,
        time_s: f64,
        wind_speed: f32,
        clearance_m: f32,
    ) -> Result<ParticleFrame> {
        let draws = particle_draws(effects, cam, cam_pos, aspect, time_s);
        let params: Vec<DrawParams> = draws.iter().take(MAX_DRAWS).map(|d| d.params).collect();
        let bytes: &[u8] = bytemuck::cast_slice(&params);
        let at = parity * MAX_DRAWS * std::mem::size_of::<DrawParams>();
        self.draws
            .mapped_slice_mut()
            .context("particle draws not mapped")?[at..at + bytes.len()]
            .copy_from_slice(bytes);
        let sim = self.simulate(parity, effects, cam_pos, time_s, wind_speed, clearance_m)?;
        Ok(ParticleFrame { draws, sim })
    }

    /// The simulated particles' frame: which emitters are in reach, how
    /// many particles each asks to begin, and how much of the ring can
    /// hold live ones.
    fn simulate(
        &mut self,
        parity: usize,
        effects: &Effects,
        cam_pos: [f64; 3],
        time_s: f64,
        wind_speed: f32,
        clearance_m: f32,
    ) -> Result<SimStep> {
        let fxs = &effects.particle_effects[..effects.particle_effects.len().min(MAX_EFFECTS)];
        if fxs.is_empty() {
            self.sim.bursts.clear();
            return Ok(SimStep::default());
        }
        let sim = &mut self.sim;
        let passed = sim.last_time.map_or(0.0, |l| time_s - l);
        let dt = passed.clamp(0.0, 0.1);
        sim.last_time = Some(time_s);
        sim.frames = sim.frames.wrapping_add(1);
        // the origin: the camera, to the nearest 256 m
        let want = cam_pos.map(|c| (c / 256.0).round() * 256.0);
        let old = sim.origin.unwrap_or(want);
        let shift: [f32; 3] = std::array::from_fn(|a| (old[a] - want[a]) as f32);
        sim.origin = Some(want);

        // the effects' parameters (as the shaders take them: EffectParams)
        let mut table = [0f32; MAX_EFFECTS * EFFECT_FLOATS];
        let mut longest = 0.1f32;
        let mut leavers = [false; MAX_EFFECTS];
        for (i, fx) in fxs.iter().enumerate() {
            longest = longest.max(fx.life_s[0]).max(fx.life_s[1]);
            let (shape, kind) = match fx.shape {
                EmitShape::Point => ([0.0; 3], 0.0),
                EmitShape::Sphere(r) => ([r, 0.0, 0.0], 1.0),
                EmitShape::Box(h) => (h, 2.0),
                EmitShape::Disc(r) => ([r, 0.0, 0.0], 3.0),
            };
            let (meets, keeps) = match fx.collide {
                Collide::None => (0.0, 0.0),
                Collide::Die => (1.0, 0.0),
                Collide::Stick => (2.0, 0.0),
                Collide::Bounce(k) => (3.0, k),
            };
            let (snap, shallow) = match fx.snap {
                Snap::None => (0.0, 0.0),
                Snap::Any => (1.0, 0.0),
                Snap::Foliage => (2.0, 0.0),
                Snap::Water => (3.0, 0.0),
                Snap::Shallows(d) => (4.0, d),
            };
            // (a sub-effect there is no such effect as: nothing)
            let sub = |s: Option<(usize, u32)>| match s {
                Some((e, n)) if e < fxs.len() && n > 0 => [e as f32, n.min(SUB_MOST) as f32],
                _ => [-1.0, 0.0],
            };
            let (hit, end) = (sub(fx.on_hit), sub(fx.on_end));
            leavers[i] = hit[0] >= 0.0 || end[0] >= 0.0;
            let row: [f32; EFFECT_FLOATS] = [
                shape[0], shape[1], shape[2], kind,
                fx.direction[0], fx.direction[1], fx.direction[2], fx.spread,
                fx.speed[0], fx.speed[1], fx.life_s[0], fx.life_s[1],
                fx.gravity, fx.drag, fx.wind, fx.turbulence,
                fx.size_m[0], fx.size_m[1], fx.streak_s, fx.glow,
                fx.color[0][0], fx.color[0][1], fx.color[0][2], fx.color[0][3],
                fx.color[1][0], fx.color[1][1], fx.color[1][2], fx.color[1][3],
                fx.color[2][0], fx.color[2][1], fx.color[2][2], fx.color[2][3],
                meets, keeps, snap, fx.flat as u8 as f32,
                fx.lit, fx.floats as u8 as f32, fx.snap_reach_m, fx.collide_m,
                fx.color_mid_at.clamp(0.01, 0.99), fx.ring as u8 as f32, shallow, fx.needs_sun,
                fx.gusts, fx.swash[0], fx.swash[1], fx.flutter_hz,
                hit[0], hit[1], end[0], end[1],
                fx.near_m, fx.lace, fx.clear_s, fx.rest_s,
                fx.through_foliage as u8 as f32, fx.backdrop_m, fx.soft as u8 as f32, 0.0,
            ];
            table[i * EFFECT_FLOATS..(i + 1) * EFFECT_FLOATS].copy_from_slice(&row);
        }
        self.effect_table
            .mapped_slice_mut()
            .context("particle effects not mapped")?[..table.len() * 4]
            .copy_from_slice(bytemuck::cast_slice(&table));

        // who asks for how many
        sim.owed.resize(effects.emitters.len(), 0.0);
        sim.begun.resize(effects.emitters.len(), false);
        sim.next_burst.resize(effects.emitters.len(), 0.0);
        sim.out_since.resize(effects.emitters.len(), None);
        let (entries, spawn) = (&mut sim.entries, &mut sim.spawn);
        entries.clear();
        spawn.clear();
        let seed = (time_s * 1000.0) as u32;
        let mut ask = |effect: usize, pos: [f64; 3], scale: f32, n: u32| {
            if n == 0 || entries.len() == MAX_ENTRIES {
                return;
            }
            let rel: [f32; 3] = std::array::from_fn(|a| (pos[a] - want[a]) as f32);
            let entry = entries.len() as u32;
            entries.push(([rel[0], rel[1], rel[2], scale], [effect as u32, seed.wrapping_add(entry * 977), 0, 0]));
            let room = (MAX_SPAWN - spawn.len()) as u32;
            spawn.extend(std::iter::repeat(entry).take(n.min(room) as usize));
        };
        for (k, em) in effects.emitters.iter().enumerate() {
            let Some(fx) = fxs.get(em.effect) else {
                continue;
            };
            let pos = em.place(cam_pos);
            let far2: f64 = (0..3).map(|a| (pos[a] - cam_pos[a]).powi(2)).sum();
            // An emitter that goes with the camera is for what is about
            // whoever stands or walks in the world: it does nothing for a
            // camera with nothing of the world within its reach (what it
            // would put on the ground far below could not be seen).
            let reach = match fx.snap {
                Snap::None => {
                    em.scale
                        * match fx.shape {
                            EmitShape::Point => 0.0,
                            EmitShape::Sphere(r) | EmitShape::Disc(r) => r,
                            EmitShape::Box(h) => h[0].max(h[1]).max(h[2]),
                        }
                }
                _ => fx.snap_reach_m - em.ride_m,
            };
            let aloft = em.follow_m > 0.0 && clearance_m > reach;
            if aloft || far2 > (fx.range_m as f64).powi(2) {
                // out of reach: it does nothing, and owes nothing
                sim.owed[k] = 0.0;
                sim.out_since[k].get_or_insert(time_s);
                continue;
            }
            // Back in reach. It begins anew - its burst with it - only if
            // it was away longer than its particles last: one that was out
            // of reach for a moment (a camera at the very edge of it goes
            // in and out frame by frame) carries on. (It used to begin
            // anew every time, and a burst of 1800 every other frame fills
            // the ring with particles that each ask a ray a frame.)
            if let Some(since) = sim.out_since[k].take() {
                if time_s < since || time_s - since > fx.life_s[0].max(fx.life_s[1]) as f64 {
                    sim.begun[k] = false;
                }
            }
            let mut n = 0;
            if !sim.begun[k] {
                sim.begun[k] = true;
                sim.next_burst[k] = time_s;
            }
            if fx.burst > 0 && time_s >= sim.next_burst[k] {
                n += (fx.burst as f32 * em.scale).round() as u32;
                sim.next_burst[k] = if fx.burst_every_s > 0.0 {
                    time_s + fx.burst_every_s as f64
                } else {
                    f64::MAX
                };
            }
            sim.owed[k] += fx.rate * em.scale * dt as f32;
            let whole = sim.owed[k].floor();
            sim.owed[k] -= whole;
            if leavers[em.effect] && n + whole as u32 > 0 {
                sim.last_leaver = time_s;
            }
            ask(em.effect, pos, em.scale, n + whole as u32);
        }
        for (effect, pos, scale) in sim.bursts.drain(..) {
            if let Some(fx) = fxs.get(effect) {
                let n = fx.burst as f32 * scale + fx.rate * scale * dt as f32;
                if leavers[effect] {
                    sim.last_leaver = time_s;
                }
                ask(effect, pos, scale, n.round() as u32);
            }
        }
        let attempts = spawn.len() as u32;
        let state = self.sim_state.mapped_slice().context("particle ring not mapped")?;
        let at = STATE_REPORT + parity * 4;
        let reported = u32::from_ne_bytes(state[at..at + 4].try_into().unwrap());
        // (the reports come two frames late: a margin of time for that)
        let longest = longest as f64 + 0.25f64.max(4.0 * passed.max(0.0));
        // (room for what particles leave, while any that can may be alive)
        if sim.last_leaver > time_s {
            sim.last_leaver = time_s;
        }
        let subs = time_s - sim.last_leaver <= longest;
        let window = sim.ring.window(reported, attempts, time_s, longest, subs);
        if sim.frames % 500 == 0 && std::env::var_os("LV_PARTICLE_LOG").is_some() {
            // (diagnostic: how the ring is doing)
            log::info!(
                "particles: {} begun in all, {} asked to begin this frame, {} places may hold a live one",
                sim.ring.known,
                attempts,
                window
            );
        }
        let step = SimStep { window, spawned: attempts };
        if window == 0 {
            return Ok(step);
        }

        // the frame's orders (SimFrame)
        let mut frame = [0u8; 64 + MAX_ENTRIES * 32];
        let cam_rel: [f32; 3] = std::array::from_fn(|a| (cam_pos[a] - want[a]) as f32);
        // (The origin is said as the place of the world it is, in whole
        // voxels - a multiple of 256 m is one - and in 32 bits: the
        // shaders want it from the corner of the tree they walk, and
        // take that off themselves, from the corner the frame is drawn
        // with (particle_common.glsl, simOrigin). This frame's orders
        // are made before it is known whether a window moves in it.)
        let origin_vox = want.map(|w| f32::from_bits((w / crate::VOXEL_SIZE_M as f64).round() as i64 as i32 as u32));
        let head_f: [f32; 12] = [
            shift[0], shift[1], shift[2], dt as f32,
            cam_rel[0], cam_rel[1], cam_rel[2], (time_s % 4096.0) as f32,
            origin_vox[0], origin_vox[1], origin_vox[2], wind_speed,
        ];
        frame[..48].copy_from_slice(bytemuck::cast_slice(&head_f));
        let win: [u32; 4] = [window, attempts, POOL - 1, sim.frames];
        frame[48..64].copy_from_slice(bytemuck::cast_slice(&win));
        for (i, (pos, ids)) in entries.iter().enumerate() {
            let o = 64 + i * 32;
            frame[o..o + 16].copy_from_slice(bytemuck::cast_slice(pos));
            frame[o + 16..o + 32].copy_from_slice(bytemuck::cast_slice(ids));
        }
        let out = self.sim_frames.mapped_slice_mut().context("particle sim not mapped")?;
        let base = parity * SIM_FRAME_BYTES;
        out[base..base + frame.len()].copy_from_slice(&frame);
        let sp: &[u8] = bytemuck::cast_slice(spawn);
        out[base + frame.len()..base + frame.len() + sp.len()].copy_from_slice(sp);
        Ok(step)
    }

    /// Record what the frame's particles ask of the world: the simulated
    /// ones begun and moved (`psim.comp`), and where this frame's share of
    /// the falling ones land (`landing.comp`). Compute work, to be
    /// recorded where the trace renderer says its rays are sent out
    /// (`TraceRenderer::record_beside`) and not after the frame: what it
    /// costs is the time its longest chain of rays takes, and beside the
    /// trace pass that time is not waited for. `frame_set`: the trace
    /// renderer's set for the frame of `parity`; `frame`: a count of
    /// frames.
    pub fn record_sim(
        &self,
        d: &ash::Device,
        cb: vk::CommandBuffer,
        frame_set: vk::DescriptorSet,
        parity: usize,
        frame: u64,
        particles: &ParticleFrame,
    ) {
        if particles.is_empty() {
            return;
        }
        let draws = &particles.draws[..particles.draws.len().min(MAX_DRAWS)];
        let sim = particles.sim;
        let base = (parity * MAX_DRAWS) as u32;
        unsafe {
            let sets = [frame_set, self.set];
            if sim.window > 0 {
                d.cmd_bind_pipeline(cb, vk::PipelineBindPoint::COMPUTE, self.sim_pipeline);
                d.cmd_bind_descriptor_sets(cb, vk::PipelineBindPoint::COMPUTE, self.layout, 0, &sets, &[]);
                let dispatch = |mode: u32, n: u32| {
                    let pass: [u32; 4] = [mode, parity as u32, 0, 0];
                    d.cmd_push_constants(cb, self.layout, STAGES, 0, bytemuck::cast_slice(&pass));
                    d.cmd_dispatch(cb, n.div_ceil(64), 1, 1);
                };
                // How far the ring has been filled is noted (mode 3, one
                // work group) - and only then do the new begin and the
                // old move on, in no order: neither touches what the
                // other does, and nothing waits between them.
                dispatch(3, 1);
                let noted = [vk::MemoryBarrier2::default()
                    .src_stage_mask(vk::PipelineStageFlags2::COMPUTE_SHADER)
                    .src_access_mask(vk::AccessFlags2::SHADER_WRITE)
                    .dst_stage_mask(vk::PipelineStageFlags2::COMPUTE_SHADER)
                    .dst_access_mask(vk::AccessFlags2::SHADER_READ | vk::AccessFlags2::SHADER_WRITE)];
                d.cmd_pipeline_barrier2(cb, &vk::DependencyInfo::default().memory_barriers(&noted));
                if sim.spawned > 0 {
                    dispatch(0, sim.spawned);
                }
                dispatch(1, sim.window);
            }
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
        }
    }

    /// Draw the frame's particles onto `target`, which is in the layout
    /// COLOR_ATTACHMENT_OPTIMAL and shows the frame whose depths
    /// `frame_set` (the trace renderer's set for the frame of `parity`)
    /// holds - on the part `area` of it, where the frame is shown (all of
    /// it, or less: a frame shown in a window of another shape keeps its
    /// own). `record_sim` has been recorded for the frame. `gas_set`:
    /// the gases' picture of the frame (`GasRenderer::set`).
    #[allow(clippy::too_many_arguments)]
    pub fn record(
        &self,
        d: &ash::Device,
        cb: vk::CommandBuffer,
        frame_set: vk::DescriptorSet,
        gas_set: vk::DescriptorSet,
        parity: usize,
        target: vk::ImageView,
        area: vk::Rect2D,
        particles: &ParticleFrame,
    ) {
        if particles.is_empty() {
            return;
        }
        let draws = &particles.draws[..particles.draws.len().min(MAX_DRAWS)];
        let sim = particles.sim;
        let base = (parity * MAX_DRAWS) as u32;
        let extent = area.extent;
        unsafe {
            let sets = [frame_set, self.set, gas_set];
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
                    x: area.offset.x as f32,
                    y: area.offset.y as f32,
                    width: extent.width as f32,
                    height: extent.height as f32,
                    min_depth: 0.0,
                    max_depth: 1.0,
                }],
            );
            d.cmd_set_scissor(cb, 0, &[area]);
            d.cmd_bind_pipeline(cb, vk::PipelineBindPoint::GRAPHICS, self.pipeline);
            d.cmd_bind_descriptor_sets(cb, vk::PipelineBindPoint::GRAPHICS, self.layout, 0, &sets, &[]);
            let size = [
                extent.width as f32,
                extent.height as f32,
                area.offset.x as f32,
                area.offset.y as f32,
            ];
            for (index, dr) in (base..).zip(draws) {
                let first = dr.params.cell[3] as u32;
                // (splashes under the particles that make them)
                for mode in [1u32, 0] {
                    if mode == 1 && !dr.splashes {
                        continue;
                    }
                    let mut pass = [0u8; 24];
                    pass[..4].copy_from_slice(&index.to_ne_bytes());
                    pass[4..8].copy_from_slice(&mode.to_ne_bytes());
                    pass[8..].copy_from_slice(bytemuck::cast_slice(&size));
                    d.cmd_push_constants(cb, self.layout, STAGES, 0, &pass);
                    d.cmd_draw(cb, 4, dr.instances, 0, first);
                }
            }
            if sim.window > 0 {
                // the simulated ones (mode 2; which frame's orders they
                // are under goes where a draw's number does)
                let mut pass = [0u8; 24];
                pass[..4].copy_from_slice(&(parity as u32).to_ne_bytes());
                pass[4..8].copy_from_slice(&2u32.to_ne_bytes());
                pass[8..].copy_from_slice(bytemuck::cast_slice(&size));
                d.cmd_push_constants(cb, self.layout, STAGES, 0, &pass);
                d.cmd_draw(cb, 4, sim.window, 0, 0);
            }
            d.cmd_end_rendering(cb);
        }
    }

    pub fn destroy(self, gpu: &mut Gpu) {
        unsafe {
            gpu.device.destroy_pipeline(self.pipeline, None);
            gpu.device.destroy_pipeline(self.landing_pipeline, None);
            gpu.device.destroy_pipeline(self.sim_pipeline, None);
            gpu.device.destroy_pipeline_layout(self.layout, None);
            gpu.device.destroy_descriptor_pool(self.pool, None);
            gpu.device.destroy_descriptor_set_layout(self.set_layout, None);
        }
        gpu.destroy_buffer(self.draws);
        gpu.destroy_buffer(self.landings);
        gpu.destroy_buffer(self.pool_buf);
        gpu.destroy_buffer(self.effect_table);
        gpu.destroy_buffer(self.sim_frames);
        gpu.destroy_buffer(self.sim_state);
    }
}

#[cfg(test)]
mod ring_tests {
    use super::*;

    #[test]
    fn nothing_begun_nothing_alive() {
        let mut r = Ring::default();
        for f in 0..10 {
            assert_eq!(r.window(0, 0, f as f64 * 0.01, 5.0, true), 0);
        }
    }

    #[test]
    fn covers_what_was_asked_until_it_is_dead() {
        let mut r = Ring::default();
        // 100 asked to begin at t = 0; the report follows two frames on
        assert_eq!(r.window(0, 100, 0.0, 5.0, false), 100);
        assert_eq!(r.window(0, 0, 0.01, 5.0, false), 100);
        assert_eq!(r.window(100, 0, 0.02, 5.0, false), 200);
        // (asked and reported are both counted until the asking is three
        // frames old: never too few)
        assert_eq!(r.window(100, 0, 0.03, 5.0, false), 100);
        assert_eq!(r.window(100, 0, 4.9, 5.0, false), 100);
        // the longest life after the report was read, none can be alive
        assert_eq!(r.window(100, 0, 5.03, 5.0, false), 0);
    }

    #[test]
    fn fewer_begun_than_asked_is_what_is_kept() {
        let mut r = Ring::default();
        // 1000 asked, 40 found a place to begin
        r.window(0, 1000, 0.0, 5.0, false);
        r.window(0, 0, 0.01, 5.0, false);
        r.window(40, 0, 0.02, 5.0, false);
        r.window(40, 0, 0.03, 5.0, false);
        assert_eq!(r.window(40, 0, 0.04, 5.0, false), 40);
    }

    #[test]
    fn room_for_what_particles_leave() {
        let mut r = Ring::default();
        assert_eq!(r.window(0, 10, 0.0, 5.0, true), 10 + 3 * SUB_CAP);
        // and never the whole ring: what is left this frame is put past it
        assert_eq!(r.window(0, 8192, 0.01, 5.0, true).max(POOL - SUB_CAP), POOL - SUB_CAP);
        let mut full = Ring::default();
        full.window(0, 0, 0.0, 5.0, true);
        assert_eq!(full.window(POOL * 3, 0, 0.01, 5.0, true), POOL - SUB_CAP);
    }

    #[test]
    fn the_count_may_wrap_and_time_go_back() {
        let mut r = Ring::default();
        r.known = u32::MAX - 10;
        r.window(u32::MAX - 10, 0, 100.0, 5.0, false);
        r.window(u32::MAX - 10, 30, 100.01, 5.0, false);
        r.window(u32::MAX - 10, 0, 100.02, 5.0, false);
        assert_eq!(r.window(19, 0, 100.03, 5.0, false), 60);
        assert_eq!(r.window(19, 0, 100.05, 5.0, false), 30);
        // time restarts: what was alive is still covered ...
        assert_eq!(r.window(19, 0, 1.0, 5.0, false), 30);
        // ... until it has lasted its life from then
        assert_eq!(r.window(19, 0, 6.1, 5.0, false), 0);
    }
}

impl ParticleRenderer {
    /// Move each surviving emitter's timers and fractional particle count to
    /// its index in the replacement list. New emitters start with fresh state.
    pub fn remap_emitters(&mut self, old_to_new: &[Option<usize>], new_len: usize) -> Result<()> {
        self.sim.remap_emitters(old_to_new, new_len)
    }
}

impl Sim {
    /// What is kept for each emitter - the part of a particle it is
    /// owed, whether it has begun, when its next burst is due, since
    /// when it has been out of reach - goes with the emitter to its new
    /// place in the list.
    fn remap_emitters(&mut self, old_to_new: &[Option<usize>], new_len: usize) -> Result<()> {
        let mut used = vec![false; new_len];
        for &to in old_to_new.iter().flatten() {
            let slot = used.get_mut(to).context("emitter destination is outside the new list")?;
            anyhow::ensure!(!*slot, "two emitters map to destination {to}");
            *slot = true;
        }
        // (a place no emitter of the old list has come to is a new
        // emitter's: nothing owed, not begun - as a list grown by one
        // has it)
        let (mut owed, mut begun, mut next_burst, mut out_since) =
            (vec![0.0; new_len], vec![false; new_len], vec![0.0; new_len], vec![None; new_len]);
        for (from, to) in old_to_new.iter().enumerate() {
            let Some(to) = *to else { continue };
            // (an emitter that no frame has yet been worked out for has
            // nothing kept)
            if from < self.owed.len() {
                owed[to] = self.owed[from];
                begun[to] = self.begun[from];
                next_burst[to] = self.next_burst[from];
                out_since[to] = self.out_since[from];
            }
        }
        (self.owed, self.begun, self.next_burst, self.out_since) = (owed, begun, next_burst, out_since);
        Ok(())
    }
}

#[cfg(test)]
mod remap_tests {
    use super::*;

    fn sim() -> Sim {
        Sim {
            ring: Ring::default(),
            owed: vec![0.25, 0.5, 0.75],
            begun: vec![true, true, false],
            next_burst: vec![1.0, f64::MAX, 0.0],
            out_since: vec![None, None, Some(2.0)],
            origin: None,
            last_time: None,
            last_leaver: f64::NEG_INFINITY,
            frames: 0,
            ..Sim::default()
        }
    }

    #[test]
    fn named_bursts_respect_range_and_the_per_frame_budget() {
        let mut s = Sim::default();
        let mut fx = Effects::default();
        fx.particle_effects.push(crate::effects::ParticleEffect {
            name: "mist".into(), range_m: 5.0, ..Default::default()
        });
        let eye = [1.0e9, 10.0, 0.0];
        let at = [eye[0] + 3.0, 14.0, 0.0];
        assert!(!s.named(&fx, "missing", at, eye, 1.0));
        assert!(!s.named(&fx, "mist", at, [0.0; 3], 1.0));
        assert!(!s.named(&fx, "mist", at, eye, f32::NAN));
        assert!(!s.named(&fx, "mist", at, eye, 0.0));
        assert!(!s.named(&fx, "mist", [f64::NAN; 3], eye, 1.0));
        for _ in 0..MAX_ENTRIES {
            assert!(s.named(&fx, "mist", at, eye, 2.0));
        }
        assert!(!s.named(&fx, "mist", at, eye, 1.0));
        assert_eq!(s.bursts.len(), MAX_ENTRIES);
        assert_eq!(s.bursts[0], (0, at, 2.0));
    }

    fn kept(s: &Sim) -> Vec<(f32, bool, f64, Option<f64>)> {
        (0..s.owed.len()).map(|k| (s.owed[k], s.begun[k], s.next_burst[k], s.out_since[k])).collect()
    }

    #[test]
    fn what_an_emitter_is_in_the_middle_of_goes_with_it() {
        let was = kept(&sim());
        // the first of three taken out: the other two keep what was theirs
        let mut s = sim();
        s.remap_emitters(&[None, Some(0), Some(1)], 2).unwrap();
        assert_eq!(kept(&s), [was[1], was[2]]);
        // (left as the list's places are, the second would have had the
        // first's: begun, and a burst due that it had let off long ago)
        assert_ne!(was[0], was[1]);
        // one put in at the front, and two changing places behind it: the
        // new one has nothing kept, as an emitter a list has grown by
        let mut s = sim();
        s.remap_emitters(&[Some(1), Some(3), Some(2)], 4).unwrap();
        assert_eq!(kept(&s), [(0.0, false, 0.0, None), was[0], was[2], was[1]]);
        // none left
        let mut s = sim();
        s.remap_emitters(&[None, None, None], 0).unwrap();
        assert!(kept(&s).is_empty());
        // told of more emitters than any frame has been worked out for
        let mut s = sim();
        s.remap_emitters(&[Some(1), Some(0), Some(2), Some(4), None], 5).unwrap();
        assert_eq!(kept(&s), [was[1], was[0], was[2], (0.0, false, 0.0, None), (0.0, false, 0.0, None)]);
        // An edit in an editor preview only changes the particle state of
        // the targeted viewport. Two edits before the next frame compose.
        let mut preview = sim();
        let mut play = sim();
        preview.remap_emitters(&[None, Some(0), Some(1)], 2).unwrap();
        play.remap_emitters(&[Some(2), Some(1), Some(0)], 3).unwrap();
        preview.remap_emitters(&[Some(1), Some(0)], 2).unwrap();
        assert_eq!(kept(&preview), [was[2], was[1]]);
        assert_eq!(kept(&play), [was[2], was[1], was[0]]);
        for invalid in [[Some(0), Some(0)], [Some(usize::MAX), None]] {
            assert!(preview.remap_emitters(&invalid, 2).is_err());
            assert_eq!(kept(&preview), [was[2], was[1]]);
        }
    }
}
