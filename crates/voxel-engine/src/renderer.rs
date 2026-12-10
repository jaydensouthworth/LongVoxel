//! Trace renderer: beam pre-pass, primary trace into a G-buffer,
//! lighting-cache update, deferred shading, temporal resolve.
//! Headless readback and the windowed viewer both wrap this.
//!
//! Bindings (one layout, one set per frame parity):
//!  0 colour out (rgba16f)   1 nodes             2 material bytes
//!  3 beam depths            4 node normals      5 depth out
//!  6 colour history         7 depth history     8 G-buffer (rgba32ui)
//!  9 material table        10 lighting cache   11 shaded colour of each
//! 12 frame uniforms        13 lighting requests    pattern ray (rgba16f)
//! 14 shaded colour of the rays traced out of turn (rgba16f)
//! 15 min-depth pyramid of the previous frame   16 scheduled ray list
//! 17 sticky near depth out   18 sticky near depth history
//! 24 when each pixel was last traced, and what it mirrors (r16f)
//! 27 depth of each pattern ray (r32f)

use crate::atmosphere::{sky_terms, Environment};
use crate::gpu::{Buffer, Gpu, Image};
use crate::material::MaterialRegistry;
use crate::types::{FrameParams, FrameSetup};
use anyhow::{Context as _, Result};
use ash::vk;
use gpu_allocator::MemoryLocation;

/// Lighting-cache capacity in texels (must match LC_SLOTS_LOG2 in
/// lightcache.glsl).
const LC_SLOTS: u64 = 1 << 24;
/// Lighting requests the queue can hold; the per-frame budget is a
/// runtime setting below this.
const REQ_CAPACITY: u32 = 1 << 19;
const REQ_STRIDE: u64 = 48;
const REQ_HEADER: u64 = 16;
/// Per-parity slot in the frame-uniform buffer (>= any device's
/// minUniformBufferOffsetAlignment).
const UBO_SLOT: u64 = 4096;
// (the frame's parameters fit in it: they outgrew 1024 once, and that was
// a write past the buffer's end)
const _: () = assert!(std::mem::size_of::<FrameParams>() as u64 <= UBO_SLOT);
const TIMESTAMPS: u32 = 19;
/// Levels of the min-depth pyramid (2 px .. 256 px blocks); must match
/// PYR_LEVELS in depthpyr.glsl.
const PYR_LEVELS: u32 = 8;
/// Frames a tile's rays go unaccelerated once the camera has come to
/// rest: one full jitter cycle, after which the near-depth history holds
/// everything each of its pixels can ever return (must cover the
/// 16-frame cycle, and stay below NEAR_HOLD in frame.glsl). The tiles
/// take it in turns, an eighth of them at a time (raystart.glsl).
const REST_WARMUP: u32 = 18;
/// Slots of the table of cells seen too coarse (SEEN_SLOTS in trace.comp).
const SEEN_SLOTS: usize = 1 << 15;
/// Most pixels that can be traced out of turn in one frame (HOLE_CAP in
/// frame.glsl).
const HOLE_CAP: u32 = 1 << 18;
/// How many places of the holes' list are walked with the pattern's rays
/// (HOLES_WITH in frame.glsl).
const HOLES_WITH: u32 = 16384;
/// The same with one pixel of every 2x2 traced per frame (a 32-frame
/// cycle; NEAR_HOLD is 40 there).
const REST_WARMUP_QUARTER: u32 = 34;
/// Frames the temporal start stays off after the camera leaves the water.
const DRY_WARMUP: u32 = 20;
/// ... and with one pixel of every other 2x2 (a 64-frame cycle).
const REST_WARMUP_EIGHTH: u32 = 66;
/// ... and with one pixel of one 2x2 in four (a 128-frame cycle).
const REST_WARMUP_SIXTEENTH: u32 = 130;

pub const COLOR_SUBRANGE: vk::ImageSubresourceRange = vk::ImageSubresourceRange {
    aspect_mask: vk::ImageAspectFlags::COLOR,
    base_mip_level: 0,
    level_count: 1,
    base_array_layer: 0,
    layer_count: 1,
};

/// The world as the shaders need to know it.
#[derive(Clone, Copy, Debug)]
pub struct WorldInfo {
    /// Near tree root size in voxels.
    pub root_size_vox: f32,
    /// Far tree: root index (bit-cast), near-origin offset in far units,
    /// far/near voxel scale, enabled.
    pub far: [f32; 4],
    /// Height of the highest near-tree content, voxels.
    pub near_top_vox: f32,
    /// Height of the highest far-tree content, far units.
    pub far_top: f32,
}

/// GPU milliseconds per pass for one frame.
#[derive(Clone, Copy, Debug, Default)]
pub struct PassTimes {
    pub pyramid: f64,
    pub beam: f64,
    pub schedule: f64,
    pub trace: f64,
    pub light: f64,
    pub shade: f64,
    pub resolve: f64,
    /// What is drawn over the frame once it is resolved (bodies, gases,
    /// particles).
    pub effects: f64,
    /// The parts of `effects` that come first, for whoever drew them to
    /// have said where each ends (`timed_effects`): as `gas::OverFrame`
    /// draws, the gases' picture, the bodies, the gases laid over the
    /// frame - and the rest of `effects` is the particles.
    pub effects_parts: [f64; 3],
    /// The parts of `trace`, for diagnosis: the list of holes; what runs
    /// beside the rays; the walk of the pattern's rays; the holes' rays
    /// and the walks of tiles that sway; the rays water mirrors (and the
    /// copy of what was seen too coarse). (`sheet` lies between the last
    /// two.)
    pub trace_parts: [f64; 5],
    /// Liquid lying in sheets laid into what the rays found (sheet.comp):
    /// a part of `trace` too, and nothing with no sheet in the world. (It
    /// was counted with the holes' rays, and could be had only as the
    /// difference of two runs.)
    pub sheet: f64,
    /// What the frame does before its first pass (resets, clears): not a
    /// pass, and not in `total`.
    pub setup: f64,
    /// Between the last pass and what is drawn over the frame: in the
    /// viewer, the frame's copy to the image it is shown in. Not in
    /// `total`.
    pub copy: f64,
}

impl PassTimes {
    pub fn total(&self) -> f64 {
        self.pyramid
            + self.beam
            + self.schedule
            + self.trace
            + self.light
            + self.shade
            + self.resolve
            + self.effects
    }
}

pub struct TraceRenderer {
    pub width: u32,
    pub height: u32,
    pub beam_grid: (u32, u32),
    color: [Image; 2],
    t_img: [Image; 2],
    t_near: [Image; 2],
    /// Colours of the pattern's rays, laid out as the G-buffer is.
    ray_color: Image,
    /// Depths of the pattern's rays, laid out the same way.
    ray_t: Image,
    /// Colours of the rays traced out of turn, at their pixels.
    shaded: Image,
    /// Per pixel: the frame it was last traced in, and its mirror code.
    stamp: Image,
    gbuf: Image,
    /// What a pixel of water mirrors, as the ray sent up off its surface
    /// found it (mirror.comp): the G-buffer's like, for the image.
    gbuf_mirror: Image,
    /// How far the ray up off each pixel's water has been walked without
    /// meeting anything, where its walk ran out of turns before it was
    /// done (metres from the surface; 0: it is done). See mirror.glsl.
    mirror_far: Image,
    /// The rays that met a mirroring surface, listed each frame for the
    /// pass that sends a ray up off it for each (mirror.glsl).
    mirror_buf: Buffer,
    mirror_list_pipeline: vk::Pipeline,
    sheet_pipeline: vk::Pipeline,
    sheet_top: Image,
    sheet_map: Image,
    sheets: crate::types::SheetParams,
    mirror_pipeline: vk::Pipeline,
    beam_buf: Buffer,
    frame_ubo: Buffer,
    materials_buf: Option<Buffer>,
    lc_buf: Buffer,
    req_buf: Buffer,
    pyr_buf: Buffer,
    ray_buf: Buffer,
    holes: [Buffer; 2],
    hole_args: Buffer,
    tile_lists: Buffer,
    holes_pipeline: vk::Pipeline,
    t_hold: Image,
    hold_pipeline: vk::Pipeline,
    dset_layout: vk::DescriptorSetLayout,
    dpool: vk::DescriptorPool,
    history_sampler: vk::Sampler,
    volume_sampler: vk::Sampler,
    /// The scene's clouds (see `set_effects`): what the shaders are told
    /// of them, and the volume they march through.
    clouds: crate::types::CloudParams,
    cloud_volume: Image,
    /// The cells of the puffs of gas, side by side (gas.rs), the sampler
    /// that reads them smoothly, and this frame's puffs.
    gas_volume: Image,
    gas_smooth: vk::Sampler,
    gases: crate::types::GasParams,
    /// ... and its wind.
    wind: Option<crate::effects::Wind>,
    /// (how many, and each as the shaders take it)
    wind_zones: (usize, [[f32; 4]; 2]),
    dsets: [vk::DescriptorSet; 2],
    pipeline_layout: vk::PipelineLayout,
    pyr_pipeline: vk::Pipeline,
    beam_pipeline: vk::Pipeline,
    schedule_pipeline: vk::Pipeline,
    trace_pipeline: vk::Pipeline,
    trace_stats_pipeline: vk::Pipeline,
    /// The trace pass again, with the walk that moves voxels that sway:
    /// for the tiles whose rays can come to such.
    trace_sway_pipeline: vk::Pipeline,
    stats_buf: Buffer,
    /// The cells rays met that are too coarse where they are seen (see
    /// `take_seen`), and each parity's frame's copy of them.
    seen_buf: Buffer,
    seen_read: [Buffer; 2],
    light_pipeline: vk::Pipeline,
    shade_pipeline: vk::Pipeline,
    resolve_pipeline: vk::Pipeline,
    query_pools: [vk::QueryPool; 2],
    initialized: bool,
    frame_index: u64,
    last_parity: usize,
    prev_cam: Option<[[f32; 4]; 4]>,
    /// The scene's clock at the last frame (seconds): what moves with the
    /// wind is weighed, in the resolve, by how far it moved since.
    prev_time_s: Option<f64>,
    /// How much of the image the last frame traced (see `trace_mode`), and
    /// for how many frames running: the cells of the traced grid mean the
    /// same pixels from one frame to the next only while it stays.
    prev_mode: (u32, u32),
    /// (diagnostic: LV_NO_MIRROR_HINT has every ray up off water walked
    /// from the water)
    mirror_hints: bool,
    rest_frames: u32,
    /// Frames since the camera was last inside transparent matter.
    dry_frames: u32,
    /// Frames recorded with the eye reported under water, and frames
    /// recorded without the temporal start (rays from the eye itself):
    /// for whoever measures to say.
    pub wet_frames: u64,
    pub unstarted_frames: u64,
    /// The world's buffers were edited since the last frame.
    world_dirty: bool,
    /// Boxes of the world just changed (voxels), and the frames each is
    /// still to be told of to the shaders (see `note_changed_box`).
    hot: Vec<([f32; 3], [f32; 3], u32)>,
    world: WorldInfo,
    env: Environment,
    /// Refinement samples per frame the lighting cache aims for. Texels
    /// with nothing to show are always traced on top of this.
    ///
    /// (What the lighting pass costs is not their number. At 300 m/s it
    /// takes 0.47 ms where it takes 0.13 on the benchmark flight, and
    /// still 0.46 with no more than 65,536 samples a frame allowed in all,
    /// 0.20 with 16,384: it is as long as its longest ray, and in fast
    /// flight texels far off are new too, whose rays to the sun run
    /// hundreds of turns - up to the 640 `traceOcc` allows - where in
    /// slow flight they have long had their samples. 2026-12-08.)
    pub light_budget: u32,
    /// Samples a face texel accumulates before it is left alone.
    pub light_samples: u32,
}

