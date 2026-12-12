//! Gases drawn: smoke and dust as a picture of their own, made afresh
//! every frame from nothing but the gas as it stands, and laid over the
//! finished frame where bodies and particles are.
//!
//! What the gas is - where its grids stand, how much is in each cell - is
//! the simulation's to say; this module knows nothing of that crate. An
//! application hands over each frame what there is to draw ([`GasPuff`]:
//! a grid of cells about the eye, of which there are four - of cells a
//! metre wide, three, nine and twenty-seven). The cells are kept in one
//! image of the trace renderer's, side by side, and sent again only when
//! they have changed; what the shaders are told of each grid goes with
//! the frame's parameters ([`GasParams`]).
//!
//! Each frame, while there is any gas:
//!  - `gas.comp` walks a ray for every fourth pixel each way through all
//!    of it - not stopping at what the frame shows - and writes what the
//!    gas gives and hides along it, where along it the gas lies, and how
//!    far off the ray comes to its first cube of thick gas;
//!  - `gas.frag`, drawn over the frame a tile at a time where there is
//!    gas, lays that over each pixel as far as what the pixel shows (the
//!    frame, or a body drawn before it), and walks the pixel's own ray
//!    through the cubes from where the rays about it came to theirs, to
//!    the first it meets: the smoke's voxels, anchored in the world, a
//!    mass with faces.
//!
//! (The gas was laid over each traced sample, before - shade.comp - and
//! went through the temporal resolve with the surface behind it. A pixel
//! then showed the gas as of its own last sample, up to sixteen frames
//! old and reprojected by the depth of the ground behind: smoke smeared
//! with the background when the camera moved, stood in the picture as the
//! pattern the pixels are traced in, stayed in history where the gas had
//! gone, and made everything seen through it shimmer - and each cure for
//! one of these was a special case in the resolve. Nothing of the gas is
//! in the resolve now: it has no history to be wrong.)
//!
//! What it costs, 2560x1440 on an RTX 2080 Super (headless, the median
//! frame at a sixteenth; `voxel --frames 700 ... --dig 12`,
//! LV_SIM_EVERY=7, 2026-12-10) - the pass that makes the picture, then
//! the draw that lays it over:
//!   one 12 m blast's smoke seen from 24 m, over two fifths of the
//!     frame: 0.32 + 0.45 ms;
//!   the same from the ground 53 m off: 0.11 + 0.13; from 60 m, above
//!     the trees: 0.14 + 0.14; from 150 m: 0.08 + 0.05;
//!   ten of them in a row from above the trees, 90 m off: 0.15 + 0.27;
//!   the eye inside a plume, every pixel of the frame in smoke:
//!     0.23 + 0.39; walking into one at 8 m/s: 0.33 + 0.49.
//! The same whatever share of the frame is traced. Laid over the traced
//! samples, as it was, the one blast from 24 m was 0.16 ms of the shading
//! pass at a sixteenth and 0.53 at a quarter (the frame 1.97 ms for 2.45
//! now, and 3.26 for 3.43), the ten 0.10 and 0.35 (1.96 for 2.27, 3.51
//! for 3.60): at a sixteenth this is three to five times what that was,
//! at a quarter a tenth to a half more. With no gas there is no pass and
//! no draw (the benchmark flight: 2.75 ms before and after).
//!   What bounds it, however many plumes there are: it goes by how much
//! of the frame the smoke is over, not by how many plumes that is. The
//! picture's rays (a sixteenth of the frame's pixels) each go through
//! no more than the four grids - a cell at a time where there is gas, a
//! block of four cells at a time where there is none - and look at no
//! more than 64 cubes' places for their first; and the draw touches a
//! pixel once, with a dozen reads and a walk of seven places at the
//! most.
//!   Where it goes: of the pass, a third is the walk through the gas
//! and two thirds finding each ray's first cube - a cube is looked for
//! wherever there is gas enough within a cell or two, since it is drawn
//! by the gas up to a metre and more to one side of it, and in thin gas
//! beside thick one place in four has one. (Looked for only where the
//! ray's own gas was thick, it was half the price, and cubes came and
//! went by the frame: see gas.comp.) Of the draw, a little under half is
//! the veil - the picture read, the frame's depths about the pixel, the
//! frame's colour and the curve it is shown by - and the rest the cubes.

use crate::bodies::BodyRenderer;
use crate::gpu::{Buffer, Gpu, Image};
use crate::particles::{ParticleFrame, ParticleRenderer};
use crate::types::GasParams;
use anyhow::Result;
use ash::vk;
use gpu_allocator::MemoryLocation;

/// Cells to a grid (x, y, z), how many grids the image has room for, and
/// how many there are: one to each size of cell. A grid's cells are in
/// the image's slot of its number, their tints four slots further on.
pub const GAS_GRID: [u32; 3] = [48, 40, 48];
pub const GAS_SLOTS: usize = 8;
pub const GAS_LEVELS: usize = 4;
const TINTS: usize = 4;

const LAYER_BYTES: usize = (GAS_GRID[0] * GAS_GRID[1] * 4) as usize;
const SLOT_BYTES: usize = LAYER_BYTES * GAS_GRID[2] as usize;

/// The picture of the gases is this many times smaller each way than the
/// frame. (What is in it is smooth - a veil, with no edges of its own:
/// the cubes and what stands in front of the gas are worked out for every
/// pixel of the frame, where it is laid over.)
const LAYER_DIV: u32 = 4;

/// The lumps' pattern repeats after this many metres each way (the field
/// they are cut from fits it, as `gasAsks` reads it - weather.glsl): the
/// eye's place and the lumps' drift are given the shaders within it.
const LATTICE_M: f64 = 64.0;

