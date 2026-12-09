//! Gases drawn: puffs of smoke and dust as voxels - cubes that are there
//! or are not, as many as there is gas (see `shaders/gas.frag`).
//!
//! What a puff is - where its grid stands, how much is in each cell - is
//! the simulation's to say; this module knows nothing of that crate. An
//! application hands over each frame what there is to draw ([`GasPuff`]).
//! The cells of every puff are kept in one image on the GPU, side by side,
//! and a puff's cells are sent again only when they have changed.

use crate::gpu::{Buffer, Gpu, Image};
use anyhow::Result;
use ash::vk;
use gpu_allocator::MemoryLocation;

/// Cells to a puff's grid (x, y, z), and how many puffs there may be.
pub const GAS_GRID: [u32; 3] = [48, 40, 48];
pub const GAS_SLOTS: usize = 4;

const SLOT_BYTES: usize = (GAS_GRID[0] * GAS_GRID[1] * GAS_GRID[2] * 4) as usize;

/// A puff of gas to draw.
#[derive(Clone)]
pub struct GasPuff {
    /// The same from frame to frame for the same puff.
    pub id: u32,
    /// Changes when its cells have.
    pub version: u64,
    /// The grid's low corner (world, metres) and a cell's edge.
    pub origin_m: [f64; 3],
    pub cell_m: f32,
    /// The cells that hold any: from `lo` up to (not including) `hi`.
    pub lo: [u32; 3],
    pub hi: [u32; 3],
    pub colour: [f32; 3],
    /// How much a metre of it at density 1 hides (an exponent).
    pub thick: f32,
    /// The density a full byte stands for.
    pub full: f32,
    /// Four bytes a cell, `x + 48 (y + 40 z)`: the square root of its
    /// density over `full`, how much of the sun's light reaches it, and
    /// two to spare.
    pub cells: std::sync::Arc<[u8]>,
}

/// The eye, for [`GasRenderer::prepare`].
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
    pub fn of(camera: &crate::types::Camera, aspect: f32) -> Self {
        let m = camera.basis();
        let p = camera.pos;
        Self {
            eye: [p.x as f64, p.y as f64, p.z as f64],
            right: m.x_axis.to_array(),
            up: m.y_axis.to_array(),
            forward: m.z_axis.to_array(),
            tan: (camera.fov_y * 0.5).tan(),
            aspect,
        }
    }
}

/// A puff as a frame draws it: what the shader is given (all but the
/// size of what is drawn to and how fine its cubes are), where on the
/// picture it can show (-1..1 each way: x0, y0, x1, y1), how far off its
/// nearest cell is (m), a pixel's width at a metre off over the picture's
/// height, and where its grid's corner is in the world, in cells.
#[derive(Clone, Copy)]
struct Pass {
    push: [f32; 16],
    rect: [f32; 4],
    near_m: f32,
    scale: f32,
    corner: [f64; 3],
}

pub struct GasRenderer {
    layout: vk::PipelineLayout,
    pipeline: vk::Pipeline,
    set_layout: vk::DescriptorSetLayout,
    pool: vk::DescriptorPool,
    set: vk::DescriptorSet,
    sampler: vk::Sampler,
    smooth: vk::Sampler,
    volume: Image,
    /// Cells on their way to the image: a buffer a frame in flight.
    staging: [Buffer; 2],
    /// Which puff each grid of the image is, and as of which version.
    slots: [Option<(u32, u64)>; GAS_SLOTS],
    /// The grids each frame in flight has to send, and what it draws.
    sends: [Vec<usize>; 2],
    passes: [Vec<Pass>; 2],
    /// (diagnostic, LV_GAS_NO_EDGE: a puff ends at whatever depth each
    /// pixel holds, edge or no - what it was found to shimmer by)
    no_edge: bool,
}

const STAGES: vk::ShaderStageFlags =
    vk::ShaderStageFlags::from_raw(vk::ShaderStageFlags::VERTEX.as_raw() | vk::ShaderStageFlags::FRAGMENT.as_raw());