/// The resolve pass's work groups: wide and flat. In flight the stage
/// takes 0.54 ms with 32x4, 64x2 or 128x1, 0.56-0.58 with 32x8 and 16x8,
/// 0.60 and more with 16x16 or larger - and 0.91 with 8x4. (The shapes of
/// the hold and shade passes make no difference that can be measured.)
const RESOLVE_GROUP: (u32, u32) = (32, 4);

/// Diagnostic: the camera's coming to rest as it used to be handled.
fn rest_at_once() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| std::env::var_os("LV_REST_AT_ONCE").is_some())
}

/// A number for shader experiments (`pc.atmo.w`), from `LV_KNOB`: lets
/// variants of a pass be compared without rebuilding. 0 when unset.
fn experiment_knob() -> f32 {
    static KNOB: std::sync::OnceLock<f32> = std::sync::OnceLock::new();
    *KNOB.get_or_init(|| {
        std::env::var("LV_KNOB")
            .ok()
            .and_then(|v| v.parse().ok())
            .unwrap_or(0.0)
    })
}

impl TraceRenderer {
    pub fn new(gpu: &mut Gpu, width: u32, height: u32) -> Result<Self> {
        unsafe {
            // (sampled: the resolve pass reads its history through a filter)
            let color_usage = vk::ImageUsageFlags::STORAGE
                | vk::ImageUsageFlags::SAMPLED
                | vk::ImageUsageFlags::TRANSFER_SRC
                | vk::ImageUsageFlags::TRANSFER_DST;
            let hdr = vk::Format::R16G16B16A16_SFLOAT;
            let color = [
                gpu.create_storage_image("color-a", width, height, hdr, color_usage)?,
                gpu.create_storage_image("color-b", width, height, hdr, color_usage)?,
            ];
            let t_usage = vk::ImageUsageFlags::STORAGE | vk::ImageUsageFlags::TRANSFER_DST;
            let t_img = [
                gpu.create_storage_image("t-a", width, height, vk::Format::R32_SFLOAT, t_usage)?,
                gpu.create_storage_image("t-b", width, height, vk::Format::R32_SFLOAT, t_usage)?,
            ];
            let t_near = [
                gpu.create_storage_image("near-a", width, height, vk::Format::R32_SFLOAT, t_usage)?,
                gpu.create_storage_image("near-b", width, height, vk::Format::R32_SFLOAT, t_usage)?,
            ];
            let shaded = gpu.create_storage_image("shaded", width, height, hdr, t_usage)?;
            let ray_color = gpu.create_storage_image("ray-colour", width, height, hdr, t_usage)?;
            let ray_t =
                gpu.create_storage_image("ray-depth", width, height, vk::Format::R32_SFLOAT, t_usage)?;
            let stamp =
                gpu.create_storage_image("stamp", width, height, vk::Format::R16_SFLOAT, t_usage)?;
            // held near depths carried into this frame (depth bits | age)
            let t_hold =
                gpu.create_storage_image("near-hold", width, height, vk::Format::R32_UINT, t_usage)?;
            let gbuf = gpu.create_storage_image(
                "gbuffer",
                width,
                height,
                vk::Format::R32G32B32A32_UINT,
                t_usage,
            )?;
            let gbuf_mirror = gpu.create_storage_image(
                "gbuffer-mirror",
                width,
                height,
                vk::Format::R32G32_UINT,
                t_usage,
            )?;
            let mirror_far =
                gpu.create_storage_image("mirror-search", width, height, vk::Format::R32_SFLOAT, t_usage)?;
            // (liquid lying in sheets: its surface and its depth over each
            // cell of the tiles shown - sheet.rs)
            let sheet_top = gpu.create_storage_image(
                "sheet-top",
                crate::sheet::SHEET_TILE * crate::sheet::SHEET_ACROSS,
                crate::sheet::SHEET_TILE * crate::sheet::SHEET_DOWN,
                vk::Format::R16G16B16A16_UINT,
                t_usage,
            )?;
            // (... and which tile lies where about the eye)
            let sheet_map = gpu.create_storage_image(
                "sheet-map",
                crate::sheet::SHEET_MAP,
                crate::sheet::SHEET_MAP,
                vk::Format::R32G32B32A32_SFLOAT,
                t_usage,
            )?;
            let beam_grid = (width / 8 + 1, height / 8 + 1);
            let storage = vk::BufferUsageFlags::STORAGE_BUFFER;
            let beam_buf = gpu.create_buffer(
                "beam-t",
                (beam_grid.0 as u64) * (beam_grid.1 as u64) * 4,
                storage,
                MemoryLocation::GpuOnly,
            )?;
            let frame_ubo = gpu.create_buffer(
                "frame-uniforms",
                UBO_SLOT * 2,
                vk::BufferUsageFlags::UNIFORM_BUFFER,
                MemoryLocation::CpuToGpu,
            )?;
            // (64 bytes to a bucket of four slots: lightcache.glsl)
            let lc_buf = gpu.create_buffer(
                "light-cache",
                LC_SLOTS / 4 * 64,
                storage | vk::BufferUsageFlags::TRANSFER_DST,
                MemoryLocation::GpuOnly,
            )?;
            let req_buf = gpu.create_buffer(
                "light-requests",
                REQ_HEADER + REQ_CAPACITY as u64 * REQ_STRIDE,
                storage | vk::BufferUsageFlags::TRANSFER_DST,
                MemoryLocation::GpuOnly,
            )?;
            // (12 bytes for every ray a frame can trace - a pixel each, and
            // the holes - after a head of 32: the dispatches of the pass
            // over the two lists they are kept in)
            let mirror_buf = gpu.create_buffer(
                "mirror-rays",
                32 + (width as u64 * height as u64 + HOLE_CAP as u64) * 12,
                storage | vk::BufferUsageFlags::TRANSFER_DST | vk::BufferUsageFlags::INDIRECT_BUFFER,
                MemoryLocation::GpuOnly,
            )?;

            let pyr_texels: u64 = (1..=PYR_LEVELS)
                .map(|l| {
                    let b = 1u32 << l;
                    (width.div_ceil(b) as u64) * (height.div_ceil(b) as u64)
                })
                .sum();
            let pyr_buf = gpu.create_buffer(
                "depth-pyramid",
                pyr_texels * 2 * 4,
                storage,
                MemoryLocation::GpuOnly,
            )?;

            // one 16-byte entry per traced pixel, in 1024-ray tiles, then
            // the rays of pixels traced out of turn (holes)
            let ray_buf = gpu.create_buffer(
                "ray-list",
                // (twice over: the second copy is the sway pass's)
                ((width.div_ceil(32) as u64) * (height.div_ceil(32) as u64) * 1024
                    + HOLE_CAP as u64)
                    * 16
                    * 2,
                storage,
                MemoryLocation::GpuOnly,
            )?;
            // hole queues (one filled by this frame's resolve, the other
            // read by this frame's scheduler) and the dispatch sizes the
            // scheduler works out for the passes that follow
            let hole_usage = storage | vk::BufferUsageFlags::TRANSFER_DST;
            let holes = [
                gpu.create_buffer("holes-0", 16 + HOLE_CAP as u64 * 4, hole_usage, MemoryLocation::GpuOnly)?,
                gpu.create_buffer("holes-1", 16 + HOLE_CAP as u64 * 4, hole_usage, MemoryLocation::GpuOnly)?,
            ];
            let hole_args = gpu.create_buffer(
                "hole-dispatch",
                64,
                hole_usage | vk::BufferUsageFlags::INDIRECT_BUFFER,
                MemoryLocation::GpuOnly,
            )?;

            // what the trace pass's rays did (debug mode 2), read here
            let stats_buf = gpu.create_buffer(
                "trace-stats",
                512,
                storage,
                MemoryLocation::CpuToGpu,
            )?;

            // The cells rays met that are too coarse where they are seen
            // (trace.comp), and each frame's copy of them, read here.
            // (Written by the rays straight into memory the CPU can
            // read, the table cost every pass its speed: a frame of
            // 16 ms for one of 2.7.)
            let seen_buf = gpu.create_buffer(
                "seen-cells",
                (SEEN_SLOTS * 8) as u64,
                storage | vk::BufferUsageFlags::TRANSFER_SRC | vk::BufferUsageFlags::TRANSFER_DST,
                MemoryLocation::GpuOnly,
            )?;
            let seen_read = [0, 1].map(|_| {
                gpu.create_buffer(
                    "seen-cells-read",
                    (SEEN_SLOTS * 8) as u64,
                    vk::BufferUsageFlags::TRANSFER_DST,
                    MemoryLocation::GpuToCpu,
                )
            });
            let [seen_read0, seen_read1] = seen_read;
            let seen_read = [seen_read0?, seen_read1?];

            // (the particle shaders read the frame's parameters and depths
            // through the same set)
            let stages = vk::ShaderStageFlags::COMPUTE
                | vk::ShaderStageFlags::VERTEX
                | vk::ShaderStageFlags::FRAGMENT;
            let img_bindings = [0u32, 5, 6, 7, 8, 11, 14, 17, 18, 22, 24, 27, 34, 36, 37, 38];
            let buf_bindings = [1u32, 2, 3, 4, 9, 10, 13, 15, 16, 19, 20, 21, 23, 32, 33, 35];
            // which tiles of the ray list each of the trace pass's two
            // walks takes (raystart.glsl): two counts, two lists
            let tile_lists = gpu.create_buffer(
                "trace-tiles",
                // (counts; each tile's pass; what the plain pass's copy
                // of the list holds for each tile)
                16 + 3 * 4096 * 4,
                storage | vk::BufferUsageFlags::TRANSFER_DST,
                MemoryLocation::GpuOnly,
            )?;
            let mut bindings: Vec<vk::DescriptorSetLayoutBinding> = Vec::new();
            for &b in &img_bindings {
                bindings.push(
                    vk::DescriptorSetLayoutBinding::default()
                        .binding(b)
                        .descriptor_type(vk::DescriptorType::STORAGE_IMAGE)
                        .descriptor_count(1)
                        .stage_flags(stages),
                );
            }
            for &b in &buf_bindings {
                bindings.push(
                    vk::DescriptorSetLayoutBinding::default()
                        .binding(b)
                        .descriptor_type(vk::DescriptorType::STORAGE_BUFFER)
                        .descriptor_count(1)
                        .stage_flags(stages),
                );
            }
            // last frame's colour again, through a sampler (resolve.comp),
            // and the scene's clouds, a volume (weather.glsl)
            // ... and the puffs of gas, another (cell by cell, and smoothly)
            for b in [28u32, 31, 29, 30] {
                bindings.push(
                    vk::DescriptorSetLayoutBinding::default()
                        .binding(b)
                        .descriptor_type(vk::DescriptorType::COMBINED_IMAGE_SAMPLER)
                        .descriptor_count(1)
                        .stage_flags(stages),
                );
            }
            let volume_sampler = gpu.device.create_sampler(
                &vk::SamplerCreateInfo::default()
                    .mag_filter(vk::Filter::NEAREST)
                    .min_filter(vk::Filter::NEAREST)
                    .mipmap_mode(vk::SamplerMipmapMode::NEAREST)
                    .address_mode_u(vk::SamplerAddressMode::CLAMP_TO_EDGE)
                    .address_mode_v(vk::SamplerAddressMode::CLAMP_TO_EDGE)
                    .address_mode_w(vk::SamplerAddressMode::CLAMP_TO_EDGE),
                None,
            )?;
            // (no clouds until a scene gives some: one empty cell)
            let cloud_volume = gpu.create_volume_rgba8("clouds", [1, 1, 1], &[0, 0, 0, 0])?;
            // (the puffs of gas: their cells, none in any yet)
            let gas_dims = [
                crate::gas::GAS_GRID[0] * crate::gas::GAS_SLOTS as u32,
                crate::gas::GAS_GRID[1],
                crate::gas::GAS_GRID[2],
            ];
            let gas_volume = gpu.create_volume_rgba8(
                "gas",
                gas_dims,
                &vec![0u8; (gas_dims[0] * gas_dims[1] * gas_dims[2] * 4) as usize],
            )?;
            let gas_smooth = gpu.device.create_sampler(
                &vk::SamplerCreateInfo::default()
                    .mag_filter(vk::Filter::LINEAR)
                    .min_filter(vk::Filter::LINEAR)
                    .mipmap_mode(vk::SamplerMipmapMode::NEAREST)
                    .address_mode_u(vk::SamplerAddressMode::CLAMP_TO_EDGE)
                    .address_mode_v(vk::SamplerAddressMode::CLAMP_TO_EDGE)
                    .address_mode_w(vk::SamplerAddressMode::CLAMP_TO_EDGE),
                None,
            )?;
            // Addressed in pixels, a tap beyond the edge is the edge pixel.
            let history_sampler = gpu.device.create_sampler(
                &vk::SamplerCreateInfo::default()
                    .mag_filter(vk::Filter::LINEAR)
                    .min_filter(vk::Filter::LINEAR)
                    .mipmap_mode(vk::SamplerMipmapMode::NEAREST)
                    .address_mode_u(vk::SamplerAddressMode::CLAMP_TO_EDGE)
                    .address_mode_v(vk::SamplerAddressMode::CLAMP_TO_EDGE)
                    .address_mode_w(vk::SamplerAddressMode::CLAMP_TO_EDGE)
                    .unnormalized_coordinates(true),
                None,
            )?;
            bindings.push(
                vk::DescriptorSetLayoutBinding::default()
                    .binding(12)
                    .descriptor_type(vk::DescriptorType::UNIFORM_BUFFER)
                    .descriptor_count(1)
                    .stage_flags(stages),
            );
            let dset_layout = gpu.device.create_descriptor_set_layout(
                &vk::DescriptorSetLayoutCreateInfo::default().bindings(&bindings),
                None,
            )?;
            let pool_sizes = [
                vk::DescriptorPoolSize {
                    ty: vk::DescriptorType::STORAGE_IMAGE,
                    descriptor_count: 2 * img_bindings.len() as u32,
                },
                vk::DescriptorPoolSize {
                    ty: vk::DescriptorType::STORAGE_BUFFER,
                    descriptor_count: 2 * buf_bindings.len() as u32,
                },
                vk::DescriptorPoolSize {
                    ty: vk::DescriptorType::UNIFORM_BUFFER,
                    descriptor_count: 2,
                },
                vk::DescriptorPoolSize {
                    ty: vk::DescriptorType::COMBINED_IMAGE_SAMPLER,
                    descriptor_count: 8,
                },
            ];
            let dpool = gpu.device.create_descriptor_pool(
                &vk::DescriptorPoolCreateInfo::default()
                    .max_sets(2)
                    .pool_sizes(&pool_sizes),
                None,
            )?;
            let layouts = [dset_layout, dset_layout];
            let sets = gpu.device.allocate_descriptor_sets(
                &vk::DescriptorSetAllocateInfo::default()
                    .descriptor_pool(dpool)
                    .set_layouts(&layouts),
            )?;
            let dsets = [sets[0], sets[1]];

            // per parity: 0/5 = this frame's colour/depth, 6/7 = the other
            for (s, set) in dsets.iter().enumerate() {
                let img = |view: vk::ImageView| {
                    [vk::DescriptorImageInfo::default()
                        .image_view(view)
                        .image_layout(vk::ImageLayout::GENERAL)]
                };
                let images = [
                    (0u32, img(color[s].view)),
                    (5, img(t_img[s].view)),
                    (6, img(color[1 - s].view)),
                    (7, img(t_img[1 - s].view)),
                    (8, img(gbuf.view)),
                    (34, img(gbuf_mirror.view)),
                    (36, img(mirror_far.view)),
                    (37, img(sheet_top.view)),
                    (38, img(sheet_map.view)),
                    (11, img(ray_color.view)),
                    (27, img(ray_t.view)),
                    (14, img(shaded.view)),
                    (24, img(stamp.view)),
                    (17, img(t_near[s].view)),
                    (18, img(t_near[1 - s].view)),
                    (22, img(t_hold.view)),
                ];
                let buf = |b: &Buffer| {
                    [vk::DescriptorBufferInfo::default()
                        .buffer(b.raw)
                        .range(vk::WHOLE_SIZE)]
                };
                let buffers = [
                    (3u32, buf(&beam_buf)),
                    (10, buf(&lc_buf)),
                    (13, buf(&req_buf)),
                    (15, buf(&pyr_buf)),
                    (16, buf(&ray_buf)),
                    (19, buf(&holes[1 - s])),
                    (20, buf(&holes[s])),
                    (21, buf(&hole_args)),
                    (32, buf(&tile_lists)),
                    (23, buf(&stats_buf)),
                    (33, buf(&seen_buf)),
                    (35, buf(&mirror_buf)),
                ];
                let ubo = [vk::DescriptorBufferInfo::default()
                    .buffer(frame_ubo.raw)
                    .offset(s as u64 * UBO_SLOT)
                    .range(std::mem::size_of::<FrameParams>() as u64)];
                let mut writes: Vec<vk::WriteDescriptorSet> = Vec::new();
                for (b, info) in &images {
                    writes.push(
                        vk::WriteDescriptorSet::default()
                            .dst_set(*set)
                            .dst_binding(*b)
                            .descriptor_type(vk::DescriptorType::STORAGE_IMAGE)
                            .image_info(info),
                    );
                }
                for (b, info) in &buffers {
                    writes.push(
                        vk::WriteDescriptorSet::default()
                            .dst_set(*set)
                            .dst_binding(*b)
                            .descriptor_type(vk::DescriptorType::STORAGE_BUFFER)
                            .buffer_info(info),
                    );
                }
                writes.push(
                    vk::WriteDescriptorSet::default()
                        .dst_set(*set)
                        .dst_binding(12)
                        .descriptor_type(vk::DescriptorType::UNIFORM_BUFFER)
                        .buffer_info(&ubo),
                );
                let history = [vk::DescriptorImageInfo::default()
                    .sampler(history_sampler)
                    .image_view(color[1 - s].view)
                    .image_layout(vk::ImageLayout::GENERAL)];
                writes.push(
                    vk::WriteDescriptorSet::default()
                        .dst_set(*set)
                        .dst_binding(28)
                        .descriptor_type(vk::DescriptorType::COMBINED_IMAGE_SAMPLER)
                        .image_info(&history),
                );
                let clouds = [vk::DescriptorImageInfo::default()
                    .sampler(volume_sampler)
                    .image_view(cloud_volume.view)
                    .image_layout(vk::ImageLayout::SHADER_READ_ONLY_OPTIMAL)];
                writes.push(
                    vk::WriteDescriptorSet::default()
                        .dst_set(*set)
                        .dst_binding(31)
                        .descriptor_type(vk::DescriptorType::COMBINED_IMAGE_SAMPLER)
                        .image_info(&clouds),
                );
                let gas = [volume_sampler, gas_smooth].map(|s| {
                    [vk::DescriptorImageInfo::default()
                        .sampler(s)
                        .image_view(gas_volume.view)
                        .image_layout(vk::ImageLayout::SHADER_READ_ONLY_OPTIMAL)]
                });
                for (b, info) in [29u32, 30].into_iter().zip(&gas) {
                    writes.push(
                        vk::WriteDescriptorSet::default()
                            .dst_set(*set)
                            .dst_binding(b)
                            .descriptor_type(vk::DescriptorType::COMBINED_IMAGE_SAMPLER)
                            .image_info(info),
                    );
                }
                gpu.device.update_descriptor_sets(&writes, &[]);
            }

            // per-dispatch parameters for multi-step passes (depth pyramid)
            let push_range = [vk::PushConstantRange::default()
                .stage_flags(vk::ShaderStageFlags::COMPUTE)
                .size(8)];
            let pipeline_layout = gpu.device.create_pipeline_layout(
                &vk::PipelineLayoutCreateInfo::default()
                    .set_layouts(&layouts[..1])
                    .push_constant_ranges(&push_range),
                None,
            )?;

            let make_pipeline = |gpu: &Gpu, spv: &[u8], wg: (u32, u32)| -> Result<vk::Pipeline> {
                let module = gpu.create_shader_module(spv)?;
                let entry = std::ffi::CStr::from_bytes_with_nul(b"main\0")?;
                let spec_data: [u32; 2] = [wg.0, wg.1];
                let spec_entries = [
                    vk::SpecializationMapEntry::default()
                        .constant_id(0)
                        .offset(0)
                        .size(4),
                    vk::SpecializationMapEntry::default()
                        .constant_id(1)
                        .offset(4)
                        .size(4),
                ];
                let spec_info = vk::SpecializationInfo::default()
                    .map_entries(&spec_entries)
                    .data(bytemuck::cast_slice(&spec_data));
                let stage = vk::PipelineShaderStageCreateInfo::default()
                    .stage(vk::ShaderStageFlags::COMPUTE)
                    .module(module)
                    .name(entry)
                    .specialization_info(&spec_info);
                let p = gpu
                    .device
                    .create_compute_pipelines(
                        vk::PipelineCache::null(),
                        &[vk::ComputePipelineCreateInfo::default()
                            .stage(stage)
                            .layout(pipeline_layout)],
                        None,
                    )
                    .map_err(|(_, e)| e)?[0];
                gpu.device.destroy_shader_module(module, None);
                Ok(p)
            };
            use crate::shaders;
            let pyr_pipeline = make_pipeline(gpu, shaders::DEPTHPYR, (8, 8))?;
            let beam_pipeline = make_pipeline(gpu, shaders::BEAM, (8, 8))?;
            let schedule_pipeline = make_pipeline(gpu, shaders::SCHEDULE, (32, 32))?;
            let holes_pipeline = make_pipeline(gpu, shaders::HOLES, (64, 1))?;
            let hold_pipeline = make_pipeline(gpu, shaders::HOLD, (16, 8))?;
            let trace_pipeline = make_pipeline(gpu, shaders::TRACE, (64, 1))?;
            let trace_stats_pipeline = make_pipeline(gpu, shaders::TRACE_STATS, (64, 1))?;
            let trace_sway_pipeline = make_pipeline(gpu, shaders::TRACE_SWAY, (64, 1))?;
            let light_pipeline = make_pipeline(gpu, shaders::LIGHT, (64, 1))?;
            let mirror_list_pipeline = make_pipeline(gpu, shaders::MIRROR_LIST, (16, 8))?;
            let sheet_pipeline = make_pipeline(gpu, shaders::SHEET, (16, 8))?;
            let mirror_pipeline = make_pipeline(gpu, shaders::MIRROR, (64, 1))?;
            let shade_pipeline = make_pipeline(gpu, shaders::SHADE, (16, 8))?;
            let resolve_pipeline = make_pipeline(gpu, shaders::RESOLVE, RESOLVE_GROUP)?;

            let mut query_pools = [vk::QueryPool::null(); 2];
            for qp in &mut query_pools {
                *qp = gpu.device.create_query_pool(
                    &vk::QueryPoolCreateInfo::default()
                        .query_type(vk::QueryType::TIMESTAMP)
                        .query_count(TIMESTAMPS),
                    None,
                )?;
            }

            Ok(Self {
                width,
                height,
                beam_grid,
                color,
                t_img,
                t_near,
                ray_color,
                ray_t,
                shaded,
                stamp,
                gbuf,
                gbuf_mirror,
                mirror_far,
                mirror_buf,
                mirror_list_pipeline,
                sheet_pipeline,
                sheet_top,
                sheet_map,
                sheets: Default::default(),
                mirror_pipeline,
                beam_buf,
                frame_ubo,
                materials_buf: None,
                lc_buf,
                req_buf,
                pyr_buf,
                ray_buf,
                holes,
                hole_args,
                tile_lists,
                holes_pipeline,
                t_hold,
                hold_pipeline,
                dset_layout,
                dpool,
                history_sampler,
                volume_sampler,
                cloud_volume,
                clouds: Default::default(),
                gas_volume,
                gas_smooth,
                gases: Default::default(),
                wind: None,
                wind_zones: (0, [[0.0; 4]; 2]),
                dsets,
                pipeline_layout,
                pyr_pipeline,
                beam_pipeline,
                schedule_pipeline,
                trace_pipeline,
                trace_stats_pipeline,
                trace_sway_pipeline,
                stats_buf,
                seen_buf,
                seen_read,
                light_pipeline,
                shade_pipeline,
                resolve_pipeline,
                query_pools,
                initialized: false,
                frame_index: 0,
                last_parity: 0,
                prev_cam: None,
                prev_time_s: None,
                prev_mode: (u32::MAX, 0),
                mirror_hints: std::env::var_os("LV_NO_MIRROR_HINT").is_none(),
                rest_frames: 0,
                dry_frames: DRY_WARMUP,
                wet_frames: 0,
                unstarted_frames: 0,
                world_dirty: false,
                hot: Vec::new(),
                world: WorldInfo {
                    root_size_vox: 0.0,
                    far: [0.0; 4],
                    near_top_vox: 0.0,
                    far_top: 0.0,
                },
                env: Environment::default(),
                light_budget: 1 << 17,
                light_samples: 24,
            })
        }
    }