/// The gases are laid over the frame a tile at a time: a square of this
/// many of their picture's pixels each way (GAS_TILE, gas.vert).
const TILE: u32 = 8;

/// The field the lumps of cubes are cut from is this many cells each way.
const LUMPS: usize = 64;

/// The field the lumps are cut from: a number at each cell of a cube
/// that repeats in every direction, smooth from cell to cell - hills
/// sixteen cells across with hills of eight on them - and of every size
/// as likely as of any other. Four of them, a byte each: one says how
/// much is asked of the gas at a place for a cube to be there, three how
/// far to one side the gas is looked at for it. (The shaders read it at
/// two sizes: weather.glsl, `gasCubeIs`.)
/// (It was waves through one another, worked out where it was wanted: 27
/// sines and cosines a cube, and most of half a millisecond of a frame
/// for the cubes of one blast.)
fn lumps() -> Vec<u8> {
    let n = LUMPS;
    let hash = |x: usize, y: usize, z: usize, seed: u32| -> f32 {
        let mut h = seed.wrapping_mul(0x9E37_79B9) ^ (x as u32).wrapping_mul(0x85EB_CA6B);
        h = (h ^ (h >> 13)).wrapping_mul(0xC2B2_AE35) ^ (y as u32).wrapping_mul(0x27D4_EB2F);
        h = (h ^ (h >> 15)).wrapping_mul(0x1656_67B1) ^ (z as u32).wrapping_mul(0x9E37_79B1);
        h = (h ^ (h >> 13)).wrapping_mul(0x85EB_CA6B);
        ((h ^ (h >> 16)) & 0xFFFF) as f32 / 65535.0
    };
    // (a number at each corner of a lattice `across` cells wide, blended
    // smoothly between them)
    let hills = |p: [usize; 3], across: usize, seed: u32| -> f32 {
        let size = n / across;
        let c = p.map(|v| v / size);
        let f = p.map(|v| {
            let t = (v % size) as f32 / size as f32;
            t * t * (3.0 - 2.0 * t)
        });
        let mut sum = 0.0;
        for k in 0..8usize {
            let q = [0, 1, 2].map(|a| (c[a] + ((k >> a) & 1)) % across);
            let w: f32 = (0..3).map(|a| if (k >> a) & 1 == 1 { f[a] } else { 1.0 - f[a] }).product();
            sum += w * hash(q[0], q[1], q[2], seed + across as u32);
        }
        sum
    };
    let mut out = vec![0u8; n * n * n * 4];
    for channel in 0..4u32 {
        let mut field: Vec<(f32, usize)> = Vec::with_capacity(n * n * n);
        for z in 0..n {
            for y in 0..n {
                for x in 0..n {
                    let p = [x, y, z];
                    field.push((0.62 * hills(p, 4, 17 + 91 * channel) + 0.38 * hills(p, 8, 43 + 91 * channel), x + n * (y + n * z)));
                }
            }
        }
        // (by its place among all of them, not its height: as many cells
        // under a half as over it, under a tenth as over nine tenths)
        field.sort_unstable_by(|a, b| a.0.total_cmp(&b.0));
        for (rank, &(_, i)) in field.iter().enumerate() {
            out[4 * i + channel as usize] = (rank * 256 / field.len()) as u8;
        }
    }
    out
}

/// A grid of gas to draw: all there is of it, of every kind, in cells of
/// one size about the eye.
#[derive(Clone)]
pub struct GasPuff {
    /// Which of the grids: 0 the finest ([`GAS_LEVELS`] of them).
    pub id: u32,
    /// Changes when its cells have.
    pub version: u64,
    /// The grid's low corner (world, metres) and a cell's edge.
    pub origin_m: [f64; 3],
    pub cell_m: f32,
    /// The cells to look at: from `lo` up to (not including) `hi`.
    pub lo: [u32; 3],
    pub hi: [u32; 3],
    /// What a full byte stands for: how much a metre of a cell hides (an
    /// exponent).
    pub full: f32,
    /// The cells hold the gas as it stands and as it stood a step ago:
    /// how far from the one to the other this frame is (0..1).
    pub between: f32,
    /// The simulation's clock (seconds), and how the gas is carried
    /// along (m/s): the lumps it is drawn in go with it.
    pub clock_s: f64,
    pub drift: [f32; 3],
    /// Four bytes a cell, `x + 48 (y + 40 z)`: the square root of what a
    /// metre of it hides over `full`, how much of the sun's light reaches
    /// it - and the same two a step ago.
    pub cells: std::sync::Arc<[u8]>,
    /// Four bytes a cell: its colour, and how much gas there is within
    /// a cell or two of it, as the first byte of `cells` has it - none:
    /// its block of four cells each way has none near it at all.
    pub tints: std::sync::Arc<[u8]>,
}

/// The eye, for [`GasRenderer::prepare`]. (Of it, only where it is is
/// gone by now.)
#[derive(Clone, Copy, Debug)]
pub struct GasView {
    pub eye: [f64; 3],
    pub right: [f32; 3],
    pub up: [f32; 3],
    pub forward: [f32; 3],
    /// tan(fovy / 2), and width over height.
    pub tan: f32,
    pub aspect: f32,
}

impl GasView {
    /// `eye`: where the frame is seen from, metres of the world - the
    /// eye the shaders have (`TraceRenderer::eye`), which is not quite
    /// where the camera was told to be.
    pub fn of(camera: &crate::types::Camera, eye: [f64; 3], aspect: f32) -> Self {
        let m = camera.basis();
        Self {
            eye,
            right: m.x_axis.to_array(),
            up: m.y_axis.to_array(),
            forward: m.z_axis.to_array(),
            tan: (camera.fov_y * 0.5).tan(),
            aspect,
        }
    }
}