impl GasRenderer {
    /// `frame_layout`: the layout of the trace renderer's descriptor sets
    /// (its frame parameters and depths are what the shader reads).
    /// `format`: of the images that will be drawn to.
    pub fn new(gpu: &mut Gpu, frame_layout: vk::DescriptorSetLayout, format: vk::Format) -> Result<Self> {
        let dims = [GAS_GRID[0] * GAS_SLOTS as u32, GAS_GRID[1], GAS_GRID[2]];
        let volume = gpu.create_volume_rgba8("gas", dims, &vec![0u8; SLOT_BYTES * GAS_SLOTS])?;
        let stage = |gpu: &mut Gpu| {
            gpu.create_buffer(
                "gas-staging",
                (SLOT_BYTES * GAS_SLOTS) as u64,
                vk::BufferUsageFlags::TRANSFER_SRC,
                MemoryLocation::CpuToGpu,
            )
        };
        let staging = [stage(gpu)?, stage(gpu)?];
        unsafe {
            let d = &gpu.device;
            let sampler = d.create_sampler(
                &vk::SamplerCreateInfo::default()
                    .mag_filter(vk::Filter::NEAREST)
                    .min_filter(vk::Filter::NEAREST)
                    .mipmap_mode(vk::SamplerMipmapMode::NEAREST)
                    .address_mode_u(vk::SamplerAddressMode::CLAMP_TO_EDGE)
                    .address_mode_v(vk::SamplerAddressMode::CLAMP_TO_EDGE)
                    .address_mode_w(vk::SamplerAddressMode::CLAMP_TO_EDGE),
                None,
            )?;
            // (the same cells again, read smoothly from one to the next)
            let smooth = d.create_sampler(
                &vk::SamplerCreateInfo::default()
                    .mag_filter(vk::Filter::LINEAR)
                    .min_filter(vk::Filter::LINEAR)
                    .mipmap_mode(vk::SamplerMipmapMode::NEAREST)
                    .address_mode_u(vk::SamplerAddressMode::CLAMP_TO_EDGE)
                    .address_mode_v(vk::SamplerAddressMode::CLAMP_TO_EDGE)
                    .address_mode_w(vk::SamplerAddressMode::CLAMP_TO_EDGE),
                None,
            )?;
            let bindings = [0u32, 1].map(|b| {
                vk::DescriptorSetLayoutBinding::default()
                    .binding(b)
                    .descriptor_type(vk::DescriptorType::COMBINED_IMAGE_SAMPLER)
                    .descriptor_count(1)
                    .stage_flags(vk::ShaderStageFlags::FRAGMENT)
            });
            let set_layout = d.create_descriptor_set_layout(
                &vk::DescriptorSetLayoutCreateInfo::default().bindings(&bindings),
                None,
            )?;
            let pool = d.create_descriptor_pool(
                &vk::DescriptorPoolCreateInfo::default().max_sets(1).pool_sizes(&[vk::DescriptorPoolSize {
                    ty: vk::DescriptorType::COMBINED_IMAGE_SAMPLER,
                    descriptor_count: 2,
                }]),
                None,
            )?;
            let set = d.allocate_descriptor_sets(
                &vk::DescriptorSetAllocateInfo::default()
                    .descriptor_pool(pool)
                    .set_layouts(&[set_layout]),
            )?[0];
            let infos = [sampler, smooth].map(|s| {
                [vk::DescriptorImageInfo::default()
                    .sampler(s)
                    .image_view(volume.view)
                    .image_layout(vk::ImageLayout::SHADER_READ_ONLY_OPTIMAL)]
            });
            let writes: Vec<_> = infos
                .iter()
                .enumerate()
                .map(|(b, info)| {
                    vk::WriteDescriptorSet::default()
                        .dst_set(set)
                        .dst_binding(b as u32)
                        .descriptor_type(vk::DescriptorType::COMBINED_IMAGE_SAMPLER)
                        .image_info(info)
                })
                .collect();
            d.update_descriptor_sets(&writes, &[]);

            let push = [vk::PushConstantRange::default().stage_flags(STAGES).size(96)];
            let layouts = [frame_layout, set_layout];
            let layout = d.create_pipeline_layout(
                &vk::PipelineLayoutCreateInfo::default()
                    .set_layouts(&layouts)
                    .push_constant_ranges(&push),
                None,
            )?;
            let entry = std::ffi::CStr::from_bytes_with_nul(b"main\0")?;
            let vert = gpu.create_shader_module(crate::shaders::GAS_VERT)?;
            let frag = gpu.create_shader_module(crate::shaders::GAS_FRAG)?;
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
            let assembly =
                vk::PipelineInputAssemblyStateCreateInfo::default().topology(vk::PrimitiveTopology::TRIANGLE_LIST);
            let viewport = vk::PipelineViewportStateCreateInfo::default()
                .viewport_count(1)
                .scissor_count(1);
            let raster = vk::PipelineRasterizationStateCreateInfo::default()
                .polygon_mode(vk::PolygonMode::FILL)
                .cull_mode(vk::CullModeFlags::NONE)
                .line_width(1.0);
            let multisample = vk::PipelineMultisampleStateCreateInfo::default()
                .rasterization_samples(vk::SampleCountFlags::TYPE_1);
            // (what the shader puts out is the puff's colour times how
            // much of what is behind it hides, and that share)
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
            let dynamic_state = vk::PipelineDynamicStateCreateInfo::default().dynamic_states(&dynamic);
            let formats = [format];
            let mut rendering = vk::PipelineRenderingCreateInfo::default().color_attachment_formats(&formats);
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
                set_layout,
                pool,
                set,
                sampler,
                smooth,
                volume,
                staging,
                slots: [None; GAS_SLOTS],
                sends: [Vec::new(), Vec::new()],
                passes: [Vec::new(), Vec::new()],
                no_edge: std::env::var_os("LV_GAS_NO_EDGE").is_some(),
            })
        }
    }

    /// What the frame of this `parity` draws: `puffs` (the first
    /// [`GAS_SLOTS`] of them), seen from `view`. The cells of those that
    /// have changed are made ready to send. Returns how many it draws.
    pub fn prepare(&mut self, parity: usize, view: &GasView, puffs: &[GasPuff]) -> usize {
        let parity = parity & 1;
        self.sends[parity].clear();
        self.passes[parity].clear();
        let puffs = &puffs[..puffs.len().min(GAS_SLOTS)];
        // a grid of the image for each: its own if it had one, else one
        // no puff of this frame has
        for s in &mut self.slots {
            if s.is_some_and(|(id, _)| !puffs.iter().any(|p| p.id == id)) {
                *s = None;
            }
        }
        for p in puffs {
            if p.cells.len() != SLOT_BYTES || (0..3).any(|a| p.lo[a] >= p.hi[a] || p.hi[a] > GAS_GRID[a]) {
                continue;
            }
            let slot = match self.slots.iter().position(|s| s.is_some_and(|(id, _)| id == p.id)) {
                Some(s) => s,
                None => match self.slots.iter().position(|s| s.is_none()) {
                    Some(s) => s,
                    None => continue,
                },
            };
            if self.slots[slot] != Some((p.id, p.version)) {
                if let Some(to) = self.staging[parity].mapped_slice_mut() {
                    to[slot * SLOT_BYTES..(slot + 1) * SLOT_BYTES].copy_from_slice(&p.cells);
                    self.sends[parity].push(slot);
                    self.slots[slot] = Some((p.id, p.version));
                }
            }
            // where the cells that hold any are, from the eye
            let low = [0, 1, 2].map(|a| (p.origin_m[a] - view.eye[a]) as f32);
            let c0 = [0, 1, 2].map(|a| low[a] + p.lo[a] as f32 * p.cell_m);
            let c1 = [0, 1, 2].map(|a| low[a] + p.hi[a] as f32 * p.cell_m);
            let dot = |a: [f32; 3], b: [f32; 3]| a[0] * b[0] + a[1] * b[1] + a[2] * b[2];
            let mut rect = [f32::MAX, f32::MAX, f32::MIN, f32::MIN];
            let mut behind = true;
            for k in 0..8 {
                let c = [0, 1, 2].map(|a| if (k >> a) & 1 == 0 { c0[a] } else { c1[a] });
                let z = dot(c, view.forward);
                if z < 0.05 {
                    // (a corner beside or behind the eye: it may show
                    // anywhere)
                    rect = [-1.0, -1.0, 1.0, 1.0];
                    if z > 0.0 {
                        behind = false;
                    }
                    continue;
                }
                behind = false;
                let x = dot(c, view.right) / (z * view.tan * view.aspect);
                let y = -dot(c, view.up) / (z * view.tan);
                rect = [rect[0].min(x), rect[1].min(y), rect[2].max(x), rect[3].max(y)];
            }
            let inside = (0..3).all(|a| c0[a] <= 0.0 && c1[a] >= 0.0);
            if behind && !inside {
                continue;
            }
            if inside {
                rect = [-1.0, -1.0, 1.0, 1.0];
            }
            let rect = [rect[0].max(-1.0), rect[1].max(-1.0), rect[2].min(1.0), rect[3].min(1.0)];
            if rect[0] >= rect[2] || rect[1] >= rect[3] {
                continue;
            }
            let mut push = [0f32; 16];
            push[..3].copy_from_slice(&low);
            push[3] = p.cell_m;
            push[4..7].copy_from_slice(&p.colour);
            push[7] = p.thick;
            push[8..11].copy_from_slice(&p.lo.map(|c| c as f32));
            push[11] = slot as f32;
            push[12..15].copy_from_slice(&p.hi.map(|c| c as f32));
            push[15] = p.full;
            // (how far off the nearest of those cells is)
            let near_m = (0..3).map(|a| c0[a].max(-c1[a]).max(0.0).powi(2)).sum::<f32>().sqrt();
            self.passes[parity].push(Pass {
                push,
                rect,
                near_m,
                scale: 0.5 / view.tan,
                corner: [0, 1, 2].map(|a| p.origin_m[a] / p.cell_m as f64),
            });
        }
        self.passes[parity].len()
    }

    /// Send the cells [`Self::prepare`] made ready. Outside any render
    /// pass, before [`Self::record`].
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
                    .image(self.volume.raw)
                    .subresource_range(range)];
                d.cmd_pipeline_barrier2(cb, &vk::DependencyInfo::default().image_memory_barriers(&b));
            };
            to(
                vk::ImageLayout::SHADER_READ_ONLY_OPTIMAL,
                vk::ImageLayout::TRANSFER_DST_OPTIMAL,
                vk::AccessFlags2::SHADER_READ,
                vk::AccessFlags2::TRANSFER_WRITE,
                vk::PipelineStageFlags2::FRAGMENT_SHADER,
                vk::PipelineStageFlags2::COPY,
            );
            let copies: Vec<vk::BufferImageCopy> = self.sends[parity]
                .iter()
                .map(|&slot| vk::BufferImageCopy {
                    buffer_offset: (slot * SLOT_BYTES) as u64,
                    buffer_row_length: 0,
                    buffer_image_height: 0,
                    image_subresource: vk::ImageSubresourceLayers {
                        aspect_mask: vk::ImageAspectFlags::COLOR,
                        mip_level: 0,
                        base_array_layer: 0,
                        layer_count: 1,
                    },
                    image_offset: vk::Offset3D { x: (slot as u32 * GAS_GRID[0]) as i32, y: 0, z: 0 },
                    image_extent: vk::Extent3D { width: GAS_GRID[0], height: GAS_GRID[1], depth: GAS_GRID[2] },
                })
                .collect();
            d.cmd_copy_buffer_to_image(
                cb,
                self.staging[parity].raw,
                self.volume.raw,
                vk::ImageLayout::TRANSFER_DST_OPTIMAL,
                &copies,
            );
            to(
                vk::ImageLayout::TRANSFER_DST_OPTIMAL,
                vk::ImageLayout::SHADER_READ_ONLY_OPTIMAL,
                vk::AccessFlags2::TRANSFER_WRITE,
                vk::AccessFlags2::SHADER_READ,
                vk::PipelineStageFlags2::COPY,
                vk::PipelineStageFlags2::FRAGMENT_SHADER,
            );
        }
    }

    /// Draw the puffs of the frame of this `parity` onto `target`.
    pub fn record(
        &self,
        d: &ash::Device,
        cb: vk::CommandBuffer,
        frame_set: vk::DescriptorSet,
        parity: usize,
        target: vk::ImageView,
        area: vk::Rect2D,
    ) {
        let passes = &self.passes[parity & 1];
        if passes.is_empty() {
            return;
        }
        let extent = area.extent;
        unsafe {
            let sets = [frame_set, self.set];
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
            d.cmd_bind_pipeline(cb, vk::PipelineBindPoint::GRAPHICS, self.pipeline);
            d.cmd_bind_descriptor_sets(cb, vk::PipelineBindPoint::GRAPHICS, self.layout, 0, &sets, &[]);
            for pass in passes {
                // where on the picture it can show, in pixels
                let (w, h) = (extent.width as f32, extent.height as f32);
                let x0 = ((pass.rect[0] * 0.5 + 0.5) * w).floor().clamp(0.0, w);
                let y0 = ((pass.rect[1] * 0.5 + 0.5) * h).floor().clamp(0.0, h);
                let x1 = ((pass.rect[2] * 0.5 + 0.5) * w).ceil().clamp(0.0, w);
                let y1 = ((pass.rect[3] * 0.5 + 0.5) * h).ceil().clamp(0.0, h);
                if x1 <= x0 || y1 <= y0 {
                    continue;
                }
                d.cmd_set_scissor(
                    cb,
                    0,
                    &[vk::Rect2D {
                        offset: vk::Offset2D { x: area.offset.x + x0 as i32, y: area.offset.y + y0 as i32 },
                        extent: vk::Extent2D { width: (x1 - x0) as u32, height: (y1 - y0) as u32 },
                    }],
                );
                // How fine its cubes are: the finest - a quarter of a
                // cell, a half, the cell - that is still some pixels
                // across at the puff's nearest and no smaller than a
                // voxel: as the world's own detail is no finer than
                // shows. (A sixteenth of a cell, for puffs of large
                // cells: 1.7 ms of a frame for a blast's dust, which was
                // then walked through three hundred cubes deep.)
                let cell_px = pass.push[3] * pass.scale * h / pass.near_m.max(0.05);
                let mut sub = 4.0f32;
                while sub > 1.0 && (cell_px / sub < 3.5 || pass.push[3] / sub < 0.99 * crate::VOXEL_SIZE_M) {
                    sub *= 0.5;
                }
                let sub = if self.no_edge { -sub } else { sub };
                let mut push = [0f32; 24];
                push[..16].copy_from_slice(&pass.push);
                push[16..20].copy_from_slice(&[w, h, area.offset.x as f32, area.offset.y as f32]);
                push[20] = sub;
                // (where the grid's corner is in the world, in cubes:
                // what makes a cube there or not belongs to its place)
                for a in 0..3 {
                    push[21 + a] = ((pass.corner[a] * sub.abs() as f64).round() as i64).rem_euclid(4096) as f32;
                }
                d.cmd_push_constants(cb, self.layout, STAGES, 0, bytemuck::cast_slice(&push));
                d.cmd_draw(cb, 3, 1, 0, 0);
            }
            d.cmd_end_rendering(cb);
        }
    }

    pub fn destroy(self, gpu: &mut Gpu) {
        unsafe {
            gpu.device.destroy_pipeline(self.pipeline, None);
            gpu.device.destroy_pipeline_layout(self.layout, None);
            gpu.device.destroy_descriptor_pool(self.pool, None);
            gpu.device.destroy_descriptor_set_layout(self.set_layout, None);
            gpu.device.destroy_sampler(self.sampler, None);
            gpu.device.destroy_sampler(self.smooth, None);
        }
        gpu.destroy_image(self.volume);
        let [a, b] = self.staging;
        gpu.destroy_buffer(a);
        gpu.destroy_buffer(b);
    }
}