    /// Bind world buffers: nodes (1), material bytes (2), normals (4).
    pub fn bind_world(
        &mut self,
        gpu: &Gpu,
        nodes: &Buffer,
        bricks: &Buffer,
        normals: &Buffer,
        info: WorldInfo,
    ) {
        self.world = info;
        unsafe {
            for set in self.dsets {
                let infos: Vec<[vk::DescriptorBufferInfo; 1]> = [nodes, bricks, normals]
                    .iter()
                    .map(|b| {
                        [vk::DescriptorBufferInfo::default()
                            .buffer(b.raw)
                            .range(vk::WHOLE_SIZE)]
                    })
                    .collect();
                let writes: Vec<vk::WriteDescriptorSet> = [1u32, 2, 4]
                    .iter()
                    .zip(infos.iter())
                    .map(|(&binding, info)| {
                        vk::WriteDescriptorSet::default()
                            .dst_set(set)
                            .dst_binding(binding)
                            .descriptor_type(vk::DescriptorType::STORAGE_BUFFER)
                            .buffer_info(info)
                    })
                    .collect();
                gpu.device.update_descriptor_sets(&writes, &[]);
            }
        }
    }

    /// Upload the material table (binding 9). Call before the first frame
    /// and again whenever content re-registers materials.
    pub fn set_materials(&mut self, gpu: &mut Gpu, reg: &MaterialRegistry) -> Result<()> {
        let bytes = reg.gpu_bytes();
        let buf = gpu.create_buffer(
            "materials-table",
            bytes.len() as u64,
            vk::BufferUsageFlags::STORAGE_BUFFER | vk::BufferUsageFlags::TRANSFER_DST,
            MemoryLocation::GpuOnly,
        )?;
        gpu.upload_to_buffer(&buf, 0, bytes)?;
        unsafe {
            for set in self.dsets {
                let info = [vk::DescriptorBufferInfo::default()
                    .buffer(buf.raw)
                    .range(vk::WHOLE_SIZE)];
                gpu.device.update_descriptor_sets(
                    &[vk::WriteDescriptorSet::default()
                        .dst_set(set)
                        .dst_binding(9)
                        .descriptor_type(vk::DescriptorType::STORAGE_BUFFER)
                        .buffer_info(&info)],
                    &[],
                );
            }
        }
        if let Some(old) = self.materials_buf.replace(buf) {
            gpu.destroy_buffer(old);
        }
        Ok(())
    }