pub struct GasRenderer {
    /// The trace renderer's image of the grids' cells.
    image: vk::Image,
    /// Cells on their way to it: a buffer a frame in flight.
    staging: [Buffer; 2],
    /// As of which version each grid of the image is, and which of its
    /// layers (along z) hold anything.
    slots: [Option<(u64, [u32; 2])>; GAS_LEVELS],
    /// What each frame in flight has to send: a slot, and its layers.
    sends: [Vec<(usize, [u32; 2])>; 2],
    /// How far the lumps have drifted (m; each within the lattice), and
    /// the simulation's clock when that was last added to.
    drift: [f64; 3],
    clock: Option<f64>,
    /// Is there gas in the frame of each parity?
    any: [bool; 2],
    /// The gases' picture: what they give and how much they hide along
    /// each of its rays; the same of what lies before the first cube of
    /// gas the ray comes to; and where along the ray the gas lies, and
    /// that cube.
    layer: [Image; 3],
    size: (u32, u32),
    smooth: vk::Sampler,
    nearest: vk::Sampler,
    /// The field the lumps of cubes are cut from (see `lumps`), and the
    /// sampler that reads it round and round.
    lumps: Image,
    around: vk::Sampler,
    set_layout: vk::DescriptorSetLayout,
    pool: vk::DescriptorPool,
    set: vk::DescriptorSet,
    layout: vk::PipelineLayout,
    pass: vk::Pipeline,
    over: vk::Pipeline,
}

const STAGES: vk::ShaderStageFlags = vk::ShaderStageFlags::from_raw(
    vk::ShaderStageFlags::VERTEX.as_raw() | vk::ShaderStageFlags::FRAGMENT.as_raw() | vk::ShaderStageFlags::COMPUTE.as_raw(),
);

impl GasRenderer {
    fn draw_pipeline(gpu: &Gpu, layout: vk::PipelineLayout, format: vk::Format) -> Result<vk::Pipeline> {
        Self::composite_pipeline(gpu, layout, format, crate::shaders::GAS_VERT, crate::shaders::GAS_FRAG)
    }

    pub(crate) fn composite_pipeline(
        gpu: &Gpu, layout: vk::PipelineLayout, format: vk::Format, vert: &[u8], frag: &[u8],
    ) -> Result<vk::Pipeline> {
        let d = &gpu.device;
        gpu.surface_pipeline(vert, frag, |stages| unsafe {
            let vertex_input = vk::PipelineVertexInputStateCreateInfo::default();
            let assembly =
                vk::PipelineInputAssemblyStateCreateInfo::default().topology(vk::PrimitiveTopology::TRIANGLE_STRIP);
            let viewport = vk::PipelineViewportStateCreateInfo::default().viewport_count(1).scissor_count(1);
            let raster = vk::PipelineRasterizationStateCreateInfo::default()
                .polygon_mode(vk::PolygonMode::FILL)
                .cull_mode(vk::CullModeFlags::NONE)
                .line_width(1.0);
            let multisample =
                vk::PipelineMultisampleStateCreateInfo::default().rasterization_samples(vk::SampleCountFlags::TYPE_1);
            // (what the shader puts out is the light the gas adds, and
            // how much of what is there already shows through it; the
            // image's fourth component is left as it is)
            let blend_att = [vk::PipelineColorBlendAttachmentState::default()
                .blend_enable(true)
                .src_color_blend_factor(vk::BlendFactor::ONE)
                .dst_color_blend_factor(vk::BlendFactor::SRC_ALPHA)
                .color_blend_op(vk::BlendOp::ADD)
                .src_alpha_blend_factor(vk::BlendFactor::ZERO)
                .dst_alpha_blend_factor(vk::BlendFactor::ONE)
                .alpha_blend_op(vk::BlendOp::ADD)
                .color_write_mask(vk::ColorComponentFlags::R | vk::ColorComponentFlags::G | vk::ColorComponentFlags::B)];
            let blend = vk::PipelineColorBlendStateCreateInfo::default().attachments(&blend_att);
            let dynamic = [vk::DynamicState::VIEWPORT, vk::DynamicState::SCISSOR];
            let dynamic_state = vk::PipelineDynamicStateCreateInfo::default().dynamic_states(&dynamic);
            let formats = [format];
            let mut rendering = vk::PipelineRenderingCreateInfo::default().color_attachment_formats(&formats);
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
        unsafe { gpu.device.destroy_pipeline(std::mem::replace(&mut self.over, next), None); }
        Ok(())
    }

    /// `image`: the trace renderer's (`TraceRenderer::gas_image`);
    /// `frame_layout`: the layout of its descriptor sets; `frame`: the
    /// size of the frames it traces; `format`: of the images the gas will
    /// be laid over; `body_depth`: the depths of the bodies drawn onto
    /// those before it (`BodyRenderer::depth_view`).
    pub fn new(
        gpu: &mut Gpu,
        image: vk::Image,
        frame_layout: vk::DescriptorSetLayout,
        frame: (u32, u32),
        format: vk::Format,
        body_depth: vk::ImageView,
    ) -> Result<Self> {
        let stage = |gpu: &mut Gpu| {
            gpu.create_buffer(
                "gas-staging",
                (SLOT_BYTES * GAS_SLOTS) as u64,
                vk::BufferUsageFlags::TRANSFER_SRC,
                MemoryLocation::CpuToGpu,
            )
        };
        let staging = [stage(gpu)?, stage(gpu)?];
        let size = (frame.0.div_ceil(LAYER_DIV).max(1), frame.1.div_ceil(LAYER_DIV).max(1));
        // (written by a pass, read by draws - and cleared once, below)
        let usage = vk::ImageUsageFlags::STORAGE | vk::ImageUsageFlags::SAMPLED | vk::ImageUsageFlags::TRANSFER_DST;
        let half = vk::Format::R16G16B16A16_SFLOAT;
        let lumps = gpu.create_volume_rgba8("gas-lumps", [LUMPS as u32; 3], &lumps())?;
        let layer = [
            gpu.create_storage_image("gas-light", size.0, size.1, half, usage)?,
            gpu.create_storage_image("gas-front", size.0, size.1, half, usage)?,
            // (where the gas lies is kept as sums over it, of depths and
            // of their squares: sixteen bits lose what the one is less
            // the other)
            gpu.create_storage_image("gas-depth", size.0, size.1, vk::Format::R32G32B32A32_SFLOAT, usage)?,
        ];
        // (they are read by whatever is drawn over a frame, gas in it or
        // not: in the layout they are kept in from the first)
        let raws = [layer[0].raw, layer[1].raw, layer[2].raw];
        gpu.one_shot(|d, cb| unsafe {
            let barriers = raws.map(|raw| {
                vk::ImageMemoryBarrier2::default()
                    .src_stage_mask(vk::PipelineStageFlags2::TOP_OF_PIPE)
                    .dst_stage_mask(vk::PipelineStageFlags2::CLEAR)
                    .dst_access_mask(vk::AccessFlags2::TRANSFER_WRITE)
                    .old_layout(vk::ImageLayout::UNDEFINED)
                    .new_layout(vk::ImageLayout::GENERAL)
                    .image(raw)
                    .subresource_range(crate::renderer::COLOR_SUBRANGE)
            });
            d.cmd_pipeline_barrier2(cb, &vk::DependencyInfo::default().image_memory_barriers(&barriers));
            for raw in raws {
                d.cmd_clear_color_image(
                    cb,
                    raw,
                    vk::ImageLayout::GENERAL,
                    &vk::ClearColorValue { float32: [0.0; 4] },
                    &[crate::renderer::COLOR_SUBRANGE],
                );
            }
            let ready = vk::MemoryBarrier2::default()
                .src_stage_mask(vk::PipelineStageFlags2::CLEAR)
                .src_access_mask(vk::AccessFlags2::TRANSFER_WRITE)
                .dst_stage_mask(vk::PipelineStageFlags2::COMPUTE_SHADER | vk::PipelineStageFlags2::FRAGMENT_SHADER)
                .dst_access_mask(vk::AccessFlags2::SHADER_READ | vk::AccessFlags2::SHADER_WRITE);
            d.cmd_pipeline_barrier2(cb, &vk::DependencyInfo::default().memory_barriers(std::slice::from_ref(&ready)));
        })?;
        unsafe {
            let d = &gpu.device;
            let sampler = |filter| {
                d.create_sampler(
                    &vk::SamplerCreateInfo::default()
                        .mag_filter(filter)
                        .min_filter(filter)
                        .mipmap_mode(vk::SamplerMipmapMode::NEAREST)
                        .address_mode_u(vk::SamplerAddressMode::CLAMP_TO_EDGE)
                        .address_mode_v(vk::SamplerAddressMode::CLAMP_TO_EDGE)
                        .address_mode_w(vk::SamplerAddressMode::CLAMP_TO_EDGE),
                    None,
                )
            };
            let (smooth, nearest) = (sampler(vk::Filter::LINEAR)?, sampler(vk::Filter::NEAREST)?);
            let around = d.create_sampler(
                &vk::SamplerCreateInfo::default()
                    .mag_filter(vk::Filter::LINEAR)
                    .min_filter(vk::Filter::LINEAR)
                    .mipmap_mode(vk::SamplerMipmapMode::NEAREST)
                    .address_mode_u(vk::SamplerAddressMode::REPEAT)
                    .address_mode_v(vk::SamplerAddressMode::REPEAT)
                    .address_mode_w(vk::SamplerAddressMode::REPEAT),
                None,
            )?;
            // 0-2: the picture, read; 3-5: the same, written; 6: the
            // bodies' depths; 7: the lumps
            let binding = |b: u32, ty| {
                vk::DescriptorSetLayoutBinding::default().binding(b).descriptor_type(ty).descriptor_count(1).stage_flags(STAGES)
            };
            let sampled = vk::DescriptorType::COMBINED_IMAGE_SAMPLER;
            let bindings = [
                binding(0, sampled),
                binding(1, sampled),
                binding(2, sampled),
                binding(3, vk::DescriptorType::STORAGE_IMAGE),
                binding(4, vk::DescriptorType::STORAGE_IMAGE),
                binding(5, vk::DescriptorType::STORAGE_IMAGE),
                binding(6, sampled),
                binding(7, sampled),
            ];
            let set_layout =
                d.create_descriptor_set_layout(&vk::DescriptorSetLayoutCreateInfo::default().bindings(&bindings), None)?;
            let pool = d.create_descriptor_pool(
                &vk::DescriptorPoolCreateInfo::default().max_sets(1).pool_sizes(&[
                    vk::DescriptorPoolSize { ty: sampled, descriptor_count: 5 },
                    vk::DescriptorPoolSize { ty: vk::DescriptorType::STORAGE_IMAGE, descriptor_count: 3 },
                ]),
                None,
            )?;
            let set =
                d.allocate_descriptor_sets(&vk::DescriptorSetAllocateInfo::default().descriptor_pool(pool).set_layouts(&[set_layout]))?
                    [0];
            let read = layer.each_ref().map(|i| {
                [vk::DescriptorImageInfo::default().sampler(smooth).image_view(i.view).image_layout(vk::ImageLayout::GENERAL)]
            });
            let write = layer
                .each_ref()
                .map(|i| [vk::DescriptorImageInfo::default().image_view(i.view).image_layout(vk::ImageLayout::GENERAL)]);
            let depth = [vk::DescriptorImageInfo::default()
                .sampler(nearest)
                .image_view(body_depth)
                .image_layout(vk::ImageLayout::DEPTH_STENCIL_READ_ONLY_OPTIMAL)];
            let mut writes: Vec<vk::WriteDescriptorSet> = Vec::new();
            for b in 0..3 {
                writes.push(
                    vk::WriteDescriptorSet::default().dst_set(set).dst_binding(b as u32).descriptor_type(sampled).image_info(&read[b]),
                );
                writes.push(
                    vk::WriteDescriptorSet::default()
                        .dst_set(set)
                        .dst_binding(3 + b as u32)
                        .descriptor_type(vk::DescriptorType::STORAGE_IMAGE)
                        .image_info(&write[b]),
                );
            }
            writes.push(vk::WriteDescriptorSet::default().dst_set(set).dst_binding(6).descriptor_type(sampled).image_info(&depth));
            let field = [vk::DescriptorImageInfo::default()
                .sampler(around)
                .image_view(lumps.view)
                .image_layout(vk::ImageLayout::SHADER_READ_ONLY_OPTIMAL)];
            writes.push(vk::WriteDescriptorSet::default().dst_set(set).dst_binding(7).descriptor_type(sampled).image_info(&field));
            d.update_descriptor_sets(&writes, &[]);

            let push = [vk::PushConstantRange::default().stage_flags(STAGES).size(24)];
            let layouts = [frame_layout, set_layout];
            let layout = d.create_pipeline_layout(
                &vk::PipelineLayoutCreateInfo::default().set_layouts(&layouts).push_constant_ranges(&push),
                None,
            )?;
            let entry = std::ffi::CStr::from_bytes_with_nul(b"main\0")?;
            let comp = gpu.create_shader_module(crate::shaders::GAS)?;
            let pass = d
                .create_compute_pipelines(
                    gpu.pipeline_cache(),
                    &[vk::ComputePipelineCreateInfo::default()
                        .stage(vk::PipelineShaderStageCreateInfo::default().stage(vk::ShaderStageFlags::COMPUTE).module(comp).name(entry))
                        .layout(layout)],
                    None,
                )
                .map_err(|(_, e)| e)?[0];
            d.destroy_shader_module(comp, None);

            let over = Self::draw_pipeline(gpu, layout, format)?;

            Ok(Self {
                image,
                staging,
                slots: [None; GAS_LEVELS],
                sends: [Vec::new(), Vec::new()],
                drift: [0.0; 3],
                clock: None,
                any: [false; 2],
                layer,
                size,
                smooth,
                nearest,
                lumps,
                around,
                set_layout,
                pool,
                set,
                layout,
                pass,
                over,
            })
        }
    }

    /// Update the depth sampled behind the gas after a swapchain resize, with the device idle.
    pub fn set_body_depth(&self, gpu: &Gpu, body_depth: vk::ImageView) {
        let info = [vk::DescriptorImageInfo::default().sampler(self.nearest).image_view(body_depth)
            .image_layout(vk::ImageLayout::DEPTH_STENCIL_READ_ONLY_OPTIMAL)];
        unsafe { gpu.device.update_descriptor_sets(&[vk::WriteDescriptorSet::default().dst_set(self.set)
            .dst_binding(6).descriptor_type(vk::DescriptorType::COMBINED_IMAGE_SAMPLER).image_info(&info)], &[]); }
    }

    /// The layout of the set the gases' picture is read through, and the
    /// set: for whatever else is drawn over a frame and is to be veiled
    /// by the gas in front of it (particle.frag).
    pub fn set_layout(&self) -> vk::DescriptorSetLayout {
        self.set_layout
    }

    pub fn set(&self) -> vk::DescriptorSet {
        self.set
    }

    /// Is there gas in the frame of `parity` (as `prepare` was told)?
    pub fn any(&self, parity: usize) -> bool {
        self.any[parity & 1]
    }

    /// What the frame of this `parity` is told of the grids `puffs`, seen
    /// from `view`: to be given to the trace renderer (`set_gases`). The
    /// cells of those that have changed are made ready to send
    /// ([`Self::record_sends`]).
    pub fn prepare(&mut self, parity: usize, view: &GasView, puffs: &[GasPuff]) -> GasParams {
        let parity = parity & 1;
        self.sends[parity].clear();
        let mut out = GasParams::default();
        let mut any = false;
        for level in 0..GAS_LEVELS {
            let Some(p) = puffs.iter().find(|p| {
                p.id as usize == level
                    && p.cells.len() == SLOT_BYTES
                    && p.tints.len() == SLOT_BYTES
                    && (0..3).all(|a| p.lo[a] < p.hi[a] && p.hi[a] <= GAS_GRID[a])
            }) else {
                // (none of this size: what the image holds of it is not
                // looked at, and is sent afresh when there is some again)
                self.slots[level] = None;
                continue;
            };
            // The layers that are looked at: those of its cells and one
            // more either way, read where a ray's place lies between two.
            // Sent with them, empty, are whichever of the layers sent
            // last time are not among them: the image holds nothing of
            // the gas that is not there now. (All 48 layers of every
            // grid, every time a step of the gas arrived, were 2.2 MB
            // copied on the frame's own thread.)
            let now = [p.lo[2].saturating_sub(1), (p.hi[2] + 1).min(GAS_GRID[2])];
            if self.slots[level].is_none_or(|(version, _)| version != p.version) {
                let send = match self.slots[level] {
                    Some((_, had)) => [had[0].min(now[0]), had[1].max(now[1])],
                    None => [0, GAS_GRID[2]],
                };
                if let Some(to) = self.staging[parity].mapped_slice_mut() {
                    let layers = send[0] as usize * LAYER_BYTES..send[1] as usize * LAYER_BYTES;
                    for (slot, bytes) in [(level, &p.cells), (level + TINTS, &p.tints)] {
                        to[slot * SLOT_BYTES + layers.start..slot * SLOT_BYTES + layers.end].copy_from_slice(&bytes[layers.clone()]);
                        self.sends[parity].push((slot, send));
                    }
                    self.slots[level] = Some((p.version, now));
                }
            }
            if self.slots[level].is_none() {
                continue;
            }
            any = true;
            let low = [0, 1, 2].map(|a| (p.origin_m[a] - view.eye[a]) as f32);
            out.lo[level] = [low[0], low[1], low[2], p.cell_m];
            out.from[level] = [p.lo[0] as f32, p.lo[1] as f32, p.lo[2] as f32, level as f32];
            out.upto[level] = [p.hi[0] as f32, p.hi[1] as f32, p.hi[2] as f32, p.full];
            out.n[1] = p.between.clamp(0.0, 1.0);
        }
        // The lumps go with the gas: as far as it has been carried since
        // the last frame, by the simulation's clock.
        if let Some(p) = puffs.first() {
            let dt = self.clock.map_or(0.0, |was| (p.clock_s - was).clamp(0.0, 0.1));
            self.clock = Some(p.clock_s);
            for a in 0..3 {
                self.drift[a] = (self.drift[a] + p.drift[a] as f64 * dt).rem_euclid(LATTICE_M);
            }
        }
        out.n[0] = if any { GAS_LEVELS as f32 } else { 0.0 };
        // (where the eye is among the cubes the gas is drawn in, which
        // are the world's: its place within the lattice - worked out
        // here, where the eye's place is known to more than a float
        // holds of it thirty kilometres out)
        let eye = view.eye.map(|c| c.rem_euclid(LATTICE_M) as f32);
        out.more[0] = [eye[0], eye[1], eye[2], 0.0];
        out.more[1] = [self.drift[0] as f32, self.drift[1] as f32, self.drift[2] as f32, 0.0];
        self.any[parity] = any;
        out
    }

    /// Send the cells [`Self::prepare`] made ready. Before the frame's
    /// passes are recorded, outside any render pass.
    pub fn record_sends(&self, d: &ash::Device, cb: vk::CommandBuffer, parity: usize) {
        let parity = parity & 1;
        if self.sends[parity].is_empty() {
            return;
        }
        let range = vk::ImageSubresourceRange {
            aspect_mask: vk::ImageAspectFlags::COLOR,
            base_mip_level: 0,
            level_count: 1,
            base_array_layer: 0,
            layer_count: 1,
        };
        unsafe {
            let to = |old, new, sa, da, ss, ds| {
                let b = [vk::ImageMemoryBarrier2::default()
                    .old_layout(old)
                    .new_layout(new)
                    .src_access_mask(sa)
                    .dst_access_mask(da)
                    .src_stage_mask(ss)
                    .dst_stage_mask(ds)
                    .image(self.image)
                    .subresource_range(range)];
                d.cmd_pipeline_barrier2(cb, &vk::DependencyInfo::default().image_memory_barriers(&b));
            };
            to(
                vk::ImageLayout::SHADER_READ_ONLY_OPTIMAL,
                vk::ImageLayout::TRANSFER_DST_OPTIMAL,
                vk::AccessFlags2::SHADER_READ,
                vk::AccessFlags2::TRANSFER_WRITE,
                vk::PipelineStageFlags2::ALL_COMMANDS,
                vk::PipelineStageFlags2::COPY,
            );
            let copies: Vec<vk::BufferImageCopy> = self.sends[parity]
                .iter()
                .filter(|(_, z)| z[1] > z[0])
                .map(|&(slot, z)| vk::BufferImageCopy {
                    buffer_offset: (slot * SLOT_BYTES + z[0] as usize * LAYER_BYTES) as u64,
                    buffer_row_length: 0,
                    buffer_image_height: 0,
                    image_subresource: vk::ImageSubresourceLayers {
                        aspect_mask: vk::ImageAspectFlags::COLOR,
                        mip_level: 0,
                        base_array_layer: 0,
                        layer_count: 1,
                    },
                    image_offset: vk::Offset3D { x: (slot as u32 * GAS_GRID[0]) as i32, y: 0, z: z[0] as i32 },
                    image_extent: vk::Extent3D { width: GAS_GRID[0], height: GAS_GRID[1], depth: z[1] - z[0] },
                })
                .collect();
            if !copies.is_empty() {
                d.cmd_copy_buffer_to_image(cb, self.staging[parity].raw, self.image, vk::ImageLayout::TRANSFER_DST_OPTIMAL, &copies);
            }
            to(
                vk::ImageLayout::TRANSFER_DST_OPTIMAL,
                vk::ImageLayout::SHADER_READ_ONLY_OPTIMAL,
                vk::AccessFlags2::TRANSFER_WRITE,
                vk::AccessFlags2::SHADER_READ,
                vk::PipelineStageFlags2::COPY,
                vk::PipelineStageFlags2::ALL_COMMANDS,
            );
        }
    }

    /// Make the gases' picture for the frame of `parity` (whose set is
    /// `frame_set`), if there is any gas in it. Outside any render pass.
    /// It reads nothing the frame's own passes write, and leaves no
    /// barrier behind it: it can be recorded with what runs beside the
    /// frame's rays (`TraceRenderer::record_beside`) - see
    /// [`layer_beside`].
    pub fn record_layer(&self, d: &ash::Device, cb: vk::CommandBuffer, frame_set: vk::DescriptorSet, parity: usize) {
        if !self.any(parity) {
            return;
        }
        unsafe {
            d.cmd_bind_pipeline(cb, vk::PipelineBindPoint::COMPUTE, self.pass);
            d.cmd_bind_descriptor_sets(cb, vk::PipelineBindPoint::COMPUTE, self.layout, 0, &[frame_set, self.set], &[]);
            d.cmd_dispatch(cb, self.size.0.div_ceil(8), self.size.1.div_ceil(8), 1);
        }
    }

    /// Lay the gases over `target` (in the layout COLOR_ATTACHMENT_OPTIMAL,
    /// showing the frame of `parity` on its part `area`), as far in each
    /// pixel as what the frame shows there - or, with `bodies`, a body
    /// drawn over it (whose depths are then in the layout this reads
    /// them in: `BodyRenderer::depth_to_read`). After `record_layer`.
    #[allow(clippy::too_many_arguments)]
    pub fn record_over(
        &self,
        d: &ash::Device,
        cb: vk::CommandBuffer,
        frame_set: vk::DescriptorSet,
        parity: usize,
        target: vk::ImageView,
        area: vk::Rect2D,
        bodies: bool,
    ) {
        if !self.any(parity) {
            return;
        }
        unsafe {
            // (what the pass that made the picture wrote, the shaders
            // here read)
            let mem = [vk::MemoryBarrier2::default()
                .src_stage_mask(vk::PipelineStageFlags2::COMPUTE_SHADER)
                .src_access_mask(vk::AccessFlags2::SHADER_WRITE)
                .dst_stage_mask(vk::PipelineStageFlags2::VERTEX_SHADER | vk::PipelineStageFlags2::FRAGMENT_SHADER)
                .dst_access_mask(vk::AccessFlags2::SHADER_READ)];
            d.cmd_pipeline_barrier2(cb, &vk::DependencyInfo::default().memory_barriers(&mem));
            let attachments = [vk::RenderingAttachmentInfo::default()
                .image_view(target)
                .image_layout(vk::ImageLayout::COLOR_ATTACHMENT_OPTIMAL)
                .load_op(vk::AttachmentLoadOp::LOAD)
                .store_op(vk::AttachmentStoreOp::STORE)];
            d.cmd_begin_rendering(cb, &vk::RenderingInfo::default().render_area(area).layer_count(1).color_attachments(&attachments));
            d.cmd_set_viewport(
                cb,
                0,
                &[vk::Viewport {
                    x: area.offset.x as f32,
                    y: area.offset.y as f32,
                    width: area.extent.width as f32,
                    height: area.extent.height as f32,
                    min_depth: 0.0,
                    max_depth: 1.0,
                }],
            );
            d.cmd_set_scissor(cb, 0, &[area]);
            d.cmd_bind_pipeline(cb, vk::PipelineBindPoint::GRAPHICS, self.over);
            d.cmd_bind_descriptor_sets(cb, vk::PipelineBindPoint::GRAPHICS, self.layout, 0, &[frame_set, self.set], &[]);
            let mut push = [0u8; 24];
            let size = [area.extent.width as f32, area.extent.height as f32, area.offset.x as f32, area.offset.y as f32];
            push[..16].copy_from_slice(bytemuck::cast_slice(&size));
            push[16..20].copy_from_slice(&(bodies as u32).to_ne_bytes());
            // Drawn tile by tile - a square of TILE of the picture's
            // pixels each - and a tile with no gas in it not at all: the
            // vertex shader looks (gas.vert). (One triangle over the
            // whole frame, every pixel finding out for itself that there
            // was no gas in it, was 0.08 ms of a frame.)
            let tiles = (self.size.0.div_ceil(TILE), self.size.1.div_ceil(TILE));
            push[20..24].copy_from_slice(&tiles.0.to_ne_bytes());
            d.cmd_push_constants(cb, self.layout, STAGES, 0, &push);
            d.cmd_draw(cb, 4, tiles.0 * tiles.1, 0, 0);
            d.cmd_end_rendering(cb);
        }
    }

    pub fn destroy(self, gpu: &mut Gpu) {
        unsafe {
            gpu.device.destroy_pipeline(self.pass, None);
            gpu.device.destroy_pipeline(self.over, None);
            gpu.device.destroy_pipeline_layout(self.layout, None);
            gpu.device.destroy_descriptor_pool(self.pool, None);
            gpu.device.destroy_descriptor_set_layout(self.set_layout, None);
            gpu.device.destroy_sampler(self.smooth, None);
            gpu.device.destroy_sampler(self.nearest, None);
            gpu.device.destroy_sampler(self.around, None);
        }
        gpu.destroy_image(self.lumps);
        let [a, b] = self.staging;
        gpu.destroy_buffer(a);
        gpu.destroy_buffer(b);
        for image in self.layer {
            gpu.destroy_image(image);
        }
    }
}

/// Is the gases' picture made beside the frame's rays? Only if
/// LV_GAS_BESIDE is set: as it is, it is made after the frame, with what
/// is drawn over it - where what it costs by itself is timed (the first
/// of `PassTimes::effects_parts`).
/// (Beside the rays it could have had for nothing what their stragglers
/// leave idle of the GPU. It did not: one blast's smoke from 24 m, at a
/// sixteenth, two runs each way - the frame 2.15 and 2.21 ms with it
/// beside the rays, whose pass was 0.77 for 0.57; 2.19 and 2.24 with it
/// after, and the slowest hundredth of the frames better so, 2.74 and
/// 2.89 for 3.06 and 3.29.)
pub fn layer_beside() -> bool {
    static BESIDE: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *BESIDE.get_or_init(|| std::env::var_os("LV_GAS_BESIDE").is_some())
}

/// What is drawn over a finished frame, and the one order it is drawn
/// in: the bodies (and their shadows on the world); the gases, over the
/// world and the bodies, each pixel as far as what it shows; the
/// particles, each veiled by what gas is in front of it. The headless
/// renderer and the viewer both draw by this, so that neither can come to
/// draw otherwise than the other.
pub struct OverFrame<'a> {
    pub bodies: &'a BodyRenderer,
    /// How many bodies `BodyRenderer::upload` took for the frame.
    pub body_count: u32,
    pub gas: &'a GasRenderer,
    pub particles: &'a ParticleRenderer,
    pub draws: &'a ParticleFrame,
}

impl OverFrame<'_> {
    /// Is there anything to draw over the frame of `parity`?
    pub fn any(&self, parity: usize) -> bool {
        !self.draws.is_empty() || self.body_count > 0 || self.bodies.has_meshes(parity)
            || self.bodies.has_crowd(parity) || self.gas.any(parity)
    }