    pub fn set_environment(&mut self, env: Environment) {
        self.env = env;
    }

    /// The gases the next frame draws (see `gas::GasRenderer`).
    pub fn set_gases(&mut self, gases: crate::types::GasParams) {
        self.gases = gases;
    }

    /// The liquid lying in sheets that the next frame draws (see
    /// `sheet::SheetRenderer`).
    pub fn set_sheets(&mut self, sheets: crate::types::SheetParams) {
        self.sheets = sheets;
    }

    /// The images the sheets' surfaces and the map of their tiles are
    /// kept in: `sheet::SheetRenderer` writes them.
    pub fn sheet_images(&self) -> (vk::Image, vk::Image) {
        (self.sheet_top.raw, self.sheet_map.raw)
    }

    /// The image the puffs' cells are kept in: `gas::GasRenderer` writes it.
    pub fn gas_image(&self) -> vk::Image {
        self.gas_volume.raw
    }

    pub fn environment(&self) -> Environment {
        self.env
    }

    /// The image holding the most recently recorded frame (GENERAL layout,
    /// display-referred rgba16f).
    /// What the scene has besides voxels: of it, the passes here draw
    /// the clouds (particles are drawn over the frame: `particles.rs`).
    ///
    /// The clouds are worked out here, once, for the sun as it stands: to
    /// be called after `set_environment`, and when nothing is being drawn.
    pub fn set_effects(&mut self, gpu: &mut Gpu, effects: &crate::effects::Effects) -> Result<()> {
        self.clouds = effects.cloud_params();
        let volume = effects.cloud_volume(self.env.sun_dir.to_array());
        let image = gpu.create_volume_rgba8("clouds", volume.dims, &volume.rgba)?;
        let info = [vk::DescriptorImageInfo::default()
            .sampler(self.volume_sampler)
            .image_view(image.view)
            .image_layout(vk::ImageLayout::SHADER_READ_ONLY_OPTIMAL)];
        let writes = self.dsets.map(|set| {
            vk::WriteDescriptorSet::default()
                .dst_set(set)
                .dst_binding(31)
                .descriptor_type(vk::DescriptorType::COMBINED_IMAGE_SAMPLER)
                .image_info(&info)
        });
        unsafe {
            gpu.device.device_wait_idle()?;
            gpu.device.update_descriptor_sets(&writes, &[]);
        }
        gpu.destroy_image(std::mem::replace(&mut self.cloud_volume, image));
        self.wind = effects.wind.filter(|w| w.strength > 0.0);
        self.wind_zones = (0, [[0.0; 4]; 2]);
        for (i, z) in effects.wind_zones.iter().take(crate::effects::MAX_WIND_ZONES).enumerate() {
            self.wind_zones.0 = i + 1;
            self.wind_zones.1[i] = [z.center[0] as f32, z.center[1] as f32, z.radius_m, z.extra];
        }
        Ok(())
    }

    /// Record what is drawn over the frame `record` returned `parity`
    /// for, timing it as the frame's effects. To be called once for every
    /// frame recorded with `timed`, whether or not anything is drawn: the
    /// frame's times are not complete until it has been. `draw` is given
    /// what to call where the first, the second and the third part of
    /// what it draws ends (0, 1, 2; see `PassTimes::effects_parts`) - or
    /// not to call.
    pub fn timed_effects(
        &self,
        d: &ash::Device,
        cb: vk::CommandBuffer,
        parity: usize,
        timed: bool,
        draw: impl FnOnce(&dyn Fn(u32)),
    ) {
        let qp = self.query_pools[parity];
        let said = std::cell::Cell::new(0u32);
        let mark = |part: u32| {
            if timed && part < 3 && said.get() >> part & 1 == 0 {
                said.set(said.get() | 1 << part);
                unsafe { d.cmd_write_timestamp2(cb, vk::PipelineStageFlags2::ALL_COMMANDS, qp, 16 + part) };
            }
        };
        unsafe {
            if timed {
                d.cmd_write_timestamp2(cb, vk::PipelineStageFlags2::ALL_COMMANDS, qp, 9);
            }
            draw(&mark);
            // (a part nobody said the end of ended here, or where the
            // next one did)
            for part in (0..3).rev() {
                mark(part);
            }
            if timed {
                d.cmd_write_timestamp2(cb, vk::PipelineStageFlags2::ALL_COMMANDS, qp, 10);
            }
        }
    }

    /// How fast the scene's wind blows (metres a second; 0: none).
    pub fn wind_speed(&self) -> f32 {
        self.wind.map_or(0.0, |w| w.speed_m_s)
    }

    /// The parity the next frame recorded will have.
    pub fn next_parity(&self) -> usize {
        (self.frame_index & 1) as usize
    }

    /// The layout of the descriptor sets the passes use, and the set of
    /// the frame `record` returned `parity` for: what a pass drawn over
    /// that frame (particles) reads its parameters and depths from.
    pub fn set_layout(&self) -> vk::DescriptorSetLayout {
        self.dset_layout
    }

    pub fn frame_set(&self, parity: usize) -> vk::DescriptorSet {
        self.dsets[parity]
    }

    pub fn output(&self) -> &Image {
        &self.color[self.last_parity]
    }

    /// Tell the renderer that the world it traces has just been edited
    /// (streamed updates applied). Depth history describes the world as it
    /// was: until the edits stop, the image is treated like one in motion,
    /// and the exact resting image is rebuilt once they have.
    pub fn note_world_changed(&mut self) {
        self.world_dirty = true;
    }

    /// Tell the renderer that the content of the voxels `lo..=hi` has been
    /// changed (dug, built on, a liquid run through it - not merely drawn
    /// at another level of detail). For a third of a second's frames what
    /// is seen through that box takes its new samples as a moving picture
    /// does. Otherwise a camera standing still keeps what it had: a pixel
    /// whose samples have met two surfaces is taken for an edge between
    /// them, and one that sees the same ground through water that is no
    /// longer there has no cause to doubt its history at all - a ball of
    /// water poured in front of it hung in the air for a second after it
    /// had run off, and a pit dug before it came in like a slow fade.
    pub fn note_changed_box(&mut self, lo: [i64; 3], hi: [i64; 3]) {
        const FRAMES: u32 = 96;
        let (lo, hi) = (lo.map(|v| v as f32), hi.map(|v| v as f32 + 1.0));
        let meets = |b: &([f32; 3], [f32; 3], u32)| (0..3).all(|a| b.0[a] <= hi[a] + 16.0 && b.1[a] + 16.0 >= lo[a]);
        // (with one it touches, or - four being all there is room for -
        // with the first, it is one box)
        let at = self.hot.iter().position(meets).or((self.hot.len() >= 4).then_some(0));
        match at {
            Some(i) => {
                let b = &mut self.hot[i];
                *b = ([0, 1, 2].map(|a| b.0[a].min(lo[a])), [0, 1, 2].map(|a| b.1[a].max(hi[a])), FRAMES);
            }
            None => self.hot.push((lo, hi, FRAMES)),
        }
    }

    /// Is the temporal start in effect for the frame about to be recorded?
    /// (What it is worked out from once the camera rests, raystart.glsl
    /// says, and `rest_stage`.)
    fn temporal_start_active(&self, setup: &FrameSetup) -> bool {
        setup.temporal_start
            && self.frame_index > 0
            // not under water, nor until every pixel has been traced
            // afresh after surfacing: depths seen from inside the water
            // are no place for a ray from outside it to start
            && self.dry_frames >= DRY_WARMUP
            // (diagnostic, LV_REST_AT_ONCE: every tile's cycle of
            // unaccelerated rays at once, as soon as the camera rests)
            && !(rest_at_once() && self.rest_frames > 0 && self.rest_cycles(setup) < 1.0)
    }

    /// How far the image has come towards the exact resting one: jitter
    /// cycles since the camera came to rest. For one cycle a tile's rays
    /// are traced unaccelerated, so that each pixel's near-depth history
    /// is rebuilt from rays that started nowhere - from then on the tile
    /// is exactly the reference image. An eighth of the tiles in each
    /// cycle, in turn: all of them at once, in the first cycle, was a
    /// frame half as long again (at ground level, twice as long) for
    /// 18 to 130 frames every time the camera stopped.
    fn rest_stage(&self, setup: &FrameSetup) -> f32 {
        if rest_at_once() { 8.0 } else { self.rest_cycles(setup) }
    }

    fn rest_cycles(&self, setup: &FrameSetup) -> f32 {
        self.rest_frames as f32
            / match Self::trace_mode(setup) {
                4 => REST_WARMUP_SIXTEENTH,
                3 => REST_WARMUP_EIGHTH,
                2 => REST_WARMUP_QUARTER,
                _ => REST_WARMUP,
            } as f32
    }

    /// 0: every pixel traced each frame; 1: a checkerboard; 2: one pixel
    /// of every 2x2 block; 3: one pixel of every other 2x2 block; 4: one
    /// pixel of one 2x2 block in four.
    ///
    /// (3 takes a third off the trace pass - in the window, over the
    /// forest, 378 fps with a 1% low of 264 where 2 gives 308 and 220 -
    /// and a moving frame is then about a fifth further from the
    /// converged image, so it is the viewer's to choose, not the default.
    /// Tracing only the distant part of the image that sparsely does not
    /// escape the trade: screen tiles with nothing nearer than 500 m are
    /// 43% of the pass over the forest and 60% in the long view, but far
    /// forest is as fine-grained on screen as near, and measured
    /// separately its error in motion rises by the same fifth.)
    fn trace_mode(setup: &FrameSetup) -> u32 {
        match (setup.checkerboard, setup.quarter, setup.eighth) {
            (false, _, _) => 0,
            (true, false, _) => 1,
            (true, true, false) => 2,
            (true, true, true) => 3 + setup.sixteenth as u32,
        }
    }