    /// The gases' picture for the frame, if it is to be made with the
    /// work that runs beside the frame's rays
    /// (`TraceRenderer::record_beside`; [`layer_beside`]).
    pub fn record_beside(&self, d: &ash::Device, cb: vk::CommandBuffer, frame_set: vk::DescriptorSet, parity: usize) {
        self.bodies.record_formation_light(d, cb, frame_set, parity);
        if self.body_count != 0 {
            self.bodies.record_lighting(d, cb, frame_set, parity);
        }
        if layer_beside() {
            self.gas.record_layer(d, cb, frame_set, parity);
        }
    }

    /// The gases' picture for the frame, if it was not made beside the
    /// frame's rays: to be recorded outside any render pass, before
    /// [`Self::record`].
    pub fn record_layer(&self, d: &ash::Device, cb: vk::CommandBuffer, frame_set: vk::DescriptorSet, parity: usize) {
        if !layer_beside() {
            self.gas.record_layer(d, cb, frame_set, parity);
        }
    }

    /// Draw it all onto `target`, which is in the layout
    /// COLOR_ATTACHMENT_OPTIMAL and shows the frame of `parity` (whose
    /// set is `frame_set`) on its part `area`. `mark`: called where the
    /// bodies end (1) and where the gases do (2), for whoever times them
    /// (`TraceRenderer::timed_effects`).
    #[allow(clippy::too_many_arguments)]
    pub fn record(
        &self,
        d: &ash::Device,
        cb: vk::CommandBuffer,
        frame_set: vk::DescriptorSet,
        parity: usize,
        target: vk::ImageView,
        area: vk::Rect2D,
        mark: &dyn Fn(u32),
    ) {
        self.record_with_grid(d, cb, frame_set, parity, target, area, mark, None);
    }