    fn frame_params(&self, setup: &FrameSetup, ts: bool) -> FrameParams {
        let b = setup.camera.basis();
        let cam = [
            setup.camera.pos.as_vec3().extend(0.0).to_array(),
            b.x_axis.extend(0.0).to_array(),
            b.y_axis.extend(0.0).to_array(),
            b.z_axis.extend(0.0).to_array(),
        ];
        let prev = self.prev_cam.unwrap_or(cam);
        let sky = sky_terms(&self.env, setup.camera.pos.y as f32);
        let beam = if setup.beam {
            [self.beam_grid.0 as f32, self.beam_grid.1 as f32]
        } else {
            [0.0, 0.0]
        };
        FrameParams {
            pos: cam[0],
            right: cam[1],
            up: cam[2],
            forward: cam[3],
            prev_pos: prev[0],
            prev_right: prev[1],
            prev_up: prev[2],
            prev_forward: prev[3],
            params: [
                (setup.camera.fov_y * 0.5).tan(),
                self.width as f32 / self.height as f32,
                self.width as f32,
                self.height as f32,
            ],
            misc: [
                // 0 only on the very first frame (it means "no history")
                if self.frame_index == 0 { 0.0 } else { ((self.frame_index - 1) % 0xFFFF + 1) as f32 },
                self.world.root_size_vox,
                setup.lod_bias,
                setup.debug,
            ],
            misc2: [
                beam[0],
                beam[1],
                (self.frame_index & 15) as f32,
                Self::trace_mode(setup) as f32,
            ],
            misc3: self.world.far,
            sun: self.env.sun_dir.extend(self.env.sun_radius).to_array(),
            sun_color: sky.sun_color.extend(self.env.exposure).to_array(),
            atmo: [
                self.env.haze,
                self.env.haze_height,
                self.env.sun_intensity,
                experiment_knob(),
            ],
            amb_up: sky.amb_up.extend(0.0).to_array(),
            amb_side: sky.amb_side.extend(0.0).to_array(),
            amb_down: sky.amb_down.extend(0.0).to_array(),
            light: [
                (self.frame_index & 0x7FFFF) as f32,
                REQ_CAPACITY as f32,
                self.light_samples as f32,
                if ts { 1.0 } else { 0.0 },
            ],
            light2: [
                self.light_budget as f32,
                // the camera has not moved at all since the last frame
                if prev == cam && !self.world_dirty { 1.0 } else { 0.0 },
                // ... and for how many jitter cycles it has not
                if prev == cam && !self.world_dirty { self.rest_stage(setup) } else { 0.0 },
                // the eye is under water
                if setup.eye_submerged { 1.0 } else { 0.0 },
            ],
            tops: [
                self.world.near_top_vox,
                self.world.far_top,
                (glam::Vec3::from_slice(&cam[0][..3]) - glam::Vec3::from_slice(&prev[0][..3]))
                    .length()
                    / crate::VOXEL_SIZE_M,
                setup.clearance_vox,
            ],
            cloud_n: {
                // (y: how strong the wind is where the camera is - what
                // the sway walk goes by, since it works near the eye)
                let mut n = self.clouds.n;
                // (w: what the rays up off water met last frame is there to
                // start this frame's by - mirrorlist.comp. Not until the
                // traced grid has been the same one for a few frames; and
                // never where every pixel is traced, which is the
                // reference.)
                let mode = Self::trace_mode(setup);
                let known = mode != 0 && self.prev_mode.0 == mode && self.prev_mode.1 >= 8;
                n[3] = if known && self.mirror_hints { 1.0 } else { 0.0 };
                if let Some(w) = self.wind {
                    let (x, z) = (setup.camera.pos.x as f32, setup.camera.pos.z as f32);
                    let mut s = 1.0;
                    for zone in &self.wind_zones.1[..self.wind_zones.0] {
                        let d = ((x - zone[0]).powi(2) + (z - zone[1]).powi(2)).sqrt();
                        let t = ((d - 0.6 * zone[2]) / (0.4 * zone[2]).max(1e-3)).clamp(0.0, 1.0);
                        s += zone[3] * (1.0 - t * t * (3.0 - 2.0 * t));
                    }
                    n[1] = w.strength * s;
                    // (z: how far the gusts travelled since last frame)
                    let dt = self.prev_time_s.map_or(0.0, |p| (setup.time_s - p).clamp(0.0, 0.1));
                    n[2] = (dt * w.speed_m_s as f64 / w.gust_m.max(0.1) as f64 * std::f64::consts::TAU) as f32;
                }
                n
            },
            cloud_a: self.clouds.a,
            cloud_b: self.clouds.b,
            cloud_c: self.clouds.c,
            wind: match self.wind {
                Some(w) => {
                    let len = (w.direction[0].hypot(w.direction[1])).max(1e-6);
                    let tau = std::f64::consts::TAU;
                    [
                        w.direction[0] / len,
                        w.direction[1] / len,
                        w.strength,
                        ((setup.time_s * w.speed_m_s as f64 / w.gust_m.max(0.1) as f64).fract() * tau) as f32,
                    ]
                }
                None => [1.0, 0.0, 0.0, 0.0],
            },
            wind2: match self.wind {
                Some(w) => [
                    w.reach_m / crate::VOXEL_SIZE_M,
                    std::f32::consts::TAU * crate::VOXEL_SIZE_M / w.gust_m.max(0.1),
                    self.wind_zones.0 as f32,
                    ((setup.time_s / 17.0).fract() * std::f64::consts::TAU) as f32,
                ],
                None => [0.0; 4],
            },
            wind_zone: self.wind_zones.1,
            hot_lo: std::array::from_fn(|i| self.hot.get(i).map_or([0.0; 4], |b| [b.0[0], b.0[1], b.0[2], 1.0])),
            hot_hi: std::array::from_fn(|i| self.hot.get(i).map_or([0.0; 4], |b| [b.1[0], b.1[1], b.1[2], 0.0])),
            gas_n: self.gases.n,
            gas_lo: self.gases.lo,
            gas_colour: self.gases.colour,
            gas_from: self.gases.from,
            gas_upto: self.gases.upto,
            gas_more: self.gases.more,
            gas_inner_lo: self.gases.inner_lo,
            gas_inner_hi: self.gases.inner_hi,
            sheet_n: self.sheets.n,
            sheet_map: self.sheets.map,
        }
    }

    /// Record one frame. Returns the frame's parity; the result is in
    /// `output()`. With `timed`, per-pass timestamps land in that parity's
    /// query pool (read them with `read_times` once the frame completed).
    pub fn record(
        &mut self,
        d: &ash::Device,
        cb: vk::CommandBuffer,
        setup: &FrameSetup,
        timed: bool,
    ) -> Result<usize> {
        self.record_beside(d, cb, setup, timed, |_, _| {})
    }

    /// As [`record`](Self::record), calling `beside_trace` - with the
    /// frame's parity and its descriptor set - just before the frame's
    /// rays are sent out. Compute work recorded there, with no barrier
    /// after it, runs beside the trace pass: work that is a few long
    /// chains of rays through the tree (the particles' is) costs the
    /// frame the time its longest chain takes if it stands alone, and
    /// next to nothing here. It may read what the frame's rays read, and
    /// must leave no barrier for the trace pass to wait on.
    pub fn record_beside(
        &mut self,
        d: &ash::Device,
        cb: vk::CommandBuffer,
        setup: &FrameSetup,
        timed: bool,
        beside_trace: impl FnOnce(usize, vk::DescriptorSet),
    ) -> Result<usize> {
        let parity = (self.frame_index & 1) as usize;
        let b = setup.camera.basis();
        let pose = [
            setup.camera.pos.as_vec3().extend(0.0).to_array(),
            b.x_axis.extend(0.0).to_array(),
            b.y_axis.extend(0.0).to_array(),
            b.z_axis.extend(0.0).to_array(),
        ];
        let moved = self.prev_cam.is_some_and(|p| p != pose) || self.world_dirty;
        self.dry_frames = if setup.eye_submerged { 0 } else { self.dry_frames.saturating_add(1) };
        let ts = self.temporal_start_active(setup);
        self.wet_frames += setup.eye_submerged as u64;
        self.unstarted_frames += !ts as u64;
        let fp = self.frame_params(setup, ts);
        let off = parity * UBO_SLOT as usize;
        let bytes = bytemuck::bytes_of(&fp);
        self.frame_ubo
            .mapped_slice_mut()
            .context("frame uniforms not mapped")?[off..off + bytes.len()]
            .copy_from_slice(bytes);

        unsafe {
            let qp = self.query_pools[parity];
            if timed {
                d.cmd_reset_query_pool(cb, qp, 0, TIMESTAMPS);
            }
            let stamp = |i: u32| {
                if timed {
                    d.cmd_write_timestamp2(cb, vk::PipelineStageFlags2::ALL_COMMANDS, qp, i);
                }
            };
            stamp(8);
            let transfer_to_compute = || {
                let mem = vk::MemoryBarrier2::default()
                    .src_stage_mask(vk::PipelineStageFlags2::ALL_TRANSFER)
                    .src_access_mask(vk::AccessFlags2::TRANSFER_WRITE)
                    .dst_stage_mask(vk::PipelineStageFlags2::COMPUTE_SHADER)
                    .dst_access_mask(
                        vk::AccessFlags2::SHADER_STORAGE_READ
                            | vk::AccessFlags2::SHADER_STORAGE_WRITE,
                    );
                d.cmd_pipeline_barrier2(
                    cb,
                    &vk::DependencyInfo::default().memory_barriers(std::slice::from_ref(&mem)),
                );
            };
            let compute_to_compute = || {
                let mem = vk::MemoryBarrier2::default()
                    .src_stage_mask(vk::PipelineStageFlags2::COMPUTE_SHADER)
                    .src_access_mask(vk::AccessFlags2::SHADER_STORAGE_WRITE)
                    .dst_stage_mask(
                        vk::PipelineStageFlags2::COMPUTE_SHADER
                            | vk::PipelineStageFlags2::DRAW_INDIRECT,
                    )
                    .dst_access_mask(
                        vk::AccessFlags2::SHADER_STORAGE_READ
                            | vk::AccessFlags2::SHADER_STORAGE_WRITE
                            | vk::AccessFlags2::INDIRECT_COMMAND_READ,
                    );
                d.cmd_pipeline_barrier2(
                    cb,
                    &vk::DependencyInfo::default().memory_barriers(std::slice::from_ref(&mem)),
                );
            };
            // which part of the ray list a trace or shade dispatch works on
            let list_params = |ray_base: u32, list: u32| {
                d.cmd_push_constants(
                    cb,
                    self.pipeline_layout,
                    vk::ShaderStageFlags::COMPUTE,
                    0,
                    bytemuck::cast_slice(&[ray_base, list]),
                );
            };
            let hole_base = self.width.div_ceil(32) * self.height.div_ceil(32) * 1024;

            if !self.initialized {
                // everything lives in GENERAL from here on; history and the
                // lighting cache start out zeroed
                let all = [
                    &self.color[0],
                    &self.color[1],
                    &self.t_img[0],
                    &self.t_img[1],
                    &self.t_near[0],
                    &self.t_near[1],
                    &self.shaded,
                    &self.ray_color,
                    &self.ray_t,
                    &self.stamp,
                    &self.gbuf,
                    &self.gbuf_mirror,
                    &self.mirror_far,
                    &self.t_hold,
                ];
                let barriers: Vec<vk::ImageMemoryBarrier2> = all
                    .iter()
                    .map(|img| {
                        vk::ImageMemoryBarrier2::default()
                            .src_stage_mask(vk::PipelineStageFlags2::TOP_OF_PIPE)
                            .dst_stage_mask(vk::PipelineStageFlags2::ALL_COMMANDS)
                            .dst_access_mask(
                                vk::AccessFlags2::SHADER_STORAGE_WRITE
                                    | vk::AccessFlags2::SHADER_STORAGE_READ
                                    | vk::AccessFlags2::TRANSFER_WRITE,
                            )
                            .old_layout(vk::ImageLayout::UNDEFINED)
                            .new_layout(vk::ImageLayout::GENERAL)
                            .image(img.raw)
                            .subresource_range(COLOR_SUBRANGE)
                    })
                    .collect();
                d.cmd_pipeline_barrier2(
                    cb,
                    &vk::DependencyInfo::default().image_memory_barriers(&barriers),
                );
                let zero = vk::ClearColorValue { float32: [0.0; 4] };
                for img in &all {
                    d.cmd_clear_color_image(
                        cb,
                        img.raw,
                        vk::ImageLayout::GENERAL,
                        &zero,
                        &[COLOR_SUBRANGE],
                    );
                }
                d.cmd_fill_buffer(cb, self.lc_buf.raw, 0, vk::WHOLE_SIZE, 0);
                d.cmd_fill_buffer(cb, self.req_buf.raw, 0, REQ_HEADER, 0);
                d.cmd_fill_buffer(cb, self.holes[0].raw, 0, 16, 0);
                d.cmd_fill_buffer(cb, self.holes[1].raw, 0, 16, 0);
                d.cmd_fill_buffer(cb, self.hole_args.raw, 0, vk::WHOLE_SIZE, 0);
                d.cmd_fill_buffer(cb, self.tile_lists.raw, 0, vk::WHOLE_SIZE, 0);
                self.initialized = true;
            }
            // this frame's hole queue starts empty
            d.cmd_fill_buffer(cb, self.holes[parity].raw, 0, 16, 0);
            // (no tile is either walk's yet - and without last frame's
            // depths to go by, all of them will be the plain walk's)
            // (and then what is recorded of the plain pass's copy of the
            // list is forgotten too: it is about to be filled in whole)
            d.cmd_fill_buffer(cb, self.tile_lists.raw, 0, if ts { 16 } else { vk::WHOLE_SIZE }, 0);
            // ... and nothing is held yet
            let carry_hold = self.frame_index > 0 && fp.light2[1] < 0.5;
            if carry_hold {
                d.cmd_clear_color_image(
                    cb,
                    self.t_hold.raw,
                    vk::ImageLayout::GENERAL,
                    &vk::ClearColorValue { uint32: [u32::MAX; 4] },
                    &[COLOR_SUBRANGE],
                );
            }
            // (the request queue is emptied where it has been served: what
            // the mirrored rays ask for, after that, is next frame's)
            // the lists of mirrored rays: two dispatches of no groups
            d.cmd_fill_buffer(cb, self.mirror_buf.raw, 0, 32, 0);
            d.cmd_fill_buffer(cb, self.mirror_buf.raw, 4, 8, 1);
            d.cmd_fill_buffer(cb, self.mirror_buf.raw, 20, 8, 1);
            transfer_to_compute();

            d.cmd_bind_descriptor_sets(
                cb,
                vk::PipelineBindPoint::COMPUTE,
                self.pipeline_layout,
                0,
                &[self.dsets[parity]],
                &[],
            );
            stamp(0);
            if ts {
                // min-depth pyramid of the previous frame's depth: raw
                // levels bottom-up, then each level dilated
                d.cmd_bind_pipeline(cb, vk::PipelineBindPoint::COMPUTE, self.pyr_pipeline);
                let run = |mode: i32, level: u32| {
                    let b = 1u32 << level;
                    let pc = [mode, level as i32];
                    d.cmd_push_constants(
                        cb,
                        self.pipeline_layout,
                        vk::ShaderStageFlags::COMPUTE,
                        0,
                        bytemuck::cast_slice(&pc),
                    );
                    d.cmd_dispatch(
                        cb,
                        self.width.div_ceil(b).div_ceil(8),
                        self.height.div_ceil(b).div_ceil(8),
                        1,
                    );
                };
                // level 4 (16 px blocks) straight from the depth image, a
                // work group to a block; the levels above from it; then
                // each of them dilated. Nothing reads the levels below.
                let pc = [3i32, 4];
                d.cmd_push_constants(
                    cb,
                    self.pipeline_layout,
                    vk::ShaderStageFlags::COMPUTE,
                    0,
                    bytemuck::cast_slice(&pc),
                );
                d.cmd_dispatch(cb, self.width.div_ceil(16), self.height.div_ceil(16), 1);
                compute_to_compute();
                for level in 5..=PYR_LEVELS {
                    run(1, level);
                    compute_to_compute();
                }
                for level in 4..=PYR_LEVELS {
                    run(2, level);
                }
                compute_to_compute();
                // whose each tile of rays is: the plain walk's or the
                // sway walk's (raystart.glsl)
                let pc = [5i32, 0];
                d.cmd_push_constants(
                    cb,
                    self.pipeline_layout,
                    vk::ShaderStageFlags::COMPUTE,
                    0,
                    bytemuck::cast_slice(&pc),
                );
                d.cmd_dispatch(
                    cb,
                    self.width.div_ceil(32).div_ceil(8),
                    self.height.div_ceil(32).div_ceil(8),
                    1,
                );
                compute_to_compute();
            }
            stamp(1);
            if setup.beam {
                d.cmd_bind_pipeline(cb, vk::PipelineBindPoint::COMPUTE, self.beam_pipeline);
                d.cmd_dispatch(
                    cb,
                    self.beam_grid.0.div_ceil(8),
                    self.beam_grid.1.div_ceil(8),
                    1,
                );
                compute_to_compute();
            }
            stamp(2);

            // schedule: start depth + cost-sorted ray list, 32x32 rays a tile
            let mode = Self::trace_mode(setup);
            let trace_w = match mode {
                0 => self.width,
                3 | 4 => self.width.div_ceil(2).div_ceil(2),
                _ => self.width.div_ceil(2),
            };
            let trace_h = match mode {
                0 | 1 => self.height,
                4 => self.height.div_ceil(2).div_ceil(2),
                _ => self.height.div_ceil(2),
            };
            let (tiles_x, tiles_y) = (trace_w.div_ceil(32), trace_h.div_ceil(32));
            d.cmd_bind_pipeline(cb, vk::PipelineBindPoint::COMPUTE, self.schedule_pipeline);
            d.cmd_dispatch(cb, tiles_x, tiles_y, 1);
            compute_to_compute();
            stamp(3);

            // rays for the pixels last frame's resolve had to guess
            d.cmd_bind_pipeline(cb, vk::PipelineBindPoint::COMPUTE, self.holes_pipeline);
            d.cmd_dispatch(cb, HOLE_CAP.div_ceil(64), 1, 1);
            compute_to_compute();

            // what is to run beside the rays (it may have bound sets of
            // its own: ours again after it)
            stamp(11);
            beside_trace(parity, self.dsets[parity]);
            stamp(12);
            d.cmd_bind_descriptor_sets(
                cb,
                vk::PipelineBindPoint::COMPUTE,
                self.pipeline_layout,
                0,
                &[self.dsets[parity]],
                &[],
            );

            // trace the list, 64 rays a group (1024 / 64 groups per tile),
            // then the holes
            let trace_pipeline = if setup.debug == 2.0 {
                self.trace_stats_pipeline
            } else {
                self.trace_pipeline
            };
            // (each of the two walks its tiles of the list - the scheduler
            // divided them, the hole pass counted the groups - and its
            // share of the holes; nothing of one waits on the other)
            // (The plain walk takes the first of the holes in the same
            // dispatch as its tiles, ahead of them - frame.glsl,
            // HOLES_WITH - and what holes there are past those after.)
            d.cmd_bind_pipeline(cb, vk::PipelineBindPoint::COMPUTE, trace_pipeline);
            list_params(0, 2);
            d.cmd_dispatch(cb, HOLES_WITH / 64 + tiles_x * tiles_y * 16, 1, 1);
            stamp(13);
            list_params(hole_base + HOLES_WITH, 1);
            d.cmd_dispatch_indirect(cb, self.hole_args.raw, 32);
            d.cmd_bind_pipeline(cb, vk::PipelineBindPoint::COMPUTE, self.trace_sway_pipeline);
            list_params(0, 0);
            d.cmd_dispatch_indirect(cb, self.hole_args.raw, 48);
            list_params(hole_base, 1);
            d.cmd_dispatch_indirect(cb, self.hole_args.raw, 0);
            compute_to_compute();
            // Liquid lying in sheets is laid into what the rays found
            // (sheet.comp): over the traced grid and the holes, and only
            // when there is any. (Between two stamps of its own.)
            stamp(15);
            if self.sheets.n[0] > 0.0 {
                d.cmd_bind_pipeline(cb, vk::PipelineBindPoint::COMPUTE, self.sheet_pipeline);
                list_params(0, 0);
                d.cmd_dispatch(cb, trace_w.div_ceil(16), trace_h.div_ceil(8), 1);
                list_params(hole_base, 1);
                d.cmd_dispatch_indirect(cb, self.hole_args.raw, 16);
                compute_to_compute();
            }
            // What water mirrors: the rays that met such a surface are
            // listed (over the traced grid and the holes, as the shade
            // pass goes), and a ray is sent up off it for each - none,
            // and no dispatch, with no water in view. Before the lighting
            // pass, whose samples those rays ask for. From under water
            // nothing is mirrored.
            stamp(14);
            if !setup.eye_submerged {
                d.cmd_bind_pipeline(cb, vk::PipelineBindPoint::COMPUTE, self.mirror_list_pipeline);
                list_params(0, 0);
                d.cmd_dispatch(cb, trace_w.div_ceil(16), trace_h.div_ceil(8), 1);
                list_params(hole_base, 1);
                d.cmd_dispatch_indirect(cb, self.hole_args.raw, 16);
                compute_to_compute();
                // ... and walked (mirror.comp): the picture is shaded with
                // what they meet.
                d.cmd_bind_pipeline(cb, vk::PipelineBindPoint::COMPUTE, self.mirror_pipeline);
                list_params(0, 0);
                d.cmd_dispatch_indirect(cb, self.mirror_buf.raw, 0);
                list_params(0, 1);
                d.cmd_dispatch_indirect(cb, self.mirror_buf.raw, 16);
                compute_to_compute();
            }
            // what the rays met too coarse: this frame's copy, and the
            // table empty for the next
            {
                let to = |src, dst, sa, da| {
                    let mem = vk::MemoryBarrier2::default()
                        .src_stage_mask(src)
                        .src_access_mask(sa)
                        .dst_stage_mask(dst)
                        .dst_access_mask(da);
                    d.cmd_pipeline_barrier2(
                        cb,
                        &vk::DependencyInfo::default().memory_barriers(std::slice::from_ref(&mem)),
                    );
                };
                to(
                    vk::PipelineStageFlags2::COMPUTE_SHADER,
                    vk::PipelineStageFlags2::ALL_TRANSFER,
                    vk::AccessFlags2::SHADER_STORAGE_WRITE,
                    vk::AccessFlags2::TRANSFER_READ | vk::AccessFlags2::TRANSFER_WRITE,
                );
                let all = vk::BufferCopy { src_offset: 0, dst_offset: 0, size: (SEEN_SLOTS * 8) as u64 };
                d.cmd_copy_buffer(cb, self.seen_buf.raw, self.seen_read[parity].raw, &[all]);
                d.cmd_fill_buffer(cb, self.seen_buf.raw, 0, vk::WHOLE_SIZE, 0);
                to(
                    vk::PipelineStageFlags2::ALL_TRANSFER,
                    vk::PipelineStageFlags2::COMPUTE_SHADER,
                    vk::AccessFlags2::TRANSFER_WRITE,
                    vk::AccessFlags2::SHADER_STORAGE_READ | vk::AccessFlags2::SHADER_STORAGE_WRITE,
                );
            }
            stamp(4);

            d.cmd_bind_pipeline(cb, vk::PipelineBindPoint::COMPUTE, self.light_pipeline);
            d.cmd_dispatch(cb, REQ_CAPACITY.div_ceil(64), 1, 1);
            // The request queue is served: empty it (the rest of its head
            // persists).
            {
                let mem = vk::MemoryBarrier2::default()
                    .src_stage_mask(vk::PipelineStageFlags2::COMPUTE_SHADER)
                    .src_access_mask(
                        vk::AccessFlags2::SHADER_STORAGE_WRITE | vk::AccessFlags2::SHADER_STORAGE_READ,
                    )
                    .dst_stage_mask(
                        vk::PipelineStageFlags2::ALL_TRANSFER | vk::PipelineStageFlags2::COMPUTE_SHADER,
                    )
                    .dst_access_mask(
                        vk::AccessFlags2::TRANSFER_WRITE
                            | vk::AccessFlags2::SHADER_STORAGE_READ
                            | vk::AccessFlags2::SHADER_STORAGE_WRITE,
                    );
                d.cmd_pipeline_barrier2(
                    cb,
                    &vk::DependencyInfo::default().memory_barriers(std::slice::from_ref(&mem)),
                );
                d.cmd_fill_buffer(cb, self.req_buf.raw, 0, 4, 0);
                transfer_to_compute();
            }
            stamp(5);

            d.cmd_bind_pipeline(cb, vk::PipelineBindPoint::COMPUTE, self.shade_pipeline);
            list_params(0, 0);
            d.cmd_dispatch(cb, trace_w.div_ceil(16), trace_h.div_ceil(8), 1);
            list_params(hole_base, 1);
            d.cmd_dispatch_indirect(cb, self.hole_args.raw, 16);
            compute_to_compute();
            stamp(6);

            if carry_hold {
                // held near depths follow their surfaces into this frame
                d.cmd_bind_pipeline(cb, vk::PipelineBindPoint::COMPUTE, self.hold_pipeline);
                d.cmd_dispatch(cb, self.width.div_ceil(16), self.height.div_ceil(8), 1);
                compute_to_compute();
            }
            d.cmd_bind_pipeline(cb, vk::PipelineBindPoint::COMPUTE, self.resolve_pipeline);
            d.cmd_dispatch(
                cb,
                self.width.div_ceil(RESOLVE_GROUP.0),
                self.height.div_ceil(RESOLVE_GROUP.1),
                1,
            );
            stamp(7);

            // make the result readable by blits/copies
            let mem = vk::MemoryBarrier2::default()
                .src_stage_mask(vk::PipelineStageFlags2::COMPUTE_SHADER)
                .src_access_mask(vk::AccessFlags2::SHADER_STORAGE_WRITE)
                .dst_stage_mask(vk::PipelineStageFlags2::ALL_TRANSFER)
                .dst_access_mask(vk::AccessFlags2::TRANSFER_READ);
            d.cmd_pipeline_barrier2(
                cb,
                &vk::DependencyInfo::default().memory_barriers(std::slice::from_ref(&mem)),
            );
        }

        self.rest_frames = if moved { 0 } else { self.rest_frames + 1 };
        self.world_dirty = false;
        for b in &mut self.hot {
            b.2 -= 1;
        }
        self.hot.retain(|b| b.2 > 0);
        self.prev_cam = Some([fp.pos, fp.right, fp.up, fp.forward]);
        self.prev_time_s = Some(setup.time_s);
        let mode = Self::trace_mode(setup);
        self.prev_mode = if self.prev_mode.0 == mode { (mode, self.prev_mode.1.saturating_add(1)) } else { (mode, 0) };
        self.last_parity = parity;
        self.frame_index += 1;
        Ok(parity)
    }