    /// The optional work plane needs the same depths as the gas layer.
    /// Request a store only when a subsequent pass will actually use it.
    #[allow(clippy::too_many_arguments)]
    pub fn record_with_grid(
        &self,
        d: &ash::Device,
        cb: vk::CommandBuffer,
        frame_set: vk::DescriptorSet,
        parity: usize,
        target: vk::ImageView,
        area: vk::Rect2D,
        mark: &dyn Fn(u32),
        grid: Option<(&crate::grid::GridRenderer, crate::grid::Projection)>,
    ) {
        self.record_with_guides(d,cb,frame_set,parity,target,area,mark,grid,None);
    }

    /// Editor-only guides sample the depths after simulation rendering.
    #[allow(clippy::too_many_arguments)]
    pub fn record_with_guides(
        &self,
        d: &ash::Device,
        cb: vk::CommandBuffer,
        frame_set: vk::DescriptorSet,
        parity: usize,
        target: vk::ImageView,
        area: vk::Rect2D,
        mark: &dyn Fn(u32),
        grid: Option<(&crate::grid::GridRenderer, crate::grid::Projection)>,
        ghost: Option<(&crate::ghost::Renderer, crate::ghost::Draw)>,
    ) {
        let keep_depth = self.gas.any(parity) || grid.is_some() || ghost.is_some();
        let drawn = self.bodies.record_lit(d, cb, frame_set, parity, target, area, self.body_count, keep_depth);
        mark(1);
        if keep_depth {
            self.bodies.depth_to_read(d, cb, drawn);
            self.gas.record_over(d, cb, frame_set, parity, target, area, drawn);
        }
        mark(2);
        self.particles.record(d, cb, frame_set, self.gas.set(), parity, target, area, self.draws);
        if let Some((grid, projection)) = grid {
            grid.record(d, cb, [frame_set, self.gas.set()], target, area, drawn, projection);
        }
        if let Some((renderer, preview)) = ghost {
            renderer.record(d, cb, [frame_set, self.gas.set()], target, area, drawn, preview);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_lumps_field_is_even_and_smooth_and_goes_round() {
        let field = lumps();
        let n = LUMPS;
        assert_eq!(field.len(), n * n * n * 4);
        for channel in 0..4 {
            let at = |x: usize, y: usize, z: usize| field[4 * ((x % n) + n * ((y % n) + n * (z % n))) + channel] as i32;
            // as many cells in each quarter of the range as in any other
            let mut quarters = [0usize; 4];
            for i in 0..n * n * n {
                quarters[field[4 * i + channel] as usize / 64] += 1;
            }
            assert!(quarters.iter().all(|&q| q == n * n * n / 4), "channel {channel}: {quarters:?}");
            // smooth from cell to cell - across the cube's sides too,
            // where it begins again
            let mut most = 0;
            for z in 0..n {
                for y in 0..n {
                    for x in 0..n {
                        let here = at(x, y, z);
                        most = most.max((at(x + 1, y, z) - here).abs()).max((at(x, y + 1, z) - here).abs()).max((at(x, y, z + 1) - here).abs());
                    }
                }
            }
            // (a third of the range at the most - where the hills are
            // steepest, about their middle height, which is where most
            // of the cells are)
            assert!(most < 100, "channel {channel}: a step of {most} of 255 from one cell to the next");
        }
    }
}