    /// The cells the rays of a frame met that are too coarse where they
    /// are seen - larger than a pixel, with nothing finer in the tree
    /// yet: for `Streamer::set_seen`, which has them built first. Two
    /// words a cell, as trace.comp packs them. Call before recording a
    /// frame: they are those of the frame before last, which has the
    /// same parity and is done. (Should it not be, the copy is read
    /// half written: a cell cut in two names nothing the streamer is
    /// waiting on, or something it is.)
    pub fn take_seen(&mut self, out: &mut Vec<[u32; 2]>) {
        out.clear();
        if let Some(m) = self.seen_read[self.next_parity()].mapped_slice() {
            for c in m.chunks_exact(8) {
                let w1 = u32::from_le_bytes([c[4], c[5], c[6], c[7]]);
                if w1 >> 31 != 0 {
                    out.push([u32::from_le_bytes([c[0], c[1], c[2], c[3]]), w1]);
                }
            }
        }
    }

    /// What the trace pass's rays have done since the last call (frames
    /// rendered in debug mode 2 only): 128 counters, see trace.comp.
    pub fn take_trace_stats(&mut self) -> [u32; 128] {
        let mut out = [0u32; 128];
        if let Some(m) = self.stats_buf.mapped_slice_mut() {
            for (o, c) in out.iter_mut().zip(m.chunks_exact(4)) {
                *o = u32::from_le_bytes([c[0], c[1], c[2], c[3]]);
            }
            m[..512].fill(0);
        }
        out
    }

    /// Per-pass GPU times of the last timed frame recorded with `parity`.
    /// `wait` blocks until the results exist; otherwise returns None when
    /// the frame has not finished.
    pub fn read_times(&self, gpu: &Gpu, parity: usize, wait: bool) -> Result<Option<PassTimes>> {
        let mut stamps = [0u64; TIMESTAMPS as usize];
        let mut flags = vk::QueryResultFlags::TYPE_64;
        if wait {
            flags |= vk::QueryResultFlags::WAIT;
        }
        let r = unsafe {
            gpu.device
                .get_query_pool_results(self.query_pools[parity], 0, &mut stamps, flags)
        };
        match r {
            Ok(()) => {}
            Err(vk::Result::NOT_READY) => return Ok(None),
            Err(e) => return Err(e.into()),
        }
        let period = gpu.timestamp_period_ns();
        let ms = |a: usize, b: usize| stamps[b].wrapping_sub(stamps[a]) as f64 * period / 1e6;
        Ok(Some(PassTimes {
            pyramid: ms(0, 1),
            beam: ms(1, 2),
            schedule: ms(2, 3),
            trace: ms(3, 4),
            trace_parts: [ms(3, 11), ms(11, 12), ms(12, 13), ms(13, 15), ms(14, 4)],
            sheet: ms(15, 14),
            light: ms(4, 5),
            shade: ms(5, 6),
            resolve: ms(6, 7),
            effects: ms(9, 10),
            effects_parts: {
                // (ends that were all said at once, after the last part,
                // are in the order 2, 1, 0: a part is never less than
                // nothing)
                let ends = [stamps[16], stamps[17], stamps[18]];
                let at = |k: usize| ends[k..].iter().copied().min().unwrap_or(stamps[10]);
                let span = |a: u64, b: u64| b.saturating_sub(a) as f64 * period / 1e6;
                [span(stamps[9], at(0)), span(at(0), at(1)), span(at(1), at(2))]
            },
            setup: ms(8, 0),
            copy: ms(7, 9),
        }))
    }

    pub fn destroy(self, gpu: &mut Gpu) {
        unsafe {
            for qp in self.query_pools {
                gpu.device.destroy_query_pool(qp, None);
            }
            for p in [
                self.pyr_pipeline,
                self.beam_pipeline,
                self.schedule_pipeline,
                self.trace_pipeline,
                self.trace_stats_pipeline,
                self.trace_sway_pipeline,
                self.light_pipeline,
                self.mirror_list_pipeline,
                self.sheet_pipeline,
                self.mirror_pipeline,
                self.shade_pipeline,
                self.resolve_pipeline,
                self.holes_pipeline,
                self.hold_pipeline,
            ] {
                gpu.device.destroy_pipeline(p, None);
            }
            gpu.device
                .destroy_pipeline_layout(self.pipeline_layout, None);
            gpu.device.destroy_descriptor_pool(self.dpool, None);
            gpu.device.destroy_sampler(self.history_sampler, None);
            gpu.device.destroy_sampler(self.volume_sampler, None);
            gpu.device.destroy_sampler(self.gas_smooth, None);
            gpu.device
                .destroy_descriptor_set_layout(self.dset_layout, None);
        }
        let [c0, c1] = self.color;
        let [t0, t1] = self.t_img;
        let [n0, n1] = self.t_near;
        for img in [
            c0,
            c1,
            t0,
            t1,
            n0,
            n1,
            self.cloud_volume,
            self.gas_volume,
            self.shaded,
            self.ray_color,
            self.ray_t,
            self.stamp,
            self.gbuf,
            self.gbuf_mirror,
            self.mirror_far,
            self.sheet_top,
            self.sheet_map,
            self.t_hold,
        ] {
            gpu.destroy_image(img);
        }
        for buf in [
            self.beam_buf,
            self.frame_ubo,
            self.lc_buf,
            self.req_buf,
            self.mirror_buf,
            self.pyr_buf,
            self.ray_buf,
            self.hole_args,
            self.tile_lists,
            self.stats_buf,
            self.seen_buf,
        ] {
            gpu.destroy_buffer(buf);
        }
        let [s0, s1] = self.seen_read;
        gpu.destroy_buffer(s0);
        gpu.destroy_buffer(s1);
        let [h0, h1] = self.holes;
        gpu.destroy_buffer(h0);
        gpu.destroy_buffer(h1);
        if let Some(b) = self.materials_buf {
            gpu.destroy_buffer(b);
        }
    }
}
